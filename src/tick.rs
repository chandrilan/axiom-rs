//! The tick: a systemd timer runs `axiom tick`
//! every minute. It decides which scheduled job is due and starts it
//! detached. It never works itself, never waits for a job and never sends a
//! message; problems go to the log and to the status file in `/run`.

pub mod command;
pub mod conf;
pub mod once;
pub mod state;
pub mod status;
pub mod unanswered;

use crate::defer;
use crate::error::{Error, Result};
use crate::fsutil;
use crate::lock::{Locks, Mode as LockMode};
use crate::log::Logger;
use crate::paths::Paths;
use crate::roles::{Role, Roles};
use crate::schedule::{self, Decision, Entry, Facts, Slot};
use conf::{Config, Job};
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use once::Once;
use state::{JobState, State};
use status::Status;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// A tick that takes longer than this is slow.
pub const MAX_SECONDS: u64 = 20;
/// So many slow ticks within an hour are an overrun; one is not (V-478).
const SLOW_TICKS: usize = 3;
/// A single tick that takes longer than this is an overrun by itself.
const HUNG_SECONDS: u64 = 60;
/// A monitor heartbeat older than this makes the tick start the monitor.
pub const HEAL_SECONDS: i64 = 1800;
/// How long an overrun keeps the state word `overrun`.
const OVERRUN_MEMORY: i64 = 3600;
/// `PATH` of the tick and of what it starts, never the caller's.
pub const FIXED_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// Whether the tick works or only reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Run,
    DryRun,
}

impl Mode {
    /// The word in the status file.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Run => "run",
            Self::DryRun => "dry-run",
        }
    }
}

/// Starts a program detached from the caller.
pub trait Spawner {
    /// Runs `program args` in its own session with stdin from `/dev/null`
    /// and the output appended to the cron log. `env` is added to the
    /// environment, `inherit` stays open in the child (a held lock).
    /// `true` means the process was forked.
    fn spawn(
        &self,
        program: &Path,
        env: &[(&str, &str)],
        args: &[&str],
        inherit: Option<OwnedFd>,
    ) -> bool;
}

/// Starts programs through `setsid -f`.
#[derive(Debug)]
pub struct SystemSpawner {
    log: Option<PathBuf>,
    /// `TICK_SYSTEMD_SCOPE`: every job runs in its own systemd scope (V-046).
    scope: Option<bool>,
    paths: Paths,
    /// The failed opening of `cron.log` was reported already (once per tick).
    warned: std::cell::Cell<bool>,
}

impl SystemSpawner {
    /// `log` is the file for the output (`cron.log`), if its directory exists.
    #[must_use]
    pub fn new(paths: &Paths) -> Self {
        let dir = paths.log_dir();
        Self {
            log: dir.is_dir().then(|| dir.join("cron.log")),
            scope: None,
            paths: paths.clone(),
            warned: std::cell::Cell::new(false),
        }
    }

    /// The same with the switch set by hand (tests).
    #[must_use]
    pub fn with_scope(mut self, scope: bool) -> Self {
        self.scope = Some(scope);
        self
    }

    /// V-111: a log that exists but cannot be opened is reported once per tick;
    /// the job still starts, its output goes to /dev/null.
    fn open_log(&self) -> Option<std::fs::File> {
        let file = self.log.as_ref()?;
        match OpenOptions::new().create(true).append(true).open(file) {
            Ok(open) => Some(open),
            Err(err) => {
                if !self.warned.replace(true) {
                    eprintln!(
                        "axiom tick: cannot open {}: {err}; the output of the job is lost.",
                        file.display()
                    );
                }
                None
            }
        }
    }

