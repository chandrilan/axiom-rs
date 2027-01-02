//! Tests of the nightly run with a double for the steps.

use super::*;
use crate::lock::Locks;
use crate::notify::Level;
use crate::testing::Bench;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};

const BOOT: &str = "0b9c1d2e-3f4a-4b5c-8d6e-7f8091a2b3c4";
const START: i64 = 1_796_868_000;

type Script = Box<dyn Fn(&[&str], &[(String, String)]) -> i32 + Send + Sync>;

type Call = (Vec<String>, Vec<(String, String)>);

/// Records every step and answers with what the script says; each step
/// takes one second of the test clock.
struct FakeSteps {
    calls: Mutex<Vec<Call>>,
    limits: Mutex<Vec<Option<Duration>>>,
    script: Script,
    clock: std::sync::Arc<AtomicI64>,
}

impl Steps for FakeSteps {
    fn run(&self, args: &[&str], env: &[(String, String)], limit: Option<Duration>) -> i32 {
        self.limits.lock().unwrap().push(limit);
        self.calls
            .lock()
            .unwrap()
            .push((args.iter().map(|a| (*a).to_owned()).collect(), env.to_vec()));
        self.clock.fetch_add(1, Ordering::Relaxed);
        (self.script)(args, env)
    }
}

struct Rig {
    bench: Bench,
    locks: Locks,
    steps: FakeSteps,
    clock: std::sync::Arc<AtomicI64>,
    clock_fn: Box<dyn Fn() -> i64>,
    after_fn: Box<dyn Fn()>,
}

fn rig(script: impl Fn(&[&str], &[(String, String)]) -> i32 + Send + Sync + 'static) -> Rig {
    let bench = Bench::new();
    bench.write("proc/sys/kernel/random/boot_id", &format!("{BOOT}\n"));
    fsutil::create_private_dir(&bench.paths.state_dir()).unwrap();
    // what the real backup steps write when they confirm a backup (V-203
    // asks for it after a step that ended with 0)
    bench.write(
        "var/lib/axiom/last-successful-backup",
        &format!("format=1\ntimestamp={}\n", START + 1),
    );
    bench.write(
        "var/lib/axiom/last-successful-aio-backup",
        &format!("timestamp={}\n", START + 1),
    );
    let locks = Locks::open(bench.paths.lock_dir()).unwrap();
    let clock = std::sync::Arc::new(AtomicI64::new(START));
    let steps = FakeSteps {
        calls: Mutex::default(),
        limits: Mutex::default(),
        script: Box::new(script),
        clock: clock.clone(),
    };
    let reader = clock.clone();
    Rig {
        bench,
        locks,
        steps,
        clock,
        clock_fn: Box::new(move || reader.load(Ordering::Relaxed)),
        after_fn: Box::new(|| {}),
    }
}

impl Rig {
    fn nightly(&self, timeshift: bool) -> Nightly<'_> {
        Nightly {
            paths: &self.bench.paths,
            logger: &self.bench.logger,
            notify: &self.bench.notify,
            step_notify: &self.bench.notify,
            history: Some(&self.bench.history),
            steps: &self.steps,
            locks: &self.locks,
            snapshots: timeshift,
            aio: self.bench.aio(),
            skip: &[],
            maintenance_wait: Duration::from_millis(50),
            restart_until: None,
            zone: TimeZone::UTC,
            clock: &*self.clock_fn,
            after: &*self.after_fn,
        }
    }

    fn calls(&self) -> Vec<Vec<String>> {
        self.steps
            .calls
            .lock()
            .unwrap()
            .iter()
            .map(|(args, _)| args.clone())
            .collect()
    }
}

