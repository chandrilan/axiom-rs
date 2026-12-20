//! Tests of the preview generation, with Docker replayed.

use super::*;
use crate::aio::tests::{answer, idle_routes};
use crate::exec::RoutedRunner;
use crate::record::Facts;
use crate::testing::Bench;
use jiff::tz::TimeZone;
use std::sync::atomic::{AtomicI64, Ordering};

const NOW: i64 = 1_796_000_000;
const OCC: &str = "docker exec -u www-data nextcloud-aio-nextcloud php occ preview:pre-generate";

struct Rig {
    bench: Bench,
    runner: RoutedRunner,
    locks: Locks,
    clock: AtomicI64,
}

impl Rig {
    fn new() -> Self {
        let bench = Bench::new();
        let runner = RoutedRunner::new();
        idle_routes(&runner);
        answer(&runner, OCC, 0, "done\n");
        let locks = Locks::open(bench.paths.lock_dir()).unwrap();
        Self {
            bench,
            runner,
            locks,
            clock: AtomicI64::new(NOW),
        }
    }

    fn run(&self, docker: bool, tick: Tick) -> bool {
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
        };
        let clock = || self.clock.fetch_add(10, Ordering::SeqCst);
        Previews::new(&env, &self.locks, docker, tick, &clock)
            .run()
            .unwrap()
    }

    fn state(&self) -> String {
        std::fs::read_to_string(self.bench.paths.state_dir().join("previews-state"))
            .unwrap_or_default()
    }

    fn occ_runs(&self) -> usize {
        self.runner
            .calls()
            .iter()
            .filter(|c| c.display() == OCC)
            .count()
    }

    fn status(&self, now: i64) -> String {
        let mut out = Vec::new();
        status(&self.bench.paths, now, &mut out);
        String::from_utf8(out).unwrap()
    }
}

fn by_tick(new_slot: bool) -> Tick {
    Tick {
        job: Some("previews".to_owned()),
        new_slot,
    }
}

#[test]
fn a_quiet_system_generates_previews_and_records_the_result() {
    let rig = Rig::new();
    assert!(rig.run(true, Tick::default()));
    assert_eq!(rig.occ_runs(), 1);
    assert_eq!(
        rig.state(),
        format!(
            "format=1\nstatus=ok\nexit_status=0\nstarted_at={NOW}\nfinished_at={}\nfailures=0\nalerted=0\n",
            NOW + 10
        )
    );
    assert_eq!(rig.status(NOW + 130), "previews last run: ok, 2 min ago\n");
}

#[test]
fn without_a_result_the_status_says_so() {
    let rig = Rig::new();
    assert_eq!(rig.status(NOW), "previews last run: none yet\n");
}

#[test]
fn an_alert_nobody_received_is_said_again_at_the_next_failure() {
    let mut rig = Rig::new();
    rig.bench.notify = crate::notify::RecordingNotify::new(crate::notify::Channel::None);
    answer(&rig.runner, OCC, 1, "boom\n");
    for _ in 0..5 {
        assert!(!rig.run(true, Tick::default()));
    }
    let alerts = rig
        .bench
        .notify
        .sent()
        .into_iter()
        .filter(|(_, t, _)| t == "AXIOM preview generation keeps failing")
        .count();
    assert_eq!(alerts, 3, "runs 3, 4 and 5 try again");
    assert!(rig.state().ends_with("failures=5\nalerted=0\n"));
}

#[test]
fn failures_below_the_threshold_and_after_the_alert_are_known_to_the_safety_net() {
    // V-159: a failing run that sends no alert of its own must not make the
    // safety net of `cli::run` say "failed without an alert" every time.
    let rig = Rig::new();
    answer(&rig.runner, OCC, 1, "boom\n");
    let start = crate::notify::reports_made();
    assert!(!rig.run(true, Tick::default()));
    assert_eq!(crate::notify::reports_made(), start + 1, "below threshold");
    for _ in 0..3 {
        assert!(!rig.run(true, Tick::default()));
    }
    // Runs 2 and 4 are silent (known); run 3 alerts through the notifier,
    // which the recording fake does not count.
    assert_eq!(crate::notify::reports_made(), start + 3);
}

