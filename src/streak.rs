//! Nights in a row (V-157): something that resolves itself, such as a
//! deferred update or a busy repository, is a line in the nightly report the
//! first time; only when it repeats on `ALERT_AFTER` consecutive days it
//! becomes an alert, because then the standing still is the problem.

use crate::fsutil;
use crate::notify::Level;
use crate::paths::Paths;
use std::fmt::Write as _;

/// Consecutive days after which a self-resolving event is an alert.
pub const ALERT_AFTER: u32 = 3;

const FILE: &str = "streaks";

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
    entries.retain(|e| today - e.day <= 1);
    let count = match entries.iter_mut().find(|e| e.key == key) {
        Some(e) if e.day == today => e.count,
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
    let mut body = String::new();
    for e in &entries {
        let _ = writeln!(body, "{}\t{}\t{}", e.count, e.day, e.key);
    }
    let _ = fsutil::create_private_dir(&paths.state_dir());
    let _ = fsutil::write_atomic(&paths.state_dir().join(FILE), body.as_bytes(), 0o600);
    count
}

/// The level and the text for a self-resolving event: info (the nightly
/// report) the first nights, an alert from the `ALERT_AFTER`-th night on.
#[must_use]
pub fn level(paths: &Paths, key: &str, now: i64, text: &str) -> (Level, String) {
    level_after(paths, key, now, text, ALERT_AFTER)
}

/// Like [`level`], with the night from which it is an alert.
#[must_use]
pub fn level_after(
    paths: &Paths,
    key: &str,
    now: i64,
    text: &str,
    alert_from: u32,
) -> (Level, String) {
    let nights = bump(paths, key, now);
    if nights >= alert_from {
        (
            Level::Alert,
            format!("{text}\n\nThis is the {nights}th night in a row."),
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
    fn the_third_night_in_a_row_alerts_and_a_gap_starts_again() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(dir.path());
        let t = 20_000 * DAY + 3 * 3600;
        assert_eq!(level(&paths, "updates", t, "x").0, Level::Info);
        assert_eq!(
            level(&paths, "updates", t + 600, "x").0,
            Level::Info,
            "same day"
        );
        assert_eq!(level(&paths, "updates", t + DAY, "x").0, Level::Info);
        let (level3, text) = level(&paths, "updates", t + 2 * DAY, "x");
        assert_eq!(level3, Level::Alert);
        assert!(text.contains("3th night in a row"), "{text}");
        assert_eq!(level(&paths, "other", t + 2 * DAY, "x").0, Level::Info);
        assert_eq!(
            level(&paths, "updates", t + 4 * DAY, "x").0,
            Level::Info,
            "gap"
        );
    }
}
