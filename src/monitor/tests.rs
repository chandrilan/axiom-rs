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

#[test]
fn problem_alerts_when_the_threshold_is_reached() {
    let settings = Settings::default();
    let mut store = Store::default();
    let results = [fail("container:db")];
    let first = store.evaluate(&results, &settings, NOW, &redact);
    assert!(first.new.is_empty(), "threshold 2: no alert yet");
    let second = store.evaluate(&results, &settings, NOW + 300, &redact);
    assert_eq!(second.new, ["container:db"]);
}

#[test]
fn threshold_one_alerts_at_once_and_ok_forgets_unalerted() {
    let settings = Settings::default();
    let mut store = Store::default();
    let e = store.evaluate(
        &[CheckResult::fail_now("mount:/x", "gone")],
        &settings,
        NOW,
        &redact,
    );
    assert_eq!(e.new, ["mount:/x"]);
    let mut store = Store::default();
    store.evaluate(&[fail("a:b")], &settings, NOW, &redact);
    let e = store.evaluate(&[CheckResult::ok("a:b")], &settings, NOW + 1, &redact);
    assert!(e.recovered.is_empty());
    assert!(store.entries().is_empty());
}

#[test]
fn reminder_after_the_remind_period_and_recovery() {
    let settings = Settings::default();
    let bench = Bench::new();
    let zone = berlin();
    let reporter = |now| Reporter {
        paths: &bench.paths,
        notify: &bench.notify,
        logger: &bench.logger,
        hostname: "srv",
        zone: &zone,
        now,
    };
    let mut store = Store::default();
    let down = [CheckResult::fail_now(
        "mount:/srv",
        "the systemd unit is not active",
    )];
    let eval = store.evaluate(&down, &settings, NOW, &redact);
    reporter(NOW).report(&mut store, &eval);
    let sent = bench.notify.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, Level::Alert(crate::notify::Why::DataAtRisk));
    assert_eq!(sent[0].1, "Monitoring: mount /srv");
    assert!(
        sent[0].2.contains(
            "⚠️ New\n• Mount /srv\n  The systemd unit is not active\n  since 10.12. 11:38"
        )
    );
    assert!(sent[0].2.starts_with("srv\n"));
    // No reminder before 24 h, one after.
    let eval = store.evaluate(&down, &settings, NOW + 3600, &redact);
    assert!(eval.remind.is_empty());
    let later = NOW + 25 * 3600;
    let eval = store.evaluate(&down, &settings, later, &redact);
    assert_eq!(eval.remind, ["mount:/srv"]);
    reporter(later).report(&mut store, &eval);
    let sent = bench.notify.sent();
    assert!(sent[1].2.contains(
        "Still open (reminder)\n• Mount /srv\n  The systemd unit is not active\n  open for 1 d 1 h"
    ));
    // Recovery.
    let eval = store.evaluate(
        &[CheckResult::ok("mount:/srv")],
        &settings,
        later + 60,
        &redact,
    );
    assert_eq!(eval.recovered, ["mount:/srv"]);
    reporter(later + 60).report(&mut store, &eval);
    let sent = bench.notify.sent();
    assert_eq!(sent[2].0, Level::Info);
    assert_eq!(sent[2].1, "Monitoring: recovered - mount /srv");
    assert_eq!(
        sent[2].2,
        "srv\n\n✅ Solved\n• Mount /srv (problem lasted 1 d 1 h)\n"
    );
    // V-226: remembered for a while, but no longer open.
    assert!(!store.entries()["mount:/srv"].open());
}

#[test]
fn undelivered_alert_is_repeated_and_delivery_failure_backs_off() {
    use crate::notify::{Channel, RecordingNotify};
    let bench = Bench::new();
    let notify = RecordingNotify::new(Channel::None);
    let zone = berlin();
    let settings = Settings::default();
    let reporter = |now| Reporter {
        paths: &bench.paths,
        notify: &notify,
        logger: &bench.logger,
        hostname: "srv",
        zone: &zone,
        now,
    };
    let mut store = Store::default();
    let down = [CheckResult::fail_now("disk:/", "95% used (limit 90%)")];
    let eval = store.evaluate(&down, &settings, NOW, &redact);
    reporter(NOW).report(&mut store, &eval);
    assert_eq!(notify.sent().len(), 1);
    assert_eq!(
        store.entries()["disk:/"].alerted,
        0,
        "not delivered: not alerted"
    );
    assert!(
        bench
            .read("var/lib/axiom/monitor-delivery-failed")
            .starts_with("failed_at=")
    );
    // Within the hour: no new attempt.
    let eval = store.evaluate(&down, &settings, NOW + 300, &redact);
    reporter(NOW + 300).report(&mut store, &eval);
    assert_eq!(notify.sent().len(), 1);
    // After the hour: tried again.
    let eval = store.evaluate(&down, &settings, NOW + 3700, &redact);
    reporter(NOW + 3700).report(&mut store, &eval);
    assert_eq!(notify.sent().len(), 2);
}

#[test]
fn state_file_round_trips_and_skips_malformed_lines() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("monitor-state.tsv");
    std::fs::write(
        &path,
        "a:b\t2\t100\t150\t150\t200\tdetail text\nbroken line\nc:d\tx\t1\t1\t1\t1\t\n",
    )
    .unwrap();
    let (store, malformed) = Store::load(&path);
    assert_eq!(malformed, 2);
    assert_eq!(store.entries().len(), 1);
    store.save(&path).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "a:b\t2\t100\t150\t150\t200\tdetail text\n"
    );
}

#[test]
fn entries_of_vanished_checks_are_dropped_after_a_week() {
    let settings = Settings::default();
    let mut store = Store::default();
    store.evaluate(&[fail("old:check")], &settings, NOW, &redact);
    store.evaluate(&[], &settings, NOW + 600_000, &redact);
    assert_eq!(store.entries().len(), 1);
    store.evaluate(&[], &settings, NOW + 700_000, &redact);
    assert!(store.entries().is_empty());
}

#[test]
fn status_hold_and_release() {
    let bench = Bench::new();
    let zone = berlin();
    let text = monitor::status(&bench.paths, &zone, NOW);
    assert_eq!(
        text,
        "monitor-last-run: never\nmonitor-hold: none\nexpected-load: none\nmonitor-open-problems: none\nundelivered-messages: 0\n"
    );
    let msg = monitor::hold(&bench.paths, &zone, NOW, Some("30")).unwrap();
    assert_eq!(msg, "Monitor alerts are on hold until 2026-12-10 12:08:20.");
    assert!(
        monitor::status(&bench.paths, &zone, NOW)
            .contains("monitor-hold: until 2026-12-10 12:08:20\n")
    );
    assert_eq!(
        monitor::release(&bench.paths).unwrap(),
        "The monitor hold was removed."
    );
    for bad in ["0", "1441", "abc", "012", "123456"] {
        let err = monitor::hold(&bench.paths, &zone, NOW, Some(bad)).unwrap_err();
        assert_eq!(
            err.message(),
            "Usage: axiom monitor hold [MINUTES]; MINUTES must be between 1 and 1440."
        );
    }
    assert!(
        monitor::hold(&bench.paths, &zone, NOW, None)
            .unwrap()
            .ends_with("12:38:20.")
    );
}

#[test]
fn status_lists_open_and_pending_problems() {
    let bench = Bench::new();
    bench.write(
        "var/lib/axiom/monitor-state.tsv",
        "container:db\t3\t1796890000\t1796890100\t1796890100\t1796899000\tnot running\nres:load\t1\t1796899000\t0\t0\t1796899000\thigh\n",
    );
    bench.write("var/lib/axiom/monitor-last-run", "last_run=1796898605\n");
    bench.write(
        "var/lib/axiom/monitor-delivery-failed",
        "failed_at=1796899000\n",
    );
    let text = monitor::status(&bench.paths, &berlin(), NOW);
    assert_eq!(
        text,
        "monitor-last-run: 495s ago\nmonitor-hold: none\nexpected-load: none\nmonitor-open-problems: 1\n  container db since 2026-12-10 09:06: not running\nmonitor-failing-below-threshold: 1\nmonitor-delivery: failed at 2026-12-10 11:36:40; repeating later\nundelivered-messages: 0\n"
    );
}

#[test]
fn status_puts_the_consequences_of_a_missed_nightly_run_below_their_cause() {
    // V-163: seven open problems from one cause are one cause with its
    // consequences, and a run in progress is said to be on its way to fix them.
    let bench = Bench::new();
    bench.write(
        "var/lib/axiom/monitor-state.tsv",
        "run:missed\t3\t1796890000\t1796890100\t1796890100\t1796899000\tno successful nightly run for 51 h\nbackup:manual-borg\t3\t1796890000\t1796890100\t1796890100\t1796899000\tno confirmed local backup for 51 h\nbackup:aio-borg\t3\t1796890000\t1796890100\t1796890100\t1796899000\tno confirmed AIO backup for 51 h\ndisk:/\t3\t1796890000\t1796890100\t1796890100\t1796899000\t93 percent used\n",
    );
    let text = monitor::status(&bench.paths, &berlin(), NOW);
    assert!(text.contains("monitor-open-problems: 4\n"), "{text}");
    assert!(
        text.contains("  run missed since 2026-12-10 09:06: no successful nightly run for 51 h\n    (consequences of the same cause)\n    backup aio-borg since"),
        "{text}"
    );
    assert!(
        text.contains("\n  disk / since"),
        "unrelated stays on top: {text}"
    );
    assert!(!text.contains("\n  backup manual-borg"), "{text}");
    bench.write("var/lib/axiom/active-run", "format = 1\n");
    let text = monitor::status(&bench.paths, &berlin(), NOW);
    assert!(
        text.contains("a run is in progress and may resolve them"),
        "{text}"
    );
}

#[test]
fn a_consequence_of_an_open_cause_gets_no_message_of_its_own() {
    let settings = Settings::default();
    let bench = Bench::new();
    let zone = berlin();
    let mut store = Store::default();
    let report = |store: &mut Store, results: &[CheckResult]| {
        let eval = store.evaluate(results, &settings, NOW, &redact);
        Reporter {
            paths: &bench.paths,
            notify: &bench.notify,
            logger: &bench.logger,
            hostname: "srv",
            zone: &zone,
            now: NOW,
        }
        .report(store, &eval);
    };
    report(
        &mut store,
        &[CheckResult::fail_now(
            "run:missed",
            "no successful nightly run",
        )],
    );
    assert_eq!(bench.notify.sent().len(), 1);
    report(
        &mut store,
        &[
            CheckResult::fail_now("run:missed", "no successful nightly run"),
            CheckResult::fail_now("backup:aio-borg", "no confirmed AIO backup"),
            CheckResult::fail_now("disk:/", "93 percent used"),
        ],
    );
    let sent = bench.notify.sent();
    assert_eq!(sent.len(), 2, "one message for the disk only: {sent:?}");
    assert!(sent[1].2.contains("Space on /") && !sent[1].2.contains("aio-borg"));
    assert!(
        store.entries()["backup:aio-borg"].alerted > 0,
        "counts as reported"
    );
}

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
    })
}

fn run_checks(b: &Bench, started_by_tick: bool) -> Vec<CheckResult> {
    checks::collect(&context(b, NOW, started_by_tick))
}

#[test]
fn the_real_server_is_healthy_and_yields_the_known_checks() {
    let b = server();
    let results = run_checks(&b, false);
    let failing: Vec<_> = results.iter().filter(|r| !r.ok).collect();
    assert!(failing.is_empty(), "{failing:#?}");
    let mut keys: Vec<&str> = results.iter().map(|r| r.key.as_str()).collect();
    keys.sort_unstable();
    keys.dedup();
    // Checks that the Bash version did not have are not in its dry run.
    keys.retain(|k| {
        *k != "apps:deferred"
            && *k != "notify:undelivered"
            && *k != "backup:restore-mount"
            && *k != "backup:coverage"
            && *k != "btrfs:list"
            && !k.starts_with("trend:")
            && !k.starts_with("unanswered:")
    });
    let dry = fixture("axiom-monitor-dry");
    let expected: Vec<&str> = dry
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .filter(|k| k.contains(':'))
        .collect();
    let mut expected = expected;
    // The second repository (V-122) and the tool review (V-309) are gone.
    // And the arrays of mdadm (V-389).
    expected.retain(|k| {
        !matches!(
            *k,
            "borgcheck:manual-borg" | "tools:review" | "raid:mdstat" | "backup:timeshift"
        )
    });
    expected.sort_unstable();
    assert_eq!(keys, expected);
}

