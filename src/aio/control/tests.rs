#![allow(clippy::redundant_closure_for_method_calls)]
use super::*;
use crate::aio::tests::{answer, idle_routes};
use crate::exec::{Output, RoutedRunner, Runner};
use crate::lock::Locks;
use crate::record::Facts;
use crate::testing::Bench;
use jiff::tz::TimeZone;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

const NOW: i64 = 1_796_000_000;
const ID1: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const ID2: &str = "2222222222222222222222222222222222222222222222222222222222222222";
const BACKUP: &str = "docker exec --env DAILY_BACKUP=1 --env AUTOMATIC_UPDATES=1 --env SEND_SUCCESS_NOTIFICATIONS=0 nextcloud-aio-mastercontainer /daily-backup.sh";
const STOP: &str =
    "docker exec --env STOP_CONTAINERS=1 nextcloud-aio-mastercontainer /daily-backup.sh";
const START: &str =
    "docker exec --env START_CONTAINERS=1 nextcloud-aio-mastercontainer /daily-backup.sh";
const BORG: &str = "docker inspect --format {{.State.Running}} {{.State.ExitCode}} {{.State.FinishedAt}} nextcloud-aio-borgbackup";
const MASTER_ID: &str = "docker inspect --format {{.Id}} nextcloud-aio-mastercontainer";
const PS: &str = "docker ps --format {{.Names}}";
const PS_ALL: &str = "docker ps -a --format json";
const SCHEDULE: &str = r#"docker exec nextcloud-aio-mastercontainer sh -c if [ -f "$1" ]; then echo present; else echo absent; fi aio-file-test /mnt/docker-aio-config/data/daily_backup_time"#;
const RUNNING: &str = r#"docker exec nextcloud-aio-mastercontainer sh -c if [ -f "$1" ]; then echo present; else echo absent; fi aio-file-test /mnt/docker-aio-config/data/daily_backup_running"#;

/// Answers from `before` until the command `trigger` ran, then from `after`.
struct Phased {
    before: Arc<RoutedRunner>,
    after: Arc<RoutedRunner>,
    trigger: &'static str,
    switched: AtomicBool,
}

impl Runner for Phased {
    fn run(&self, command: &crate::exec::Command) -> crate::error::Result<Output> {
        let switched = self.switched.load(Ordering::SeqCst);
        let out = if switched {
            self.after.run(command)
        } else {
            self.before.run(command)
        };
        if command.display() == self.trigger {
            self.switched.store(true, Ordering::SeqCst);
        }
        out
    }
}

fn borg_time(seconds: i64) -> String {
    jiff::Timestamp::from_second(seconds).unwrap().to_string()
}

/// A healthy AIO whose last backup finished 200 s after `NOW`.
fn healthy(r: &RoutedRunner) {
    idle_routes(r);
    answer(r, MASTER_ID, 0, &format!("{ID1}\n"));
    answer(r, BORG, 0, &format!("false 0 {}\n", borg_time(NOW + 200)));
    answer(
        r,
        &format!("docker logs --since {NOW} --tail all nextcloud-aio-borgbackup"),
        0,
        "Backup finished successfully on Thu Dec 10\n",
    );
}

fn disk(b: &Bench, percent: u32) {
    let mount = b.paths.backup_mount();
    answer(
        &b.runner,
        &format!("df -P -- {}", mount.display()),
        0,
        &format!(
            "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/x 100 50 50 {percent}% /m\n"
        ),
    );
}

struct Rig {
    bench: Bench,
    facts: Facts,
    clock: AtomicI64,
    maintenance: crate::lock::MaintenanceLock,
    repository: Lock,
    _locks: Locks,
}

impl Rig {
    fn new() -> Self {
        let bench = Bench::new();
        let locks = Locks::open(bench.paths.lock_dir()).unwrap();
        let maintenance = locks.maintenance().unwrap().unwrap();
        let repository = locks
            .repository("aio-borg", crate::lock::Mode::Exclusive)
            .unwrap()
            .unwrap();
        Self {
            bench,
            facts: Facts::none(),
            clock: AtomicI64::new(NOW),
            maintenance,
            repository,
            _locks: locks,
        }
    }

    fn with<R>(&self, runner: &dyn Runner, job: impl FnOnce(&Control<'_>, Held<'_>) -> R) -> R {
        let env = Env {
            paths: &self.bench.paths,
            runner,
            logger: &self.bench.logger,
            notify: &self.bench.notify,
            history: Some(&self.bench.history),
            facts: &self.facts,
            now: NOW,
            zone: TimeZone::get("Europe/Berlin").unwrap(),
            nightly_run_id: None,
        };
        let clock = || self.clock.fetch_add(10, Ordering::SeqCst);
        let sleep = |_: Duration| {};
        let control = Control::new(&env, "host", &sleep, &clock);
        let held = Held::new(&self.maintenance, &self.repository).unwrap();
        job(&control, held)
    }
}

