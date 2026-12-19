//! What a run was expected to save and what it did save (V-140): one line
//! per archive name with the time of its last confirmed creation. The
//! monitor compares it with what the configuration expects now, so a
//! service that is configured but silently left out shows up.

use crate::fsutil;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

/// Archive name (the part after host and time stamp) to epoch seconds.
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

/// The archive names a name-suffixed archive list stands for: which of the
/// `expected` names have no entry among the created archives.
#[must_use]
pub fn missing(host: &str, expected: &[String], created: &[String]) -> Vec<String> {
    expected
        .iter()
        .filter(|name| {
            let exact = format!("-{host}-{name}");
            // `<stamp>-<host>-<name>`: the stamp is 15 characters
            !created
                .iter()
                .any(|made| made.strip_suffix(&exact).is_some_and(|s| s.len() == 15))
        })
        .cloned()
        .collect()
}
