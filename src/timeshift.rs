//! Timeshift: one system snapshot per night, after the backup and before the
//! updates, as the way back after a broken update.
//!
//! AXIOM owns the Timeshift configuration (`config`): Timeshift schedules
//! nothing itself. Timeshift never removes a snapshot that has a comment and
//! `--delete` always exits 0, so AXIOM removes its own snapshots itself and
//! checks every deletion on disk.

mod config;
mod remove;
mod status;

#[cfg(test)]
mod tests;

pub use config::{SetupMode, deviations, restore, setup};
pub use remove::remove_incomplete;
pub use status::status;

use crate::config::Config;
use crate::error::{Error, Result};
use crate::exec::{
    Attempt, Command, LogOptions, Output, Status, retry_growing, run_logged, stopped_reason,
};
use crate::job::Env;
use crate::lock::MaintenanceLock;
use crate::paths::Paths;
use crate::record::Evidence;
use crate::storage;
use jiff::civil::Weekday;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The last snapshot that was made and checked.
pub(crate) const MARKER: &str = "last-successful-snapshot";
/// Comment prefix of AXIOM's snapshots.
pub const COMMENT_PREFIX: &str = "axiom nightly";
/// Default of `TIMESHIFT_CREATE_LIMIT_MINUTES`.
const CREATE_LIMIT_MINUTES: u64 = 60;
const DELETE_LIMIT: Duration = Duration::from_mins(30);
const LIST_LIMIT: Duration = Duration::from_mins(5);
/// Pauses before the second, third and fourth attempt of `timeshift --create`
/// (V-115): a crash or a failure is tried again with a growing pause.
const CREATE_PAUSES: [Duration; 3] = [
    Duration::from_mins(1),
    Duration::from_mins(5),
    Duration::from_mins(15),
];
const KERNEL_LOG_LIMIT: Duration = Duration::from_secs(30);
/// Kernel lines kept in the evidence of a crash.
const KERNEL_LINES_SHOWN: usize = 40;

const KEEP_DAILY_DEFAULT: u32 = 3;
const KEEP_WEEKLY_DEFAULT: u32 = 0;
const MIN_FREE_GIB_DEFAULT: u64 = 20;

/// The settings of the Timeshift job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// `TIMESHIFT_ENABLED`; `None` = on if Timeshift is installed and set up.
    pub enabled: Option<bool>,
    /// `TIMESHIFT_MODE = "rsync"`: stay with rsync also on a Btrfs system.
    pub rsync_only: bool,
    /// Daily snapshots kept (at least 1).
    pub keep_daily: u32,
    /// Weekly snapshots kept (0 = none; Sundays are like other days).
    pub keep_weekly: u32,
    pub snapshot_dir: PathBuf,
    pub min_free_gib: u64,
    /// Pauses before the second, third, … attempt of `timeshift --create`
    /// (`TIMESHIFT_RETRY_PAUSES`, V-115).
    pub retry_pauses: Vec<Duration>,
    /// How long `timeshift --create` may run (`TIMESHIFT_CREATE_LIMIT_MINUTES`,
    /// 5-360, V-119).
    pub create_limit: Duration,
}

/// Reads a plan of pauses: seconds separated by commas, at most six, each
/// between 1 and 7200; anything else counts as unset.
#[must_use]
pub fn parse_pauses(text: &str) -> Option<Vec<Duration>> {
    let pauses: Option<Vec<Duration>> = text
        .split(',')
        .map(|part| {
            part.trim()
                .parse::<u64>()
                .ok()
                .filter(|s| (1..=7200).contains(s))
                .map(Duration::from_secs)
        })
        .collect();
    pauses.filter(|p| !p.is_empty() && p.len() <= 6)
}

