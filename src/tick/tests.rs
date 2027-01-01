//! Tests of the tick with a double for starting programs.

use super::once::Once;
use super::*;
use crate::log::memory::Buffer;
use crate::log::{RunId, Verbosity};
use crate::redact::Redactor;
use crate::testing::Bench;
use std::sync::Mutex;

type Call = (PathBuf, Vec<(String, String)>, Vec<String>, bool);

#[derive(Default)]
struct FakeSpawner {
    calls: Mutex<Vec<Call>>,
    fail: bool,
}

impl Spawner for FakeSpawner {
    fn spawn(
        &self,
        program: &Path,
        env: &[(&str, &str)],
        args: &[&str],
        inherit: Option<OwnedFd>,
    ) -> bool {
        self.calls.lock().unwrap().push((
            program.to_path_buf(),
            env.iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            args.iter().map(|a| (*a).to_owned()).collect(),
            inherit.is_some(),
        ));
        !self.fail
    }
}

struct Rig {
    bench: Bench,
    locks: Locks,
    spawner: FakeSpawner,
    exe: PathBuf,
    logger: Logger,
    log: Buffer,
}

fn at(text: &str) -> i64 {
    text.parse::<Timestamp>().unwrap().as_second()
}

fn rig() -> Rig {
    let bench = Bench::new();
    let exe = bench.write("bin/axiom", "#!/bin/sh\n");
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
    let locks = Locks::open(bench.paths.lock_dir()).unwrap();
    // A young machine: no heartbeat is expected yet.
    bench.write("proc/uptime", "100.00 100.00\n");
    // Without a role nothing is scheduled (V-100); this rig is both.
    bench.write(
        "etc/axiom/config.toml",
        "ROLES = [\"service-node\", \"storage-node\"]\n",
    );
    // A job of every five minutes.
    bench.write("opt/scripts/probe.sh", "# axiom: time=every 5m\n");
    // The boot is known already; the boot-recovery tests remove the marker.
    bench.write("run/axiom/tick-boot", "1\n");
    let log = Buffer::default();
    let logger = Logger::new(
        RunId::from_string("tick-1".to_owned()),
        Redactor::new(),
        Verbosity::default(),
        Some(Box::new(log.clone())),
        Box::new(Buffer::default()),
        Box::new(|| "2026-12-10T03:00:00+01:00[Europe/Berlin]".parse().unwrap()),
    );
    Rig {
        bench,
        locks,
        spawner: FakeSpawner::default(),
        exe,
        logger,
        log,
    }
}

impl Rig {
    fn tick(&self, now: &str) -> Tick<'_> {
        Tick {
            paths: &self.bench.paths,
            logger: &self.logger,
            locks: &self.locks,
            spawner: &self.spawner,
            exe: Some(self.exe.clone()),
            zone: TimeZone::UTC,
            now: at(now),
            owner: fsutil::OwnerCheck::Ignore,
        }
    }

    fn run(&self, now: &str, mode: Mode) -> Result<()> {
        self.tick(now).run(mode, &|| 3)
    }

    fn state(&self) -> State {
        State::read(&State::file(&self.bench.paths))
    }

    fn calls(&self) -> Vec<Call> {
        self.spawner.calls.lock().unwrap().clone()
    }

    fn log(&self) -> String {
        self.log.text()
    }
}

fn state_with(lines: &[&str]) -> String {
    let mut text = String::from("format=1\n");
    for line in lines {
        text.push_str(line);
        text.push('\n');
    }
    text
}

const STATE_DIR: &str = "var/lib/axiom/schedule-state";

#[test]
fn a_job_seen_for_the_first_time_only_remembers_its_slot() {
    let rig = rig();
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    assert!(rig.calls().is_empty());
    let nightly = rig.state().job("nightly");
    assert_eq!(nightly.slot.as_deref(), Some("2026-12-10T03:00"));
    assert_eq!(nightly.result, "new");
    assert_eq!(nightly.start, None);
}

#[test]
fn a_due_job_is_started_with_its_lock_and_the_slot_is_recorded() {
    let rig = rig();
    rig.bench.write(
        STATE_DIR,
        &state_with(&["nightly|2026-12-09T03:00|1796785200|started|"]),
    );
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    let calls: Vec<_> = rig
        .calls()
        .into_iter()
        .filter(|c| c.1[0].1 == "nightly")
        .collect();
    assert_eq!(calls.len(), 1);
    let (program, env, args, inherited) = &calls[0];
    assert_eq!(program, &rig.exe);
    assert_eq!(
        env,
        &[
            ("AXIOM_TICK_JOB".to_owned(), "nightly".to_owned()),
            ("AXIOM_TICK_NEW_SLOT".to_owned(), "1".to_owned())
        ]
    );
    assert_eq!(args, &["nightly"]);
    assert!(inherited, "the child gets the job lock");
    let nightly = rig.state().job("nightly");
    assert_eq!(nightly.slot.as_deref(), Some("2026-12-10T03:00"));
    assert_eq!(nightly.result, "started");
    assert_eq!(nightly.start, Some(at("2026-12-10T03:00:30Z")));
    assert!(
        rig.log()
            .contains("INFO  [tick-1] Started nightly (slot 2026-12-10T03:00, 30s late)."),
        "{}",
        rig.log()
    );
    // the second tick of the same minute does nothing more
    rig.run("2026-12-10T03:00:50Z", Mode::Run).unwrap();
    assert_eq!(
        rig.calls().iter().filter(|c| c.1[0].1 == "nightly").count(),
        1
    );
}