#[test]
fn the_output_patterns_find_what_aio_calls_an_error() {
    for bad in [
        "Something seems to be wrong: x",
        "could not start",
        "Unable to reach",
        "not successful",
        "line\nerror: boom\n",
        "a failed run",
        "Exception\n",
        "FATAL",
    ] {
        assert!(output_has_error(bad), "{bad}");
    }
    for good in ["Daily backup script has finished", "terror", "no problem"] {
        assert!(!output_has_error(good), "{good}");
    }
}

#[test]
fn a_verified_backup_writes_the_marker() {
    let rig = Rig::new();
    healthy(&rig.bench.runner);
    disk(&rig.bench, 40);
    answer(
        &rig.bench.runner,
        BACKUP,
        0,
        "x\nDaily backup script has finished\n",
    );
    let got = rig
        .with(rig.bench.runner.as_ref(), |c, held| {
            c.backup_phase(true, held)
        })
        .map_err(|e| crate::testing::headline(&e).to_owned());
    assert_eq!(
        got.as_deref(),
        Ok(
            "The AIO script completed, Borg exited successfully during this run, and AIO returned to idle with healthy Apache."
        )
    );
    let marker = std::fs::read_to_string(rig.bench.paths.aio_success_file()).unwrap();
    assert!(marker.starts_with("format=1\ntimestamp="), "{marker}");
    assert!(marker.contains("hostname=host\nrun_id=r1\n"), "{marker}");
    let calls: Vec<String> = rig
        .bench
        .runner
        .calls()
        .iter()
        .map(crate::exec::Command::display)
        .collect();
    assert_eq!(calls.iter().filter(|c| *c == BACKUP).count(), 1);
}

#[test]
fn a_backup_confirmed_by_borg_keeps_its_marker_when_aio_stays_unhealthy() {
    // 2026-12-18: the backup was fine, AIO was unhealthy for a while; the
    // missing marker then raised a false alarm 36 h later (V-145).
    let rig = Rig::new();
    let before = Arc::new(RoutedRunner::new());
    healthy(&before);
    let after = Arc::new(RoutedRunner::new());
    healthy(&after);
    answer(
        &after,
        "docker ps --filter health=unhealthy --format {{.Names}}",
        0,
        "nextcloud-aio-nextcloud\n",
    );
    let df = format!("df -P -- {}", rig.bench.paths.backup_mount().display());
    let reply =
        "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/x 100 50 50 40% /m\n";
    for runner in [&before, &after] {
        answer(runner, &df, 0, reply);
        answer(runner, BACKUP, 0, "x\nDaily backup script has finished\n");
    }
    let runner = Phased {
        before,
        after,
        trigger: BACKUP,
        switched: AtomicBool::new(false),
    };
    let got = rig.with(&runner, |c, held| c.backup_phase(true, held));
    let reason = got.unwrap_err();
    assert!(
        reason.contains("confirmed by Borg, but AIO did not return"),
        "{reason}"
    );
    assert!(rig.bench.paths.aio_success_file().exists());
}

#[test]
fn a_full_disk_stops_the_backup_before_it_starts() {
    let rig = Rig::new();
    healthy(&rig.bench.runner);
    disk(&rig.bench, 98);
    let got = rig
        .with(rig.bench.runner.as_ref(), |c, held| {
            c.backup_phase(true, held)
        })
        .map_err(|e| crate::testing::headline(&e).to_owned());
    let mount = rig.bench.paths.backup_mount();
    assert_eq!(
        got,
        Err(format!(
            "The AIO backup was not started: {} is 98% full (limit 97%).",
            mount.display()
        ))
    );
    assert!(
        !rig.bench
            .runner
            .calls()
            .iter()
            .any(|c| c.display() == BACKUP)
    );
}

#[test]
fn an_error_in_the_script_output_is_not_a_backup_and_the_evidence_is_kept() {
    let rig = Rig::new();
    healthy(&rig.bench.runner);
    disk(&rig.bench, 40);
    answer(
        &rig.bench.runner,
        BACKUP,
        0,
        "error: boom\nDaily backup script has finished\n",
    );
    let got = rig
        .with(rig.bench.runner.as_ref(), |c, held| {
            c.backup_phase(true, held)
        })
        .map_err(|e| crate::testing::headline(&e).to_owned());
    assert_eq!(
        got,
        Err(
            "The AIO script output contains an error indication. (daily-backup command status: 0)."
                .to_owned()
        )
    );
    assert!(!rig.bench.paths.aio_success_file().exists());
    let evidence = rig.bench.paths.root().join("var/lib/axiom/evidence");
    let kept = std::fs::read_dir(evidence).map_or(0, Iterator::count);
    assert_eq!(kept, 1);
}

