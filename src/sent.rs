//! What was sent (V-232): every delivered message is one event `msg` in the
//! archive (level, subject, channel; never the text), so that
//! `axiom notify history` can say what comes how often.

use crate::error::Result;
use crate::history::{History, Query};
use crate::notify::{Channel, Level};
use crate::timefmt::format_epoch;
use jiff::tz::TimeZone;
use serde_json::{Value, json};
use std::fmt::Write as _;
use std::path::Path;

const KIND: &str = "msg";

/// Notes one delivered message; best effort, sending never fails over it.
pub fn record(database: &Path, level: Level, subject: &str, channel: Channel) {
    if let Ok(history) = History::open(database) {
        let _ = history.try_record(
            jiff::Timestamp::now().as_second(),
            KIND,
            None,
            &[
                ("l", json!(level.label())),
                ("s", json!(subject)),
                ("c", json!(channel.as_str())),
            ],
        );
    }
}

/// Days from `7d` or `7`; `None` if it is not 1 to 366.
#[must_use]
pub fn days(word: &str) -> Option<i64> {
    crate::plain::positive(word.strip_suffix('d').unwrap_or(word), 3)
        .and_then(|n| i64::try_from(n).ok())
        .filter(|n| (1..=366).contains(n))
}

/// The messages of the last `days` days by subject, the most frequent first.
///
/// # Errors
/// Fails on a database error.
pub fn report(history: &History, zone: &TimeZone, now: i64, days: i64) -> Result<String> {
    let events = history.events(&Query {
        kind: Some(KIND.to_owned()),
        since: Some(now - days * 86_400),
        until: None,
    })?;
    let mut groups: Vec<(String, String, u32, i64)> = Vec::new();
    for event in &events {
        let field = |key: &str| {
            let value = event.data.get(key).and_then(Value::as_str);
            value.unwrap_or("?").to_owned()
        };
        let (level, subject) = (field("l"), field("s"));
        match groups
            .iter_mut()
            .find(|(l, s, ..)| *l == level && *s == subject)
        {
            Some(group) => {
                group.2 += 1;
                group.3 = event.time;
            }
            None => groups.push((level, subject, 1, event.time)),
        }
    }
    groups.sort_by_key(|(_, _, count, last)| std::cmp::Reverse((*count, *last)));
    let alerts = events
        .iter()
        .filter(|e| e.data.get("l").and_then(Value::as_str) == Some("ALERT"))
        .count();
    let mut out = format!(
        "{} message(s) in the last {days} day(s), {alerts} of them alerts.\n",
        events.len()
    );
    for (level, subject, count, last) in groups {
        let _ = writeln!(
            out,
            "{count:>4}x  {level:<8}  last {}  {subject}",
            format_epoch(last, zone, "%F %H:%M")
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_counted_by_subject_the_most_frequent_first() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("history.db");
        record(&file, Level::Info, "once", Channel::Matrix);
        for _ in 0..3 {
            record(
                &file,
                Level::Alert(crate::notify::Why::DataAtRisk),
                "often",
                Channel::Mail,
            );
        }
        let now = jiff::Timestamp::now().as_second();
        let history = History::open(&file).unwrap();
        let text = report(&history, &TimeZone::UTC, now + 5, 7).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[0],
            "4 message(s) in the last 7 day(s), 3 of them alerts."
        );
        assert!(lines[1].starts_with("   3x  ALERT") && lines[1].ends_with("often"));
        assert!(lines[2].ends_with("once"), "{text}");
        let later = report(&history, &TimeZone::UTC, now + 9 * 86_400, 7).unwrap();
        assert!(later.starts_with("0 message(s)"), "{later}");
    }

    #[test]
    fn the_time_span_is_a_number_of_days() {
        assert_eq!(days("7d"), Some(7));
        assert_eq!(days("30"), Some(30));
        for bad in ["0d", "367", "x", "", "1w"] {
            assert_eq!(days(bad), None, "{bad}");
        }
    }
}
