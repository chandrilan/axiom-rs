//! Evaluations of the archive that other areas use: the run time limit of
//! the monitor and the storage forecast.
//!
//! Like the Bash version they only look at the previous and the current
//! UTC month; a missing or unreadable archive means "no data".

use super::show::previous_utc_month_start;
use super::{History, Query};
use crate::notify::{Level, Notify, Why};
use serde_json::Value;

/// Nightly runs considered for the run time limit.
const RUNS_CONSIDERED: usize = 14;
/// Fewer successful runs than this: the fixed cap applies.
const RUNS_NEEDED: usize = 5;
const FORECAST_WINDOW: i64 = 365 * 86_400;
const FORECAST_RECENT: i64 = 30 * 86_400;
const FORECAST_MIN_SPAN: i64 = 7 * 86_400;
/// The forecast is a whole number of at most nine digits.
const FORECAST_MAX_DAYS: f64 = 999_999_999.0;

fn integer(value: Option<&Value>) -> Option<i64> {
    value.and_then(Value::as_i64)
}

/// The run time (seconds) above which a nightly run counts as unusually
/// long: `max(median × factor, median + margin)` of the last 14 successful
/// runs, never above `cap_seconds`; with fewer than 5 such runs on record
/// the cap itself.
#[must_use]
pub fn runtime_limit(
    history: &History,
    now: i64,
    factor: i64,
    margin_minutes: i64,
    cap_seconds: i64,
) -> i64 {
    let events = history
        .events(&Query {
            kind: Some("run".to_owned()),
            since: Some(previous_utc_month_start(now)),
            until: None,
        })
        .unwrap_or_default();
    let mut durations: Vec<i64> = events
        .iter()
        .filter(|event| event.data.get("st").and_then(Value::as_str) == Some("ok"))
        .filter_map(|event| integer(event.data.get("d")))
        .filter(|d| (0..1_000_000_000).contains(d))
        .collect();
    let start = durations.len().saturating_sub(RUNS_CONSIDERED);
    let mut values = durations.split_off(start);
    if values.len() < RUNS_NEEDED {
        return cap_seconds;
    }
    values.sort_unstable();
    let median = values[values.len() / 2];
    let by_factor = median * factor;
    let by_margin = median + margin_minutes * 60;
    by_factor.max(by_margin).min(cap_seconds)
}

/// How long the file system `name` still has: the days, and the fewest and
/// most that the scatter of the measurements allows (no most when it may not
/// grow at all).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outlook {
    pub days: i64,
    pub at_least: i64,
    pub at_most: Option<i64>,
}

/// Time, used and free bytes of every measurement of `name` since `since`,
/// starting again after a cleanup (used space fell by more than 10 %) or a
/// disk swap (the total size changed by more than 5 %).
fn measured(history: &History, name: &str, since: i64) -> Vec<(i64, i64, i64)> {
    let events = history
        .events(&Query {
            kind: Some("mnt".to_owned()),
            since: Some(since),
            until: None,
        })
        .unwrap_or_default();
    let mut window: Vec<(i64, i64, i64)> = Vec::new();
    for event in events
        .iter()
        .filter(|event| event.data.get("p").and_then(Value::as_str) == Some(name))
    {
        let (Some(used), Some(free)) = (
            integer(event.data.get("u")).filter(|v| *v >= 0),
            integer(event.data.get("f")).filter(|v| *v >= 0),
        ) else {
            continue;
        };
        #[allow(clippy::cast_precision_loss)]
        let restart = window.last().is_some_and(|&(_, last, was_free)| {
            let (total, before) = ((used + free) as f64, (last + was_free) as f64);
            (used as f64) < (last as f64) * 0.9 || total > before * 1.05 || total < before * 0.95
        });
        if restart {
            window.clear();
        }
        window.push((event.time, used, free));
    }
    window
}

/// The growth in bytes a second of a fitted line, with its standard error.
#[allow(clippy::cast_precision_loss)]
fn slope(points: &[(i64, i64, i64)]) -> (f64, f64) {
    let n = points.len() as f64;
    let (t0, u0) = (points[0].0, points[0].1);
    let xy = points
        .iter()
        .map(|p| ((p.0 - t0) as f64, (p.1 - u0) as f64));
    let (mx, my) = xy
        .clone()
        .fold((0.0, 0.0), |a, p| (a.0 + p.0 / n, a.1 + p.1 / n));
    let sxx: f64 = xy.clone().map(|p| (p.0 - mx).powi(2)).sum();
    let by = xy.clone().map(|p| (p.0 - mx) * (p.1 - my)).sum::<f64>() / sxx;
    let left: f64 = xy.map(|p| (p.1 - my - by * (p.0 - mx)).powi(2)).sum();
    let error = if points.len() > 2 {
        (left / (n - 2.0) / sxx).sqrt()
    } else {
        0.0
    };
    (by, error)
}

/// The days until `free` bytes are taken at `by` bytes a second.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn days_of(free: i64, by: f64) -> Option<i64> {
    let days = free as f64 / by / 86_400.0;
    (by > 0.0 && (0.0..=FORECAST_MAX_DAYS).contains(&days)).then(|| days.trunc() as i64)
}

