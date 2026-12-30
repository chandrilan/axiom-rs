//! Tests of the monitor: unit tests of each part and one run against the
//! recorded outputs of the real server.

use super::checks::{self, Ctx, Limits, Options};
use super::state::Reporter;
use super::{CheckResult, MonitorList, Settings, Store};
use crate::monitor;
use crate::notify::Level;
use crate::testing::{Bench, fixture, section};
use jiff::tz::TimeZone;
use std::fmt::Write as _;
use std::sync::Arc;

mod alerting;
mod findings;
mod later;
mod pi_disk;
mod reports;
mod runs;
mod versions;

const NOW: i64 = 1_796_899_100;

fn berlin() -> TimeZone {
    TimeZone::get("Europe/Berlin").unwrap()
}

fn ended(code: u8, told: bool) -> crate::jobresult::End<'static> {
    crate::jobresult::End {
        code,
        told,
        ..Default::default()
    }
}

fn redact(text: &str) -> String {
    text.to_owned()
}

fn fail(key: &str) -> CheckResult {
    CheckResult::fail(key, "broken")
}

// --- list and settings ---------------------------------------------------

// --- state machine -------------------------------------------------------

// --- the real server -------------------------------------------------------

fn df_reply(text: &str, row: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    format!("{}\n{}\n", lines[0], lines[row])
}

const FINDMNT: &str = "findmnt -J -l -t btrfs -o TARGET,UUID";
const UUID: &str = "11111111-2222-3333-4444-555555555555";

