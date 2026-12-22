//! Tests of the own scripts (V-268, V-304), with the script's process replayed.

use super::*;
use crate::exec::RoutedRunner;
use crate::record::Facts;
use crate::testing::Bench;
use jiff::tz::TimeZone;
use std::os::unix::fs::PermissionsExt;

const NOW: i64 = 1_796_000_000;

struct Rig {
    bench: Bench,
    runner: RoutedRunner,
    locks: Locks,
    call: String,
    script: PathBuf,
}

impl Rig {
    fn new() -> Self {
        let bench = Bench::new();
        let script = bench.write("opt/scripts/demo.sh", "true\n");
        fs::set_permissions(bench.paths.scripts_dir(), fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o644)).unwrap();
        let call = format!("/bin/bash {}", script.display());
        let locks = Locks::open(bench.paths.lock_dir()).unwrap();
        Self {
            bench,
            runner: RoutedRunner::new(),
            locks,
            call,
            script,
        }
    }

    fn demo(&self) -> Definition {
        definition(self.script.clone())
    }

    fn exits(&self, code: i32, text: &str) {
        crate::aio::tests::answer(&self.runner, &self.call, code, text);
    }

    fn run(&self, job: &Definition, tick: &Tick) -> bool {
        let facts = Facts::none();
        let env = Env {
            paths: &self.bench.paths,
            runner: &self.runner,
            logger: &self.bench.logger,
            notify: &self.bench.notify,
            history: Some(&self.bench.history),
            facts: &facts,
            now: NOW,
            zone: TimeZone::get("Europe/Berlin").unwrap(),
            nightly_run_id: None,
            aio: self.bench.aio(),
        };
        run(&env, &self.locks, job, tick, OwnerCheck::Ignore).unwrap()
    }

    fn subjects(&self) -> Vec<String> {
        let sent = self.bench.notify.sent();
        sent.iter().map(|(_, subject, _)| subject.clone()).collect()
    }
}

fn definition(file: PathBuf) -> Definition {
    Definition {
        name: "demo".to_owned(),
        file,
        catchup: "0".to_owned(),
        time: "every 5m".to_owned(),
        timeout: DEFAULT_TIMEOUT,
        when_idle: false,
        exclusive: false,
        alert_after: 1,
    }
}

fn by_tick() -> Tick {
    Tick {
        job: Some("demo".to_owned()),
        new_slot: true,
    }
}

fn parsed(text: &str) -> std::result::Result<Definition, String> {
    header("demo", Path::new("/s/demo.sh"), text)
}

#[test]
fn a_header_gives_the_defaults_of_a_script() {
    let plain = definition(PathBuf::from("/s/demo.sh"));
    assert_eq!(parsed("time=Every 5m").unwrap(), plain);
    assert_eq!(parsed("").unwrap().time, "off");
    let job = parsed(
        " time=mon,thu 05:00; 18:00 timeout=90s when-idle exclusive alert-after=3 catchup=3h",
    )
    .unwrap();
    assert_eq!(job.time, "mon,thu 05:00; 18:00");
    assert_eq!(job.timeout, Duration::from_secs(90));
    assert_eq!(job.catchup, "3h");
    assert!(job.when_idle && job.exclusive && job.alert_after == 3);
}

#[test]
fn a_bad_header_is_named() {
    for (text, expected) in [
        ("mon 05:00", "unknown word 'mon'"),
        ("time=often", "time: expected"),
        ("time=05:00 when-idel", "time: expected"),
        ("when-idle 05:00", "unknown word '05:00'"),
        ("when-idle=yes", "unknown option 'when-idle'"),
        ("timeout=2d", "timeout must be"),
        ("alert-after=0", "alert-after must be"),
        ("catchup=soon", "catchup must be"),
        ("command=x", "unknown option 'command'"),
        ("time=off time=05:00", "time is there twice"),
    ] {
        let error = parsed(text).unwrap_err();
        assert!(error.contains(expected), "{text}: {error}");
    }
}

fn names(found: &Found) -> Vec<&str> {
    found.jobs.iter().map(|job| job.name.as_str()).collect()
}

#[test]
fn a_folder_lists_its_scripts_but_no_libraries_and_no_ignored_files() {
    let bench = Bench::new();
    assert_eq!(load(&bench.paths).unwrap().jobs, []);
    for (file, text) in [
        (
            "b.sh",
            "#!/bin/bash\n# About it.\n# axiom: time=mon 05:00\n",
        ),
        ("a.py", "#!/usr/bin/env python3\n# axiom: time=every 1h\n"),
        ("plain.sh", "true\n"),
        ("test.sh", "# axiom: broken\n"),
        ("README.md", "# axiom: time=05:00\n"),
        ("lib/helper.sh", "# axiom: time=05:00\n"),
        ("my_lib.sh", "true\n"),
        (".axiomignore", "# not for the schedule\n\ntest.sh\n"),
    ] {
        bench.write(&format!("opt/scripts/{file}"), text);
    }
    let found = load(&bench.paths).unwrap();
    assert_eq!(names(&found), ["a", "b", "plain"]);
    assert_eq!(found.jobs[1].time, "mon 05:00");
    assert_eq!(found.jobs[2].time, "off");
    assert!(found.ignored.contains("test"));
    // A bad name without a time is only a hint.
    assert_eq!(found.problems.len(), 1);
    assert!(found.problems[0].name == "my_lib" && !found.problems[0].alert);
}

