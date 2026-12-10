//! `history status`: what the `SQLite` archive holds (V-008).

use super::{History, Summary};
use crate::error::{Error, Result};
use crate::timefmt::format_epoch;
use jiff::tz::TimeZone;
use std::io::Write;
use std::path::Path;

/// Size and contents of the archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stats {
    /// Bytes of the database file plus its write-ahead log.
    pub bytes: u64,
    pub summary: Summary,
}

/// Writes the status of the archive at `database` to `out`.
///
/// # Errors
/// Fails if the database cannot be read or `out` cannot be written.
pub fn status(database: &Path, zone: &TimeZone, out: &mut dyn Write) -> Result<()> {
    let write_error = |err: std::io::Error| Error::failure(format!("cannot write output: {err}"));
    writeln!(out, "History archive: {}", database.display()).map_err(write_error)?;
    if !std::fs::symlink_metadata(database).is_ok_and(|m| m.is_file()) {
        writeln!(out, "  nothing written yet").map_err(write_error)?;
        return Ok(());
    }
    let history = History::open(database)?;
    let stats = Stats {
        bytes: file_bytes(database),
        summary: history.summary()?,
    };
    let time = |epoch: Option<i64>| {
        epoch.map_or_else(
            || "-".to_owned(),
            |epoch| format_epoch(epoch, zone, "%Y-%m-%d %H:%M"),
        )
    };
    writeln!(out, "  Size:    {} bytes", stats.bytes).map_err(write_error)?;
    writeln!(out, "  Events:  {}", stats.summary.events).map_err(write_error)?;
    writeln!(out, "  Oldest:  {}", time(stats.summary.oldest)).map_err(write_error)?;
    writeln!(out, "  Newest:  {}", time(stats.summary.newest)).map_err(write_error)?;
    Ok(())
}

fn file_bytes(database: &Path) -> u64 {
    let wal = {
        let mut name = database.as_os_str().to_owned();
        name.push("-wal");
        std::path::PathBuf::from(name)
    };
    [database, wal.as_path()]
        .iter()
        .filter_map(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn render(database: &Path) -> String {
        let mut out = Vec::new();
        status(database, &TimeZone::UTC, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_missing_database_says_nothing_written_yet() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history/history.db");
        assert_eq!(
            render(&path),
            format!(
                "History archive: {}\n  nothing written yet\n",
                path.display()
            )
        );
        assert!(!path.exists(), "status never creates the database");
    }

    #[test]
    fn an_empty_database_shows_dashes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.db");
        drop(History::open(&path).unwrap());
        let text = render(&path);
        assert!(text.contains("  Events:  0\n"), "{text}");
        assert!(text.contains("  Oldest:  -\n  Newest:  -\n"), "{text}");
    }

    #[test]
    fn count_and_span_are_shown() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.db");
        let history = History::open(&path).unwrap();
        history.try_record(1_796_000_000, "bkp", None, &[]).unwrap();
        history
            .try_record(1_796_868_241, "run", None, &[("st", json!(0))])
            .unwrap();
        drop(history);
        let text = render(&path);
        assert!(text.contains("  Events:  2\n"), "{text}");
        assert!(text.contains("  Oldest:  2026-11-30 00:53\n"), "{text}");
        assert!(text.contains("  Newest:  2026-12-10 02:04\n"), "{text}");
        assert!(text.contains(" bytes\n"), "{text}");
    }
}
