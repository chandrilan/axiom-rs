use super::*;
use crate::exec::{Output, RoutedRunner, Runner};
use crate::lock::Locks;
use crate::notify::{Channel, RecordingNotify};
use crate::record::Facts;
use crate::testing::{Bench, fixture};
use jiff::tz::TimeZone;
use serde_json::{Map, Value};
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;

/// 2026-12-10 02:04:01 UTC (a Thursday).
const NOW: i64 = 1_796_868_241;

struct World {
    bench: Bench,
    notify: RecordingNotify,
    facts: Facts,
    settings: Settings,
}

impl World {
    fn new() -> Self {
        let bench = Bench::new();
        let settings = Settings::defaults(&bench.paths);
        std::fs::create_dir_all(&settings.snapshot_dir).unwrap();
        let mount = bench.paths.backup_mount().display().to_string();
        bench.route(&format!("mountpoint -q -- {mount}"), "");
        bench.route(
            &format!("df -Pk -- {mount}"),
            "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sdc1 3844549616 1008358372 2640980992 28% /mnt/data-backup\n",
        );
        bench.route(
            &format!("df -Pi -- {mount}"),
            "Filesystem Inodes IUsed IFree IUse% Mounted on\n/dev/sdc1 244187136 500000 243687136 1% /mnt/data-backup\n",
        );
        Self {
            bench,
            notify: RecordingNotify::new(Channel::Matrix),
            facts: Facts::none(),
            settings,
        }
    }

    /// A snapshot directory with `info.json` like Timeshift writes it.
    fn snapshot(&self, name: &str, comment: &str, tags: &str) {
        let dir = self.settings.snapshot_dir.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("info.json"),
            format!("{{\n  \"comments\" : \"{comment}\",\n  \"tags\" : \"{tags}\",\n  \"type\" : \"rsync\"\n}}"),
        )
        .unwrap();
    }

    fn env<'a>(&'a self, runner: &'a dyn Runner, now: i64, zone: TimeZone) -> Env<'a> {
        Env {
            paths: &self.bench.paths,
            runner,
            logger: &self.bench.logger,
            notify: &self.notify,
            history: Some(&self.bench.history),
            facts: &self.facts,
            now,
            zone,
            nightly_run_id: Some("20261210T030001-1".to_owned()),
            aio: self.bench.aio(),
        }
    }

    fn lock(&self) -> MaintenanceLock {
        Locks::open(self.bench.paths.lock_dir())
            .unwrap()
            .maintenance()
            .unwrap()
            .unwrap()
    }
}

/// Plays Timeshift: `--create` makes a snapshot directory, `--delete`
/// removes one, both after the configured outcome.
struct FakeTimeshift<'a> {
    inner: &'a RoutedRunner,
    world: &'a World,
    create_code: i32,
    make_snapshot: bool,
    delete_removes: bool,
    delete_code: i32,
    /// How many `--create` calls die with SIGSEGV before one works.
    crashes_left: Mutex<u32>,
    calls: Mutex<Vec<String>>,
}

/// What a crashed `timeshift --create` looks like: SIGSEGV after 25 s.
fn segfault() -> Output {
    Output {
        status: Status::Signaled(11),
        stdout: "Creating new backup...\n".to_owned(),
        stderr: String::new(),
        elapsed: Duration::from_secs(25),
    }
}

impl<'a> FakeTimeshift<'a> {
    fn new(world: &'a World) -> Self {
        Self {
            inner: &world.bench.runner,
            world,
            create_code: 0,
            make_snapshot: true,
            delete_removes: true,
            delete_code: 0,
            crashes_left: Mutex::new(0),
            calls: Mutex::new(Vec::new()),
        }
    }
}

impl Runner for FakeTimeshift<'_> {
    fn run(&self, command: &Command) -> Result<Output> {
        let line = command.display();
        self.calls.lock().unwrap().push(line.clone());
        if command.program == "timeshift" {
            let args = &command.args;
            if args[0] == "--create" {
                {
                    let mut left = self.crashes_left.lock().unwrap();
                    if *left > 0 {
                        *left -= 1;
                        // a crashed run leaves a directory without info.json
                        std::fs::create_dir_all(
                            self.world.settings.snapshot_dir.join("2026-12-10_03-04-22"),
                        )
                        .unwrap();
                        return Ok(segfault());
                    }
                }
                if self.make_snapshot {
                    let comment = args.last().unwrap();
                    self.world.snapshot("2026-12-10_03-04-23", comment, "daily");
                }
                return Ok(Output::exited(self.create_code, "creating\n", ""));
            }
            if args[0] == "--delete" {
                if self.delete_removes {
                    let _ =
                        std::fs::remove_dir_all(self.world.settings.snapshot_dir.join(&args[2]));
                }
                return Ok(Output::exited(self.delete_code, "", ""));
            }
        }
        self.inner.run(command)
    }
}

/// Answers every `timeshift` call with a fixed output.
struct TimesOut<'a>(&'a RoutedRunner, Output);

impl Runner for TimesOut<'_> {
    fn run(&self, command: &Command) -> Result<Output> {
        if command.program == "timeshift" {
            return Ok(self.1.clone());
        }
        self.0.run(command)
    }
}

/// Plays `diff`, which differs on purpose, and notes the call.
struct Diff<'a>(&'a RoutedRunner, Mutex<Vec<String>>);

impl Runner for Diff<'_> {
    fn run(&self, command: &Command) -> Result<Output> {
        if command.program == "diff" {
            self.1.lock().unwrap().push(command.display());
            return Ok(Output::exited(1, "--- diff output ---\n", ""));
        }
        self.0.run(command)
    }
}

fn berlin() -> TimeZone {
    TimeZone::get("Europe/Berlin").unwrap()
}

fn comment() -> &'static str {
    "axiom nightly 20261210T030001-1"
}

// --- snapshot ------------------------------------------------------------