#[test]
fn a_missing_completion_message_is_not_a_backup() {
    let rig = Rig::new();
    healthy(&rig.bench.runner);
    disk(&rig.bench, 40);
    answer(&rig.bench.runner, BACKUP, 0, "nothing\n");
    let got = rig
        .with(rig.bench.runner.as_ref(), |c, held| {
            c.backup_phase(true, held)
        })
        .map_err(|e| crate::testing::headline(&e).to_owned());
    assert_eq!(
        got,
        Err(
            "The AIO script completion message is missing. (daily-backup command status: 0)."
                .to_owned()
        )
    );
}

#[test]
fn a_borg_container_that_finished_before_the_run_is_not_this_backup() {
    let rig = Rig::new();
    healthy(&rig.bench.runner);
    disk(&rig.bench, 40);
    answer(
        &rig.bench.runner,
        BORG,
        0,
        &format!("false 0 {}\n", borg_time(NOW - 3600)),
    );
    answer(
        &rig.bench.runner,
        BACKUP,
        0,
        "Daily backup script has finished\n",
    );
    let got = rig
        .with(rig.bench.runner.as_ref(), |c, held| {
            c.backup_phase(true, held)
        })
        .map_err(|e| crate::testing::headline(&e).to_owned());
    assert_eq!(
        got,
        Err("The AIO Borg container did not finish during this backup run. (daily-backup command status: 0).".to_owned())
    );
}

#[test]
fn borg_errors_and_a_missing_success_line_are_not_a_backup() {
    for (log, reason) in [
        (
            "Backup finished successfully on x\nBackup failed y\n",
            "The Borg backup log contains an error indication.",
        ),
        (
            "nothing\n",
            "The Borg backup script success message is missing.",
        ),
    ] {
        let rig = Rig::new();
        healthy(&rig.bench.runner);
        disk(&rig.bench, 40);
        answer(
            &rig.bench.runner,
            &format!("docker logs --since {NOW} --tail all nextcloud-aio-borgbackup"),
            0,
            log,
        );
        answer(
            &rig.bench.runner,
            BACKUP,
            0,
            "Daily backup script has finished\n",
        );
        let got = rig
            .with(rig.bench.runner.as_ref(), |c, held| {
                c.backup_phase(true, held)
            })
            .map_err(|e| crate::testing::headline(&e).to_owned());
        assert_eq!(
            got,
            Err(format!("{reason} (daily-backup command status: 0)."))
        );
    }
}

#[test]
fn the_watchtower_hint_is_ignored_only_when_watchtower_ended_cleanly() {
    let out = format!("{WATCHTOWER_LINE}\nDaily backup script has finished\n");
    for (watchtower, ok) in [
        (format!("false 0 {}\n", borg_time(NOW + 100)), true),
        (format!("false 1 {}\n", borg_time(NOW + 100)), false),
        (format!("false 0 {}\n", borg_time(NOW - 100)), false),
    ] {
        let rig = Rig::new();
        healthy(&rig.bench.runner);
        answer(
            &rig.bench.runner,
            "docker inspect --format {{.State.Running}} {{.State.ExitCode}} {{.State.FinishedAt}} nextcloud-aio-watchtower",
            0,
            &watchtower,
        );
        let got = rig.with(rig.bench.runner.as_ref(), |c, _| {
            c.verify_backup_result(&out, NOW)
        });
        assert_eq!(got.is_ok(), ok, "{watchtower}");
    }
}

#[test]
fn a_killed_call_is_never_retried() {
    let rig = Rig::new();
    healthy(&rig.bench.runner);
    disk(&rig.bench, 40);
    answer(&rig.bench.runner, BACKUP, 137, "partial\n");
    let got = rig
        .with(rig.bench.runner.as_ref(), |c, held| {
            c.backup_phase(true, held)
        })
        .map_err(|e| crate::testing::headline(&e).to_owned());
    let reason = got.unwrap_err();
    assert!(
        reason.starts_with("The AIO daily-backup call was killed by a signal after "),
        "{reason}"
    );
    assert!(
        crate::testing::headline(&reason).ends_with("will not be retried."),
        "{reason}"
    );
    let runs = rig
        .bench
        .runner
        .calls()
        .iter()
        .filter(|c| c.display() == BACKUP)
        .count();
    assert_eq!(runs, 1);
}