#[test]
fn every_jobs_start_quietly_and_commands_with_two_words_are_split() {
    let rig = rig();
    rig.bench.write(
        STATE_DIR,
        &state_with(&["recovery-check|2026-12-10T02:53|1796871180|started|"]),
    );
    rig.run("2026-12-10T03:03:10Z", Mode::Run).unwrap();
    let calls = rig.calls();
    let recovery = calls
        .iter()
        .find(|c| c.1[0].1 == "recovery-check")
        .expect("started");
    assert_eq!(recovery.2, ["boot", "recover"]);
    assert!(
        !rig.log().contains("Started recovery-check"),
        "{}",
        rig.log()
    );
}

#[test]
fn a_slot_past_the_catch_up_window_is_recorded_as_missed() {
    let rig = rig();
    rig.bench.write(
        STATE_DIR,
        &state_with(&["nightly|2026-12-09T03:00|1796785200|started|"]),
    );
    rig.run("2026-12-10T05:30:00Z", Mode::Run).unwrap();
    assert!(rig.calls().iter().all(|c| c.1[0].1 != "nightly"));
    assert_eq!(rig.state().job("nightly").result, "missed");
    assert!(
        rig.log().contains(
            "WARN  [tick-1] Scheduled job nightly missed its slot 2026-12-10T03:00 (9000s late, catch-up window 7200s)."
        ),
        "{}",
        rig.log()
    );
}

#[test]
fn a_paused_job_is_not_started() {
    let rig = rig();
    rig.bench.write(
        STATE_DIR,
        &state_with(&["nightly|2026-12-09T03:00|1796785200|started|1796900000"]),
    );
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    assert!(rig.calls().iter().all(|c| c.1[0].1 != "nightly"));
    let nightly = rig.state().job("nightly");
    assert_eq!(nightly.result, "paused");
    assert_eq!(nightly.paused, Some(1_796_900_000));
}

#[test]
fn a_job_that_still_runs_skips_the_slot() {
    let rig = rig();
    rig.bench.write(
        STATE_DIR,
        &state_with(&["nightly|2026-12-09T03:00|1796785200|started|"]),
    );
    let _held = rig
        .locks
        .acquire("job-nightly", LockMode::Exclusive, Duration::ZERO)
        .unwrap()
        .unwrap();
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    assert!(rig.calls().iter().all(|c| c.1[0].1 != "nightly"));
    assert_eq!(rig.state().job("nightly").result, "skipped-running");
    assert!(
        rig.log()
            .contains("Scheduled job nightly is still running; slot 2026-12-10T03:00 skipped.")
    );
}

#[test]
fn a_failed_start_is_recorded_and_logged() {
    let mut rig = rig();
    rig.spawner.fail = true;
    rig.bench.write(
        STATE_DIR,
        &state_with(&["nightly|2026-12-09T03:00|1796785200|started|"]),
    );
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    assert_eq!(rig.state().job("nightly").result, "start-failed");
    assert!(rig.log().contains(
        "ERROR [tick-1] Could not start nightly (slot 2026-12-10T03:00): job lock or fork failed."
    ));
}

#[test]
fn without_an_executable_nothing_can_start() {
    let rig = rig();
    rig.bench.write(
        STATE_DIR,
        &state_with(&["nightly|2026-12-09T03:00|1796785200|started|"]),
    );
    let tick = Tick {
        exe: None,
        ..rig.tick("2026-12-10T03:00:30Z")
    };
    tick.run(Mode::Run, &|| 1).unwrap();
    assert_eq!(rig.state().job("nightly").result, "start-failed");
    assert!(rig.calls().is_empty());
}

#[test]
fn a_dry_run_starts_nothing_writes_nothing_and_judges_by_the_real_record() {
    let rig = rig();
    let lines = state_with(&["nightly|2026-12-09T03:00|1796785200|started|"]);
    rig.bench.write(STATE_DIR, &lines);
    // An old record of an earlier dry run is not looked at (V-720).
    rig.bench.write(
        "var/lib/axiom/schedule-state.dry-run",
        &state_with(&["nightly|2026-12-01T03:00|1796000000|would-start|"]),
    );
    rig.run("2026-12-10T03:00:30Z", Mode::DryRun).unwrap();
    assert!(rig.calls().is_empty());
    let real = rig.state();
    assert_eq!(
        real.job("nightly").slot.as_deref(),
        Some("2026-12-09T03:00")
    );
    assert!(!rig.log().contains("missed its slot"), "{}", rig.log());
    assert!(
        rig.log()
            .contains("Dry run: would start nightly (slot 2026-12-10T03:00, 30s late).")
    );
    // V-749: the record of the tick stays that of the real one.
    assert!(!rig.bench.dir.path().join("run/axiom/tick-status").exists());
}

#[test]
fn a_start_in_the_future_stops_the_job_and_sets_the_state_word() {
    let rig = rig();
    rig.bench.write(
        STATE_DIR,
        &state_with(&["nightly|2026-12-09T03:00|1796900000|started|"]),
    );
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    assert!(rig.calls().iter().all(|c| c.1[0].1 != "nightly"));
    assert!(
        rig.bench
            .read("run/axiom/tick-status")
            .contains("state=clock-backwards")
    );
    assert!(
        rig.log()
            .contains("Tick state: clock-backwards (was none).")
    );
}

#[test]
fn a_record_far_in_the_future_starts_counting_anew() {
    let rig = rig();
    rig.bench.write(
        STATE_DIR,
        &state_with(&["nightly|2031-01-01T03:00|1925000000|started|"]),
    );
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    let nightly = rig.state().job("nightly");
    assert_eq!(nightly.slot.as_deref(), Some("2026-12-10T03:00"));
    assert_eq!(
        (nightly.result.as_str(), nightly.start),
        ("clock-reset", None)
    );
    assert!(rig.log().contains("Scheduled job nightly: its record (slot 2031-01-01T03:00) lies more than a day in the future; the clock was wrong, counting starts anew."));
}

