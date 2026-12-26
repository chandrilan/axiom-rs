#![allow(clippy::redundant_closure_for_method_calls)]
use super::*;
use crate::record::Facts;
use crate::testing::Bench;
use jiff::tz::TimeZone;
use std::os::unix::fs::PermissionsExt;

const NOW: i64 = 1_797_069_600;
const REQUEST: &str = "rsync --server --sender -logDtpre.iLsfxCIvu . /";

struct Rig {
    bench: Bench,
    locks: Locks,
    facts: Facts,
    settings: Settings,
}

fn private(path: &Path) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

fn rig() -> Rig {
    let bench = Bench::new();
    let mount = bench.paths.backup_mount();
    let export = bench.paths.offsite_export_dir();
    let folder = DEFAULT_AIO_FOLDER;
    std::fs::create_dir_all(mount.join(folder)).unwrap();
    std::fs::create_dir_all(export.join(folder)).unwrap();
    private(&export.join(folder));
    private(&export);
    std::fs::set_permissions(
        bench.paths.srv_dir(),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    std::fs::create_dir_all(bench.paths.state_dir()).unwrap();
    for (file, run) in [
        ("last-successful-aio-backup", "A1"),
        ("last-successful-backup", "M1"),
    ] {
        let path = bench.write(
            &format!("var/lib/axiom/{file}"),
            &format!(
                "format=1\ntimestamp={}\nhostname=srv\nrun_id={run}\n",
                NOW - 3600
            ),
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    bench.route(&format!("mountpoint -q -- {}", mount.display()), "");
    let folder = DEFAULT_AIO_FOLDER;
    bench.route_exit(
        &format!("mountpoint -q -- {}", export.join(folder).display()),
        1,
        "",
    );
    let target = export.join(folder).display().to_string();
    let source = mount.join(folder).display().to_string();
    bench.route(&format!("mount --bind {source} {target}"), "");
    bench.route(&format!("mount -o remount,bind,ro {target}"), "");
    bench.route(&format!("umount {target}"), "");
    bench.route(&format!("rrsync -ro {}", export.display()), "");
    let locks = Locks::open(bench.paths.lock_dir()).unwrap();
    Rig {
        bench,
        locks,
        facts: Facts::none(),
        settings: Settings {
            wait: 60,
            max_age: 129_600,
            max_session: 28_800,
            aio_folder: "nextcloud-aio".to_owned(),
        },
    }
}

impl Rig {
    fn env(&self) -> Env<'_> {
        Env {
            paths: &self.bench.paths,
            runner: self.bench.runner.as_ref(),
            logger: &self.bench.logger,
            notify: &self.bench.notify,
            history: Some(&self.bench.history),
            facts: &self.facts,
            now: NOW,
            zone: TimeZone::UTC,
            nightly_run_id: None,
            aio: self.bench.aio(),
        }
    }

    fn with<R>(&self, job: impl FnOnce(&Offsite<'_>) -> R) -> R {
        self.with_env(&self.env(), job)
    }

    fn with_runner<R>(
        &self,
        runner: &dyn crate::exec::Runner,
        job: impl FnOnce(&Offsite<'_>) -> R,
    ) -> R {
        let mut env = self.env();
        env.runner = runner;
        self.with_env(&env, job)
    }

    fn with_env<R>(&self, env: &Env<'_>, job: impl FnOnce(&Offsite<'_>) -> R) -> R {
        let sleep = |_: Duration| {};
        let clock = || NOW;
        let offsite = Offsite {
            env,
            locks: &self.locks,
            settings: self.settings.clone(),
            hostname: "srv",
            owner: OwnerCheck::Ignore,
            sleep: &sleep,
            clock: &clock,
        };
        job(&offsite)
    }

    fn serve(&self) -> Result<()> {
        self.with(|o| o.serve(Some(PULL_USER), Some(REQUEST), "1797000000"))
    }

    fn subjects(&self) -> Vec<String> {
        self.bench
            .notify
            .sent()
            .into_iter()
            .map(|(_, s, _)| s)
            .collect()
    }
}

#[test]
fn the_state_answer_says_whether_a_run_is_active_and_since_when_the_backups_stand() {
    let rig = rig();
    let ask = |rig: &Rig| rig.with(|o| o.state_answer(Some(PULL_USER), Some(STATE_REQUEST)));
    let free = ask(&rig).unwrap();
    assert!(free.starts_with("busy=no backup="), "{free}");
    assert!(!free.ends_with("backup=0"), "{free}");
    let other = Locks::open(rig.bench.paths.lock_dir()).unwrap();
    let _night = other
        .acquire("nightly", Mode::Exclusive, Duration::ZERO)
        .unwrap();
    assert!(ask(&rig).unwrap().starts_with("busy=yes"));
    // Nobody else gets an answer.
    assert!(
        rig.with(|o| o.state_answer(Some("root"), Some(STATE_REQUEST)))
            .is_none()
    );
    assert!(
        rig.with(|o| o.state_answer(Some(PULL_USER), Some(REQUEST)))
            .is_none()
    );
}

#[test]
fn only_a_read_only_rsync_pull_is_a_valid_request() {
    assert!(valid_request(REQUEST));
    assert!(valid_request("rsync --server --sender "));
    assert!(!valid_request("rsync --server --sender; rm -rf /"));
    assert!(!valid_request("rsync --server --sender . /$(id)"));
    assert!(!valid_request("scp -f /etc/passwd"));
    assert!(!valid_request(""));
    assert!(!valid_request(&format!(
        "rsync --server --sender {}",
        "a".repeat(901)
    )));
}

#[test]
fn the_folder_of_the_aio_repository_comes_from_the_configuration() {
    let config = |text: &str| {
        let base = "CONFIG_VERSION = 1\nROLES = [\"service-node\"]\nHOSTNAME = \"srv\"\nEMAIL_ADDRESS = \"a@b.c\"\nMATRIX_URL = \"https://m.example\"\nMATRIX_ROOM_INFO = \"!i:e\"\nMATRIX_ROOM_ALERT = \"!a:e\"\n";
        let local: toml::Table = format!("{base}{text}").parse().unwrap();
        let secret: toml::Table =
            "BORG_PASSPHRASE = \"passphrase1\"\nMATRIX_TOKEN = \"token-abcdef\"\n"
                .parse()
                .unwrap();
        crate::config::Config::from_tables(&local, &secret).unwrap()
    };
    let paths = crate::paths::Paths::system();
    let mount = paths.backup_mount().display().to_string();
    let folder = |text: &str| crate::borgcheck::aio_folder(&config(text), &paths);
    // `BORG_REPO` of the base config is not below the mount: the default.
    assert_eq!(folder("BORG_REPO = \"/b\""), "nextcloud-aio");
    assert_eq!(
        folder(&format!("BORG_REPO = \"{mount}/server-backup/borg\"")),
        "server-backup"
    );
    // A path of another shape keeps the default.
    assert_eq!(folder("BORG_REPO = \"/elsewhere/borg\""), "nextcloud-aio");
}

#[test]
fn the_limits_have_defaults_and_ranges() {
    let config = |text: &str| {
        let base = "CONFIG_VERSION = 1\nROLES = [\"service-node\"]\nHOSTNAME = \"srv\"\nEMAIL_ADDRESS = \"a@b.c\"\nMATRIX_URL = \"https://m.example\"\nMATRIX_ROOM_INFO = \"!i:e\"\nMATRIX_ROOM_ALERT = \"!a:e\"\nBORG_REPO = \"/b\"\n";
        let local: toml::Table = format!("{base}{text}").parse().unwrap();
        let secret: toml::Table =
            "BORG_PASSPHRASE = \"passphrase1\"\nMATRIX_TOKEN = \"token-abcdef\"\n"
                .parse()
                .unwrap();
        crate::config::Config::from_tables(&local, &secret).unwrap()
    };
    let defaults = Settings::from_config(&config(""), &crate::paths::Paths::system()).unwrap();
    assert_eq!(
        (defaults.wait, defaults.max_age, defaults.max_session),
        (5400, 129_600, 28_800)
    );
    let too_long = Settings::from_config(
        &config("OFFSITE_WAIT_SECONDS = 50000"),
        &crate::paths::Paths::system(),
    )
    .unwrap_err();
    assert_eq!(
        too_long.message(),
        "OFFSITE_WAIT_SECONDS must be between 0 and 7000."
    );
    let too_short = Settings::from_config(
        &config("OFFSITE_MAX_AGE_SECONDS = 10"),
        &crate::paths::Paths::system(),
    )
    .unwrap_err();
    assert_eq!(
        too_short.message(),
        "OFFSITE_MAX_AGE_SECONDS must be between 3600 and 604800."
    );
    assert_eq!(too_short.exit_code(), 3);
}

#[test]
fn a_session_serves_one_pull_and_cleans_up() {
    let rig = rig();
    rig.serve().unwrap();
    assert!(rig.subjects().is_empty());
    let record = rig.bench.read("var/lib/axiom/last-offsite-pull");
    assert_eq!(
        record,
        format!("format=1\nserved_at={NOW}\nstarted_at={NOW}\n")
    );
    let manifest = rig.bench.paths.offsite_export_dir().join(MANIFEST);
    assert!(!manifest.exists(), "the manifest is removed again");
    let calls: Vec<String> = rig
        .bench
        .runner
        .calls()
        .iter()
        .map(Command::display)
        .collect();
    let first_umount = calls.iter().position(|c| c.starts_with("umount")).unwrap();
    let rrsync = calls.iter().position(|c| c.starts_with("rrsync")).unwrap();
    assert!(rrsync < first_umount);
    assert_eq!(calls.iter().filter(|c| c.starts_with("umount")).count(), 1);
    assert!(calls[first_umount].ends_with("nextcloud-aio"), "{calls:?}");
}

#[test]
fn the_manifest_carries_the_gate_result() {
    let rig = rig();
    let text = rig.with(|o| {
        let granted = o.try_acquire().ok().unwrap();
        let mut session = Session {
            mounted: Vec::new(),
            manifest: None,
        };
        o.write_manifest(&mut session, &granted, "1797000000")
            .unwrap();
        let path = session.manifest.clone().unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o644
        );
        std::fs::read_to_string(path).unwrap()
    });
    assert!(
        text.starts_with("format=1\nsession_id=r1\ncreated_at="),
        "{text}"
    );
    assert!(
        text.contains("gate=passed\nstale=no\nshared_repository=yes\naio_folder=nextcloud-aio\nmax_age_seconds=129600\nmax_session_seconds=28800\n"),
        "{text}"
    );
    assert!(text.contains("aio_backup_run_id=A1\n"), "{text}");
    assert!(text.contains("manual_backup_run_id=M1\n"), "{text}");
    assert!(text.ends_with("monitor_last_run=1797000000\n"), "{text}");
}

#[test]
fn misuse_is_refused_without_any_alert() {
    let rig = rig();
    let wrong_user = rig.with(|o| o.serve(Some("root"), Some(REQUEST), "none"));
    assert_eq!(wrong_user.unwrap_err().exit_code(), 2);
    let bad = rig.with(|o| o.serve(Some(PULL_USER), Some("ls /"), "none"));
    let error = bad.unwrap_err();
    assert_eq!(error.exit_code(), 2);
    assert_eq!(
        error.message(),
        "Only a read-only rsync pull (rsync --server --sender) is served."
    );
    assert!(rig.subjects().is_empty());
}

#[test]
fn a_second_session_is_refused_quietly() {
    let rig = rig();
    let other = Locks::open(rig.bench.paths.lock_dir()).unwrap();
    let _held = other
        .acquire("offsite-session", Mode::Exclusive, Duration::ZERO)
        .unwrap();
    let error = rig.serve().unwrap_err();
    assert_eq!(error.message(), "Another offsite session is active.");
    assert!(rig.subjects().is_empty());
}

#[test]
fn a_missing_success_marker_refuses_with_an_incident_and_an_alert_from_the_second_day_on() {
    let rig = rig();
    std::fs::remove_file(rig.bench.paths.aio_success_file()).unwrap();
    let error = rig.serve().unwrap_err();
    assert_eq!(
        error.message(),
        "Offsite transfer refused: No confirmed successful aio-borg backup is recorded."
    );
    // The Pi tells its operator after three tries; the first day is a log line.
    assert!(rig.subjects().is_empty());
    let state = rig.bench.paths.state_dir();
    let incidents = std::fs::read_dir(&state)
        .unwrap()
        .filter_map(std::result::Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains("offsite-refused"))
        .count();
    assert_eq!(incidents, 1);
    let calls = rig.bench.runner.calls();
    assert!(
        calls.iter().all(|c| c.program != "mount"),
        "nothing was mounted"
    );
}

#[test]
fn a_busy_repository_is_waited_for_and_then_timed_out() {
    let rig = rig();
    let other = Locks::open(rig.bench.paths.lock_dir()).unwrap();
    let _writer = other
        .repository("aio-borg", Mode::Exclusive)
        .unwrap()
        .unwrap();
    let error = rig.serve().unwrap_err();
    assert_eq!(
        error.message(),
        "Offsite transfer refused: Timed out after 60s: Repository aio-borg is being written or checked."
    );
}

#[test]
fn an_active_nightly_run_is_waited_for_not_refused_at_once() {
    let rig = rig();
    let other = Locks::open(rig.bench.paths.lock_dir()).unwrap();
    let night = other
        .acquire("nightly", Mode::Exclusive, Duration::ZERO)
        .unwrap();
    assert!(night.is_some());
    let verdict = rig.with(|o| o.try_acquire().err().unwrap());
    assert_eq!(verdict, busy("A nightly run is active."));
}

#[test]
fn stale_backups_are_served_and_marked() {
    let rig = rig();
    let path = rig.bench.write(
        "var/lib/axiom/last-successful-backup",
        &format!(
            "format=1\ntimestamp={}\nhostname=srv\nrun_id=M0\n",
            NOW - 200_000
        ),
    );
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let granted = rig.with(|o| o.try_acquire()).ok().unwrap();
    assert!(granted.stale);
    assert_eq!(granted.age, 200_000);
}

#[test]
fn success_markers_are_checked_strictly() {
    let rig = rig();
    let file = rig.bench.paths.aio_success_file();
    let judge = |text: &str, mode: u32| {
        let path = rig
            .bench
            .write("var/lib/axiom/last-successful-aio-backup", text);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        read_marker(&file, "aio-borg", "srv", NOW, OwnerCheck::Ignore)
            .err()
            .map(|r| r.reason)
    };
    let good = format!("format=1\ntimestamp={}\nhostname=srv\nrun_id=A1\n", NOW - 5);
    assert_eq!(judge(&good, 0o600), None);
    assert_eq!(
        judge(&good, 0o644).unwrap(),
        "The aio-borg success marker permissions are too broad."
    );
    assert_eq!(
        judge(
            "format=1\ntimestamp=1\ntimestamp=2\nhostname=srv\nrun_id=A\n",
            0o600
        )
        .unwrap(),
        "The aio-borg success marker has an unknown or duplicate field."
    );
    assert_eq!(
        judge("format=1\ntimestamp=1\nhostname=srv\n", 0o600).unwrap(),
        "The aio-borg success marker has invalid or missing fields."
    );
    assert_eq!(
        judge("format=2\ntimestamp=1\nhostname=srv\nrun_id=A\n", 0o600).unwrap(),
        "The aio-borg success marker has invalid or missing fields."
    );
    assert_eq!(
        judge("format=1\ntimestamp=1\nhostname=other\nrun_id=A\n", 0o600).unwrap(),
        "The aio-borg success marker belongs to a different hostname."
    );
    assert_eq!(
        judge(
            &format!("format=1\ntimestamp={}\nhostname=srv\nrun_id=A\n", NOW + 5),
            0o600
        )
        .unwrap(),
        "The aio-borg success marker is dated in the future."
    );
    assert_eq!(
        judge("garbage\n", 0o600).unwrap(),
        "The aio-borg success marker is malformed."
    );
}

#[test]
fn a_session_that_gives_way_is_a_pause_without_an_alarm() {
    let rig = rig();
    let export = rig.bench.paths.offsite_export_dir();
    let mut paused = crate::exec::Output::exited(0, "", "");
    paused.status = crate::exec::Status::Yielded;
    rig.bench
        .runner
        .route(&format!("rrsync -ro {}", export.display()), paused);
    rig.serve().unwrap();
    assert!(rig.subjects().is_empty());
    let kept = rig.bench.read("var/lib/axiom/last-offsite-session");
    assert!(kept.contains("status=paused"), "{kept}");
    assert!(rig.bench.read("var/lib/axiom/last-offsite-pull").is_empty());
}

#[test]
fn the_upper_limit_of_a_session_is_a_pause_too() {
    let rig = rig();
    let export = rig.bench.paths.offsite_export_dir();
    let mut limit = crate::exec::Output::exited(0, "", "");
    limit.status = crate::exec::Status::TimedOut;
    rig.bench
        .runner
        .route(&format!("rrsync -ro {}", export.display()), limit);
    rig.serve().unwrap();
    assert!(rig.subjects().is_empty());
    assert!(
        rig.bench
            .read("var/lib/axiom/last-offsite-session")
            .contains("status=paused")
    );
}

#[test]
fn a_broken_transfer_is_left_to_the_pi_and_still_cleans_up() {
    let rig = rig();
    let export = rig.bench.paths.offsite_export_dir();
    rig.bench
        .route_exit(&format!("rrsync -ro {}", export.display()), 23, "");
    let error = rig.serve().unwrap_err();
    assert_eq!(error.message(), "rrsync ended with status 23.");
    // V-188: the router reconnects every morning; the Pi tries again.
    assert!(rig.subjects().is_empty());
    assert!(rig.bench.read("var/lib/axiom/last-offsite-pull").is_empty());
    let calls = rig.bench.runner.calls();
    assert_eq!(calls.iter().filter(|c| c.program == "umount").count(), 1);
}

#[test]
fn a_busy_export_mount_is_detached_lazily_with_an_alert() {
    let rig = rig();
    let export = rig.bench.paths.offsite_export_dir();
    let target = export.join("nextcloud-aio").display().to_string();
    rig.bench.route_exit(&format!("umount {target}"), 32, "");
    rig.bench
        .route(&format!("fuser -vm {target}"), "root 1 rsync\n");
    rig.bench.route(&format!("umount -l {target}"), "");
    rig.serve().unwrap();
    assert_eq!(
        rig.subjects(),
        vec!["AXIOM offsite export mount was busy".to_owned()]
    );
}

#[test]
fn a_renamed_repository_folder_gets_its_export_mount_point_created() {
    // V-161: after the rename the export folder was missing and every pull
    // was refused.
    let mut rig = rig();
    rig.settings.aio_folder = "server-backup".to_owned();
    let mount = rig.bench.paths.backup_mount().join("server-backup");
    std::fs::create_dir_all(&mount).unwrap();
    let created = rig.bench.paths.offsite_export_dir().join("server-backup");
    assert!(!created.exists());
    let _ = rig.serve();
    assert!(created.is_dir());
    let mode = std::fs::metadata(&created).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
}

#[test]
fn a_broken_export_directory_is_not_repaired_by_creating_folders() {
    let mut rig = rig();
    rig.settings.aio_folder = "server-backup".to_owned();
    let export = rig.bench.paths.offsite_export_dir();
    std::fs::set_permissions(&export, std::fs::Permissions::from_mode(0o755)).unwrap();
    let _ = rig.serve();
    assert!(!export.join("server-backup").exists());
}

#[test]
fn a_running_full_check_postpones_the_pull_without_an_alert() {
    // V-150
    let rig = rig();
    let pid = std::process::id();
    std::fs::create_dir_all(rig.bench.paths.proc_dir().join(pid.to_string())).unwrap();
    let now = || NOW;
    let _hold = crate::repohold::begin(&rig.bench.paths, &now, 36_000).unwrap();
    let error = rig.serve().unwrap_err();
    assert!(error.message().contains("postponed"), "{}", error.message());
    assert!(rig.subjects().is_empty());
    assert!(
        !rig.bench
            .runner
            .calls()
            .iter()
            .any(|c| c.program == "mount"),
        "nothing is mounted"
    );
}

/// The export mount of a killed session; `umount` works if `free`.
struct Leftover<'a> {
    inner: &'a crate::exec::RoutedRunner,
    probe: String,
    free: bool,
    mounted: std::sync::atomic::AtomicBool,
    /// The mount point itself, private again once nothing is mounted on it.
    target: std::path::PathBuf,
}
impl crate::exec::Runner for Leftover<'_> {
    fn run(&self, command: &crate::exec::Command) -> Result<crate::exec::Output> {
        use std::sync::atomic::Ordering::Relaxed;
        let line = command.display();
        if line == self.probe {
            let code = i32::from(!self.mounted.load(Relaxed));
            return Ok(crate::exec::Output::exited(code, "", ""));
        }
        if line.starts_with("umount -- ") {
            let _ = self.inner.run(command);
            if self.free {
                self.mounted.store(false, Relaxed);
                private(&self.target);
            }
            return Ok(crate::exec::Output::exited(i32::from(!self.free), "", ""));
        }
        self.inner.run(command)
    }
}