impl Settings {
    /// Reads the settings; a value below its range counts as unset, one above
    /// as the largest: a typing error must never remove more snapshots than
    /// meant (`config validate` names both, V-260).
    #[must_use]
    pub fn from_config(config: &Config, paths: &Paths) -> Self {
        let number = |key: &str| config.ranged(key).ok().flatten();
        let count = |key: &str| {
            let (low, high) = crate::config::range(key);
            config
                .integer(key)
                .filter(|v| *v >= low)
                .and_then(|v| u32::try_from(v.min(high)).ok())
        };
        Self {
            enabled: config.flag("TIMESHIFT_ENABLED"),
            rsync_only: config.text("TIMESHIFT_MODE") == Some("rsync"),
            keep_daily: count("TIMESHIFT_KEEP_DAILY").unwrap_or(KEEP_DAILY_DEFAULT),
            keep_weekly: count("TIMESHIFT_KEEP_WEEKLY").unwrap_or(KEEP_WEEKLY_DEFAULT),
            snapshot_dir: config.text("TIMESHIFT_SNAPSHOT_DIR").map_or_else(
                || paths.backup_mount().join("timeshift/snapshots"),
                PathBuf::from,
            ),
            min_free_gib: number("TIMESHIFT_MIN_FREE_GIB").unwrap_or(MIN_FREE_GIB_DEFAULT),
            retry_pauses: config
                .text("TIMESHIFT_RETRY_PAUSES")
                .and_then(parse_pauses)
                .unwrap_or_else(|| CREATE_PAUSES.to_vec()),
            create_limit: Duration::from_mins(
                number("TIMESHIFT_CREATE_LIMIT_MINUTES").unwrap_or(CREATE_LIMIT_MINUTES),
            ),
        }
    }

    /// The defaults (tests, and the shape of the configuration schema).
    #[must_use]
    pub fn defaults(paths: &Paths) -> Self {
        Self {
            enabled: None,
            rsync_only: false,
            keep_daily: KEEP_DAILY_DEFAULT,
            keep_weekly: KEEP_WEEKLY_DEFAULT,
            snapshot_dir: paths.backup_mount().join("timeshift/snapshots"),
            min_free_gib: MIN_FREE_GIB_DEFAULT,
            retry_pauses: CREATE_PAUSES.to_vec(),
            create_limit: Duration::from_mins(CREATE_LIMIT_MINUTES),
        }
    }

    /// Whether the nightly step runs: `TIMESHIFT_ENABLED`, else Timeshift is
    /// installed (`installed`) **and** set up (its configuration exists).
    #[must_use]
    pub fn enabled(&self, paths: &Paths, installed: bool) -> bool {
        self.enabled
            .unwrap_or_else(|| installed && paths.timeshift_conf().is_file())
    }
}

/// The system disk, if Timeshift is to use its Btrfs mode (V-383).
pub(crate) fn layout(env: &Env<'_>, settings: &Settings) -> Option<crate::btrfs::Root> {
    if settings.rsync_only {
        None
    } else {
        crate::btrfs::root_layout(env.runner)
    }
}

/// The snapshots in the table of `timeshift --list`. In Btrfs mode they are
/// subvolumes on a disk that is only mounted while Timeshift runs.
#[must_use]
pub fn parse_list(text: &str) -> Vec<Snapshot> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            words.next()?.parse::<u32>().ok()?;
            let name = words.find(|w| *w != ">").filter(|w| is_snapshot_name(w))?;
            let mut tags = Vec::new();
            let mut comment = Vec::new();
            for word in words {
                match word {
                    "O" | "B" | "H" | "M" if comment.is_empty() => {}
                    "D" if comment.is_empty() => tags.push("daily"),
                    "W" if comment.is_empty() => tags.push("weekly"),
                    other => comment.push(other),
                }
            }
            Some(Snapshot {
                name: name.to_owned(),
                comment: comment.join(" "),
                tags: tags.join(" "),
                complete: true,
            })
        })
        .collect()
}