#[test]
fn an_invalid_schedule_file_means_all_defaults_and_is_reported_once() {
    let rig = rig();
    rig.bench
        .write("etc/axiom/schedule.conf", "nightly = 25:00\n");
    rig.bench.write(
        STATE_DIR,
        &state_with(&["nightly|2026-12-09T03:00|1796785200|started|"]),
    );
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    assert!(
        rig.calls().iter().any(|c| c.1[0].1 == "nightly"),
        "defaults apply"
    );
    assert!(
        rig.bench
            .read("run/axiom/tick-status")
            .contains("state=config-invalid")
    );
    let errors = |log: &str| log.matches("schedule.conf is invalid (line 1: ").count();
    assert_eq!(errors(&rig.log()), 1, "{}", rig.log());
    rig.run("2026-12-10T03:01:30Z", Mode::Run).unwrap();
    assert_eq!(errors(&rig.log()), 1, "not again");
}

#[test]
fn the_configuration_file_is_read_line_by_line() {
    let config = Config::parse(
        "# comment\nNightly = 02:30   catchup 1d  # trailing\nrecovery-check = every 10m\nborg-check = OFF\n",
    )
    .unwrap();
    let nightly = config.job("nightly");
    assert_eq!(
        (nightly.expr_text.as_str(), nightly.catchup_text.as_str()),
        ("02:30", "1d")
    );
    assert_eq!(config.job("recovery-check").expr_text, "every 10m");
    assert_eq!(config.job("borg-check").expr, schedule::Expr::Off);
    for (text, error) in [
        (
            "nightly 03:00\n",
            "line 1: expected '<job> = <schedule>' with a job of: nightly, recovery-check, borg-check, web, web-space, storage-pull, storage-scrub, storage-defrag, storage-tidy, storage-balance, btrfs-rejoin, storage-apt",
        ),
        (
            "nightly = 03:00\n\nnightly = 04:00\n",
            "line 3: nightly appears twice",
        ),
        (
            "nightly = 03:00 catchup soon\n",
            "line 1: catchup must be 0, <N>h, <N>d or any",
        ),
    ] {
        assert_eq!(Config::parse(text).unwrap_err(), error, "{text}");
    }
    let bad = Config::parse("nightly = noon\n").unwrap_err();
    assert!(
        bad.starts_with("line 1: ") && bad.contains("; forms: 03:00 | sun 06:00"),
        "{bad}"
    );
    assert_eq!(
        config.render(),
        "# AXIOM schedule, written by 'axiom schedule'. Jobs not listed use their defaults.\nnightly = 02:30 catchup 1d\nrecovery-check = every 10m\nborg-check = off\n"
    );
}

#[test]
fn a_linked_configuration_counts_as_invalid() {
    let rig = rig();
    rig.bench.write("elsewhere.conf", "nightly = 02:00\n");
    fs::create_dir_all(rig.bench.dir.path().join("etc/axiom")).unwrap();
    std::os::unix::fs::symlink(
        rig.bench.dir.path().join("elsewhere.conf"),
        rig.bench.dir.path().join("etc/axiom/schedule.conf"),
    )
    .unwrap();
    let config = Config::load(&rig.bench.paths);
    assert!(
        config
            .error
            .as_deref()
            .unwrap()
            .ends_with("is not a readable regular file")
    );
    assert_eq!(config.job("nightly").expr_text, "03:00");
}

#[test]
fn the_state_file_round_trips_and_skips_what_does_not_fit() {
    let rig = rig();
    let file = rig.bench.write(
        STATE_DIR,
        "format=1\nnightly|2026-12-09T03:00|1796785200|started|\nNot_a_job|2026-12-09T03:00|1|x|\nprobe|not-a-slot|1|x|\nPrevious|||missed|1796900000\nborg-check||12345678901234|reset|\n",
    );
    let state = State::read(&file);
    assert_eq!(state.job("probe"), JobState::default());
    let probe = state.job("probe");
    assert_eq!(probe, JobState::default());
    assert_eq!(
        state.job("borg-check").start,
        None,
        "13 digits are too many"
    );
    let mut state = state;
    state.set(
        "borg-check",
        JobState {
            result: "reset".into(),
            paused: Some(5),
            ..JobState::default()
        },
    );
    state.write(&file).unwrap();
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "format=1\nnightly|2026-12-09T03:00|1796785200|started|||\nborg-check|||reset|5||\n"
    );
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn a_deferred_job_is_started_again_every_minute_for_half_an_hour() {
    let rig = rig();
    rig.bench.write(
        STATE_DIR,
        &state_with(&["probe|2026-12-10T03:00|1796871600|started|"]),
    );
    rig.bench.write(
        "var/lib/axiom/defer-probe",
        &format!("{}\n", at("2026-12-10T03:00:05Z")),
    );
    rig.run("2026-12-10T03:01:10Z", Mode::Run).unwrap();
    let calls: Vec<_> = rig
        .calls()
        .into_iter()
        .filter(|c| c.1[0].1 == "probe")
        .collect();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1.len(), 1, "a retry is not a new slot");
    let probe = rig.state().job("probe");
    assert_eq!(probe.result, "retried");
    assert_eq!(probe.start, Some(at("2026-12-10T03:01:10Z")));
}