    /// The words in front of `env`: `setsid -f`, and with the switch
    /// `systemd-run --scope` for the job's own cgroup, unit and journal
    /// entry. A scope runs the program itself, so the inherited job lock
    /// stays open.
    fn launcher(&self, env: &[(&str, &str)]) -> Vec<String> {
        let mut words = vec!["setsid".to_owned(), "-f".to_owned()];
        let job = env
            .iter()
            .find(|(key, _)| *key == "AXIOM_TICK_JOB")
            .map_or("job", |(_, value)| *value);
        // The cockpit takes seconds every minute: a scope each time would only
        // fill the journal.
        if job != conf::WEB && self.scope.unwrap_or_else(|| scope_enabled(&self.paths)) {
            words.extend(["systemd-run", "--scope", "--quiet", "--collect"].map(str::to_owned));
            // A name of its own for every start: a process a run leaves
            // behind keeps its scope, and under the same name no later run
            // could start.
            let at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            words.push(format!(
                "--unit=axiom-job-{job}-{at}-{}",
                std::process::id()
            ));
        }
        words.push("env".to_owned());
        words
    }
}

/// Reads `TICK_SYSTEMD_SCOPE` (default: on, V-046) from `config.toml` without validating the
/// rest: the tick stays silent and must not fail on a bad file.
#[must_use]
pub fn scope_enabled(paths: &Paths) -> bool {
    std::fs::read_to_string(crate::lists::config_file(paths))
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|table| {
            table
                .get("TICK_SYSTEMD_SCOPE")
                .and_then(toml::Value::as_bool)
        })
        .unwrap_or(true)
}

impl Spawner for SystemSpawner {
    fn spawn(
        &self,
        program: &Path,
        env: &[(&str, &str)],
        args: &[&str],
        inherit: Option<OwnedFd>,
    ) -> bool {
        if self.log.is_none() {
            // Output of the job goes to /dev/null; the tick status says so.
            eprintln!("axiom tick: cron.log is not available; the output of the job is lost.");
        }
        let log_file = self.open_log();
        let sink = |file: &Option<std::fs::File>| -> Stdio {
            file.as_ref()
                .and_then(|f| f.try_clone().ok())
                .map_or_else(Stdio::null, Stdio::from)
        };
        let words = self.launcher(env);
        let mut command = Command::new(&words[0]);
        command.args(&words[1..]);
        for (key, value) in env {
            command.arg(format!("{key}={value}"));
        }
        command
            .arg(program)
            .args(args)
            .env("PATH", FIXED_PATH)
            .stdin(Stdio::null())
            .stdout(sink(&log_file))
            .stderr(sink(&log_file));
        let started = command.status().is_ok_and(|s| s.success());
        drop(inherit);
        started
    }
}

/// What the tick would do with a job now, for `axiom schedule check`.
#[derive(Clone, Debug)]
pub struct Verdict {
    pub decision: Decision,
    /// The current slot; `None` if the job is off.
    pub slot: Option<Slot>,
    /// Seconds since the slot.
    pub late: i64,
}

/// What the tick reads to judge a job.
#[derive(Debug)]
pub struct Judge<'a> {
    pub locks: &'a Locks,
    pub zone: &'a TimeZone,
    pub now: i64,
}

impl Judge<'_> {
    /// Applies [`schedule::decide`] to one job.
    #[must_use]
    pub fn verdict(&self, job: &Job, state: &JobState) -> Verdict {
        let slot = Timestamp::from_second(self.now).ok().and_then(|now| {
            schedule::current_slot(&job.expr, self.zone, now)
                .ok()
                .flatten()
        });
        let entry = state.slot.as_ref().map(|text| Entry {
            last_slot: text.clone(),
            last_slot_epoch: self.slot_epoch(text),
            last_start: state.start.unwrap_or(0),
            pause_until: state.paused.unwrap_or(0),
        });
        let busy = slot.is_some() && self.locks.is_held(&format!("job-{}", job.name));
        let decision = schedule::decide(&Facts {
            entry: entry.as_ref(),
            slot: slot.as_ref(),
            every: job.expr.is_every(),
            catchup: job.catchup,
            now: self.now,
            busy,
        });
        let late = slot.as_ref().map_or(0, |s| self.now - s.epoch);
        Verdict {
            decision,
            slot,
            late,
        }
    }

    fn slot_epoch(&self, text: &str) -> i64 {
        let base = crate::schedule::base_text(text);
        // `#2` is the second pass of a repeated hour: every pass has begun.
        let pass = if base == text {
            Timestamp::MIN
        } else {
            Timestamp::MAX
        };
        base.parse::<DateTime>()
            .ok()
            .and_then(|local| Slot::from_local_at(self.zone, local, pass).ok())
            .map_or(0, |s| s.epoch)
    }
}

