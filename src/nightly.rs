//! The nightly run (`axiom nightly`): backup,
//! system snapshot, updates, app updates and the reboot decision as
//! steps, each in a child process, then one summary message, the result in
//! `last-nightly` and the history.

pub mod alerts;
pub mod endstate;
pub mod layout;
pub mod measure;
pub mod report;
pub mod state;

use crate::error::{Error, Result};
use crate::history::History;
use crate::lock::{Locks, Mode, PROBE_WAIT};
use crate::log::Logger;
use crate::notify::{Level, Notify, Why};
use crate::paths::Paths;
use crate::{fsutil, reboot, timefmt};
use jiff::tz::TimeZone;
use layout::{Input, Outcome};
use serde_json::json;
use state::Status;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::time::Duration;

/// How long a signalled step, or one that ran into its time limit, may take
/// to stop and put the services back.
pub const STEP_STOP_GRACE: Duration = Duration::from_mins(30);

/// When a night step runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Condition {
    Always,
    /// A run marker of an unfinished run exists.
    RunMarkerPresent,
    /// `/` is Btrfs, so there are system snapshots.
    SnapshotRoot,
    /// Nextcloud AIO runs on this machine (`AIO_ENABLED`, V-298).
    AioEnabled,
}

/// One step of the night.
#[derive(Clone, Copy, Debug)]
pub struct StepDef {
    pub name: &'static str,
    /// The `axiom` arguments the step is started with.
    pub args: &'static [&'static str],
    pub condition: Condition,
    /// The whole-step ceiling (V-195): after this the step gets `SIGTERM`
    /// (and [`STEP_STOP_GRACE`] to stop), so that the later steps still run.
    /// `None` for the backup, whose own commands carry the configured Borg
    /// limits (`BACKUP_*_LIMIT_HOURS`, up to 72 h each).
    pub limit: Option<Duration>,
}

/// The steps of the night in order. The run and `nightly --dry-run` read
/// this one list. A failed step never skips a later one: the update policy
/// itself requires a confirmed backup where one is needed; recovery comes
/// first because a leftover marker would stop the backup and everything
/// after it; the snapshot sits right before the updates so each has a way back.
pub const STEPS: [StepDef; 7] = [
    StepDef {
        name: "recovery",
        args: &["boot", "recover"],
        condition: Condition::RunMarkerPresent,
        limit: Some(Duration::from_hours(4)),
    },
    StepDef {
        name: "pull",
        args: &["updates", "pull"],
        condition: Condition::Always,
        limit: Some(Duration::from_hours(3)),
    },
    StepDef {
        name: "backup",
        args: &["backup", "run"],
        condition: Condition::Always,
        limit: None,
    },
    // V-151: its own step, so that a hang in the AIO backup stops neither
    // the updates nor the AXIOM backup before it.
    StepDef {
        name: "aio-backup",
        args: &["aio", "backup"],
        condition: Condition::AioEnabled,
        limit: Some(Duration::from_hours(8)),
    },
    StepDef {
        name: "snapshot",
        args: &["snapshot", "create"],
        condition: Condition::SnapshotRoot,
        limit: Some(Duration::from_hours(3)),
    },
    StepDef {
        name: "updates",
        args: &["updates", "run"],
        condition: Condition::Always,
        // Includes the Nextcloud app update (V-213).
        limit: Some(Duration::from_hours(12)),
    },
    StepDef {
        name: "reboot",
        args: &["reboot", "run"],
        condition: Condition::Always,
        limit: Some(Duration::from_hours(3)),
    },
];

/// Steps `NIGHTLY_SKIP` may switch off (V-119 stage 2). Recovery, pull,
/// backup and updates stay: the protections (backup before updates) are
/// fixed.
pub const SKIPPABLE: [&str; 2] = ["snapshot", "reboot"];

/// The step names of `NIGHTLY_SKIP` (comma separated) that may be skipped;
/// anything else is ignored.
#[must_use]
pub fn skipped_steps(setting: Option<&str>) -> Vec<String> {
    setting
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|name| SKIPPABLE.contains(name))
        .map(str::to_owned)
        .collect()
}

/// Steps that only warn: a missing snapshot must not stop the updates or
/// mark the night as failed (operator 2026-11-19).
const WARN_ONLY: [&str; 1] = ["snapshot"];

/// Steps that need the Borg repository (V-150).
const POSTPONED_BY_REPOSITORY_CHECK: [&str; 4] = ["backup", "aio-backup", "updates", "reboot"];