#[test]
fn dry_run_lines_are_sorted_and_padded() {
    let lines = checks::dry_run_lines(&[
        CheckResult::fail("b:two", "broken"),
        CheckResult::ok("a:one"),
    ]);
    // Failures come first; the marks are those of every check list.
    assert_eq!(lines[0], format!("[fail] {:<36} broken", "b:two"));
    assert_eq!(lines[1], "[ok]   a:one");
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

#[test]
fn docker_daemon_down_reports_only_the_daemon() {
    let b = server();
    b.runner.route(
        "docker info",
        crate::exec::Output::exited(1, "", "cannot connect"),
    );
    let results = run_checks(&b, false);
    assert_eq!(
        detail(&results, "docker:daemon"),
        "the Docker daemon does not answer"
    );
    assert!(results.iter().all(|r| !r.key.starts_with("container:")));
    assert_eq!(find(&results, "docker:daemon").threshold, Some(1));
}

#[test]
fn container_problems_are_named() {
    let b = server();
    b.runner.route(
        "docker ps --format {{.Names}}",
        crate::exec::Output::exited(0, "caddy\n", ""),
    );
    // The first run that sees the AIO core down only starts the clock (V-179).
    let results = run_checks(&b, false);
    assert!(find(&results, "container:nextcloud-aio-apache").ok);
    assert!(b.dir.path().join("var/lib/axiom/aio-core-down").is_file());
    // Fifteen minutes later, with no maintenance in between, it alerts at once.
    let later = checks::collect(&context(&b, NOW + 900, false));
    assert_eq!(
        detail(&later, "container:nextcloud-aio-apache"),
        "the container is not running (for 15 minutes)"
    );
    assert_eq!(
        find(&later, "container:nextcloud-aio-apache").threshold,
        Some(1)
    );
    // Running again: the clock is reset.
    b.runner.route(
        "docker ps --format {{.Names}}",
        crate::exec::Output::exited(
            0,
            "caddy\nnextcloud-aio-mastercontainer\nnextcloud-aio-apache\nnextcloud-aio-nextcloud\nnextcloud-aio-database\n",
            "",
        ),
    );
    let healed = checks::collect(&context(&b, NOW + 1000, false));
    assert!(find(&healed, "container:nextcloud-aio-apache").ok);
    assert!(!b.dir.path().join("var/lib/axiom/aio-core-down").exists());
}

#[test]
fn inspect_states_restarting_unhealthy_and_stopped() {
    let b = server();
    let inspect = "/a|restarting|none|always\n/b|running|unhealthy|always\n/c|exited|none|unless-stopped\n/d|exited|none|no\n/e|paused|none|no\n/f|weird|none|no\n/nextcloud-aio-memories|exited|none|always\n";
    b.route("docker ps -aq", "1\n2\n3\n4\n5\n6\n7\n8\n");
    b.route(
        "docker inspect --format {{.Name}}|{{.State.Status}}|{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}|{{.HostConfig.RestartPolicy.Name}} 1 2 3 4 5 6 7 8",
        inspect,
    );
    let results = run_checks(&b, false);
    assert_eq!(detail(&results, "container:a"), "restart loop");
    assert_eq!(
        detail(&results, "container:b"),
        "running, but its health check reports unhealthy"
    );
    assert_eq!(detail(&results, "container:c"), "stopped (exited)");
    assert!(
        results.iter().all(|r| r.key != "container:d"),
        "no restart policy: not monitored"
    );
    assert_eq!(detail(&results, "container:e"), "paused");
    assert_eq!(
        detail(&results, "container:f"),
        "unexpected container state: weird"
    );
    assert!(
        results
            .iter()
            .all(|r| r.key != "container:nextcloud-aio-memories")
    );
    assert_eq!(
        detail(&results, "docker:container-details"),
        "Docker returned details for 7 of 8 containers"
    );
}

#[test]
fn stack_without_running_service_fails() {
    let b = server();
    b.runner.route(
        "docker compose -f /opt/docker/mariadb/compose.yml ps --services --status running",
        crate::exec::Output::exited(0, "", ""),
    );
    let results = run_checks(&b, false);
    assert_eq!(
        detail(&results, "stack:mariadb"),
        "no service of this managed stack is running"
    );
}

#[test]
fn storage_problems() {
    let b = server();
    let raid = format!("{}/mnt/data-raid", b.dir.path().display());
    b.runner.route(
        &format!("findmnt -rno OPTIONS --target {raid}"),
        crate::exec::Output::exited(0, "ro,noatime\n", ""),
    );
    b.runner.route(
        &format!("df -P {raid}"),
        crate::exec::Output::exited(
            0,
            "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/md0 100 95 5 95% /x\n",
            "",
        ),
    );
    let results = run_checks(&b, false);
    assert_eq!(
        detail(&results, "mount:/mnt/data-raid"),
        "mounted read-only (I/O error?)"
    );
    assert_eq!(
        detail(&results, "disk:/mnt/data-raid"),
        "95% used (limit 90%)"
    );
    assert_eq!(find(&results, "disk:/mnt/data-raid").threshold, Some(1));
}

#[test]
fn resources_load_and_memory() {
    let b = server();
    b.write("proc/loadavg", "9.00 9.00 9.50 1/100 1\n");
    b.write("proc/meminfo", "MemAvailable:  102400 kB\n");
    let results = run_checks(&b, false);
    assert_eq!(
        detail(&results, "res:load"),
        "15 minute load 9.50 on 4 cores, only 100 MB of memory available"
    );
    assert_eq!(
        detail(&results, "res:memory"),
        "only 100 MB of memory are available"
    );
}

#[test]
fn http_and_tls_problems() {
    let b = server();
    let url = "https://cloud.example.org/status.php";
    let prefix = "curl --silent --max-time 10 --connect-timeout 5 --retry 1 --retry-delay 3 --user-agent axiom-monitor --write-out \n%{http_code}";
    b.runner.route(
        &format!("{prefix} {url}"),
        crate::exec::Output::exited(0, "{\"maintenance\":true}\n200", ""),
    );
    b.runner.route(
        &format!("{prefix} https://matrix.example.org/_matrix/client/versions"),
        crate::exec::Output::exited(0, "x\n503", ""),
    );
    b.runner.route(
        &format!("{prefix} https://matrix-auth.example.org/.well-known/openid-configuration"),
        crate::exec::Output::exited(7, "", ""),
    );
    b.runner.route(
        "openssl x509 -noout -enddate",
        crate::exec::Output::exited(0, "notAfter=Dec 20 06:04:16 2026 GMT\n", ""),
    );
    let results = run_checks(&b, false);
    assert_eq!(
        detail(&results, "http:Nextcloud"),
        "Nextcloud: the response does not contain the expected content"
    );
    assert_eq!(
        detail(&results, "http:Matrix"),
        "Matrix: HTTP 503 (expected: 200)"
    );
    assert_eq!(
        detail(&results, "http:Matrix-Auth"),
        "Matrix-Auth: connection refused"
    );
    assert_eq!(
        detail(&results, "tls:cloud.example.org"),
        "the certificate expires in 9 days"
    );
}

#[test]
fn unreadable_certificate_uses_the_default_threshold() {
    let b = server();
    b.runner.route(
        "openssl x509 -noout -enddate",
        crate::exec::Output::exited(1, "", "unable to load"),
    );
    let results = run_checks(&b, false);
    let r = find(&results, "tls:cloud.example.org");
    assert_eq!(r.detail, "the certificate cannot be read");
    assert_eq!(r.threshold, None);
}

#[test]
fn backup_markers_old_or_failed() {
    let b = server();
    b.write(
        "var/lib/axiom/last-nightly",
        "format=1\nfinished_at=1796700000\nstatus=ok\n",
    );
    b.write(
        "var/lib/axiom/last-successful-backup",
        "format=1\ntimestamp=1796700000\n",
    );
    b.write(
        "var/lib/axiom/last-successful-aio-backup",
        "format=1\ntimestamp=9999999999\n",
    );
    let results = run_checks(&b, false);
    assert_eq!(
        detail(&results, "run:missed"),
        "no successful nightly run for 55 h (limit 26 h)"
    );
    assert_eq!(
        detail(&results, "backup:manual-borg"),
        "no confirmed local backup for 55 h"
    );
    assert_eq!(
        detail(&results, "backup:aio-borg"),
        "the AIO backup marker is dated in the future"
    );
    b.write(
        "var/lib/axiom/last-nightly",
        "format=1\nfinished_at=1796868971\nstatus=failed\n",
    );
    let results = run_checks(&b, false);
    assert_eq!(
        detail(&results, "run:missed"),
        "the last nightly run ended with status failed 8 h ago; no successful run since"
    );
}

#[test]
fn a_pause_silences_what_is_old_because_of_it_and_nothing_else() {
    let b = server();
    let old = "format=1\nfinished_at=1796700000\nstatus=ok\n";
    b.write("var/lib/axiom/last-nightly", old);
    b.write(
        "var/lib/axiom/last-successful-backup",
        "format=1\ntimestamp=1796700000\n",
    );
    b.write(
        "var/lib/axiom/last-successful-aio-backup",
        "format=1\ntimestamp=1796700000\n",
    );
    let state = |until: i64, since: &str| {
        b.write(
            "var/lib/axiom/schedule-state",
            &format!(
                "format=1\nnightly|2026-12-09T03:00|1796700000|paused|{until}|{since}|import\n"
            ),
        );
    };
    // Paused: the old run, backups and a missed slot are no alarm.
    state(999_999_999_999, "1796600000");
    let results = run_checks(&b, false);
    for key in ["run:missed", "backup:manual-borg", "backup:aio-borg"] {
        assert!(find(&results, key).ok, "{key}");
    }
    // A failed run is still a failure.
    b.write(
        "var/lib/axiom/last-nightly",
        "format=1\nfinished_at=1796700000\nstatus=failed\n",
    );
    assert!(detail(&run_checks(&b, false), "run:missed").contains("status failed"));
    b.write("var/lib/axiom/last-nightly", old);
    // Just resumed: the next regular run is awaited, counted from the end of the pause.
    state(NOW - 3600, "1796600000");
    assert!(find(&run_checks(&b, false), "run:missed").ok);
    // Long after the pause the old record is an alarm again.
    state(NOW - 30 * 3600, "1796600000");
    assert!(detail(&run_checks(&b, false), "run:missed").contains("no successful nightly run"));
}

#[test]
fn a_full_repository_check_is_no_age_for_the_backups() {
    // V-150: the days a data verification holds the repository are not a
    // reason to alarm, neither during it nor just after it.
    let b = server();
    let old = "format=1\nfinished_at=1796700000\nstatus=ok\n";
    b.write("var/lib/axiom/last-nightly", old);
    b.write(
        "var/lib/axiom/last-successful-backup",
        "format=1\ntimestamp=1796700000\n",
    );
    b.write(
        "var/lib/axiom/last-successful-aio-backup",
        "format=1\ntimestamp=1796700000\n",
    );
    let pid = std::process::id();
    b.write(&format!("proc/{pid}/stat"), "x");
    b.write(
        "run/axiom/borg-full-check",
        &format!("pid={pid}\nstarted=1796600000\nexpected_end=1797000000\n"),
    );
    let results = run_checks(&b, false);
    for key in ["run:missed", "backup:manual-borg", "backup:aio-borg"] {
        assert!(find(&results, key).ok, "during: {key}");
    }
    std::fs::remove_file(b.dir.path().join("run/axiom/borg-full-check")).unwrap();
    b.write(
        "var/lib/axiom/borg-hold-end",
        &format!("ended={}\n", NOW - 600),
    );
    let results = run_checks(&b, false);
    for key in ["run:missed", "backup:manual-borg", "backup:aio-borg"] {
        assert!(find(&results, key).ok, "ten minutes after: {key}");
    }
    b.write(
        "var/lib/axiom/borg-hold-end",
        &format!("ended={}\n", NOW - 100 * 3600),
    );
    assert!(!find(&run_checks(&b, false), "run:missed").ok, "long after");
}

#[test]
fn reboot_pending_with_marker_still_present() {
    let b = server();
    b.write(
        "var/lib/axiom/last-nightly",
        "format=1\nfinished_at=1796890000\nstatus=reboot-pending\n",
    );
    b.write("var/lib/axiom/planned-reboot", "x\n");
    let results = run_checks(&b, false);
    assert!(
        detail(&results, "run:missed")
            .starts_with("the nightly run requested a reboot 151 min ago")
    );
}

#[test]
fn borg_check_and_offsite_problems() {
    let b = server();
    b.write(
        "var/lib/axiom/borg-check-aio-borg",
        "status=failed\nfinished_at=1796890000\n",
    );
    b.write("var/lib/axiom/last-offsite-pull", "served_at=1796000000\n");
    let results = run_checks(&b, false);
    assert!(
        detail(&results, "borgcheck:aio-borg")
            .starts_with("the last repository check failed 2 h ago")
    );
    assert!(
        detail(&results, "offsite:pull")
            .starts_with("the Pi has not pulled for 249 h (limit 72 h)")
    );
}

#[test]
fn tick_problems_and_missing_status() {
    let b = server();
    b.write(
        "run/axiom/tick-status",
        "format=1\nlast_tick=1796898000\nstate=overrun\noverrun=a tick took 75 s (limit 20 s)\n",
    );
    b.write(
        "var/lib/axiom/schedule-state",
        "format=1\nnightly|2026-12-10T03:00|1796868001|missed|\nborg-check|2026-12-10T11:38|1796899081|started|\n",
    );
    let results = run_checks(&b, false);
    assert_eq!(
        detail(&results, "tick:heartbeat"),
        "the tick last ran 18 min ago (axiom-tick.timer stopped or disabled?)"
    );
    assert_eq!(
        detail(&results, "tick:state"),
        "a tick took 75 s (limit 20 s)"
    );
    assert!(
        detail(&results, "schedule:nightly")
            .starts_with("the slot 2026-12-10T03:00 of nightly was missed")
    );
    assert!(find(&results, "schedule:borg-check").ok);
    assert!(results.iter().all(|r| !r.key.starts_with("script:")));
    // V-304: a script that should run and cannot.
    b.write("opt/scripts/bad.sh", "# axiom: time=x\n");
    b.write("opt/scripts/my_lib.sh", "true\n");
    b.write("var/lib/axiom/script-state-gone", "format=1\nstatus=ok\n");
    let results = run_checks(&b, false);
    assert!(detail(&results, "script:bad").contains("bad '# axiom:' line"));
    assert!(detail(&results, "script:gone").contains("is gone"));
    assert!(results.iter().all(|r| r.key != "script:my_lib"));
    std::fs::remove_file(b.dir.path().join("run/axiom/tick-status")).unwrap();
    let results = run_checks(&b, false);
    assert!(detail(&results, "tick:heartbeat").starts_with("the tick has not run since the boot"));
}

/// The incident of 2026-12-27: started by the schedule, never run.
#[test]
fn a_start_that_no_job_answered_is_reported_with_the_cron_line() {
    let b = server();
    let note = |age: i64| b.write("run/axiom/unanswered-nightly", &format!("{}\n", NOW - age));
    b.write(
        "var/log/axiom/cron.log",
        "Failed to start transient scope unit: Unit axiom-job-nightly.scope was already loaded.\n\n",
    );
    note(60);
    assert!(find(&run_checks(&b, false), "unanswered:nightly").ok);
    note(900);
    let results = run_checks(&b, false);
    let detail = detail(&results, "unanswered:nightly");
    assert!(
        detail.starts_with("the tick started nightly at "),
        "{detail}"
    );
    assert!(detail.ends_with("was already loaded."), "{detail}");
}

#[test]
fn run_marker_stale_and_active() {
    let b = server();
    let marker = |status: &str, pid: u32, started: i64| {
        format!(
            "format = 1\nrun_id = \"r\"\nboot_id = \"unknown\"\npid = {pid}\nstarted_at = {started}\nphase = \"backup\"\nstatus = \"{status}\"\n"
        )
    };
    b.write(
        "var/lib/axiom/active-run",
        &marker("incomplete", 1, NOW - 100),
    );
    let results = run_checks(&b, false);
    // Fresh stale marker: recovery gets time (the file time is "now").
    assert!(find(&results, "run:unfinished").ok);
    // An active run beyond the limit.
    b.write("proc/4242/stat", "x");
    b.write(
        "var/lib/axiom/active-run",
        &marker("running", 4242, NOW - 50_000),
    );
    let results = run_checks(&b, false);
    assert!(find(&results, "run:unfinished").ok);
    assert!(
        detail(&results, "run:duration")
            .starts_with("a run has been active for 833 min (usual: 720 min at most;")
    );
}

#[test]
fn tick_started_monitor_reports_the_missing_cron_line() {
    let b = server();
    let results = run_checks(&b, true);
    assert!(detail(&results, "monitor:timer").starts_with("no monitor run for 30 minutes"));
}

#[test]
fn invalid_monitor_list_is_reported_with_threshold_one() {
    let b = server();
    b.write("etc/axiom/config.toml", "[monitor]\nbogus = 1\n");
    let results = run_checks(&b, false);
    let r = find(&results, "monitor:list");
    assert_eq!(r.threshold, Some(1));
    assert!(
        r.detail
            .ends_with("config.toml: monitor.bogus: unknown key")
    );
}

// --- the run -----------------------------------------------------------------

fn run_once(b: &Bench, now: i64, aio: monitor::AioState) -> monitor::Outcome {
    let ctx = context(b, now, false);
    let locks = crate::lock::Locks::open(b.paths.lock_dir()).unwrap();
    monitor::run(&ctx, &locks, &b.notify, &b.logger, &|| aio).unwrap()
}

#[test]
fn healthy_run_records_state_and_stays_silent() {
    let b = server();
    b.write("proc/uptime", "116249.21 400202.95\n");
    let outcome = run_once(&b, NOW, monitor::AioState::Other);
    assert!(matches!(outcome, monitor::Outcome::Checked(e) if e == monitor::Evaluation::default()));
    assert!(b.notify.sent().is_empty());
    assert_eq!(
        b.read("var/lib/axiom/monitor-last-run"),
        format!("last_run={NOW}\n")
    );
    assert_eq!(b.read("var/lib/axiom/monitor-state.tsv"), "");
    assert_eq!(
        b.read("run/axiom/monitor-heartbeat"),
        format!("started={NOW}\n")
    );
}

#[test]
fn run_alerts_after_two_failing_runs_then_recovers() {
    let b = server();
    b.write("proc/uptime", "116249.21 400202.95\n");
    b.route_exit("systemctl is-active --quiet cron", 3, "");
    let tick = |now: i64| {
        b.write(
            "run/axiom/tick-status",
            &format!("format=1\nlast_tick={now}\nstate=ok\n"),
        )
    };
    tick(NOW);
    run_once(&b, NOW, monitor::AioState::Other);
    assert!(
        b.notify.sent().is_empty(),
        "first failure: below the threshold"
    );
    assert!(
        b.read("var/lib/axiom/monitor-state.tsv")
            .starts_with("service:cron\t1\t")
    );
    tick(NOW + 300);
    run_once(&b, NOW + 300, monitor::AioState::Other);
    let sent = b.notify.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1, "Monitoring: service cron");
    assert!(
        b.read("var/lib/axiom/monitor-state.tsv")
            .starts_with(&format!("service:cron\t2\t{NOW}\t{}", NOW + 300))
    );
    b.route("systemctl is-active --quiet cron", "");
    tick(NOW + 600);
    run_once(&b, NOW + 600, monitor::AioState::Other);
    // V-209: a short problem leaves no message of its own; the next nightly
    // report names it.
    let sent = b.notify.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(
        b.read("var/lib/axiom/monitor-state.tsv")
            .ends_with(&format!("\t{}\n", NOW + 600)),
        "remembered as recovered (V-226)"
    );
    let digest = monitor::digest::take(&b.paths);
    assert!(digest.starts_with("service cron ("), "{digest}");
}