/// A bench that looks like the real server on 2026-12-10.
#[allow(clippy::too_many_lines)]
fn server() -> Bench {
    let b = Bench::new();
    // No Btrfs; the tests of V-378 add one.
    b.route_exit(FINDMNT, 1, "");
    let root = b.dir.path().display().to_string();
    // files
    let state_files = fixture("state-files");
    for name in [
        "last-nightly",
        "last-successful-backup",
        "last-successful-aio-backup",
        "last-offsite-pull",
        "borg-check-aio-borg",
        "borg-check-manual-borg",
        "schedule-state",
    ] {
        b.write(
            &format!("var/lib/axiom/{name}"),
            &section(&state_files, name),
        );
    }
    b.write(
        "run/axiom/tick-status",
        &section(&state_files, "tick-status"),
    );
    let proc_misc = fixture("proc-misc");
    let lines: Vec<&str> = proc_misc.lines().collect();
    b.write("proc/loadavg", &format!("{}\n", lines[0]));
    b.write("proc/meminfo", &format!("{}\n", lines[1..6].join("\n")));
    let compose = fixture("compose-ps");
    let mut list = String::new();
    for line in compose.lines().filter(|l| l.starts_with("== ")) {
        let file = line.trim_start_matches("== ");
        list.push_str(file);
        list.push('\n');
        b.write(file.trim_start_matches('/'), "services: {}\n");
        b.route(
            &format!("docker compose -f {file} ps --services --status running"),
            "db\n",
        );
    }
    let managed: Vec<String> = list.lines().map(str::to_owned).collect();
    let mut config = String::from(
        "[monitor]\nservices = [\"smartmontools\"]\nignore_container = \"nextcloud-aio-memories\"\n",
    );
    for (name, url, pattern) in [
        (
            "Matrix",
            "https://matrix.example.org/_matrix/client/versions",
            "",
        ),
        (
            "Matrix-Auth",
            "https://matrix-auth.example.org/.well-known/openid-configuration",
            "",
        ),
        (
            "Matrix-RTC",
            "https://matrix-rtc.example.org/livekit/jwt/healthz",
            "",
        ),
        (
            "Nextcloud",
            "https://cloud.example.org/status.php",
            "\"maintenance\":false",
        ),
    ] {
        let _ = write!(
            config,
            "\n[[monitor.http]]\nname = \"{name}\"\nurl = \"{url}\"\ncodes = [200]\n"
        );
        if !pattern.is_empty() {
            let _ = writeln!(config, "pattern = '{pattern}'");
        }
    }
    for file in &managed {
        let _ = write!(config, "\n[[compose]]\nfile = \"{file}\"\n");
    }
    b.write("etc/axiom/config.toml", &config);
    // programs
    b.route("docker info", "ok\n");
    let ps = fixture("docker-ps");
    let running: Vec<&str> = ps
        .lines()
        .filter(|l| l.split('|').nth(1) == Some("running"))
        .map(|l| l.split('|').next().unwrap())
        .collect();
    b.route(
        "docker ps --format {{.Names}}",
        &format!("{}\n", running.join("\n")),
    );
    let inspect = fixture("docker-inspect-state");
    let ids: Vec<String> = (0..inspect.lines().count())
        .map(|i| format!("id{i}"))
        .collect();
    b.route("docker ps -aq", &format!("{}\n", ids.join("\n")));
    b.route(
        &format!(
            "docker inspect --format {{{{.Name}}}}|{{{{.State.Status}}}}|{{{{if .State.Health}}}}{{{{.State.Health.Status}}}}{{{{else}}}}none{{{{end}}}}|{{{{.HostConfig.RestartPolicy.Name}}}} {}",
            ids.join(" ")
        ),
        &inspect,
    );
    for unit in ["docker", "cron", "ssh", "smartmontools"] {
        b.route(&format!("systemctl is-active --quiet {unit}"), "");
    }
    b.route("systemctl --failed --output=json", "[]");
    let findmnt = fixture("findmnt-options");
    let df = fixture("df-p");
    let dfi = fixture("dfi");
    let df_lines: Vec<&str> = df.lines().take(4).collect();
    let df_text = df_lines.join("\n");
    for (i, path) in [
        root.clone(),
        format!("{root}/mnt/data-raid"),
        format!("{root}/mnt/data-backup"),
    ]
    .iter()
    .enumerate()
    {
        b.route(&format!("df -P {path}"), &df_reply(&df_text, i + 1));
        b.route(&format!("df -Pi {path}"), &df_reply(&dfi, i + 1));
    }
    for (path, title) in [
        (format!("{root}/mnt/data-raid"), "/mnt/data-raid"),
        (format!("{root}/mnt/data-backup"), "/mnt/data-backup"),
    ] {
        b.route(&format!("mountpoint -q {path}"), "");
        b.route(
            &format!("findmnt -rno OPTIONS --target {path}"),
            &section(&findmnt, title),
        );
    }
    b.route("nproc", "4\n");
    let tls = fixture("tls-checks");
    let enddate = tls
        .lines()
        .find(|l| l.starts_with("notAfter="))
        .unwrap()
        .to_owned();
    for host in [
        "cloud.example.org",
        "matrix-auth.example.org",
        "matrix-rtc.example.org",
        "matrix.example.org",
    ] {
        b.route(
            &format!("openssl s_client -servername {host} -connect {host}:443"),
            "CERT\n",
        );
    }
    b.route("openssl x509 -noout -enddate", &format!("{enddate}\n"));
    for url in [
        "https://matrix.example.org/_matrix/client/versions",
        "https://matrix-auth.example.org/.well-known/openid-configuration",
        "https://matrix-rtc.example.org/livekit/jwt/healthz",
        "https://cloud.example.org/status.php",
    ] {
        b.route(
            &format!("curl --silent --max-time 10 --connect-timeout 5 --retry 1 --retry-delay 3 --user-agent axiom-monitor --write-out \n%{{http_code}} {url}"),
            "{\"installed\":true,\"maintenance\":false}\n200",
        );
    }
    b
}

fn context(b: &Bench, now: i64, started_by_tick: bool) -> std::sync::Arc<Ctx> {
    std::sync::Arc::new(Ctx {
        paths: b.paths.clone(),
        runner: b.runner.clone(),
        settings: Settings::default(),
        list: MonitorList::from_config(&crate::lists::config_file(&b.paths)),
        options: Options {
            hostname: "srv".to_owned(),
            long_run_limit: 43_200,
            ..Options::default()
        },
        zone: berlin(),
        now,
        started_by_tick,
        deadline: std::time::Duration::from_secs(30),
        asked: std::sync::Mutex::default(),
    })
}

fn run_checks(b: &Bench, started_by_tick: bool) -> Vec<CheckResult> {
    checks::collect(&context(b, NOW, started_by_tick))
}

// --- failures on the real-server bench -------------------------------------

fn find<'a>(results: &'a [CheckResult], key: &str) -> &'a CheckResult {
    results
        .iter()
        .find(|r| r.key == key)
        .unwrap_or_else(|| panic!("no result for {key}"))
}

