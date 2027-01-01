//! Once a month a short message about the slow changes (V-544): how the disks
//! filled, the backups, the second copy and one line about the incidents.

use super::{Event, History, Query, storage_measured, storage_outlook};
use crate::notify::{Level, Notify};
use crate::paths::Paths;
use crate::timefmt::format_epoch;
use jiff::tz::TimeZone;
use serde_json::Value;
use std::fmt::Write as _;

/// The month the last message was sent in, or AXIOM first looked.
const FILE: &str = "monthly";
/// From so many points above today the highest value of the month is named.
const CLEARLY: f64 = 5.0;

/// Sends the report of the past month on the first night of a new one. With
/// nothing remembered yet the month only starts to count.
pub fn monthly(
    history: &History,
    paths: &Paths,
    notify: &dyn Notify,
    now: i64,
    zone: &TimeZone,
    open: &[String],
) {
    let month = format_epoch(now, zone, "%Y-%m");
    let file = paths.state_dir().join(FILE);
    let last = std::fs::read_to_string(&file).ok();
    let last = last.as_deref().map(str::trim);
    if last == Some(month.as_str()) {
        return;
    }
    if crate::fsutil::write_atomic(&file, month.as_bytes(), 0o600).is_err() {
        return;
    }
    let Some(past) = last else {
        return;
    };
    let text = report(history, now, zone, past, open);
    notify.notify(Level::Info, &format!("AXIOM in {past}"), &text, None);
}

fn report(history: &History, now: i64, zone: &TimeZone, month: &str, open: &[String]) -> String {
    let of_month = |kind: &str| {
        let mut events = history
            .events(&Query {
                kind: Some(kind.to_owned()),
                since: Some(now - 40 * 86_400),
                until: None,
            })
            .unwrap_or_default();
        events.retain(|e| format_epoch(e.time, zone, "%Y-%m") == month);
        events
    };
    let mut text = String::new();
    let measured = of_month("mnt");
    // V-750: how full a disk is now, not in the last night of the month.
    let newest = history
        .events(&Query {
            kind: Some("mnt".to_owned()),
            since: Some(now - 40 * 86_400),
            until: None,
        })
        .unwrap_or_default();
    for (name, label) in [
        ("root", "System disk"),
        ("raid", "Data disk"),
        ("backup", "Backup disk"),
        ("pi", "Backup disk of the Pi"),
    ] {
        let percent = |e: &Event| {
            if e.data.get("p").and_then(Value::as_str) != Some(name) {
                return None;
            }
            let used = e.data.get("u")?.as_f64()?;
            let free = e.data.get("f")?.as_f64()?;
            (used + free > 0.0).then_some((used / (used + free) * 100.0, e.time))
        };
        let full: Vec<(f64, i64)> = measured.iter().filter_map(percent).collect();
        let (Some(first), Some((current, at))) =
            (full.first(), newest.iter().rev().find_map(percent))
        else {
            continue;
        };
        let day = |t| format_epoch(t, zone, "%d.%m.");
        let _ = write!(
            text,
            "{label}: {current:.0} % full on {} ({:+.0} points since {}",
            day(at),
            current - first.0,
            day(first.1)
        );
        if let Some((high, when)) = full
            .iter()
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .filter(|(high, _)| *high - current >= CLEARLY)
        {
            let _ = write!(text, ", highest {high:.0} % on {}", day(*when));
        }
        text.push(')');
        if let Some(days) = storage_outlook(history, now, name).and_then(|o| o.ways[0].days) {
            let _ = write!(text, ", full in about {days} days");
        }
        text.push_str(".\n");
    }
    let backups = of_month("bkp");
    let good = backups
        .iter()
        .filter(|e| e.data.get("st").and_then(Value::as_str) == Some("ok"))
        .count();
    let _ = writeln!(text, "Backups: {good} of {} succeeded.", backups.len());
    if let Some(at) = storage_measured(history, now, "pi") {
        let _ = writeln!(
            text,
            "Second copy: last on {}.",
            format_epoch(at, zone, "%d.%m.")
        );
    }
    let _ = write!(text, "Incidents: {}", of_month("inc").len());
    if open.is_empty() {
        text.push_str(", nothing open.");
    } else {
        let _ = write!(text, ", still open: {}.", open.join(", "));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::{Channel, RecordingNotify};
    use crate::testing::Bench;
    use serde_json::json;

    const DAY: i64 = 86_400;
    const NOW: i64 = 1_796_868_241; // 2026-12-10

    #[test]
    fn the_report_comes_once_in_the_first_night_of_a_month() {
        let b = Bench::new();
        std::fs::create_dir_all(b.paths.state_dir()).unwrap();
        let history = History::open(&b.dir.path().join("h/history.db")).unwrap();
        let record = |t: i64, kind: &str, data: &[(&str, Value)]| {
            history.try_record(t, kind, None, data).unwrap();
        };
        for (t, used) in [(NOW - 8 * DAY, 40), (NOW, 50)] {
            record(
                t,
                "mnt",
                &[
                    ("p", json!("raid")),
                    ("u", json!(used)),
                    ("f", json!(100 - used)),
                ],
            );
        }
        record(NOW, "bkp", &[("st", json!("ok"))]);
        record(NOW, "bkp", &[("st", json!("failed"))]);
        record(NOW, "inc", &[("c", json!("boot"))]);
        let zone = TimeZone::UTC;
        let notify = RecordingNotify::new(Channel::Matrix);
        let night = |t: i64| monthly(&history, &b.paths, &notify, t, &zone, &[]);
        night(NOW);
        night(NOW + DAY);
        assert!(notify.sent().is_empty());
        // V-750: what was freed since the last night of the month counts.
        record(
            NOW + 30 * DAY,
            "mnt",
            &[("p", json!("raid")), ("u", json!(20)), ("f", json!(80))],
        );
        night(NOW + 30 * DAY);
        night(NOW + 31 * DAY);
        let sent = notify.sent();
        assert_eq!(sent.len(), 1);
        let text = format!("{sent:?}");
        for part in [
            "AXIOM in 2026-12",
            "Data disk: 20 % full on 09.01. (-20 points since 02.12., highest 50 % on 10.12.)",
            "Backups: 1 of 2 succeeded.",
            "Incidents: 1, nothing open.",
        ] {
            assert!(text.contains(part), "{part} not in {text}");
        }
    }
}
