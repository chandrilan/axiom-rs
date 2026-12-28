//! Messages that no channel accepted are kept in `undelivered/` (see
//! `notify`). The monitor sends them again and says so while some remain
//! (V-116): a lost alarm must not stay lost.

use crate::log::Logger;
use crate::notify::{Channel, Level, Notify, Why};
use crate::paths::Paths;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

/// The kept messages of a folder: file name and content, oldest names first.
fn kept(folder: &Path) -> Vec<(String, String)> {
    let Ok(entries) = fs::read_dir(folder) else {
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

/// Marks a message that goes out later than it was written.
const LATE: &str = "(late) ";

/// Equal messages, sent as one.
struct Group {
    level: Level,
    subject: String,
    body: String,
    files: Vec<String>,
}

/// Hands on to Matrix what went out another way, oldest first, up to the
/// first failure.
pub fn catch_up(paths: &Paths, notify: &dyn Notify, logger: &Logger) {
    let folder = paths.matrix_later_dir();
    for (name, text) in kept(&folder) {
        let Some((level, subject, body)) = parse(&text) else {
            logger.warn(&format!(
                "The kept message {name} has an unknown format; it stays."
            ));
            continue;
        };
        if !notify.catch_up(level, &format!("{LATE}{subject}"), &body) {
            return;
        }
        if fs::remove_file(folder.join(&name)).is_err() {
            logger.warn(&format!(
                "The message {name} was sent but cannot be removed."
            ));
            return;
        }
    }
}

/// Sends the kept messages again, alerts first, equal ones once; what was
/// delivered is removed. Ends at the first failure (V-239): the channels are
/// down, and every further attempt would only cost time. Returns how many
/// files are still there.
pub fn resend(paths: &Paths, notify: &dyn Notify, logger: &Logger) -> usize {
    let mut left = 0;
    let mut groups: Vec<Group> = Vec::new();
    for (name, text) in kept(&paths.undelivered_dir()) {
        let Some((level, subject, body)) = parse(&text) else {
            logger.warn(&format!(
                "The kept message {name} has an unknown format; it stays."
            ));
            left += 1;
            continue;
        };
        // Before V-239 every failed attempt added another "(late)".
        let subject = subject.trim_start_matches(LATE).to_owned();
        // The monitor repeats its own alert with a new time until it is
        // delivered: the newest says it all.
        let newest = subject.starts_with("Monitoring:");
        match groups
            .iter_mut()
            .find(|g| g.level == level && g.subject == subject && (newest || g.body == body))
        {
            Some(group) => {
                group.body = body;
                group.files.push(name);
            }
            None => groups.push(Group {
                level,
                subject,
                body,
                files: vec![name],
            }),
        }
    }
    groups.sort_by_key(|g| !g.level.is_alert());
    let mut down = false;
    for group in groups {
        if !down {
            let mut body = group.body;
            if group.files.len() > 1 {
                let _ = write!(
                    body,
                    "\n\n(This message was kept {} times.)",
                    group.files.len()
                );
            }
            let subject = format!("{LATE}{}", group.subject);
            down = notify.send_again(group.level, &subject, &body) == Channel::None;
        }
        if down {
            left += group.files.len();
            continue;
        }
        for name in group.files {
            if fs::remove_file(paths.undelivered_dir().join(&name)).is_err() {
                logger.warn(&format!(
                    "The kept message {name} was sent but cannot be removed."
                ));
            }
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