#[test]
fn a_mount_left_over_from_a_killed_session_is_released() {
    // V-243: it refused every later pull until somebody unmounted it.
    for free in [true, false] {
        let rig = rig();
        let target = rig.bench.paths.offsite_export_dir().join("nextcloud-aio");
        // While mounted, the target shows the permissions of the repository
        // folder (real run on a GitHub runner, V-274).
        std::fs::create_dir_all(&target).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        let world = Leftover {
            target: target.clone(),
            inner: rig.bench.runner.as_ref(),
            probe: format!("mountpoint -q -- {}", target.display()),
            free,
            mounted: true.into(),
        };
        let result = rig.with_runner(&world, |o| {
            o.serve(Some(PULL_USER), Some(REQUEST), "1797000000")
        });
        let calls = rig.bench.runner.calls();
        let mounts = calls.iter().filter(|c| c.program == "mount").count();
        if free {
            assert!(mounts > 0, "the session goes on");
            assert!(rig.bench.log.text().contains("was released"));
        } else {
            assert!(
                result.unwrap_err().message().contains("already mounted"),
                "nothing is mounted over it"
            );
            assert_eq!(mounts, 0);
        }
    }
}

#[test]
fn timeshift_must_exclude_the_export() {
    let rig = rig();
    let conf = rig.bench.write(
        "etc/timeshift/timeshift.json",
        r#"{"btrfs_mode":"false","exclude":[]}"#,
    );
    assert!(conf.exists());
    let refusal = rig.with(|o| o.try_acquire().err().unwrap());
    assert!(
        refusal.reason.starts_with("Timeshift does not exclude"),
        "{refusal:?}"
    );
    assert!(!refusal.retry);
    let export = rig.bench.paths.offsite_export_dir().display().to_string();
    rig.bench.write(
        "etc/timeshift/timeshift.json",
        &format!(r#"{{"btrfs_mode":"false","exclude":["- {export}/**"]}}"#),
    );
    assert!(rig.with(|o| o.try_acquire()).is_ok());
    rig.bench.write(
        "etc/timeshift/timeshift.json",
        r#"{"btrfs_mode":"true","exclude":[]}"#,
    );
    assert!(rig.with(|o| o.try_acquire()).is_ok());
}

#[test]
fn an_unreadable_timeshift_configuration_blocks_but_a_missing_one_does_not() {
    let rig = rig();
    assert!(rig.with(|o| o.try_acquire()).is_ok());
    // A directory in place of the file: reading fails with another error.
    std::fs::create_dir_all(rig.bench.dir.path().join("etc/timeshift/timeshift.json")).unwrap();
    let refusal = rig.with(|o| o.try_acquire().err().unwrap());
    assert!(
        refusal.reason.starts_with("The Timeshift configuration"),
        "{refusal:?}"
    );
    assert!(refusal.reason.contains("is unknown"), "{refusal:?}");
}

#[test]
fn the_check_reports_each_item_and_counts_problems() {
    let rig = rig();
    let mut out = Vec::new();
    rig.with(|o| o.check(true, &mut out)).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.contains("[ok]   aio-borg backup confirmed, run A1\n"),
        "{text}"
    );
    assert!(
        text.contains("[ok]   axiom-backup backup confirmed, run M1\n"),
        "{text}"
    );
    assert!(text.contains("[ok]   rrsync is installed\n"), "{text}");
    assert!(text.ends_with("[note] locks were not probed: a read-only check never touches them\n"));

    std::fs::remove_file(rig.bench.paths.backup_success_file()).unwrap();
    let mut out = Vec::new();
    let error = rig.with(|o| o.check(false, &mut out)).unwrap_err();
    assert_eq!(
        error.message(),
        "The offsite gate would refuse a transfer (2 problem(s))."
    );
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("[fail] No confirmed successful axiom-backup backup is recorded.\n"));
    assert!(text.contains("[fail] rrsync is not installed\n"));
}