#[test]
fn a_problem_of_more_than_a_day_gets_its_own_recovery_message() {
    let b = server();
    b.write("proc/uptime", "116249.21 400202.95\n");
    b.route_exit("systemctl is-active --quiet cron", 3, "");
    let tick = |now: i64| {
        b.write(
            "run/axiom/tick-status",
            &format!("format=1\nlast_tick={now}\nstate=ok\n"),
        )
    };
    tick(NOW);
    run_once(&b, NOW, monitor::AioState::Other);
    tick(NOW + 300);
    run_once(&b, NOW + 300, monitor::AioState::Other);
    b.route("systemctl is-active --quiet cron", "");
    let later = NOW + 90_000;
    tick(later);
    run_once(&b, later, monitor::AioState::Other);
    let sent = b.notify.sent();
    assert!(
        sent.iter()
            .any(|m| m.1 == "Monitoring: recovered - service cron"),
        "{sent:?}"
    );
    assert_eq!(monitor::digest::take(&b.paths), "");
}

#[test]
fn quiet_reasons_in_order() {
    let b = server();
    b.write("proc/uptime", "116249.21 400202.95\n");
    let quiet = |aio| match run_once(&b, NOW, aio) {
        monitor::Outcome::Quiet(reason) | monitor::Outcome::Focused(reason, _) => Some(reason),
        _ => None,
    };
    // hold
    monitor::hold(&b.paths, &berlin(), NOW, Some("10")).unwrap();
    assert_eq!(
        quiet(monitor::AioState::Other).unwrap(),
        "on hold until 2026-12-10 11:48:20"
    );
    monitor::release(&b.paths).unwrap();
    // boot grace
    b.write("proc/uptime", "100.00 100.00\n");
    assert_eq!(
        quiet(monitor::AioState::Other).unwrap(),
        "grace period after boot"
    );
    b.write("proc/uptime", "116249.21 400202.95\n");
    // AIO busy: quiet, bounded to 8 h, unknown changes nothing, other resets
    assert_eq!(
        quiet(monitor::AioState::Busy).unwrap(),
        "Nextcloud AIO reports busy"
    );
    assert_eq!(
        b.read("var/lib/axiom/monitor-aio-quiet-since"),
        format!("since={NOW}\n")
    );
    b.write(
        "var/lib/axiom/monitor-aio-quiet-since",
        &format!("since={}\n", NOW - 30_000),
    );
    b.write("var/lib/axiom/monitor-maintenance-seen", "");
    let old =
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(u64::try_from(NOW).unwrap() - 7_200);
    std::fs::File::options()
        .write(true)
        .open(b.dir.path().join("var/lib/axiom/monitor-maintenance-seen"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    assert!(
        quiet(monitor::AioState::Busy).is_none(),
        "busy for more than 8 h: checks run again"
    );
    assert!(quiet(monitor::AioState::Other).is_none());
    assert_eq!(b.read("var/lib/axiom/monitor-aio-quiet-since"), "");
}

#[test]
fn aio_is_inspected_only_when_nothing_earlier_keeps_the_monitor_quiet() {
    let b = server();
    let asked = std::cell::Cell::new(0);
    let run = |now| {
        let ctx = context(&b, now, false);
        let locks = crate::lock::Locks::open(b.paths.lock_dir()).unwrap();
        monitor::run(&ctx, &locks, &b.notify, &b.logger, &|| {
            asked.set(asked.get() + 1);
            monitor::AioState::Other
        })
        .unwrap()
    };
    b.write("proc/uptime", "100.00 100.00\n");
    assert!(matches!(run(NOW), monitor::Outcome::Quiet(_)));
    monitor::hold(&b.paths, &berlin(), NOW, Some("10")).unwrap();
    b.write("proc/uptime", "116249.21 400202.95\n");
    assert!(matches!(run(NOW), monitor::Outcome::Quiet(_)));
    assert_eq!(asked.get(), 0, "boot grace and hold come first");
    monitor::release(&b.paths).unwrap();
    assert!(matches!(run(NOW), monitor::Outcome::Checked(_)));
    assert_eq!(asked.get(), 1);
}

#[test]
fn active_run_and_maintenance_grace_keep_the_monitor_quiet() {
    let b = server();
    b.write("proc/uptime", "116249.21 400202.95\n");
    b.write("proc/4242/stat", "x");
    b.write(
        "var/lib/axiom/active-run",
        &format!("format = 1\nrun_id = \"r\"\nboot_id = \"unknown\"\npid = 4242\nstarted_at = {}\nphase = \"backup\"\nstatus = \"running\"\n", NOW - 600),
    );
    let outcome = run_once(&b, NOW, monitor::AioState::Other);
    assert!(
        matches!(&outcome, monitor::Outcome::Focused(reason, _)
            if reason == "a maintenance run is active (status=running, phase=backup)"),
        "{outcome:?}"
    );
    assert_eq!(
        b.read("var/lib/axiom/monitor-last-run"),
        format!("last_run={NOW}\n")
    );
    // The run ended; the services-related checks stay quiet for the grace
    // period, then everything is checked.
    std::fs::remove_file(b.dir.path().join("var/lib/axiom/active-run")).unwrap();
    let outcome = run_once(&b, NOW, monitor::AioState::Other);
    assert!(
        matches!(&outcome, monitor::Outcome::Focused(reason, _)
            if reason == "grace period after maintenance"),
        "{outcome:?}"
    );
}

#[test]
fn a_failure_that_maintenance_does_not_explain_is_still_checked() {
    // V-189: an active run or AIO busy (up to 8 h) silenced every check; a
    // full disk in that time was reported by nobody. The stopped
    // containers stay quiet, the disk does not.
    let b = server();
    b.write("proc/uptime", "116249.21 400202.95\n");
    let raid = b.dir.path().join("mnt/data-raid").display().to_string();
    b.route(
        &format!("df -P {raid}"),
        "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sdb 100 99 1 99% /x\n",
    );
    b.write(
        "var/lib/axiom/active-run",
        &format!("format = 1\nrun_id = \"r\"\nboot_id = \"unknown\"\npid = 4242\nstarted_at = {}\nphase = \"backup\"\nstatus = \"running\"\n", NOW - 600),
    );
    b.write("proc/4242/stat", "x");
    let outcome = run_once(&b, NOW, monitor::AioState::Other);
    assert!(
        matches!(outcome, monitor::Outcome::Focused(..)),
        "{outcome:?}"
    );
    let state = b.read("var/lib/axiom/monitor-state.tsv");
    assert!(state.contains("disk:"), "{state}");
    assert!(!state.contains("container:"), "{state}");
    assert!(!state.contains("docker:"), "{state}");
}

#[test]
fn second_monitor_run_is_skipped_while_the_lock_is_held() {
    let b = server();
    let locks = crate::lock::Locks::open(b.paths.lock_dir()).unwrap();
    let _held = locks
        .acquire(
            "monitor",
            crate::lock::Mode::Exclusive,
            std::time::Duration::ZERO,
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        run_once(&b, NOW, monitor::AioState::Other),
        monitor::Outcome::Skipped
    );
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

#[test]
fn a_blocked_check_is_reported_as_hang_after_the_deadline() {
    let b = server();
    let mut ctx = Arc::try_unwrap(context(&b, NOW, false)).ok().unwrap();
    ctx.runner = Arc::new(Hanging(b.runner.clone()));
    ctx.deadline = std::time::Duration::from_millis(500);
    let started = std::time::Instant::now();
    let results = checks::collect(&Arc::new(ctx));
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(
        detail(&results, "hang:docker"),
        "the check did not finish within 0s (blocked file system or Docker?)"
    );
    assert_eq!(find(&results, "hang:docker").threshold, Some(1));
    assert!(
        results.iter().any(|r| r.ok),
        "the other checks still report"
    );
}

#[test]
fn toml_monitor_tables_are_read_and_checked() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "[monitor]\ncontainers = [\"db\"]\nservices = [\"crowdsec\"]\nignore_container = \"^tmp-\"\n\n[[monitor.http]]\nname = \"Web\"\nurl = \"https://a.example/x\"\ncodes = [200, 301]\npattern = \"ok.*\"\n",
    )
    .unwrap();
    let list = MonitorList::from_config(&path);
    assert_eq!(list.problem, None);
    assert_eq!(list.http[0].codes, ["200", "301"]);
    assert_eq!(list.containers, ["db"]);
    assert_eq!(list.services, ["crowdsec"]);
    assert!(list.ignore_containers.unwrap().is_match("tmp-1"));
    for (text, problem) in [
        (
            "[monitor]\ncontainers = [\"-x\"]",
            "monitor.containers[1]: invalid container entry",
        ),
        (
            "[monitor]\nservices = [\"a b\"]",
            "monitor.services[1]: invalid service entry",
        ),
        (
            "[monitor]\nignore_container = \"(\"",
            "monitor.ignore_container: invalid regular expression",
        ),
        (
            "[monitor]\n[[monitor.http]]\nname = \"n\"\nurl = \"https://a\"\ncodes = [20]",
            "monitor.http[1]: invalid http entry",
        ),
        (
            "[monitor]\n[[monitor.http]]\nname = \"n\"\nurl = \"https://a\"\npattern = \"(\"",
            "monitor.http[1]: invalid regular expression",
        ),
        ("[monitor]\nother = 1", "monitor.other: unknown key"),
        (
            "[monitor]\ncontainers = \"db\"",
            "monitor.containers must be an array of strings",
        ),
        ("= broken", "not valid TOML: "),
    ] {
        std::fs::write(&path, text).unwrap();
        let found = MonitorList::from_config(&path).problem.unwrap_or_default();
        assert!(found.starts_with(problem), "{text}: {found}");
    }
    std::fs::write(&path, "").unwrap();
    assert_eq!(MonitorList::from_config(&path).problem, None);
    assert!(
        MonitorList::from_config(&dir.path().join("none.toml"))
            .problem
            .is_some()
    );
}

// --- gaps found by the mutation run (2026-12-12) ---------------------------

#[test]
fn inode_usage_over_the_limit_fails_and_a_file_system_without_inodes_is_fine() {
    let b = server();
    let raid = format!("{}/mnt/data-raid", b.dir.path().display());
    let backup = format!("{}/mnt/data-backup", b.dir.path().display());
    b.runner.route(
        &format!("df -Pi {raid}"),
        crate::exec::Output::exited(
            0,
            "Filesystem Inodes IUsed IFree IUse% Mounted on\n/dev/md0 100 90 10 90% /x\n",
            "",
        ),
    );
    b.runner.route(
        &format!("df -Pi {backup}"),
        crate::exec::Output::exited(
            0,
            "Filesystem Inodes IUsed IFree IUse% Mounted on\n/dev/sdb1 0 0 0 - /y\n",
            "",
        ),
    );
    let results = run_checks(&b, false);
    assert_eq!(
        detail(&results, "inodes:/mnt/data-raid"),
        "90% of the inodes are used"
    );
    assert!(find(&results, "inodes:/mnt/data-backup").ok);
}

#[test]
fn the_inode_format_helpers_read_the_fifth_field_of_the_second_line() {
    use super::checks::system::{df_has_no_inodes, df_percent};
    let btrfs = "Filesystem Inodes IUsed IFree IUse% Mounted on\n/dev/sdb1 0 0 0 - /y\n";
    let ext4 = "Filesystem Inodes IUsed IFree IUse% Mounted on\n/dev/md0 100 12 88 12% /x\n";
    assert!(df_has_no_inodes(btrfs));
    assert!(!df_has_no_inodes(ext4));
    assert!(!df_has_no_inodes(""));
    assert_eq!(df_percent(ext4), Some(12));
    assert_eq!(df_percent(btrfs), None);
}

#[test]
fn never_ran_passes_only_in_the_first_days_after_the_installation() {
    let mut results = vec![
        CheckResult::not_yet(
            "backup:manual-borg",
            "no confirmed local backup is recorded",
        ),
        CheckResult::fail_now("disk:/", "95% used"),
        CheckResult::ok("docker:daemon"),
    ];
    assert_eq!(checks::apply_fresh_grace(&mut results, NOW, NOW + 3600), 1);
    assert!(results[0].ok && results[0].detail.is_empty());
    assert!(!results[1].ok, "a real problem is never graced");

    let mut later = vec![CheckResult::not_yet("borgcheck:x", "never recorded")];
    assert_eq!(
        checks::apply_fresh_grace(&mut later, NOW, NOW + checks::FRESH_GRACE),
        0,
        "after the grace period it is a problem"
    );
    assert!(!later[0].ok);
}

#[test]
fn the_consequences_of_a_docker_failure_stand_below_their_cause() {
    let settings = Settings::default();
    let bench = Bench::new();
    let zone = berlin();
    let mut store = Store::default();
    let down = [
        CheckResult::fail_now("docker:daemon", "the Docker daemon does not answer"),
        CheckResult::fail_now("stack:caddy", "no service running"),
        CheckResult::fail_now("http:cloud", "no answer"),
        CheckResult::fail_now("disk:/", "95% used"),
    ];
    let eval = store.evaluate(&down, &settings, NOW, &redact);
    Reporter {
        paths: &bench.paths,
        notify: &bench.notify,
        logger: &bench.logger,
        hostname: "srv",
        zone: &zone,
        now: NOW,
    }
    .report(&mut store, &eval);
    let sent = bench.notify.sent();
    assert_eq!(sent.len(), 1, "one message");
    assert!(
        sent[0].1.contains("docker daemon") && sent[0].1.contains("disk /"),
        "{}",
        sent[0].1
    );
    assert!(!sent[0].1.contains("stack"), "{}", sent[0].1);
    assert!(
        sent[0]
            .2
            .contains("Also because of it: stack caddy, http cloud"),
        "{}",
        sent[0].2
    );
    assert!(
        !sent[0].2.contains("  - stack caddy"),
        "no entry of its own: {}",
        sent[0].2
    );
}

#[test]
fn without_a_failing_root_cause_nothing_is_bundled() {
    let settings = Settings::default();
    let bench = Bench::new();
    let zone = berlin();
    let mut store = Store::default();
    let down = [CheckResult::fail_now("stack:caddy", "no service running")];
    let eval = store.evaluate(&down, &settings, NOW, &redact);
    Reporter {
        paths: &bench.paths,
        notify: &bench.notify,
        logger: &bench.logger,
        hostname: "srv",
        zone: &zone,
        now: NOW,
    }
    .report(&mut store, &eval);
    assert!(bench.notify.sent()[0].2.contains("• Stack caddy\n"));
}

#[test]
fn a_storage_node_is_checked_for_what_a_pi_keeps_and_not_for_services() {
    let b = server();
    let mut ctx = std::sync::Arc::try_unwrap(context(&b, NOW, false))
        .ok()
        .unwrap();
    ctx.options.roles = crate::roles::Roles::of(&[crate::roles::Role::Storage]);
    b.write(
        "var/lib/axiom/last-pi-pull",
        &format!("status=failed\nfinished_at={}\n", NOW - 7200),
    );
    b.write("run/reboot-required", "");
    let results = checks::collect(&std::sync::Arc::new(ctx));
    let keys: Vec<&str> = results.iter().map(|r| r.key.as_str()).collect();
    for key in ["docker:daemon", "offsite:pull", "backup:manual"] {
        assert!(!keys.contains(&key), "{key}: {keys:?}");
    }
    assert!(detail(&results, "pi:pull").starts_with("the last pull failed 2 h ago"));
    // V-263: a due restart needs a person on site; it is no finding.
    assert!(!keys.contains(&"pi:reboot-required"), "{keys:?}");
    // V-311: no Docker there.
    assert!(!keys.contains(&"service:docker"), "{keys:?}");
    assert!(keys.contains(&"service:cron") && keys.contains(&"service:ssh"));
}

#[test]
fn load_needs_its_minutes_and_a_marked_phase_doubles_the_limit() {
    let b = server();
    let strained = "MemAvailable: 4000000 kB\nSwapTotal: 8000000 kB\nSwapFree: 500000 kB\n";
    b.write("proc/meminfo", strained);
    b.write("proc/loadavg", "9.00 9.00 9.50 1/100 1\n");
    let results = run_checks(&b, false);
    // 30 minutes at one run per 10 minutes: three runs, not the default two.
    assert_eq!(find(&results, "res:load").threshold, Some(3));
    let zone = TimeZone::get("Europe/Berlin").unwrap();
    super::expect::set(&b.paths, &zone, NOW, "3w", "photo import").unwrap();
    // 9.5 is above 8 but within twice the limit: expected, no alarm.
    assert!(find(&run_checks(&b, false), "res:load").ok);
    assert!(super::status(&b.paths, &zone, NOW).contains("expected-load: until"));
    assert!(super::status(&b.paths, &zone, NOW).contains("(photo import)"));
    // Far above even that: an alarm in spite of the phase.
    b.write("proc/loadavg", "17.00 17.00 17.50 1/100 1\n");
    assert!(
        detail(&run_checks(&b, false), "res:load").contains("above even the expected load phase")
    );
    // The phase ends by itself and by hand.
    b.write("proc/loadavg", "9.00 9.00 9.50 1/100 1\n");
    assert!(super::expect::active(&b.paths, NOW + 22 * 86_400).is_none());
    super::expect::clear(&b.paths).unwrap();
    // V-157 (5): the machine suffering is an alarm, working hard is not.
    assert_eq!(
        detail(&run_checks(&b, false), "res:load"),
        "15 minute load 9.50 on 4 cores, swap 93 percent used"
    );
    b.write("proc/meminfo", "MemAvailable: 4000000 kB\n");
    assert!(find(&run_checks(&b, false), "res:load").ok, "load alone");
    assert!(super::expect::set(&b.paths, &zone, NOW, "100d", "").is_err());
}

#[test]
fn a_run_that_is_still_active_after_the_warning_time_is_reported() {
    let b = server();
    let marker = |started: i64| {
        format!(
            "format = 1\nrun_id = \"r\"\nboot_id = \"unknown\"\npid = 4242\nstarted_at = {started}\nphase = \"backup\"\nstatus = \"running\"\n"
        )
    };
    b.write("proc/4242/stat", "x");
    // NOW is 11:58: a run from 03:00 is still active after 08:00.
    b.write("var/lib/axiom/active-run", &marker(NOW - 32_000));
    let text = detail(&run_checks(&b, false), "run:duration");
    assert!(text.contains("still active after 08:00"), "{text}");
    // A run started after 08:00 is not late.
    b.write("var/lib/axiom/active-run", &marker(NOW - 3_000));
    assert!(find(&run_checks(&b, false), "run:duration").ok);
}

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

#[test]
fn versions_report_what_each_scheme_asks_for_and_ignore_pre_releases() {
    let b = versions_server();
    let results = run_checks(&b, false);
    assert!(find(&results, "versions:files").ok);
    let immich = detail(&results, "versions:immich:update");
    assert!(immich.contains("3.0.0 is out (running 2.4.1"), "{immich}");
    assert!(immich.contains("releases/tag/v3.0.0"), "{immich}");
    // The release candidate is not "newest": 1.121.0 is.
    let synapse = detail(&results, "versions:synapse:update");
    assert!(
        synapse.contains("1.121.0 is out (running 1.120.2"),
        "{synapse}"
    );
    // Postgres 17 to 18 would be major, but the server runs 17 and 18 exists: reported.
    assert!(!find(&results, "versions:postgres:update").ok);
    assert!(find(&results, "versions:postgres:fetch").ok);
    // Nothing is fetched twice within a day.
    let fetches = |b: &Bench| {
        b.runner
            .calls()
            .iter()
            .filter(|c| {
                c.program == "curl"
                    && ["releases", "hub.docker.com"]
                        .iter()
                        .any(|w| c.display().contains(w))
            })
            .count()
    };
    let before = fetches(&b);
    assert_eq!(before, 4);
    run_checks(&b, false);
    assert_eq!(fetches(&b), before);
}

#[test]
fn versions_are_quiet_when_nothing_new_matches_and_silent_when_a_fetch_fails() {
    let b = versions_server();
    // Same major, same minor: nothing to report for these schemes.
    b.runner.route(
        "docker inspect --type container --format {{.Config.Image}} immich_server",
        crate::exec::Output::exited(0, "ghcr.io/immich-app/immich-server:v3.1.0\n", ""),
    );
    b.runner.route(
        "docker inspect --type container --format {{.Config.Image}} synapse",
        crate::exec::Output::exited(0, "ghcr.io/element-hq/synapse:v1.121.4\n", ""),
    );
    b.runner.route(
        "docker inspect --type container --format {{.Config.Image}} db",
        crate::exec::Output::exited(0, "postgres:18.1\n", ""),
    );
    let results = run_checks(&b, false);
    assert!(find(&results, "versions:immich:update").ok);
    assert!(find(&results, "versions:synapse:update").ok);
    assert!(find(&results, "versions:postgres:update").ok);
    // Fails for a day: silent. After three weeks without success: a finding.
    let c = context(&b, NOW + 2 * 86_400, false);
    b.runner.route_error(
        "curl -fsSL --retry 2 --retry-delay 5 --retry-connrefused --max-time 30 --max-filesize 1048576 -o /dev/null -w %{url_effective} https://github.com/immich-app/immich/releases/latest",
        "no network",
    );
    let results = checks::collect(&c);
    assert!(find(&results, "versions:immich:fetch").ok);
    let c = context(&b, NOW + 23 * 86_400, false);
    let results = checks::collect(&c);
    assert!(
        detail(&results, "versions:immich:fetch").contains("for three weeks"),
        "{results:#?}"
    );
}

#[test]
fn a_broken_versions_file_is_one_finding_and_the_rest_keeps_working() {
    let b = versions_server();
    b.write(
        "etc/axiom/versions.d/bad.toml",
        "[[component]]\nnotify = \"often\"\n",
    );
    let results = run_checks(&b, false);
    assert!(detail(&results, "versions:files").contains("bad.toml"));
    assert!(!find(&results, "versions:immich:update").ok);
}

#[test]
fn version_findings_go_out_on_their_own_and_do_not_mix_with_alarms() {
    use crate::notify::Level;
    let settings = Settings::default();
    let bench = Bench::new();
    let zone = berlin();
    let mut store = Store::default();
    let results = [
        CheckResult::fail_now("disk:/", "95% used"),
        CheckResult::fail_now(
            "versions:immich:update",
            "Immich: 3.0.0 is out (running 2.4.1)",
        ),
        CheckResult::fail_now("versions:synapse:update", "Synapse: 1.121.0 is out"),
    ];
    let eval = store.evaluate(&results, &settings, NOW, &redact);
    let reporter = |now| Reporter {
        paths: &bench.paths,
        notify: &bench.notify,
        logger: &bench.logger,
        hostname: "srv",
        zone: &zone,
        now,
    };
    reporter(NOW).report(&mut store, &eval);
    let sent = bench.notify.sent();
    assert_eq!(sent.len(), 2, "{sent:#?}");
    let alarm = sent.iter().find(|m| m.0.is_alert()).unwrap();
    assert!(!alarm.2.contains("Immich"), "{}", alarm.2);
    let versions = sent.iter().find(|m| m.0 == Level::Versions).unwrap();
    assert!(
        versions.2.contains("Immich") && versions.2.contains("Synapse"),
        "{}",
        versions.2
    );
    assert!(!versions.2.contains("disk"), "{}", versions.2);
    assert_eq!(versions.1, "Versions: immich update, synapse update");
    assert!(versions.2.contains("\nVersions:\n"), "{}", versions.2);
    // V-320: an installed update needs no all-clear.
    let eval = store.evaluate(
        &[CheckResult::ok("versions:immich:update")],
        &settings,
        NOW + 600,
        &redact,
    );
    reporter(NOW + 600).report(&mut store, &eval);
    assert_eq!(bench.notify.sent().len(), 2);
    assert!(!store.entries().contains_key("versions:immich:update"));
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

#[test]
fn a_healthy_backup_disk_is_silent_and_leaves_a_dump() {
    let (b, _) = pi_with_disk();
    let results = pi_results(&b, NOW);
    for key in ["pi:smart", "pi:smart-format", "pi:smart-counters"] {
        assert!(find(&results, key).ok, "{key}");
    }
    let dump =
        std::fs::read_to_string(b.dir.path().join("var/lib/offsite-disk-check/last-dump")).unwrap();
    assert!(dump.contains("disk=mounted\n"), "{dump}");
}

#[test]
fn a_failed_smart_health_and_an_unknown_format_are_reported() {
    let (b, _) = pi_with_disk();
    let failed = crate::testing::json_fixture("pi", "smartctl-j-h-a-d-sat-dev-sda.txt")
        .replace("\"passed\": true", "\"passed\": false")
        .replace("\"passed\":true", "\"passed\":false");
    b.runner.route(
        "smartctl -j -H -A -d sat /dev/sda",
        crate::exec::Output::exited(0, &failed, ""),
    );
    assert!(detail(&pi_results(&b, NOW), "pi:smart").contains("FAILED"));
    let (b, _) = pi_with_disk();
    b.runner.route(
        "smartctl -j -H -A -d sat /dev/sda",
        crate::exec::Output::exited(0, "garbage", ""),
    );
    assert!(detail(&pi_results(&b, NOW), "pi:smart-format").contains("unknown format"));
}

#[test]
fn kept_messages_are_sent_again_and_reported_while_they_wait() {
    let b = server();
    let dir = b.paths.undelivered_dir();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("run1-1.txt"),
        "ALERT: Backup failed\n\nthe disk is full\n",
    )
    .unwrap();
    let results = run_checks(&b, false);
    assert!(
        detail(&results, "notify:undelivered").starts_with("1 message(s) could not be delivered")
    );
    assert_eq!(
        super::undelivered::resend(&b.paths, &b.notify, &b.logger),
        0
    );
    let sent = b.notify.sent();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].1.starts_with("(late) Backup failed"), "{sent:?}");
    assert!(sent[0].2.contains("the disk is full"));
    assert!(!dir.join("run1-1.txt").exists());
    assert!(find(&run_checks(&b, false), "notify:undelivered").ok);
}

