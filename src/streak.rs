//! Nights in a row (V-157): something that resolves itself, such as a
//! deferred update or a busy repository, is a line in the nightly report the
//! first time; only when it repeats on `ALERT_AFTER` consecutive days it
//! becomes an alert, because then the standing still is the problem.

use crate::fsutil;
use crate::notify::{Level, Why};
use crate::paths::Paths;
use std::fmt::Write as _;

/// Consecutive days after which a self-resolving event is an alert.
pub const ALERT_AFTER: u32 = 3;

const FILE: &str = "streaks";

/// Keys of jobs that run once a week: the gap between two runs is up to 8
/// days (V-186), counted in runs, not in days.
const WEEKLY: [&str; 3] = ["apps-deferred", "apps-partly", "borg-check-deferred"];

fn weekly(key: &str) -> bool {
    WEEKLY.contains(&key)
}

/// Days between two occurrences that still count as "in a row".
fn window(key: &str) -> i64 {
    if weekly(key) { 8 } else { 1 }
}

fn unit(key: &str) -> &'static str {
    if weekly(key) { "week" } else { "night" }
}

struct Entry {
    key: String,
    count: u32,
    day: i64,
}

fn read(paths: &Paths) -> Vec<Entry> {
    std::fs::read_to_string(paths.state_dir().join(FILE))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut f = line.split('\t');
            let (count, day, key) = (f.next()?, f.next()?, f.next()?);
            Some(Entry {
                key: key.to_owned(),
                count: count.parse().ok()?,
                day: day.parse().ok()?,
            })
        })
        .collect()
}

/// Counts the event `key` for the day of `now` (several times a day count
/// once) and returns how many consecutive days it has happened, this one
/// included. A day without it starts again at 1.
#[must_use]
pub fn bump(paths: &Paths, key: &str, now: i64) -> u32 {
    let today = now.div_euclid(86_400);
    let mut entries = read(paths);
    entries.retain(|e| today - e.day <= window(&e.key));
    // Seven days later is the next weekly run; the same day again is not.
    let count = match entries.iter_mut().find(|e| e.key == key) {
        Some(e) if e.day == today => e.count,
        Some(e) if weekly(key) && today - e.day < 2 => e.count,
        Some(e) => {
            e.count += 1;
            e.day = today;
            e.count
        }
        None => {
            entries.push(Entry {
                key: key.to_owned(),
                count: 1,
                day: today,
            });
            1
        }
    };
    write(paths, &entries);
    count
}

fn write(paths: &Paths, entries: &[Entry]) {
    let mut body = String::new();
    for e in entries {
        let _ = writeln!(body, "{}\t{}\t{}", e.count, e.day, e.key);
    }
    let _ = fsutil::create_private_dir(&paths.state_dir());
    let _ = fsutil::write_atomic(&paths.state_dir().join(FILE), body.as_bytes(), 0o600);
}

/// The event `key` did not happen this time: the count starts again. Needed
/// for weekly keys, whose window is longer than the gap of a good week.
pub fn clear(paths: &Paths, key: &str) {
    let mut entries = read(paths);
    let before = entries.len();
    entries.retain(|e| e.key != key);
    if entries.len() != before {
        write(paths, &entries);
    }
}

/// How many times in a row `key` has happened as of `now` (0 if it is not
/// running any more); changes nothing.
#[must_use]
pub fn current(paths: &Paths, key: &str, now: i64) -> u32 {
    let today = now.div_euclid(86_400);
    read(paths)
        .into_iter()
        .find(|e| e.key == key && today - e.day <= window(key))
        .map_or(0, |e| e.count)
}

/// `1st`, `2nd`, `3rd`, `4th`, `11th` ... (V-236).
fn ordinal(n: u32) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// The level and the text for a self-resolving event: info (the nightly
/// report) the first nights, an alert from the `ALERT_AFTER`-th night on.
#[must_use]
pub fn level(paths: &Paths, key: &str, now: i64, text: &str, why: Why) -> (Level, String) {
    level_after(paths, key, now, text, ALERT_AFTER, why)
}

/// Like [`level`], with the night from which it is an alert.
#[must_use]
pub fn level_after(
    paths: &Paths,
    key: &str,
    now: i64,
    text: &str,
    alert_from: u32,
    why: Why,
) -> (Level, String) {
    let nights = bump(paths, key, now);
    if nights >= alert_from {
        (
            Level::Alert(why),
            format!(
                "{text}\n\nThis is the {} {} in a row.",
                ordinal(nights),
                unit(key)
            ),
        )
    } else {
        (Level::Info, text.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;

    #[test]
    fn ordinals_are_english() {
        let all = [1, 2, 3, 4, 11, 12, 13, 21, 22, 103, 111].map(ordinal);
        assert_eq!(
            all.join(" "),
            "1st 2nd 3rd 4th 11th 12th 13th 21st 22nd 103rd 111th"
        );
    }

    #[test]
    fn a_weekly_job_escalates_in_the_third_week_and_a_good_week_starts_again() {
        // V-186: `apps-deferred` runs once a week; the old window of one day
        // threw the count away every time and it never got past info.
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(dir.path());
        let t = 20_000 * DAY + 3 * 3600;
        let key = "apps-deferred";
        assert_eq!(level(&paths, key, t, "x", Why::DataAtRisk).0, Level::Info);
        assert_eq!(
            level(&paths, key, t + 7 * DAY, "x", Why::DataAtRisk).0,
            Level::Info
        );
        assert_eq!(current(&paths, key, t + 8 * DAY), 2);
        let (third, text) = level(&paths, key, t + 14 * DAY, "x", Why::DataAtRisk);
        assert_eq!(third, Level::Alert(crate::notify::Why::DataAtRisk));
        assert!(text.contains("3rd week in a row"), "{text}");
        clear(&paths, key);
        assert_eq!(current(&paths, key, t + 15 * DAY), 0);
        assert_eq!(
            level(&paths, key, t + 21 * DAY, "x", Why::DataAtRisk).0,
            Level::Info
        );
        assert_eq!(
            level(&paths, key, t + 40 * DAY, "x", Why::DataAtRisk).0,
            Level::Info,
            "a missed month starts again"
        );
    }

    #[test]
    fn the_third_night_in_a_row_alerts_and_a_gap_starts_again() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(dir.path());
        let t = 20_000 * DAY + 3 * 3600;
        assert_eq!(
            level(&paths, "updates", t, "x", Why::DataAtRisk).0,
            Level::Info
        );
        assert_eq!(
            level(&paths, "updates", t + 600, "x", Why::DataAtRisk).0,
            Level::Info,
            "same day"
        );
        assert_eq!(
            level(&paths, "updates", t + DAY, "x", Why::DataAtRisk).0,
            Level::Info
        );
        let (level3, text) = level(&paths, "updates", t + 2 * DAY, "x", Why::DataAtRisk);
        assert_eq!(level3, Level::Alert(crate::notify::Why::DataAtRisk));
        assert!(text.contains("3rd night in a row"), "{text}");
        assert_eq!(
            level(&paths, "other", t + 2 * DAY, "x", Why::DataAtRisk).0,
            Level::Info
        );
        assert_eq!(
            level(&paths, "updates", t + 4 * DAY, "x", Why::DataAtRisk).0,
            Level::Info,
            "gap"
        );
    }
}