/// The snapshots, wherever this mode keeps them.
pub(crate) fn snapshots(
    env: &Env<'_>,
    settings: &Settings,
    btrfs: bool,
) -> std::io::Result<Vec<Snapshot>> {
    if !btrfs {
        return read_snapshots(&settings.snapshot_dir);
    }
    let list = Command::new("timeshift", &["--list", "--scripted"], LIST_LIMIT);
    let output = env
        .runner
        .run(&list)
        .map_err(|e| std::io::Error::other(e.message().to_owned()))?;
    let found = parse_list(&output.stdout);
    // Status 1 is what an empty list ends with.
    match status_number(&output) {
        0 => Ok(found),
        1 if found.is_empty() && output.stdout.contains("Status : OK") => Ok(found),
        code => Err(std::io::Error::other(format!(
            "timeshift --list ended with status {code}"
        ))),
    }
}

/// One snapshot as found on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// `YYYY-MM-DD_HH-MM-SS`, local time.
    pub name: String,
    pub comment: String,
    pub tags: String,
    /// Whether Timeshift finished it: its `info.json` exists and parses. A
    /// crashed or interrupted run leaves a directory without one; Timeshift
    /// itself does not list such a directory.
    pub complete: bool,
}

impl Snapshot {
    /// Whether AXIOM took this snapshot.
    #[must_use]
    pub fn is_axiom(&self) -> bool {
        self.comment.starts_with(&format!("{COMMENT_PREFIX} "))
    }
}

/// A name of the form `YYYY-MM-DD_HH-MM-SS`.
pub(crate) fn is_snapshot_name(name: &str) -> bool {
    let shape = b"dddd-dd-dd_dd-dd-dd";
    name.len() == shape.len()
        && name.bytes().zip(shape).all(|(c, s)| match s {
            b'd' => c.is_ascii_digit(),
            other => c == *other,
        })
}

/// Text of a JSON value as `jq -r` prints it after `// ""`.
pub(crate) fn json_text(value: Option<&serde_json::Value>) -> String {
    match value {
        None | Some(serde_json::Value::Null | serde_json::Value::Bool(false)) => String::new(),
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    }
}

/// The snapshots in `dir` with comment and tags from their `info.json`,
/// oldest first.
///
/// # Errors
/// Fails if the directory cannot be read.
pub fn read_snapshots(dir: &Path) -> std::io::Result<Vec<Snapshot>> {
    let mut names: Vec<String> = fs::read_dir(dir)?
        .filter_map(std::result::Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| is_snapshot_name(n))
        .collect();
    names.sort();
    Ok(names
        .into_iter()
        .map(|name| {
            let info: Option<serde_json::Value> =
                fs::read_to_string(dir.join(&name).join("info.json"))
                    .ok()
                    .and_then(|text| serde_json::from_str(&text).ok());
            let field = |key: &str| {
                info.as_ref()
                    .map(|v| json_text(v.get(key)))
                    .unwrap_or_default()
            };
            Snapshot {
                comment: field("comments"),
                tags: field("tags"),
                complete: info.is_some(),
                name,
            }
        })
        .collect())
}

/// Exit code as the Bash version sees it.
fn status_number(output: &Output) -> i32 {
    match output.status {
        Status::Exited(code) => code,
        Status::TimedOut => 124,
        Status::Yielded => 75,
        Status::Signaled(signal) => 128 + signal,
    }
}

/// How a failed step is reported.
struct Failure<'a> {
    env: &'a Env<'a>,
    /// The snapshot that was created before the failure, if any.
    created: Option<String>,
    /// Kernel messages around a crash of `timeshift --create`, if any.
    kernel: Option<&'a str>,
}

