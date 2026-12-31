//! Deferral for the tick: a job that had to stay out of the way of a
//! maintenance run asks the tick to start it again. It writes the time of
//! its first deferral into `<run dir>/defer-<job>`; the tick retries every
//! minute until the job runs. Only a job started by the tick asks; a run by
//! hand never leaves a note behind.

use crate::fsutil;
use crate::lock::{Locks, MaintenanceLock};
use crate::monitor::checks::{RunKind, inspect_run_marker_at};
use crate::paths::Paths;
use crate::tick::conf::Beside;
use std::fs;
use std::path::PathBuf;

/// `Some(reason)` if a maintenance run is going on or unfinished and a job
/// that must not disturb it has to wait: an active or left-over run marker,
/// a nightly run (between two steps there is no marker for a moment), or
/// the maintenance lock held by a run without a marker (`axiom apps update`).
#[must_use]
pub fn maintenance_wait_reason(paths: &Paths, locks: &Locks) -> Option<String> {
    let marker = inspect_run_marker_at(paths);
    match marker.kind {
        RunKind::Active => {
            return Some(format!("a maintenance run is active ({})", marker.detail));
        }
        RunKind::Stale => {
            return Some(
                "an unfinished run is left over and recovery has not resolved it".to_owned(),
            );
        }
        RunKind::None => {}
    }
    if locks.is_held("nightly") {
        return Some("a nightly run is active".to_owned());
    }
    match locks.maintenance() {
        Ok(None) => Some("a maintenance run is active".to_owned()),
        // The lock cannot be probed: not knowing is not "quiet".
        Err(_) => Some("the maintenance lock cannot be checked".to_owned()),
        Ok(Some(_)) => None,
    }
}

fn note(paths: &Paths, job: &str) -> PathBuf {
    paths.state_dir().join(format!("defer-{job}"))
}

/// [`mark`] for the job this process was started for by the tick.
pub fn again(paths: &Paths, job: &str) {
    let tick = std::env::var("AXIOM_TICK_JOB").ok();
    let new_slot = std::env::var_os("AXIOM_TICK_NEW_SLOT").is_some();
    let now = jiff::Timestamp::now().as_second();
    let _ = mark(paths, job, tick.as_deref(), new_slot, now);
}

/// What [`gate`] answers.
#[derive(Debug)]
pub enum Start {
    /// Run now; holds the maintenance lock if the job keeps maintenance out.
    Go(Option<MaintenanceLock>),
    /// Not now, and why. The tick starts it again.
    Later(String),
}

/// The one start check (V-738, V-743): what a job's declared rule allows
/// right now, for every job and caller.
///
/// # Errors
/// The maintenance lock cannot be used.
pub fn gate(paths: &Paths, locks: &Locks, beside: Beside) -> crate::error::Result<Start> {
    if matches!(beside, Beside::Runs | Beside::Own) {
        return Ok(Start::Go(None));
    }
    if let Some(reason) = maintenance_wait_reason(paths, locks) {
        return Ok(Start::Later(reason));
    }
    if beside == Beside::Waits {
        return Ok(Start::Go(None));
    }
    Ok(locks.maintenance()?.map_or_else(
        || Start::Later("a maintenance run is active".to_owned()),
        |lock| Start::Go(Some(lock)),
    ))
}

/// [`gate`] for a command line that is a job of AXIOM on this machine,
/// started by the tick, by hand or from the cockpit: job and reason if it has
/// to wait.
#[must_use]
pub fn gate_command(paths: &Paths, words: &[&str]) -> Option<(String, String)> {
    let config = crate::tick::conf::Config::load(paths);
    let job = config.jobs.iter().find(|job| {
        job.script.is_none() && (job.relevant || job.expr_text != "off") && job.command == words
    })?;
    if job.beside != Beside::Waits || crate::tick::conf::looks_itself(&job.name) {
        return None;
    }
    let locks = Locks::open(paths.lock_dir()).ok()?;
    let Ok(Start::Later(reason)) = gate(paths, &locks, job.beside) else {
        return None;
    };
    again(paths, &job.name);
    Some((job.name.clone(), reason))
}

/// The job ran to its end. A shutdown keeps the note, so that the tick starts
/// it anew after the boot (V-738).
pub fn done(paths: &Paths, job: &str) {
    if crate::signals::pending() != Some(SIGTERM) {
        clear(paths, job);
    }
}

const SIGTERM: i32 = 15;

