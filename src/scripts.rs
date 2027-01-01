//! The operator's own scripts (V-268, V-304): every `*.sh` and `*.py` in the
//! folders of `[scripts]` in `config.toml` (default `/opt/scripts`) is a job
//! of the tick, `NAME.sh` the job `NAME`. A header line in the script holds its
//! defaults, `schedule.conf` what the operator changed. They run like the
//! built-in jobs: by schedule, with pause, catch-up, the monitor checks and
//! an alert when they fail.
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
use crate::schedule::{self, Catchup, EXAMPLES};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// The exit status with which a script asks to be started again later.
pub const LATER: i32 = 75;
/// Names in this file of a folder, one per line, are not listed.
pub const IGNORE_FILE: &str = ".axiomignore";
const DEFAULT_TIMEOUT: Duration = Duration::from_hours(1);
const MAX_TIMEOUT: u64 = 86_400;
/// Lines of the output that the evidence of a failure keeps.
const EVIDENCE_LINES: usize = 40;
/// The header stands within the first lines of a script.
const HEADER_LINES: usize = 20;
const HEADER_BYTES: u64 = 8192;
/// Words of `axiom schedule` that a script cannot be called by.
const RESERVED: [&str; 8] = [
    "all", "check", "help", "pause", "reset", "resume", "run", "show",
];

/// One script with the defaults of its header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Definition {
    pub name: String,
    pub file: PathBuf,
    /// The default schedule, `off` without one; `schedule.conf` overrides it.
    pub time: String,
    /// The default catch-up window; `schedule.conf` overrides it.
    pub catchup: String,
    pub timeout: Duration,
    /// Waits while a maintenance run is going on.
    pub when_idle: bool,
    /// Waits like `when_idle` and keeps maintenance out while it runs.
    pub exclusive: bool,
    /// Failed runs in a row before the alert.
    pub alert_after: u64,
}

impl Definition {
    /// How the header says the script stands to maintenance.
    #[must_use]
    pub fn beside(&self) -> crate::tick::conf::Beside {
        use crate::tick::conf::Beside;
        match (self.exclusive, self.when_idle) {
            (true, _) => Beside::Excludes,
            (false, true) => Beside::Waits,
            (false, false) => Beside::Runs,
        }
    }
}

/// A script or a folder that cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The name of the job, or the path of a folder.
    pub name: String,
    pub text: String,
    /// The operator wants it to run: the monitor reports it.
    pub alert: bool,
}

/// What the script folders hold.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub folders: Vec<PathBuf>,
    pub jobs: Vec<Definition>,
    pub problems: Vec<Problem>,
    /// Names the operator hides with [`IGNORE_FILE`].
    pub ignored: BTreeSet<String>,
    /// A folder could not be read: a script that is missing says nothing.
    pub incomplete: bool,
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

/// The value of a header: the defaults of the script `file`.
fn header(name: &str, file: &Path, text: &str) -> std::result::Result<Definition, String> {
    let mut job = Definition {
        name: name.to_owned(),
        file: file.to_owned(),
        time: "off".to_owned(),
        catchup: "0".to_owned(),
        timeout: DEFAULT_TIMEOUT,
        when_idle: false,
        exclusive: false,
        alert_after: 1,
    };
    // A value goes on until the next option: `time=mon 05:00 timeout=2h`.
    let mut options: Vec<(String, String)> = Vec::new();
    for word in text.split_whitespace() {
        if let Some((key, value)) = word.split_once('=') {
            options.push((key.to_owned(), value.to_owned()));
        } else if matches!(word, "when-idle" | "exclusive") {
            options.push((word.to_owned(), String::new()));
        } else if let Some((key, value)) = options.last_mut()
            && !matches!(key.as_str(), "when-idle" | "exclusive")
        {
            value.push(' ');
            value.push_str(word);
        } else {
            return Err(format!("unknown word '{word}'"));
        }
    }
    let mut seen = BTreeSet::new();
    for (key, value) in options {
        if !seen.insert(key.clone()) {
            return Err(format!("{key} is there twice"));
        }
        let value = value.trim().to_lowercase();
        match key.as_str() {
            "time" => {
                schedule::parse(&value).map_err(|_| format!("time: expected {EXAMPLES}"))?;
                job.time = value;
            }
            "catchup" => {
                Catchup::parse(&value).map_err(|_| "catchup must be 0, <N>h, <N>d or any")?;
                job.catchup = value;
            }
            "timeout" => {
                job.timeout =
                    duration(&value).ok_or("timeout must be like 90s, 30m or 2h (at most 24h)")?;
            }
            "alert-after" => {
                job.alert_after = crate::plain::positive(&value, 4)
                    .filter(|n| *n <= 1000)
                    .ok_or("alert-after must be a number from 1 to 1000")?;
            }
            "when-idle" if value.is_empty() => job.when_idle = true,
            "exclusive" if value.is_empty() => job.exclusive = true,
            _ => return Err(format!("unknown option '{key}'")),
        }
    }
    Ok(job)
}