impl Failure<'_> {
    /// Evidence, incident, then a fact (nightly) or an alert; the error is
    /// what the caller returns.
    fn fail(&self, reason: &str) -> Error {
        let env = self.env;
        let mut reason = reason.to_owned();
        let mut consequence = "The system has no fresh way back for the next update.";
        if let Some(name) = &self.created {
            reason = format!("the snapshot {name} was created, but the cleanup failed: {reason}");
            consequence = "The new snapshot is a way back; older AXIOM snapshots were not removed and take space.";
        }
        let title = format!("Timeshift snapshot failed: {reason}");
        let mut evidence = Evidence::begin(&title, env.logger.run_id().as_str());
        evidence.add_system_state(env.runner, None, &[env.paths.backup_mount().as_path()]);
        if let Some(kernel) = self.kernel {
            evidence.add_text("kernel messages around the crash", kernel);
        }
        let recorder = env.recorder();
        let file = recorder.keep_evidence("timeshift-snapshot", evidence);
        let details = file.map(|f| format!("evidence: {}", f.display()));
        recorder.note_incident("timeshift-snapshot", &title, details.as_deref());
        if env.facts.active() {
            env.facts.add(env.logger, "timeshift_warning", &reason);
        } else {
            // V-157: one failed night is a line in the report; the second in a row is an alert.
            let (urgency, text) = crate::streak::level_after(
                env.paths,
                "timeshift-failed",
                env.now,
                &format!("{} {consequence}", crate::error::sentence(&reason)),
                2,
                crate::notify::Why::DataAtRisk,
            );
            env.notify
                .notify(urgency, "AXIOM: Timeshift snapshot failed", &text, None);
        }
        Error::failure(title)
    }
}

/// Mounts `/run/timeshift/<pid>/backup` whose process no longer exists: what
/// a crashed Timeshift leaves behind (V-112).
#[must_use]
pub fn stale_mounts(paths: &Paths) -> Vec<String> {
    let mounts = fs::read_to_string(paths.proc_dir().join("mounts")).unwrap_or_default();
    mounts
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1))
        .filter_map(|point| {
            let pid = point
                .strip_prefix("/run/timeshift/")?
                .strip_suffix("/backup")?;
            let alive = !pid.is_empty()
                && pid.bytes().all(|b| b.is_ascii_digit())
                && paths.proc_dir().join(pid).is_dir();
            (!alive).then(|| point.to_owned())
        })
        .collect()
}

/// Lets go of the mounts a crashed Timeshift left behind, so that they do
/// not disturb the new snapshot; every one is reported as a quiet incident.
fn release_stale_mounts(env: &Env<'_>) {
    for mount in stale_mounts(env.paths) {
        let released = env
            .runner
            .run(&Command::new(
                "umount",
                &["--", &mount],
                Duration::from_mins(1),
            ))
            .is_ok_and(|o| o.success());
        let text = if released {
            format!("a mount left behind by a crashed Timeshift run was released: {mount}")
        } else {
            format!("a mount left behind by a crashed Timeshift run could not be released: {mount}")
        };
        env.logger.warn(&text);
        env.recorder()
            .note_incident("timeshift-stale-mount", &text, None);
    }
}

/// `axiom timeshift snapshot` (the nightly step; also by hand).
///
/// The caller holds the maintenance lock (`_lock`); without it, no job may
/// change the system.
///
/// # Errors
/// The failure after evidence, incident and message were written.
pub fn snapshot(env: &Env<'_>, settings: &Settings, lock: &MaintenanceLock) -> Result<()> {
    snapshot_pausing(env, settings, lock, std::thread::sleep)
}