/// The job asks to be started again. `true`: the note was written now (the
/// caller says so once); `false`: it was already pending or the run was not
/// started by the tick for this job.
#[must_use]
pub fn mark(paths: &Paths, job: &str, tick_job: Option<&str>, new_slot: bool, now: i64) -> bool {
    if tick_job != Some(job) {
        return false;
    }
    let file = note(paths, job);
    if fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file()) {
        let stamp = fs::read_to_string(&file)
            .ok()
            .and_then(|t| t.lines().next().map(str::to_owned))
            .unwrap_or_default();
        let valid =
            !stamp.is_empty() && stamp.len() <= 12 && stamp.bytes().all(|b| b.is_ascii_digit());
        // V-738: the first time stays until the job has run, so that a wait
        // that does not end is seen.
        let _ = new_slot;
        if valid {
            return false;
        }
    }
    if fs::symlink_metadata(paths.state_dir()).is_err()
        && fsutil::create_private_dir(&paths.state_dir()).is_err()
    {
        return false;
    }
    fsutil::write_atomic(&file, format!("{now}\n").as_bytes(), 0o600).is_ok()
}

/// The time of the first deferral, if one is pending.
#[must_use]
pub fn pending(paths: &Paths, job: &str) -> Option<i64> {
    noted(paths, job)
        .or_else(|| {
            // V-485: an unfinished defragmentation also goes on after a restart,
            // which takes the note in the run directory with it.
            (job == "storage-defrag" && paths.state_dir().join(crate::defrag::RECORD).exists())
                .then_some(0)
        })
        .or_else(|| {
            // V-737: a scrub that a restart cut off.
            (job == "storage-scrub" && scrub_is_open(paths)).then_some(0)
        })
}

/// A round of the scrub is not finished and no scrub is at work.
fn scrub_is_open(paths: &Paths) -> bool {
    paths.root().join(crate::pi::scrub::ROUND).exists()
        && Locks::open(paths.root().join("run")).is_ok_and(|locks| !locks.is_held("offsite-scrub"))
}

fn noted(paths: &Paths, job: &str) -> Option<i64> {
    let file = note(paths, job);
    if !fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file()) {
        return None;
    }
    let text = fs::read_to_string(&file).ok()?;
    let line = text.lines().next()?;
    (!line.is_empty() && line.len() <= 12 && line.bytes().all(|b| b.is_ascii_digit()))
        .then(|| line.parse().ok())
        .flatten()
}

/// The job really runs now; whatever is pending is settled.
pub fn clear(paths: &Paths, job: &str) {
    let file = note(paths, job);
    let pending = fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file() && m.len() > 0);
    if pending {
        let _ = fs::write(&file, "");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn the_declared_rule_decides_the_start() {
        // V-743.
        let bench = Bench::new();
        bench.write("etc/axiom/config.toml", "ROLES = [\"storage-node\"]\n");
        let paths = &bench.paths;
        let locks = Locks::open(paths.lock_dir()).unwrap();
        let held = locks.maintenance().unwrap();
        for (beside, waits) in [
            (Beside::Runs, false),
            (Beside::Own, false),
            (Beside::Waits, true),
            (Beside::Excludes, true),
        ] {
            let answer = gate(paths, &locks, beside).unwrap();
            assert_eq!(matches!(answer, Start::Later(_)), waits, "{beside:?}");
        }
        let words = ["storage", "defrag"];
        assert_eq!(gate_command(paths, &words).unwrap().0, "storage-defrag");
        assert!(gate_command(paths, &["storage", "scrub"]).is_none());
        drop(held);
        assert!(gate_command(paths, &words).is_none());
        // V-744: the recovery is not held back by what it has to repair.
        bench.write("etc/axiom/config.toml", "ROLES = [\"service-node\"]\n");
        let held = locks.maintenance().unwrap();
        assert!(gate_command(paths, &["boot", "recover"]).is_none());
        drop(held);
        assert!(matches!(
            gate(paths, &locks, Beside::Excludes).unwrap(),
            Start::Go(Some(_))
        ));
    }

    #[test]
    fn only_the_tick_job_itself_asks_and_only_once_per_window() {
        let bench = Bench::new();
        let paths = &bench.paths;
        assert!(!mark(paths, "previews", None, false, 100));
        assert!(!mark(paths, "previews", Some("signups"), false, 100));
        assert!(mark(paths, "previews", Some("previews"), false, 100));
        // a retry keeps the first time
        assert!(!mark(paths, "previews", Some("previews"), false, 160));
        assert_eq!(
            fs::read_to_string(note(paths, "previews")).unwrap(),
            "100\n"
        );
        // a new slot does not start the waiting over (V-738)
        assert!(!mark(paths, "previews", Some("previews"), true, 400));
        assert_eq!(
            fs::read_to_string(note(paths, "previews")).unwrap(),
            "100\n"
        );
        clear(paths, "previews");
        assert_eq!(fs::read_to_string(note(paths, "previews")).unwrap(), "");
        // an emptied or unreadable note is replaced even by a retry
        assert!(mark(paths, "previews", Some("previews"), false, 500));
        clear(paths, "none");
    }
}