/// The outcome of one step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepResult {
    pub name: String,
    pub status: i32,
    pub seconds: u64,
    /// V-204: how many nights in a row the step was postponed (a running
    /// repository check); 0 when it ran. A postponed step has status 0, but
    /// it did nothing.
    pub postponed: u32,
}

/// The summary of the steps so far.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub text: String,
    pub failed: u32,
    pub warned: u32,
}

/// `name: ok|WARNING (exit status N)|FAILED (exit status N), <duration>`
/// per step, separated by `; `, from confirmed exit statuses only.
#[must_use]
pub fn summarize(results: &[StepResult]) -> Summary {
    let mut summary = Summary {
        text: String::new(),
        failed: 0,
        warned: 0,
    };
    for result in results {
        let word = if result.status == 0 && result.postponed > 0 {
            format!("postponed (night {})", result.postponed)
        } else if result.status == 0 {
            "ok".to_owned()
        } else if WARN_ONLY.contains(&result.name.as_str()) {
            summary.warned += 1;
            format!("WARNING (exit status {})", result.status)
        } else {
            summary.failed += 1;
            format!("FAILED (exit status {})", result.status)
        };
        if !summary.text.is_empty() {
            summary.text.push_str("; ");
        }
        let _ = write!(
            summary.text,
            "{}: {word}, {}",
            result.name,
            crate::timefmt::duration(result.seconds)
        );
    }
    summary
}

/// Runs one AXIOM sub-command as a child process, so that a failure inside
/// a step ends only that step, and every step takes and releases the
/// maintenance lock itself. Tests replace it with a double.
pub trait Steps: Send + Sync {
    /// Runs `axiom <args>` with the extra environment; the exit status. After
    /// `limit` the step is asked to stop, like on a signal (V-195).
    fn run(&self, args: &[&str], env: &[(String, String)], limit: Option<Duration>) -> i32;
}

/// The real thing: the running binary again, with `AXIOM_NIGHTLY_STEP=1`
/// (the step belongs to this run and must not wait for it) and the output
/// going where the nightly run's output goes.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemSteps {
    pub debug: bool,
}

/// What the message of the night said.
struct Report {
    status: Status,
    text: String,
    points: usize,
}

impl Steps for SystemSteps {
    fn run(&self, args: &[&str], env: &[(String, String)], limit: Option<Duration>) -> i32 {
        let Ok(program) = std::env::current_exe() else {
            return 127;
        };
        let mut command = std::process::Command::new(program);
        if self.debug {
            command.arg("--debug");
        }
        command
            .args(args)
            .env("AXIOM_NIGHTLY_STEP", "1")
            .envs(env.iter().map(|(k, v)| (k, v)));
        let Ok(mut child) = command.spawn() else {
            return 127;
        };
        let started = std::time::Instant::now();
        let mut asked = false;
        let mut deadline = None;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(_) => return 127,
            }
            let signal = crate::signals::pending();
            let over_limit = limit.is_some_and(|limit| started.elapsed() >= limit);
            if signal.is_some() || over_limit {
                if !asked {
                    asked = true;
                    // The step gets time to finish what it does (B-051).
                    deadline = Some(std::time::Instant::now() + STEP_STOP_GRACE);
                    if let Some(pid) = i32::try_from(child.id())
                        .ok()
                        .and_then(rustix::process::Pid::from_raw)
                    {
                        let signal = signal
                            .and_then(rustix::process::Signal::from_named_raw)
                            .unwrap_or(rustix::process::Signal::TERM);
                        let _ = rustix::process::kill_process(pid, signal);
                    }
                } else if deadline.is_some_and(|d| std::time::Instant::now() >= d) {
                    let _ = child.kill();
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
    }
}

/// What the nightly run needs from the outside.
pub struct Nightly<'a> {
    pub paths: &'a Paths,
    pub logger: &'a Logger,
    pub notify: &'a dyn Notify,
    /// For what a step has to say: like `notify`, but alerts go into the
    /// report of the night (V-234).
    pub step_notify: &'a dyn Notify,
    pub history: Option<&'a History>,
    pub steps: &'a dyn Steps,
    pub locks: &'a Locks,
    pub hostname: &'a str,
    /// Whether there are system snapshots.
    pub snapshots: bool,
    /// Whether the AIO backup step runs.
    pub aio: bool,
    /// Steps switched off by `NIGHTLY_SKIP`.
    pub skip: &'a [String],
    /// How long the night waits for a maintenance run that holds the
    /// maintenance lock when the night starts (V-084).
    pub maintenance_wait: Duration,
    /// V-740: from this time of day (`HH:MM`) a scheduled night begins
    /// nothing that restarts; `None` for a run by hand.
    pub restart_until: Option<String>,
    pub zone: TimeZone,
    /// Seconds since the epoch, read again each time.
    pub clock: &'a dyn Fn() -> i64,
    /// After the result is recorded: measurements, storage forecast, health
    /// checks (best effort, never delays a step); not before a restart.
    pub after: &'a dyn Fn(),
}