#[test]
fn a_mastercontainer_self_update_with_aios_own_schedule_is_waited_for() {
    let rig = Rig::new();
    let before = Arc::new(RoutedRunner::new());
    healthy(&before);
    answer(&before, BACKUP, 137, "Starting mastercontainer update...\n");
    let after = Arc::new(RoutedRunner::new());
    healthy(&after);
    answer(&after, MASTER_ID, 0, &format!("{ID2}\n"));
    answer(
        &after,
        "docker inspect --format {{.State.Running}} {{.Id}} nextcloud-aio-mastercontainer",
        0,
        &format!("true {ID2}\n"),
    );
    answer(
        &after,
        "docker exec nextcloud-aio-mastercontainer true",
        0,
        "",
    );
    answer(&after, SCHEDULE, 0, "present\n");
    answer(&after, RUNNING, 0, "absent\n");
    disk(&rig.bench, 40);
    // the disk answer lives on the bench runner; copy it to both phases
    let mount = rig.bench.paths.backup_mount();
    let df = format!("df -P -- {}", mount.display());
    let reply =
        "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/x 100 50 50 40% /m\n";
    answer(&before, &df, 0, reply);
    answer(&after, &df, 0, reply);
    let runner = Phased {
        before,
        after: after.clone(),
        trigger: BACKUP,
        switched: AtomicBool::new(false),
    };
    let got = rig.with(&runner, |c, held| c.backup_phase(true, held));
    assert!(
        got.unwrap()
            .starts_with("AIO resumed the daily backup itself")
    );
    // V-167: the announced update that goes well leaves no evidence/incident.
    let evidence = rig.bench.paths.root().join("var/lib/axiom/evidence");
    assert_eq!(std::fs::read_dir(evidence).map_or(0, Iterator::count), 0);
    // "not running" before it was ever seen running is not "finished": the
    // lock file is looked at for the whole grace period (V-068)
    let looks = after
        .calls()
        .iter()
        .filter(|c| c.display() == RUNNING)
        .count();
    assert!(looks >= 10, "only {looks} looks at the lock file");
    assert!(rig.bench.paths.aio_success_file().exists());
}

#[test]
fn with_no_own_schedule_after_a_self_update_the_script_runs_again() {
    let rig = Rig::new();
    let before = Arc::new(RoutedRunner::new());
    healthy(&before);
    answer(&before, BACKUP, 137, "Starting mastercontainer update...\n");
    let after = Arc::new(RoutedRunner::new());
    healthy(&after);
    answer(&after, MASTER_ID, 0, &format!("{ID2}\n"));
    answer(
        &after,
        "docker inspect --format {{.State.Running}} {{.Id}} nextcloud-aio-mastercontainer",
        0,
        &format!("true {ID2}\n"),
    );
    answer(
        &after,
        "docker exec nextcloud-aio-mastercontainer true",
        0,
        "",
    );
    answer(&after, SCHEDULE, 0, "absent\n");
    answer(&after, PS, 0, "nextcloud-aio-mastercontainer\n");
    // the second call (same command line) succeeds
    answer(&after, BACKUP, 0, "Daily backup script has finished\n");
    let mount = rig.bench.paths.backup_mount();
    let df = format!("df -P -- {}", mount.display());
    let reply =
        "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/x 100 50 50 40% /m\n";
    answer(&before, &df, 0, reply);
    answer(&after, &df, 0, reply);
    // the first attempt starts at NOW and the second later: the Borg log is asked with the later time
    let runner = Phased {
        before,
        after: after.clone(),
        trigger: BACKUP,
        switched: AtomicBool::new(false),
    };
    let got = rig.with(&runner, |c, held| c.backup_phase(true, held));
    // the log route of the second attempt carries a later start time, so the run ends unconfirmed here
    assert!(got.is_err());
    let runs = after
        .calls()
        .iter()
        .filter(|c| c.display() == BACKUP)
        .count();
    assert_eq!(runs, 1, "the script was started a second time");
}

#[test]
fn stop_needs_an_idle_aio_and_confirms_every_service_stopped() {
    let rig = Rig::new();
    let before = Arc::new(RoutedRunner::new());
    idle_routes(&before);
    answer(&before, STOP, 0, "done\n");
    let after = Arc::new(RoutedRunner::new());
    idle_routes(&after);
    answer(
        &after,
        PS_ALL,
        0,
        &crate::testing::ps_json(
            "nextcloud-aio-mastercontainer running\nnextcloud-aio-nextcloud exited\n",
        ),
    );
    answer(
        &after,
        PS,
        0,
        "nextcloud-aio-mastercontainer\nmatrix-livekit\n",
    );
    let runner = Phased {
        before,
        after,
        trigger: STOP,
        switched: AtomicBool::new(false),
    };
    let got = rig.with(&runner, |c, held| c.stop(held));
    assert_eq!(
        got.as_deref(),
        Ok("All AIO service containers are stopped; only the mastercontainer remains running.")
    );
}

/// Like [`Phased`], but the first calls of `PS_ALL` after the trigger still
/// come from `busy`: AIO needs a moment to report the stopped state.
struct Slow {
    before: Arc<RoutedRunner>,
    busy: Arc<RoutedRunner>,
    after: Arc<RoutedRunner>,
    trigger: &'static str,
    switched: AtomicBool,
    inspected: AtomicI64,
}

