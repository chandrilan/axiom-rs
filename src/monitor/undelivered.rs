//! Messages that no channel accepted are kept in `undelivered/` (see
//! `notify`). The monitor sends them again and says so while some remain
//! (V-116): a lost alarm must not stay lost.

use crate::log::Logger;
use crate::notify::{Channel, Level, Notify, Why};
use crate::paths::Paths;
use std::fs;

/// The kept messages: file name and content, oldest names first.
fn kept(paths: &Paths) -> Vec<(String, String)> {
    let Ok(entries) = fs::read_dir(paths.undelivered_dir()) else {
        return Vec::new();
    };
    let mut files: Vec<(String, String)> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let text = fs::read_to_string(e.path()).ok()?;
            Some((e.file_name().to_string_lossy().into_owned(), text))
        })
        .collect();
    files.sort();
    files
}

fn parse(text: &str) -> Option<(Level, String, String)> {
    let (head, body) = text.split_once("\n\n").unwrap_or((text, ""));
    let (label, subject) = head.split_once(": ")?;
    let level = match label {
        // Its text already says what to do; the reason only picks the way.
        "ALERT" => Level::Alert(Why::DataAtRisk),
        "INFO" => Level::Info,
        "VERSIONS" => Level::Versions,
        _ => return None,
    };
    Some((level, subject.to_owned(), body.trim_end().to_owned()))
}

/// Sends every kept message again; a delivered one is removed. Returns how
/// many are still undelivered.
pub fn resend(paths: &Paths, notify: &dyn Notify, logger: &Logger) -> usize {
    let mut left = 0;
    for (name, text) in kept(paths) {
        let Some((level, subject, body)) = parse(&text) else {
            logger.warn(&format!(
                "The kept message {name} has an unknown format; it stays."
            ));
            left += 1;
            continue;
        };
        let channel = notify.notify(level, &format!("(late) {subject}"), &body, None);
        if channel == Channel::None {
            left += 1;
        } else if fs::remove_file(paths.undelivered_dir().join(&name)).is_err() {
            logger.warn(&format!(
                "The kept message {name} was sent but cannot be removed."
            ));
        }
    }
    left
}

/// How many messages are kept and the age in hours of the oldest (by the
/// time of its file).
#[must_use]
pub fn waiting(paths: &Paths, now: i64) -> Option<(usize, i64)> {
    let dir = paths.undelivered_dir();
    let mut count = 0;
    let mut oldest = now;
    for entry in fs::read_dir(&dir).ok()?.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        count += 1;
        if let Ok(modified) = entry.metadata().and_then(|m| m.modified())
            && let Ok(since) = modified.duration_since(std::time::UNIX_EPOCH)
        {
            oldest = oldest.min(i64::try_from(since.as_secs()).unwrap_or(now));
        }
    }
    (count > 0).then_some((count, (now - oldest) / 3600))
}