/// The private file in which the steps collect facts; removed at the end.
struct FactsFile {
    path: PathBuf,
}

impl FactsFile {
    /// `<run dir>/.axiom.<alphanumerics>`, mode 0600, as `Facts` expects it.
    fn create(paths: &Paths) -> std::io::Result<Self> {
        let run = paths.run_dir();
        if fs::symlink_metadata(&run).is_err() {
            fsutil::create_private_dir(&run).map_err(|e| std::io::Error::other(e.to_string()))?;
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let path = run.join(format!(".axiom.{:x}{nanos:08x}", std::process::id()));
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        Ok(Self { path })
    }

    fn text(&self) -> String {
        fs::read_to_string(&self.path).unwrap_or_default()
    }
}

impl Drop for FactsFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl Nightly<'_> {
    fn now(&self) -> i64 {
        (self.clock)()
    }

    fn since(&self, started: i64) -> u64 {
        u64::try_from(self.now() - started).unwrap_or(0)
    }

    fn event(&self, kind: &str, fields: &[(&str, serde_json::Value)]) {
        if let Some(history) = self.history {
            history.record(self.logger, self.now(), kind, None, fields);
        }
    }

    fn marker_exists(&self) -> bool {
        fs::symlink_metadata(self.paths.run_marker()).is_ok()
    }

    /// V-204: postponed is neither done nor failed. The nights in a row are
    /// counted; the report names them, and a backup that waits a second night
    /// in a row is an alert (a third night for the others). Returns the count.
    fn note_postponed(&self, name: &str, reason: &str) -> u32 {
        let key = format!("postponed-{name}");
        let nights = crate::streak::bump(self.paths, &key, self.now());
        let alert_from = if name.ends_with("backup") {
            2
        } else {
            crate::streak::ALERT_AFTER
        };
        if nights >= alert_from {
            let (level, text) = crate::streak::level_after(
                self.paths,
                &key,
                self.now(),
                &format!(
                    "The nightly step '{name}' was postponed again: {reason}. Nothing was done in this step."
                ),
                alert_from,
                if name.ends_with("backup") {
                    Why::DataAtRisk
                } else {
                    Why::ActionNeeded("axiom status")
                },
            );
            self.step_notify.notify(
                level,
                &format!("AXIOM nightly step {name} postponed"),
                &text,
                None,
            );
        }
        nights
    }

    /// One step: its exit status and duration are recorded; a failed step
    /// never ends the night.
    fn step(
        &self,
        results: &mut Vec<StepResult>,
        name: &str,
        place: (usize, usize),
        args: &[&str],
        env: &[(String, String)],
        limit: Option<Duration>,
    ) {
        if let Some(signal) = crate::signals::pending() {
            self.logger.warn(&format!(
                "Nightly step '{name}' skipped: received {}.",
                crate::signals::name(signal)
            ));
            // A skipped step is a failed step: the night is never "completed".
            results.push(StepResult {
                name: name.to_owned(),
                status: 128 + signal,
                seconds: 0,
                postponed: 0,
            });
            return;
        }
        // V-150: a full repository check holds what these steps need; they
        // wait quietly and the next night catches up.
        if POSTPONED_BY_REPOSITORY_CHECK.contains(&name)
            && let Some(reason) = crate::repohold::reason(self.paths, &self.zone)
        {
            self.logger
                .info(&format!("Nightly step '{name}' is postponed: {reason}."));
            let nights = self.note_postponed(name, &reason);
            results.push(StepResult {
                name: name.to_owned(),
                status: 0,
                seconds: 0,
                postponed: nights,
            });
            return;
        }
        let started = self.now();
        self.logger.info(&format!("Nightly step '{name}' started."));
        // The step is its own process and draws its own live lines; this
        // process only frames it, and the step continues the run clock.
        let live = self
            .logger
            .section(&format!("Step {}/{}: {name}", place.0, place.1));
        let mut env = env.to_vec();
        if self.logger.style().pretty {
            env.push((
                "AXIOM_UI_EPOCH".to_owned(),
                self.logger.ui_epoch_ms().to_string(),
            ));
        }
        let status = self.steps.run(args, &env, limit);
        let seconds = self.since(started);
        if status != 0
            && let Some(limit) = limit
            && seconds >= limit.as_secs()
        {
            self.logger.warn(&format!(
                "Nightly step '{name}' ran into its time limit of {} and was asked to stop; the next steps run.",
                crate::timefmt::duration(limit.as_secs())
            ));
        }
        if status == 0 {
            live.done();
        } else {
            live.failed(&format!("exit status {status}"));
        }
        results.push(StepResult {
            name: name.to_owned(),
            status,
            seconds,
            postponed: 0,
        });
        self.event(
            "step",
            &[
                ("run", json!(self.logger.run_id().as_str())),
                ("s", json!(name)),
                ("st", json!(status)),
                ("d", json!(seconds)),
            ],
        );
        if status == 0 {
            self.logger
                .info(&format!("Nightly step '{name}' finished successfully."));
        } else {
            self.logger.warn(&format!(
                "Nightly step '{name}' failed with exit status {status}."
            ));
        }
    }