#[test]
fn a_snapshot_is_created_checked_on_disk_and_old_ones_are_pruned() {
    let w = World::new();
    w.snapshot("2026-12-06_03-00-00", "axiom nightly a", "daily");
    w.snapshot("2026-12-07_03-00-00", "axiom nightly b", "daily");
    w.snapshot("2026-12-08_03-04-39", "axiom nightly c", "daily");
    w.snapshot("2026-12-09_03-06-12", "axiom nightly d", "daily");
    w.snapshot("2026-12-05_12-00-00", "by hand", "ondemand");
    let runner = FakeTimeshift::new(&w);
    let env = w.env(&runner, NOW, berlin());
    snapshot(&env, &w.settings, &w.lock()).unwrap();

    let calls = runner.calls.lock().unwrap().clone();
    let create = calls
        .iter()
        .find(|c| c.starts_with("timeshift --create"))
        .unwrap();
    assert_eq!(
        create,
        &format!(
            "timeshift --create --scripted --tags D --comments {}",
            comment()
        )
    );
    let left: Vec<String> = read_snapshots(&w.settings.snapshot_dir)
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect();
    // keep 3 daily AXIOM snapshots (the new one counts), the foreign one stays
    assert_eq!(
        left,
        [
            "2026-12-05_12-00-00",
            "2026-12-08_03-04-39",
            "2026-12-09_03-06-12",
            "2026-12-10_03-04-23",
        ]
    );
    assert!(
        calls.contains(&"timeshift --delete --snapshot 2026-12-06_03-00-00 --scripted".to_owned())
    );
    assert!(w.notify.sent().is_empty(), "success is quiet");
}

#[test]
fn on_sundays_the_snapshot_also_carries_the_weekly_tag_if_weeklies_are_kept() {
    let mut w = World::new();
    let sunday = NOW + 3 * 86_400; // 2026-12-13
    let tags_of = |w: &World| {
        let runner = FakeTimeshift::new(w);
        let env = w.env(&runner, sunday, berlin());
        snapshot(&env, &w.settings, &w.lock()).unwrap();
        let calls = runner.calls.lock().unwrap().clone();
        calls
            .iter()
            .find(|c| c.starts_with("timeshift --create"))
            .unwrap()
            .clone()
    };
    assert!(
        tags_of(&w).contains("--tags D --comments"),
        "weekly count is 0"
    );
    w.settings.keep_weekly = 4;
    assert!(tags_of(&w).contains("--tags D,W --comments"));
}

#[test]
fn the_weekday_is_the_local_one() {
    // Saturday 23:30 UTC is already Sunday in Berlin
    let w = World::new();
    let mut settings = w.settings.clone();
    settings.keep_weekly = 1;
    let saturday_2330_utc = jiff::civil::date(2026, 12, 12)
        .at(23, 30, 0, 0)
        .to_zoned_datetime(TimeZone::UTC)
        .unwrap()
        .timestamp()
        .as_second();
    let runner = FakeTimeshift::new(&w);
    let env = w.env(&runner, saturday_2330_utc, berlin());
    snapshot(&env, &settings, &w.lock()).unwrap();
    let calls = runner.calls.lock().unwrap().clone();
    assert!(calls.iter().any(|c| c.contains("--tags D,W")), "{calls:?}");
}

#[test]
fn every_failure_leaves_evidence_an_incident_and_an_alert() {
    let w = World::new();
    let mut runner = FakeTimeshift::new(&w);
    runner.create_code = 3;
    let env = w.env(&runner, NOW, berlin());
    let err = snapshot_pausing(&env, &w.settings, &w.lock(), |_| {}).unwrap_err();
    assert_eq!(
        err.message(),
        "Timeshift snapshot failed: timeshift --create ended with status 3 after 0s, on all 4 attempts"
    );
    let sent = w.notify.sent();
    assert_eq!(sent.len(), 1);
    // V-157: the first night is a report line, not an alert.
    assert_eq!(sent[0].0, crate::notify::Level::Info);
    assert_eq!(sent[0].1, "AXIOM: Timeshift snapshot failed");
    assert_eq!(
        sent[0].2,
        "timeshift --create ended with status 3 after 0s, on all 4 attempts. The system has no fresh way back for the next update."
    );
    let state = w.bench.paths.state_dir();
    let incident = std::fs::read_dir(&state)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("incident-")
        })
        .expect("incident file");
    let text = std::fs::read_to_string(incident).unwrap();
    assert!(
        text.contains("summary=Timeshift snapshot failed: timeshift --create ended with status 3 after 0s, on all 4 attempts"),
        "{text}"
    );
    assert!(text.contains("details:\nevidence: "), "{text}");
    let evidence: Vec<_> = std::fs::read_dir(state.join("evidence")).unwrap().collect();
    assert_eq!(evidence.len(), 1);
}

#[test]
fn during_the_nightly_run_a_failure_is_a_fact_not_an_alert() {
    let mut w = World::new();
    let run = w.bench.paths.run_dir();
    std::fs::create_dir_all(&run).unwrap();
    let file = run.join(".axiom.AbC123xy");
    std::fs::write(&file, "").unwrap();
    w.facts = Facts::at(file.clone());
    let mut runner = FakeTimeshift::new(&w);
    runner.create_code = 1;
    let env = w.env(&runner, NOW, berlin());
    snapshot_pausing(&env, &w.settings, &w.lock(), |_| {}).unwrap_err();
    assert!(w.notify.sent().is_empty());
    assert_eq!(
        std::fs::read_to_string(file).unwrap(),
        "timeshift_warning\ttimeshift --create ended with status 1 after 0s, on all 4 attempts\n"
    );
}

#[test]
fn a_missing_snapshot_after_success_is_a_failure() {
    let w = World::new();
    let mut runner = FakeTimeshift::new(&w);
    runner.make_snapshot = false;
    let env = w.env(&runner, NOW, berlin());
    let err = snapshot(&env, &w.settings, &w.lock()).unwrap_err();
    assert_eq!(
        err.message(),
        format!(
            "Timeshift snapshot failed: timeshift --create reported success, but no snapshot with the comment '{}' exists",
            comment()
        )
    );
}

