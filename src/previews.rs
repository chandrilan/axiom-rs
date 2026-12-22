//! `axiom previews run` and `axiom previews status`: Nextcloud preview
//! pre-generation. The tick decides when it runs; this module decides only
//! whether it may run right now. A run never starts while a maintenance run
//! is active or unfinished, and only while Nextcloud AIO is ready: stopping
//! or backing up containers must not be disturbed by a long preview job. A
//! run that has to wait is no failure: it asks the tick to start it again.

use crate::defer;
use crate::error::Result;
use crate::exec::{Command, LogOptions, run_or_stop};
use crate::fsutil;
use crate::job::Env;
use crate::lock::{Locks, Mode};
use crate::notify::{Level, Why};
use crate::record::Evidence;
use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

const CONTAINER: &str = "nextcloud-aio-nextcloud";
const RUN_LIMIT: Duration = Duration::from_hours(1);
/// Consecutive failed runs before an alert.
const ALERT_AFTER: u64 = 3;
/// Lines of the `occ` output kept in the evidence file.
const EVIDENCE_LINES: usize = 200;

/// How the tick started this run (the environment of the job).
#[derive(Clone, Debug, Default)]
pub struct Tick {
    /// `AXIOM_TICK_JOB`.
    pub job: Option<String>,
    /// `AXIOM_TICK_NEW_SLOT` is 1.
    pub new_slot: bool,
}

/// The state file: result of the last run, kept for the status and for the
/// failure counter.
fn state_file(env: &Env<'_>) -> PathBuf {
    env.paths.state_dir().join("previews-state")
}

fn read_number(text: &str, key: &str) -> u64 {
    let prefix = format!("{key}=");
    text.lines()
        .find_map(|l| l.strip_prefix(prefix.as_str()))
        .filter(|v| !v.is_empty() && v.len() <= 12 && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

fn read_state(path: &std::path::Path) -> String {
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file()) {
        fs::read_to_string(path).unwrap_or_default()
    } else {
        String::new()
    }
}

/// One run.
pub struct Previews<'a> {
    env: &'a Env<'a>,
    locks: &'a Locks,
    has_docker: bool,
    tick: Tick,
    /// Seconds since the epoch, read again each time.
    clock: &'a dyn Fn() -> i64,
}

impl<'a> Previews<'a> {
    #[must_use]
    pub fn new(
        env: &'a Env<'a>,
        locks: &'a Locks,
        has_docker: bool,
        tick: Tick,
        clock: &'a dyn Fn() -> i64,
    ) -> Self {
        Self {
            env,
            locks,
            has_docker,
            tick,
            clock,
        }
    }

    fn record(&self, status: &str, exit_status: i32, started: i64, failures: u64, alerted: u64) {
        let text = format!(
            "format=1\nstatus={status}\nexit_status={exit_status}\nstarted_at={started}\nfinished_at={}\nfailures={failures}\nalerted={alerted}\n",
            (self.clock)()
        );
        if fsutil::write_atomic(&state_file(self.env), text.as_bytes(), 0o600).is_err() {
            self.env.logger.warn("Cannot record the preview result.");
        }
    }

    /// `Some(reason)` if the job must stay out of the way, `None` if the
    /// system is quiet.
    fn must_wait(&self) -> Option<String> {
        if let Some(reason) = defer::maintenance_wait_reason(self.env.paths, self.locks) {
            return Some(reason);
        }
        if !self.has_docker {
            return Some("docker is not available".to_owned());
        }
        // A degraded AIO (only a service container besides Nextcloud and
        // Apache is unhealthy) does not stop the preview job.
        let state = crate::aio::inspect(self.env.runner, self.env.logger).state;
        if !state.ready() {
            return Some(format!("Nextcloud AIO is not ready ({state})"));
        }
        None
    }