#[test]
fn a_future_deferral_is_cleared_and_a_paused_or_running_job_waits() {
    let rig = rig();
    rig.bench.write(
        STATE_DIR,
        &state_with(&["probe|2026-12-10T03:00|1796871600|started|"]),
    );
    rig.bench.write(
        "var/lib/axiom/defer-probe",
        &format!("{}\n", at("2026-12-10T04:00:00Z")),
    );
    rig.run("2026-12-10T03:01:10Z", Mode::Run).unwrap();
    assert_eq!(rig.bench.read("var/lib/axiom/defer-probe"), "");
    assert!(rig.calls().iter().all(|c| c.1[0].1 != "probe"));

    rig.bench.write(
        "var/lib/axiom/defer-probe",
        &format!("{}\n", at("2026-12-10T03:01:00Z")),
    );
    let _held = rig
        .locks
        .acquire("job-probe", LockMode::Exclusive, Duration::ZERO)
        .unwrap()
        .unwrap();
    rig.run("2026-12-10T03:01:30Z", Mode::Run).unwrap();
    assert!(rig.calls().iter().all(|c| c.1[0].1 != "probe"));
    assert!(
        !rig.bench.read("var/lib/axiom/defer-probe").is_empty(),
        "kept for later"
    );
}

#[test]
fn a_deferred_job_is_started_again_however_long_it_has_waited() {
    let rig = rig();
    rig.bench.write(
        STATE_DIR,
        &state_with(&["probe|2026-12-10T03:00|1796871600|started|"]),
    );
    // Deferred ten hours ago (a long backup): still retried.
    rig.bench.write(
        "var/lib/axiom/defer-probe",
        &format!("{}\n", at("2026-12-09T17:00:00Z")),
    );
    rig.run("2026-12-10T03:01:10Z", Mode::Run).unwrap();
    assert!(rig.calls().iter().any(|c| c.1[0].1 == "probe"));
}

#[test]
fn a_retry_that_cannot_start_is_logged() {
    let mut rig = rig();
    rig.spawner.fail = true;
    rig.bench.write(
        STATE_DIR,
        &state_with(&["probe|2026-12-10T03:00|1796871600|started|"]),
    );
    rig.bench.write(
        "var/lib/axiom/defer-probe",
        &format!("{}\n", at("2026-12-10T03:00:05Z")),
    );
    rig.run("2026-12-10T03:01:10Z", Mode::Run).unwrap();
    assert_eq!(rig.state().job("probe").result, "start-failed");
    assert!(
        rig.log()
            .contains("Could not start probe again after its deferral: job lock or fork failed.")
    );
}

#[test]
fn the_monitor_is_started_once_when_its_heartbeat_is_old() {
    let rig = rig();
    rig.bench.write(
        "run/axiom/monitor-heartbeat",
        &format!("started={}\n", at("2026-12-10T02:00:00Z")),
    );
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    let monitor: Vec<_> = rig
        .calls()
        .into_iter()
        .filter(|c| c.2 == ["monitor", "run"])
        .collect();
    assert_eq!(monitor.len(), 1);
    assert_eq!(
        monitor[0].1,
        [("AXIOM_MONITOR_STARTED_BY".to_owned(), "tick".to_owned())]
    );
    assert!(!monitor[0].3, "no lock for the monitor");
    assert!(
        rig.log()
            .contains("WARN  [tick-1] The monitor did not run for 1800s; the tick started it.")
    );
    rig.run("2026-12-10T03:01:30Z", Mode::Run).unwrap();
    assert_eq!(
        rig.calls()
            .iter()
            .filter(|c| c.2 == ["monitor", "run"])
            .count(),
        1,
        "once per half hour"
    );
    rig.run("2026-12-10T03:31:00Z", Mode::Run).unwrap();
    assert_eq!(
        rig.calls()
            .iter()
            .filter(|c| c.2 == ["monitor", "run"])
            .count(),
        2
    );
}

#[test]
fn a_missing_heartbeat_matters_only_after_the_first_half_hour_of_uptime() {
    let rig = rig();
    rig.bench.write("proc/uptime", "600.12 1000.00\n");
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    assert!(rig.calls().iter().all(|c| c.2 != ["monitor", "run"]));
    rig.bench.write("proc/uptime", "90000.12 1000.00\n");
    rig.run("2026-12-10T03:01:30Z", Mode::Run).unwrap();
    assert_eq!(
        rig.calls()
            .iter()
            .filter(|c| c.2 == ["monitor", "run"])
            .count(),
        1
    );
    assert_eq!(
        rig.bench.read("run/axiom/tick-heal"),
        format!("{}\n", at("2026-12-10T03:01:30Z"))
    );
}

#[test]
fn a_storage_node_has_a_monitor_too_and_a_machine_without_a_role_has_none() {
    let rig = rig();
    rig.bench
        .write("etc/axiom/config.toml", "ROLES = [\"storage-node\"]\n");
    rig.bench.write("proc/uptime", "90000.12 1000.00\n");
    rig.run("2026-12-10T03:01:30Z", Mode::Run).unwrap();
    assert!(rig.calls().iter().any(|c| c.2 == ["monitor", "run"]));
    let rig = self::rig();
    rig.bench.write("etc/axiom/config.toml", "");
    rig.bench.write("proc/uptime", "90000.12 1000.00\n");
    rig.run("2026-12-10T03:01:30Z", Mode::Run).unwrap();
    assert!(rig.calls().iter().all(|c| c.2 != ["monitor", "run"]));
}

#[test]
fn a_fresh_heartbeat_needs_no_help() {
    let rig = rig();
    rig.bench.write(
        "run/axiom/monitor-heartbeat",
        &format!("started={}\n", at("2026-12-10T03:00:00Z")),
    );
    rig.run("2026-12-10T03:20:00Z", Mode::Run).unwrap();
    assert!(rig.calls().iter().all(|c| c.2 != ["monitor", "run"]));
}

#[test]
fn a_busy_tick_leaves_a_note_and_does_nothing() {
    let rig = rig();
    let _held = rig
        .locks
        .acquire("tick", LockMode::Exclusive, Duration::ZERO)
        .unwrap()
        .unwrap();
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    assert_eq!(
        rig.bench.read("run/axiom/tick-busy"),
        format!("{}\n", at("2026-12-10T03:00:30Z"))
    );
    assert_eq!(rig.bench.read("run/axiom/tick-status"), "");
}