#[test]
fn the_manifest_tells_the_pi_about_a_shared_repository() {
    let rig = rig();
    let text = rig.with(|o| {
        let granted = o.try_acquire().ok().unwrap();
        let mut session = Session {
            mounted: Vec::new(),
            manifest: None,
        };
        o.write_manifest(&mut session, &granted, "1797000000")
            .unwrap();
        std::fs::read_to_string(session.manifest.clone().unwrap()).unwrap()
    });
    assert!(text.contains("stale=no\nshared_repository=yes\n"), "{text}");
}

#[test]
fn the_pi_names_its_version_and_a_difference_is_worded() {
    let rig = rig();
    let paths = &rig.bench.paths;
    assert!(pi_version_note(paths).is_none());
    let own = env!("CARGO_PKG_VERSION");
    rig.with(|o| o.serve(Some(PULL_USER), Some(&format!("axiom-hello {own}")), "1"))
        .unwrap();
    assert_eq!(pi_version(paths).unwrap().0, own);
    assert!(pi_version_note(paths).is_none());
    // Who names a version gets the state with the same connection.
    let ask = |who, text| rig.with(|o| o.state_answer(Some(who), Some(text)));
    let answer = ask(PULL_USER, "axiom-hello 0.0.1").unwrap();
    assert!(answer.starts_with("busy=no backup="), "{answer}");
    assert_eq!(ask(PULL_USER, "axiom-hello 1;rm"), None);
    assert_eq!(ask("someone", "axiom-hello 1"), None);
    let note = pi_version_note(paths).unwrap();
    assert!(note.contains("The Pi runs AXIOM 0.0.1"), "{note}");
    assert!(
        rig.with(|o| o.serve(Some(PULL_USER), Some("axiom-hello 1;rm"), "1"))
            .is_err()
    );
    assert_eq!(pi_version(paths).unwrap().0, "0.0.1");
    assert!(
        rig.with(|o| o.serve(Some("someone"), Some("axiom-hello 1"), "1"))
            .is_err()
    );
}