#[test]
fn a_configured_archive_that_was_left_out_or_is_old_fails_the_archive_check() {
    use std::fmt::Write as _;
    // V-140: the expectation comes from the configuration, not from what the
    // repository happens to contain.
    let b = server();
    let path = "etc/axiom/config.toml";
    let config = std::fs::read_to_string(b.dir.path().join(path)).unwrap();
    let mut config = config.replacen("targets = [\n]", "targets = [\"/srv\"]", 1);
    for (n, line) in config
        .clone()
        .lines()
        .filter(|l| l.starts_with("file = "))
        .enumerate()
    {
        let _ = write!(
            config,
            "\n[[service]]\nname = \"s{n}\"\ncompose = {}\npaths = [\"/srv/s{n}\"]\n",
            line.trim_start_matches("file = ")
        );
    }
    b.write(path, &config);
    let results = run_checks(&b, false);
    assert_eq!(
        find(&results, "backup:archives").detail,
        "no archive manifest is recorded yet"
    );
    let now = 1_796_890_000;
    b.write(
        "var/lib/axiom/last-backup-archives",
        &format!("format=1\ns0\t{now}\nrest\t{now}\n"),
    );
    // V-370: seen for the first time, so it only waits for its first night.
    let look = |at: i64| {
        monitor::awaited::note(&b.paths, &b.logger, at);
        checks::collect(&context(&b, at, false))
    };
    assert!(find(&look(NOW), "backup:archives").ok);
    let waiting = monitor::awaited::status_line(&b.paths);
    assert!(
        waiting.starts_with("waiting-for-the-first-backup: s1, "),
        "{waiting}"
    );
    // A run that began before that says nothing; one after it left it out.
    let backup = |stamp: &str| {
        b.write(
            "var/lib/axiom/last-successful-backup",
            &format!("format=1\ntimestamp={NOW}\nhostname=h\nrun_id={stamp}-1\n"),
        );
    };
    let local = |at: i64| {
        let at = jiff::Timestamp::from_second(at).unwrap();
        at.to_zoned_datetime(berlin())
            .strftime("%Y%m%dT%H%M%S")
            .to_string()
    };
    backup(&local(NOW - 60));
    assert!(find(&look(NOW + 600), "backup:archives").ok);
    assert!(
        !find(&look(NOW + 37 * 3600), "backup:archives").ok,
        "no backup at all for too long"
    );
    backup(&local(NOW + 60));
    let results = look(NOW + 600);
    let text = detail(&results, "backup:archives");
    assert!(
        text.starts_with("configured archives not saved recently: s1 (never)"),
        "{text}"
    );
    assert!(!text.contains("s0"), "{text}");
}

