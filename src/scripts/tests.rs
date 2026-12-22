//! Tests of the own jobs (V-268), with the script's process replayed.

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
}

impl Rig {
    fn new() -> Self {
        let bench = Bench::new();
        let script = bench.write("opt/scripts/demo.sh", "true\n");
        fs::set_permissions(bench.paths.scripts_dir(), fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(script, fs::Permissions::from_mode(0o644)).unwrap();
        let call = format!("/bin/bash {}", file(&bench.paths, "demo").display());
        let locks = Locks::open(bench.paths.lock_dir()).unwrap();
        Self {
            bench,
            runner: RoutedRunner::new(),
            locks,
            call,
        }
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

fn demo() -> Definition {
    Definition {
        name: "demo".to_owned(),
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

fn parsed(text: &str) -> Result<Vec<Definition>> {
    parse(&text.parse().unwrap(), "config.toml")
}

#[test]
fn a_table_gives_a_job_with_its_defaults() {
    assert_eq!(
        parsed("[[job]]\nname = \"demo\"\ntime = \"Every 5m\"\n").unwrap(),
        [demo()]
    );
    let job = &parsed(
        "[[job]]\nname = \"a-2\"\ntime = \"sun 05:30\"\ntimeout = \"90s\"\nwhen_idle = true\nexclusive = true\nalert_after = 3\n",
    )
    .unwrap()[0];
    assert_eq!(job.timeout, Duration::from_secs(90));
    assert!(job.when_idle && job.exclusive && job.alert_after == 3);
}

#[test]
fn a_bad_table_is_named() {
    for (text, expected) in [
        ("job = 1", "list of [[job]]"),
        ("[[job]]\nname = \"Demo\"\ntime = \"off\"", "name must be"),
        (
            "[[job]]\nname = \"nightly\"\ntime = \"off\"",
            "taken by AXIOM",
        ),
        ("[[job]]\nname = \"all\"\ntime = \"off\"", "taken by AXIOM"),
        ("[[job]]\nname = \"a\"", "time is missing"),
        ("[[job]]\nname = \"a\"\ntime = \"often\"", "time: expected"),
        (
            "[[job]]\nname = \"a\"\ntime = \"off\"\ntimeout = \"2d\"",
            "timeout must be",
        ),
        (
            "[[job]]\nname = \"a\"\ntime = \"off\"\nwhen_idle = 1",
            "when_idle must be",
        ),
        (
            "[[job]]\nname = \"a\"\ntime = \"off\"\nalert_after = 0",
            "alert_after must be",
        ),
        (
            "[[job]]\nname = \"a\"\ntime = \"off\"\ncommand = \"x\"",
            "unknown key command",
        ),
        (
            "[[job]]\nname = \"a\"\ntime = \"off\"\n[[job]]\nname = \"a\"\ntime = \"off\"",
            "duplicate name",
        ),
    ] {
        let error = parsed(text).unwrap_err();
        assert!(
            error.message().contains(expected),
            "{text}: {}",
            error.message()
        );
    }
}

#[test]
fn a_script_others_may_write_is_never_started() {
    let rig = Rig::new();
    fs::set_permissions(
        file(&rig.bench.paths, "demo"),
        fs::Permissions::from_mode(0o666),
    )
    .unwrap();
    assert!(!rig.run(&demo(), &by_tick()));
    assert!(rig.runner.calls().is_empty());
    assert_eq!(rig.subjects(), ["AXIOM job demo is failing"]);
}

#[test]
fn a_failure_alerts_once_after_the_threshold_and_says_when_it_is_over() {
    let rig = Rig::new();
    let job = Definition {
        alert_after: 3,
        ..demo()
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
    assert!(!rig2.run(&demo(), &by_tick()));
    rig2.exits(0, "");
    assert!(rig2.run(&demo(), &by_tick()));
    assert_eq!(
        rig2.subjects(),
        ["AXIOM job demo is failing", "AXIOM job demo recovered"]
    );
}

#[test]
fn exit_75_defers_without_counting_a_failure() {
    let rig = Rig::new();
    rig.exits(LATER, "");
    assert!(rig.run(&demo(), &by_tick()));
    assert!(defer::pending(&rig.bench.paths, "demo").is_some());
    assert!(rig.subjects().is_empty());
    assert_eq!(last_run(&rig.bench.paths, "demo", NOW), "none yet");
}

#[test]
fn a_job_that_waits_does_not_start_during_maintenance() {
    let rig = Rig::new();
    let job = Definition {
        when_idle: true,
        ..demo()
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