impl Runner for Slow {
    fn run(&self, command: &crate::exec::Command) -> crate::error::Result<Output> {
        if !self.switched.load(Ordering::SeqCst) {
            if command.display() == self.trigger {
                self.switched.store(true, Ordering::SeqCst);
            }
            return self.before.run(command);
        }
        if command.display() == PS_ALL && self.inspected.fetch_add(1, Ordering::SeqCst) < 2 {
            return self.busy.run(command);
        }
        if self.inspected.load(Ordering::SeqCst) < 3 {
            return self.busy.run(command);
        }
        self.after.run(command)
    }
}

#[test]
fn stop_waits_until_aio_reports_the_stopped_state() {
    let rig = Rig::new();
    let before = Arc::new(RoutedRunner::new());
    idle_routes(&before);
    answer(&before, STOP, 0, "done\n");
    let busy = Arc::new(RoutedRunner::new());
    idle_routes(&busy);
    let after = Arc::new(RoutedRunner::new());
    idle_routes(&after);
    answer(
        &after,
        PS_ALL,
        0,
        &crate::testing::ps_json(
            "nextcloud-aio-mastercontainer running\nnextcloud-aio-nextcloud exited\n",
        ),
    );
    answer(&after, PS, 0, "nextcloud-aio-mastercontainer\n");
    let runner = Slow {
        before,
        busy,
        after,
        trigger: STOP,
        switched: AtomicBool::new(false),
        inspected: AtomicI64::new(0),
    };
    let got = rig.with(&runner, |c, held| c.stop(held));
    assert!(got.is_ok(), "{got:?}");
}

#[test]
fn stop_fails_when_a_service_container_still_runs() {
    let rig = Rig::new();
    let before = Arc::new(RoutedRunner::new());
    idle_routes(&before);
    answer(&before, STOP, 0, "done\n");
    let after = Arc::new(RoutedRunner::new());
    idle_routes(&after);
    answer(
        &after,
        PS_ALL,
        0,
        &crate::testing::ps_json(
            "nextcloud-aio-mastercontainer running\nnextcloud-aio-nextcloud exited\n",
        ),
    );
    answer(
        &after,
        PS,
        0,
        "nextcloud-aio-mastercontainer\nnextcloud-aio-database\n",
    );
    let runner = Phased {
        before,
        after,
        trigger: STOP,
        switched: AtomicBool::new(false),
    };
    let got = rig.with(&runner, |c, held| c.stop(held));
    assert_eq!(
        got,
        Err(
            "At least one AIO service container is still running or could not be inspected."
                .to_owned()
        )
    );
}

#[test]
fn stop_rejects_an_error_in_the_script_output() {
    let rig = Rig::new();
    idle_routes(&rig.bench.runner);
    answer(&rig.bench.runner, STOP, 0, "Something seems to be wrong\n");
    let got = rig.with(rig.bench.runner.as_ref(), |c, held| c.stop(held));
    assert_eq!(
        got,
        Err("The AIO stop script output contains an error indication.".to_owned())
    );
}

#[test]
fn start_runs_only_from_a_confirmed_stopped_state() {
    let rig = Rig::new();
    idle_routes(&rig.bench.runner);
    let got = rig.with(rig.bench.runner.as_ref(), |c, held| {
        c.start(held.maintenance())
    });
    assert_eq!(
        got,
        Err(
            "AIO is not in a confirmed stopped state (state: idle); start was not requested."
                .to_owned()
        )
    );
    assert!(
        !rig.bench
            .runner
            .calls()
            .iter()
            .any(|c| c.display() == START)
    );

    let before = Arc::new(RoutedRunner::new());
    idle_routes(&before);
    answer(
        &before,
        PS_ALL,
        0,
        &crate::testing::ps_json(
            "nextcloud-aio-mastercontainer running\nnextcloud-aio-nextcloud exited\n",
        ),
    );
    answer(&before, PS, 0, "nextcloud-aio-mastercontainer\n");
    answer(&before, START, 0, "started\n");
    let after = Arc::new(RoutedRunner::new());
    idle_routes(&after);
    let runner = Phased {
        before,
        after,
        trigger: START,
        switched: AtomicBool::new(false),
    };
    let got = rig.with(&runner, |c, held| c.start(held.maintenance()));
    assert_eq!(
        got.as_deref(),
        Ok("AIO Nextcloud is running, Apache is healthy, and maintenance has ended.")
    );
}

#[test]
fn held_needs_the_aio_borg_lock() {
    let rig = Rig::new();
    let other_dir = rig.bench.paths.lock_dir();
    let locks = Locks::open(other_dir).unwrap();
    let other = locks
        .repository("manual-borg", crate::lock::Mode::Exclusive)
        .unwrap()
        .unwrap();
    assert!(Held::new(&rig.maintenance, &other).is_err());
}