#[test]
fn an_open_port_that_nobody_wants_is_an_alert() {
    // V-357
    let b = server();
    assert!(run_checks(&b, false).iter().all(|r| r.key != "ports:open"));
    let path = "etc/axiom/config.toml";
    let config = std::fs::read_to_string(b.dir.path().join(path)).unwrap();
    b.write(
        path,
        &format!("{config}\n[web]\nenabled = true\nports = [22, 443]\n"),
    );
    let look = |at: i64| {
        monitor::awaited::note(&b.paths, &b.logger, at);
        checks::collect(&context(&b, at, false))
    };
    assert!(find(&look(NOW), "ports:open").ok, "the Pi looks once a day");
    assert!(detail(&look(NOW + 4 * 86_400), "ports:open").contains("never looked"));
    let seen = |ports: &str| {
        b.write(
            "var/lib/axiom/last-pi-ports",
            &format!("at={NOW} checked=30 {ports}\n"),
        );
    };
    seen("v4=22,443 v6=443");
    assert!(find(&look(NOW + 60), "ports:open").ok);
    assert!(detail(&look(NOW + 4 * 86_400), "ports:open").contains("4 days ago"));
    seen("v4=22,443 v6=443,8080");
    assert_eq!(
        detail(&look(NOW + 60), "ports:open"),
        "open from outside, but not in web.ports: TCP 8080 (IPv6)"
    );
}

#[test]
fn a_pause_of_the_nightly_run_does_not_open_the_archive_check_when_it_ends() {
    use std::fmt::Write as _;
    // V-163: the archive ages are old because the run was postponed; ten
    // minutes after the end of the pause they must not alarm at once.
    let b = server();
    let path = "etc/axiom/config.toml";
    let config = std::fs::read_to_string(b.dir.path().join(path)).unwrap();
    let mut config = config.replacen("targets = [\n]", "targets = [\"/srv\"]", 1);
    for (n, line) in config
        .clone()
        .lines()
        .filter(|l| l.starts_with("file = "))
        .enumerate()
    {
        let _ = write!(
            config,
            "\n[[service]]\nname = \"s{n}\"\ncompose = {}\npaths = [\"/srv/s{n}\"]\n",
            line.trim_start_matches("file = ")
        );
    }
    b.write(path, &config);
    let old = 1_796_700_000;
    let mut manifest = String::from("format=1\nrest\t1796700000\n");
    for n in 0..config.matches("[[service]]").count() {
        let _ = writeln!(manifest, "s{n}\t{old}");
    }
    b.write("var/lib/axiom/last-backup-archives", &manifest);
    let state = |until: i64| {
        b.write(
            "var/lib/axiom/schedule-state",
            &format!(
                "format=1\nnightly|2026-12-09T03:00|1796700000|paused|{until}|1796600000|import\n"
            ),
        );
    };
    state(999_999_999_999);
    assert!(find(&run_checks(&b, false), "backup:archives").ok, "paused");
    state(NOW - 600);
    assert!(
        find(&run_checks(&b, false), "backup:archives").ok,
        "ten minutes after the end of the pause"
    );
    state(NOW - 100 * 3600);
    assert!(
        detail(&run_checks(&b, false), "backup:archives")
            .starts_with("configured archives not saved recently"),
        "long after the pause it alarms again"
    );
}

#[test]
fn a_borg_mount_that_stays_is_reported_by_the_monitor() {
    let b = server();
    let results = run_checks(&b, false);
    assert!(find(&results, "backup:restore-mount").ok);
    b.write(
        "proc/mounts",
        "borgfs /mnt/stand.parts/a fuse.borgfs ro,nosuid 0 0\n",
    );
    let results = run_checks(&b, false);
    let text = detail(&results, "backup:restore-mount");
    assert!(text.contains("/mnt/stand.parts/a"), "{text}");
}

#[test]
fn a_borg_mount_is_an_alert_only_when_it_gets_in_the_way() {
    // V-233: NOW is 11:38 local time, the nightly run starts at 03:00.
    let b = server();
    b.write(
        "proc/mounts",
        "borgfs /mnt/stand.parts/a fuse.borgfs ro,nosuid 0 0\n",
    );
    let conf = crate::tick::conf::Config::file(&b.paths);
    std::fs::create_dir_all(conf.parent().unwrap()).unwrap();
    std::fs::write(conf, "nightly = 03:00\n").unwrap();
    let at = |now: i64| {
        let results = checks::collect(&context(&b, now, false));
        find(&results, "backup:restore-mount").clone()
    };
    let three = NOW + 15 * 3600 + 22 * 60 - 20;
    assert!(at(NOW).quiet_for > 0 && !at(NOW).ok);
    assert!(at(three - 3 * 3600).quiet_for > 0);
    assert_eq!(at(three - 3600).quiet_for, 0);
    // Quiet for as long as it is short, shown all the same.
    let quiet = Bench::new();
    let mut store = Store::default();
    let settings = Settings::default();
    let mount = [at(NOW)];
    for i in 0..144 {
        cycle(&quiet, &mut store, &settings, &mount, NOW + i * 600);
    }
    assert!(quiet.notify.sent().is_empty());
    assert!(store.entries()["backup:restore-mount"].open());
    cycle(&quiet, &mut store, &settings, &mount, NOW + 144 * 600);
    assert_eq!(quiet.notify.sent().len(), 1);
}

#[test]
fn a_job_that_failed_the_last_time_is_reported_until_it_succeeds() {
    let b = server();
    let results = run_checks(&b, false);
    assert!(results.iter().all(|r| !r.key.starts_with("job:")));
    crate::jobresult::record(&b.paths, "borg-check", ended(1, false), NOW - 7200);
    crate::jobresult::record(&b.paths, "previews", ended(0, false), NOW - 60);
    let results = run_checks(&b, false);
    let text = detail(&results, "job:borg-check");
    assert!(
        text.contains("exit code 1") && text.contains(" on 20"),
        "{text}"
    );
    assert!(find(&results, "job:previews").ok);
    crate::jobresult::record(&b.paths, "borg-check", ended(0, false), NOW - 10);
    assert!(find(&run_checks(&b, false), "job:borg-check").ok);
    // V-526: a job that no schedule runs again goes after a day.
    crate::jobresult::record(&b.paths, "boot-recovery", ended(1, false), NOW - 3600);
    assert!(!find(&run_checks(&b, false), "job:boot-recovery").ok);
    crate::jobresult::record(&b.paths, "boot-recovery", ended(1, false), NOW - 90_000);
    let results = run_checks(&b, false);
    assert!(results.iter().all(|r| r.key != "job:boot-recovery"));
}

#[test]
fn a_failed_job_names_its_reason_and_a_repaired_configuration_is_no_failure() {
    // Pi 2026-12-22: "job storage-pull ended with exit code 3" explained
    // nothing; a key had been in config.toml twice while it was edited.
    let b = server();
    let reason =
        "/etc/axiom/config.toml: duplicate key OFFSITE_TARGET in line 4 (already in line 2)";
    let end = |bad_config| crate::jobresult::End {
        code: 3,
        reason: Some(reason),
        bad_config,
        ..Default::default()
    };
    crate::jobresult::record(&b.paths, "storage-pull", end(false), NOW - 60);
    let results = run_checks(&b, false);
    let text = detail(&results, "job:storage-pull");
    assert!(
        text.starts_with("job storage-pull ended with exit code 3 on 20")
            && text.ends_with(&format!(": {reason}")),
        "{text}"
    );
    crate::jobresult::record(&b.paths, "storage-pull", end(true), NOW - 60);
    assert!(find(&run_checks(&b, false), "job:storage-pull").ok);
}

#[test]
fn a_new_version_is_no_problem_in_the_status() {
    // V-320, with the finding of the server of 2026-12-23.
    let b = server();
    let detail = "PostgreSQL: 19.0 is out (running 18, reported at 'major'): https://www.postgresql.org/docs/release/ - PostgreSQL: Release Notes Home";
    b.write(
        "var/lib/axiom/monitor-state.tsv",
        &format!(
            "versions:postgres:update\t9\t{0}\t{0}\t{0}\t{0}\t{detail}\n",
            NOW - 60
        ),
    );
    let text = monitor::status(&b.paths, &berlin(), NOW);
    assert!(text.contains("monitor-open-problems: none\n"), "{text}");
    assert!(
        text.contains("new-versions: 1\n  PostgreSQL: 19.0 is out (running 18, reported at 'major'): https://www.postgresql.org/docs/release/\n"),
        "{text}"
    );
    let lines = checks::dry_run_lines(&[CheckResult::fail_now("versions:x:update", "2 is out")]);
    assert!(lines[0].starts_with("[note]"), "{lines:?}");
}

#[test]
fn a_rare_job_stays_reported_and_a_lost_slot_is_named() {
    // V-316: the scrub runs monthly; its failure was forgotten after a week.
    let b = server();
    b.write("etc/axiom/config.toml", "ROLES = [\"storage-node\"]\n");
    let job = |name: &str, end| {
        crate::jobresult::record(&b.paths, name, end, NOW - 20 * 86_400);
        checks::collect(&context(&b, NOW, false))
            .into_iter()
            .find(|r| r.key == format!("job:{name}"))
    };
    assert!(!job("storage-scrub", ended(1, false)).unwrap().ok);
    assert!(
        job("borg-check", ended(1, false)).is_none(),
        "not planned here"
    );
    let bad = crate::jobresult::End {
        code: 3,
        bad_config: true,
        reason: Some("duplicate key X"),
        ..Default::default()
    };
    b.write("run/axiom/defer-storage-scrub", "100\n");
    assert!(job("storage-scrub", bad).unwrap().ok, "will be made up");
    b.write("run/axiom/defer-storage-scrub", "");
    let lost = job("storage-scrub", bad).unwrap();
    assert!(
        !lost.ok && lost.detail.contains("schedule run storage-scrub"),
        "{lost:?}"
    );
    assert!(job("storage-pull", bad).unwrap().ok, "runs again anyway");
}