fn detail(results: &[CheckResult], key: &str) -> String {
    let r = find(results, key);
    assert!(!r.ok, "{key} should fail");
    r.detail.clone()
}

// --- the run -----------------------------------------------------------------

fn run_once(b: &Bench, now: i64, aio: monitor::AioState) -> monitor::Outcome {
    let ctx = context(b, now, false);
    let locks = crate::lock::Locks::open(b.paths.lock_dir()).unwrap();
    monitor::run(&ctx, &locks, &b.notify, &b.logger, &|| aio).unwrap()
}

struct Hanging(std::sync::Arc<crate::exec::RoutedRunner>);

impl crate::exec::Runner for Hanging {
    fn run(&self, command: &crate::exec::Command) -> crate::error::Result<crate::exec::Output> {
        if command.display() == "docker info" {
            std::thread::sleep(std::time::Duration::from_secs(3));
        }
        self.0.run(command)
    }
}

// --- gaps found by the mutation run (2026-12-12) ---------------------------

const GITHUB_ATOM: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom" xml:lang="en-US">
  <id>tag:github.com,2008:https://github.com/element-hq/synapse/releases</id>
  <title>Release notes from synapse</title>
  <entry>
    <id>tag:github.com,2008:Repository/1/v1.122.0rc1</id>
    <link rel="alternate" type="text/html" href="https://github.com/element-hq/synapse/releases/tag/v1.122.0rc1"/>
    <title>Synapse 1.122.0rc1</title>
  </entry>
  <entry>
    <id>tag:github.com,2008:Repository/1/v1.121.0</id>
    <link rel="alternate" type="text/html" href="https://github.com/element-hq/synapse/releases/tag/v1.121.0"/>
    <title>Synapse 1.121.0</title>
  </entry>
  <entry>
    <id>tag:github.com,2008:Repository/1/v1.120.2</id>
    <link rel="alternate" type="text/html" href="https://github.com/element-hq/synapse/releases/tag/v1.120.2"/>
    <title>Synapse 1.120.2</title>
  </entry>
</feed>
"#;

const HUB_TAGS: &str = r#"{"count":3,"next":null,"results":[{"name":"18.1-alpine","last_updated":"2026-12-01"},{"name":"18.1","last_updated":"2026-12-01"},{"name":"18","last_updated":"2026-12-01"},{"name":"17.7","last_updated":"2026-11-20"}]}"#;

fn versions_server() -> Bench {
    let b = server();
    let files = [
        (
            "immich",
            "[[component]]\nnotify = \"major\"\nnotes = \"https://github.com/immich-app/immich/releases/tag/{latest}\"\nlatest = { from = \"github-release\", repo = \"immich-app/immich\" }\nrunning = { from = \"container\", container = \"immich_server\" }\n",
        ),
        (
            "synapse",
            "[[component]]\nnotify = \"minor\"\nlatest = { from = \"atom\", url = \"https://github.com/element-hq/synapse/releases.atom\" }\nrunning = { from = \"container\", container = \"synapse\" }\n",
        ),
        (
            "postgres",
            "[[component]]\nnotify = \"major\"\nlatest = { from = \"registry\", image = \"library/postgres\" }\nrunning = { from = \"container\", container = \"db\" }\n",
        ),
    ];
    for (name, text) in files {
        b.write(&format!("etc/axiom/versions.d/{name}.toml"), text);
    }
    let ok = |text: &str| crate::exec::Output::exited(0, text, "");
    b.runner.route(
        "curl -fsSL --retry 2 --retry-delay 5 --retry-connrefused --max-time 30 --max-filesize 1048576 -o /dev/null -w %{url_effective} https://github.com/immich-app/immich/releases/latest",
        ok("https://github.com/immich-app/immich/releases/tag/v3.0.0"),
    );
    b.runner.route(
        "curl -fsSL --retry 2 --retry-delay 5 --retry-connrefused --max-time 30 --max-filesize 1048576 https://github.com/element-hq/synapse/releases.atom",
        ok(GITHUB_ATOM),
    );
    b.runner.route(
        "curl -fsSL --retry 2 --retry-delay 5 --retry-connrefused --max-time 30 --max-filesize 1048576 https://hub.docker.com/v2/repositories/library/postgres/tags?page_size=100&ordering=last_updated",
        ok(HUB_TAGS),
    );
    for (container, image) in [
        ("immich_server", "ghcr.io/immich-app/immich-server:v2.4.1"),
        ("synapse", "ghcr.io/element-hq/synapse:v1.120.2"),
        ("db", "postgres:17.7@sha256:abcdef"),
    ] {
        b.runner.route(
            &format!("docker inspect --type container --format {{{{.Config.Image}}}} {container}"),
            ok(&format!("{image}\n")),
        );
    }
    b
}