fn env_value(env: &[(String, String)], key: &str) -> Option<String> {
    env.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

fn append_fact(env: &[(String, String)], key: &str, value: &str) {
    use std::io::Write;
    let file = env_value(env, "AXIOM_NIGHTLY_FACTS").expect("facts file");
    let mut handle = OpenOptions::new().append(true).open(file).unwrap();
    writeln!(handle, "{key}\t{value}").unwrap();
}

fn history_kinds(rig: &Rig) -> Vec<(String, String)> {
    rig.bench
        .history
        .events(&crate::history::Query::default())
        .unwrap()
        .into_iter()
        .map(|e| (e.kind, serde_json::Value::Object(e.data).to_string()))
        .collect()
}

#[test]
fn a_quiet_night_runs_all_steps_in_order_and_sends_one_info_message() {
    let rig = rig(|_, _| 0);
    let status = rig.nightly(true).run().unwrap();
    assert_eq!(status, Status::Ok);
    let names: Vec<String> = rig.calls().iter().map(|c| c.join(" ")).collect();
    assert_eq!(
        names,
        [
            "updates pull",
            "backup run",
            "aio backup",
            "snapshot create",
            "updates run",
            "reboot run"
        ]
    );
    let sent = rig.bench.notify.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        (sent[0].0, sent[0].1.as_str()),
        (Level::Info, "AXIOM nightly run completed")
    );
    assert!(sent[0].2.starts_with("AXIOM nightly run · all up to date"));
    // Every step went well: none is listed.
    assert!(!sent[0].2.contains("Steps:"), "{}", sent[0].2);
    let last = state::read(&rig.bench.paths).unwrap();
    assert_eq!((last.status.as_str(), last.duration_seconds), ("ok", 6));
    assert_eq!(last.finished_at, Some(START + 6));
    let history = history_kinds(&rig);
    assert_eq!(history.iter().filter(|(k, _)| k == "step").count(), 6);
    let ver = history.iter().find(|(k, _)| k == "ver").unwrap();
    assert_eq!(ver.1, format!("{{\"v\":\"{}\"}}", crate::version()));
    let run = history.iter().find(|(k, _)| k == "run").unwrap();
    assert!(
        run.1.contains("\"st\":\"ok\"") && run.1.contains("\"n\":6"),
        "{run:?}"
    );
}

#[test]
fn a_running_full_repository_check_postpones_the_steps_that_need_it_quietly() {
    // V-150: no "repository in use", no failed step, no alert.
    let rig = rig(|_, _| 0);
    let pid = std::process::id();
    std::fs::create_dir_all(rig.bench.paths.proc_dir().join(pid.to_string())).unwrap();
    let now = || START;
    let _hold = crate::repohold::begin(&rig.bench.paths, &now, 36_000).unwrap();
    let status = rig.nightly(true).run().unwrap();
    assert_eq!(status, Status::Ok);
    let names: Vec<String> = rig.calls().iter().map(|c| c.join(" ")).collect();
    assert_eq!(names, ["updates pull", "snapshot create"]);
    let sent = rig.bench.notify.sent();
    assert!(sent.iter().all(|(level, ..)| !level.is_alert()), "{sent:?}");
    // V-204: its own line with the count, not an "ok"
    assert!(
        sent[0].2.contains("⏸ backup postponed (night 1)"),
        "{sent:?}"
    );
    assert!(
        sent[0].2.contains("⏸ updates postponed (night 1)"),
        "{sent:?}"
    );
}

#[test]
fn a_backup_that_is_postponed_a_second_night_in_a_row_is_an_alert() {
    // V-204: two nights without a backup is a risk for the data; the other
    // steps wait until the third night.
    let rig = rig(|_, _| 0);
    let pid = std::process::id();
    std::fs::create_dir_all(rig.bench.paths.proc_dir().join(pid.to_string())).unwrap();
    let now = || START;
    let _hold = crate::repohold::begin(&rig.bench.paths, &now, 3 * 86_400).unwrap();
    rig.nightly(true).run().unwrap();
    assert!(
        rig.bench
            .notify
            .sent()
            .iter()
            .all(|(level, ..)| !level.is_alert()),
        "the first night is quiet"
    );
    rig.clock.fetch_add(86_400, Ordering::Relaxed);
    rig.nightly(true).run().unwrap();
    let alerts: Vec<String> = rig
        .bench
        .notify
        .sent()
        .into_iter()
        .filter(|(level, ..)| level.is_alert())
        .map(|(_, title, _)| title)
        .collect();
    assert_eq!(
        alerts,
        [
            "AXIOM nightly step backup postponed",
            "AXIOM nightly step aio-backup postponed"
        ]
    );
    rig.clock.fetch_add(86_400, Ordering::Relaxed);
    rig.nightly(true).run().unwrap();
    let third: Vec<String> = rig
        .bench
        .notify
        .sent()
        .into_iter()
        .filter(|(level, title, _)| level.is_alert() && title.contains("updates"))
        .map(|(_, title, _)| title)
        .collect();
    assert_eq!(third, ["AXIOM nightly step updates postponed"]);
}