#[test]
fn an_unreadable_snapshot_directory_is_a_failure() {
    let w = World::new();
    std::fs::remove_dir_all(&w.settings.snapshot_dir).unwrap();
    let mut runner = FakeTimeshift::new(&w);
    runner.make_snapshot = false;
    let env = w.env(&runner, NOW, berlin());
    let err = snapshot(&env, &w.settings, &w.lock()).unwrap_err();
    assert!(
        err.message()
            .ends_with("the snapshot directory cannot be read after the snapshot")
    );
}

#[test]
fn a_timed_out_create_names_the_limit() {
    let w = World::new();
    let timed_out = Output {
        status: Status::TimedOut,
        elapsed: Duration::from_hours(1),
        ..Output::exited(0, "", "")
    };
    let runner = TimesOut(&w.bench.runner, timed_out);
    let env = w.env(&runner, NOW, berlin());
    let err = snapshot(&env, &w.settings, &w.lock()).unwrap_err();
    assert_eq!(
        err.message(),
        "Timeshift snapshot failed: timeshift --create did not finish within 3600s and was stopped"
    );
}

#[test]
fn an_unmounted_backup_disk_or_too_little_space_stops_before_timeshift_runs() {
    let w = World::new();
    let mount = w.bench.paths.backup_mount().display().to_string();
    w.bench
        .route_exit(&format!("mountpoint -q -- {mount}"), 32, "");
    let runner = FakeTimeshift::new(&w);
    let env = w.env(&runner, NOW, berlin());
    let err = snapshot(&env, &w.settings, &w.lock()).unwrap_err();
    assert_eq!(
        err.message(),
        format!("Timeshift snapshot failed: the backup disk {mount} is not mounted")
    );
    assert!(
        !runner
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c.starts_with("timeshift"))
    );

    let w = World::new();
    let mount = w.bench.paths.backup_mount().display().to_string();
    let mut settings = w.settings.clone();
    settings.min_free_gib = 9_999;
    let runner = FakeTimeshift::new(&w);
    let env = w.env(&runner, NOW, berlin());
    let err = snapshot(&env, &settings, &w.lock()).unwrap_err();
    assert_eq!(
        err.message(),
        format!(
            "Timeshift snapshot failed: less than 9999 GiB free on {mount} (TIMESHIFT_MIN_FREE_GIB)"
        )
    );
}

#[test]
fn a_failed_cleanup_says_the_new_snapshot_is_a_way_back() {
    let w = World::new();
    w.snapshot("2026-12-01_03-00-00", "axiom nightly old", "daily");
    w.snapshot("2026-12-02_03-00-00", "axiom nightly old2", "daily");
    w.snapshot("2026-12-03_03-00-00", "axiom nightly old3", "daily");
    let mut runner = FakeTimeshift::new(&w);
    runner.delete_removes = false;
    let env = w.env(&runner, NOW, berlin());
    let err = snapshot(&env, &w.settings, &w.lock()).unwrap_err();
    assert_eq!(
        err.message(),
        "Timeshift snapshot failed: the snapshot 2026-12-10_03-04-23 was created, but the cleanup failed: timeshift --delete 2026-12-01_03-00-00 reported success, but the snapshot is still there"
    );
    assert_eq!(
        w.notify.sent()[0].2,
        "the snapshot 2026-12-10_03-04-23 was created, but the cleanup failed: timeshift --delete 2026-12-01_03-00-00 reported success, but the snapshot is still there. The new snapshot is a way back; older AXIOM snapshots were not removed and take space."
    );

    let w = World::new();
    for (n, c) in ["a", "b", "c"].iter().enumerate() {
        w.snapshot(
            &format!("2026-12-0{}_03-00-00", n + 1),
            &format!("axiom nightly {c}"),
            "daily",
        );
    }
    let mut runner = FakeTimeshift::new(&w);
    runner.delete_code = 5;
    let env = w.env(&runner, NOW, berlin());
    let err = snapshot(&env, &w.settings, &w.lock()).unwrap_err();
    assert!(
        err.message()
            .contains("timeshift --delete 2026-12-01_03-00-00 ended with status 5")
    );
}

#[test]
fn pruning_keeps_the_newest_daily_and_weekly_ones_and_never_foreign_snapshots() {
    let mut w = World::new();
    w.settings.keep_daily = 2;
    w.settings.keep_weekly = 1;
    w.snapshot("2026-11-29_03-00-00", "axiom nightly 1", "daily weekly");
    w.snapshot("2026-12-06_03-00-00", "axiom nightly 2", "daily weekly");
    w.snapshot("2026-12-07_03-00-00", "axiom nightly 3", "daily");
    w.snapshot("2026-12-08_03-00-00", "Timeshift own", "daily");
    w.snapshot("2026-12-09_03-00-00", "axiom nightly 4", "daily");
    let runner = FakeTimeshift::new(&w);
    let env = w.env(&runner, NOW, berlin());
    snapshot(&env, &w.settings, &w.lock()).unwrap();
    let left: Vec<String> = read_snapshots(&w.settings.snapshot_dir)
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect();
    // daily: new + 12-09; weekly: 12-06; 11-29 and 12-07 go; foreign stays
    assert_eq!(
        left,
        [
            "2026-12-06_03-00-00",
            "2026-12-08_03-00-00",
            "2026-12-09_03-00-00",
            "2026-12-10_03-04-23",
        ]
    );
}

// --- settings and snapshot files ---------------------------------------------

#[test]
fn snapshot_names_comments_and_tags_come_from_the_directories() {
    let w = World::new();
    w.snapshot("2026-12-09_03-06-12", "axiom nightly x", "daily");
    std::fs::create_dir_all(w.settings.snapshot_dir.join("not-a-snapshot")).unwrap();
    std::fs::write(
        w.settings.snapshot_dir.join("2026-12-01_00-00-00"),
        "a file",
    )
    .unwrap();
    let broken = w.settings.snapshot_dir.join("2026-12-02_00-00-00");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("info.json"), "{not json").unwrap();
    let found = read_snapshots(&w.settings.snapshot_dir).unwrap();
    assert_eq!(
        found,
        [
            Snapshot {
                name: "2026-12-02_00-00-00".into(),
                comment: String::new(),
                tags: String::new(),
                complete: false
            },
            Snapshot {
                name: "2026-12-09_03-06-12".into(),
                comment: "axiom nightly x".into(),
                tags: "daily".into(),
                complete: true
            },
        ]
    );
    assert!(found[1].is_axiom() && !found[0].is_axiom());
    assert!(read_snapshots(&w.settings.snapshot_dir.join("missing")).is_err());
}