/// One tick.
pub struct Tick<'a> {
    pub paths: &'a Paths,
    pub logger: &'a Logger,
    pub locks: &'a Locks,
    pub spawner: &'a dyn Spawner,
    /// The `axiom` program jobs are started with.
    pub exe: Option<PathBuf>,
    pub zone: TimeZone,
    pub now: i64,
    /// How the files of the configuration are checked.
    pub owner: fsutil::OwnerCheck,
}

/// What changes while a tick looks at the jobs.
struct Cycle {
    changed: bool,
    word: &'static str,
}

fn read_line(file: &Path) -> Option<String> {
    crate::kv::read(file).map(|t| t.lines().next().unwrap_or("").to_owned())
}

impl Tick<'_> {
    fn run_file(&self, name: &str) -> PathBuf {
        self.paths.run_dir().join(name)
    }

    /// Runs one tick. `elapsed_ms` tells how long the tick has taken.
    ///
    /// # Errors
    /// An unexpected failure; the status file then says `failed` and the log
    /// has the reason.
    pub fn run(&self, mode: Mode, elapsed_ms: &dyn Fn() -> u64) -> Result<()> {
        let Some(_lock) = self
            .locks
            .acquire("tick", LockMode::Exclusive, Duration::ZERO)?
        else {
            // A tick still runs: leave a note for the next one.
            if let Ok(mut file) = OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.run_file("tick-busy"))
            {
                let _ = writeln!(file, "{}", self.now);
            }
            return Ok(());
        };
        let result = self.cycle(mode, elapsed_ms);
        if let Err(error) = &result {
            let _ = self.record_status(
                mode,
                &Status {
                    last_tick: Some(self.now),
                    state: "failed".to_owned(),
                    mode: mode.as_str().to_owned(),
                    ..Status::default()
                },
            );
            self.logger
                .error(&format!("The tick failed: {}.", error.message()));
        }
        result
    }

    /// The locks other runs hold now, for the message about a slow tick.
    fn held_locks(&self) -> String {
        let mut names: Vec<String> = fs::read_dir(self.paths.lock_dir())
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let name = entry.ok()?.file_name().into_string().ok()?;
                let name = name.strip_suffix(".lock")?;
                (name != "tick" && self.locks.is_held(name)).then(|| name.to_owned())
            })
            .collect();
        names.sort();
        if names.is_empty() {
            "no other run".to_owned()
        } else {
            names.join(", ")
        }
    }

    fn cycle(&self, mode: Mode, elapsed_ms: &dyn Fn() -> u64) -> Result<()> {
        let previous = Status::read(self.paths).unwrap_or_default();
        let mut cycle = Cycle {
            changed: false,
            word: "ok",
        };
        let config = Config::load(self.paths);
        if let Some(error) = &config.error {
            cycle.word = "config-invalid";
            if previous.state != "config-invalid" {
                self.logger.error(&format!(
                    "schedule.conf is invalid ({error}); the default schedules are used."
                ));
            }
        }
        self.boot_recovery(mode, config.roles);
        self.run_jobs(mode, &config, &previous, &mut cycle);
        self.heal(mode, config.roles);
        let mut status = Status {
            last_tick: Some(self.now),
            mode: mode.as_str().to_owned(),
            busy_ticks: fs::read_to_string(self.run_file("tick-busy"))
                .map_or(0, |t| t.lines().count()),
            duration_ms: elapsed_ms(),
            ..previous.clone()
        };
        self.note_slowness(&mut status);
        if cycle.word == "ok"
            && status
                .last_overrun
                .is_some_and(|t| self.now - t < OVERRUN_MEMORY)
        {
            cycle.word = "overrun";
        }
        if mode == Mode::Run && previous.state != cycle.word && cycle.word != "config-invalid" {
            let was = if previous.state.is_empty() {
                "none"
            } else {
                &previous.state
            };
            self.logger
                .info(&format!("Tick state: {} (was {was}).", cycle.word));
        }
        cycle.word.clone_into(&mut status.state);
        self.record_status(mode, &status)
    }

    /// V-749: a dry run says what it would do, and the record stays that of
    /// the real tick.
    fn record_status(&self, mode: Mode, status: &Status) -> Result<()> {
        if mode == Mode::DryRun {
            return Ok(());
        }
        fsutil::write_atomic(&Status::file(self.paths), status.render().as_bytes(), 0o600)
    }

    /// Looks at every job and records what was done.
    fn run_jobs(&self, mode: Mode, config: &Config, previous: &Status, cycle: &mut Cycle) {
        // V-720: a dry run judges by what the real tick recorded, and writes
        // nothing: a record of its own would age and report missed slots.
        let mut state = match State::try_load(self.paths) {
            Ok(state) => state,
            Err(error) => {
                cycle.word = "failed";
                if previous.state != "failed" {
                    self.logger.error(&format!(
                        "No job is started: {}. Move the file away to start anew (pauses are lost).",
                        error.message()
                    ));
                }
                return;
            }
        };
        // A held state goes to the disk as soon as it takes it again.
        cycle.changed = mode == Mode::Run && State::is_unsaved(self.paths);
        let mut once = Once::read(self.paths);
        let before = once.clone();
        for job in &config.jobs {
            self.moved_run(mode, job, &mut once, &mut state, cycle);
            self.evaluate(mode, job, &mut once, &mut state, cycle);
        }
        if mode == Mode::Run && once != before && once.write(self.paths).is_err() {
            cycle.word = "failed";
            self.logger.error("Cannot write the pending one-off runs.");
        }
        if mode == Mode::Run && cycle.changed {
            self.save_state(&state, cycle);
        }
    }

    /// Remembers slow ticks and says when they are an overrun.
    fn note_slowness(&self, status: &mut Status) {
        let elapsed = status.duration_ms;
        status.slow.retain(|t| self.now - t < OVERRUN_MEMORY);
        if elapsed <= MAX_SECONDS * 1000 {
            return;
        }
        status.slow.push(self.now);
        let held = self.held_locks();
        self.logger
            .warn(&format!("The tick took {elapsed} ms (busy: {held})."));
        if status.slow.len() >= SLOW_TICKS || elapsed > HUNG_SECONDS * 1000 {
            status.last_overrun = Some(self.now);
            status.overrun = format!(
                "a tick took {} s (limit {MAX_SECONDS} s), {} slow in the last hour; busy then: {held}",
                elapsed / 1000,
                status.slow.len()
            );
        }
    }

    /// Writes the state; what the disk does not take is held.
    fn save_state(&self, state: &State, cycle: &mut Cycle) {
        if state.save_or_hold(self.paths).is_err() {
            cycle.word = "failed";
            let file = State::file(self.paths);
            self.logger
                .error(&format!("Cannot write {}.", file.display()));
        }
    }

    /// The program to start, if it exists and can be executed.
    fn executable(&self) -> Option<&Path> {
        let exe = self.exe.as_deref()?;
        fs::metadata(exe)
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .then_some(exe)
    }

    /// Starts a job under its job lock, which the child inherits.
    fn start(&self, job: &Job, new_slot: bool) -> bool {
        let Some(exe) = self.executable() else {
            return false;
        };
        let Ok(Some(lock)) = self.locks.acquire(
            &format!("job-{}", job.name),
            LockMode::Exclusive,
            Duration::ZERO,
        ) else {
            return false;
        };
        let Ok(held) = lock.inheritable() else {
            return false;
        };
        let mut env = vec![(unanswered::JOB_VAR, job.name.as_str())];
        if new_slot {
            env.push(("AXIOM_TICK_NEW_SLOT", "1"));
        }
        let command: Vec<&str> = job.command.iter().map(String::as_str).collect();
        // Noted first: the job may answer before this process goes on.
        let noted = unanswered::expect(self.paths, &job.name, self.now);
        let started = self.spawner.spawn(exe, &env, &command, Some(held));
        if !started && noted {
            unanswered::answered(self.paths, &job.name);
        }
        started
    }

    /// Starts the run that `schedule JOB once` moved to now (V-420).
    fn moved_run(
        &self,
        mode: Mode,
        job: &Job,
        once: &mut Once,
        state: &mut State,
        cycle: &mut Cycle,
    ) {
        let name = job.name.as_str();
        let mut pending = once.job(name);
        let Some(at) = pending.at.filter(|at| *at <= self.now) else {
            return;
        };
        let mut entry = state.job(name);
        // It ran already and only 'once' could not be written (V-555).
        if entry.start.is_some_and(|start| start >= at) {
            once.set(name, once::Pending::default());
            return;
        }
        // A window of at least some ticks, also for `catchup 0`.
        let late = self.now - at;
        let missed = job
            .catchup
            .seconds()
            .is_some_and(|window| late > window.max(300));
        if entry.paused.unwrap_or(0) > self.now || missed {
            self.logger.warn(&format!(
                "Scheduled job {name}: the run moved by 'schedule once' is not made ({}); the normal schedule applies.",
                if missed { "too late" } else { "paused" }
            ));
            once.set(name, once::Pending::default());
            return;
        }
        if self.locks.is_held(&format!("job-{name}")) {
            return;
        }
        if mode == Mode::DryRun {
            self.logger
                .info(&format!("Dry run: would start {name} (moved run)."));
            return;
        }
        if self.start(job, true) {
            "started".clone_into(&mut entry.result);
            entry.start = Some(self.now);
            self.logger
                .info(&format!("Started {name} (moved by 'schedule once')."));
            pending.at = None;
            once.set(name, pending);
            state.set(name, entry);
            cycle.changed = true;
        } else {
            self.logger.error(&format!(
                "Could not start {name} (moved run): job lock or fork failed."
            ));
        }
    }

    fn evaluate(
        &self,
        mode: Mode,
        job: &Job,
        once: &mut Once,
        state: &mut State,
        cycle: &mut Cycle,
    ) {
        let name = job.name.as_str();
        let mut entry = state.job(name);
        let judge = Judge {
            locks: self.locks,
            zone: &self.zone,
            now: self.now,
        };
        let verdict = judge.verdict(job, &entry);
        let slot_text = verdict.slot.as_ref().map(|s| s.text.clone());
        match &verdict.decision {
            Decision::None => {
                if slot_text.is_some() {
                    if defer::pending(self.paths, name).is_some() {
                        self.retry(mode, job, verdict.late, &mut entry, cycle);
                    } else {
                        self.retry_failed(mode, job, verdict.late, &mut entry, cycle);
                    }
                    state.set(name, entry);
                }
                return;
            }
            Decision::First => {
                entry.slot = slot_text;
                "new".clone_into(&mut entry.result);
                cycle.changed = true;
                state.set(name, entry);
                return;
            }
            Decision::ClockReset => {
                self.logger.warn(&format!(
                    "Scheduled job {name}: its record (slot {}) lies more than a day in the future; the clock was wrong, counting starts anew.",
                    entry.slot.as_deref().unwrap_or("")
                ));
                entry.slot = slot_text;
                "clock-reset".clone_into(&mut entry.result);
                entry.start = None;
                cycle.changed = true;
                state.set(name, entry);
                return;
            }
            Decision::ClockBackwards => {
                if cycle.word == "ok" {
                    cycle.word = "clock-backwards";
                }
                return;
            }
            _ => {}
        }
        let slot = slot_text.unwrap_or_default();
        entry.slot = Some(slot.clone());
        cycle.changed = true;
        let late = verdict.late;
        if once.takes(name, &slot) {
            "moved".clone_into(&mut entry.result);
            state.set(name, entry);
            return;
        }
        match &verdict.decision {
            Decision::Paused => "paused".clone_into(&mut entry.result),
            Decision::Missed { late, window } => {
                "missed".clone_into(&mut entry.result);
                self.logger.warn(&format!(
                    "Scheduled job {name} missed its slot {slot} ({late}s late, catch-up window {window}s)."
                ));
            }
            Decision::Busy => {
                "skipped-running".clone_into(&mut entry.result);
                self.logger.info(&format!(
                    "Scheduled job {name} is still running; slot {slot} skipped."
                ));
            }
            Decision::Due => {
                if mode == Mode::DryRun {
                    "would-start".clone_into(&mut entry.result);
                    entry.start = Some(self.now);
                    self.logger.info(&format!(
                        "Dry run: would start {name} (slot {slot}, {late}s late)."
                    ));
                } else if self.start(job, true) {
                    "started".clone_into(&mut entry.result);
                    entry.start = Some(self.now);
                    if !job.expr.is_every() {
                        self.logger
                            .info(&format!("Started {name} (slot {slot}, {late}s late)."));
                    }
                } else {
                    "start-failed".clone_into(&mut entry.result);
                    self.logger.error(&format!(
                        "Could not start {name} (slot {slot}): job lock or fork failed."
                    ));
                }
            }
            _ => {}
        }
        state.set(name, entry);
    }

    /// The first tick after a boot starts the boot recovery at once (V-020,
    /// the former `@reboot` line). The run directory lives in memory, so a
    /// missing `tick-boot` file means a new boot.
    fn boot_recovery(&self, mode: Mode, roles: Roles) {
        let marker = self.run_file("tick-boot");
        if fs::symlink_metadata(&marker).is_ok() {
            return;
        }
        if mode == Mode::DryRun {
            self.logger
                .info("Dry run: would start the boot recovery (first tick after the boot).");
            return;
        }
        // Remember the boot first: a recovery that cannot be started must
        // not be retried every minute (the recovery-check job follows).
        if fs::write(&marker, format!("{}\n", self.now)).is_err() {
            return;
        }
        let Some(exe) = self.executable() else {
            self.logger
                .error("The boot recovery could not be started: the executable is missing.");
            return;
        };
        if roles.has(Role::Service) {
            let started = self.spawner.spawn(
                exe,
                &[("AXIOM_TICK_JOB", "boot-recovery")],
                &["boot", "recover"],
                None,
            );
            if started {
                self.logger
                    .info("Started the boot recovery (first tick after the boot).");
            } else {
                self.logger.error("The boot recovery could not be started.");
            }
        }
        if roles.has(Role::Storage) {
            // The former `@reboot` line of the Pi: report the start and the
            // dump from before the restart.
            let started = self.spawner.spawn(
                exe,
                &[("AXIOM_TICK_JOB", "boot-disk-check")],
                &["disk-check", "--boot"],
                None,
            );
            if started {
                self.logger
                    .info("Started the boot disk report (first tick after the boot).");
            } else {
                self.logger
                    .error("The boot disk report could not be started.");
            }
        }
    }

    /// V-316: whether a job that met an invalid configuration may start again:
    /// once the file is valid, and only within its catch-up window like any
    /// missed slot (no nightly run at noon). After that the retry is given up
    /// and the monitor reports the run as failed.
    fn repaired(&self, job: &Job, late: i64) -> bool {
        let name = job.name.as_str();
        let met_bad_config = crate::jobresult::all(self.paths)
            .iter()
            .any(|r| r.job == name && r.bad_config);
        if !met_bad_config {
            return true;
        }
        if job.catchup.seconds().is_some_and(|window| late > window) {
            defer::clear(self.paths, name);
            self.logger.info(&format!(
                "Scheduled job {name} met an invalid configuration and is not made up: its catch-up window is over."
            ));
            return false;
        }
        crate::config::Config::load(self.paths, self.owner, &crate::redact::Redactor::new()).is_ok()
    }

    /// Starts a deferred job again, as long as the deferral is recent.
    fn retry(&self, mode: Mode, job: &Job, late: i64, entry: &mut JobState, cycle: &mut Cycle) {
        let name = job.name.as_str();
        let Some(stamp) = defer::pending(self.paths, name) else {
            return;
        };
        if mode != Mode::Run {
            return;
        }
        // No time limit: the job runs as soon as it is free; the next regular
        // slot of the job starts a fresh deferral.
        if stamp > self.now {
            defer::clear(self.paths, name);
            return;
        }
        if entry.paused.unwrap_or(0) > self.now {
            return;
        }
        if self.locks.is_held(&format!("job-{name}")) || !self.repaired(job, late) {
            return;
        }
        cycle.changed = true;
        if self.start(job, false) {
            "retried".clone_into(&mut entry.result);
            entry.start = Some(self.now);
        } else {
            "start-failed".clone_into(&mut entry.result);
            self.logger.error(&format!(
                "Could not start {name} again after its deferral: job lock or fork failed."
            ));
        }
    }

    /// V-556: a slot whose start failed is tried again while its catch-up
    /// window lasts. The failure was logged when it happened.
    fn retry_failed(
        &self,
        mode: Mode,
        job: &Job,
        late: i64,
        entry: &mut JobState,
        cycle: &mut Cycle,
    ) {
        let name = job.name.as_str();
        if mode != Mode::Run
            || entry.result != "start-failed"
            || job.catchup.seconds().is_some_and(|window| late > window)
            || entry.paused.unwrap_or(0) > self.now
            || self.locks.is_held(&format!("job-{name}"))
            || !self.start(job, true)
        {
            return;
        }
        "started".clone_into(&mut entry.result);
        entry.start = Some(self.now);
        cycle.changed = true;
        self.logger.info(&format!(
            "Started {name} (slot {}, {late}s late, after a failed start).",
            entry.slot.as_deref().unwrap_or("")
        ));
    }

    /// Starts the monitor once if it has not run for a long time (it has its
    /// own timer). Every role has a monitor; the role selects its checks
    /// (V-085). A machine without a role does nothing (V-100).
    fn heal(&self, mode: Mode, roles: Roles) {
        if roles.is_empty() {
            return;
        }
        let heartbeat = read_line(&self.run_file("monitor-heartbeat"))
            .and_then(|l| crate::kv::digits(l.strip_prefix("started=").unwrap_or(&l)));
        if let Some(started) = heartbeat {
            if crate::timefmt::within(started, self.now, HEAL_SECONDS + 1) {
                return;
            }
        } else {
            let uptime = read_line(&self.paths.proc_dir().join("uptime"))
                .and_then(|l| {
                    l.split([' ', '.'])
                        .next()
                        .and_then(|first| first.parse::<i64>().ok())
                })
                .unwrap_or(999_999);
            if uptime <= HEAL_SECONDS {
                return;
            }
        }
        let healed = read_line(&self.run_file("tick-heal"))
            .and_then(|l| crate::kv::digits(&l))
            .unwrap_or(0);
        if crate::timefmt::within(healed, self.now, HEAL_SECONDS + 1) {
            return;
        }
        let _ = fs::write(self.run_file("tick-heal"), format!("{}\n", self.now));
        if mode == Mode::DryRun {
            self.logger.info(&format!(
                "Dry run: would start the monitor (no heartbeat for {HEAL_SECONDS}s)."
            ));
            return;
        }
        let Some(exe) = self.executable() else {
            self.logger
                .error("The monitor executable is missing or not executable.");
            return;
        };
        if self.spawner.spawn(
            exe,
            &[("AXIOM_MONITOR_STARTED_BY", "tick")],
            &["monitor", "run"],
            None,
        ) {
            self.logger.warn(&format!(
                "The monitor did not run for {HEAL_SECONDS}s; the tick started it."
            ));
        } else {
            self.logger.error(&format!(
                "The monitor did not run for {HEAL_SECONDS}s and could not be started."
            ));
        }
    }

    /// Starts a job by hand the way the tick does (`axiom schedule run`).
    #[must_use]
    pub fn start_by_hand(&self, job: &Job) -> bool {
        self.start(job, false)
    }
}

#[cfg(test)]
mod tests;

/// Error for a tick that is not run as root (checked by the command).
#[must_use]
pub fn not_root() -> Error {
    Error::usage("tick must run as root.")
}
