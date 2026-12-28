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
    std::fs::create_dir_all(&aio).unwrap();
    bench.route(&format!("mountpoint -q -- {}", mount.display()), "");
    idle_routes(&bench.runner);
    bench.route(OCC_STATUS, "maintenance: false\nneedsDbUpgrade: false\n");
    for depth in ["--repository-only", "--verify-data"] {
        bench.route(&format!("borg check {depth}"), "");
    }
    let settings = Settings {
        repository: aio.display().to_string(),
        passphrase: "secret".to_owned(),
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
            aio: self.bench.aio(),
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

    fn outlook(&self, depth: Depth) -> String {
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
            aio: self.bench.aio(),
        };
        BorgCheck::new(&env, &self.settings, &self.locks, &|_| {}, &|| NOW).outlook(Some(depth))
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
fn a_quick_check_of_both_repositories_is_recorded_and_reported() {
    // V-209: even the quick check says what it checked.
    let rig = rig();
    rig.run(Some(Depth::Quick)).unwrap();
    let id = REPOSITORY;
    let record = rig.record(id);
    assert!(record.contains("status=ok\nmode=quick\n"), "{record}");
    assert!(record.contains("sample=off"), "{record}");
    assert_eq!(
        rig.subjects(),
        vec![(Level::Info, "AXIOM Borg check (quick) completed".to_owned())]
    );
    let sent = rig.bench.notify.sent();
    let (_, _, text) = sent.last().unwrap();
    assert!(
        text.starts_with("Depth: quick (repository structure only, no data read)\nErrors: none\n"),
        "{text}"
    );
    let id = REPOSITORY;
    assert!(
        text.contains(&format!("{id}: ok - the check found no problems in")),
        "{text}"
    );
}

#[test]
fn a_completed_data_verification_is_announced() {
    let rig = rig();
    rig.run(Some(Depth::Full)).unwrap();
    // V-150: the start is announced once, the end once; the marker is gone
    // and the end is recorded for the monitor.
    assert_eq!(
        rig.subjects(),
        vec![
            (
                Level::Info,
                "AXIOM Borg data verification started".to_owned()
            ),
            (
                Level::Info,
                "AXIOM Borg data verification completed".to_owned()
            )
        ]
    );
    assert!(rig.record("aio-borg").contains("mode=full"));
    assert!(crate::repohold::active(&rig.bench.paths).is_none());
    assert!(crate::repohold::last_end(&rig.bench.paths) > 0);
}

#[test]
fn a_second_check_during_a_full_one_is_skipped_without_a_message() {
    // V-150
    let rig = rig();
    let pid = std::process::id();
    std::fs::create_dir_all(rig.bench.paths.proc_dir().join(pid.to_string())).unwrap();
    let now = || 1_796_899_100;
    let _hold = crate::repohold::begin(&rig.bench.paths, &now, 36_000).unwrap();
    rig.run(Some(Depth::Quick)).unwrap();
    assert!(rig.subjects().is_empty());
    assert!(rig.record("aio-borg").is_empty());
}

#[test]
fn the_mode_follows_the_date_when_none_is_given() {
    let rig = rig();
    rig.run(None).unwrap();
    // 2026-12-12 is no first week of a quarter.
    assert!(rig.record("aio-borg").contains("mode=quick"));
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
    // V-230: once is an info, the second week in a row an alert.
    let title = "AXIOM Borg check (quick) could not run completely".to_owned();
    assert_eq!(rig.subjects(), vec![(Level::Info, title.clone())]);
    let file = rig.bench.paths.state_dir().join("streaks");
    let line = std::fs::read_to_string(&file).unwrap();
    let day: i64 = line.split('\t').nth(1).unwrap().parse().unwrap();
    std::fs::write(&file, format!("1\t{}\t{DEFERRED_KEY}\n", day - 7)).unwrap();
    rig.run(Some(Depth::Quick)).unwrap_err();
    assert_eq!(
        rig.subjects().last().unwrap(),
        &(Level::Alert(crate::notify::Why::DataAtRisk), title)
    );
}

#[test]
fn a_failing_borg_check_is_recorded_reported_and_does_not_stop_the_other() {
    let rig = rig();
    rig.bench
        .route_exit("borg check --repository-only", 2, "Segment 4 is corrupt\n");
    let error = rig.run(Some(Depth::Quick)).unwrap_err();
    assert!(error.to_string().contains("check failed"), "{error}");
    let id = REPOSITORY;
    let record = rig.record(id);
    assert!(record.contains("status=failed"), "{record}");
    assert!(record.contains("exit_status=2"), "{record}");
    assert!(record.contains("reason=borg check exited with status 2"));
    assert_eq!(
        rig.subjects(),
        vec![(
            Level::Alert(crate::notify::Why::DataAtRisk),
            "AXIOM Borg check (quick) found a problem".to_owned()
        )]
    );
}

#[test]
fn a_check_stopped_by_ctrl_c_is_no_failure_no_incident_and_no_alert() {
    // V-156/V-158: `borg check exited with status 127` after Strg+C.
    let rig = rig();
    rig.bench
        .runner
        .route_interrupted("borg check --repository-only", 2);
    let stop = crate::signals::pretend_stop(2);
    let error = rig.run(Some(Depth::Quick)).unwrap_err();
    drop(stop);
    assert_eq!(error.signal(), Some(2), "{error}");
    assert!(rig.subjects().is_empty(), "{:?}", rig.subjects());
    assert!(rig.record("aio-borg").is_empty(), "no result is recorded");
    let incidents = std::fs::read_dir(rig.bench.paths.state_dir())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("incident-"))
        .count();
    assert_eq!(incidents, 0);
}