// --- waiting for AIO's own continuation (gaps found by the mutation run) ---

/// Answers each look at the lock file in turn (the last one for ever):
/// `Some(true)` present, `Some(false)` absent, `None` uninspectable.
struct Looks {
    answers: Vec<Option<bool>>,
    seen: std::sync::atomic::AtomicUsize,
}

impl Runner for Looks {
    fn run(&self, command: &crate::exec::Command) -> crate::error::Result<Output> {
        if command.display() != RUNNING {
            return Ok(Output::exited(1, "", ""));
        }
        let i = self.seen.fetch_add(1, Ordering::SeqCst);
        let answer = self.answers[i.min(self.answers.len() - 1)];
        Ok(match answer {
            Some(true) => Output::exited(0, "present\n", ""),
            Some(false) => Output::exited(0, "absent\n", ""),
            None => Output::exited(1, "", ""),
        })
    }
}

/// Waits with the given answers and clock; returns the result and the number
/// of looks at the lock file.
fn wait_with(
    answers: &[Option<bool>],
    clock: impl Fn(i64) -> i64,
    limit: u64,
    unknown_limit: u64,
) -> (std::result::Result<(), String>, usize) {
    let rig = Rig::new();
    let runner = Looks {
        answers: answers.to_vec(),
        seen: std::sync::atomic::AtomicUsize::new(0),
    };
    let env = Env {
        paths: &rig.bench.paths,
        runner: &runner,
        logger: &rig.bench.logger,
        notify: &rig.bench.notify,
        history: Some(&rig.bench.history),
        facts: &rig.facts,
        now: NOW,
        zone: TimeZone::get("Europe/Berlin").unwrap(),
        nightly_run_id: None,
    };
    let reads = AtomicI64::new(0);
    let clock = || clock(reads.fetch_add(1, Ordering::SeqCst));
    let sleep = |_: Duration| {};
    let mut control = Control::new(&env, "host", &sleep, &clock);
    control.poll = Duration::from_secs(30);
    control.unknown_limit = Duration::from_secs(unknown_limit);
    let result = control.wait_for_continuation(NOW, Duration::from_secs(limit));
    (result, runner.seen.load(Ordering::SeqCst))
}

#[test]
fn the_wait_ends_by_the_summed_time_and_not_by_the_number_of_looks() {
    // Every read of the clock is ten seconds later: the limit of 100 s is
    // reached after a handful of looks, not after a hundred.
    let (result, looks) = wait_with(&[Some(true)], |n| NOW + 10 * n, 100, 600);
    assert_eq!(
        result.unwrap_err(),
        "AIO's own continuation of the daily backup did not finish within 100s."
    );
    assert_eq!(looks, 5);
}

#[test]
fn a_clock_that_jumps_back_counts_as_one_poll_interval() {
    // Forward for five reads, then back by one second with every read: each
    // backward step counts as the poll interval (30 s), so 100 s are reached.
    let clock = |n: i64| {
        if n < 6 {
            NOW + 10 * n
        } else {
            NOW + 50 - (n - 5)
        }
    };
    let (result, looks) = wait_with(&[Some(true)], clock, 100, 600);
    assert!(result.unwrap_err().ends_with("within 100s."));
    assert_eq!(looks, 5);
}

#[test]
fn a_backup_seen_running_and_then_gone_is_finished_at_once() {
    let (result, looks) = wait_with(&[Some(true), Some(false)], |n| NOW + 10 * n, 7200, 600);
    // Not the timeout, not the unknown state: the Borg result is verified.
    let reason = result.unwrap_err();
    assert!(!reason.contains("did not finish within"), "{reason}");
    assert!(!reason.contains("could not be inspected"), "{reason}");
    assert_eq!(looks, 2);
}

#[test]
fn a_lock_file_that_stays_uninspectable_ends_the_wait_after_the_unknown_limit() {
    // Two good looks, then nothing readable: the unknown time counts from
    // the first unreadable look, not from the start.
    let (result, looks) = wait_with(&[Some(true), Some(true), None], |n| NOW + 10 * n, 7200, 60);
    assert_eq!(
        result.unwrap_err(),
        "The AIO lock file could not be inspected for 60s while AIO resumed the daily backup."
    );
    assert_eq!(looks, 6);
}

