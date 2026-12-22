//! The operator's own jobs (V-268): one `[[job]]` table in `config.toml` per
//! job, one script per job in `/opt/scripts`, `NAME.sh` for the job `NAME`.
//! They run like the built-in jobs: by schedule, with pause, catch-up, the
//! monitor check `job:<name>` and an alert when they fail.
//!
//! A script runs as root, so AXIOM starts only a regular file that root owns
//! and nobody else can write. Exit status 75 (`EX_TEMPFAIL`) means "not now":
//! the tick tries again every minute, and nothing counts as failed.

use crate::defer;
use crate::error::{Error, Result};
use crate::exec::{Command, LogOptions, run_or_stop};
use crate::fsutil::{self, OwnerCheck};
use crate::job::Env;
use crate::lock::{Locks, Mode};
use crate::notify::{Channel, Level, Why};
use crate::paths::Paths;
use crate::record::Evidence;
use crate::schedule::{self, EXAMPLES};
use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

/// The exit status with which a script asks to be started again later.
pub const LATER: i32 = 75;
const DEFAULT_TIMEOUT: Duration = Duration::from_hours(1);
const MAX_TIMEOUT: u64 = 86_400;
/// Lines of the output that the evidence of a failure keeps.
const EVIDENCE_LINES: usize = 40;

/// One `[[job]]` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Definition {
    pub name: String,
    /// The default schedule; `schedule.conf` overrides it.
    pub time: String,
    pub timeout: Duration,
    /// Waits while a maintenance run is going on.
    pub when_idle: bool,
    /// Waits like `when_idle` and keeps maintenance out while it runs.
    pub exclusive: bool,
    /// Failed runs in a row before the alert.
    pub alert_after: u64,
}