#[test]
fn a_missing_repository_directory_is_a_failure() {
    let rig = rig();
    std::fs::remove_dir_all(&rig.settings.repository).unwrap();
    let error = rig.run(Some(Depth::Quick)).unwrap_err();
    assert!(error.to_string().contains("check failed"), "{error}");
    let record = rig.record("aio-borg");
    assert!(record.contains("status=failed"), "{record}");
    assert!(record.contains("the repository path is missing or is a symlink"));
}

#[test]
fn a_repository_locked_for_the_whole_waiting_time_is_deferred() {
    let rig = rig();
    let other = Locks::open(rig.bench.paths.lock_dir()).unwrap();
    let held = other.repository("aio-borg", LockMode::Exclusive).unwrap();
    assert!(held.is_some());
    let error = rig.run(Some(Depth::Quick)).unwrap_err();
    assert!(error.to_string().contains("was deferred"), "{error}");
    let record = rig.record("aio-borg");
    assert!(record.contains("status=deferred"), "{record}");
    assert!(record.contains("stayed locked by another AXIOM task"));
}

#[test]
fn a_busy_aio_defers_the_check() {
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
    let record = rig.record("aio-borg");
    assert!(record.contains("status=failed"), "{record}");
    assert!(record.contains("sample=failed"), "{record}");
    assert!(
        record.contains("the check passed, but the restore sample failed: the restored sample file of aio-borg is missing"),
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
fn the_history_gets_one_event_for_the_repository() {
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
    assert_eq!(events.len(), 1, "{events:?}");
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
        aio: rig.bench.aio(),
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
fn leftover_keys_of_the_old_operation_are_named() {
    use crate::config::{Config, Value};
    let text = |v: &str| Value::Text(v.to_owned());
    let old = Config::with_values(vec![
        ("BORG_REPO", text("/mnt/data-backup/nextcloud-aio/borg")),
        ("AIO_BORG_REPO", text("/mnt/data-backup/nextcloud-aio/borg")),
    ]);
    let warning = old_keys_warning(&old).expect("old key");
    assert!(warning.contains("AIO_BORG_REPO"), "{warning}");
    let new = Config::with_values(vec![("BORG_REPO", text("/srv/borg"))]);
    assert_eq!(old_keys_warning(&new), None);
}

#[test]
fn without_aio_the_check_does_not_wait_for_it() {
    // V-298: the same machine answers "busy", nobody asks.
    let rig = rig();
    rig.bench.without_aio();
    rig.bench
        .route(OCC_STATUS, "maintenance: true\nneedsDbUpgrade: false\n");
    rig.run(Some(Depth::Quick)).unwrap();
    assert!(rig.record(REPOSITORY).contains("status=ok"));
}

#[test]
fn a_check_by_hand_says_first_how_long_the_last_one_took() {
    // V-488: started by accident, about two hours.
    let rig = rig();
    assert!(rig.outlook(Depth::Quick).contains("not known yet"));
    for (mode, status, seconds) in [
        ("full", "ok", 7500),
        ("quick", "ok", 90),
        ("full", "deferred", 1),
    ] {
        rig.bench
            .history
            .try_record(
                NOW,
                "bchk",
                None,
                &[
                    ("mode", mode.into()),
                    ("st", status.into()),
                    ("d", seconds.into()),
                ],
            )
            .unwrap();
    }
    assert_eq!(
        rig.outlook(Depth::Full),
        "The last full check took 2 h 5 min (2026-12-12). Ctrl+C stops it without harm; the last result stays."
    );
}