#[test]
fn a_check_that_no_longer_exists_is_gone_but_a_hidden_one_stays() {
    // Pi 2026-12-22: pi:reboot-required was still reported after the update
    // that had removed it.
    let tracked = || {
        ["pi:reboot-required", "container:db", "docker:list"]
            .map(str::to_owned)
            .into_iter()
    };
    let ok = [
        CheckResult::ok("docker:daemon"),
        CheckResult::ok("docker:list"),
    ];
    assert_eq!(
        checks::vanished(&ok, tracked()),
        ["pi:reboot-required", "container:db"]
    );
    // Docker does not answer: nothing is known about the containers.
    let down = [CheckResult::fail_now("docker:daemon", "no answer")];
    assert_eq!(checks::vanished(&down, tracked()), ["pi:reboot-required"]);
    for cause in ["hang:docker", "monitor:list"] {
        let blind = [CheckResult::fail_now(cause, "x")];
        assert!(checks::vanished(&blind, tracked()).is_empty(), "{cause}");
    }
}

#[test]
fn a_removed_check_is_closed_without_a_message_by_a_full_run_only() {
    let b = server();
    let file = "var/lib/axiom/monitor-state.tsv";
    let line = format!(
        "pi:reboot-required\t9\t{0}\t{0}\t{0}\t{0}\tdue\n",
        NOW - 7200
    );
    let locks = crate::lock::Locks::open(b.paths.lock_dir()).unwrap();
    let ctx = context(&b, NOW, false);
    let run = |aio: monitor::AioState| {
        b.write(file, &line);
        monitor::run(&ctx, &locks, &b.notify, &b.logger, &|| aio).unwrap();
        b.read(file).contains("pi:reboot-required")
    };
    assert!(run(monitor::AioState::Busy), "maintenance: not looked at");
    let _ = std::fs::remove_file(b.dir.path().join("var/lib/axiom/monitor-maintenance-seen"));
    assert!(!run(monitor::AioState::Other));
    assert!(
        b.notify
            .sent()
            .iter()
            .all(|m| !m.2.contains("reboot-required"))
    );
}

#[test]
fn the_limits_default_to_the_constants_and_ignore_values_out_of_range() {
    use crate::config::{Config, Value as V};
    let none = Limits::from_config(&Config::with_values(vec![]));
    assert_eq!(
        (
            none.backup_max_hours,
            none.tls_min_days,
            none.memory_min_mb,
            none.inode_percent
        ),
        (36, 14, 300, 90)
    );
    let set = Limits::from_config(&Config::with_values(vec![
        ("MONITOR_BACKUP_MAX_HOURS", V::Integer(60)),
        ("MONITOR_TLS_MIN_DAYS", V::Integer(0)),
        ("MONITOR_INODE_PERCENT", V::Integer(85)),
    ]));
    assert_eq!(
        (set.backup_max_hours, set.tls_min_days, set.inode_percent),
        (60, 14, 85)
    );
}

// --- the findings of `health` as checks (V-133) -------------------------------

#[test]
fn open_health_findings_are_checks_and_a_notice_is_not() {
    let b = server();
    b.write(
        "var/lib/axiom/health-state.tsv",
        "smart:sda:pending\tcritical\t1796000000\t1796800000\t3\tAttribute 197 rose from 0 to 8.\nkernel:usb-reset\tnotice\t1796000000\t1796800000\t1\tone reset\nraid:md1\twarning\t1796000000\t1796800000\t2\tThe RAID md1 is inactive.\n",
    );
    let mut results = run_checks(&b, false);
    results.retain(|r| r.key.starts_with("health:"));
    results.sort_by(|a, b| a.key.cmp(&b.key));
    let keys: Vec<(&str, bool)> = results.iter().map(|r| (r.key.as_str(), r.ok)).collect();
    assert_eq!(
        keys,
        [
            ("health:raid:md1", false),
            ("health:smart:sda:pending", false)
        ]
    );
    assert_eq!(
        results[1].detail,
        "critical: Attribute 197 rose from 0 to 8."
    );
    assert_eq!(
        results[1].threshold,
        Some(1),
        "the finding is deduplicated by health itself"
    );
}

#[test]
fn a_finding_that_ended_is_announced_as_recovered_and_a_hung_check_is_not() {
    let settings = Settings::default();
    let mut store = Store::default();
    let failing = [CheckResult::fail_now("health:raid:md1", "warning: down")];
    let eval = store.evaluate(&failing, &settings, NOW, &redact);
    assert_eq!(eval.new, ["health:raid:md1"]);
    let bench = Bench::new();
    let zone = berlin();
    Reporter {
        paths: &bench.paths,
        notify: &bench.notify,
        logger: &bench.logger,
        hostname: "srv",
        zone: &zone,
        now: NOW,
    }
    .report(&mut store, &eval);
    // The finding is gone from the state: the run reports nothing for it.
    let mut results = vec![CheckResult::ok("docker:daemon")];
    checks::close_ended(&mut results, store.entries().keys().cloned());
    assert!(results.iter().any(|r| r.key == "health:raid:md1" && r.ok));
    let eval = store.evaluate(&results, &settings, NOW + 300, &redact);
    assert_eq!(eval.recovered, ["health:raid:md1"]);
    // The `health` check did not finish: silence is no recovery.
    let mut results = vec![CheckResult::fail_now("hang:health", "no answer")];
    checks::close_ended(&mut results, ["health:raid:md1".to_owned()].into_iter());
    assert_eq!(results.len(), 1);
    // Other domains are never closed this way.
    let mut results = Vec::new();
    checks::close_ended(&mut results, ["docker:daemon".to_owned()].into_iter());
    assert!(results.is_empty());
}

#[test]
fn a_missing_backup_disk_names_the_kernel_lines_in_the_message() {
    let b = server();
    b.runner.route(
        "dmesg",
        crate::exec::Output::exited(
            0,
            "[ 10.1] eth0: link up\n[  4711.5] usb 1-1: USB disconnect, device number 2\n[  4711.9] sd 0:0:0:0: [sda] Synchronize Cache(10) failed: Result: hostbyte=DID_NO_CONNECT\n",
            "",
        ),
    );
    let results = pi_results(&b, NOW);
    let mount = results
        .iter()
        .find(|r| r.key.starts_with("mount:") && !r.ok)
        .expect("the missing disk fails");
    assert!(
        mount
            .detail
            .starts_with("not mounted (kernel: usb 1-1: USB disconnect"),
        "{}",
        mount.detail
    );
    assert!(mount.detail.contains("sd 0:0:0:0"), "{}", mount.detail);
    assert!(!mount.detail.contains("eth0"), "{}", mount.detail);
}

#[test]
fn an_uncovered_volume_fails_the_coverage_check_and_a_clean_week_is_not_repeated() {
    // V-162
    let b = server();
    b.write(
        "etc/axiom/config.toml",
        "[backup]\ntargets = [\"/srv\", \"/opt/docker\"]\n",
    );
    b.route("docker ps -q", "a1\n");
    b.route(
        "docker inspect --format {{.Name}}|{{range .Mounts}}{{.Type}},{{.Name}},{{.Destination}},{{.Source}};{{end}} a1",
        "/blog|volume,blog_data,/data,/var/lib/docker/volumes/blog_data/_data;\n",
    );
    let results = run_checks(&b, false);
    let failing = find(&results, "backup:coverage");
    assert!(!failing.ok);
    assert!(
        failing
            .detail
            .contains("/var/lib/docker/volumes/blog_data/_data"),
        "{}",
        failing.detail
    );
    assert_eq!(failing.threshold, Some(2));

    // Fixed: the check turns green and is not run again for a week.
    b.write(
        "etc/axiom/config.toml",
        "[backup]\ntargets = [\"/srv\", \"/opt/docker\", \"/var/lib/docker/volumes\"]\n",
    );
    let results = run_checks(&b, false);
    assert!(find(&results, "backup:coverage").ok);
    assert!(
        b.read("var/lib/axiom/coverage-checked")
            .contains("checked=")
    );
    b.write(
        "etc/axiom/config.toml",
        "[backup]\ntargets = [\"/srv\", \"/opt/docker\"]\n",
    );
    let results = run_checks(&b, false);
    assert!(find(&results, "backup:coverage").ok);
}

#[test]
fn a_silent_docker_daemon_is_left_to_the_docker_check() {
    let b = server();
    b.write(
        "etc/axiom/config.toml",
        "[backup]\ntargets = [\"/srv\", \"/opt/docker\"]\n",
    );
    b.route_exit("docker ps -q", 1, "");
    let results = run_checks(&b, false);
    assert!(find(&results, "backup:coverage").ok);
}

#[test]
fn a_long_run_is_fine_while_borg_reads_and_an_alarm_when_it_stands_still() {
    // V-165
    let b = server();
    let at = |now: i64| {
        std::sync::Arc::new(Ctx {
            paths: b.paths.clone(),
            runner: b.runner.clone(),
            settings: Settings::default(),
            list: MonitorList::from_config(&crate::lists::config_file(&b.paths)),
            options: Options {
                hostname: "srv".to_owned(),
                long_run_limit: 3600,
                ..Options::default()
            },
            zone: berlin(),
            now,
            started_by_tick: false,
            deadline: std::time::Duration::from_secs(30),
        })
    };
    b.write("proc/4242/stat", "x");
    b.write(
        "var/lib/axiom/active-run",
        &format!(
            "format = 1\nrun_id = \"r\"\nboot_id = \"unknown\"\npid = 4242\nstarted_at = {}\nphase = \"borg-create\"\nstatus = \"running\"\n",
            NOW - 7200
        ),
    );
    let duration = |now: i64| find(&checks::collect(&at(now)), "run:duration").ok;
    // No borg process at all: the limit counts.
    assert!(!duration(NOW));
    b.write("proc/100/comm", "borg\n");
    b.write("proc/100/io", "rchar: 1000\nwchar: 5\n");
    assert!(duration(NOW), "borg is alive: first sight is progress");
    assert!(
        duration(NOW + 600),
        "no growth for ten minutes is no stall yet"
    );
    assert!(!duration(NOW + 2400), "no growth for 40 minutes is a stall");
    b.write("proc/100/io", "rchar: 999999\nwchar: 5\n");
    assert!(duration(NOW + 2500), "reading again");
}

#[test]
fn the_monitor_stays_quiet_during_a_long_run_while_borg_reads() {
    // V-165: Immich is stopped on purpose while its archive is written.
    let b = server();
    b.write("proc/uptime", "116249.21 400202.95\n");
    b.write("proc/4242/stat", "x");
    b.write(
        "var/lib/axiom/active-run",
        &format!(
            "format = 1\nrun_id = \"r\"\nboot_id = \"unknown\"\npid = 4242\nstarted_at = {}\nphase = \"borg-create\"\nstatus = \"running\"\n",
            NOW - 7200
        ),
    );
    let ctx = |now: i64| Ctx {
        paths: b.paths.clone(),
        runner: b.runner.clone(),
        settings: Settings::default(),
        list: MonitorList::from_config(&crate::lists::config_file(&b.paths)),
        options: Options {
            hostname: "srv".to_owned(),
            long_run_limit: 3600,
            ..Options::default()
        },
        zone: berlin(),
        now,
        started_by_tick: false,
        deadline: std::time::Duration::from_secs(30),
    };
    let quiet =
        |now: i64| monitor::quiet_reason(&ctx(now), &|| monitor::AioState::Other, &b.logger);
    assert!(quiet(NOW).is_none(), "no borg: the limit counts");
    b.write("proc/100/comm", "borg\n");
    b.write("proc/100/io", "rchar: 1000\n");
    assert!(
        quiet(NOW).is_some(),
        "borg reads: the services are down on purpose"
    );
    // The grace period after maintenance (from the call above) is not what is tested.
    std::fs::remove_file(b.dir.path().join("var/lib/axiom/monitor-maintenance-seen")).ok();
    let late = quiet(NOW + 2400);
    assert!(
        late.is_none(),
        "borg stands still: the monitor speaks, got {late:?}"
    );
}

#[test]
fn a_reminder_does_not_list_a_problem_that_recovers_in_the_same_run() {
    // 2026-12-20 03:50: the reminder of "run missed" named the Immich
    // containers as open, although the same run reported them recovered.
    let settings = Settings::default();
    let bench = Bench::new();
    let zone = berlin();
    let reporter = |now| Reporter {
        paths: &bench.paths,
        notify: &bench.notify,
        logger: &bench.logger,
        hostname: "srv",
        zone: &zone,
        now,
    };
    let mut store = Store::default();
    let both = [
        CheckResult::fail_now("mount:/srv", "the systemd unit is not active"),
        CheckResult::fail_now("service:cron", "the systemd unit is not active"),
    ];
    let eval = store.evaluate(&both, &settings, NOW, &redact);
    reporter(NOW).report(&mut store, &eval);
    let later = NOW + 25 * 3600;
    let eval = store.evaluate(
        &[
            CheckResult::fail_now("mount:/srv", "the systemd unit is not active"),
            CheckResult::ok("service:cron"),
        ],
        &settings,
        later,
        &redact,
    );
    assert_eq!(eval.remind, ["mount:/srv"]);
    assert_eq!(eval.recovered, ["service:cron"]);
    reporter(later).report(&mut store, &eval);
    let sent = bench.notify.sent();
    let reminder = sent
        .iter()
        .find(|m| m.2.contains("Still open (reminder)\n"))
        .unwrap();
    assert!(!reminder.2.contains("service cron"), "{}", reminder.2);
    assert!(
        sent.iter().any(|m| m.1.contains("recovered - service:cron")
            || m.1.contains("recovered - service cron")),
        "{sent:?}"
    );
}

#[test]
fn app_updates_deferred_for_three_weeks_are_reported_by_the_monitor() {
    // V-186: the weekly job could never escalate through its streak.
    let b = server();
    assert!(find(&run_checks(&b, false), "apps:deferred").ok);
    let week = 7 * 86_400;
    for n in 0..3 {
        let _ = crate::streak::bump(&b.paths, "apps-deferred", NOW - (2 - n) * week);
    }
    let text = detail(&run_checks(&b, false), "apps:deferred");
    assert!(text.contains("deferred 3 weeks in a row"), "{text}");
}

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