#[test]
fn what_cannot_be_a_job_is_a_problem_and_the_rest_goes_on() {
    let bench = Bench::new();
    let header = "# axiom: time=05:00\n";
    for file in ["good.sh", "nightly.sh", "check.sh", "two.sh", "two.py"] {
        bench.write(&format!("opt/scripts/{file}"), header);
    }
    bench.write("opt/scripts/bad.sh", "# axiom: time=sometimes\n");
    let found = load(&bench.paths).unwrap();
    assert_eq!(names(&found), ["good"]);
    let mut bad: Vec<&str> = found.problems.iter().map(|p| p.name.as_str()).collect();
    bad.sort_unstable();
    assert_eq!(bad, ["bad", "check", "nightly", "two"]);
    assert!(found.problems.iter().all(|p| p.alert));
}

#[test]
fn the_folders_come_from_the_configuration() {
    let bench = Bench::new();
    let one = bench.write("one/a.sh", "# axiom: time=05:00\n");
    bench.write("two/b.sh", "true\n");
    let root = one.parent().unwrap().parent().unwrap().to_owned();
    let config = |folders: &str| {
        bench.write(
            "etc/axiom/config.toml",
            &format!("[scripts]\nfolders = [{folders}]\n"),
        );
        load(&bench.paths)
    };
    let path = |name: &str| format!("\"{}\"", root.join(name).display());
    let found = config(&format!("{}, {}", path("one"), path("two"))).unwrap();
    assert_eq!(names(&found), ["a", "b"]);
    assert!(found.problems.is_empty() && !found.incomplete);
    let found = config(&format!("{}, {}", path("one"), path("gone"))).unwrap();
    assert_eq!(names(&found), ["a"]);
    assert!(found.incomplete && found.problems[0].alert);
    for (folders, expected) in [
        ("1", "absolute paths"),
        ("\"scripts\"", "absolute paths"),
        ("\"/a/../b\"", "absolute paths"),
        ("\"/a\", \"/a\"", "there twice"),
    ] {
        let error = config(folders).unwrap_err();
        assert!(error.message().contains(expected), "{}", error.message());
    }
}

#[test]
fn a_python_script_runs_with_python_in_its_folder() {
    let rig = Rig::new();
    let script = rig.bench.write("opt/scripts/demo.py", "pass\n");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o644)).unwrap();
    let call = format!("/usr/bin/python3 {}", script.display());
    crate::aio::tests::answer(&rig.runner, &call, 0, "");
    assert!(rig.run(&definition(script), &by_tick()));
    assert_eq!(rig.runner.calls().len(), 1);
}

#[test]
fn a_script_others_may_write_is_never_started() {
    let rig = Rig::new();
    fs::set_permissions(&rig.script, fs::Permissions::from_mode(0o666)).unwrap();
    assert!(!rig.run(&rig.demo(), &by_tick()));
    assert!(rig.runner.calls().is_empty());
    assert_eq!(rig.subjects(), ["AXIOM job demo is failing"]);
}

#[test]
fn a_failure_alerts_once_after_the_threshold_and_says_when_it_is_over() {
    let rig = Rig::new();
    let job = Definition {
        alert_after: 3,
        ..rig.demo()
    };
    rig.exits(1, "broken\n");
    for _ in 0..5 {
        assert!(!rig.run(&job, &by_tick()));
    }
    assert_eq!(rig.subjects(), ["AXIOM job demo is failing"]);
    assert_eq!(
        last_run(&rig.bench.paths, "demo", NOW + 120),
        "failed, 2 min ago (5 failed runs in a row)"
    );

    let rig2 = Rig::new();
    rig2.exits(1, "broken\n");
    assert!(!rig2.run(&rig2.demo(), &by_tick()));
    rig2.exits(0, "");
    assert!(rig2.run(&rig2.demo(), &by_tick()));
    assert_eq!(
        rig2.subjects(),
        ["AXIOM job demo is failing", "AXIOM job demo recovered"]
    );
}

#[test]
fn exit_75_defers_without_counting_a_failure() {
    let rig = Rig::new();
    rig.exits(LATER, "");
    assert!(rig.run(&rig.demo(), &by_tick()));
    assert!(defer::pending(&rig.bench.paths, "demo").is_some());
    assert!(rig.subjects().is_empty());
    assert_eq!(last_run(&rig.bench.paths, "demo", NOW), "none yet");
}

#[test]
fn a_job_that_waits_does_not_start_during_maintenance() {
    let rig = Rig::new();
    let job = Definition {
        when_idle: true,
        ..rig.demo()
    };
    let held = rig.locks.maintenance().unwrap().unwrap();
    assert!(rig.run(&job, &by_tick()));
    assert!(rig.runner.calls().is_empty());
    assert!(defer::pending(&rig.bench.paths, "demo").is_some());
    drop(held);
    rig.exits(0, "");
    assert!(rig.run(&job, &by_tick()));
    assert_eq!(defer::pending(&rig.bench.paths, "demo"), None);
}
