//! What a run was expected to save and what it did save (V-140): one line
//! per service with the time of the last confirmed archive that held it. The
//! monitor compares it with what the configuration expects now, so a
//! service that is configured but silently left out shows up.

use crate::fsutil;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

/// Service name to epoch seconds.
pub type Times = BTreeMap<String, i64>;

/// Reads the manifest; none when it does not exist or is unreadable.
#[must_use]
pub fn read(path: &Path) -> Option<Times> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut lines = text.lines();
    (lines.next()? == "format=1").then_some(())?;
    Some(
        lines
            .filter_map(|line| {
                let (name, at) = line.split_once('\t')?;
                Some((name.to_owned(), at.parse().ok()?))
            })
            .collect(),
    )
}

/// Merges the archives made now into the manifest and writes it.
///
/// # Errors
/// The file could not be written.
pub fn record(path: &Path, names: &[String], now: i64) -> crate::error::Result<()> {
    let mut times = read(path).unwrap_or_default();
    for name in names {
        times.insert(name.clone(), now);
    }
    let mut body = String::from("format=1\n");
    for (name, at) in &times {
        let _ = writeln!(body, "{name}\t{at}");
    }
    fsutil::write_atomic(path, body.as_bytes(), 0o600)
}