#[test]
fn the_result_of_the_pi_is_kept_and_nothing_else_gets_through() {
    let rig = rig();
    std::fs::create_dir_all(rig.bench.paths.state_dir()).unwrap();
    let tell = |text: &str| {
        rig.with(|o| {
            o.serve(
                Some(PULL_USER),
                Some(&format!("axiom-result {text}")),
                "none",
            )
        })
    };
    tell("status=ok snapshot=2026-12-21_0507 seconds=60 kept=17 bytes=5 disk=40 new=1").unwrap();
    let found = PullResult::read(&rig.bench.paths).unwrap();
    assert!(found.arrived());
    assert_eq!(
        (found.at, found.seconds, found.kept),
        (NOW, Some(60), Some(17))
    );
    assert_eq!((found.bytes, found.disk), (Some(5), Some(40)));
    let reason = plain_reason("the connection broke (rsync status 12).\n<b>$x");
    tell(&format!("status=failed count=1 reason={reason}")).unwrap();
    let found = PullResult::read(&rig.bench.paths).unwrap();
    assert!(!found.arrived());
    assert!(
        found
            .reason
            .starts_with("the connection broke (rsync status 12).")
    );
    for bad in [
        "",
        "status=great",
        "seconds=1",
        "status=ok seconds=-1",
        "status=ok seconds=x",
        "status=ok word",
        "status=failed reason=a\nstatus=ok",
        "status=failed reason=<b>",
        &format!("status=failed reason={}", "a".repeat(700)),
    ] {
        assert!(tell(bad).is_err(), "{bad}");
    }
    assert!(rig.subjects().is_empty());
}