#[test]
fn steps_get_the_facts_file_and_the_run_id_and_the_file_is_gone_afterwards() {
    let rig = rig(|_, env| {
        let file = env_value(env, "AXIOM_NIGHTLY_FACTS").unwrap();
        let name = file.rsplit('/').next().unwrap();
        assert!(name.starts_with(".axiom.") && name.len() >= 13, "{name}");
        assert!(env_value(env, "AXIOM_NIGHTLY_RUN_ID").is_some());
        0
    });
    rig.nightly(false).run().unwrap();
    let calls = rig.steps.calls.lock().unwrap();
    let file = env_value(&calls[0].1, "AXIOM_NIGHTLY_FACTS").unwrap();
    assert!(!std::path::Path::new(&file).exists());
    assert_eq!(
        env_value(&calls[0].1, "AXIOM_NIGHTLY_RUN_ID").as_deref(),
        Some("r1")
    );
}

#[test]
fn only_the_reboot_step_gets_the_summary_so_far() {
    let rig = rig(|_, _| 0);
    rig.nightly(false).run().unwrap();
    let calls = rig.steps.calls.lock().unwrap();
    for (args, env) in calls.iter() {
        let summary = env_value(env, "AXIOM_NIGHTLY_SUMMARY");
        if args == &["reboot", "run"] {
            assert_eq!(
                summary.as_deref(),
                Some(
                    "Nightly run: pull: ok, 1 s; backup: ok, 1 s; aio-backup: ok, 1 s; updates: ok, 1 s"
                )
            );
        } else {
            assert_eq!(summary, None, "{args:?}");
        }
    }
}

#[test]
fn the_facts_of_the_steps_end_up_in_the_message() {
    let rig = rig(|args, env| {
        match args {
            ["updates", "run"] => append_fact(env, "apt_package", "curl|1|2"),
            ["backup", "run"] => append_fact(env, "backup_size", "24.00 GB|233.32 MB"),
            _ => {}
        }
        0
    });
    rig.nightly(false).run().unwrap();
    let text = &rig.bench.notify.sent()[0].2;
    assert!(
        text.starts_with("AXIOM nightly run · updates installed"),
        "{text}"
    );
    assert!(text.contains("apt: 1 package (curl)"), "{text}");
    assert!(text.contains("Backup: 24.00 GB (233.32 MB new)"), "{text}");
}

#[test]
fn a_failed_step_does_not_stop_the_night_and_the_alert_names_the_count() {
    let rig = rig(|args, _| i32::from(args == ["updates", "run"]) * 3);
    let status = rig.nightly(false).run().unwrap();
    assert_eq!(status, Status::Failed);
    assert_eq!(rig.calls().len(), 5, "the reboot still runs");
    let sent = rig.bench.notify.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (sent[0].0, sent[0].1.as_str()),
        (
            Level::Alert(crate::notify::Why::DataAtRisk),
            "AXIOM nightly run finished with 1 failed step(s)"
        )
    );
    assert!(
        sent[0]
            .2
            .starts_with("AXIOM nightly run · 1 failed step(s)")
    );
    assert!(sent[0].2.contains("✖ updates failed (exit 3) 1 s"));
    assert_eq!(state::read(&rig.bench.paths).unwrap().status, "failed");
    let warned = rig.bench.log.text();
    assert!(
        warned.contains("Nightly step 'updates' failed with exit status 3."),
        "{warned}"
    );
}