/// [`snapshot`] with the pause between a crash and the new attempt injected.
fn snapshot_pausing(
    env: &Env<'_>,
    settings: &Settings,
    lock: &MaintenanceLock,
    sleep: impl FnMut(Duration),
) -> Result<()> {
    let comment = format!("{COMMENT_PREFIX} {}", env.comment_run_id());
    let sunday = jiff::Timestamp::from_second(env.now)
        .is_ok_and(|t| t.to_zoned_datetime(env.zone.clone()).weekday() == Weekday::Sunday);
    // Sunday: one snapshot carries the daily and the weekly tag, unless no
    // weekly ones are kept.
    let tags = if sunday && settings.keep_weekly != 0 {
        "D,W"
    } else {
        "D"
    };
    let failure = |created: Option<String>| Failure {
        env,
        created,
        kernel: None,
    };
    let root = layout(env, settings);
    if let Some(root) = &root {
        config::follow_layout(env, settings, root, lock)
            .map_err(|e| failure(None).fail(e.message()))?;
    }
    let btrfs = root.is_some();
    // Btrfs snapshots lie on the system disk.
    let mount = if btrfs {
        env.paths.root().to_path_buf()
    } else {
        env.paths.backup_mount()
    };
    if !btrfs && let Err(message) = storage::require_mountpoint(env.runner, &mount) {
        env.logger.error(&message);
        return Err(failure(None).fail(&format!(
            "the backup disk {} is not mounted",
            mount.display()
        )));
    }
    let minimum_kib = settings.min_free_gib.saturating_mul(1_048_576);
    if let Err(message) = storage::require_available_space(env.runner, &mount, minimum_kib, 10_000)
    {
        env.logger.error(&message);
        return Err(failure(None).fail(&format!(
            "less than {} GiB free on {} (TIMESHIFT_MIN_FREE_GIB)",
            settings.min_free_gib,
            mount.display()
        )));
    }
    release_stale_mounts(env);
    env.logger
        .info(&format!("Creating a Timeshift snapshot (tags {tags})."));
    let create = Command::new(
        "timeshift",
        &[
            "--create",
            "--scripted",
            "--tags",
            tags,
            "--comments",
            &comment,
        ],
        settings.create_limit,
    );
    // The system disk needs no look whether it is mounted.
    let disk = (!btrfs).then_some(mount.as_path());
    let output = create_with_retries(
        env,
        settings,
        disk.unwrap_or(&mount),
        disk.is_some(),
        &create,
        sleep,
    )?;
    if let Some(reason) = stopped_reason(settings.create_limit, &output) {
        return Err(failure(None).fail(&format!("timeshift --create {reason}")));
    }
    let code = status_number(&output);
    if code != 0 {
        return Err(failure(None).fail(&format!("timeshift --create ended with status {code}")));
    }
    // Status 0 is checked on disk: the snapshot with this run's comment must exist.
    let Ok(snapshots) = snapshots(env, settings, btrfs) else {
        return Err(failure(None).fail("the snapshot directory cannot be read after the snapshot"));
    };
    let Some(created) = snapshots
        .iter()
        .rfind(|s| s.complete && s.comment == comment)
    else {
        return Err(failure(None).fail(&format!(
            "timeshift --create reported success, but no snapshot with the comment '{comment}' exists"
        )));
    };
    let name = created.name.clone();
    env.facts.add(env.logger, "timeshift_snapshot", &name);
    env.logger.info(&format!(
        "Timeshift snapshot {name} created in {}s.",
        output.elapsed.as_secs()
    ));
    // The monitor cannot look into a Btrfs that is not mounted.
    let marker = format!("name={name}\nfinished_at={}\n", env.now);
    if let Err(error) = crate::fsutil::write_atomic(
        &env.paths.state_dir().join(MARKER),
        marker.as_bytes(),
        0o600,
    ) {
        env.logger.warn(error.message());
    }
    prune(env, settings, btrfs, &snapshots, &name)
}

