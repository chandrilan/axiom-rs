//! `axiom history import`: the one-time import of the Bash archive
//! (`history/YYYY-MM.jsonl` or `.jsonl.xz`, one JSON line per event) into
//! the `SQLite` archive. Importing again adds nothing (an event that is
//! already there is skipped), so the command can be repeated safely.

use super::{History, check_ident, db_error};
use crate::error::{Error, Result};
use rusqlite::params;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

/// What an import did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Imported {
    /// Files read.
    pub files: u64,
    /// Events written.
    pub added: u64,
    /// Events that were already in the archive.
    pub present: u64,
    /// Lines that are no valid event (skipped).
    pub bad: u64,
}

impl Imported {
    fn add(&mut self, other: Self) {
        self.files += other.files;
        self.added += other.added;
        self.present += other.present;
        self.bad += other.bad;
    }
}

/// Time, kind, run and values of one event.
type Parsed = (i64, String, Option<String>, Map<String, Value>);

/// One event of a Bash line, or `None` if the line is no event.
fn parse_line(line: &str) -> Option<Parsed> {
    let Value::Object(mut object) = serde_json::from_str::<Value>(line).ok()? else {
        return None;
    };
    let time = object.remove("t")?.as_i64()?;
    let Value::String(kind) = object.remove("k")? else {
        return None;
    };
    check_ident(&kind, "event kind").ok()?;
    // `wtc` was Watchtower's per-container event (V-137).
    let kind = if kind == "wtc" {
        "ctu".to_owned()
    } else {
        kind
    };
    let run = match object.remove("run") {
        None => None,
        Some(Value::String(text)) => Some(text),
        Some(_) => return None,
    };
    for (key, value) in &object {
        check_ident(key, "event key").ok()?;
        if !(value.is_i64() || value.is_u64() || value.is_string()) {
            return None;
        }
    }
    Some((time, kind, run, object))
}

impl History {
    /// Imports the lines of one monthly file.
    ///
    /// # Errors
    /// Fails on a database error.
    pub fn import_lines(&self, text: &str) -> Result<Imported> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| Error::failure("history connection is poisoned"))?;
        let transaction = connection.unchecked_transaction().map_err(db_error)?;
        let mut result = Imported::default();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            // The first line `{"fmt":1}` is the header, not an event.
            if line.contains("\"fmt\"") && !line.contains("\"t\"") {
                continue;
            }
            let Some((time, kind, run, data)) = parse_line(line) else {
                result.bad += 1;
                continue;
            };
            let data = Value::Object(data).to_string();
            let present: bool = transaction
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM events \
                     WHERE time = ?1 AND kind = ?2 AND data = ?3 AND run IS ?4)",
                    params![time, kind, data, run],
                    |row| row.get(0),
                )
                .map_err(db_error)?;
            if present {
                result.present += 1;
                continue;
            }
            transaction
                .execute(
                    "INSERT INTO events (time, kind, run, data) VALUES (?1, ?2, ?3, ?4)",
                    params![time, kind, run, data],
                )
                .map_err(db_error)?;
            result.added += 1;
        }
        transaction.commit().map_err(db_error)?;
        result.files = 1;
        Ok(result)
    }
}

/// The monthly files of `dir`, oldest first; a plain file wins over `.xz`.
fn monthly_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut found: Vec<(String, bool, PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(dir)
        .map_err(|e| Error::failure(format!("cannot read {}: {e}", dir.display())))?
        .flatten()
    {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let (month, packed) = if let Some(month) = name.strip_suffix(".jsonl.xz") {
            (month, true)
        } else if let Some(month) = name.strip_suffix(".jsonl") {
            (month, false)
        } else {
            continue;
        };
        let b = month.as_bytes();
        let shaped = b.len() == 7
            && b[4] == b'-'
            && b.iter()
                .enumerate()
                .all(|(i, c)| i == 4 || c.is_ascii_digit());
        let regular = std::fs::symlink_metadata(entry.path()).is_ok_and(|m| m.is_file());
        if shaped && regular {
            found.push((month.to_owned(), packed, entry.path()));
        }
    }
    found.sort();
    let mut files: Vec<(String, bool, PathBuf)> = Vec::new();
    for item in found {
        match files.last_mut() {
            Some(last) if last.0 == item.0 => {
                if last.1 {
                    *last = item; // packed first, the plain file replaces it
                }
            }
            _ => files.push(item),
        }
    }
    Ok(files.into_iter().map(|(_, _, path)| path).collect())
}

/// The most one packed month may unpack to.
const MAX_UNPACKED: u64 = 256 << 20;

fn read_month(path: &Path) -> Result<String> {
    read_month_limited(path, MAX_UNPACKED)
}