/// The forecast (V-445): a line fitted over up to a year since the last
/// cleanup. A sudden surge of the last 30 days counts if it ends sooner, so
/// that a long calm history hides nothing. `None` with less than 7 days of
/// data or without growth.
#[must_use]
pub fn storage_outlook(history: &History, now: i64, name: &str) -> Option<Outlook> {
    let enough =
        |p: &[(i64, i64, i64)]| p.len() >= 2 && p[p.len() - 1].0 - p[0].0 >= FORECAST_MIN_SPAN;
    let long = measured(history, name, now - FORECAST_WINDOW);
    let free = long.last()?.2;
    let fitted = enough(&long).then(|| slope(&long)).and_then(|(by, error)| {
        Some(Outlook {
            days: days_of(free, by)?,
            at_least: days_of(free, by + 2.0 * error)?,
            at_most: days_of(free, by - 2.0 * error),
        })
    });
    let since = (now - FORECAST_RECENT).max(previous_utc_month_start(now));
    let recent = measured(history, name, since);
    #[allow(clippy::cast_precision_loss)]
    let surge = enough(&recent)
        .then(|| {
            let (first, last) = (recent[0], recent[recent.len() - 1]);
            days_of(
                last.2,
                (last.1 - first.1) as f64 / (last.0 - first.0) as f64,
            )
        })
        .flatten();
    match (fitted, surge) {
        (Some(fitted), Some(days)) if days >= fitted.days => Some(fitted),
        (fitted, Some(days)) => Some(Outlook {
            days,
            at_least: fitted.map_or(days, |f| f.at_least.min(days)),
            at_most: fitted.and_then(|f| f.at_most),
        }),
        (fitted, None) => fitted,
    }
}

/// Days until the file system `name` (`root`, `backup`, `raid`) is full.
#[must_use]
pub fn storage_days(history: &History, now: i64, name: &str) -> Option<i64> {
    storage_outlook(history, now, name).map(|o| o.days)
}