#[test]
fn the_status_file_has_the_documented_lines() {
    let rig = rig();
    rig.bench.write("run/axiom/tick-busy", "1\n2\n");
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    assert_eq!(
        rig.bench.read("run/axiom/tick-status"),
        format!(
            "format=1\nlast_tick={}\nstate=ok\nmode=run\nbusy_ticks=2\nduration_ms=3\nlast_overrun=\nslow=\noverrun=\n",
            at("2026-12-10T03:00:30Z")
        )
    );
    assert!(rig.log().contains("Tick state: ok (was none)."));
    rig.run("2026-12-10T03:01:30Z", Mode::Run).unwrap();
    assert_eq!(
        rig.log().matches("Tick state").count(),
        1,
        "only changes are logged"
    );
}

#[test]
fn one_slow_tick_is_logged_and_no_overrun() {
    // Incident 2026-12-27: one tick of 27 s during a defrag alerted.
    let rig = rig();
    rig.tick("2026-12-10T03:00:30Z")
        .run(Mode::Run, &|| 27_339)
        .unwrap();
    let status = rig.bench.read("run/axiom/tick-status");
    assert!(status.contains("state=ok"), "{status}");
    assert!(
        rig.log()
            .contains("The tick took 27339 ms (busy: no other run).")
    );
}

#[test]
fn three_slow_ticks_within_an_hour_are_an_overrun() {
    let rig = rig();
    for time in ["03:00:30", "03:10:30", "03:20:30"] {
        rig.tick(&format!("2026-12-10T{time}Z"))
            .run(Mode::Run, &|| 21_000)
            .unwrap();
    }
    let status = rig.bench.read("run/axiom/tick-status");
    assert!(
        status.contains("state=overrun")
            && status.contains("overrun=a tick took 21 s (limit 20 s), 3 slow in the last hour"),
        "{status}"
    );
    rig.run("2026-12-10T04:21:00Z", Mode::Run).unwrap();
    assert!(rig.bench.read("run/axiom/tick-status").contains("state=ok"));
}

#[test]
fn a_hung_tick_is_an_overrun_for_an_hour() {
    let rig = rig();
    rig.tick("2026-12-10T03:00:30Z")
        .run(Mode::Run, &|| 61_000)
        .unwrap();
    rig.run("2026-12-10T03:30:00Z", Mode::Run).unwrap();
    assert!(
        rig.bench
            .read("run/axiom/tick-status")
            .contains("state=overrun")
    );
    rig.run("2026-12-10T04:01:00Z", Mode::Run).unwrap();
    assert!(rig.bench.read("run/axiom/tick-status").contains("state=ok"));
}

#[test]
fn an_unwritable_state_file_makes_the_tick_failed_but_still_reports() {
    let rig = rig();
    fs::create_dir_all(rig.bench.dir.path().join("var/lib/axiom")).unwrap();
    // a directory where the file should be makes the atomic replace fail
    fs::create_dir(rig.bench.dir.path().join(STATE_DIR)).unwrap();
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    assert!(
        rig.bench
            .read("run/axiom/tick-status")
            .contains("state=failed")
    );
    assert!(rig.log().contains("Cannot write "));
}

fn nightly_starts(rig: &Rig) -> usize {
    rig.calls().iter().filter(|c| c.1[0].1 == "nightly").count()
}

const BEFORE_THE_SLOT: &str = "nightly|2026-12-09T03:00|1796785200|started|";

#[test]
fn a_state_the_disk_does_not_take_is_held_and_starts_no_job_twice() {
    let rig = rig();
    rig.bench.write(STATE_DIR, &state_with(&[BEFORE_THE_SLOT]));
    // a directory where the temporary file should be: the write fails
    let block = rig
        .bench
        .paths
        .state_dir()
        .join(format!(".schedule-state.{}.tmp", std::process::id()));
    fs::create_dir(&block).unwrap();
    for time in ["03:00:30", "03:01:30", "03:02:30"] {
        rig.run(&format!("2026-12-10T{time}Z"), Mode::Run).unwrap();
    }
    assert_eq!(nightly_starts(&rig), 1);
    assert!(State::is_unsaved(&rig.bench.paths));
    assert_eq!(
        State::load(&rig.bench.paths).job("nightly").result,
        "started"
    );
    fs::remove_dir(&block).unwrap();
    rig.run("2026-12-10T03:03:30Z", Mode::Run).unwrap();
    assert!(!State::is_unsaved(&rig.bench.paths));
    assert_eq!(rig.state().job("nightly").result, "started");
    assert_eq!(nightly_starts(&rig), 1);
}

#[test]
fn a_state_that_cannot_be_read_is_an_error_and_not_empty() {
    // Reading this regular file at its start fails with an I/O error.
    assert!(State::try_read(Path::new("/proc/self/mem")).is_err());
    let rig = rig();
    let file = State::file(&rig.bench.paths);
    assert_eq!(State::try_read(&file).unwrap(), State::default(), "missing");
    rig.bench.write(STATE_DIR, BEFORE_THE_SLOT);
    fs::write(&file, b"nightly|2026-12-09T03:00|1|started|\n\xff\n").unwrap();
    assert_eq!(
        State::try_read(&file).unwrap().job("nightly").result,
        "started"
    );
    fs::write(&file, b"\0\0\0\0").unwrap();
    assert!(State::try_read(&file).is_err(), "garbled as a whole");
}