#[test]
fn the_statistics_of_all_aio_archives_are_added_up() {
    let block = "Duration: 1 minutes 2.00 seconds\n\
                       Original size      Compressed size    Deduplicated size\n\
This archive:               24.31 GB             11.20 GB            512.00 MB\n\
All archives:                1.00 TB              1.00 TB            900.00 GB\n";
    let log = format!(
        "{block}{block}Backup finished successfully on 17.12.2026 - 04:00:00 (01 hours 02 minutes 03 seconds).\n"
    );
    assert_eq!(
        super::ArchiveStats::parse(&log),
        Some(super::ArchiveStats {
            original: 48_620_000_000,
            new: 1_024_000_000,
            seconds: 3723,
            archives: 2,
        })
    );
    assert_eq!(super::ArchiveStats::parse("no statistics"), None);
    assert_eq!(
        super::ArchiveStats::parse("This archive: 1 XB 1 GB 1 GB"),
        None
    );
}

#[test]
fn the_containers_are_updated_only_after_a_confirmed_backup() {
    // 2026-12-20: AIO's script updated ten containers although its backup had
    // failed (no borg.config): the first call is a backup only (V-170).
    let backup_only = "docker exec --env DAILY_BACKUP=1 --env SEND_SUCCESS_NOTIFICATIONS=0 nextcloud-aio-mastercontainer /daily-backup.sh";
    let rig = Rig::new();
    healthy(&rig.bench.runner);
    disk(&rig.bench, 40);
    answer(
        &rig.bench.runner,
        backup_only,
        0,
        "Daily backup script has started\nDid not find borg.config\n",
    );
    let got = rig.with(rig.bench.runner.as_ref(), |c, held| c.daily_backup(held));
    assert!(got.is_err(), "{got:?}");
    let calls: Vec<String> = rig
        .bench
        .runner
        .calls()
        .iter()
        .map(crate::exec::Command::display)
        .collect();
    assert!(calls.iter().any(|c| c == backup_only), "{calls:?}");
    assert!(
        !calls.iter().any(|c| c.contains("AUTOMATIC_UPDATES")),
        "{calls:?}"
    );
}

#[test]
fn the_borg_containers_own_words_reach_the_failure() {
    // V-168: "Did not find borg.config…" is what the operator has to read.
    let rig = Rig::new();
    healthy(&rig.bench.runner);
    disk(&rig.bench, 40);
    answer(&rig.bench.runner, BORG, 0, "false 1 2026-12-20T02:33:02Z\n");
    answer(
        &rig.bench.runner,
        &format!("docker logs --since {NOW} --tail all nextcloud-aio-borgbackup"),
        0,
        "Performing backup...\nDid not find borg.config file in the mastercontainer volume.\nCannot create a backup as this is wrong.\n/nextcloud_aio_volumes/x\n",
    );
    let got = rig.with(rig.bench.runner.as_ref(), |c, _| c.verify_borg_result(NOW));
    let message = got.unwrap_err();
    assert!(
        message.contains("The Borg container said: Performing backup... Did not find borg.config file in the mastercontainer volume. Cannot create a backup as this is wrong."),
        "{message}"
    );
    assert!(!message.contains("nextcloud_aio_volumes"), "{message}");
}

/// Answers from the first runner; each trigger command moves to the next.
struct Staged {
    stages: Vec<Arc<RoutedRunner>>,
    triggers: Vec<&'static str>,
    at: std::sync::atomic::AtomicUsize,
}

impl Runner for Staged {
    fn run(&self, command: &crate::exec::Command) -> crate::error::Result<Output> {
        let at = self.at.load(Ordering::SeqCst);
        let out = self.stages[at].run(command);
        if self
            .triggers
            .get(at)
            .is_some_and(|t| command.display() == *t)
        {
            self.at.store(at + 1, Ordering::SeqCst);
        }
        out
    }
}