#[test]
fn a_flapping_check_alerts_once_and_the_report_counts_it() {
    // V-226: 20 minutes bad, 10 minutes good gave 48 alerts a day.
    let b = Bench::new();
    let mut store = Store::default();
    let settings = Settings::default();
    for i in 0..144 {
        let result = if i % 3 == 2 {
            CheckResult::ok("container:x")
        } else {
            fail("container:x")
        };
        cycle(&b, &mut store, &settings, &[result], NOW + i * 600);
        // The state survives the end of the process.
        let file = b.paths.state_dir().join("monitor-state.tsv");
        crate::fsutil::create_private_dir(&b.paths.state_dir()).unwrap();
        store.save(&file).unwrap();
        store = Store::load(&file).0;
    }
    assert_eq!(b.notify.sent().len(), 1, "{:?}", b.notify.sent());
    let digest = monitor::digest::take(&b.paths);
    assert_eq!(digest, "container x (48 times, last 20 min)");
    // Good for longer than the window: the next failure is a new problem.
    let later = NOW + 144 * 600 + 7 * 3600;
    let good = [CheckResult::ok("container:x")];
    cycle(&b, &mut store, &settings, &good, later);
    assert!(store.entries().is_empty());
    for step in 1..3 {
        cycle(
            &b,
            &mut store,
            &settings,
            &[fail("container:x")],
            later + step * 600,
        );
    }
    assert_eq!(b.notify.sent().len(), 2);
}

#[test]
fn reminders_come_together_once_a_day_and_only_for_what_endangers_data() {
    // V-227: five open problems gave 35 messages a week.
    let b = Bench::new();
    let mut store = Store::default();
    let settings = Settings::default();
    let keys = ["mount:/a", "container:b", "disk:/c", "http:d", "raid:e"];
    let week = |store: &mut Store, settings: &Settings, b: &Bench| {
        for i in 0..144 * 7 {
            let results: Vec<CheckResult> = (0_i64..)
                .zip(keys)
                .map(|(n, key)| {
                    if i >= 12 * n {
                        CheckResult::fail_now(key, "broken")
                    } else {
                        CheckResult::ok(key)
                    }
                })
                .collect();
            cycle(b, store, settings, &results, NOW + i * 600);
        }
    };
    week(&mut store, &settings, &b);
    let sent = b.notify.sent();
    let reminders: Vec<_> = sent.iter().skip(5).collect();
    assert_eq!(reminders.len(), 6, "one a day: {sent:?}");
    assert!(
        reminders
            .iter()
            .all(|m| m.1 == "Monitoring: mount /a, disk /c, raid e"),
        "{reminders:?}"
    );
    // A machine without a nightly report hears weekly of the rest.
    let pi = Bench::new();
    let weekly = Settings {
        rest_remind_hours: 5 * 24,
        ..Settings::default()
    };
    week(&mut Store::default(), &weekly, &pi);
    let rest = |m: &&(Level, String, String)| m.1 == "Monitoring: container b, http d";
    assert_eq!(pi.notify.sent().iter().filter(rest).count(), 1);
}

#[test]
fn a_failure_somebody_reported_is_open_without_a_message_until_it_is_overdue() {
    // V-228
    let b = Bench::new();
    let mut store = Store::default();
    let settings = Settings::default();
    let night = |told| {
        [
            CheckResult::fail_now("run:missed", "status failed").told_if(told),
            fail("job:nightly").told_if(true),
        ]
    };
    for i in 0..150 {
        cycle(&b, &mut store, &settings, &night(true), NOW + i * 600);
    }
    assert!(b.notify.sent().is_empty(), "{:?}", b.notify.sent());
    assert!(store.entries().values().all(monitor::Entry::open));
    cycle(&b, &mut store, &settings, &night(false), NOW + 157 * 600);
    let sent = b.notify.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1, "Monitoring: run missed");
    cycle(&b, &mut store, &settings, &night(false), NOW + 158 * 600);
    assert_eq!(b.notify.sent().len(), 1);
}

#[test]
fn a_failed_night_is_told_by_its_report_only_while_the_next_one_is_not_overdue() {
    let b = server();
    let night = |age: i64| {
        b.write(
            "var/lib/axiom/last-nightly",
            &format!("format=1\nfinished_at={}\nstatus=failed\n", NOW - age),
        );
        find(&run_checks(&b, false), "run:missed").clone()
    };
    let fresh = night(3600);
    assert!(!fresh.ok && fresh.told);
    let old = night(27 * 3600);
    assert!(!old.ok && !old.told);
    crate::jobresult::record(&b.paths, "borg-check", ended(1, true), NOW - 60);
    assert!(find(&run_checks(&b, false), "job:borg-check").told);
}

#[test]
fn a_release_is_told_once_and_the_next_one_again() {
    // V-229
    let b = Bench::new();
    let mut store = Store::default();
    let settings = Settings::default();
    let out = |version: &str| [CheckResult::fail_now("versions:x:update", version)];
    for i in 0..144 * 7 {
        cycle(&b, &mut store, &settings, &out("1.1 is out"), NOW + i * 600);
    }
    assert_eq!(b.notify.sent().len(), 1);
    let later = NOW + 8 * 86_400;
    cycle(&b, &mut store, &settings, &out("1.2 is out"), later);
    cycle(&b, &mut store, &settings, &out("1.2 is out"), later + 600);
    assert_eq!(b.notify.sent().len(), 2);
}

#[test]
fn the_nightly_report_names_what_is_open_but_not_what_the_night_settles() {
    let b = Bench::new();
    let mut store = Store::default();
    let results = [
        CheckResult::fail_now("container:x", "broken"),
        CheckResult::fail_now("backup:archives", "old"),
        CheckResult::fail_now("job:nightly", "failed"),
        CheckResult::fail_now("versions:element-web update", "1.2 is out"),
    ];
    cycle(&b, &mut store, &Settings::default(), &results, NOW);
    crate::fsutil::create_private_dir(&b.paths.state_dir()).unwrap();
    store
        .save(&b.paths.state_dir().join("monitor-state.tsv"))
        .unwrap();
    assert_eq!(
        monitor::open_summary(&b.paths, &berlin()),
        "container x (since 10.12.)"
    );
}

#[test]
fn every_follow_up_of_docker_uses_the_key_its_check_produces() {
    // V-245: the list named "stacks:", which no check produces.
    let settings = Settings::default();
    let bench = Bench::new();
    let zone = berlin();
    let mut store = Store::default();
    let mut down = vec![CheckResult::fail_now("docker:daemon", "no answer")];
    for prefix in [
        checks::system::CONTAINER,
        checks::system::STACK,
        checks::system::HTTP,
    ] {
        down.push(CheckResult::fail_now(&format!("{prefix}x"), "gone"));
    }
    let eval = store.evaluate(&down, &settings, NOW, &redact);
    Reporter {
        paths: &bench.paths,
        notify: &bench.notify,
        logger: &bench.logger,
        hostname: "srv",
        zone: &zone,
        now: NOW,
    }
    .report(&mut store, &eval);
    let sent = bench.notify.sent();
    assert_eq!(sent[0].1, "Monitoring: docker daemon", "{}", sent[0].2);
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

#[test]
fn a_failing_backup_disk_alarms_although_smartctl_ends_with_a_status() {
    // V-238: smartctl ends with 8 when the disk is failing; the output was
    // thrown away and the check said "ok".
    let r = pi_results(&smart_of(8, false), NOW);
    assert!(detail(&r, "pi:smart").contains("FAILED"));
    let r = pi_results(&smart_of(16, true), NOW);
    assert!(detail(&r, "pi:smart").contains("threshold"));
    // Entries in the error log say nothing about the health.
    let r = pi_results(&smart_of(64, true), NOW);
    assert!(find(&r, "pi:smart").ok && find(&r, "pi:smart-read").ok);
}

#[test]
fn smart_that_cannot_be_read_is_reported_from_the_second_day_on() {
    let (b, _) = pi_with_disk();
    b.runner.route(
        "smartctl -j -H -A -d sat /dev/sda",
        crate::exec::Output::exited(2, "", "open failed"),
    );
    assert!(find(&pi_results(&b, NOW), "pi:smart-read").ok, "first day");
    let r = pi_results(&b, NOW + 90_000);
    assert!(detail(&r, "pi:smart-read").contains("NOT confirmed healthy"));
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

#[test]
fn a_reminder_of_the_pi_names_the_alerts_that_were_held_back() {
    // V-242: the server names them in the nightly report, the Pi has none.
    let settings = Settings::default();
    for (roles, named) in [("storage-node", true), ("service-node", false)] {
        let b = Bench::new();
        b.write("etc/axiom/config.toml", &format!("ROLES = [\"{roles}\"]\n"));
        b.write("var/lib/axiom/alert-suppressed", "AXIOM apt failed\n");
        let zone = berlin();
        let mut store = Store::default();
        let down = [CheckResult::fail_now("disk:/", "95% used")];
        for now in [NOW, NOW + 90_000] {
            let eval = store.evaluate(&down, &settings, now, &redact);
            Reporter {
                paths: &b.paths,
                notify: &b.notify,
                logger: &b.logger,
                hostname: "pi",
                zone: &zone,
                now,
            }
            .report(&mut store, &eval);
        }
        let sent = b.notify.sent();
        assert!(!sent[0].2.contains("not repeated"), "no reminder yet");
        assert_eq!(
            sent[1].2.contains("Alerts not repeated: AXIOM apt failed"),
            named,
            "{roles}: {}",
            sent[1].2
        );
    }
}

#[test]
fn stop_keeps_a_longer_hold_and_start_lifts_only_its_own() {
    // V-257
    let bench = Bench::new();
    let zone = berlin();
    let held = || monitor::status(&bench.paths, &zone, NOW);
    // start without a hold says nothing
    assert_eq!(monitor::release_switch(&bench.paths), None);
    // stop, start: the hold of stop is gone
    monitor::hold_for_switch(&bench.paths, &zone, NOW).unwrap();
    assert!(held().contains("monitor-hold: until 2026-12-10 12:38:20\n"));
    assert_eq!(monitor::release_switch(&bench.paths), None);
    assert!(held().contains("monitor-hold: none\n"));
    // a longer hold set by hand is neither shortened nor lifted
    monitor::hold(&bench.paths, &zone, NOW, Some("480")).unwrap();
    let said = monitor::hold_for_switch(&bench.paths, &zone, NOW).unwrap();
    assert_eq!(
        said,
        "Monitor alerts stay on hold until 2026-12-10 19:38:20."
    );
    assert!(
        monitor::release_switch(&bench.paths)
            .unwrap()
            .contains("stays")
    );
    assert!(held().contains("monitor-hold: until 2026-12-10 19:38:20\n"));
}

#[test]
fn container_logs_with_errors_or_unreadable_are_findings() {
    let b = server();
    b.runner.route(
        "docker logs --since 24h --tail 5000 noisy",
        crate::exec::Output::exited(0, &"time=\"x\" level=error msg=\"boom\"\n".repeat(5), ""),
    );
    b.runner.route(
        "docker logs --since 24h --tail 5000 quiet",
        crate::exec::Output::exited(0, "level=info msg=\"fine\"\n", ""),
    );
    b.runner.route(
        "docker logs --since 24h --tail 5000 gone",
        crate::exec::Output::exited(1, "", "No such container"),
    );
    let mut ctx = context(&b, NOW, false);
    let list = &mut std::sync::Arc::get_mut(&mut ctx).unwrap().list;
    list.log_containers = vec!["noisy".to_owned(), "quiet".to_owned(), "gone".to_owned()];
    let results = checks::logs::logs(&ctx);
    assert_eq!(results.len(), 3);
    assert!(detail(&results, "log:noisy").starts_with("5 error line(s) in 1 kind(s) within 24h"));
    assert!(find(&results, "log:quiet").ok);
    assert!(detail(&results, "log:gone").contains("cannot be read"));
}

#[test]
fn upstream_reports_a_differing_image_once_a_day() {
    let b = server();
    let config = b.read("etc/axiom/config.toml");
    b.write(
        "etc/axiom/config.toml",
        &format!(
            "{config}\n[[monitor.upstream]]\nname = \"immich\"\nrepo = \"immich-app/immich\"\nasset = \"docker-compose.yml\"\ncompose = \"/opt/immich.yml\"\nservice = \"database\"\n"
        ),
    );
    b.write(
        "opt/immich.yml",
        "services:\n  database:\n    image: ghcr.io/immich-app/postgres:14-old # pinned\n  server:\n    image: ghcr.io/immich-app/immich-server:v3\n",
    );
    let theirs = "services:\n  server:\n    image: x:v4\n  database:\n    image: ghcr.io/immich-app/postgres:14-new@sha256:abc\n";
    let curl = "curl -fsSL --max-time 30 --max-filesize 1048576 https://github.com/immich-app/immich/releases/latest/download/docker-compose.yml";
    b.runner
        .route(curl, crate::exec::Output::exited(0, theirs, ""));
    let results = run_checks(&b, false);
    assert!(detail(&results, "upstream:immich:image").contains(
        "ours ghcr.io/immich-app/postgres:14-old, theirs ghcr.io/immich-app/postgres:14-new"
    ));
    assert!(find(&results, "upstream:immich:fetch").ok);
    // The second run of the day does not fetch again.
    let before = b
        .runner
        .calls()
        .iter()
        .filter(|c| c.program == "curl" && c.display().contains("latest/download"))
        .count();
    run_checks(&b, false);
    let after = b
        .runner
        .calls()
        .iter()
        .filter(|c| c.program == "curl" && c.display().contains("latest/download"))
        .count();
    assert_eq!(before, after);
    // Our file follows upstream: quiet.
    b.write(
        "opt/immich.yml",
        "services:\n  database:\n    image: ghcr.io/immich-app/postgres:14-new\n",
    );
    let results = run_checks(&b, false);
    assert!(find(&results, "upstream:immich:image").ok);
}

#[test]
fn a_failed_fetch_is_silent_for_three_weeks() {
    let b = server();
    let config = b.read("etc/axiom/config.toml");
    b.write(
        "etc/axiom/config.toml",
        &format!(
            "{config}\n[[monitor.upstream]]\nname = \"immich\"\nrepo = \"immich-app/immich\"\nasset = \"docker-compose.yml\"\ncompose = \"/opt/immich.yml\"\nservice = \"database\"\n"
        ),
    );
    // No route for curl: the fetch fails.
    assert!(find(&run_checks(&b, false), "upstream:immich:fetch").ok);
    let later = context(&b, NOW + 22 * 86_400, false);
    let results = checks::collect(&later);
    assert!(
        detail(&results, "upstream:immich:fetch").contains("could not be fetched for three weeks")
    );
}

#[test]
fn healthcheck_urls_are_watched_without_a_second_entry() {
    // V-273: Vaultwarden stood in healthcheck.urls only and was not watched.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("config.toml");
    std::fs::write(
        &file,
        "[healthcheck]\nurls = [\"https://vault.example/alive\", \"https://m.example/v\", \"https://vault.example/b\"]\n\
         [[monitor.http]]\nname = \"Matrix\"\nurl = \"https://m.example/v\"\n",
    )
    .unwrap();
    let list = super::MonitorList::from_config(&file);
    let names: Vec<&str> = list.http.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["Matrix", "vault.example", "vault.example-2"]);
    assert!(list.problem.is_none());
}

#[test]
fn without_aio_nothing_of_it_is_checked() {
    // V-298
    let b = server();
    let with = context(&b, NOW, false);
    assert!(
        checks::collect(&with)
            .iter()
            .any(|r| r.key == "backup:aio-borg")
    );
    b.runner.route(
        "docker ps --format {{.Names}}",
        crate::exec::Output::exited(0, "caddy\n", ""),
    );
    std::fs::remove_file(b.paths.aio_success_file()).ok();
    let ctx = std::sync::Arc::new(Ctx {
        paths: b.paths.clone(),
        runner: b.runner.clone(),
        settings: Settings::default(),
        list: MonitorList::from_config(&crate::lists::config_file(&b.paths)),
        options: Options {
            without_aio: true,
            ..with.options.clone()
        },
        zone: berlin(),
        now: NOW,
        started_by_tick: false,
        deadline: std::time::Duration::from_secs(30),
    });
    let results = checks::collect(&ctx);
    assert!(
        !results.iter().any(|r| r.key == "backup:aio-borg"),
        "{results:?}"
    );
    assert!(!b.dir.path().join("var/lib/axiom/aio-core-down").exists());
    assert!(results.iter().any(|r| r.key == "backup:manual-borg"));
}

#[test]
fn without_a_data_disk_nothing_asks_for_one() {
    // V-303.
    let mut b = server();
    let text = std::fs::read_to_string(b.paths.config_dir().join("config.toml"));
    b.write(
        "etc/axiom/config.toml",
        &format!("DATA_MOUNT = \"off\"\n{}", text.unwrap_or_default()),
    );
    b.paths = b.paths.clone().with_configured_mounts();
    let results = run_checks(&b, false);
    assert!(
        !results.iter().any(|r| r.key.contains("data-raid")),
        "{results:#?}"
    );
    assert!(find(&results, "mount:/mnt/data-backup").ok);
    assert!(find(&results, "disk:/mnt/data-backup").ok);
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

#[test]
fn a_cause_explains_what_needs_it() {
    let bench = with_services();
    let causes = super::causes::Causes::of(&bench.paths);
    for (root, key, expected) in [
        ("container:postgres", "http:photos", true),
        ("container:postgres", "container:immich_server", true),
        ("stack:postgres", "stack:albums", true),
        ("container:immich_server", "http:photos", true),
        ("stack:immich", "container:immich_server", true),
        ("container:immich_server", "stack:immich", false),
        ("container:immich_server", "container:postgres", false),
        ("container:immich_server", "container:immich_ml", false),
        ("container:caddy", "http:anything", true),
        ("container:caddy", "tls:example.org", true),
        ("container:caddy", "container:postgres", false),
        ("http:caddy", "http:photos", false),
        ("mount:/mnt/data", "http:photos", true),
        ("mount:/mnt/data", "disk:/mnt/data", true),
        ("mount:/mnt/data", "disk:/", false),
        ("mount:/mnt/data", "container:postgres", false),
        ("docker:daemon", "stack:caddy", true),
        ("disk:/", "http:photos", false),
    ] {
        assert_eq!(causes.explains(root, key), expected, "{root} -> {key}");
    }
    assert_eq!(causes.project("http:photos"), Some("immich"));
}

#[test]
fn services_that_need_each_other_are_both_reported() {
    let bench = Bench::new();
    bench.write("etc/axiom/config.toml", "");
    bench.write(
        "etc/axiom/services.toml",
        "[[service]]\nname = \"a\"\ncompose = \"/opt/a/compose.yml\"\npaths = [\"/opt/a\"]\nneeds = [\"b\"]\n\
         [[service]]\nname = \"b\"\ncompose = \"/opt/b/compose.yml\"\npaths = [\"/opt/b\"]\nneeds = [\"a\"]\n",
    );
    let causes = super::causes::Causes::of(&bench.paths);
    let keys = ["stack:a".to_owned(), "stack:b".to_owned()];
    assert_eq!(causes.split(&keys, &[]).0.len(), 2);
}

#[test]
fn a_database_that_is_down_is_one_message_and_what_stays_down_speaks_up_later() {
    let bench = with_services();
    let settings = Settings::default();
    let zone = berlin();
    let mut store = Store::default();
    let mut run = |now: i64, down: &[&str]| {
        let all = ["container:postgres", "http:photos", "stack:albums"];
        let results: Vec<CheckResult> = all
            .iter()
            .map(|key| {
                if down.contains(key) {
                    CheckResult::fail_now(key, "does not run")
                } else {
                    CheckResult::ok(key)
                }
            })
            .collect();
        let eval = store.evaluate(&results, &settings, now, &redact);
        Reporter {
            paths: &bench.paths,
            notify: &bench.notify,
            logger: &bench.logger,
            hostname: "srv",
            zone: &zone,
            now,
        }
        .report(&mut store, &eval);
        bench.notify.sent()
    };
    let sent = run(NOW, &["container:postgres", "http:photos"]);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1, "Monitoring: container postgres");
    assert!(
        sent[0].2.contains("Also because of it: http photos"),
        "{}",
        sent[0].2
    );
    // Another one follows a little later: still the same cause.
    let all = ["container:postgres", "http:photos", "stack:albums"];
    assert_eq!(run(NOW + 300, &all).len(), 1);
    assert_eq!(run(NOW + 600, &all).len(), 1);
    // The database is back: what needed it gets a moment, then it counts.
    let rest = ["stack:albums"];
    assert_eq!(run(NOW + 900, &rest).len(), 1);
    assert_eq!(run(NOW + 1200, &rest).len(), 1);
    let sent = run(NOW + 1800, &rest);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].1, "Monitoring: stack albums");
    // Once, not every five minutes.
    assert_eq!(run(NOW + 2100, &rest).len(), 2);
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