    /// Whether a step runs tonight: its condition holds and `NIGHTLY_SKIP`
    /// does not name it.
    fn wanted(&self, def: &StepDef) -> bool {
        if self.skip.iter().any(|name| name == def.name) {
            return false;
        }
        match def.condition {
            Condition::Always => true,
            Condition::RunMarkerPresent => self.marker_exists(),
            Condition::SnapshotRoot => self.snapshots,
            Condition::AioEnabled => self.aio,
        }
    }

    /// A failed snapshot step is a warning for the night, but it is alerted
    /// at once: the updates run next without a fresh way back. The nightly
    /// run alerts, not the step, so every way to fail is covered.
    fn snapshot_alert(&self, last: &StepResult) {
        if last.name != "snapshot" || last.status == 0 {
            return;
        }
        self.step_notify.notify(
            Level::Alert(Why::DataAtRisk),
            "AXIOM system snapshot failed",
            &format!(
                "Exit status {}, see {}. The updates run now without a fresh way back; 'axiom snapshot list' shows the snapshots.",
                last.status,
                self.paths.log_file().display()
            ),
            None,
        );
    }

    /// V-560: what the tick holds in memory is gone after a reboot, and a
    /// job could run a second time.
    fn reboot_held_back(&self) {
        let text = format!(
            "The schedule state cannot be written, so the server is not rebooted: the night could run a second time afterwards. Check the system disk (full or read-only?), see {}.",
            self.paths.log_file().display()
        );
        self.logger.warn(&text);
        self.step_notify.notify(
            Level::Alert(Why::ActionNeeded("df -h /var/lib/axiom")),
            "AXIOM did not reboot",
            &text,
            None,
        );
    }