#[test]
fn a_tick_that_cannot_read_the_state_starts_nothing_and_keeps_the_file() {
    let rig = rig();
    let file = rig.bench.write(STATE_DIR, &state_with(&[BEFORE_THE_SLOT]));
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&file).is_ok() {
        return; // root reads it anyway
    }
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    rig.run("2026-12-10T03:01:30Z", Mode::Run).unwrap();
    assert!(rig.calls().is_empty());
    assert!(
        rig.bench
            .read("run/axiom/tick-status")
            .contains("state=failed")
    );
    assert_eq!(rig.log().matches("No job is started").count(), 1);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(rig.state().job("nightly").result, "started");
}

#[test]
fn a_start_is_noted_until_the_job_answers_and_the_oldest_stays() {
    let rig = rig();
    let waits = || unanswered::since(&rig.bench.paths, "probe");
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    rig.run("2026-12-10T03:05:30Z", Mode::Run).unwrap();
    assert_eq!(waits(), Some(at("2026-12-10T03:05:30Z")));
    rig.run("2026-12-10T03:10:30Z", Mode::Run).unwrap();
    assert_eq!(waits(), Some(at("2026-12-10T03:05:30Z")));
    unanswered::answered(&rig.bench.paths, "probe");
    assert_eq!(waits(), None);
}

#[test]
fn a_start_that_failed_waits_for_no_answer() {
    let mut rig = rig();
    rig.bench.write(STATE_DIR, &state_with(&[BEFORE_THE_SLOT]));
    rig.spawner.fail = true;
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    assert_eq!(unanswered::since(&rig.bench.paths, "nightly"), None);
}

#[test]
fn a_failed_start_is_tried_again_within_the_catch_up_window() {
    let mut rig = rig();
    rig.bench.write(STATE_DIR, &state_with(&[BEFORE_THE_SLOT]));
    rig.spawner.fail = true;
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    rig.run("2026-12-10T03:01:30Z", Mode::Run).unwrap();
    assert_eq!(rig.state().job("nightly").result, "start-failed");
    assert_eq!(rig.log().matches("Could not start nightly").count(), 1);
    rig.spawner.fail = false;
    rig.run("2026-12-10T03:02:30Z", Mode::Run).unwrap();
    rig.run("2026-12-10T03:03:30Z", Mode::Run).unwrap();
    assert_eq!(nightly_starts(&rig), 3);
    assert_eq!(rig.state().job("nightly").result, "started");
}

#[test]
fn a_failed_start_is_given_up_after_the_catch_up_window() {
    let mut rig = rig();
    rig.bench.write(STATE_DIR, &state_with(&[BEFORE_THE_SLOT]));
    rig.spawner.fail = true;
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    rig.spawner.fail = false;
    rig.run("2026-12-10T05:00:30Z", Mode::Run).unwrap();
    assert_eq!(nightly_starts(&rig), 1);
}

#[test]
fn the_first_tick_after_a_boot_starts_the_boot_recovery_once() {
    let rig = rig();
    rig.bench
        .write("etc/axiom/config.toml", "ROLES = [\"service-node\"]\n");
    fs::remove_file(rig.bench.dir.path().join("run/axiom/tick-boot")).unwrap();
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    let calls = rig.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(format!("{:?}", calls[0]).contains("recover"));
    assert!(rig.log().contains("Started the boot recovery"));
    // The next tick of the same boot starts nothing more.
    rig.run("2026-12-10T03:01:30Z", Mode::Run).unwrap();
    assert_eq!(rig.calls().len(), 1);
}

#[test]
fn a_dry_run_only_says_it_would_start_the_boot_recovery() {
    let rig = rig();
    fs::remove_file(rig.bench.dir.path().join("run/axiom/tick-boot")).unwrap();
    rig.run("2026-12-10T03:00:30Z", Mode::DryRun).unwrap();
    assert!(rig.calls().is_empty());
    assert!(rig.log().contains("Dry run: would start the boot recovery"));
}

#[test]
fn the_launcher_uses_a_systemd_scope_only_when_the_switch_is_on() {
    let bench = Bench::new();
    let spawner = SystemSpawner::new(&bench.paths).with_scope(false);
    assert_eq!(
        spawner.launcher(&[("AXIOM_TICK_JOB", "backup")]),
        ["setsid", "-f", "env"]
    );
    // Incident 2026-12-27 (Pi): a `dbus-daemon` stayed in the scope of
    // `storage-pull`, and for 33 h every start ended with "Failed to start
    // transient scope unit: Unit axiom-job-storage-pull.scope was already
    // loaded or has a fragment file." Each start has a name of its own.
    let scoped = spawner.with_scope(true);
    let words = scoped.launcher(&[("AXIOM_TICK_JOB", "storage-pull")]);
    assert_eq!(
        words[..5],
        ["setsid", "-f", "systemd-run", "--scope", "--quiet"]
    );
    let unit = &words[6];
    let rest = unit.strip_prefix("--unit=axiom-job-storage-pull-").unwrap();
    let (at, process) = rest.split_once('-').unwrap();
    assert!(at.parse::<u64>().unwrap() > 0 && process == std::process::id().to_string());
    assert_eq!(words[7], "env");
}

#[test]
fn a_log_that_cannot_be_opened_is_reported_once_and_the_job_still_starts() {
    let bench = Bench::new();
    let dir = bench.paths.log_dir();
    fs::create_dir_all(dir.join("cron.log")).unwrap(); // a directory cannot be appended to
    let spawner = SystemSpawner::new(&bench.paths).with_scope(false);
    assert!(spawner.log.is_some());
    assert!(spawner.open_log().is_none());
    assert!(spawner.warned.get(), "reported");
    assert!(
        spawner.open_log().is_none(),
        "still no log, no second report"
    );
    fs::remove_dir(dir.join("cron.log")).unwrap();
    assert!(spawner.open_log().is_some());
}