/// The text behind `# axiom:` in the first lines of a script.
fn header_text(file: &Path) -> std::io::Result<Option<String>> {
    let mut bytes = Vec::new();
    fs::File::open(file)?
        .take(HEADER_BYTES)
        .read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let found: Vec<&str> = text
        .lines()
        .take(HEADER_LINES)
        .filter_map(|line| {
            line.strip_prefix('#')?
                .trim_start_matches('#')
                .trim_start()
                .strip_prefix("axiom:")
        })
        .collect();
    Ok((!found.is_empty()).then(|| found.join(" ")))
}

/// The folders of `[scripts]` in a parsed `config.toml`; `None`: not set.
///
/// # Errors
/// Configuration error naming the bad entry.
pub fn folders(table: &toml::Table, shown: &str) -> Result<Option<Vec<PathBuf>>> {
    let Some(section) = table.get("scripts") else {
        return Ok(None);
    };
    let bad = |what: &str| Error::config(format!("{shown}: scripts: {what}"));
    let section = section
        .as_table()
        .ok_or_else(|| bad("must be a table [scripts] with folders = [\"/opt/scripts\"]."))?;
    if let Some(key) = section.keys().find(|k| *k != "folders") {
        return Err(bad(&format!("unknown key {key}.")));
    }
    let Some(list) = section.get("folders") else {
        return Ok(None);
    };
    let list = list
        .as_array()
        .ok_or_else(|| bad("folders must be a list of paths."))?;
    let mut out: Vec<PathBuf> = Vec::new();
    for item in list {
        let folder = item
            .as_str()
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && !p.components().any(|c| c == Component::ParentDir))
            .ok_or_else(|| bad("folders must hold absolute paths without '..'."))?;
        if out.contains(&folder) {
            return Err(bad(&format!("{} is there twice.", folder.display())));
        }
        out.push(folder);
    }
    Ok(Some(out))
}

/// The program that runs a script, by the ending of its name.
fn interpreter(file: &Path) -> Option<&'static str> {
    match file.extension()?.to_str()? {
        "sh" => Some("/bin/bash"),
        "py" => Some("/usr/bin/python3"),
        _ => None,
    }
}