    /// True only for a planned-reboot marker that the reboot step of this
    /// run wrote: same boot, created at or after `start`. An older marker
    /// must not turn this run into "reboot pending": that state sends no
    /// message, so the failed steps of every following night would stay
    /// silent (B-044).
    fn reboot_requested(&self, start: i64) -> bool {
        let file = self.paths.planned_reboot_file();
        if !fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file()) {
            return false;
        }
        let (Some(boot), Ok(text)) = (reboot::boot_id(self.paths), fs::read_to_string(&file))
        else {
            return false;
        };
        let value = |key: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix('=')))
        };
        value("boot_id") == Some(boot.as_str())
            && value("created_at")
                .filter(|v| !v.is_empty() && v.len() <= 12 && v.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|v| v.parse::<i64>().ok())
                .is_some_and(|created| created >= start)
    }

    /// Facts for installed versions that changed since the last day (the
    /// monitor records them once a day as `inst` with `ov`, V-136).
    fn installed_changes(&self) -> String {
        let Some(history) = self.history else {
            return String::new();
        };
        let query = crate::history::Query {
            kind: Some("inst".to_owned()),
            since: Some(self.now() - 26 * 3600),
            until: None,
        };
        let text = |event: &crate::history::Event, key: &str| {
            event
                .data
                .get(key)
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        };
        history
            .events(&query)
            .unwrap_or_default()
            .iter()
            .filter_map(|e| {
                let (name, old, new) = (text(e, "component")?, text(e, "ov")?, text(e, "v")?);
                (!(name.contains(['|', '\t', '\n'])
                    || old.contains(['|', '\t', '\n'])
                    || new.contains(['|', '\t', '\n'])))
                .then(|| format!("installed_version\t{name}|{old}|{new}\n"))
            })
            .collect()
    }

    fn stamp(&self) -> String {
        timefmt::format_epoch(self.now(), &self.zone, "%Y-%m-%d %H:%M")
    }

    fn reporter(&self) -> report::Reporter<'_> {
        report::Reporter {
            paths: self.paths,
            locks: self.locks,
            notify: self.notify,
            logger: self.logger,
            zone: &self.zone,
            hostname: self.hostname,
            now: self.now(),
        }
    }

    /// The facts of the steps and what the monitor and the version watcher
    /// add; the state of the offsite copy comes when the message is sent.
    fn all_facts(&self, facts: &str) -> String {
        let mut facts = format!("{facts}{}", self.installed_changes());
        for (subject, text) in alerts::read(self.paths) {
            let clean = |s: &str| s.replace(['\t', '\n', '|'], " ");
            let _ = writeln!(facts, "alert\t{}|{}", clean(&subject), clean(&text));
        }
        for (fact, value) in [
            (
                "monitor_recovered",
                crate::monitor::digest::take(self.paths),
            ),
            (
                "monitor_open",
                crate::monitor::open_summary(self.paths, &self.zone),
            ),
            (
                "alerts_suppressed",
                crate::notify::take_suppressed(self.paths),
            ),
        ] {
            if !value.is_empty() {
                let _ = writeln!(facts, "{fact}\t{value}");
            }
        }
        facts
    }

    /// The message of a good night: it waits for the offsite copy (V-189),
    /// or goes out at once if there is no Pi.
    fn good_message(&self, subject: &str, facts: &str, warning: bool, text: &str, took: &str) {
        let facts = self.all_facts(facts);
        let kept = report::Kept {
            subject: subject.to_owned(),
            facts,
            warning,
            summary: text.to_owned(),
            duration_text: took.to_owned(),
            stamp: self.stamp(),
        };
        let reporter = self.reporter();
        if !reporter.keep(Some(kept.clone())) {
            reporter.send_night(&kept, self.now());
        }
    }

    /// The nightly message; the layout is cosmetic: if it fails or yields
    /// nothing, the plain summary is sent, so a layout error never costs the
    /// night's report.
    fn message(
        &self,
        facts: &str,
        outcome: Outcome,
        summary: &str,
        duration_text: &str,
        failed_steps: u32,
        note: Option<&str>,
    ) -> (String, Option<String>) {
        let stamp = self.stamp();
        let facts = &match crate::offsite::night_state(self.paths, self.now()) {
            Some(state) => format!("{facts}offsite_state\t{state}\n"),
            None => facts.to_owned(),
        };
        let facts = &crate::tidy::fresh(self.paths, self.now())
            .iter()
            .fold(self.all_facts(facts), |all, line| {
                format!("{all}cleaned\t{line}\n")
            });
        let built = layout::compose(&Input {
            facts,
            outcome,
            summary,
            duration_text,
            failed_steps,
            note,
            hostname: self.hostname,
            stamp: &stamp,
        });
        match built {
            Ok(message) if !message.text.is_empty() => (message.text, Some(message.html)),
            _ => {
                self.logger.warn(
                    "Could not build the formatted nightly message; sending the plain summary.",
                );
                let mut text = summary.to_owned();
                for (subject, what) in alerts::read(self.paths) {
                    let _ = write!(text, "\n\n{subject}: {what}");
                }
                (text, None)
            }
        }
    }

    /// V-084: a maintenance run started by hand holds the maintenance lock.
    /// The night waits for it once, here, instead of letting every step fail
    /// on the lock; if the lock stays busy, the night does not run and says
    /// so in one message.
    fn wait_for_maintenance(&self) -> Result<()> {
        if !self.locks.is_held("maintenance") {
            return Ok(());
        }
        let minutes = self.maintenance_wait.as_secs() / 60;
        self.logger.info(&format!(
            "A maintenance run holds the maintenance lock; the night waits for it (at most {minutes} minutes)."
        ));
        let waited = self
            .locks
            .acquire("maintenance", Mode::Exclusive, self.maintenance_wait)?;
        if waited.is_some() {
            self.logger
                .info("The maintenance lock is free; the night starts.");
            return Ok(());
        }
        let text = format!(
            "A maintenance run held the maintenance lock for more than {minutes} minutes, so the night did not run. Nothing was changed. Start it again with 'axiom nightly' when the maintenance is done."
        );
        self.logger.error(&text);
        self.notify.notify(
            Level::Alert(Why::DataAtRisk),
            "AXIOM: the nightly run did not run",
            &text,
            None,
        );
        Err(Error::failure(
            "The nightly run was not started: the maintenance lock was still held after the waiting time.",
        ))
    }

    /// The whole night. `Ok(Status::Failed)` is a failed night whose
    /// messages were sent; the process then exits with status 1.
    ///
    /// # Errors
    /// Another nightly run is active, or the lock cannot be taken.
    pub fn run(&self) -> Result<Status> {
        let started = self.now();
        // Only one nightly run at a time. The probe of `Locks::is_held`
        // holds the lock shared for a moment, hence the short wait.
        let Some(lock) = self.locks.acquire("nightly", Mode::Exclusive, PROBE_WAIT)? else {
            // A second start while the night runs is no incident: the running
            // night does the work (V-159, V-310).
            return Err(Error::busy(
                "Another nightly run is active; this run was not started.",
            ));
        };
        // A duplicate of the lock descriptor stays open in every step: the
        // night stays locked as long as any step lives, even if this process
        // is killed.
        let _inherited = lock.inheritable().ok();
        // A message that still waits goes out before the next one is written.
        self.reporter().step(true);
        alerts::flush(self.paths, self.notify, self.logger);
        self.wait_for_maintenance()?;
        // One message per night: the steps record facts and collect their
        // routine messages here.
        let facts_file = if let Ok(file) = FactsFile::create(self.paths) {
            Some(file)
        } else {
            self.logger
                .warn("No file for the nightly facts; the steps send their own messages.");
            None
        };
        let mut base_env = vec![(
            "AXIOM_NIGHTLY_RUN_ID".to_owned(),
            self.logger.run_id().as_str().to_owned(),
        )];
        if let Some(file) = &facts_file {
            base_env.insert(
                0,
                (
                    "AXIOM_NIGHTLY_FACTS".to_owned(),
                    file.path.display().to_string(),
                ),
            );
        }
        let facts_text = || facts_file.as_ref().map(FactsFile::text).unwrap_or_default();

        self.logger.info("Nightly run started.");
        // V-013: the version of the binary, once per night.
        self.event("ver", &[("v", json!(crate::version()))]);
        let (results, reboot_from) = self.run_steps(&base_env, started);
        let duration = self.since(started);
        let night = self.report(&results, &facts_text(), started, reboot_from);
        let Report {
            status,
            text,
            points,
        } = night;
        alerts::clear(self.paths);
        if status != Status::Ok || points > 0 {
            // Their messages could not wait; the copy is told when it is there.
            let _ = self.reporter().keep(None);
        }
        if state::write(self.paths, self.now(), status.as_str(), duration, &text).is_err() {
            self.logger.warn("Could not record the nightly result.");
        }
        self.event(
            "run",
            &[
                ("run", json!(self.logger.run_id().as_str())),
                ("st", json!(status.as_str())),
                ("d", json!(duration)),
                ("n", json!(results.len())),
            ],
        );
        // Last, so that the archive never delays a step. Not while the machine
        // goes down: what could not be asked then would be no truth (V-715).
        if status != Status::RebootPending {
            (self.after)();
        }
        self.logger
            .info(&format!("Nightly run finished: {}.", status.as_str()));
        Ok(status)
    }

    /// The steps of the night in their order, and since when the reboot
    /// step ran.
    fn run_steps(&self, base_env: &[(String, String)], started: i64) -> (Vec<StepResult>, i64) {
        let mut results = Vec::new();
        let mut reboot_from = self.now();
        let wanted_steps = STEPS.iter().filter(|def| self.wanted(def)).count();
        let mut position = 0;
        for def in STEPS {
            if !self.wanted(&def) {
                continue;
            }
            position += 1;
            // V-460: the backup kept its snapshot of `/` as the way back.
            if def.name == "snapshot" && crate::systemsnap::kept_by_backup(self.paths, started) {
                self.logger
                    .info("No snapshot of its own: the one of the backup stays.");
                continue;
            }
            let place = || (position, wanted_steps);
            if def.name == "recovery" {
                self.logger.warn(
                    "An unfinished run marker exists; recovery runs before the nightly steps.",
                );
            }
            if def.name == "reboot" && crate::tick::state::State::is_unsaved(self.paths) {
                self.reboot_held_back();
                continue;
            }
            // V-740: late in the day nothing begins that restarts.
            let late = matches!(def.name, "updates" | "reboot") && self.too_late_to_restart();
            if late && def.name == "reboot" {
                continue;
            }
            if late {
                self.restarts_put_off();
                let containers = ["updates", "run", "--only", "containers"];
                self.step(
                    &mut results,
                    def.name,
                    place(),
                    &containers,
                    base_env,
                    def.limit,
                );
                continue;
            }
            if def.name == "reboot" {
                // The summary travels with the reboot marker and is sent
                // after the verified restart.
                let mut reboot_env = base_env.to_vec();
                reboot_env.push((
                    "AXIOM_NIGHTLY_SUMMARY".to_owned(),
                    format!("Nightly run: {}", summarize(&results).text),
                ));
                reboot_from = self.now();
                self.step(
                    &mut results,
                    def.name,
                    place(),
                    def.args,
                    &reboot_env,
                    def.limit,
                );
                // The restart it asked for stopped the step itself.
                if let Some(last) = results.last_mut()
                    && last.status == 128 + signal_hook::consts::SIGTERM
                    && self.reboot_requested(reboot_from)
                {
                    self.logger.info("The restart ended the step: done.");
                    last.status = 0;
                }
                continue;
            }
            self.step(
                &mut results,
                def.name,
                place(),
                def.args,
                base_env,
                def.limit,
            );
            if def.name == "snapshot"
                && let Some(last) = results.last()
            {
                self.snapshot_alert(last);
            }
        }
        (results, reboot_from)
    }

    /// Whether the time for restarts is over: from `restart_until` until the
    /// evening.
    fn too_late_to_restart(&self) -> bool {
        let at = |text: &str| crate::timefmt::clock_today(self.now(), &self.zone, text);
        self.restart_until.as_deref().is_some_and(|until| {
            let from = at(until).or_else(|| at("06:00"));
            matches!((from, at("20:00")), (Some(from), Some(to)) if (from..to).contains(&self.now()))
        })
    }

    fn restarts_put_off(&self) {
        let text = "The night is too late for restarts: apt updates and a reboot wait for the next night. If a fix cannot wait, run 'axiom updates run' and 'axiom reboot run'.";
        self.logger.warn(text);
        self.notify.notify(
            Level::Alert(Why::ActionNeeded("axiom updates run")),
            "AXIOM put off the restarts of the night",
            text,
            None,
        );
    }

    /// The message of a night that needs somebody, as an alert.
    fn alert_night(
        &self,
        title: &str,
        facts: &str,
        outcome: Outcome,
        text: &str,
        duration_text: &str,
        failed: u32,
    ) {
        let (body, html) = self.message(facts, outcome, text, duration_text, failed, None);
        self.notify
            .notify(Level::Alert(Why::DataAtRisk), title, &body, html.as_deref());
    }

    /// The first line of the message of the night.
    fn night_text(&self, duration: u64, steps: &str) -> String {
        let mut text = format!(
            "Nightly run took {}. {steps}",
            crate::timefmt::duration(duration)
        );
        if let Some(note) = crate::offsite::pi_version_note(self.paths) {
            text.push(' ');
            text.push_str(&note);
        }
        text
    }

    /// Sends the message of the night.
    fn report(
        &self,
        results: &[StepResult],
        facts: &str,
        started: i64,
        reboot_from: i64,
    ) -> Report {
        let summary = summarize(results);
        let duration = self.since(started);
        let duration_text = format!("took {}", crate::timefmt::duration(duration));
        let mut text = self.night_text(duration, &summary.text);
        let status;
        // V-190: "pending" needs the reboot step to have ended with 0, that
        // is a confirmed `systemctl reboot`; a failed request that left its
        // marker behind is a failed step like any other.
        let reboot_confirmed = results
            .iter()
            .any(|r| r.name == "reboot" && r.status == 0 && r.postponed == 0);
        let reboot_pending_now = reboot_confirmed && self.reboot_requested(reboot_from);
        // V-203: what the night left behind, whatever its steps said.
        let end_findings =
            endstate::findings(self.paths, self.now(), started, results, reboot_pending_now);
        let attention = end_findings
            .iter()
            .map(|f| f.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        // V-234: what the steps had to alert about; a night with such a point
        // is reported as an alert, whatever its steps ended with.
        let points = alerts::read(self.paths).len();
        if reboot_pending_now {
            // Boot recovery reports the summary after the restart.
            status = Status::RebootPending;
            self.logger.info(&format!(
                "Nightly run finished; a reboot is pending. {text}"
            ));
            if summary.failed > 0 || !end_findings.is_empty() || points > 0 {
                // The restart announcement is an info message; failed steps
                // of this night are an alert now, not after the restart.
                let title = if summary.failed > 0 {
                    format!(
                        "AXIOM nightly run finished with {} failed step(s); a reboot is pending",
                        summary.failed
                    )
                } else if end_findings.is_empty() {
                    format!("AXIOM nightly run needs attention ({points}); a reboot is pending")
                } else {
                    "AXIOM nightly run left something behind; a reboot is pending".to_owned()
                };
                if !attention.is_empty() {
                    text.push(' ');
                    text.push_str(&attention);
                }
                self.alert_night(
                    &title,
                    facts,
                    Outcome::Failed,
                    &text,
                    &duration_text,
                    summary.failed,
                );
            }
        } else if summary.failed > 0 {
            status = Status::Failed;
            let title = format!(
                "AXIOM nightly run finished with {} failed step(s)",
                summary.failed
            );
            // What the night left behind (a marker blocks every later run
            // until recovery has looked at it): V-203, with the commands.
            if !attention.is_empty() {
                text.push(' ');
                text.push_str(&attention);
            }
            self.alert_night(
                &title,
                facts,
                Outcome::Failed,
                &text,
                &duration_text,
                summary.failed,
            );
        } else if !end_findings.is_empty() {
            // V-203: every step ended with 0, but the end state is not fine.
            status = Status::Failed;
            text.push(' ');
            text.push_str(&attention);
            let title = format!(
                "AXIOM nightly run ended in a state that needs attention ({})",
                end_findings.len()
            );
            self.alert_night(&title, facts, Outcome::Failed, &text, &duration_text, 0);
        } else if points > 0 {
            status = Status::Ok;
            let title = format!("AXIOM nightly run completed, but needs attention ({points})");
            self.alert_night(&title, facts, Outcome::Warning, &text, &duration_text, 0);
        } else {
            // A warning is not a failed night; the alert went out when the
            // step failed, so the night's message stays in the info room.
            status = Status::Ok;
            let warned = summary.warned > 0;
            let title = if warned {
                "AXIOM nightly run completed with a warning"
            } else {
                "AXIOM nightly run completed"
            };
            self.good_message(title, facts, warned, &text, &duration_text);
        }
        Report {
            status,
            text,
            points,
        }
    }
}

