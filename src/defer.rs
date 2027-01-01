//! One note per job that is still open (V-751): `<state dir>/defer-<job>`
//! holds the time since when. The tick starts such a job again, every minute
//! until it has run, also after a restart. It is written when a job is put
//! off, and for a job that goes on after a restart while it runs (a second
//! line says so). How far it got is the job's own affair.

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
    let _ = mark(paths, job, tick.as_deref(), now());
}

/// The job left work behind, whoever started it.
pub fn open(paths: &Paths, job: &str) {
    let _ = mark(paths, job, Some(job), now());
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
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

/// Whether a restart in the middle of this job starts it anew. The night
/// and the updates have their own way back.
#[must_use]
pub fn goes_on(job: &str) -> bool {
    matches!(
        job,
        "storage-defrag" | "storage-tidy" | "storage-scrub" | "storage-apt" | "borg-check"
    )
}

/// A job that [`goes_on`] is at work from now.
pub fn begin(paths: &Paths, job: &str, now: i64) {
    write(paths, job, noted(paths, job).unwrap_or(now), true);
}

/// The process of the job ends. Still noted as at work, it has run to its
/// end; a shutdown keeps the note, so that the tick starts it anew (V-738).
pub fn end(paths: &Paths, job: &str) {
    if running(paths, job) {
        done(paths, job);
    }
}

/// The job ran to its end, unless the machine goes down.
pub fn done(paths: &Paths, job: &str) {
    if crate::signals::pending() != Some(SIGTERM) {
        clear(paths, job);
    }
}

const SIGTERM: i32 = 15;

/// Notes that the job is to be started again. `true`: the note was written
/// now (the caller says so once); `false`: it was already pending or the run
/// was not started by the tick for this job.
#[must_use]
pub fn mark(paths: &Paths, job: &str, tick_job: Option<&str>, now: i64) -> bool {
    if tick_job != Some(job) {
        return false;
    }
    // V-738: the first time stays until the job has run, so that a wait
    // that does not end is seen.
    if let Some(since) = noted(paths, job) {
        if running(paths, job) {
            write(paths, job, since, false);
        }
        return false;
    }
    write(paths, job, now, false)
}

fn write(paths: &Paths, job: &str, since: i64, at_work: bool) -> bool {
    if fs::symlink_metadata(paths.state_dir()).is_err()
        && fsutil::create_private_dir(&paths.state_dir()).is_err()
    {
        return false;
    }
    let text = format!("{since}\n{}", if at_work { "running\n" } else { "" });
    fsutil::write_atomic(&note(paths, job), text.as_bytes(), 0o600).is_ok()
}

fn text(paths: &Paths, job: &str) -> Option<String> {
    let file = note(paths, job);
    if !fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file()) {
        return None;
    }
    fs::read_to_string(&file).ok()
}

fn running(paths: &Paths, job: &str) -> bool {
    text(paths, job).is_some_and(|t| t.lines().nth(1) == Some("running"))
}

fn noted(paths: &Paths, job: &str) -> Option<i64> {
    let text = text(paths, job)?;
    let line = text.lines().next()?;
    (!line.is_empty() && line.len() <= 12 && line.bytes().all(|b| b.is_ascii_digit()))
        .then(|| line.parse().ok())
        .flatten()
}

/// Since when the job is open, if it is.
#[must_use]
pub fn pending(paths: &Paths, job: &str) -> Option<i64> {
    noted(paths, job)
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
    fn only_the_tick_job_itself_asks_and_the_first_time_stays() {
        let bench = Bench::new();
        let paths = &bench.paths;
        assert!(!mark(paths, "previews", None, 100));
        assert!(!mark(paths, "previews", Some("signups"), 100));
        assert!(mark(paths, "previews", Some("previews"), 100));
        assert!(!mark(paths, "previews", Some("previews"), 400));
        assert_eq!(pending(paths, "previews"), Some(100));
        clear(paths, "previews");
        assert_eq!(pending(paths, "previews"), None);
        assert!(mark(paths, "previews", Some("previews"), 500));
    }

    #[test]
    fn a_note_of_a_run_goes_with_its_end_unless_it_asks_again() {
        // V-751.
        let bench = Bench::new();
        let paths = &bench.paths;
        begin(paths, "borg-check", 100);
        assert_eq!(pending(paths, "borg-check"), Some(100));
        end(paths, "borg-check");
        assert_eq!(pending(paths, "borg-check"), None);
        // Put off midway: the run asks, and its end keeps the note.
        begin(paths, "storage-tidy", 100);
        assert!(!mark(paths, "storage-tidy", Some("storage-tidy"), 200));
        end(paths, "storage-tidy");
        assert_eq!(pending(paths, "storage-tidy"), Some(100));
        // Started again, it goes with the end.
        begin(paths, "storage-tidy", 300);
        end(paths, "storage-tidy");
        assert_eq!(pending(paths, "storage-tidy"), None);
        assert!(!goes_on("nightly") && !goes_on("backup"));
    }
}