/// A storage node with a backup disk that is mounted and healthy.
fn pi_with_disk() -> (Bench, String) {
    let b = server();
    let mount = b.dir.path().join("mnt/backup").display().to_string();
    std::fs::create_dir_all(&mount).unwrap();
    b.runner.route(
        &format!("mountpoint -q {mount}"),
        crate::exec::Output::exited(0, "", ""),
    );
    b.runner.route(
        &format!("findmnt -no SOURCE -- {mount}"),
        crate::exec::Output::exited(0, "/dev/sda1\n", ""),
    );
    b.runner.route(
        "lsblk -no PKNAME /dev/sda1",
        crate::exec::Output::exited(0, "sda\n", ""),
    );
    b.runner.route(
        "smartctl -j -H -A -d sat /dev/sda",
        crate::exec::Output::exited(
            0,
            &crate::testing::json_fixture("pi", "smartctl-j-h-a-d-sat-dev-sda.txt"),
            "",
        ),
    );
    (b, mount)
}

fn pi_results(b: &Bench, now: i64) -> Vec<CheckResult> {
    let mut ctx = std::sync::Arc::try_unwrap(context(b, now, false))
        .ok()
        .unwrap();
    ctx.options.roles = crate::roles::Roles::of(&[crate::roles::Role::Storage]);
    checks::collect(&std::sync::Arc::new(ctx))
}

// --- the findings of `health` as checks (V-133) -------------------------------

// --- fewer alerts (V-226 to V-229) ----------------------------------------

/// One monitor run over `results` with the settings `settings`.
fn cycle(b: &Bench, store: &mut Store, settings: &Settings, results: &[CheckResult], now: i64) {
    let eval = store.evaluate(results, settings, now, &redact);
    Reporter {
        paths: &b.paths,
        notify: &b.notify,
        logger: &b.logger,
        hostname: "srv",
        zone: &berlin(),
        now,
    }
    .report(store, &eval);
}

/// The Pi's disk with `code` as the exit status of `smartctl`.
fn smart_of(code: i32, passed: bool) -> Bench {
    let (b, _) = pi_with_disk();
    let mut text = crate::testing::json_fixture("pi", "smartctl-j-h-a-d-sat-dev-sda.txt");
    if !passed {
        text = text
            .replace("\"passed\": true", "\"passed\": false")
            .replace("\"passed\":true", "\"passed\":false");
    }
    b.runner.route(
        "smartctl -j -H -A -d sat /dev/sda",
        crate::exec::Output::exited(code, &text, ""),
    );
    b
}

mod undelivered {
    use super::*;
    use crate::notify::{Channel, Http, Notifier, Settings as NotifySettings};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    struct Net(AtomicBool);
    impl Http for Net {
        fn put_json(&self, _: &str, _: &str, _: &str) -> std::result::Result<u16, String> {
            if self.0.load(Ordering::Relaxed) {
                Ok(200)
            } else {
                Err("connection refused".to_owned())
            }
        }
        fn post_text(
            &self,
            _: &str,
            _: &str,
            _: &str,
            _: &str,
        ) -> std::result::Result<u16, String> {
            Err("connection refused".to_owned())
        }

        fn get(&self, _: &str) -> std::result::Result<u16, String> {
            Err("no reply scripted".to_owned())
        }
    }