#[test]
fn the_switch_is_read_from_the_config_file() {
    let bench = Bench::new();
    assert!(scope_enabled(&bench.paths), "on by default");
    bench.write("etc/axiom/config.toml", "TICK_SYSTEMD_SCOPE = false\n");
    assert!(!scope_enabled(&bench.paths));
    bench.write("etc/axiom/config.toml", "this is not toml [[");
    assert!(scope_enabled(&bench.paths));
}

#[test]
fn every_jobs_keep_running_in_the_repeated_hour_of_the_autumn_change() {
    let rig = rig();
    let berlin = TimeZone::get("Europe/Berlin").unwrap();
    // 2026-10-25: 02:55 CEST (00:55Z) was the last slot of the first pass.
    rig.bench.write(
        STATE_DIR,
        &state_with(&["probe|2026-10-25T02:55|1792889705|started|"]),
    );
    for now in [
        "2026-10-25T01:00:10Z", // 02:00 CET
        "2026-10-25T01:05:10Z", // 02:05 CET
    ] {
        let mut tick = rig.tick(now);
        tick.zone = berlin.clone();
        tick.run(Mode::Run, &|| 3).unwrap();
    }
    let started = rig.calls().iter().filter(|c| c.1[0].1 == "probe").count();
    assert_eq!(started, 2, "{}", rig.log());
    let probe = rig.state().job("probe");
    assert_eq!(probe.slot.as_deref(), Some("2026-10-25T02:05#2"));
    assert_eq!(probe.result, "started");
    assert!(!rig.log().contains("job probe missed"), "{}", rig.log());
}

#[test]
fn the_epoch_of_a_recorded_slot_is_read_back_in_the_zone_of_the_tick() {
    let rig = rig();
    let berlin = TimeZone::get("Europe/Berlin").unwrap();
    let judge = Judge {
        locks: &rig.locks,
        zone: &berlin,
        now: 0,
    };
    assert_eq!(
        judge.slot_epoch("2026-12-10T03:00"),
        at("2026-12-10T02:00:00Z")
    );
    assert_eq!(
        judge.slot_epoch("2026-07-01T03:00"),
        at("2026-07-01T01:00:00Z")
    );
    assert_eq!(judge.slot_epoch("not a slot"), 0);
}

#[test]
fn the_defaults_follow_the_roles_of_the_machine() {
    use crate::roles::{Role, Roles};
    let storage = Config::defaults_for(Roles::of(&[Role::Storage]), false);
    assert_eq!(storage.job("nightly").expr_text, "off");
    assert_eq!(storage.job("storage-pull").expr_text, "every 5m at :02");
    assert_eq!(storage.job("storage-apt").expr_text, "06:00");
    // The cockpit is a job only where it is switched on (V-332).
    let web = |on| Config::defaults_for(Roles::of(&[Role::Service]), on);
    assert_eq!(web(false).job("web").expr, schedule::Expr::Off);
    assert_eq!(web(true).job("web").expr_text, "every 1m");
    assert_eq!(web(false).job("web-space").expr, schedule::Expr::Off);
    assert_eq!(web(true).job("web-space").expr_text, "05:30");
    let service = Config::defaults_for(Roles::of(&[Role::Service]), false);
    assert_eq!(service.job("nightly").expr_text, "03:00");
    assert_eq!(service.job("storage-pull").expr_text, "off");
    // A job of another role can be switched on; the file then keeps the line.
    let both = Config::parse_for(
        "storage-apt = every 2h at :10\n",
        Roles::of(&[Role::Service]),
    )
    .unwrap();
    assert_eq!(both.job("storage-apt").expr_text, "every 2h at :10");
    assert!(both.render().contains("storage-apt = every 2h at :10"));
    assert!(!service.render().contains("storage-apt"));
}

#[test]
fn a_storage_node_starts_the_boot_disk_report_and_no_recovery() {
    let rig = rig();
    rig.bench
        .write("etc/axiom/config.toml", "ROLES = [\"storage-node\"]\n");
    fs::remove_file(rig.bench.dir.path().join("run/axiom/tick-boot")).unwrap();
    rig.run("2026-12-10T03:00:30Z", Mode::Run).unwrap();
    let calls = rig.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(format!("{:?}", calls[0]).contains("disk-check"));
    assert!(!rig.log().contains("boot recovery"));
}

/// V-304: a script with a time in its header is a job like the others.
#[test]
fn an_own_script_is_scheduled_and_started_like_a_built_in_job() {
    let rig = rig();
    rig.bench
        .write("opt/scripts/demo.sh", "# axiom: time=every 5m\n");
    rig.bench.write("opt/scripts/quiet.sh", "true\n");
    rig.bench.write(
        STATE_DIR,
        &state_with(&["demo|2026-12-10T02:55|1|started|"]),
    );
    rig.run("2026-12-10T03:00:10Z", Mode::Run).unwrap();
    let call = rig
        .calls()
        .into_iter()
        .find(|c| c.2 == ["script", "demo"])
        .expect("started");
    assert!(
        call.1
            .contains(&("AXIOM_TICK_JOB".to_owned(), "demo".to_owned()))
    );
    assert_eq!(rig.state().job("demo").result, "started");
    assert!(rig.calls().iter().all(|c| c.2 != ["script", "quiet"]));
}

