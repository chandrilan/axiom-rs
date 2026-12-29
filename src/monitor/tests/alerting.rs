//! When an alert goes out, repeats and recovers; the status.

use super::*;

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
