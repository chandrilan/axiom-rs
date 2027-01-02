use super::*;
use crate::record::Facts;
use crate::testing::Bench;
use jiff::tz::TimeZone;

fn activity(read: u64, written: u64, processes: u32, extra: &str) -> Activity {
    Activity {
        read,
        written,
        processes,
        extra: extra.to_owned(),
    }
}

#[test]
fn a_call_that_moves_is_never_stalled() {
    let mut tracker = Tracker::new(0, Duration::from_mins(30), None);
    for step in 1..=10_u64 {
        let seen = tracker.observe(
            i64::try_from(step * 600).unwrap(),
            &activity(step * 1_000_000, 0, 1, ""),
        );
        assert!(!seen.stalled, "{}", seen.line);
    }
}

#[test]
fn thirty_quiet_minutes_alert_once_and_movement_resets() {
    let mut tracker = Tracker::new(0, Duration::from_mins(30), None);
    let still = activity(5_000, 0, 1, "a");
    assert!(!tracker.observe(600, &still).stalled);
    assert!(!tracker.observe(1200, &still).stalled);
    let third = tracker.observe(2400, &still);
    assert!(third.stalled && third.newly_stalled, "{}", third.line);
    let fourth = tracker.observe(3000, &still);
    assert!(fourth.stalled && !fourth.newly_stalled, "{}", fourth.line);
    // anything that changes (here: the caller signature) ends the stall
    let moved = tracker.observe(3600, &activity(5_000, 0, 1, "b"));
    assert!(!moved.stalled);
    // and a second stall alerts again
    assert!(
        tracker
            .observe(5400, &activity(5_000, 0, 1, "b"))
            .newly_stalled
    );
}

#[test]
fn the_line_shows_what_moved_and_how_long_it_took_last_time() {
    let mut tracker = Tracker::new(0, Duration::from_mins(30), Some(18_720));
    tracker.observe(600, &activity(1_000_000_000, 100_000_000, 1, ""));
    let seen = tracker.observe(1200, &activity(1_500_000_000, 100_000_000, 2, ""));
    assert_eq!(
        seen.line,
        "running 20 min · borg read 500.00 MB, written 0 B (2 processes; 500.00 MB since the last look) · last time 5 h 12 min"
    );
}

#[test]
fn without_a_borg_process_the_line_says_so_and_quiet_time_is_named() {
    let mut tracker = Tracker::new(0, Duration::from_mins(30), None);
    tracker.observe(60, &activity(0, 0, 0, "x"));
    let seen = tracker.observe(1500, &activity(0, 0, 0, "x"));
    assert_eq!(
        seen.line,
        "running 25 min · no borg process at the moment · nothing changed for 24 min"
    );
}

#[test]
fn the_borg_processes_below_proc_are_summed_and_others_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let make = |pid: &str, comm: &str, cmdline: &[u8], io: &str| {
        let p = dir.path().join(pid);
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("comm"), format!("{comm}\n")).unwrap();
        std::fs::write(p.join("cmdline"), cmdline).unwrap();
        std::fs::write(p.join("io"), io).unwrap();
    };
    make(
        "100",
        "borg",
        b"borg\0create\0",
        "rchar: 1000\nwchar: 10\nsyscr: 5\n",
    );
    make(
        "200",
        "python3",
        b"/usr/bin/python3\0/usr/bin/borg\0check\0",
        "rchar: 2000\nwchar: 20\n",
    );
    make("300", "sshd", b"sshd\0", "rchar: 999999\nwchar: 999999\n");
    std::fs::create_dir_all(dir.path().join("self")).unwrap();
    // a Borg process whose io file cannot be read does not count
    let hidden = dir.path().join("400");
    std::fs::create_dir_all(&hidden).unwrap();
    std::fs::write(hidden.join("comm"), "borg\n").unwrap();
    let found = read_borg_activity(dir.path());
    assert_eq!((found.read, found.written, found.processes), (3000, 30, 2));
}

#[test]
fn a_watch_returns_the_result_and_leaves_no_progress_file_but_the_last_duration() {
    let bench = Bench::new();
    std::fs::create_dir_all(bench.paths.state_dir()).unwrap();
    let facts = Facts::none();
    let env = Env {
        paths: &bench.paths,
        runner: bench.runner.as_ref(),
        logger: &bench.logger,
        notify: &bench.notify,
        history: Some(&bench.history),
        facts: &facts,
        now: 0,
        zone: TimeZone::UTC,
        nightly_run_id: None,
        aio: bench.aio(),
    };
    let extra = || String::new();
    let spec = Spec {
        name: "test-call",
        interval: Duration::from_millis(5),
        stall_after: Duration::from_mins(30),
        extra: &extra,
        shown: None,
    };
    let value = watch(&env, &spec, || {
        std::thread::sleep(Duration::from_millis(60));
        42
    });
    assert_eq!(value, 42);
    assert!(!progress_file(&bench.paths, "test-call").exists());
    let last = std::fs::read_to_string(last_file(&bench.paths, "test-call")).unwrap();
    assert!(last.starts_with("format=1\nseconds="), "{last}");
    assert!(bench.notify.sent().is_empty());
}

#[test]
fn status_names_a_running_watch_and_an_abandoned_one() {
    let bench = Bench::new();
    std::fs::create_dir_all(bench.paths.state_dir()).unwrap();
    write_atomic(
        &progress_file(&bench.paths, "aio-backup"),
        b"format=1\nname=aio-backup\nstarted_at=1\nupdated_at=1000\nstalled=no\nline=running 5 min\n",
        0o600,
    )
    .unwrap();
    write_atomic(
        &progress_file(&bench.paths, "backup"),
        b"format=1\nname=backup\nstarted_at=1\nupdated_at=100\nstalled=yes\nline=running 3 h 0 min\n",
        0o600,
    )
    .unwrap();
    write_atomic(
        &last_file(&bench.paths, "backup"),
        b"format=1\nseconds=9\n",
        0o600,
    )
    .unwrap();
    let lines = status_lines(&bench.paths, 1200);
    assert_eq!(
        lines,
        vec![
            "progress aio-backup: running 5 min".to_owned(),
            "progress backup: running 3 h 0 min [NO PROGRESS]".to_owned(),
        ]
    );
    let stale = status_lines(&bench.paths, 100_000);
    assert!(stale[0].contains("probably ended abnormally"), "{stale:?}");
}