#[test]
fn a_healthy_mirror_is_silent() {
    let b = mirror();
    let results = run_checks(&b, false);
    for what in [
        "list",
        "/mnt/data:stats",
        "/mnt/data:device",
        "/mnt/data:errors",
    ] {
        assert!(find(&results, &format!("btrfs:{what}")).ok, "{what}");
    }
    assert!(find(&results, "btrfs:/mnt/data:profile").ok);
}

#[test]
fn a_member_that_dropped_out_is_told_and_so_is_its_return() {
    let b = mirror();
    stats(
        &b,
        include_str!("../../tests/fixtures/btrfs/stats-missing.json"),
    );
    b.write(&format!("sys/fs/btrfs/{UUID}/devinfo/2/missing"), "1\n");
    b.write(&format!("sys/fs/btrfs/{UUID}/allocation/data/single/x"), "");
    let results = run_checks(&b, false);
    let gone = detail(&results, "btrfs:/mnt/data:device");
    assert!(
        gone.contains("lost device 2 of 2") && gone.contains("cable"),
        "{gone}"
    );
    assert!(detail(&results, "btrfs:/mnt/data:profile").contains("data single"));

    // The disk comes back under a new name; the file system does not take it.
    b.route(
        &format!("blkid -t UUID={UUID} -o device"),
        "/dev/sda1\n/dev/sdc1\n",
    );
    let back = detail(&run_checks(&b, false), "btrfs:/mnt/data:device");
    assert!(back.contains("back as /dev/sdc1"), "{back}");
}

#[test]
fn a_usb_member_beside_its_mapping_is_told_only_with_multipath() {
    let b = mirror();
    b.write("sys/devices/usb2/2-1/sdb1/size", "1\n");
    let class = b.dir.path().join("sys/class/block");
    std::fs::create_dir_all(&class).unwrap();
    std::os::unix::fs::symlink("../../devices/usb2/2-1/sdb1", class.join("sdb1")).unwrap();
    assert!(find(&run_checks(&b, false), "btrfs:/mnt/data:multipath").ok);
    b.write("etc/multipath.conf", "defaults {\n}\n");
    let raw = detail(&run_checks(&b, false), "btrfs:/mnt/data:multipath");
    assert!(raw.contains("uses /dev/sdb1 directly"), "{raw}");
}

#[test]
fn a_device_file_that_disappeared_counts_as_gone() {
    let b = mirror();
    std::fs::remove_file(b.dir.path().join("dev/sdb1")).unwrap();
    let results = run_checks(&b, false);
    assert!(detail(&results, "btrfs:/mnt/data:device").contains("lost device 2"));
}

#[test]
fn rising_btrfs_counters_fail_until_they_are_accepted() {
    let b = mirror();
    assert!(find(&run_checks(&b, false), "btrfs:/mnt/data:errors").ok);
    let worse = include_str!("../../tests/fixtures/btrfs/stats.json").replacen(
        "\"corruption_errs\": 0",
        "\"corruption_errs\": 3",
        1,
    );
    stats(&b, &worse);
    let results = run_checks(&b, false);
    assert!(detail(&results, "btrfs:/mnt/data:errors").contains("rose from 0 to 3"));
    checks::accept_disk_values(&b.paths);
    assert!(find(&run_checks(&b, false), "btrfs:/mnt/data:errors").ok);
}

#[test]
fn little_space_waits_for_the_scrub_but_no_space_at_all_does_not() {
    let b = mirror();
    let usage = |free: u64| {
        let disk = |name: &str| {
            format!(
                "/dev/{name}, ID: 1\n   Device size: {}\n   Data,RAID1: 1\n   Unallocated: {free}\n\n",
                2000_u64 << 30
            )
        };
        b.runner.route(
            "btrfs device usage -b /mnt/data",
            crate::exec::Output::exited(0, &(disk("sda1") + &disk("sdb1")), ""),
        );
    };
    let key = "btrfs:/mnt/data:space";
    usage(5 << 30);
    let little = run_checks(&b, false);
    assert_eq!(find(&little, key).quiet_for, 32 * 86_400);
    assert_eq!(find(&little, key).threshold, None);
    usage(0);
    let none = run_checks(&b, false);
    assert!(detail(&none, key).contains("can make no new chunk"));
    assert_eq!(find(&none, key).quiet_for, 0);
    assert_eq!(find(&none, key).threshold, Some(1));
}

#[test]
fn a_hot_processor_or_disk_is_warned_about() {
    let b = Bench::new();
    let sensor = |chip: &str, name: &str, degrees: u32| {
        b.write(&format!("sys/class/hwmon/{chip}/name"), name);
        b.write(
            &format!("sys/class/hwmon/{chip}/temp1_input"),
            &format!("{degrees}000\n"),
        );
    };
    sensor("hwmon0", "coretemp", 91);
    sensor("hwmon1", "drivetemp", 38);
    let results = run_checks(&b, false);
    assert!(detail(&results, "temp:cpu").contains("91 °C (limit 85 °C)"));
    assert!(find(&results, "temp:disk").ok);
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

#[test]
fn a_service_that_stands_too_long_during_a_run_is_reported() {
    let b = server();
    let at = |now: i64, quiet: bool| checks::standing(&context(&b, now, false), quiet);
    let first = at(NOW, true);
    let stacks: Vec<&str> = first.iter().map(|r| r.key.as_str()).collect();
    assert!(!stacks.is_empty(), "the server has managed projects");
    // Every project answers with running services on the bench.
    assert!(first.iter().all(|r| r.ok));

    // Now none of them answers with a running service.
    projects_run(&b, "");
    assert!(at(NOW, true).iter().all(|r| r.ok), "only the clock starts");
    assert!(at(NOW + 600, true).iter().all(|r| r.ok));
    let late = at(NOW + 900, true);
    assert!(late.iter().all(|r| !r.ok && r.threshold == Some(1)));
    assert!(late[0].detail.starts_with("stopped for 15 minutes or more"));
    // Outside maintenance the checks of the stacks report it.
    assert!(at(NOW + 1500, false).is_empty());

    // Running again: passed, and the clock is gone.
    projects_run(&b, "web\n");
    assert!(at(NOW + 2100, true).iter().all(|r| r.ok));
    assert!(!b.dir.path().join("var/lib/axiom/stopped-since").exists());
}

#[test]
fn a_look_long_ago_and_an_update_of_docker_start_nothing() {
    let b = server();
    projects_run(&b, "");
    let at = |now: i64| checks::standing(&context(&b, now, false), true);
    at(NOW);
    // Nothing was looked at for hours: that says nothing about the time between.
    assert!(at(NOW + 40_000).iter().all(|r| r.ok));
    b.write(
        "var/lib/axiom/active-run",
        &format!(
            "format = 1\nrun_id = \"r\"\nboot_id = \"unknown\"\npid = 1\nstarted_at = {NOW}\nphase = \"docker-install\"\nstatus = \"running\"\n"
        ),
    );
    assert!(at(NOW + 40_900).is_empty());
}

#[test]
fn aio_counts_only_with_the_own_backup_and_not_while_it_updates() {
    let b = server();
    projects_run(&b, "web\n");
    let aio = |names: &str, own: bool| {
        b.route("docker ps --format {{.Names}}", names);
        let mut ctx = context(&b, NOW, false);
        Arc::get_mut(&mut ctx).unwrap().options.aio_own = own;
        checks::standing(&ctx, true)
            .into_iter()
            .any(|r| r.key == "standing:aio")
    };
    let down = "caddy\nnextcloud-aio-mastercontainer\n";
    assert!(!aio(down, false));
    assert!(aio(down, true));
    assert!(!aio("caddy\nnextcloud-aio-watchtower\n", true));
}

#[test]
fn a_pi_that_asks_no_more_is_told_after_twelve_hours() {
    let b = server();
    let asked = |ago: i64| {
        b.write(
            "var/lib/axiom/pi-version",
            &format!("version=0.40.0\nseen_at={}\n", NOW - ago),
        );
        run_checks(&b, false)
    };
    assert!(find(&asked(12 * 3600), "offsite:silent").ok);
    assert!(
        detail(&asked(13 * 3600), "offsite:silent").starts_with("the Pi has not asked for 13 h")
    );
}
