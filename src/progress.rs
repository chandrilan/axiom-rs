//! V-171: a long Borg call is watched while it runs.
//!
//! Every ten minutes the watcher looks whether anything moves: the bytes that
//! the Borg processes of the machine (also inside the AIO containers, which
//! share `/proc`) have read and written, how many there are, and a caller
//! signature (for AIO: the running containers and the last log line). The
//! state is written to `progress-<name>` for `axiom status`. If nothing
//! changes for 30 minutes, an incident and an alert go out once; the call
//! itself goes on and is never cancelled by the watcher.
//!
//! The total is not known beforehand (neither Borg nor AIO tell it), so the
//! only "how much more" the line gives is how long the same call took last
//! time.

use crate::backup::borg_size;
use crate::fsutil::write_atomic;
use crate::job::Env;
use crate::notify::{Level, Why};
use crate::paths::Paths;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

/// How often the watcher looks.
pub const INTERVAL: Duration = Duration::from_mins(10);
/// How often the line of what is read and written is renewed.
const SHOWN: Duration = Duration::from_secs(3);
/// How long nothing may change before the alert.
pub const STALL_AFTER: Duration = Duration::from_mins(30);

/// What a call looks like from outside.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Activity {
    /// Bytes the Borg processes have read (`rchar`).
    pub read: u64,
    /// Bytes they have written (`wchar`).
    pub written: u64,
    /// Number of Borg processes.
    pub processes: u32,
    /// What the caller adds (containers, last log line); part of the signature.
    pub extra: String,
}

impl Activity {
    fn signature(&self) -> String {
        format!(
            "{}|{}|{}|{}",
            self.read, self.written, self.processes, self.extra
        )
    }
}

/// What to watch.
pub struct Spec<'a> {
    /// File and incident name: lower case, digits and `-`.
    pub name: &'a str,
    pub interval: Duration,
    pub stall_after: Duration,
    /// Added to the signature on every look.
    pub extra: &'a (dyn Fn() -> String + Sync),
    /// V-747: what is read and written is shown in one line while it runs,
    /// under this name.
    pub shown: Option<&'a str>,
}

/// The result of one look.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observation {
    pub stalled: bool,
    /// The first look at which the stall is noticed (alert once).
    pub newly_stalled: bool,
    /// The line for `axiom status`.
    pub line: String,
}

/// Remembers what moved and when; pure, the caller brings the time.
#[derive(Debug)]
pub struct Tracker {
    started: i64,
    base: Option<(u64, u64)>,
    previous: Option<(u64, u64)>,
    signature: String,
    changed_at: i64,
    stall_after: i64,
    alerted: bool,
    typical: Option<i64>,
}

impl Tracker {
    #[must_use]
    pub fn new(now: i64, stall_after: Duration, typical: Option<i64>) -> Self {
        Self {
            started: now,
            base: None,
            previous: None,
            signature: String::new(),
            changed_at: now,
            stall_after: i64::try_from(stall_after.as_secs()).unwrap_or(i64::MAX),
            alerted: false,
            typical,
        }
    }

    /// Takes one look.
    pub fn observe(&mut self, now: i64, activity: &Activity) -> Observation {
        let signature = activity.signature();
        if signature != self.signature {
            self.signature = signature;
            self.changed_at = now;
            self.alerted = false;
        }
        let totals = (activity.read, activity.written);
        let base = *self.base.get_or_insert(totals);
        let since_last = self.previous.map_or(0, |(r, w)| {
            totals.0.saturating_sub(r) + totals.1.saturating_sub(w)
        });
        self.previous = Some(totals);
        let quiet = now - self.changed_at;
        let stalled = quiet >= self.stall_after;
        let newly_stalled = stalled && !self.alerted;
        if stalled {
            self.alerted = true;
        }
        let mut line = format!("running {}", crate::timefmt::duration(now - self.started));
        if activity.processes > 0 {
            let _ = write!(
                line,
                " · borg read {}, written {} ({} process{}; {} since the last look)",
                borg_size(totals.0.saturating_sub(base.0)),
                borg_size(totals.1.saturating_sub(base.1)),
                activity.processes,
                if activity.processes == 1 { "" } else { "es" },
                borg_size(since_last)
            );
        } else {
            line.push_str(" · no borg process at the moment");
        }
        if quiet >= 60 {
            let _ = write!(
                line,
                " · nothing changed for {}",
                crate::timefmt::duration(quiet)
            );
        }
        if let Some(typical) = self.typical {
            let _ = write!(line, " · last time {}", crate::timefmt::duration(typical));
        }
        Observation {
            stalled,
            newly_stalled,
            line,
        }
    }
}

fn is_borg(dir: &Path) -> bool {
    let comm = std::fs::read_to_string(dir.join("comm")).unwrap_or_default();
    if comm.trim() == "borg" {
        return true;
    }
    let cmdline = std::fs::read(dir.join("cmdline")).unwrap_or_default();
    cmdline
        .split(|byte| *byte == 0)
        .take(2)
        .any(|arg| arg.ends_with(b"/borg") || arg == b"borg")
}