#[test]
fn a_failed_night_with_a_leftover_marker_tells_how_to_continue() {
    let rig = rig(|args, _| i32::from(args == ["backup", "run"]));
    rig.bench.write("var/lib/axiom/active-run", "format = 1\n");
    rig.nightly(false).run().unwrap();
    let names: Vec<String> = rig.calls().iter().map(|c| c.join(" ")).collect();
    assert_eq!(names[0], "boot recover", "recovery runs first: {names:?}");
    let sent = rig.bench.notify.sent();
    assert!(
        sent[0].2.contains(
            "An unfinished run marker is left over (it cannot be read); as root, run 'axiom boot recover' ('axiom status' shows it) before the next nightly run."
        ),
        "{}",
        sent[0].2
    );
}

#[test]
fn a_failed_snapshot_step_alerts_at_once_but_the_night_stays_ok() {
    let rig = rig(|args, _env| {
        if args == ["snapshot", "create"] {
            return 1;
        }
        0
    });
    let status = rig.nightly(true).run().unwrap();
    assert_eq!(status, Status::Ok);
    let sent = rig.bench.notify.sent();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(
        (sent[0].0, sent[0].1.as_str()),
        (
            Level::Alert(crate::notify::Why::DataAtRisk),
            "AXIOM system snapshot failed"
        )
    );
    assert!(sent[0].2.starts_with("Exit status 1, see"));
    assert_eq!(
        (sent[1].0, sent[1].1.as_str()),
        (Level::Info, "AXIOM nightly run completed with a warning")
    );
    assert!(sent[1].2.contains("⚠ snapshot warning (exit 1) 1 s"));
    assert_eq!(state::read(&rig.bench.paths).unwrap().status, "ok");
}

fn write_marker(rig: &Rig, boot: &str, created_at: i64) {
    rig.bench.write(
        "var/lib/axiom/planned-reboot",
        &format!("format=1\nreason=kernel\ncreated_at={created_at}\nboot_id={boot}\nrun_id=r1\n"),
    );
}

#[test]
fn a_marker_of_this_runs_reboot_step_makes_the_night_reboot_pending_without_a_message() {
    let rig = rig(|_, _| 0);
    // The reboot step writes the marker while it runs.
    let paths = rig.bench.paths.clone();
    let clock = rig.clock.clone();
    let writer = FakeSteps {
        calls: Mutex::default(),
        limits: Mutex::default(),
        clock: rig.clock.clone(),
        script: Box::new(move |args, _| {
            if args == ["reboot", "run"] {
                std::fs::write(
                    paths.planned_reboot_file(),
                    format!(
                        "format=1\nreason=kernel\ncreated_at={}\nboot_id={BOOT}\nrun_id=r1\n",
                        clock.load(Ordering::Relaxed)
                    ),
                )
                .unwrap();
            }
            0
        }),
    };
    let nightly = Nightly {
        steps: &writer,
        ..rig.nightly(false)
    };
    assert_eq!(nightly.run().unwrap(), Status::RebootPending);
    assert!(rig.bench.notify.sent().is_empty(), "boot recovery reports");
    assert_eq!(
        state::read(&rig.bench.paths).unwrap().status,
        "reboot-pending"
    );
}

#[test]
fn an_old_marker_or_one_of_another_boot_does_not_make_the_night_pending() {
    for (boot, created) in [
        (BOOT, START - 10),
        ("1b9c1d2e-3f4a-4b5c-8d6e-7f8091a2b3c4", START + 100),
    ] {
        let rig = rig(|_, _| 0);
        write_marker(&rig, boot, created);
        assert_eq!(
            rig.nightly(false).run().unwrap(),
            Status::Ok,
            "{boot} {created}"
        );
        assert_eq!(rig.bench.notify.sent().len(), 1);
    }
}

#[test]
fn a_second_nightly_run_is_refused_while_one_holds_the_lock() {
    let rig = rig(|_, _| 0);
    let _held = rig
        .locks
        .acquire("nightly", Mode::Exclusive, Duration::ZERO)
        .unwrap()
        .unwrap();
    let error = rig.nightly(false).run().unwrap_err();
    assert_eq!(
        error.message(),
        "Another nightly run is active; this run was not started."
    );
    // V-310: the CLI neither alerts for "busy" nor records it as a result.
    assert_eq!(error.exit_code(), crate::error::BUSY);
    assert!(rig.calls().is_empty());
}

