//! A long data verification holds the Borg repository (V-150). AXIOM starts
//! it itself, so everything that needs the repository knows and waits
//! quietly instead of running into "repository in use": the night postpones
//! the steps that need it, the monitor does not count the time, and the info
//! room gets one line at the start and one at the end. A process AXIOM did
//! not start (a `borg check` by hand) is told by Borg's lock and the running
//! process and treated the same way, with a reminder and, much later, an
//! alert.

use crate::exec::{Command, Runner};
use crate::fsutil;
use crate::notify::{Level, Why};
use crate::paths::Paths;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A foreign hold is reminded after this long ...
pub const FOREIGN_REMIND: i64 = 6 * 3600;
/// ... and alerted after this long: then something probably hangs.
pub const FOREIGN_ALERT: i64 = 24 * 3600;

/// The full check that is running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hold {
    pub pid: u32,
    pub started: i64,
    pub expected_end: i64,
}

fn marker(paths: &Paths) -> PathBuf {
    paths.run_dir().join("borg-full-check")
}

fn end_file(paths: &Paths) -> PathBuf {
    paths.state_dir().join("borg-hold-end")
}

/// While it lives, the full check is announced as running; dropping it
/// removes the marker and records the end.
pub struct Guard<'a> {
    paths: &'a Paths,
    now: &'a dyn Fn() -> i64,
}

/// Announces a full check that started at `started` and is expected to take
/// `expected` seconds. `None`: the marker cannot be written (the check goes
/// on, only the quiet waiting of the others is lost).
#[must_use]
pub fn begin<'a>(paths: &'a Paths, now: &'a dyn Fn() -> i64, expected: i64) -> Option<Guard<'a>> {
    let started = now();
    fsutil::create_private_dir(&paths.run_dir()).ok()?;
    let text = format!(
        "pid={}\nstarted={started}\nexpected_end={}\n",
        std::process::id(),
        started + expected
    );
    fsutil::write_atomic(&marker(paths), text.as_bytes(), 0o600).ok()?;
    Some(Guard { paths, now })
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(marker(self.paths));
        let _ = fsutil::create_private_dir(&self.paths.state_dir());
        let _ = fsutil::write_atomic(
            &end_file(self.paths),
            format!("ended={}\n", (self.now)()).as_bytes(),
            0o600,
        );
    }
}

fn value(text: &str, key: &str) -> Option<i64> {
    text.lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
        .and_then(|v| v.trim().parse().ok())
}

/// The running full check: the marker exists and its process lives (a
/// marker left by a crash does not hold anything).
#[must_use]
pub fn active(paths: &Paths) -> Option<Hold> {
    let text = std::fs::read_to_string(marker(paths)).ok()?;
    let pid = u32::try_from(value(&text, "pid")?).ok()?;
    if !paths.proc_dir().join(pid.to_string()).exists() {
        return None;
    }
    Some(Hold {
        pid,
        started: value(&text, "started")?,
        expected_end: value(&text, "expected_end")?,
    })
}

/// When the last full check ended (0: never); what is old counts from then.
#[must_use]
pub fn last_end(paths: &Paths) -> i64 {
    std::fs::read_to_string(end_file(paths))
        .ok()
        .and_then(|t| value(&t, "ended"))
        .unwrap_or(0)
}

/// Why the repository is not available quietly right now, if so.
#[must_use]
pub fn reason(paths: &Paths, zone: &jiff::tz::TimeZone) -> Option<String> {
    let hold = active(paths)?;
    let end = jiff::Timestamp::from_second(hold.expected_end).ok()?;
    Some(format!(
        "a full repository check is running (expected until {})",
        end.to_zoned_datetime(zone.clone()).strftime("%F %H:%M")
    ))
}

/// A Borg lock in `repository` and a running `borg` that AXIOM did not
/// start: somebody works on the repository by hand.
#[must_use]
pub fn foreign(paths: &Paths, runner: &dyn Runner, repository: &Path) -> Option<String> {
    if active(paths).is_some() {
        return None;
    }
    let locked = ["lock.exclusive", "lock.roster"]
        .iter()
        .any(|name| repository.join(name).exists());
    if !locked {
        return None;
    }
    let found = runner
        .run(&Command::new(
            "pgrep",
            &["-a", "-x", "borg"],
            Duration::from_secs(10),
        ))
        .ok()?;
    let line = found.stdout.lines().next()?.trim();
    (!line.is_empty())
        .then(|| format!("the repository is in use by a process AXIOM did not start ({line})"))
}