fn read_month_limited(path: &Path, max_unpacked: u64) -> Result<String> {
    let packed = path.extension().is_some_and(|e| e == "xz");
    if packed {
        use std::io::Read as _;
        use std::process::Stdio;
        let mut child = Command::new("xz")
            .arg("-dc")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| Error::failure(format!("cannot run xz for {}: {e}", path.display())))?;
        // A month of history is a few MiB: more is a wrong or hostile file.
        let mut bytes = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            stdout
                .take(max_unpacked + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| Error::failure(format!("cannot read xz output: {e}")))?;
        }
        if bytes.len() as u64 > max_unpacked {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::failure(format!(
                "{} unpacks to more than {} MiB; not imported.",
                path.display(),
                max_unpacked >> 20
            )));
        }
        let status = child
            .wait()
            .map_err(|e| Error::failure(format!("cannot wait for xz: {e}")))?;
        if !status.success() {
            return Err(Error::failure(format!(
                "xz could not unpack {}",
                path.display()
            )));
        }
        String::from_utf8(bytes)
            .map_err(|_| Error::failure(format!("{} is not text", path.display())))
    } else {
        std::fs::read_to_string(path)
            .map_err(|e| Error::failure(format!("cannot read {}: {e}", path.display())))
    }
}

/// Imports every monthly file of the Bash archive in `dir`.
///
/// # Errors
/// Fails if the directory or a file cannot be read, or on a database error.
pub fn import_dir(history: &History, dir: &Path) -> Result<Imported> {
    let mut total = Imported::default();
    for path in monthly_files(dir)? {
        total.add(history.import_lines(&read_month(&path)?)?);
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open() -> (tempfile::TempDir, History) {
        let dir = tempfile::tempdir().unwrap();
        let history = History::open(&dir.path().join("state/history.db")).unwrap();
        (dir, history)
    }

    const MONTH: &str = "{\"fmt\":1}\n\
        {\"t\":100,\"k\":\"step\",\"run\":\"r1\",\"s\":\"backup\",\"st\":0,\"d\":312}\n\
        {\"t\":101,\"k\":\"bkp\",\"st\":0,\"d\":9}\n\
        not json\n\
        {\"t\":102,\"k\":\"Bad Kind\"}\n\
        {\"t\":103,\"k\":\"x\",\"f\":1.5}\n";

    #[test]
    fn lines_become_events_and_a_second_import_adds_nothing() {
        let (_dir, history) = open();
        let first = history.import_lines(MONTH).unwrap();
        assert_eq!((first.added, first.present, first.bad), (2, 0, 3));
        let events = history.events(&super::super::Query::default()).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].kind, "step");
        assert_eq!(events[0].run.as_deref(), Some("r1"));
        assert_eq!(events[0].data["s"], "backup");
        assert!(events[0].data.get("run").is_none());
        assert_eq!(events[1].run, None);
        let again = history.import_lines(MONTH).unwrap();
        assert_eq!((again.added, again.present, again.bad), (0, 2, 3));
    }

    #[test]
    fn the_directory_import_reads_months_in_order_and_prefers_plain_files() {
        let (dir, history) = open();
        let months = dir.path().join("months");
        std::fs::create_dir(&months).unwrap();
        std::fs::write(
            months.join("2026-11.jsonl"),
            "{\"fmt\":1}\n{\"t\":5,\"k\":\"bkp\",\"st\":0,\"d\":1}\n",
        )
        .unwrap();
        std::fs::write(
            months.join("2026-12.jsonl"),
            "{\"fmt\":1}\n{\"t\":9,\"k\":\"bkp\",\"st\":0,\"d\":2}\n",
        )
        .unwrap();
        std::fs::write(months.join("2026-12.jsonl.xz"), "broken").unwrap();
        std::fs::write(months.join("notes.txt"), "x").unwrap();
        let total = import_dir(&history, &months).unwrap();
        assert_eq!((total.files, total.added), (2, 2));
    }

    fn packed(dir: &Path, text: &str) -> std::path::PathBuf {
        let plain = dir.join("2026-12.jsonl");
        std::fs::write(&plain, text).unwrap();
        assert!(
            Command::new("xz")
                .arg("-k")
                .arg(&plain)
                .status()
                .unwrap()
                .success()
        );
        dir.join("2026-12.jsonl.xz")
    }

    #[test]
    fn a_packed_month_is_unpacked_within_the_limit_and_refused_above_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = packed(dir.path(), "abcde");
        assert_eq!(read_month(&file).unwrap(), "abcde");
        // Exactly at the limit is fine, one byte more is not.
        assert_eq!(read_month_limited(&file, 5).unwrap(), "abcde");
        let error = read_month_limited(&file, 4).unwrap_err();
        assert!(
            error.message().contains("unpacks to more than"),
            "{error:?}"
        );
    }

    #[test]
    fn a_broken_packed_month_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("2026-12.jsonl.xz");
        std::fs::write(&file, "broken").unwrap();
        let error = read_month(&file).unwrap_err();
        assert!(error.message().contains("could not unpack"), "{error:?}");
    }

    #[test]
    fn a_missing_directory_is_an_error() {
        let (dir, history) = open();
        assert!(import_dir(&history, &dir.path().join("none")).is_err());
    }
}