/// Runs `timeshift --create` and tries again after a failure (V-115): a crash
/// (a signal long before the time limit) or a status other than 0 is not a
/// verdict on the system; Timeshift once crashed in a `GLib` thread although
/// the disk was fine. Up to four attempts with growing pauses
/// ([`CREATE_PAUSES`]); before every new attempt the mount and the free space
/// are checked again. A timeout, a full disk or a start error are final. The
/// kernel messages of a crash are kept as evidence; only the last failure is
/// an error.
#[allow(clippy::too_many_lines)]
fn create_with_retries(
    env: &Env<'_>,
    settings: &Settings,
    mount: &Path,
    separate: bool,
    create: &Command,
    sleep: impl FnMut(Duration),
) -> Result<Output> {
    let minimum_kib = settings.min_free_gib.saturating_mul(1_048_576);
    let mut kernel_log: Option<String> = None;
    let mut problems: Vec<String> = Vec::new();
    let mut tried = 0;
    let attempted = retry_growing(&settings.retry_pauses, sleep, |number| {
        tried = number;
        if number > 1 {
            // The disk may be the reason: look again before the new attempt.
            let disk = if separate {
                storage::require_mountpoint(env.runner, mount)
            } else {
                Ok(())
            }
            .and_then(|()| {
                storage::require_available_space(env.runner, mount, minimum_kib, 10_000)
            });
            if let Err(message) = disk {
                env.logger.error(&message);
                let reason = format!(
                    "the backup disk {} has a problem before attempt {number} ({})",
                    mount.display(),
                    problems.join("; ")
                );
                return Attempt::Abort(Err((
                    true,
                    Failure {
                        env,
                        created: None,
                        kernel: kernel_log.as_deref(),
                    }
                    .fail(&reason),
                )));
            }
        }
        let out = match run_logged(env.runner, env.logger, create, LogOptions::default()) {
            Err(error) => return Attempt::Abort(Err((false, error))),
            Ok(out) => out,
        };
        let crashed =
            matches!(out.status, Status::Signaled(_)) && out.elapsed < settings.create_limit;
        let problem = match out.status {
            Status::Signaled(signal) if crashed => Some(format!(
                "timeshift --create crashed with {} after {}s",
                signal_name(signal),
                out.elapsed.as_secs()
            )),
            Status::Exited(code)
                if code != 0 && stopped_reason(settings.create_limit, &out).is_none() =>
            {
                Some(format!(
                    "timeshift --create ended with status {code} after {}s",
                    out.elapsed.as_secs()
                ))
            }
            _ => None,
        };
        let Some(problem) = problem else {
            return if stopped_reason(settings.create_limit, &out).is_some() || out.success() {
                // done, or a timeout: the caller names it
                Attempt::Done(Ok(out))
            } else {
                Attempt::Abort(Ok(out))
            };
        };
        let disk_full = {
            let text = out.combined().to_ascii_lowercase();
            text.contains("no space left") || text.contains("not enough space")
        };
        if crashed {
            kernel_log = Some(kernel_excerpt(env));
        }
        problems.push(problem.clone());
        if disk_full {
            return Attempt::Abort(Ok(out));
        }
        env.logger.warn(&format!("{problem}; trying again."));
        Attempt::Retry(Ok(out))
    });
    let output = attempted.map_err(|(reported, e)| {
        // A failure that was already reported comes back unchanged.
        if reported {
            e
        } else {
            Failure {
                env,
                created: None,
                kernel: None,
            }
            .fail(&format!("timeshift --create could not start: {e}"))
        }
    })?;
    let worked = output.success();
    if worked && tried > 1 {
        let note = format!(
            "{}; attempt {tried} worked",
            problems.last().map_or("", String::as_str)
        );
        if env.facts.active() {
            env.facts.add(env.logger, "timeshift_warning", &note);
        }
        let kind = if problems.iter().any(|p| p.contains("crashed")) {
            "timeshift-crash"
        } else {
            "timeshift-retry"
        };
        env.recorder()
            .note_incident(kind, &note, kernel_log.as_deref());
    }
    let timed_out = matches!(output.status, Status::TimedOut | Status::Exited(124 | 137))
        || output.elapsed >= settings.create_limit;
    if !worked && tried > 1 && !timed_out && !problems.is_empty() {
        let reason = format!(
            "{}, on all {tried} attempts",
            problems
                .last()
                .map_or("timeshift --create failed", String::as_str)
        );
        return Err(Failure {
            env,
            created: None,
            kernel: kernel_log.as_deref(),
        }
        .fail(&reason));
    }
    Ok(output)
}

