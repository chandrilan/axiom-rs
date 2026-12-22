//! Result of the last run of every job the tick starts (V-116).
//!
//! `cli::run` writes one small file per job when the tick started it
//! (`AXIOM_TICK_JOB`): when it ended and with which exit code. The monitor
//! reads them, so a job that fails again and again is seen even if the
//! job itself could not send an alert. A later success replaces the entry,
//! also one by hand (V-223); a failure by hand is seen by whoever started it.

use crate::fsutil::write_atomic;
use crate::paths::Paths;
use std::fs;
use std::path::PathBuf;

/// Prefix of the state files (`job-result-<job>`).
pub const PREFIX: &str = "job-result-";

/// One recorded run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobResult {
    pub job: String,
    pub when: i64,
    pub code: u8,
    /// The run (or the safety net) has reported the failure (V-228).
    pub told: bool,
}

fn valid_name(job: &str) -> bool {
    !job.is_empty()
        && job.len() <= 40
        && job
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn path_of(paths: &Paths, job: &str) -> PathBuf {
    paths.state_dir().join(format!("{PREFIX}{job}"))
}

/// Records the end of a job. Best effort: a failure here never changes the
/// job's own result.
pub fn record(paths: &Paths, job: &str, code: u8, told: bool, now: i64) {
    if !valid_name(job) {
        return;
    }
    let text = format!(
        "format=1\nwhen={now}\ncode={code}\ntold={}\n",
        u8::from(told)
    );
    let _ = write_atomic(&path_of(paths, job), text.as_bytes(), 0o600);
}

/// The same command succeeded by hand: an open failure of the job is repaired
/// (V-223). A job without an open failure keeps its entry.
pub fn clear_failure(paths: &Paths, job: &str, now: i64) {
    if all(paths).iter().any(|r| r.job == job && r.code != 0) {
        record(paths, job, 0, false, now);
    }
}

/// All recorded runs, sorted by job name. Unreadable files are skipped.
#[must_use]
pub fn all(paths: &Paths) -> Vec<JobResult> {
    let Ok(dir) = fs::read_dir(paths.state_dir()) else {
        return Vec::new();
    };
    let mut found: Vec<JobResult> = dir
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let job = name.strip_prefix(PREFIX)?.to_owned();
            if !valid_name(&job) || !entry.file_type().ok()?.is_file() {
                return None;
            }
            let text = fs::read_to_string(entry.path()).ok()?;
            let value = |key: &str| {
                text.lines()
                    .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
                    .map(str::to_owned)
            };
            Some(JobResult {
                job,
                when: value("when")?.parse().ok()?,
                code: value("code")?.parse().ok()?,
                told: value("told").as_deref() == Some("1"),
            })
        })
        .collect();
    found.sort_by(|a, b| a.job.cmp(&b.job));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(dir.path());
        fs::create_dir_all(paths.state_dir()).unwrap();
        (dir, paths)
    }

    #[test]
    fn a_later_run_replaces_the_earlier_one() {
        let (_dir, paths) = paths();
        record(&paths, "backup", 1, false, 100);
        record(&paths, "dyndns", 0, false, 150);
        record(&paths, "backup", 0, false, 200);
        assert_eq!(
            all(&paths),
            vec![
                JobResult {
                    job: "backup".into(),
                    when: 200,
                    code: 0,
                    told: false,
                },
                JobResult {
                    job: "dyndns".into(),
                    when: 150,
                    code: 0,
                    told: false,
                },
            ]
        );
    }

    #[test]
    fn a_success_by_hand_only_closes_an_open_failure() {
        let (_dir, paths) = paths();
        clear_failure(&paths, "nightly", 50);
        assert!(all(&paths).is_empty(), "nothing was open");
        record(&paths, "nightly", 1, false, 100);
        clear_failure(&paths, "nightly", 200);
        assert_eq!((all(&paths)[0].code, all(&paths)[0].when), (0, 200));
        clear_failure(&paths, "nightly", 300);
        assert_eq!(all(&paths)[0].when, 200, "no failure, no change");
    }

    #[test]
    fn odd_job_names_and_broken_files_are_ignored() {
        let (_dir, paths) = paths();
        record(&paths, "../evil", 1, false, 1);
        record(&paths, "", 1, false, 1);
        fs::write(paths.state_dir().join("job-result-broken"), "when=x\n").unwrap();
        assert!(all(&paths).is_empty());
        assert_eq!(fs::read_dir(paths.state_dir()).unwrap().count(), 1);
    }
}