/// What to say about a foreign hold now, if anything: info when it is first
/// seen, a reminder after `FOREIGN_REMIND`, an alert after `FOREIGN_ALERT`
/// (each once; the state file remembers how far it got).
#[must_use]
pub fn foreign_notice(paths: &Paths, now: i64, reason: &str) -> Option<(Level, String)> {
    let file = paths.state_dir().join("borg-foreign-hold");
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let since = value(&text, "since").unwrap_or(now);
    let stage = value(&text, "stage").unwrap_or(-1);
    let held = (now - since).max(0);
    let (wanted, level, message) = if held >= FOREIGN_ALERT {
        (
            2,
            Level::Alert(Why::DataAtRisk),
            format!(
                "{reason}. It has lasted {} h; something may hang.",
                held / 3600
            ),
        )
    } else if held >= FOREIGN_REMIND {
        (
            1,
            Level::Info,
            format!("{reason}. Still waiting after {} h.", held / 3600),
        )
    } else {
        (0, Level::Info, format!("{reason}. AXIOM waits."))
    };
    if wanted <= stage {
        return None;
    }
    let _ = fsutil::create_private_dir(&paths.state_dir());
    let _ = fsutil::write_atomic(
        &file,
        format!("since={since}\nstage={wanted}\n").as_bytes(),
        0o600,
    );
    Some((level, message))
}

/// The repository is free again.
pub fn clear_foreign(paths: &Paths) {
    let _ = std::fs::remove_file(paths.state_dir().join("borg-foreign-hold"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(dir.path());
        (dir, paths)
    }

    #[test]
    fn a_running_full_check_is_known_until_it_ends_and_a_dead_marker_holds_nothing() {
        let (dir, paths) = paths();
        let proc = paths.proc_dir().join(std::process::id().to_string());
        std::fs::create_dir_all(&proc).unwrap();
        let now = || 1_000;
        let guard = begin(&paths, &now, 3_600).unwrap();
        let hold = active(&paths).unwrap();
        assert_eq!((hold.started, hold.expected_end), (1_000, 4_600));
        let zone = jiff::tz::TimeZone::get("Europe/Berlin").unwrap();
        assert!(
            reason(&paths, &zone)
                .unwrap()
                .contains("full repository check")
        );
        drop(guard);
        assert!(active(&paths).is_none());
        assert_eq!(last_end(&paths), 1_000);
        // A marker whose process is gone holds nothing.
        std::fs::write(marker(&paths), "pid=999999\nstarted=1\nexpected_end=2\n").unwrap();
        assert!(active(&paths).is_none());
        drop(dir);
    }

    #[test]
    fn a_foreign_hold_waits_then_reminds_then_alerts_each_once() {
        let (_dir, paths) = paths();
        let t = 1_000_000;
        let (level, text) = foreign_notice(&paths, t, "x").unwrap();
        assert_eq!(level, Level::Info);
        assert!(text.contains("AXIOM waits"), "{text}");
        assert!(foreign_notice(&paths, t + 600, "x").is_none(), "said once");
        let (level, text) = foreign_notice(&paths, t + 7 * 3600, "x").unwrap();
        assert_eq!(level, Level::Info);
        assert!(text.contains("Still waiting after 7 h"), "{text}");
        assert!(foreign_notice(&paths, t + 8 * 3600, "x").is_none());
        let (level, text) = foreign_notice(&paths, t + 25 * 3600, "x").unwrap();
        assert_eq!(level, Level::Alert(crate::notify::Why::DataAtRisk));
        assert!(text.contains("may hang"), "{text}");
        clear_foreign(&paths);
        assert!(
            foreign_notice(&paths, t + 30 * 3600, "x").is_some(),
            "a new hold starts again"
        );
    }
}