/// The name of a signal as people know it.
fn signal_name(signal: i32) -> String {
    match signal {
        4 => "SIGILL".to_owned(),
        6 => "SIGABRT".to_owned(),
        7 => "SIGBUS".to_owned(),
        8 => "SIGFPE".to_owned(),
        9 => "SIGKILL".to_owned(),
        11 => "SIGSEGV".to_owned(),
        15 => "SIGTERM".to_owned(),
        other => format!("signal {other}"),
    }
}

/// The kernel messages of the last minutes that can explain a crash
/// (segfault, memory, disk, USB); a note if there are none or the log cannot
/// be read.
fn kernel_excerpt(env: &Env<'_>) -> String {
    kernel_excerpt_since(env, 10)
}

/// [`kernel_excerpt`] for the last `minutes` minutes (also used by the
/// offsite evidence, V-113).
pub(crate) fn kernel_excerpt_since(env: &Env<'_>, minutes: u64) -> String {
    let since = format!("-{minutes}min");
    let command = Command::new(
        "journalctl",
        &["-k", "--no-pager", "--since", &since],
        KERNEL_LOG_LIMIT,
    );
    let Ok(out) = env.runner.run(&command) else {
        return "the kernel log could not be read".to_owned();
    };
    let wanted = [
        "segfault",
        "general protection",
        "oom",
        "out of memory",
        "killed process",
        "i/o error",
        "blk_update_request",
        "uas",
        "usb",
        "reset",
        "btrfs",
        "ext4",
        "md127",
    ];
    let lines: Vec<&str> = out
        .stdout
        .lines()
        .filter(|line| {
            let lower = line.to_ascii_lowercase();
            wanted.iter().any(|word| lower.contains(word))
        })
        .collect();
    if lines.is_empty() {
        return format!("no matching kernel messages in the last {minutes} minutes");
    }
    let skip = lines.len().saturating_sub(KERNEL_LINES_SHOWN);
    lines[skip..].join("\n")
}

/// Keeps the newest `keep_daily` daily and `keep_weekly` weekly AXIOM
/// snapshots and `new`; deletes the other AXIOM snapshots. Snapshots
/// without the AXIOM comment are never touched.
fn prune(
    env: &Env<'_>,
    settings: &Settings,
    btrfs: bool,
    all: &[Snapshot],
    new: &str,
) -> Result<()> {
    let failure = Failure {
        env,
        created: Some(new.to_owned()),
        kernel: None,
    };
    let (mut daily, mut weekly) = (0, 0);
    let mut remove = Vec::new();
    for snapshot in all.iter().rev().filter(|s| s.is_axiom()) {
        let mut keep = snapshot.name == new;
        let has_tag = |tag: &str| snapshot.tags.split(' ').any(|t| t == tag);
        if has_tag("daily") && daily < settings.keep_daily {
            keep = true;
            daily += 1;
        }
        if has_tag("weekly") && weekly < settings.keep_weekly {
            keep = true;
            weekly += 1;
        }
        if !keep {
            remove.push(snapshot.name.as_str());
        }
    }
    for name in remove {
        env.logger
            .info(&format!("Removing the old Timeshift snapshot {name}."));
        let delete = Command::new(
            "timeshift",
            &["--delete", "--snapshot", name, "--scripted"],
            DELETE_LIMIT,
        );
        let output =
            run_logged(env.runner, env.logger, &delete, LogOptions::default()).map_err(|e| {
                failure.fail(&format!("timeshift --delete {name} could not start: {e}"))
            })?;
        let code = status_number(&output);
        if code != 0 {
            return Err(failure.fail(&format!(
                "timeshift --delete {name} ended with status {code}"
            )));
        }
        let still_there = if btrfs {
            snapshots(env, settings, true).map_or(true, |s| s.iter().any(|s| s.name == name))
        } else {
            settings.snapshot_dir.join(name).exists()
        };
        if still_there {
            return Err(failure.fail(&format!(
                "timeshift --delete {name} reported success, but the snapshot is still there"
            )));
        }
    }
    Ok(())
}

pub(crate) const LIST_COMMAND_LIMIT: Duration = LIST_LIMIT;
