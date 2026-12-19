use super::*;
use crate::aio::tests::idle_routes;
use crate::exec::RoutedRunner;
use crate::notify::Level;
use crate::record::Facts;
use crate::testing::Bench;
use jiff::tz::TimeZone;

/// 2026-12-12 10:00 UTC.
const NOW: i64 = 1_797_069_600;
const OCC_STATUS: &str = "docker exec -u www-data nextcloud-aio-nextcloud php occ status";

struct Rig {
    bench: Bench,
    settings: Settings,
    locks: Locks,
    facts: Facts,
}

fn rig() -> Rig {
    let bench = Bench::new();
    let mount = bench.paths.backup_mount();
    let aio = mount.join("nextcloud-aio/borg");
    let manual = mount.join("borg");
    std::fs::create_dir_all(&aio).unwrap();
    std::fs::create_dir_all(&manual).unwrap();
    bench.route(&format!("mountpoint -q -- {}", mount.display()), "");
    idle_routes(&bench.runner);
    bench.route(OCC_STATUS, "maintenance: false\nneedsDbUpgrade: false\n");
    for depth in ["--repository-only", "--verify-data"] {
        bench.route(&format!("borg check {depth}"), "");
    }
    let settings = Settings {
        aio_repository: aio.display().to_string(),
        repository: manual.display().to_string(),
        passphrase: "secret".to_owned(),
        aio_passphrase: None,
        restore_sample: false,
        backup_mount: mount,
    };
    let locks = Locks::open(bench.paths.lock_dir()).unwrap();
    std::fs::create_dir_all(bench.paths.state_dir()).unwrap();
    std::fs::create_dir_all(bench.paths.run_dir()).unwrap();
    Rig {
        bench,
        settings,
        locks,
        facts: Facts::none(),
    }
}

impl Rig {
    fn run(&self, depth: Option<Depth>) -> Result<()> {
        let env = Env {
            paths: &self.bench.paths,
            runner: self.bench.runner.as_ref(),
            logger: &self.bench.logger,
            notify: &self.bench.notify,
            history: Some(&self.bench.history),
            facts: &self.facts,
            now: NOW,
            zone: TimeZone::UTC,
            nightly_run_id: None,
        };
        let sleep = |_: Duration| {};
        let clock = || NOW;
        let mut check = BorgCheck::new(&env, &self.settings, &self.locks, &sleep, &clock);
        check.attempts = 2;
        check.run_all(depth)
    }

    fn record(&self, id: &str) -> String {
        self.bench.read(&format!("var/lib/axiom/borg-check-{id}"))
    }

    fn subjects(&self) -> Vec<(Level, String)> {
        self.bench
            .notify
            .sent()
            .into_iter()
            .map(|(level, subject, _)| (level, subject))
            .collect()
    }
}

fn date(text: &str) -> jiff::civil::Date {
    text.parse().unwrap()
}

#[test]
fn the_data_verification_runs_in_the_first_week_of_each_quarter() {
    assert_eq!(Depth::for_date(date("2026-01-07")), Depth::Full);
    assert_eq!(Depth::for_date(date("2026-04-01")), Depth::Full);
    assert_eq!(Depth::for_date(date("2026-10-05")), Depth::Full);
    assert_eq!(Depth::for_date(date("2026-01-08")), Depth::Quick);
    assert_eq!(Depth::for_date(date("2026-02-03")), Depth::Quick);
    assert_eq!(Depth::for_date(date("2026-12-12")), Depth::Quick);
}

#[test]
fn a_quick_check_of_both_repositories_is_recorded_and_stays_quiet() {
    let rig = rig();
    rig.run(Some(Depth::Quick)).unwrap();
    for id in REPOSITORIES {
        let record = rig.record(id);
        assert!(record.contains("status=ok\nmode=quick\n"), "{record}");
        assert!(record.contains("sample=off"), "{record}");
    }
    assert!(rig.subjects().is_empty());
}

#[test]
fn a_completed_data_verification_is_announced() {
    let rig = rig();
    rig.run(Some(Depth::Full)).unwrap();
    assert_eq!(
        rig.subjects(),
        vec![(
            Level::Info,
            "AXIOM Borg data verification completed".to_owned()
        )]
    );
    assert!(rig.record("aio-borg").contains("mode=full"));
}