#[test]
fn the_after_hook_runs_once_after_the_result_is_recorded() {
    let rig = rig(|_, _| 0);
    let order = std::sync::Arc::new(Mutex::new(Vec::new()));
    let seen = order.clone();
    let paths = rig.bench.paths.clone();
    let after = move || {
        seen.lock()
            .unwrap()
            .push(state::read(&paths).map(|l| l.status));
    };
    let nightly = Nightly {
        after: &after,
        ..rig.nightly(false)
    };
    nightly.run().unwrap();
    assert_eq!(*order.lock().unwrap(), vec![Some("ok".to_owned())]);
}

#[test]
fn the_summary_marks_warnings_and_failures() {
    let results = [
        StepResult {
            name: "backup".into(),
            status: 0,
            seconds: 100,
            postponed: 0,
        },
        StepResult {
            name: "snapshot".into(),
            status: 4,
            seconds: 5,
            postponed: 0,
        },
        StepResult {
            name: "updates".into(),
            status: 1,
            seconds: 3725,
            postponed: 0,
        },
    ];
    let summary = summarize(&results);
    assert_eq!(
        summary.text,
        "backup: ok, 1 min 40 s; snapshot: WARNING (exit status 4), 5 s; updates: FAILED (exit status 1), 1 h 2 min"
    );
    assert_eq!((summary.failed, summary.warned), (1, 1));
    assert_eq!(summarize(&[]).text, "");
}

#[test]
fn the_restart_announcement_uses_the_layout_and_falls_back_to_the_summary() {
    let (text, html) = restart_announcement(
        "apt_package\tcurl|1|2\n",
        Some("Nightly run: backup: ok, 1 s"),
        "Restarting now; AIO and the services start again after boot.",
        "2026-12-10 03:04",
    );
    assert!(
        text.starts_with("AXIOM nightly run · restarting the server\nRestarting now;"),
        "{text}"
    );
    assert!(text.contains("apt: 1 package (curl)"));
    assert!(html.unwrap().contains("restarting the server"));
    let (text, html) =
        restart_announcement("container_counts\tx|1|0|0\n", None, "n", "2026-12-10 03:04");
    assert_eq!(text, "Nightly run before the restart.");
    assert!(html.is_none());
}

#[test]
fn the_sample_message_is_the_documented_one() {
    let message = sample("2026-12-10 03:04").unwrap();
    assert!(
        message
            .text
            .starts_with("AXIOM nightly run · 3 container update(s)")
    );
    assert!(
        message
            .text
            .ends_with("\n2026-12-10 03:04 · took 12 min 35 s (sample)")
    );
}

#[test]
fn a_maintenance_run_that_ends_in_time_does_not_spoil_the_night() {
    let rig = rig(|_, _| 0);
    let held = rig.locks.maintenance().unwrap().expect("free");
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        drop(held);
    });
    let nightly = Nightly {
        maintenance_wait: Duration::from_secs(5),
        restart_until: None,
        ..rig.nightly(false)
    };
    let status = nightly.run().unwrap();
    release.join().unwrap();
    assert_ne!(status, Status::Failed);
    assert!(
        rig.bench.notify.sent().iter().all(|m| !m.0.is_alert()),
        "no alert: {:?}",
        rig.bench.notify.sent()
    );
}

#[test]
fn a_maintenance_lock_that_stays_busy_means_one_message_and_no_steps() {
    let rig = rig(|_, _| 0);
    let _held = rig.locks.maintenance().unwrap().expect("free");
    let err = rig.nightly(false).run().unwrap_err();
    assert!(
        err.message().contains("maintenance lock was still held"),
        "{}",
        err.message()
    );
    let sent = rig.bench.notify.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].1, "AXIOM: the nightly run did not run");
    assert!(rig.calls().is_empty(), "no step started");
}