#[test]
fn a_line_for_a_script_that_is_not_there_spoils_nothing_and_is_kept() {
    let rig = rig();
    rig.bench.write(
        "etc/axiom/schedule.conf",
        "demo = 04:00 catchup 3h\nold = off\nnightly = 02:30\n",
    );
    let config = Config::load(&rig.bench.paths);
    assert_eq!(config.error, None);
    assert_eq!(config.job("nightly").expr_text, "02:30");
    assert_eq!(config.missing, ["demo"]);
    let text = config.render();
    assert!(
        text.contains("demo = 04:00 catchup 3h\nold = off\n"),
        "{text}"
    );
    // The script is back: its line counts again.
    let script = rig
        .bench
        .write("opt/scripts/demo.sh", "# axiom: time=05:00 catchup=1h\n");
    let config = Config::load(&rig.bench.paths);
    assert_eq!(config.job("demo").expr_text, "04:00");
    assert_eq!(config.job("demo").default_catchup, "1h");
    assert!(config.missing.is_empty());
    // A bad header is reported once, not also as a missing script.
    std::fs::write(script, "# axiom: time=x\n").unwrap();
    let config = Config::load(&rig.bench.paths);
    assert!(config.missing.is_empty() && config.problems.len() == 1);
    assert!(config.render().contains("demo = 04:00"));
}

#[test]
fn a_bad_folder_list_keeps_the_schedule_and_the_lines_of_the_scripts() {
    let rig = rig();
    rig.bench.write(
        "etc/axiom/config.toml",
        "ROLES = [\"service-node\"]\n[scripts]\nfolders = 1\n",
    );
    rig.bench
        .write("etc/axiom/schedule.conf", "demo = 04:00\nnightly = 02:30\n");
    let config = Config::load(&rig.bench.paths);
    assert_eq!(config.error, None);
    assert!(config.job_error.as_ref().unwrap().contains("folders must"));
    assert!(config.missing.is_empty());
    assert!(config.render().contains("demo = 04:00\n"));
}

#[test]
fn a_job_that_met_an_invalid_configuration_is_made_up_within_its_window() {
    // V-316: the monthly scrub (window 24 h) met a half-edited file.
    let rig = rig();
    let scrubs = || {
        rig.calls()
            .iter()
            .filter(|c| c.1[0].1 == "storage-scrub")
            .count()
    };
    let slot = at("2026-12-01T06:00:00Z");
    let begin = || {
        rig.bench.write(
            STATE_DIR,
            &state_with(&[&format!("storage-scrub|2026-12-01T06:00|{slot}|started|")]),
        );
        rig.bench
            .write("var/lib/axiom/defer-storage-scrub", &format!("{slot}\n"));
        let end = crate::jobresult::End {
            code: 3,
            bad_config: true,
            ..Default::default()
        };
        crate::jobresult::record(&rig.bench.paths, "storage-scrub", end, slot);
    };
    begin();
    // Still invalid (this file has no HOSTNAME): nothing starts, the retry stays.
    rig.run("2026-12-01T06:10:00Z", Mode::Run).unwrap();
    assert_eq!(scrubs(), 0);
    assert!(defer::pending(&rig.bench.paths, "storage-scrub").is_some());
    for (name, text) in [
        (
            "config.toml",
            "CONFIG_VERSION = 1\nROLES = [\"storage-node\"]\nHOSTNAME = \"h\"\nNTFY_URL = \"https://n/x\"\nOFFSITE_TARGET = \"a@b\"\n",
        ),
        ("secrets.toml", ""),
    ] {
        let file = rig.bench.write(&format!("etc/axiom/{name}"), text);
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    rig.run("2026-12-01T06:20:00Z", Mode::Run).unwrap();
    assert_eq!(scrubs(), 1);
    // Repaired two days later: too late, given up.
    begin();
    rig.run("2026-12-03T06:00:00Z", Mode::Run).unwrap();
    assert_eq!(scrubs(), 1);
    assert_eq!(defer::pending(&rig.bench.paths, "storage-scrub"), None);
}

#[test]
fn a_moved_run_starts_at_its_time_and_the_next_regular_slot_gives_way() {
    let rig = rig();
    rig.bench
        .write(STATE_DIR, &state_with(&["nightly|2026-12-10T03:00|||||"]));
    let pending = format!(
        "format=1\nnightly|{}|2026-12-11T03:00\n",
        at("2026-12-10T22:00:00Z")
    );
    rig.bench.write("var/lib/axiom/schedule-once", &pending);
    let nightly = |rig: &Rig| {
        rig.calls()
            .iter()
            .filter(|call| call.2.first().is_some_and(|word| word == "nightly"))
            .count()
    };
    rig.run("2026-12-10T21:59:00Z", Mode::Run).unwrap();
    assert_eq!(nightly(&rig), 0);
    rig.run("2026-12-10T22:00:10Z", Mode::Run).unwrap();
    assert_eq!(nightly(&rig), 1);
    rig.run("2026-12-11T03:00:10Z", Mode::Run).unwrap();
    assert_eq!(nightly(&rig), 1, "the regular slot gave way");
    assert_eq!(rig.state().job("nightly").result, "moved");
    assert_eq!(Once::read(&rig.bench.paths), Once::default());
    rig.run("2026-12-12T03:00:10Z", Mode::Run).unwrap();
    assert_eq!(nightly(&rig), 2, "back on the schedule");
}

#[test]
fn a_moved_run_that_is_too_late_is_dropped_and_the_schedule_applies() {
    let rig = rig();
    rig.bench
        .write(STATE_DIR, &state_with(&["nightly|2026-12-09T03:00|||||"]));
    let pending = format!(
        "format=1\nnightly|{}|2026-12-11T03:00\n",
        at("2026-12-10T12:00:00Z")
    );
    rig.bench.write("var/lib/axiom/schedule-once", &pending);
    // Far beyond the catch-up window of the nightly run.
    rig.run("2026-12-10T23:00:00Z", Mode::Run).unwrap();
    assert!(
        rig.log().contains("is not made (too late)"),
        "{}",
        rig.log()
    );
    assert_eq!(Once::read(&rig.bench.paths), Once::default());
}