#[test]
fn the_mode_follows_the_date_when_none_is_given() {
    let rig = rig();
    rig.run(None).unwrap();
    // 2026-12-12 is no first week of a quarter.
    assert!(rig.record("manual-borg").contains("mode=quick"));
}

#[test]
fn an_unmounted_backup_volume_defers_both_checks() {
    let rig = rig();
    let mount = rig.settings.backup_mount.display().to_string();
    rig.bench
        .route_exit(&format!("mountpoint -q -- {mount}"), 1, "");
    let error = rig.run(Some(Depth::Quick)).unwrap_err();
    assert!(error.to_string().contains("was deferred"), "{error}");
    let record = rig.record("aio-borg");
    assert!(record.contains("status=deferred"), "{record}");
    assert!(record.contains("reason=the backup file system is not mounted"));
    assert_eq!(
        rig.subjects(),
        vec![(
            Level::Alert,
            "AXIOM Borg check (quick) could not run completely".to_owned()
        )]
    );
}

#[test]
fn a_failing_borg_check_is_recorded_reported_and_does_not_stop_the_other() {
    let rig = rig();
    rig.bench
        .route_exit("borg check --repository-only", 2, "Segment 4 is corrupt\n");
    let error = rig.run(Some(Depth::Quick)).unwrap_err();
    assert!(error.to_string().contains("check failed"), "{error}");
    for id in REPOSITORIES {
        let record = rig.record(id);
        assert!(record.contains("status=failed"), "{record}");
        assert!(record.contains("exit_status=2"), "{record}");
        assert!(record.contains("reason=borg check exited with status 2"));
    }
    assert_eq!(
        rig.subjects(),
        vec![(
            Level::Alert,
            "AXIOM Borg check (quick) found a problem".to_owned()
        )]
    );
}

#[test]
fn a_missing_repository_directory_is_a_failure() {
    let rig = rig();
    std::fs::remove_dir_all(&rig.settings.repository).unwrap();
    let error = rig.run(Some(Depth::Quick)).unwrap_err();
    assert!(error.to_string().contains("check failed"), "{error}");
    assert!(rig.record("aio-borg").contains("status=ok"));
    let record = rig.record("manual-borg");
    assert!(record.contains("status=failed"), "{record}");
    assert!(record.contains("the repository path is missing or is a symlink"));
}

#[test]
fn a_repository_locked_for_the_whole_waiting_time_is_deferred() {
    let rig = rig();
    let other = Locks::open(rig.bench.paths.lock_dir()).unwrap();
    let held = other
        .repository("manual-borg", LockMode::Exclusive)
        .unwrap();
    assert!(held.is_some());
    let error = rig.run(Some(Depth::Quick)).unwrap_err();
    assert!(error.to_string().contains("was deferred"), "{error}");
    assert!(rig.record("aio-borg").contains("status=ok"));
    let record = rig.record("manual-borg");
    assert!(record.contains("status=deferred"), "{record}");
    assert!(record.contains("stayed locked by another AXIOM task"));
}

#[test]
fn a_busy_aio_defers_only_its_own_repository() {
    let rig = rig();
    rig.bench
        .route(OCC_STATUS, "maintenance: true\nneedsDbUpgrade: false\n");
    let error = rig.run(Some(Depth::Quick)).unwrap_err();
    assert!(error.to_string().contains("was deferred"), "{error}");
    let record = rig.record("aio-borg");
    assert!(record.contains("status=deferred"), "{record}");
    assert!(
        record.contains("stayed busy or could not be judged"),
        "{record}"
    );
    assert!(rig.record("manual-borg").contains("status=ok"));
}