/// `a-z`, digits and `-`, at most 32 characters, a letter first.
#[must_use]
pub fn valid_name(name: &str) -> bool {
    name.len() <= 32
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn duration(text: &str) -> Option<Duration> {
    let (digits, unit) = crate::plain::split_last(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let unit = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        _ => return None,
    };
    let seconds = digits.parse::<u64>().ok()?.checked_mul(unit)?;
    (1..=MAX_TIMEOUT)
        .contains(&seconds)
        .then(|| Duration::from_secs(seconds))
}

/// The jobs of a parsed `config.toml`.
///
/// # Errors
/// Configuration error naming the first bad entry.
pub fn parse(table: &toml::Table, shown: &str) -> Result<Vec<Definition>> {
    let Some(value) = table.get("job") else {
        return Ok(Vec::new());
    };
    let array = value
        .as_array()
        .ok_or_else(|| Error::config(format!("{shown}: job must be a list of [[job]] tables.")))?;
    let mut out: Vec<Definition> = Vec::new();
    for (index, item) in array.iter().enumerate() {
        let place = format!("{shown}: job[{}]", index + 1);
        let bad = |what: &str| Error::config(format!("{place}: {what}"));
        let item = item.as_table().ok_or_else(|| bad("must be a table."))?;
        if let Some(key) = item.keys().find(|k| {
            !matches!(
                k.as_str(),
                "name" | "time" | "timeout" | "when_idle" | "exclusive" | "alert_after"
            )
        }) {
            return Err(bad(&format!("unknown key {key}.")));
        }
        let name = item
            .get("name")
            .and_then(toml::Value::as_str)
            .filter(|n| valid_name(n))
            .ok_or_else(|| bad("name must be 1-32 of a-z, 0-9 and '-', starting with a letter."))?;
        if crate::tick::conf::spec(name).is_some() || name == "all" {
            return Err(bad(&format!("the name {name} is taken by AXIOM itself.")));
        }
        if out.iter().any(|d| d.name == name) {
            return Err(bad(&format!("duplicate name {name}.")));
        }
        let time = item
            .get("time")
            .and_then(toml::Value::as_str)
            .map(str::to_lowercase)
            .ok_or_else(|| bad("time is missing, for example time = \"every 5m\"."))?;
        schedule::parse(&time).map_err(|_| bad(&format!("time: expected {EXAMPLES}.")))?;
        let timeout = match item.get("timeout") {
            None => DEFAULT_TIMEOUT,
            Some(value) => value.as_str().and_then(duration).ok_or_else(|| {
                bad("timeout must be like \"90s\", \"30m\" or \"2h\" (at most 24h).")
            })?,
        };
        let flag = |key: &str| match item.get(key) {
            None => Ok(false),
            Some(value) => value
                .as_bool()
                .ok_or_else(|| bad(&format!("{key} must be true or false."))),
        };
        let alert_after = match item.get("alert_after") {
            None => 1,
            Some(value) => value
                .as_integer()
                .and_then(|n| u64::try_from(n).ok())
                .filter(|n| (1..=1000).contains(n))
                .ok_or_else(|| bad("alert_after must be a number from 1 to 1000."))?,
        };
        out.push(Definition {
            name: name.to_owned(),
            time,
            timeout,
            when_idle: flag("when_idle")?,
            exclusive: flag("exclusive")?,
            alert_after,
        });
    }
    Ok(out)
}

/// The jobs of this machine; no `config.toml` means none.
///
/// # Errors
/// Configuration error if the file or one of its `[[job]]` tables is bad.
pub fn load(paths: &Paths) -> Result<Vec<Definition>> {
    let file = crate::lists::config_file(paths);
    if fs::symlink_metadata(&file).is_err() {
        return Ok(Vec::new());
    }
    let table = crate::lists::read_plain_config(paths)?;
    parse(&table, &file.display().to_string())
}

/// The script of a job.
#[must_use]
pub fn file(paths: &Paths, name: &str) -> PathBuf {
    paths.scripts_dir().join(format!("{name}.sh"))
}

/// The script may run as root: it and its directory belong to root and
/// nobody else can write them.
///
/// # Errors
/// Configuration error saying what is wrong.
pub fn check_script(paths: &Paths, name: &str, owner: OwnerCheck) -> Result<PathBuf> {
    let script = file(paths, name);
    fsutil::check_not_writable_by_others(&paths.scripts_dir(), owner)?;
    fsutil::check_not_writable_by_others(&script, owner)?;
    if !fs::symlink_metadata(&script).is_ok_and(|m| m.is_file()) {
        return Err(Error::config(format!(
            "{} is not a regular file",
            script.display()
        )));
    }
    Ok(script)
}

fn state_file(paths: &Paths, name: &str) -> PathBuf {
    paths.state_dir().join(format!("script-state-{name}"))
}

/// What the tick says about a run it started.
#[derive(Clone, Debug, Default)]
pub struct Tick {
    /// `AXIOM_TICK_JOB`.
    pub job: Option<String>,
    /// `AXIOM_TICK_NEW_SLOT`: a regular slot, not a retry of a deferral.
    pub new_slot: bool,
}

fn defer_run(env: &Env<'_>, name: &str, tick: &Tick, reason: &str) {
    let logger = env.logger;
    if defer::mark(env.paths, name, tick.job.as_deref(), tick.new_slot, env.now) {
        logger.info(&format!(
            "Job {name} is deferred: {reason}. The tick tries again every minute."
        ));
    } else if tick.job.is_some() {
        logger.debug(&format!("Job {name} is still deferred: {reason}."));
    } else {
        logger.info(&format!("Job {name} is skipped: {reason}."));
    }
}

/// Runs the script of a job now, if the system allows it. `Ok(false)`: the
/// script failed.
///
/// # Errors
/// A lock file cannot be used.
pub fn run(
    env: &Env<'_>,
    locks: &Locks,
    job: &Definition,
    tick: &Tick,
    owner: OwnerCheck,
) -> Result<bool> {
    let name = job.name.as_str();
    let logger = env.logger;
    let Some(_own) = locks.acquire(&format!("script-{name}"), Mode::Exclusive, Duration::ZERO)?
    else {
        logger.debug(&format!("Job {name} is running already."));
        return Ok(true);
    };
    if (job.when_idle || job.exclusive)
        && let Some(reason) = defer::maintenance_wait_reason(env.paths, locks)
    {
        defer_run(env, name, tick, &reason);
        return Ok(true);
    }
    let _maintenance = if job.exclusive {
        let Some(lock) = locks.maintenance()? else {
            defer_run(env, name, tick, "a maintenance run is active");
            return Ok(true);
        };
        Some(lock)
    } else {
        None
    };
    let script = match check_script(env.paths, name, owner) {
        Ok(script) => script,
        Err(error) => return Ok(failed(env, job, error.message(), "")),
    };
    logger.debug(&format!("Running {}.", script.display()));
    let mut command = Command::new("/bin/bash", &[&script.to_string_lossy()], job.timeout);
    // The script may call `axiom` itself: that is not this tick job.
    command.env = vec![
        ("AXIOM_TICK_JOB".to_owned(), String::new()),
        ("AXIOM_TICK_NEW_SLOT".to_owned(), String::new()),
        ("AXIOM_JOB".to_owned(), name.to_owned()),
    ];
    command.cwd = Some(env.paths.scripts_dir());
    let output = run_or_stop(
        env.runner,
        logger,
        &command,
        LogOptions {
            expected: &[LATER],
            quiet_ok: true,
        },
    );
    if output.status_number() == LATER {
        defer_run(env, name, tick, "the script asks for a later start");
        return Ok(true);
    }
    defer::clear(env.paths, name);
    if output.success() {
        succeeded(env, name);
        return Ok(true);
    }
    let what = format!("exit status {}", output.status_number());
    Ok(failed(env, job, &what, &output.combined()))
}

fn record(env: &Env<'_>, name: &str, status: &str, failures: u64, alerted: bool) {
    let text = format!(
        "format=1\nstatus={status}\nfinished_at={}\nfailures={failures}\nalerted={}\n",
        env.now,
        u8::from(alerted)
    );
    if fsutil::write_atomic(&state_file(env.paths, name), text.as_bytes(), 0o600).is_err() {
        env.logger
            .warn(&format!("Cannot record the result of job {name}."));
    }
}

fn counters(paths: &Paths, name: &str) -> (u64, bool) {
    let text = fs::read_to_string(state_file(paths, name)).unwrap_or_default();
    let number = |key: &str| {
        crate::kv::field(&text, key)
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0)
    };
    (number("failures"), number("alerted") > 0)
}

