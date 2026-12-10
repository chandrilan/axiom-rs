//! `last-nightly`: the result of the latest nightly run, for `axiom status`
//! and for the boot recovery that settles `reboot-pending`.
//!
//! Plain `key=value` lines (`format=1`, `finished_at`, `status`,
//! `duration_seconds`, `summary`), written atomically.

use crate::error::Result;
use crate::fsutil;
use crate::paths::Paths;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

/// How the night ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    Failed,
    /// A restart is under way; the boot recovery settles it to `ok`.
    RebootPending,
}

impl Status {
    /// The word in the file and in messages.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Failed => "failed",
            Self::RebootPending => "reboot-pending",
        }
    }
}

/// The content of `last-nightly`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Last {
    pub finished_at: Option<i64>,
    /// The status word as written (anything is shown as it is).
    pub status: String,
    pub duration_seconds: u64,
    pub summary: String,
}

fn file(paths: &Paths) -> PathBuf {
    paths.state_dir().join("last-nightly")
}

/// Writes the result of a night.
///
/// # Errors
/// Fails if the state directory is not writable.
pub fn write(
    paths: &Paths,
    finished_at: i64,
    status: &str,
    duration_seconds: u64,
    summary: &str,
) -> Result<()> {
    let mut text = String::from("format=1\n");
    let _ = writeln!(text, "finished_at={finished_at}");
    let _ = writeln!(text, "status={status}");
    let _ = writeln!(text, "duration_seconds={duration_seconds}");
    let _ = writeln!(text, "summary={}", summary.replace('\n', " "));
    fsutil::write_atomic(&file(paths), text.as_bytes(), 0o600)
}

/// Reads the file; `None` if it is missing, a symlink or has no status.
#[must_use]
pub fn read(paths: &Paths) -> Option<Last> {
    let path = file(paths);
    if !fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file()) {
        return None;
    }
    let text = fs::read_to_string(&path).ok()?;
    let first = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key).and_then(|r| r.strip_prefix('=')))
    };
    let status = first("status")?.to_owned();
    Some(Last {
        finished_at: first("finished_at")
            .filter(|v| !v.is_empty() && v.len() <= 12 && v.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|v| v.parse().ok()),
        status,
        duration_seconds: first("duration_seconds")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0),
        summary: first("summary").unwrap_or("").to_owned(),
    })
}

/// After a verified restart from the night: `reboot-pending` becomes `ok`
/// (duration and summary stay, the finish time is the time of the verified
/// restart). Any other status stays as it is.
///
/// # Errors
/// Fails if the file cannot be rewritten.
pub fn settle_reboot_pending(paths: &Paths, now: i64) -> Result<()> {
    match read(paths) {
        Some(last) if last.status == Status::RebootPending.as_str() => write(
            paths,
            now,
            Status::Ok.as_str(),
            last.duration_seconds,
            &last.summary,
        ),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_written_result_reads_back_and_a_pending_restart_settles_to_ok() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(dir.path());
        fsutil::create_private_dir(&paths.state_dir()).unwrap();
        assert!(read(&paths).is_none());
        write(
            &paths,
            100,
            "reboot-pending",
            755,
            "Nightly run took 12m 35s.",
        )
        .unwrap();
        let last = read(&paths).unwrap();
        assert_eq!(
            (
                last.finished_at,
                last.status.as_str(),
                last.duration_seconds
            ),
            (Some(100), "reboot-pending", 755)
        );
        settle_reboot_pending(&paths, 900).unwrap();
        let last = read(&paths).unwrap();
        assert_eq!(
            (
                last.finished_at,
                last.status.as_str(),
                last.summary.as_str()
            ),
            (Some(900), "ok", "Nightly run took 12m 35s.")
        );
        write(&paths, 1000, "failed", 5, "x").unwrap();
        settle_reboot_pending(&paths, 2000).unwrap();
        let last = read(&paths).unwrap();
        assert_eq!(
            (last.finished_at, last.status.as_str()),
            (Some(1000), "failed")
        );
    }

    #[test]
    fn the_file_has_the_documented_lines_and_private_rights() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(dir.path());
        fsutil::create_private_dir(&paths.state_dir()).unwrap();
        write(&paths, 7, "ok", 3, "a\nb").unwrap();
        let text = fs::read_to_string(file(&paths)).unwrap();
        assert_eq!(
            text,
            "format=1\nfinished_at=7\nstatus=ok\nduration_seconds=3\nsummary=a b\n"
        );
        assert_eq!(fs::metadata(file(&paths)).unwrap().mode() & 0o777, 0o600);
    }
}