#[test]
fn nightly_skip_switches_off_only_the_steps_that_may_go() {
    assert_eq!(
        skipped_steps(Some("apps, reboot,backup,nonsense")),
        ["reboot"]
    );
    assert!(skipped_steps(None).is_empty());

    let rig = rig(|_, _| 0);
    let skip = skipped_steps(Some("snapshot,apps,backup"));
    let mut nightly = rig.nightly(true);
    nightly.skip = &skip;
    assert_eq!(nightly.run().unwrap(), Status::Ok);
    let names: Vec<String> = rig.calls().iter().map(|c| c.join(" ")).collect();
    assert_eq!(
        names,
        [
            "updates pull",
            "backup run",
            "aio backup",
            "updates run",
            "reboot run"
        ]
    );
}

fn reboot_step_writing_a_marker(
    rig: &Rig,
    failed_steps: &'static [&'static str],
    reboot_status: i32,
) -> FakeSteps {
    let paths = rig.bench.paths.clone();
    let clock = rig.clock.clone();
    FakeSteps {
        calls: Mutex::default(),
        limits: Mutex::default(),
        clock: rig.clock.clone(),
        script: Box::new(move |args, _| {
            if args == ["reboot", "run"] {
                std::fs::write(
                    paths.planned_reboot_file(),
                    format!(
                        "format=1\nreason=kernel\ncreated_at={}\nboot_id={BOOT}\nrun_id=r1\n",
                        clock.load(Ordering::Relaxed)
                    ),
                )
                .unwrap();
                return reboot_status;
            }
            i32::from(failed_steps.contains(&args[0])) * 3
        }),
    }
}

/// V-715, the night of 2026-12-31: "Nightly step 'reboot' failed with exit
/// status 143", one second after "Requested: reboot (kernel)".
#[test]
fn a_reboot_step_that_its_own_restart_stops_is_done() {
    let rig = rig(|_, _| 0);
    let steps = reboot_step_writing_a_marker(&rig, &[], 143);
    let nightly = Nightly {
        steps: &steps,
        ..rig.nightly(false)
    };
    assert_eq!(nightly.run().unwrap(), Status::RebootPending);
    assert!(rig.bench.notify.sent().iter().all(|m| !m.0.is_alert()));
    // 2027-01-02: the card after the restart reads the history, which kept 143.
    let history = rig
        .bench
        .history
        .events(&crate::history::Query::default())
        .unwrap();
    let reboot = history
        .iter()
        .find(|e| e.kind == "step" && e.data["s"] == "reboot")
        .unwrap();
    assert_eq!(reboot.data["st"], 0);
}

#[test]
fn every_step_but_the_backup_has_a_ceiling_and_the_ceiling_is_handed_to_the_step() {
    // V-195: a step that hangs must not hold the night for days.
    let rig = rig(|_, _| 0);
    rig.nightly(false).run().unwrap();
    let limits = rig.steps.limits.lock().unwrap().clone();
    let calls = rig.calls();
    assert_eq!(limits.len(), calls.len());
    for (call, limit) in calls.iter().zip(&limits) {
        match call.join(" ").as_str() {
            "backup run" => assert_eq!(*limit, None),
            other => assert!(
                limit
                    .is_some_and(|l| l >= Duration::from_hours(2) && l <= Duration::from_hours(12)),
                "{other}: {limit:?}"
            ),
        }
    }
}

#[test]
fn a_step_that_ran_into_its_ceiling_is_named_and_the_next_steps_still_run() {
    let rig = rig(|_, _| 0);
    // the double lets 8 hours pass inside `updates`
    let clock = rig.clock.clone();
    let steps = FakeSteps {
        calls: Mutex::default(),
        limits: Mutex::default(),
        clock: rig.clock.clone(),
        script: Box::new(move |args, _| {
            if args[0] == "updates" {
                clock.fetch_add(8 * 3600, Ordering::Relaxed);
                143
            } else {
                0
            }
        }),
    };
    let nightly = Nightly {
        steps: &steps,
        ..rig.nightly(false)
    };
    nightly.run().unwrap();
    let calls: Vec<String> = steps
        .calls
        .lock()
        .unwrap()
        .iter()
        .map(|(args, _)| args.join(" "))
        .collect();
    assert!(calls.contains(&"reboot run".to_owned()), "{calls:?}");
}