#[test]
fn the_real_info_json_of_the_server_is_understood() {
    let w = World::new();
    let info = fixture("timeshift-info");
    let first = info.split("}{").next().unwrap().to_owned() + "}";
    let dir = w.settings.snapshot_dir.join("2026-12-08_03-04-39");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("info.json"), first).unwrap();
    let found = read_snapshots(&w.settings.snapshot_dir).unwrap();
    assert_eq!(found[0].comment, "axiom nightly 20261208T030001-1788759");
    assert_eq!(found[0].tags, "daily");
}

#[test]
fn settings_use_defaults_and_clamp_odd_values() {
    use crate::config::{Config, Value as V};
    let b = Bench::new();
    let load = |pairs: Vec<(&str, V)>| Config::with_values(pairs);
    let defaults = Settings::from_config(&load(vec![]), &b.paths);
    assert_eq!(defaults, Settings::defaults(&b.paths));
    let set = Settings::from_config(
        &load(vec![
            ("TIMESHIFT_KEEP_DAILY", V::Integer(5000)),
            ("TIMESHIFT_KEEP_WEEKLY", V::Integer(2)),
            ("TIMESHIFT_MIN_FREE_GIB", V::Integer(50)),
            ("TIMESHIFT_ENABLED", V::Bool(false)),
            ("TIMESHIFT_SNAPSHOT_DIR", V::Text("/x/y".into())),
        ]),
        &b.paths,
    );
    assert_eq!(set.keep_daily, 999);
    assert_eq!(set.keep_weekly, 2);
    assert_eq!(set.min_free_gib, 50);
    assert_eq!(set.enabled, Some(false));
    assert_eq!(set.snapshot_dir, PathBuf::from("/x/y"));
    let zero = Settings::from_config(
        &load(vec![
            ("TIMESHIFT_KEEP_DAILY", V::Integer(0)),
            ("TIMESHIFT_MIN_FREE_GIB", V::Integer(99_999_999)),
        ]),
        &b.paths,
    );
    assert_eq!(
        zero.keep_daily, 3,
        "daily needs at least 1; 0 counts as unset"
    );
    assert_eq!(zero.min_free_gib, 20);
}

#[test]
fn enabled_follows_the_setting_or_installation_and_setup() {
    let b = Bench::new();
    let mut s = Settings::defaults(&b.paths);
    assert!(!s.enabled(&b.paths, true), "not set up");
    b.write("etc/timeshift/timeshift.json", "{}");
    assert!(s.enabled(&b.paths, true));
    assert!(!s.enabled(&b.paths, false), "not installed");
    s.enabled = Some(true);
    assert!(s.enabled(&b.paths, false));
    s.enabled = Some(false);
    assert!(!s.enabled(&b.paths, true));
}

// --- configuration, deviations, setup, status --------------------------------------

const EXCLUDES: &str =
    "# comment\n/var/cache/**\n\n  /opt/docker/**  # inline\n- /home/user1/.cache/**\n";

fn configured(w: &World) {
    w.bench
        .write("etc/timeshift/timeshift.json", &fixture("timeshift-config"));
    w.bench.write("etc/axiom/timeshift-excludes.list", EXCLUDES);
}

#[test]
fn the_real_configuration_of_the_server_has_no_deviations() {
    let w = World::new();
    w.bench
        .write("etc/timeshift/timeshift.json", &fixture("timeshift-config"));
    w.bench.write(
        "etc/axiom/timeshift-excludes.list",
        "- /var/cache/**\n/opt/docker/**\n/var/log/**\n",
    );
    assert_eq!(
        deviations(&w.bench.paths, &w.settings, None),
        Vec::<String>::new()
    );
}

#[test]
fn deviations_name_every_difference() {
    let w = World::new();
    let paths = &w.bench.paths;
    assert_eq!(
        deviations(paths, &w.settings, None),
        [format!("{} is missing", paths.timeshift_conf().display())]
    );
    w.bench.write(
        "etc/timeshift/timeshift.json",
        r#"{"schedule_daily":"true","schedule_boot":true,"count_daily":"7","exclude":["- /var/cache/**"]}"#,
    );
    w.bench.write(
        "etc/axiom/timeshift-excludes.list",
        "/var/cache/**\n/new/**\n",
    );
    w.bench.write("etc/cron.d/timeshift-hourly", "x");
    assert_eq!(
        deviations(paths, &w.settings, None),
        [
            "schedule_daily is on: Timeshift schedules snapshots itself again".to_owned(),
            "schedule_boot is on: Timeshift schedules snapshots itself again".to_owned(),
            "count_daily is not 3".to_owned(),
            "count_weekly is not 0".to_owned(),
            "excludes missing: /new/**".to_owned(),
            format!(
                "{} exists",
                paths.cron_dir().join("timeshift-hourly").display()
            ),
        ]
    );
}

#[test]
fn an_unparsable_configuration_deviates_everywhere() {
    let w = World::new();
    w.bench.write("etc/timeshift/timeshift.json", "{broken");
    w.bench.write("etc/axiom/timeshift-excludes.list", "/x\n");
    let found = deviations(&w.bench.paths, &w.settings, None);
    assert_eq!(found.len(), 8, "{found:?}");
    assert!(found.contains(&"excludes missing: (the file is not valid JSON)".to_owned()));
}