/// Once per night after the measurements: under 14 days left an alert, under
/// 30 days an info message on Mondays only.
pub fn storage_forecast(history: &History, notify: &dyn Notify, now: i64, is_monday: bool) {
    for (name, label) in [
        ("root", "the system disk"),
        ("backup", "the backup disk"),
        ("raid", "the data disk"),
    ] {
        let Some(days) = storage_days(history, now, name) else {
            continue;
        };
        let subject = format!("AXIOM storage forecast: {label}");
        if days < 14 {
            notify.notify(
                Level::Alert(Why::ActionNeeded("axiom history show --days 30")),
                &subject,
                &format!(
                    "At the current growth, {label} is full in about {days} days. Free space or extend it before then."
                ),
                None,
            );
        } else if days < 30 && is_monday {
            notify.notify(
                Level::Info,
                &subject,
                &format!("At the current growth, {label} is full in about {days} days."),
                None,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::{Channel, RecordingNotify};
    use serde_json::json;

    const DAY: i64 = 86_400;
    const NOW: i64 = 1_796_868_241; // 2026-12-10

    fn open() -> (tempfile::TempDir, History) {
        let dir = tempfile::tempdir().unwrap();
        let history = History::open(&dir.path().join("h/history.db")).unwrap();
        (dir, history)
    }

    fn run(history: &History, time: i64, st: &str, d: i64) {
        history
            .try_record(time, "run", None, &[("st", json!(st)), ("d", json!(d))])
            .unwrap();
    }

    fn mnt(history: &History, time: i64, name: &str, used: i64, free: i64) {
        history
            .try_record(
                time,
                "mnt",
                None,
                &[("p", json!(name)), ("u", json!(used)), ("f", json!(free))],
            )
            .unwrap();
    }

    #[test]
    fn the_runtime_limit_is_the_cap_with_fewer_than_five_good_runs() {
        let (_dir, history) = open();
        for i in 0..4 {
            run(&history, NOW - i * DAY, "ok", 900);
        }
        run(&history, NOW - 5 * DAY, "failed", 10);
        assert_eq!(runtime_limit(&history, NOW, 2, 60, 43_200), 43_200);
    }

    #[test]
    fn the_runtime_limit_is_the_larger_of_factor_and_margin_capped() {
        let (_dir, history) = open();
        for (i, d) in [900, 950, 1000, 1100, 5000, 800, 990]
            .into_iter()
            .enumerate()
        {
            run(
                &history,
                NOW - (10 - i64::try_from(i).unwrap()) * DAY,
                "ok",
                d,
            );
        }
        // sorted: 800 900 950 990 1000 1100 5000 -> median (index 3) 990
        assert_eq!(runtime_limit(&history, NOW, 2, 60, 43_200), 990 + 3600);
        assert_eq!(runtime_limit(&history, NOW, 10, 10, 43_200), 9900);
        assert_eq!(runtime_limit(&history, NOW, 10, 10, 5000), 5000);
    }

    #[test]
    fn only_the_last_14_runs_of_the_last_two_months_count() {
        let (_dir, history) = open();
        // Too old: before the previous UTC month (November started 2026-11-01).
        for i in 0..10 {
            run(&history, 1_790_000_000 + i, "ok", 99_999);
        }
        for i in 0..14 {
            run(&history, NOW - (20 - i) * 3600, "ok", 1000);
        }
        assert_eq!(runtime_limit(&history, NOW, 2, 10, 43_200), 2000);
    }

    #[test]
    fn a_forecast_needs_a_week_of_data_and_growth() {
        let (_dir, history) = open();
        mnt(&history, NOW - 20 * DAY, "root", 1000, 9000);
        mnt(&history, NOW - 15 * DAY, "root", 1100, 8900);
        assert_eq!(storage_days(&history, NOW, "root"), None, "5 days only");
        mnt(&history, NOW - 10 * DAY, "root", 1200, 8800);
        // 200 bytes in 10 days = 20/day, 8800 free: 440 days.
        assert_eq!(storage_days(&history, NOW, "root"), Some(440));
        assert_eq!(storage_days(&history, NOW, "raid"), None);
    }

    #[test]
    fn a_long_history_gives_the_range_and_a_surge_counts() {
        let (_dir, history) = open();
        // 300 days with 10 bytes a day, a little up and down.
        for day in 0..30 {
            let used = 1000 + day * 100 + (day % 2) * 20;
            mnt(
                &history,
                NOW - (300 - day * 10) * DAY,
                "root",
                used,
                100_000 - used,
            );
        }
        let calm = storage_outlook(&history, NOW, "root").unwrap();
        assert!(calm.at_least < calm.days && calm.days < calm.at_most.unwrap());
        // 10 000 bytes in the last 8 days: that ends far sooner.
        mnt(&history, NOW - 9 * DAY, "root", 3900, 96_100);
        mnt(&history, NOW - DAY, "root", 53_900, 46_100);
        let surge = storage_outlook(&history, NOW, "root").unwrap();
        assert!(surge.days < 100 && surge.days < calm.days, "{surge:?}");
    }

    #[test]
    fn a_cleanup_or_a_disk_swap_starts_a_new_window() {
        let (_dir, history) = open();
        mnt(&history, NOW - 25 * DAY, "backup", 5000, 5000);
        mnt(&history, NOW - 20 * DAY, "backup", 8000, 2000);
        // Cleanup: used falls by more than 10 %.
        mnt(&history, NOW - 12 * DAY, "backup", 3000, 7000);
        mnt(&history, NOW - 2 * DAY, "backup", 3500, 6500);
        // 500 in 10 days = 50/day, 6500 free: 130 days.
        assert_eq!(storage_days(&history, NOW, "backup"), Some(130));

        let (_dir, history) = open();
        mnt(&history, NOW - 25 * DAY, "backup", 1000, 1000);
        mnt(&history, NOW - 12 * DAY, "backup", 1500, 4500); // bigger disk: total 6000
        mnt(&history, NOW - 2 * DAY, "backup", 1600, 4400);
        // The swap starts a new window: 100 bytes in 10 days, 4400 free.
        assert_eq!(storage_days(&history, NOW, "backup"), Some(440));
    }

    #[test]
    fn no_growth_gives_no_forecast() {
        let (_dir, history) = open();
        mnt(&history, NOW - 20 * DAY, "root", 1000, 9000);
        mnt(&history, NOW - DAY, "root", 1000, 9000);
        assert_eq!(storage_days(&history, NOW, "root"), None);
    }

    #[test]
    fn the_forecast_alerts_under_14_days_and_informs_on_mondays_under_30() {
        let (_dir, history) = open();
        // root: 10 days left (growth 100/day, free 1000)
        mnt(&history, NOW - 10 * DAY, "root", 1000, 2000);
        mnt(&history, NOW, "root", 2000, 1000);
        // backup: 20 days left
        mnt(&history, NOW - 10 * DAY, "backup", 1000, 3000);
        mnt(&history, NOW, "backup", 2000, 2000);
        // raid: far away
        mnt(&history, NOW - 10 * DAY, "raid", 1000, 99_000);
        mnt(&history, NOW, "raid", 1001, 98_999);

        let notify = RecordingNotify::new(Channel::Matrix);
        storage_forecast(&history, &notify, NOW, false);
        let sent = notify.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!(
            sent[0].0,
            Level::Alert(crate::notify::Why::ActionNeeded(
                "axiom history show --days 30"
            ))
        );
        assert_eq!(sent[0].1, "AXIOM storage forecast: the system disk");
        assert_eq!(
            sent[0].2,
            "At the current growth, the system disk is full in about 10 days. Free space or extend it before then."
        );

        let notify = RecordingNotify::new(Channel::Matrix);
        storage_forecast(&history, &notify, NOW, true);
        let sent = notify.sent();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].0, Level::Info);
        assert_eq!(
            sent[1].2,
            "At the current growth, the backup disk is full in about 20 days."
        );
    }
}