#[test]
fn a_refusal_on_the_second_day_in_a_row_is_an_alert() {
    let rig = rig();
    std::fs::remove_file(rig.bench.paths.aio_success_file()).unwrap();
    let _ = crate::streak::level_after(
        &rig.bench.paths,
        "offsite-refused",
        NOW - 86_400,
        "yesterday",
        2,
        crate::notify::Why::DataAtRisk,
    );
    assert!(rig.serve().is_err());
    assert_eq!(
        rig.subjects(),
        vec!["AXIOM offsite transfer refused".to_owned()]
    );
}

#[test]
fn without_aio_the_local_backup_alone_opens_the_gate() {
    // V-298
    let rig = rig();
    std::fs::remove_file(rig.bench.paths.aio_success_file()).unwrap();
    assert!(rig.with(|o| o.try_acquire().is_err()), "AIO is expected");
    rig.bench.without_aio();
    let text = rig.with(|o| {
        let granted = o.try_acquire().ok().unwrap();
        assert_eq!((granted.age, granted.stale), (3600, false));
        let mut session = Session {
            mounted: Vec::new(),
            manifest: None,
        };
        o.write_manifest(&mut session, &granted, "1797000000")
            .unwrap();
        std::fs::read_to_string(session.manifest.clone().unwrap()).unwrap()
    });
    assert!(
        text.contains("\naio=off\nmanual_backup_timestamp="),
        "{text}"
    );
    assert!(!text.contains("aio_backup_"), "{text}");
    // The other side takes exactly this manifest.
    let judged = crate::pi::pull::verify_manifest(Some(&text), NOW, &TimeZone::UTC).unwrap();
    assert!(!judged.stale && !judged.detail.contains("AIO"));
    let state = rig.with(|o| o.state_answer(Some(PULL_USER), Some(STATE_REQUEST)));
    assert_eq!(
        state.unwrap(),
        format!(
            "busy=no backup={} version={}",
            NOW - 3600,
            env!("CARGO_PKG_VERSION")
        )
    );
    let mut out = Vec::new();
    rig.with(|o| o.check(true, &mut out)).unwrap();
    assert!(!String::from_utf8(out).unwrap().contains("aio-borg"));

    std::fs::remove_file(rig.bench.paths.backup_success_file()).unwrap();
    assert!(rig.with(|o| o.try_acquire().is_err()), "the gate stays");
}