#[test]
fn the_desired_configuration_keeps_device_and_excludes_and_adds_missing_ones() {
    let current: Map<String, Value> = serde_json::from_str(
        r#"{
  "backup_device_uuid": "u",
  "schedule_daily": "true",
  "count_daily": "9",
  "exclude": ["- /a/**", "/b/**"],
  "exclude-apps": []
}"#,
    )
    .unwrap();
    let w = World::new();
    let want = config::desired(
        &current,
        "# c\n/a/**\n/c/** # x\n/b/**\n/c/**\n",
        &w.settings,
        None,
    )
    .unwrap();
    assert_eq!(want["backup_device_uuid"], "u");
    assert_eq!(want["schedule_daily"], "false");
    assert_eq!(want["count_daily"], "3");
    assert_eq!(want["count_weekly"], "0");
    assert_eq!(want["stop_cron_emails"], "true");
    // existing entries keep their form; new ones follow (a repeated new line stays repeated, as with jq)
    assert_eq!(
        want["exclude"],
        serde_json::json!(["- /a/**", "/b/**", "/c/**", "/c/**"])
    );
    // keys that existed keep their place, new keys come at the end
    let keys: Vec<&String> = want.keys().collect();
    assert_eq!(
        &keys[..3],
        ["backup_device_uuid", "schedule_daily", "count_daily"]
    );
    // anything but a list of strings is refused
    let broken: Map<String, Value> = serde_json::from_str(r#"{"exclude": [1]}"#).unwrap();
    assert!(config::desired(&broken, "", &w.settings, None).is_err());
}

fn setup_world() -> World {
    let w = World::new();
    configured(&w);
    w.bench
        .route("timeshift --list --scripted", &fixture("timeshift-list"));
    w
}

#[test]
fn a_dry_run_shows_the_diff_and_the_cron_files_and_changes_nothing() {
    let w = setup_world();
    w.bench.write("etc/cron.d/timeshift-boot", "x");
    let before = std::fs::read_to_string(w.bench.paths.timeshift_conf()).unwrap();
    let runner = Diff(&w.bench.runner, Mutex::new(Vec::new()));
    let env = w.env(&runner, NOW, berlin());
    let mut out = Vec::new();
    setup(&env, &w.settings, &SetupMode::DryRun, None, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.starts_with("--- diff output ---\n"), "{text}");
    assert!(
        text.ends_with(&format!(
            "would remove {}\n",
            w.bench.paths.cron_dir().join("timeshift-boot").display()
        )),
        "{text}"
    );
    let called = runner.1.lock().unwrap().clone();
    assert!(called[0].contains("--label as AXIOM sets it"), "{called:?}");
    assert_eq!(
        std::fs::read_to_string(w.bench.paths.timeshift_conf()).unwrap(),
        before
    );
    assert!(
        std::fs::read_dir(w.bench.paths.run_dir())
            .unwrap()
            .next()
            .is_none(),
        "no temp file left"
    );
}

#[test]
fn setup_keeps_a_copy_rewrites_the_file_and_removes_the_cron_files() {
    let w = setup_world();
    w.bench.write("etc/cron.d/timeshift-hourly", "cron");
    w.bench.write(
        "etc/timeshift/timeshift.json",
        r#"{"backup_device_uuid":"u","schedule_daily":"true","count_daily":"9","exclude":[]}"#,
    );
    std::fs::set_permissions(
        w.bench.paths.timeshift_conf(),
        std::fs::Permissions::from_mode(0o640),
    )
    .unwrap();
    let env = w.env(&*w.bench.runner, NOW, berlin());
    let mut out = Vec::new();
    setup(
        &env,
        &w.settings,
        &SetupMode::Apply,
        Some(&w.lock()),
        &mut out,
    )
    .unwrap();
    let conf = w.bench.paths.timeshift_conf();
    let new: Value = serde_json::from_str(&std::fs::read_to_string(&conf).unwrap()).unwrap();
    assert_eq!(new["schedule_daily"], "false");
    assert_eq!(new["count_daily"], "3");
    assert_eq!(new["backup_device_uuid"], "u");
    assert_eq!(
        new["exclude"],
        serde_json::json!(["/var/cache/**", "/opt/docker/**", "- /home/user1/.cache/**"][..])
            .as_array()
            .map(|_| serde_json::json!([
                "/var/cache/**",
                "/opt/docker/**",
                "- /home/user1/.cache/**"
            ]))
            .unwrap()
    );
    assert_eq!(
        std::fs::metadata(&conf).unwrap().permissions().mode() & 0o777,
        0o640
    );
    let copy = w
        .bench
        .paths
        .state_dir()
        .join("timeshift.json.20261210T030401");
    assert!(copy.is_file(), "stamp is local time (Berlin)");
    assert_eq!(
        std::fs::metadata(&copy).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(
        std::fs::read_to_string(&copy)
            .unwrap()
            .contains("\"count_daily\":\"9\"")
    );
    assert!(
        w.bench
            .paths
            .state_dir()
            .join("timeshift-hourly.20261210T030401")
            .is_file()
    );
    assert!(!w.bench.paths.cron_dir().join("timeshift-hourly").exists());
    // a second run in the same second never overwrites the first copy
    setup(
        &env,
        &w.settings,
        &SetupMode::Apply,
        Some(&w.lock()),
        &mut out,
    )
    .unwrap();
    assert!(
        w.bench
            .paths
            .state_dir()
            .join("timeshift.json.20261210T030401-1")
            .is_file()
    );
}

#[test]
fn setup_fails_when_timeshift_no_longer_lists_its_device() {
    let w = World::new();
    configured(&w);
    w.bench.route_exit("timeshift --list --scripted", 1, "");
    let env = w.env(&*w.bench.runner, NOW, berlin());
    // exit 1 without snapshots is fine
    setup(
        &env,
        &w.settings,
        &SetupMode::Apply,
        Some(&w.lock()),
        &mut Vec::new(),
    )
    .unwrap();
    // exit 1 with a snapshot, or any other status, is not
    w.snapshot("2026-12-09_03-00-00", "axiom nightly x", "daily");
    let err = setup(
        &env,
        &w.settings,
        &SetupMode::Apply,
        Some(&w.lock()),
        &mut Vec::new(),
    )
    .unwrap_err();
    assert!(err.message().starts_with("timeshift --list ended with status 1 after the change; undo with: axiom timeshift setup --restore "), "{}", err.message());
}

#[test]
fn an_unreadable_snapshot_directory_is_not_an_empty_one() {
    let w = World::new();
    configured(&w);
    w.bench.route_exit("timeshift --list --scripted", 1, "");
    let _ = fs::remove_dir_all(&w.settings.snapshot_dir);
    let env = w.env(&*w.bench.runner, NOW, berlin());
    let err = setup(
        &env,
        &w.settings,
        &SetupMode::Apply,
        Some(&w.lock()),
        &mut Vec::new(),
    )
    .unwrap_err();
    assert!(
        err.message()
            .contains("the snapshot directory cannot be read"),
        "{}",
        err.message()
    );
    assert!(err.message().contains("--restore"), "{}", err.message());
}

#[test]
fn setup_needs_its_files_and_valid_json() {
    let w = World::new();
    let env = w.env(&*w.bench.runner, NOW, berlin());
    let run = |mode: &SetupMode| setup(&env, &w.settings, mode, None, &mut Vec::new());
    let err = run(&SetupMode::DryRun).unwrap_err();
    assert_eq!(err.exit_code(), 3);
    assert!(
        err.message()
            .ends_with("is missing; set up Timeshift once (device) first.")
    );
    w.bench.write("etc/timeshift/timeshift.json", "[]");
    assert!(
        run(&SetupMode::DryRun)
            .unwrap_err()
            .message()
            .ends_with("timeshift-excludes.list is missing.")
    );
    w.bench.write("etc/axiom/timeshift-excludes.list", "");
    assert!(
        run(&SetupMode::DryRun)
            .unwrap_err()
            .message()
            .ends_with("is not valid JSON; nothing was changed.")
    );
}

#[test]
fn restore_puts_back_the_copy_with_its_cron_files() {
    let w = setup_world();
    w.bench.write("etc/cron.d/timeshift-hourly", "cron");
    let env = w.env(&*w.bench.runner, NOW, berlin());
    setup(
        &env,
        &w.settings,
        &SetupMode::Apply,
        Some(&w.lock()),
        &mut Vec::new(),
    )
    .unwrap();
    let copy = w
        .bench
        .paths
        .state_dir()
        .join("timeshift.json.20261210T030401");
    assert!(!w.bench.paths.cron_dir().join("timeshift-hourly").exists());
    setup(
        &env,
        &w.settings,
        &SetupMode::Restore(copy.clone()),
        Some(&w.lock()),
        &mut Vec::new(),
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(w.bench.paths.timeshift_conf()).unwrap(),
        std::fs::read_to_string(&copy).unwrap()
    );
    assert_eq!(
        std::fs::read_to_string(w.bench.paths.cron_dir().join("timeshift-hourly")).unwrap(),
        "cron"
    );
}

#[test]
fn restore_only_takes_copies_made_by_setup() {
    let w = setup_world();
    let env = w.env(&*w.bench.runner, NOW, berlin());
    let state = w.bench.paths.state_dir();
    for bad in [
        state.join("timeshift.json.20261210T0304"),
        state.join("other.20261210T030401"),
        PathBuf::from("/etc/passwd"),
        state.join("timeshift.json.20261210T030401"), // does not exist
    ] {
        let err = restore(&env, &bad, &w.lock()).unwrap_err();
        assert_eq!(err.exit_code(), 2, "{}", bad.display());
        assert!(
            err.message()
                .starts_with("Usage: axiom timeshift setup --restore ")
        );
    }
    w.bench
        .write("var/lib/axiom/timeshift.json.20261210T030401", "not json");
    let err = restore(
        &env,
        &state.join("timeshift.json.20261210T030401"),
        &w.lock(),
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), 3);
}