/// Facts for the sample message (`axiom notify nightly-sample`).
const SAMPLE_FACTS: &str = "\
container_counts\t12|3|0|3
container_update\tsearxng|searxng/searxng:latest|692ae226a3d3|2026.12.9|2026.12.17
container_update\tsearxng-valkey|valkey/valkey:alpine|ccaebbf234ae
container_update\twp-valkey|valkey/valkey:alpine|ccaebbf234ae
nextcloud_version\t35.0.2|35.0.3
aio_update\tnextcloud-aio-nextcloud|5f1e2d3c4b5a
aio_update\tnextcloud-aio-apache|9a8b7c6d5e4f
aio_backup\tconfirmed
apt_package\tneedrestart|3.11-1.1~deb13u1|3.11-1.1~deb13u2
app_update\tcalendar|5.0.1
app_update\tdeck|1.16.0
backup_archive\tdebian-server-2026-11-19_23-29
backup_size\t24.00 GB|233.32 MB
backup_duration\t100
backup_bytes\t24000000000|233320000
backup_repository\taio-borg
aio_backup_stats\t1310000000000|510000000|754|1
message\tAXIOM boot recovery completed: example
";

/// The sample message: made-up facts, shown to the operator to judge the
/// layout.
///
/// # Errors
/// Never in practice (the facts are fixed); the layout error otherwise.
pub fn sample(
    hostname: &str,
    stamp: &str,
) -> std::result::Result<layout::Message, layout::LayoutError> {
    layout::compose(&Input {
        facts: SAMPLE_FACTS,
        outcome: Outcome::Ok,
        summary: "Nightly run took 12 min 35 s. backup: ok, 1 min 40 s; updates: ok, 10 min 43 s; reboot: ok, 3 s (sample)",
        duration_text: "took 12 min 35 s (sample)",
        failed_steps: 0,
        note: None,
        hostname,
        stamp,
    })
}

/// The announcement before the restart of the night: the layout with the
/// facts collected so far, or the plain text. Sent at once, not collected.
#[must_use]
pub fn restart_announcement(
    facts: &str,
    summary: Option<&str>,
    note: &str,
    hostname: &str,
    stamp: &str,
) -> (String, Option<String>) {
    let summary = summary
        .filter(|s| !s.is_empty())
        .unwrap_or("Nightly run before the restart.");
    match layout::compose(&Input {
        facts,
        outcome: Outcome::Reboot,
        summary,
        // The title already says it is restarting.
        duration_text: "",
        failed_steps: 0,
        note: Some(note),
        hostname,
        stamp,
    }) {
        Ok(message) if !message.text.is_empty() => (message.text, Some(message.html)),
        _ => (summary.to_owned(), None),
    }
}

#[cfg(test)]
mod tests;