/// Reads one folder into `found`.
fn read_folder(folder: &Path, found: &mut Found) -> std::io::Result<()> {
    let mut files: Vec<PathBuf> = fs::read_dir(folder)?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<std::io::Result<_>>()?;
    files.retain(|file| interpreter(file).is_some() && !file.is_dir());
    files.sort();
    let ignore = match fs::read_to_string(folder.join(IGNORE_FILE)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    let ignore: BTreeSet<&str> = ignore
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    for file in files {
        let name = file
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let whole = file.file_name().unwrap_or_default().to_string_lossy();
        if ignore.contains(whole.as_ref()) {
            found.ignored.insert(name);
            continue;
        }
        let mut problem = |text: String, alert: bool| {
            found.problems.push(Problem {
                name: name.clone(),
                text: format!("{}: {text}", file.display()),
                alert,
            });
        };
        let text = match header_text(&file) {
            Ok(text) => text,
            Err(error) => {
                problem(format!("cannot be read ({error})"), true);
                continue;
            }
        };
        let planned = text.is_some();
        if !valid_name(&name) {
            problem(
                "the name must be 1-32 of a-z, 0-9 and '-', starting with a letter".to_owned(),
                planned,
            );
        } else if crate::tick::conf::spec(&name).is_some() || RESERVED.contains(&name.as_str()) {
            problem("the name is taken by AXIOM itself".to_owned(), planned);
        } else {
            match header(&name, &file, text.as_deref().unwrap_or("")) {
                Ok(job) => found.jobs.push(job),
                Err(error) => problem(format!("bad '# axiom:' line: {error}"), true),
            }
        }
    }
    Ok(())
}

/// The scripts of this machine; no `config.toml` means the default folder.
///
/// # Errors
/// Configuration error if `config.toml` or its table `[scripts]` is bad.
pub fn load(paths: &Paths) -> Result<Found> {
    let config = crate::lists::config_file(paths);
    let configured = if fs::symlink_metadata(&config).is_err() {
        None
    } else {
        let table = crate::lists::read_plain_config(paths)?;
        folders(&table, &config.display().to_string())?
    };
    // Nobody has to have scripts: only a folder that is named must exist.
    let must_exist = configured.is_some();
    let mut found = Found {
        folders: configured.unwrap_or_else(|| vec![paths.scripts_dir()]),
        ..Found::default()
    };
    for folder in found.folders.clone() {
        match read_folder(&folder, &mut found) {
            Err(error) if must_exist || error.kind() != std::io::ErrorKind::NotFound => {
                found.incomplete = true;
                found.problems.push(Problem {
                    name: folder.display().to_string(),
                    text: format!(
                        "the script folder {} cannot be read ({error})",
                        folder.display()
                    ),
                    alert: true,
                });
            }
            _ => {}
        }
    }
    let mut names = BTreeSet::new();
    let twice: BTreeSet<String> = found
        .jobs
        .iter()
        .filter(|job| !names.insert(job.name.clone()))
        .map(|job| job.name.clone())
        .collect();
    for name in twice {
        let files: Vec<String> = found
            .jobs
            .iter()
            .filter(|job| job.name == name)
            .map(|job| job.file.display().to_string())
            .collect();
        found.jobs.retain(|job| job.name != name);
        found.problems.push(Problem {
            text: format!(
                "several scripts have this name, none starts: {}",
                files.join(", ")
            ),
            name,
            alert: true,
        });
    }
    found.jobs.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

/// The names of all scripts that ever ran here.
#[must_use]
pub fn ever_run(paths: &Paths) -> BTreeSet<String> {
    fs::read_dir(paths.state_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter_map(|name| name.strip_prefix("script-state-").map(str::to_owned))
        .filter(|name| valid_name(name))
        .collect()
}

/// Forgets the runs of a script that is gone.
///
/// # Errors
/// The record cannot be removed.
pub fn forget(paths: &Paths, name: &str, now: i64) -> Result<()> {
    crate::jobresult::clear_failure(paths, name, now);
    defer::clear(paths, name);
    let file = state_file(paths, name);
    match fs::remove_file(&file) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(Error::failure(format!(
            "Cannot remove {}: {error}",
            file.display()
        ))),
        _ => Ok(()),
    }
}

/// The script may run as root: it and its directory belong to root and
/// nobody else can write them.
///
/// # Errors
/// Configuration error saying what is wrong.
pub fn check_script(script: &Path, owner: OwnerCheck) -> Result<()> {
    if let Some(folder) = script.parent() {
        fsutil::check_not_writable_by_others(folder, owner)?;
    }
    fsutil::check_not_writable_by_others(script, owner)?;
    if !fs::symlink_metadata(script).is_ok_and(|m| m.is_file()) {
        return Err(Error::config(format!(
            "{} is not a regular file",
            script.display()
        )));
    }
    Ok(())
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
    if defer::mark(env.paths, name, tick.job.as_deref(), env.now) {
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
    let _maintenance = match defer::gate(env.paths, locks, job.beside())? {
        defer::Start::Go(lock) => lock,
        defer::Start::Later(reason) => {
            defer_run(env, name, tick, &reason);
            return Ok(true);
        }
    };
    let script = &job.file;
    if let Err(error) = check_script(script, owner) {
        return Ok(failed(env, job, error.message(), ""));
    }
    let program = interpreter(script).unwrap_or("/bin/bash");
    logger.debug(&format!("Running {}.", script.display()));
    let mut command = Command::new(program, &[&script.to_string_lossy()], job.timeout);
    // The script may call `axiom` itself: that is not this tick job.
    command.env = vec![
        ("AXIOM_TICK_JOB".to_owned(), String::new()),
        ("AXIOM_TICK_NEW_SLOT".to_owned(), String::new()),
        ("AXIOM_JOB".to_owned(), name.to_owned()),
    ];
    command.cwd = script.parent().map(Path::to_owned);
    // Noted while it runs: a restart starts the script anew (V-738).
    if tick.job.as_deref() == Some(name) {
        defer::begin(env.paths, name, env.now);
    }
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
    defer::done(env.paths, name);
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
            Level::Alert(Why::ActionNeeded("axiom schedule")),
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
    let ever = ever_run(paths);
    for job in load(paths).unwrap_or_default().jobs {
        // Never planned and never run: `axiom schedule` lists it.
        if job.time == "off" && !ever.contains(&job.name) {
            continue;
        }
        let _ = writeln!(
            out,
            "{} last run: {}",
            job.name,
            last_run(paths, &job.name, now)
        );
    }
}

/// How the last run of a script ended.
#[must_use]
pub fn last_run(paths: &Paths, name: &str, now: i64) -> String {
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

#[cfg(test)]
mod tests;