    #[test]
    fn a_kept_alert_is_not_repeated_by_the_monitor_too() {
        // V-603: the copy in `undelivered/` is the one that goes out later.
        let b = server();
        let dir = b.paths.undelivered_dir();
        let net = Net(AtomicBool::new(false));
        let notifier = Notifier::new(
            NotifySettings {
                hostname: "pi".to_owned(),
                email: String::new(),
                matrix_url: "https://matrix.example.org".to_owned(),
                room_info: "!i:example.org".to_owned(),
                room_alert: "!a:example.org".to_owned(),
                room_versions: String::new(),
                matrix_token: "token-123".to_owned(),
                ntfy_url: String::new(),
                ntfy_token: String::new(),
            },
            &net,
            b.runner.as_ref(),
            &b.logger,
            dir.clone(),
        )
        .with_sleep(|_| {});
        let zone = berlin();
        let mut store = Store::default();
        let down = [CheckResult::fail_now("disk:/", "95% used (limit 90%)")];
        let eval = store.evaluate(&down, &Settings::default(), NOW, &redact);
        Reporter {
            paths: &b.paths,
            notify: &notifier,
            logger: &b.logger,
            hostname: "pi",
            zone: &zone,
            now: NOW,
        }
        .report(&mut store, &eval);
        assert_eq!(store.entries()["disk:/"].alerted, NOW);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    }

    #[test]
    fn a_dead_channel_neither_multiplies_messages_nor_costs_much_time() {
        // V-239, with the real notifier: every run doubled the files, and
        // soon the pauses took longer than the unit may run.
        let b = server();
        let dir = b.paths.undelivered_dir();
        std::fs::create_dir_all(&dir).unwrap();
        for n in 1..=3 {
            std::fs::write(
                dir.join(format!("run0-{n}.txt")),
                "ALERT: (late) (late) Backup failed\n\nthe disk is full\n",
            )
            .unwrap();
        }
        std::fs::write(dir.join("run0-4.txt"), "INFO: Hello\n\nworld\n").unwrap();
        let net = Net(AtomicBool::new(false));
        let slept = std::sync::Arc::new(AtomicU64::new(0));
        let total = slept.clone();
        let notifier = Notifier::new(
            NotifySettings {
                hostname: "pi".to_owned(),
                email: String::new(),
                matrix_url: "https://matrix.example.org".to_owned(),
                room_info: "!i:example.org".to_owned(),
                room_alert: "!a:example.org".to_owned(),
                room_versions: String::new(),
                matrix_token: "token-123".to_owned(),
                ntfy_url: String::new(),
                ntfy_token: String::new(),
            },
            &net,
            b.runner.as_ref(),
            &b.logger,
            dir.clone(),
        )
        .with_sleep(move |pause| {
            total.fetch_add(pause.as_secs(), Ordering::Relaxed);
        });
        let files = || std::fs::read_dir(&dir).unwrap().count();
        for run in 1..=8 {
            let left = crate::monitor::undelivered::resend(&b.paths, &notifier, &b.logger);
            assert_eq!((left, files()), (4, 4), "run {run}");
        }
        assert!(slept.load(Ordering::Relaxed) <= 80, "one attempt per run");
        net.0.store(true, Ordering::Relaxed);
        assert_eq!(
            crate::monitor::undelivered::resend(&b.paths, &notifier, &b.logger),
            0
        );
        assert_eq!(files(), 0);
        // A new alert of its own is still kept once.
        net.0.store(false, Ordering::Relaxed);
        assert_eq!(
            notifier.notify(Level::Info, "New", "text", None),
            Channel::None
        );
        assert_eq!(files(), 1);
    }

    #[test]
    fn what_went_out_by_mail_reaches_matrix_later() {
        // Incident 2026-12-28: "Btrfs runs with a device missing" came at
        // boot, Matrix on the same server was not up yet, only a mail went.
        let b = server();
        let net = Net(AtomicBool::new(false));
        b.route(
            "mail -s [axiom pi] ALERT: Btrfs device missing nobody@example.org",
            "",
        );
        let notifier = Notifier::new(
            NotifySettings {
                hostname: "pi".to_owned(),
                email: "nobody@example.org".to_owned(),
                matrix_url: "https://matrix.example.org".to_owned(),
                room_info: "!i:example.org".to_owned(),
                room_alert: "!a:example.org".to_owned(),
                room_versions: String::new(),
                matrix_token: "token-123".to_owned(),
                ntfy_url: String::new(),
                ntfy_token: String::new(),
            },
            &net,
            b.runner.as_ref(),
            &b.logger,
            b.paths.undelivered_dir(),
        )
        .with_sleep(|_| {});
        let alert = Level::Alert(crate::notify::Why::DataAtRisk);
        assert_eq!(
            notifier.notify(alert, "Btrfs device missing", "sdb is gone", None),
            Channel::Mail
        );
        let waiting = || {
            std::fs::read_dir(b.paths.matrix_later_dir())
                .unwrap()
                .count()
        };
        assert_eq!(waiting(), 1);
        crate::monitor::undelivered::catch_up(&b.paths, &notifier, &b.logger);
        assert_eq!(waiting(), 1, "Matrix is still down");
        net.0.store(true, Ordering::Relaxed);
        let mails = b.runner.calls().len();
        crate::monitor::undelivered::catch_up(&b.paths, &notifier, &b.logger);
        assert_eq!(waiting(), 0);
        assert_eq!(b.runner.calls().len(), mails, "no second mail");
    }