    /// Generates previews now if the system allows it; otherwise the run is
    /// deferred. `Ok(false)`: the generation failed.
    ///
    /// # Errors
    /// The lock file cannot be used.
    #[allow(clippy::too_many_lines)]
    pub fn run(&self) -> Result<bool> {
        let logger = self.env.logger;
        let Some(_lock) = self
            .locks
            .acquire("previews", Mode::Exclusive, Duration::ZERO)?
        else {
            // The tick starts a deferred run again every minute: a long run
            // would otherwise write this line each time.
            logger.debug("Another preview run is active; this run will not start.");
            return Ok(true);
        };
        if let Some(reason) = self.must_wait() {
            let marked = defer::mark(
                self.env.paths,
                "previews",
                self.tick.job.as_deref(),
                self.tick.new_slot,
                (self.clock)(),
            );
            if marked {
                logger.info(&format!(
                    "Preview generation is deferred: {reason}. The tick tries again every minute."
                ));
            } else if self.tick.job.is_some() {
                logger.debug(&format!("Preview generation is still deferred: {reason}."));
            } else {
                logger.info(&format!("Preview generation is skipped: {reason}."));
            }
            return Ok(true);
        }
        defer::clear(self.env.paths, "previews");
        let old = read_state(&state_file(self.env));
        let (mut failures, mut alerted) =
            (read_number(&old, "failures"), read_number(&old, "alerted"));
        let started = (self.clock)();
        logger.info("Generating previews.");
        let command = Command::new(
            "docker",
            &[
                "exec",
                "-u",
                "www-data",
                CONTAINER,
                "php",
                "occ",
                "preview:pre-generate",
            ],
            RUN_LIMIT,
        );
        let output = run_or_stop(self.env.runner, logger, &command, LogOptions::default());
        if output.success() {
            if alerted > 0 {
                self.env.notify.notify(
                    Level::Info,
                    "AXIOM previews recovered",
                    "Preview generation works again.",
                    None,
                );
            }
            self.record("ok", 0, started, 0, 0);
            logger.info("Preview generation finished.");
            return Ok(true);
        }
        let status = output.status_number();
        failures += 1;
        if failures < ALERT_AFTER || alerted > 0 {
            // Below the threshold on purpose, or alerted by an earlier run:
            // not a failure without an alert for the safety net (V-157, V-159).
            crate::notify::note_known_failure();
        }
        if failures >= ALERT_AFTER && alerted == 0 {
            let mut evidence = Evidence::begin(
                &format!(
                    "Preview generation failed {failures} runs in a row (exit status {status})"
                ),
                self.env.logger.run_id().as_str(),
            );
            evidence.add_text(
                "occ output",
                &crate::exec::tail_lines(&output.combined(), EVIDENCE_LINES),
            );
            evidence.add_command(
                self.env.runner,
                "docker ps -a",
                Duration::from_secs(15),
                &["docker", "ps", "-a", "--format", "{{.Names}} {{.Status}}"],
            );
            let raised = self.env.recorder().raise(
                "previews",
                &format!(
                    "Preview generation failed {failures} runs in a row (exit status {status})"
                ),
                Some(evidence),
                None,
            );
            let mut text = String::new();
            let _ = write!(
                text,
                "The last {failures} preview runs failed (last exit status {status}). Check the log for the occ output.{}",
                raised.note()
            );
            // Only a delivered alert counts (V-116): else the next run says
            // it again.
            let channel = self.env.notify.notify(
                Level::Alert(Why::ActionNeeded("axiom previews status")),
                "AXIOM preview generation keeps failing",
                &text,
                None,
            );
            alerted = u64::from(channel != crate::notify::Channel::None);
        }
        self.record("failed", status, started, failures, alerted);
        logger.error(&format!(
            "Preview generation failed (exit status {status})."
        ));
        Ok(false)
    }
}

/// Read-only view for `axiom previews status` and `axiom status`.
pub fn status(paths: &crate::paths::Paths, now: i64, out: &mut dyn Write) {
    let text = read_state(&paths.state_dir().join("previews-state"));
    let status = text
        .lines()
        .find_map(|l| l.strip_prefix("status="))
        .map(str::to_owned);
    match status {
        Some(status) => {
            let finished = read_number(&text, "finished_at");
            let _ = write!(
                out,
                "previews last run: {status}, {} min ago",
                (now - i64::try_from(finished).unwrap_or(0)) / 60
            );
            let failures = read_number(&text, "failures");
            if failures > 0 {
                let _ = write!(out, " ({failures} failed runs in a row)");
            }
            let _ = writeln!(out);
        }
        None => {
            let _ = writeln!(out, "previews last run: none yet");
        }
    }
}

#[cfg(test)]
mod tests;