/// Bytes read and written by every Borg process below `proc_dir`, and how many
/// there are. A process that ends or cannot be read counts as absent.
#[must_use]
pub fn read_borg_activity(proc_dir: &Path) -> Activity {
    let mut activity = Activity::default();
    let Ok(entries) = std::fs::read_dir(proc_dir) else {
        return activity;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name
            .to_str()
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        {
            continue;
        }
        let dir = entry.path();
        if !is_borg(&dir) {
            continue;
        }
        let Ok(io) = std::fs::read_to_string(dir.join("io")) else {
            continue;
        };
        for line in io.lines() {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim().parse::<u64>().unwrap_or(0);
            match key {
                "rchar" => activity.read = activity.read.saturating_add(value),
                "wchar" => activity.written = activity.written.saturating_add(value),
                _ => {}
            }
        }
        activity.processes += 1;
    }
    activity
}

fn progress_file(paths: &Paths, name: &str) -> std::path::PathBuf {
    paths.state_dir().join(format!("progress-{name}"))
}

fn last_file(paths: &Paths, name: &str) -> std::path::PathBuf {
    paths.state_dir().join(format!("progress-last-{name}"))
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

fn write_progress(paths: &Paths, name: &str, started: i64, stalled: bool, line: &str) {
    let text = format!(
        "format=1\nname={name}\nstarted_at={started}\nupdated_at={}\nstalled={}\nline={}\n",
        now(),
        if stalled { "yes" } else { "no" },
        line.replace('\n', " ")
    );
    let _ = write_atomic(&progress_file(paths, name), text.as_bytes(), 0o600);
}

/// Runs `work` and watches it from a second thread. Never changes what
/// `work` returns, never stops it.
pub fn watch<T>(env: &Env<'_>, spec: &Spec<'_>, work: impl FnOnce() -> T) -> T {
    let started = now();
    let typical = crate::kv::value(&last_file(env.paths, spec.name), "seconds")
        .and_then(|v| v.parse::<i64>().ok());
    let (done, wait) = mpsc::channel::<()>();
    let result = std::thread::scope(|scope| {
        scope.spawn(move || {
            let mut tracker = Tracker::new(started, spec.stall_after, typical);
            let pause = spec
                .shown
                .map_or(spec.interval, |_| SHOWN.min(spec.interval));
            let line = spec.shown.map(|title| (title, env.logger.live(title)));
            let mut waited = Duration::ZERO;
            while wait.recv_timeout(pause) == Err(mpsc::RecvTimeoutError::Timeout) {
                if let Some((title, step)) = &line {
                    let seen = read_borg_activity(&env.paths.proc_dir());
                    if seen.processes > 0 {
                        let text = format!(
                            "{title}: read {}, written {}",
                            borg_size(seen.read),
                            borg_size(seen.written)
                        );
                        step.retitle(&text);
                        crate::output::progress(now(), &text);
                    }
                }
                waited += pause;
                if waited < spec.interval {
                    continue;
                }
                waited = Duration::ZERO;
                let mut activity = read_borg_activity(&env.paths.proc_dir());
                activity.extra = (spec.extra)();
                let seen = tracker.observe(now(), &activity);
                write_progress(env.paths, spec.name, started, seen.stalled, &seen.line);
                if seen.newly_stalled {
                    let minutes = spec.stall_after.as_secs() / 60;
                    let summary = format!(
                        "{}: nothing moved for {minutes} minutes ({})",
                        spec.name, seen.line
                    );
                    env.recorder().raise(
                        &format!("stalled-{}", spec.name),
                        &summary,
                        None,
                        Some(&seen.line),
                    );
                    env.notify.notify_direct(
                        Level::Alert(Why::ActionNeeded("axiom status")),
                        "AXIOM: a long call shows no progress",
                        &format!(
                            "{summary}. The call goes on and is not cancelled; look at it if it stays like this."
                        ),
                        None,
                    );
                }
            }
            if let Some((_, step)) = line {
                step.done();
            }
        });
        let result = work();
        let _ = done.send(());
        result
    });
    let _ = std::fs::remove_file(progress_file(env.paths, spec.name));
    let seconds = now() - started;
    let _ = write_atomic(
        &last_file(env.paths, spec.name),
        format!("format=1\nseconds={seconds}\n").as_bytes(),
        0o600,
    );
    result
}

/// The lines for `axiom status`: one per running or abandoned watch.
#[must_use]
pub fn status_lines(paths: &Paths, now: i64) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(paths.state_dir()) else {
        return Vec::new();
    };
    let mut files: Vec<_> = entries
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with("progress-") && !n.starts_with("progress-last-"))
        })
        .map(|e| e.path())
        .collect();
    files.sort();
    let mut lines = Vec::new();
    for file in files {
        let name = crate::kv::value(&file, "name").unwrap_or_default();
        let line = crate::kv::value(&file, "line").unwrap_or_default();
        let updated = crate::kv::value(&file, "updated_at")
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0);
        let age = now - updated;
        let stale = if age > 3600 {
            format!(
                " (last look {} ago, probably ended abnormally)",
                crate::timefmt::duration(age)
            )
        } else {
            String::new()
        };
        let stalled = if crate::kv::value(&file, "stalled").as_deref() == Some("yes") {
            " [NO PROGRESS]"
        } else {
            ""
        };
        lines.push(format!("progress {name}: {line}{stalled}{stale}"));
    }
    lines
}

#[cfg(test)]
mod tests;