#[test]
fn the_status_looks_like_the_one_of_the_server() {
    let w = World::new();
    w.bench
        .write("etc/timeshift/timeshift.json", &fixture("timeshift-config"));
    w.bench.write(
        "etc/axiom/timeshift-excludes.list",
        "- /var/cache/**\n/opt/docker/**\n",
    );
    for (name, comment) in [
        (
            "2026-12-08_03-04-39",
            "axiom nightly 20261208T030001-1788759",
        ),
        (
            "2026-12-09_03-06-12",
            "axiom nightly 20261209T030001-2674927",
        ),
        (
            "2026-12-10_03-04-23",
            "axiom nightly 20261210T030001-2687103",
        ),
    ] {
        w.snapshot(name, comment, "daily");
    }
    // 8 hours after the newest snapshot (03:04 local time)
    let epoch = jiff::civil::date(2026, 12, 10)
        .at(11, 30, 0, 0)
        .to_zoned_datetime(berlin())
        .unwrap()
        .timestamp()
        .as_second();
    let env = w.env(&*w.bench.runner, epoch, berlin());
    let mut out = Vec::new();
    status(&env, &w.settings, true, &mut out).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap().trim_end(),
        fixture("axiom-timeshift-status").trim_end()
    );
}

#[test]
fn the_status_reports_off_unreadable_and_deviating_states() {
    let w = World::new();
    std::fs::remove_dir_all(&w.settings.snapshot_dir).unwrap();
    let env = w.env(&*w.bench.runner, NOW, berlin());
    let mut out = Vec::new();
    status(&env, &w.settings, false, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert_eq!(
        text,
        format!(
            "nightly-snapshot: off (TIMESHIFT_ENABLED or timeshift not installed)\nsnapshots: {} cannot be read\ndeviation: {} is missing\n",
            w.settings.snapshot_dir.display(),
            w.bench.paths.timeshift_conf().display()
        )
    );
    w.bench.write("etc/timeshift/timeshift.json", "{broken");
    let mut out = Vec::new();
    status(&env, &w.settings, true, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.starts_with("nightly-snapshot: on\nconfiguration: not readable\n"),
        "{text}"
    );
}

// --- a crashed timeshift ---------------------------------------------------

const KERNEL_COMMAND: &str = "journalctl -k --no-pager --since -10min";

#[test]
fn one_crash_is_retried_once_and_leaves_a_quiet_incident() {
    let w = World::new();
    let runner = FakeTimeshift::new(&w);
    *runner.crashes_left.lock().unwrap() = 1;
    w.bench.route(
        KERNEL_COMMAND,
        "kernel: eth0: link up\nkernel: async-task-stdo[2891248]: segfault at 30 in libgobject-2.0.so.0.8400.4\n",
    );
    let env = w.env(&runner, NOW, berlin());
    let mut pauses = Vec::new();
    snapshot_pausing(&env, &w.settings, &w.lock(), |p| pauses.push(p)).unwrap();

    assert_eq!(
        pauses,
        [CREATE_PAUSES[0]],
        "one pause before the new attempt"
    );
    let calls = runner.calls.lock().unwrap().clone();
    assert_eq!(
        calls
            .iter()
            .filter(|c| c.starts_with("timeshift --create"))
            .count(),
        2
    );
    assert!(
        w.notify.sent().is_empty(),
        "the second attempt worked: no alert"
    );
    let state = w.bench.paths.state_dir();
    let incident = std::fs::read_dir(&state)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.to_string_lossy().contains("timeshift-crash"))
        .expect("an incident file for the crash");
    let text = std::fs::read_to_string(incident).unwrap();
    assert!(
        text.contains("crashed with SIGSEGV after 25s; attempt 2 worked"),
        "{text}"
    );
    assert!(text.contains("segfault at 30 in libgobject"), "{text}");
    assert!(
        !text.contains("link up"),
        "only matching kernel lines: {text}"
    );
}