#[test]
fn failures_are_counted_alerted_once_and_cleared_by_a_success() {
    let rig = Rig::new();
    answer(&rig.runner, OCC, 1, "boom\n");
    for _ in 0..4 {
        assert!(!rig.run(true, Tick::default()));
    }
    let alerts: Vec<_> = rig
        .bench
        .notify
        .sent()
        .into_iter()
        .filter(|(_, t, _)| t == "AXIOM preview generation keeps failing")
        .collect();
    assert_eq!(alerts.len(), 1);
    assert_eq!(
        crate::testing::headline(&alerts[0].2),
        "The last 3 preview runs failed (last exit status 1). Check the log for the occ output."
    );
    assert!(alerts[0].2.contains("\nEvidence: ") && alerts[0].2.contains("\nIncident: "));
    assert!(rig.state().contains("status=failed\nexit_status=1\n"));
    assert!(rig.state().ends_with("failures=4\nalerted=1\n"));
    assert_eq!(
        rig.status(NOW + 600),
        format!(
            "previews last run: failed, {} min ago (4 failed runs in a row)\n",
            (600 - 70) / 60
        )
    );
    let evidence = rig.bench.paths.state_dir().join("evidence");
    assert_eq!(std::fs::read_dir(evidence).unwrap().count(), 1);
    answer(&rig.runner, OCC, 0, "ok\n");
    assert!(rig.run(true, Tick::default()));
    let sent = rig.bench.notify.sent();
    let last = sent.last().unwrap();
    assert_eq!(
        (last.1.as_str(), last.2.as_str()),
        (
            "AXIOM previews recovered",
            "Preview generation works again."
        )
    );
    assert!(rig.state().ends_with("failures=0\nalerted=0\n"));
}

#[test]
fn a_busy_aio_defers_the_run_and_asks_the_tick_to_retry() {
    let rig = Rig::new();
    answer(&rig.runner, "docker info", 1, "");
    assert!(rig.run(true, by_tick(false)));
    assert_eq!(rig.occ_runs(), 0);
    let note = rig.bench.paths.run_dir().join("defer-previews");
    assert_eq!(std::fs::read_to_string(&note).unwrap(), format!("{NOW}\n"));
    // the retry keeps the first time
    assert!(rig.run(true, by_tick(false)));
    assert_eq!(std::fs::read_to_string(&note).unwrap(), format!("{NOW}\n"));
    // the run that really happens settles the note
    answer(&rig.runner, "docker info", 0, "Server\n");
    assert!(rig.run(true, by_tick(false)));
    assert_eq!(rig.occ_runs(), 1);
    assert_eq!(std::fs::read_to_string(&note).unwrap(), "");
}

#[test]
fn a_run_by_hand_that_has_to_wait_leaves_no_note() {
    let rig = Rig::new();
    assert!(rig.run(false, Tick::default()));
    assert_eq!(rig.occ_runs(), 0);
    assert!(!rig.bench.paths.run_dir().join("defer-previews").exists());
}

#[test]
fn an_active_maintenance_run_makes_the_job_wait() {
    let rig = Rig::new();
    let proof = rig.locks.maintenance().unwrap().unwrap();
    let state = crate::state::RunState::new(rig.bench.paths.run_marker());
    state.begin(&proof, "r1", "unknown", 4242, NOW).unwrap();
    rig.bench.write("proc/4242/stat", "x");
    drop(proof);
    assert!(rig.run(true, by_tick(true)));
    assert_eq!(rig.occ_runs(), 0);
    assert!(rig.bench.paths.run_dir().join("defer-previews").exists());
}

#[test]
fn a_maintenance_lock_without_a_marker_and_a_nightly_run_make_it_wait() {
    let rig = Rig::new();
    {
        let other = Locks::open(rig.bench.paths.lock_dir()).unwrap();
        let _held = other.maintenance().unwrap().unwrap();
        assert!(rig.run(true, Tick::default()));
        assert_eq!(rig.occ_runs(), 0);
    }
    let other = Locks::open(rig.bench.paths.lock_dir()).unwrap();
    let _night = other
        .acquire("nightly", Mode::Exclusive, Duration::ZERO)
        .unwrap()
        .unwrap();
    assert!(rig.locks.is_held("nightly"));
    assert!(rig.run(true, Tick::default()));
    assert_eq!(rig.occ_runs(), 0);
}

#[test]
fn a_second_run_does_not_start_while_the_first_is_active() {
    let rig = Rig::new();
    let other = Locks::open(rig.bench.paths.lock_dir()).unwrap();
    let _held = other
        .acquire("previews", Mode::Exclusive, Duration::ZERO)
        .unwrap()
        .unwrap();
    assert!(rig.run(true, Tick::default()));
    assert_eq!(rig.occ_runs(), 0);
}