#[test]
fn a_backup_only_call_that_leaves_aio_stopped_is_followed_by_a_start() {
    // 2026-12-20: the first call of V-170 (no AUTOMATIC_UPDATES) ended the
    // backup, confirmed by Borg, with every container stopped. Nothing
    // started them again and Nextcloud stayed down for hours (V-176). The
    // output is the real excerpt of the incident.
    let backup_only = "docker exec --env DAILY_BACKUP=1 --env SEND_SUCCESS_NOTIFICATIONS=0 nextcloud-aio-mastercontainer /daily-backup.sh";
    let output = "Waiting for backup container to stop\nWaiting for backup container to stop\nDaily backup script has finished\nConnection to nextcloud-aio-apache (172.18.0.13) 11000 port [tcp/*] succeeded!\n";
    let rig = Rig::new();
    let running = Arc::new(RoutedRunner::new());
    healthy(&running);
    disk(&rig.bench, 40);
    answer(&running, backup_only, 0, output);
    let stopped = Arc::new(RoutedRunner::new());
    healthy(&stopped);
    answer(
        &stopped,
        PS_ALL,
        0,
        &crate::testing::ps_json(
            "nextcloud-aio-mastercontainer running\nnextcloud-aio-apache exited\nnextcloud-aio-nextcloud exited\nnextcloud-aio-borgbackup exited\n",
        ),
    );
    answer(&stopped, PS, 0, "nextcloud-aio-mastercontainer\n");
    answer(
        &stopped,
        START,
        0,
        "Daily backup script has started\nStopping containers...\nStarting containers without updating them...\nDaily backup script has finished\n",
    );
    let again = Arc::new(RoutedRunner::new());
    healthy(&again);
    let runner = Staged {
        stages: vec![running, stopped, again],
        triggers: vec![backup_only, START],
        at: std::sync::atomic::AtomicUsize::new(0),
    };
    // `disk` was routed on the bench runner; the staged ones need it too.
    for stage in &runner.stages {
        let mount = rig.bench.paths.backup_mount();
        answer(
            stage,
            &format!("df -P -- {}", mount.display()),
            0,
            "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/x 100 40 60 40% /m\n",
        );
    }
    let got = rig.with(&runner, |c, held| c.backup_phase(false, held));
    assert!(got.is_ok(), "{got:?}");
    let calls: Vec<String> = runner
        .stages
        .iter()
        .flat_map(|s| s.calls())
        .map(|c| c.display())
        .collect();
    assert_eq!(calls.iter().filter(|c| *c == START).count(), 1, "{calls:?}");
    assert!(rig.bench.paths.aio_success_file().exists());
}

#[test]
fn a_failed_backup_does_not_leave_aio_stopped() {
    // 2026-12-20: the AIO step failed with every container stopped and the
    // night went on without starting them (V-176).
    let rig = Rig::new();
    let stopped = Arc::new(RoutedRunner::new());
    healthy(&stopped);
    answer(
        &stopped,
        PS_ALL,
        0,
        &crate::testing::ps_json(
            "nextcloud-aio-mastercontainer running\nnextcloud-aio-nextcloud exited\n",
        ),
    );
    answer(&stopped, PS, 0, "nextcloud-aio-mastercontainer\n");
    answer(
        &stopped,
        START,
        0,
        "Starting containers without updating them...\n",
    );
    let after = Arc::new(RoutedRunner::new());
    healthy(&after);
    let runner = Staged {
        stages: vec![stopped, after],
        triggers: vec![START],
        at: std::sync::atomic::AtomicUsize::new(0),
    };
    let got = rig.with(&runner, |c, held| c.start_after_failed_backup(held));
    assert_eq!(
        got.as_deref(),
        Some("AIO was started again without updates.")
    );

    // a running AIO is left alone
    let rig = Rig::new();
    healthy(&rig.bench.runner);
    let got = rig.with(rig.bench.runner.as_ref(), |c, held| {
        c.start_after_failed_backup(held)
    });
    assert_eq!(got, None);
    assert!(
        !rig.bench
            .runner
            .calls()
            .iter()
            .any(|c| c.display() == START)
    );
}

const AIO_IMAGES: &str =
    "docker ps --no-trunc --filter name=nextcloud-aio- --format {{.Names}} {{.Image}} {{.ImageID}}";

fn aio_images(runner: &RoutedRunner, newest: &str) {
    answer(
        runner,
        AIO_IMAGES,
        0,
        "nextcloud-aio-mastercontainer ghcr.io/nextcloud-releases/all-in-one:latest sha256:m\nnextcloud-aio-apache ghcr.io/nextcloud-releases/aio-apache:latest sha256:a1\nnextcloud-aio-nextcloud ghcr.io/nextcloud-releases/aio-nextcloud:latest sha256:n1\n",
    );
    for (image, id) in [("aio-apache", "sha256:a1"), ("aio-nextcloud", newest)] {
        let full = format!("ghcr.io/nextcloud-releases/{image}:latest");
        answer(runner, &format!("docker pull --quiet {full}"), 0, id);
        answer(
            runner,
            &format!("docker image inspect --format {{{{.Id}}}} {full}"),
            0,
            &format!("{id}\n"),
        );
    }
}

#[test]
fn the_update_call_is_skipped_when_no_aio_image_is_newer() {
    // V-181: no second stop and start of Nextcloud without a reason.
    let rig = Rig::new();
    aio_images(&rig.bench.runner, "sha256:n1");
    let got = rig.with(rig.bench.runner.as_ref(), |c, _| c.updates_pending());
    assert!(!got);
}

#[test]
fn the_update_call_runs_when_an_image_is_newer_or_nothing_is_clear() {
    let rig = Rig::new();
    aio_images(&rig.bench.runner, "sha256:n2");
    assert!(rig.with(rig.bench.runner.as_ref(), |c, _| c.updates_pending()));
    // Nothing routed: the listing fails, the old behaviour stays.
    let rig = Rig::new();
    assert!(rig.with(rig.bench.runner.as_ref(), |c, _| c.updates_pending()));
}