#[test]
fn a_failed_step_before_the_reboot_is_an_alert_at_once() {
    // V-190: the report travelled with the marker and the restart message is
    // an info; a night with a failure and a reboot said "problem" nowhere.
    let rig = rig(|_, _| 0);
    let steps = reboot_step_writing_a_marker(&rig, &["backup"], 0);
    let nightly = Nightly {
        steps: &steps,
        ..rig.nightly(false)
    };
    assert_eq!(nightly.run().unwrap(), Status::RebootPending);
    let sent = rig.bench.notify.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, Level::Alert(crate::notify::Why::DataAtRisk));
    assert_eq!(
        sent[0].1,
        "AXIOM nightly run finished with 1 failed step(s); a reboot is pending"
    );
}

#[test]
fn a_reboot_step_that_failed_leaves_no_pending_night_even_with_its_marker() {
    // V-190: `systemctl reboot` failed and the marker could not be removed.
    let rig = rig(|_, _| 0);
    let steps = reboot_step_writing_a_marker(&rig, &[], 1);
    let nightly = Nightly {
        steps: &steps,
        ..rig.nightly(false)
    };
    assert_eq!(nightly.run().unwrap(), Status::Failed);
    let sent = rig.bench.notify.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, Level::Alert(crate::notify::Why::DataAtRisk));
}

#[test]
fn a_good_night_waits_for_the_offsite_copy_and_a_failed_one_does_not() {
    // V-189
    let rig = rig(|_, _| 0);
    rig.bench.write(
        "var/lib/axiom/last-offsite-pull",
        &format!("format=1\nserved_at={}\n", START - 80_000),
    );
    rig.nightly(false).run().unwrap();
    assert!(rig.bench.notify.sent().is_empty(), "the message waits");
    // Nobody looked after it: the next night sends it before its own.
    for (file, key) in [
        ("last-successful-backup", "format=1\n"),
        ("last-successful-aio-backup", ""),
    ] {
        let at = rig.clock.load(Ordering::Relaxed) + 1;
        rig.bench.write(
            &format!("var/lib/axiom/{file}"),
            &format!("{key}timestamp={at}\n"),
        );
    }
    rig.nightly(false).run().unwrap();
    let sent = rig.bench.notify.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1, "AXIOM nightly run completed");
    assert!(sent[0].2.contains("Offsite ✔ 22 h ago"), "{}", sent[0].2);

    let failed = self::rig(|args, _| i32::from(args == ["updates", "run"]));
    failed.bench.write(
        "var/lib/axiom/last-offsite-pull",
        &format!("format=1\nserved_at={}\n", START - 80_000),
    );
    failed.nightly(false).run().unwrap();
    let sent = failed.bench.notify.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, Level::Alert(crate::notify::Why::DataAtRisk));
    assert!(failed.bench.paths.state_dir().join("night-report").exists());
}

// --- one night, one alert (V-234) -----------------------------------------

/// A step script that alerts like a real step does.
fn alerting(step: &'static str, status: i32) -> impl Fn(&[&str], &[(String, String)]) -> i32 {
    move |args, env| {
        if args[0] != step {
            return 0;
        }
        let facts = env_value(env, "AXIOM_NIGHTLY_FACTS").expect("facts file");
        let root = facts.split("/run/").next().unwrap().to_owned();
        let paths = Paths::with_root(root);
        assert!(alerts::add(
            &paths,
            "AXIOM Borg backup failed",
            "status 2 | see\nthe log"
        ));
        status
    }
}

#[test]
fn a_failed_step_and_its_reason_are_one_alert() {
    let rig = rig(alerting("backup", 1));
    assert_eq!(rig.nightly(false).run().unwrap(), Status::Failed);
    let sent = rig.bench.notify.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].0.is_alert());
    assert!(
        sent[0]
            .2
            .contains("■ AXIOM Borg backup failed\nstatus 2   see the log"),
        "{}",
        sent[0].2
    );
    assert!(alerts::read(&rig.bench.paths).is_empty(), "told once");
}