fn succeeded(env: &Env<'_>, name: &str) {
    if counters(env.paths, name).1 {
        env.notify.notify(
            Level::Info,
            &format!("AXIOM job {name} recovered"),
            &format!("The script of the job {name} works again."),
            None,
        );
    }
    record(env, name, "ok", 0, false);
}

/// Counts the failure and alerts once per streak. Always `false`.
fn failed(env: &Env<'_>, job: &Definition, what: &str, output: &str) -> bool {
    let name = job.name.as_str();
    let (failures, mut alerted) = counters(env.paths, name);
    let failures = failures + 1;
    if failures < job.alert_after || alerted {
        // Below the threshold on purpose, or alerted by an earlier run: not
        // a failure without an alert for the safety net (V-157, V-159).
        crate::notify::note_known_failure();
    } else {
        let reason = format!("Job {name} failed {failures} runs in a row ({what})");
        let mut evidence = Evidence::begin(&reason, env.logger.run_id().as_str());
        evidence.add_text(
            "script output",
            &crate::exec::tail_lines(output, EVIDENCE_LINES),
        );
        let raised = env.recorder().raise(name, &reason, Some(evidence), None);
        // Only a delivered alert counts (V-116): else the next run says it
        // again.
        alerted = env.notify.notify(
            Level::Alert(Why::ActionNeeded("axiom job list")),
            &format!("AXIOM job {name} is failing"),
            &format!("{reason}. The log has its output.{}", raised.note()),
            None,
        ) != Channel::None;
    }
    record(env, name, "failed", failures, alerted);
    env.logger.error(&format!("Job {name} failed ({what})."));
    false
}

/// The last run of every job, for `axiom status`.
pub fn status(paths: &Paths, now: i64, out: &mut dyn Write) {
    for job in load(paths).unwrap_or_default() {
        let _ = writeln!(
            out,
            "{} last run: {}",
            job.name,
            last_run(paths, &job.name, now)
        );
    }
}

fn last_run(paths: &Paths, name: &str, now: i64) -> String {
    let text = fs::read_to_string(state_file(paths, name)).unwrap_or_default();
    let Some(status) = crate::kv::field(&text, "status") else {
        return "none yet".to_owned();
    };
    let finished = crate::kv::field(&text, "finished_at")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(0);
    let mut line = format!("{status}, {} min ago", (now - finished).max(0) / 60);
    let failures = counters(paths, name).0;
    if failures > 0 {
        let _ = write!(line, " ({failures} failed runs in a row)");
    }
    line
}

/// `axiom job list`: every job with its script and its last run.
///
/// # Errors
/// Configuration error for a bad `[[job]]` table.
pub fn list(paths: &Paths, now: i64, owner: OwnerCheck, out: &mut dyn Write) -> Result<()> {
    let jobs = load(paths)?;
    if jobs.is_empty() {
        writeln!(
            out,
            "No own jobs: add [[job]] tables to config.toml (see docs/konfiguration.md)."
        )?;
    }
    for job in jobs {
        let script = match check_script(paths, &job.name, owner) {
            Ok(script) => script.display().to_string(),
            Err(error) => format!("NOT STARTABLE: {}", error.message()),
        };
        writeln!(
            out,
            "{:<16} {:<20} {}\n{:<16} last run: {}",
            job.name,
            job.time,
            script,
            "",
            last_run(paths, &job.name, now)
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