#[test]
fn a_failed_restore_sample_fails_a_passed_check() {
    let mut rig = rig();
    rig.settings.restore_sample = true;
    rig.bench.route(
        "borg list --json --last 60",
        r#"{"archives":[{"name":"nightly-2026-12-12"}]}"#,
    );
    // The fake borg restores nothing, so the sample file is missing.
    let reference = "::nightly-2026-12-12";
    let command = files_command_for_tests(&rig, reference);
    rig.bench.runner.route(
        &command,
        crate::exec::Output::exited(0, "12\tdata/file.txt\n", ""),
    );
    rig.bench
        .route(&format!("borg extract {reference} data/file.txt"), "");
    let error = rig.run(Some(Depth::Quick)).unwrap_err();
    assert!(error.to_string().contains("check failed"), "{error}");
    let record = rig.record("manual-borg");
    assert!(record.contains("status=failed"), "{record}");
    assert!(record.contains("sample=failed"), "{record}");
    assert!(
        record.contains("the check passed, but the restore sample failed: the restored sample file of manual-borg is missing"),
        "{record}"
    );
}

#[test]
fn the_sample_archive_is_the_newest_of_one_series_and_the_series_rotate_by_day() {
    let real = crate::testing::json_fixture("srv", "borg-list-json-last-1-small-repo.txt");
    assert_eq!(sample_archive(&real, 0), Ok("t3".to_owned()));
    assert_eq!(sample_archive(r#"{"archives":[]}"#, 0), Ok(String::new()));
    assert!(
        sample_archive("t3\n", 0)
            .unwrap_err()
            .starts_with("not JSON")
    );
    assert_eq!(sample_archive("{}", 0), Err("no archives list".to_owned()));
    assert!(sample_archive(r#"{"archives":[{}]}"#, 0).is_err());
    let listed = r#"{"archives":[
        {"name":"20261217_010000-nextcloud-aio"},
        {"name":"20261218_010000-nextcloud-aio"},
        {"name":"20261218_030000-srv"},
        {"name":"20261218_030000-srv-matrix"},
        {"name":"20261217_030000-srv-matrix"}]}"#;
    assert_eq!(
        sample_archive(listed, 0),
        Ok("20261218_010000-nextcloud-aio".to_owned())
    );
    assert_eq!(
        sample_archive(listed, 1),
        Ok("20261218_030000-srv".to_owned())
    );
    assert_eq!(
        sample_archive(listed, 2),
        Ok("20261218_030000-srv-matrix".to_owned())
    );
    assert_eq!(sample_archive(listed, 3), sample_archive(listed, 0));
}

#[test]
fn an_archive_free_repository_skips_the_sample_without_failing() {
    let mut rig = rig();
    rig.settings.restore_sample = true;
    rig.bench
        .route("borg list --json --last 60", r#"{"archives":[]}"#);
    rig.run(Some(Depth::Quick)).unwrap();
    let record = rig.record("aio-borg");
    assert!(record.contains("status=ok"), "{record}");
    assert!(record.contains("sample=skipped"), "{record}");
    assert!(
        record.contains("restore sample: aio-borg has no archive"),
        "{record}"
    );
}

#[test]
fn the_history_gets_one_event_per_repository() {
    let rig = rig();
    rig.run(Some(Depth::Quick)).unwrap();
    let events = rig
        .bench
        .history
        .events(&crate::history::Query {
            kind: Some("bchk".to_owned()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(events.len(), 2, "{events:?}");
}

#[test]
fn the_aio_repository_uses_its_own_passphrase_when_set() {
    let mut settings = rig().settings;
    assert_eq!(settings.passphrase_for("aio-borg"), "secret");
    settings.aio_passphrase = Some("aio".to_owned());
    assert_eq!(settings.passphrase_for("aio-borg"), "aio");
    assert_eq!(settings.passphrase_for("manual-borg"), "secret");
}

fn files_command_for_tests(rig: &Rig, reference: &str) -> String {
    let _ = RoutedRunner::new();
    // Rebuild the check only to ask for the exact command line.
    let env = Env {
        paths: &rig.bench.paths,
        runner: rig.bench.runner.as_ref(),
        logger: &rig.bench.logger,
        notify: &rig.bench.notify,
        history: None,
        facts: &rig.facts,
        now: NOW,
        zone: TimeZone::UTC,
        nightly_run_id: None,
    };
    let sleep = |_: Duration| {};
    let clock = || NOW;
    let check = BorgCheck::new(&env, &rig.settings, &rig.locks, &sleep, &clock);
    files_command(
        &check,
        "manual-borg",
        reference,
        &[
            &SAMPLE_MAX_BYTES.to_string(),
            &SAMPLE_SCAN_LIMIT.to_string(),
            &(NOW / 86_400).to_string(),
        ],
    )
    .display()
}

/// Runs the real awk program over a listing; returns its answer.
fn draw(listing: &str, seed: u32) -> String {
    use std::io::Write as _;
    let mut child = std::process::Command::new("awk")
        .args(["-F", "\t", "-v", "max=1048576", "-v", "limit=1000", "-v"])
        .arg(format!("seed={seed}"))
        .arg(SAMPLE_AWK)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(listing.as_bytes())
        .unwrap();
    String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
}

#[test]
fn the_sample_is_drawn_from_the_whole_listing_and_is_the_same_all_day() {
    use std::fmt::Write as _;
    let mut listing = String::new();
    for n in 0..300 {
        let _ = writeln!(listing, "-rw-r--r--\t{}\tdata/file{n}", n + 1);
    }
    listing.push_str("drwxr-xr-x\t0\tdata\nlrwxrwxrwx\t3\tdata/link\n-rw-r--r--\t9999999\tdata/big\n-rw-r--r--\t0\tdata/empty\n");
    let mut seen = std::collections::BTreeSet::new();
    for seed in 1..41 {
        let first = draw(&listing, seed);
        assert_eq!(first, draw(&listing, seed), "seed {seed} is stable");
        let (size, path) = first.trim_end().split_once('\t').unwrap();
        assert!(path.starts_with("data/file"), "{first}");
        assert_eq!(
            size.parse::<usize>().unwrap(),
            path[9..].parse::<usize>().unwrap() + 1
        );
        seen.insert(path.to_owned());
    }
    assert!(
        seen.len() > 20,
        "different days draw different files: {}",
        seen.len()
    );
    assert!(
        seen.iter().any(|p| p[9..].parse::<usize>().unwrap() >= 200),
        "files beyond the first 200 are drawn too"
    );
    assert_eq!(draw("drwxr-xr-x\t0\tdata\n", 1), "");
}

#[test]
fn one_function_decides_whether_the_repository_is_shared() {
    let mount = std::path::Path::new("/mnt/data-backup");
    let aio = "/mnt/data-backup/server-backup/borg";
    assert!(is_shared(Some(aio), aio, mount));
    assert!(is_shared(
        Some(aio),
        "/mnt/data-backup/server-backup/borg/",
        mount
    ));
    assert!(!is_shared(Some(aio), "/mnt/data-backup/manual-borg", mount));
    // Without AIO_BORG_REPO the default folder counts.
    assert!(is_shared(
        None,
        "/mnt/data-backup/nextcloud-aio/borg",
        mount
    ));
    assert!(is_shared(
        Some(""),
        "/mnt/data-backup/nextcloud-aio/borg",
        mount
    ));
    assert!(
        !is_shared(None, "", mount),
        "no repository is no shared one"
    );
}

#[test]
fn the_old_operation_with_two_repositories_is_named_and_the_shared_one_is_quiet() {
    use crate::config::{Config, Value};
    let text = |v: &str| Value::Text(v.to_owned());
    let paths = crate::paths::Paths::with_root(std::path::Path::new("/"));
    let two = Config::with_values(vec![
        ("BORG_REPO", text("/mnt/data-backup/manual-borg")),
        ("AIO_BORG_REPO", text("/mnt/data-backup/nextcloud-aio/borg")),
    ]);
    let warning = two_repositories_warning(&two, &paths).expect("two repositories");
    assert!(warning.contains("manual-borg"));
    assert!(warning.contains("one shared repository"), "{warning}");
    let one = Config::with_values(vec![
        ("BORG_REPO", text("/mnt/data-backup/nextcloud-aio/borg")),
        ("AIO_BORG_REPO", text("/mnt/data-backup/nextcloud-aio/borg")),
    ]);
    assert_eq!(two_repositories_warning(&one, &paths), None);
    // Without AIO there is only AXIOM's repository: nothing to warn about.
    let alone = Config::with_values(vec![("BORG_REPO", text("/srv/borg"))]);
    assert_eq!(two_repositories_warning(&alone, &paths), None);
}