#[test]
fn the_pi_is_asked_for_the_open_ports_only_with_the_cockpit() {
    let rig = rig();
    let ask = || rig.with(|o| o.state_answer(Some(PULL_USER), Some(STATE_REQUEST)));
    assert!(!ask().unwrap().contains("ports="));
    rig.bench.write(
        "proc/net/tcp",
        "  sl  local_address rem_address   st\n\
         0: 00000000:01BB 00000000:0000 0A 0\n\
         1: 0100007F:1538 00000000:0000 0A 0\n",
    );
    let config = rig.bench.read("etc/axiom/config.toml");
    rig.bench.write(
        "etc/axiom/config.toml",
        &format!("{config}\n[web]\nenabled = true\nports = [22]\n"),
    );
    // What only the server itself reaches is not named.
    assert!(ask().unwrap().ends_with(" ports=22,443"), "{:?}", ask());

    let tell = |text: &str| {
        rig.with(|o| {
            o.serve(
                Some(PULL_USER),
                Some(&format!("axiom-ports {text}")),
                "none",
            )
        })
    };
    tell("checked=30 v4=22,443 new=1").unwrap();
    let found = OpenPorts::read(&rig.bench.paths).unwrap();
    assert_eq!((found.at, found.checked), (NOW, 30));
    assert_eq!((found.v4, found.v6), (Some(vec![22, 443]), None));
    for bad in [
        "",
        "checked=30",
        "checked=30 v4=22;id",
        "checked=x v4=1",
        "v4=99999 checked=1",
    ] {
        assert!(tell(bad).is_err(), "{bad}");
    }
    tell("checked=30 v4= v6=443").unwrap();
    let found = OpenPorts::read(&rig.bench.paths).unwrap();
    assert_eq!((found.v4, found.v6), (Some(vec![]), Some(vec![443])));
}