#[test]
fn a_crash_on_every_attempt_fails_with_the_kernel_messages_as_evidence() {
    let w = World::new();
    let runner = FakeTimeshift::new(&w);
    *runner.crashes_left.lock().unwrap() = 4;
    w.bench.route(
        KERNEL_COMMAND,
        "kernel: async-task-stdo[1]: segfault at 30 in libgobject-2.0.so.0.8400.4\n",
    );
    let env = w.env(&runner, NOW, berlin());
    let err = snapshot_pausing(&env, &w.settings, &w.lock(), |_| {}).unwrap_err();
    assert_eq!(
        err.message(),
        "Timeshift snapshot failed: timeshift --create crashed with SIGSEGV after 25s, on all 4 attempts"
    );
    let sent = w.notify.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, crate::notify::Level::Info);
    let evidence_dir = w.bench.paths.state_dir().join("evidence");
    let file = std::fs::read_dir(evidence_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let text = std::fs::read_to_string(file).unwrap();
    assert!(text.contains("kernel messages around the crash"), "{text}");
    assert!(text.contains("segfault at 30"), "{text}");
}

#[test]
fn a_directory_without_info_json_is_incomplete_and_never_counts_as_newest() {
    let w = World::new();
    w.snapshot("2026-12-09_03-06-12", "axiom nightly a", "daily");
    std::fs::create_dir_all(w.settings.snapshot_dir.join("2026-12-10_03-04-22")).unwrap();
    let env = w.env(&*w.bench.runner, NOW, berlin());
    let mut out = Vec::new();
    status(&env, &w.settings, true, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("snapshots: 1 (1 by AXIOM)\n"), "{text}");
    assert!(text.contains("newest: 2026-12-09_03-06-12 "), "{text}");
    assert!(
        text.contains("incomplete: 2026-12-10_03-04-22 (no readable info.json"),
        "{text}"
    );
}

#[test]
fn pauses_grow_and_a_later_attempt_can_still_work() {
    let w = World::new();
    let runner = FakeTimeshift::new(&w);
    *runner.crashes_left.lock().unwrap() = 2;
    w.bench.route(KERNEL_COMMAND, "kernel: segfault at 30\n");
    let env = w.env(&runner, NOW, berlin());
    let mut pauses = Vec::new();
    snapshot_pausing(&env, &w.settings, &w.lock(), |p| pauses.push(p)).unwrap();
    assert_eq!(pauses, [CREATE_PAUSES[0], CREATE_PAUSES[1]]);
    assert!(w.notify.sent().is_empty(), "attempt 3 worked: no alert");
}

#[test]
fn a_full_disk_is_final_and_not_tried_again() {
    struct Full<'a>(FakeTimeshift<'a>);
    impl Runner for Full<'_> {
        fn run(&self, command: &Command) -> Result<Output> {
            if command.program == "timeshift" && command.args[0] == "--create" {
                return Ok(Output::exited(1, "", "No space left on device\n"));
            }
            self.0.run(command)
        }
    }
    let w = World::new();
    let runner = Full(FakeTimeshift::new(&w));
    let env = w.env(&runner, NOW, berlin());
    let mut pauses = Vec::new();
    let err = snapshot_pausing(&env, &w.settings, &w.lock(), |p| pauses.push(p)).unwrap_err();
    assert!(pauses.is_empty(), "no new attempt for a full disk");
    assert!(
        err.message().contains("ended with status 1"),
        "{}",
        err.message()
    );
}

#[test]
fn a_mount_of_a_dead_timeshift_process_is_found_and_released() {
    let w = World::new();
    w.bench.write(
        "proc/mounts",
        "/dev/sda1 /mnt/backup btrfs rw 0 0\n/dev/sda1 /run/timeshift/4711/backup btrfs rw 0 0\n/dev/sda1 /run/timeshift/4712/backup btrfs rw 0 0\n",
    );
    // process 4712 is still alive
    std::fs::create_dir_all(w.bench.paths.proc_dir().join("4712")).unwrap();
    assert_eq!(
        stale_mounts(&w.bench.paths),
        ["/run/timeshift/4711/backup"],
        "only the one whose process is gone"
    );
    let runner = FakeTimeshift::new(&w);
    let env = w.env(&runner, NOW, berlin());
    snapshot_pausing(&env, &w.settings, &w.lock(), |_| {}).unwrap();
    let calls = runner.calls.lock().unwrap().clone();
    assert!(
        calls
            .iter()
            .any(|c| c == "umount -- /run/timeshift/4711/backup"),
        "{calls:?}"
    );
    assert!(w.notify.sent().is_empty(), "a quiet incident, no alert");
}

