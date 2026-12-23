//! Result of the last run of every job the tick starts (V-116).
//!
//! `cli::run` writes one small file per job when the tick started it
//! (`AXIOM_TICK_JOB`): when it ended and with which exit code. The monitor
//! reads them, so a job that fails again and again is seen even if the
//! job itself could not send an alert. A later success replaces the entry,
//! also one by hand (V-223); a failure by hand is seen by whoever started it.

use crate::fsutil::write_atomic;
use crate::paths::Paths;
use std::fmt::Write as _;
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
    /// The run found an invalid configuration (V-315).
    pub bad_config: bool,
    /// The last error line of a failed run (V-312).
    pub reason: Option<String>,
}

/// Longest reason that is kept; the monitor shows 300 characters in all.
const REASON_MAX: usize = 200;

/// How a run ended.
#[derive(Clone, Copy, Debug, Default)]
pub struct End<'a> {
    pub code: u8,
    pub told: bool,
    pub bad_config: bool,
    pub reason: Option<&'a str>,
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
pub fn record(paths: &Paths, job: &str, end: End<'_>, now: i64) {
    if !valid_name(job) {
        return;
    }
    let mut text = format!(
        "format=1\nwhen={now}\ncode={}\ntold={}\n",
        end.code,
        u8::from(end.told)
    );
    if end.bad_config {
        text.push_str("bad_config=1\n");
    }
    if let Some(reason) = end.reason {
        // One line: the message of an invalid configuration has several.
        let line = reason.split_whitespace().collect::<Vec<_>>().join(" ");
        let line: String = line.chars().take(REASON_MAX).collect();
        let _ = writeln!(text, "reason={line}");
    }
    let _ = write_atomic(&path_of(paths, job), text.as_bytes(), 0o600);
}

/// The same command succeeded by hand: an open failure of the job is repaired
/// (V-223). A job without an open failure keeps its entry.
pub fn clear_failure(paths: &Paths, job: &str, now: i64) {
    if all(paths).iter().any(|r| r.job == job && r.code != 0) {
        record(paths, job, End::default(), now);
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
            let value = |key: &str| crate::kv::field(&text, key);
            Some(JobResult {
                job,
                when: value("when")?.parse().ok()?,
                code: value("code")?.parse().ok()?,
                told: value("told") == Some("1"),
                bad_config: value("bad_config") == Some("1"),
                reason: value("reason").filter(|r| !r.is_empty()).map(str::to_owned),
            })
        })
        .collect();
    found.sort_by(|a, b| a.job.cmp(&b.job));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(code: u8) -> End<'static> {
        End {
            code,
            ..End::default()
        }
    }

    fn paths() -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(dir.path());
        fs::create_dir_all(paths.state_dir()).unwrap();
        (dir, paths)
    }

    #[test]
    fn a_later_run_replaces_the_earlier_one() {
        let (_dir, paths) = paths();
        record(&paths, "backup", code(1), 100);
        record(&paths, "probe", code(0), 150);
        record(&paths, "backup", code(0), 200);
        assert_eq!(
            all(&paths),
            vec![
                JobResult {
                    job: "backup".into(),
                    when: 200,
                    code: 0,
                    told: false,
                    bad_config: false,
                    reason: None,
                },
                JobResult {
                    job: "probe".into(),
                    when: 150,
                    code: 0,
                    told: false,
                    bad_config: false,
                    reason: None,
                },
            ]
        );
    }

    #[test]
    fn a_success_by_hand_only_closes_an_open_failure() {
        let (_dir, paths) = paths();
        clear_failure(&paths, "nightly", 50);
        assert!(all(&paths).is_empty(), "nothing was open");
        record(&paths, "nightly", code(1), 100);
        clear_failure(&paths, "nightly", 200);
        assert_eq!((all(&paths)[0].code, all(&paths)[0].when), (0, 200));
        clear_failure(&paths, "nightly", 300);
        assert_eq!(all(&paths)[0].when, 200, "no failure, no change");
    }

    #[test]
    fn odd_job_names_and_broken_files_are_ignored() {
        let (_dir, paths) = paths();
        record(&paths, "../evil", code(1), 1);
        record(&paths, "", code(1), 1);
        fs::write(paths.state_dir().join("job-result-broken"), "when=x\n").unwrap();
        assert!(all(&paths).is_empty());
        assert_eq!(fs::read_dir(paths.state_dir()).unwrap().count(), 1);
    }

    #[test]
    fn the_reason_is_kept_as_one_short_line() {
        let (_dir, paths) = paths();
        let text = format!("Configuration is invalid:\n  code=0 {}", "x".repeat(400));
        let end = End {
            code: 3,
            bad_config: true,
            reason: Some(&text),
            ..End::default()
        };
        record(&paths, "storage-pull", end, 100);
        let found = all(&paths).remove(0);
        assert_eq!((found.code, found.bad_config), (3, true));
        let reason = found.reason.unwrap();
        assert!(reason.starts_with("Configuration is invalid: code=0 x"));
        assert_eq!(reason.chars().count(), REASON_MAX);
    }
}