#[test]
fn a_night_whose_steps_ended_well_but_alerted_is_an_alert() {
    let rig = rig(alerting("updates", 0));
    assert_eq!(rig.nightly(false).run().unwrap(), Status::Ok);
    let sent = rig.bench.notify.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].0.is_alert());
    assert_eq!(
        sent[0].1,
        "AXIOM nightly run completed, but needs attention (1)"
    );
    assert!(sent[0].2.contains("■ AXIOM Borg backup failed"));
}

#[test]
fn what_a_broken_off_night_collected_is_told_by_the_next_one() {
    let rig = rig(|_, _| 0);
    assert!(alerts::add(
        &rig.bench.paths,
        "AXIOM Borg backup failed",
        "x"
    ));
    rig.nightly(false).run().unwrap();
    let sent = rig.bench.notify.sent();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[0].1, "AXIOM nightly run broke off before its report");
    assert_eq!(sent[1].0, Level::Info);
}

#[test]
fn without_aio_the_night_has_no_aio_step() {
    // V-298
    let rig = rig(|_, _| 0);
    rig.bench.without_aio();
    assert_eq!(rig.nightly(true).run().unwrap(), Status::Ok);
    let names: Vec<String> = rig.calls().iter().map(|c| c.join(" ")).collect();
    assert_eq!(
        names,
        [
            "updates pull",
            "backup run",
            "snapshot create",
            "updates run",
            "reboot run"
        ]
    );
    let sent = rig.bench.notify.sent();
    assert!(!sent[0].2.contains("aio"), "{sent:?}");
}

#[test]
fn the_example_in_the_readme_is_what_axiom_writes() {
    // V-302: invented data, real layout.
    let message = layout::compose(&layout::Input {
        facts: "container_counts\t9|2|0|2\n\
            container_update\timmich|ghcr.io/immich-app/immich-server:release|1a2b3c4d5e6f\n\
            container_update\tvaultwarden|vaultwarden/server:alpine|2b3c4d5e6f70\n\
            apt_package\tcurl|8.14.1-2|8.14.1-2+deb13u1\n\
            apt_package\topenssl|3.5.1-1|3.5.1-1+deb13u1\n\
            backup_archive\tmyserver-2026-11-02_03-00\n\
            backup_size\t412.80 GB|1.24 GB\n\
            backup_duration\t252\n\
            offsite_state\tpulled|1.26 GB new · 14m 10s · 17 snapshots · disk 40% used\n",
        outcome: Outcome::Ok,
        summary: "Nightly run took 9 min 41 s. backup: ok, 4 min 12 s; updates: ok, 5 min 20 s; reboot: ok, 3 s",
        duration_text: "took 9 min 41 s",
        failed_steps: 0,
        note: None,
        stamp: "02.11.2026, 03:10",
    })
    .unwrap();
    let readme = include_str!("../../README.md");
    assert!(readme.contains(&message.text), "{}", message.text);
}

#[test]
fn a_state_the_disk_did_not_take_holds_the_reboot_back() {
    let rig = rig(|_, _| 0);
    let held = rig.bench.paths.run_dir().join("schedule-state.unsaved");
    fs::create_dir_all(rig.bench.paths.run_dir()).unwrap();
    fs::write(&held, "format=1\n").unwrap();
    rig.nightly(false).run().unwrap();
    assert!(
        !rig.calls()
            .iter()
            .any(|c| c.first().is_some_and(|w| w == "reboot"))
    );
}

#[test]
fn late_in_the_day_nothing_begins_that_restarts() {
    // V-740: START is 02:00 UTC.
    for (until, late) in [(Some("01:00"), true), (Some("06:00"), false), (None, false)] {
        let rig = rig(|_, _| 0);
        let mut night = rig.nightly(false);
        night.restart_until = until.map(str::to_owned);
        night.run().unwrap();
        let calls = rig.calls();
        let has = |words: &str| calls.iter().any(|c| c.join(" ") == words);
        assert_eq!(has("updates run --only containers"), late, "{calls:?}");
        assert_eq!(has("reboot run"), !late, "{calls:?}");
        assert!(has("backup run"), "{calls:?}");
        let told = rig.bench.notify.sent();
        assert_eq!(
            told.iter()
                .any(|m| m.1 == "AXIOM put off the restarts of the night"),
            late
        );
    }
}