#[test]
fn only_a_named_incomplete_directory_is_removed() {
    let w = World::new();
    w.snapshot("2026-12-09_03-06-12", "axiom nightly a", "daily");
    let broken = w.settings.snapshot_dir.join("2026-12-10_03-04-22");
    std::fs::create_dir_all(broken.join("localhost")).unwrap();
    let env = w.env(&*w.bench.runner, NOW, berlin());
    let held = w.lock();
    let mut out = Vec::new();
    let remove =
        |name: &str, out: &mut Vec<u8>| remove_incomplete(&env, &w.settings, name, &held, out);
    assert!(remove("not-a-name", &mut out).is_err());
    assert!(
        remove("2026-12-01_00-00-00", &mut out).is_err(),
        "unknown directory"
    );
    let real = remove("2026-12-09_03-06-12", &mut out).unwrap_err();
    assert!(
        real.message().contains("real snapshot"),
        "{}",
        real.message()
    );
    assert!(w.settings.snapshot_dir.join("2026-12-09_03-06-12").exists());
    remove("2026-12-10_03-04-22", &mut out).unwrap();
    assert!(!broken.exists());
    assert!(
        String::from_utf8(out)
            .unwrap()
            .contains("removed incomplete snapshot")
    );
}

#[test]
fn the_plan_of_pauses_is_read_from_seconds_and_bad_plans_count_as_unset() {
    assert_eq!(
        parse_pauses("30, 120,600"),
        Some(vec![
            Duration::from_secs(30),
            Duration::from_mins(2),
            Duration::from_mins(10)
        ])
    );
    for bad in ["", "0", "7201", "a,b", "1,2,3,4,5,6,7", "10,,20"] {
        assert_eq!(parse_pauses(bad), None, "{bad:?}");
    }
}

#[test]
fn the_second_failed_night_in_a_row_is_an_alert() {
    // V-157
    let w = World::new();
    let mut runner = FakeTimeshift::new(&w);
    runner.create_code = 3;
    for night in 0..2 {
        let env = w.env(&runner, NOW + night * 86_400, berlin());
        let _ = snapshot_pausing(&env, &w.settings, &w.lock(), |_| {}).unwrap_err();
    }
    let sent = w.notify.sent();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[0].0, crate::notify::Level::Info);
    assert_eq!(
        sent[1].0,
        crate::notify::Level::Alert(crate::notify::Why::DataAtRisk)
    );
    assert!(sent[1].2.contains("2nd night in a row"), "{}", sent[1].2);
}

// --- Btrfs (V-383) -------------------------------------------------------

/// A system on `@` with `@home`; Timeshift keeps its snapshots out of sight.
struct OnBtrfs<'a> {
    inner: &'a RoutedRunner,
    names: Mutex<Vec<(String, String)>>,
    calls: Mutex<Vec<String>>,
}

impl Runner for OnBtrfs<'_> {
    fn run(&self, command: &Command) -> Result<Output> {
        let line = command.display();
        self.calls.lock().unwrap().push(line.clone());
        let mount = |subvolume: &str| {
            let json = format!(
                r#"{{"filesystems":[{{"fstype":"btrfs","uuid":"sys-uuid","fsroot":"{subvolume}","source":"/dev/sda2[{subvolume}]"}}]}}"#
            );
            Ok(Output::exited(0, &json, ""))
        };
        if command.program == "findmnt" {
            return mount(if line.ends_with("/home") {
                "/@home"
            } else {
                "/@"
            });
        }
        if command.program == "timeshift" {
            let mut names = self.names.lock().unwrap();
            match command.args[0].as_str() {
                "--create" => names.push((
                    "2026-12-10_03-04-23".to_owned(),
                    command.args.last().unwrap().clone(),
                )),
                "--delete" => names.retain(|(n, _)| n != &command.args[2]),
                _ => {
                    let mut table = "Mode   : BTRFS\nStatus : OK\n\nNum     Name                 Tags  Description\n".to_owned();
                    for (i, (name, comment)) in names.iter().enumerate() {
                        let _ = std::fmt::Write::write_fmt(
                            &mut table,
                            format_args!("{i}    >  {name}  D     {comment}  \n"),
                        );
                    }
                    return Ok(Output::exited(0, &table, ""));
                }
            }
            return Ok(Output::exited(0, "", ""));
        }
        self.inner.run(command)
    }
}

#[test]
fn the_table_of_timeshift_is_read() {
    let found = super::parse_list(&fixture("timeshift-list"));
    assert_eq!(found.len(), 3);
    assert_eq!(found[2].name, "2026-12-10_03-04-23");
    assert_eq!(found[2].tags, "daily");
    assert!(found[2].is_axiom(), "{}", found[2].comment);
}

#[test]
fn a_system_on_btrfs_is_snapshotted_in_btrfs_mode_and_pruned_by_the_list() {
    let w = World::new();
    configured(&w);
    let runner = OnBtrfs {
        inner: &w.bench.runner,
        names: Mutex::new(
            (6..10)
                .map(|d| {
                    (
                        format!("2026-12-0{d}_03-00-00"),
                        "axiom nightly x".to_owned(),
                    )
                })
                .collect(),
        ),
        calls: Mutex::new(Vec::new()),
    };
    // The space is looked for on the system disk.
    let root = w.bench.paths.root().display().to_string();
    for flag in ["-Pk", "-Pi"] {
        w.bench.route(
            &format!("df {flag} -- {root}"),
            "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda2 243000000 1000 200000000 1% /\n",
        );
    }
    let env = w.env(&runner, NOW, berlin());
    snapshot(&env, &w.settings, &w.lock()).unwrap();

    let conf = w.bench.read("etc/timeshift/timeshift.json");
    assert!(conf.contains(r#""btrfs_mode": "true""#), "{conf}");
    assert!(conf.contains(r#""backup_device_uuid": "sys-uuid""#));
    assert!(conf.contains(r#""include_btrfs_home_for_backup": "true""#));
    let left = runner.names.lock().unwrap().len();
    assert_eq!(left, 3, "three daily ones are kept");
    assert!(
        w.bench
            .read("var/lib/axiom/last-successful-snapshot")
            .contains("name=2026-12-10_03-04-23")
    );
}
