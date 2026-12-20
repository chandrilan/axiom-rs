//! Recoveries that need no message of their own (V-209): the monitor writes
//! them here, the next nightly report names them in one line.

use super::state::state_file;
use crate::paths::Paths;
use std::fmt::Write as _;

const FILE: &str = "monitor-recovered";

/// A problem that lasted this long still gets its own recovery message.
pub const OWN_MESSAGE_AFTER: i64 = 86_400;

/// Remembers one recovery (`key`, how long the problem lasted as text).
/// `false` if it could not be written (the caller then sends the message).
#[must_use]
pub fn add(paths: &Paths, key: &str, lasted: &str) -> bool {
    let file = state_file(paths, FILE);
    let mut text = std::fs::read_to_string(&file).unwrap_or_default();
    let _ = writeln!(text, "{}\t{lasted}", key.replace(['\t', '\n'], " "));
    crate::fsutil::write_atomic(&file, text.as_bytes(), 0o600).is_ok()
}

/// The remembered recoveries as `a (1 h 20 min), b (11 h 0 min)`; the file is
/// gone afterwards. Empty if there were none.
#[must_use]
pub fn take(paths: &Paths) -> String {
    let file = state_file(paths, FILE);
    let Ok(text) = std::fs::read_to_string(&file) else {
        return String::new();
    };
    let _ = std::fs::remove_file(&file);
    let mut seen: Vec<String> = Vec::new();
    for line in text.lines() {
        if let Some((key, lasted)) = line.split_once('\t') {
            let item = format!("{} ({lasted})", key.replace(':', " "));
            if !seen.contains(&item) {
                seen.push(item);
            }
        }
    }
    seen.join(", ")
}