    #[test]
    fn equal_messages_go_out_once_and_alerts_come_first() {
        let b = server();
        let dir = b.paths.undelivered_dir();
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in [
            ("a.txt", "INFO: Hello\n\nworld\n"),
            ("b.txt", "ALERT: Backup failed\n\nfull\n"),
            ("c.txt", "ALERT: (late) Backup failed\n\nfull\n"),
            ("d.txt", "ALERT: Monitoring: disk /\n\nat 10:00\n"),
            ("e.txt", "ALERT: Monitoring: disk /\n\nat 11:00\n"),
        ] {
            std::fs::write(dir.join(name), text).unwrap();
        }
        assert_eq!(
            crate::monitor::undelivered::resend(&b.paths, &b.notify, &b.logger),
            0
        );
        let sent = b.notify.sent();
        let subjects: Vec<_> = sent.iter().map(|m| m.1.as_str()).collect();
        assert_eq!(
            subjects,
            [
                "(late) Backup failed",
                "(late) Monitoring: disk /",
                "(late) Hello"
            ]
        );
        assert!(sent[0].2.contains("kept 2 times"));
        assert!(sent[1].2.starts_with("at 11:00"), "{}", sent[1].2);
    }
}

/// A server with a database others need, behind a reverse proxy.
fn with_services() -> Bench {
    let bench = Bench::new();
    bench.write("etc/axiom/config.toml", "BACKUP_MOUNT = \"/mnt/backup\"\n");
    bench.write(
        "etc/axiom/services.toml",
        "[[service]]\nname = \"caddy\"\ncompose = \"/opt/docker/caddy/compose.yml\"\npaths = [\"/opt/docker/caddy\"]\n\
         [[service]]\nname = \"postgres\"\ncompose = \"/opt/docker/postgres/compose.yml\"\npaths = [\"/opt/docker/postgres\"]\n\
         [[service]]\nname = \"photos\"\ncompose = \"/opt/docker/immich/compose.yml\"\npaths = [\"/mnt/data/photos\"]\nneeds = [\"postgres\"]\n\
         [[service]]\nname = \"albums\"\ncompose = \"/opt/docker/albums/compose.yml\"\npaths = [\"/opt/docker/albums\"]\nneeds = [\"photos\"]\n",
    );
    bench
}

/// A server with the recorded Btrfs mirror of two devices at `/mnt/data`.
fn mirror() -> Bench {
    let b = server();
    b.runner.route(
        FINDMNT,
        crate::exec::Output::exited(
            0,
            include_str!("../../tests/fixtures/btrfs/findmnt.json"),
            "",
        ),
    );
    stats(&b, include_str!("../../tests/fixtures/btrfs/stats.json"));
    for device in ["dev/sda1", "dev/sdb1"] {
        b.write(device, "");
    }
    for id in [1, 2] {
        b.write(&format!("sys/fs/btrfs/{UUID}/devinfo/{id}/missing"), "0\n");
    }
    for kind in ["data", "metadata"] {
        b.write(
            &format!("sys/fs/btrfs/{UUID}/allocation/{kind}/raid1/x"),
            "",
        );
    }
    b
}

fn stats(b: &Bench, text: &str) {
    b.runner.route(
        "btrfs --format json device stats /mnt/data",
        crate::exec::Output::exited(0, text, ""),
    );
}

// --- services that stand too long (V-469) ----------------------------------

/// Answers for every managed project what runs of it.
fn projects_run(b: &Bench, text: &str) {
    let files = crate::lists::entries_quiet(
        &context(b, NOW, false).paths,
        crate::lists::List::ManagedCompose,
        false,
    )
    .unwrap();
    for file in files {
        b.route(
            &format!("docker compose -f {file} ps --services --status running"),
            text,
        );
    }
}
