//! Evaluations of the archive that other areas use: the run time limit of
//! the monitor and the storage forecast.
//!
//! Like the Bash version they only look at the previous and the current
//! UTC month; a missing or unreadable archive means "no data".

use super::forecast::{self, Change, Way};
use super::show::previous_utc_month_start;
use super::{History, Query};
use crate::notify::{Level, Notify, Why};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Nightly runs considered for the run time limit.
const RUNS_CONSIDERED: usize = 14;
/// Fewer successful runs than this: the fixed cap applies.
const RUNS_NEEDED: usize = 5;
/// Fewer seconds of data: no number at all.
const FORECAST_SHOWN_FROM: i64 = 2 * 86_400;
/// Fewer seconds of data: a number on the page, but no message.
const FORECAST_MIN_SPAN: i64 = 7 * 86_400;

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

/// How the file system `name` fills: the bytes a day, the days until it is
/// full (none without growth), the fewest and most that the scatter of the
/// measurements allows, and the days of data behind it; by the way that came
/// closer so far (V-531).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outlook {
    pub days: Option<i64>,
    pub at_least: Option<i64>,
    pub at_most: Option<i64>,
    pub per_day: i64,
    pub data_days: i64,
    /// All ways, the average first; `used` is the one the numbers above are
    /// of.
    pub ways: [Way; 3],
    pub used: usize,
}

/// The changes of `name` and its free bytes now. A cleanup (used space fell
/// by more than 10 %) or a disk swap (the total size changed by more than
/// 5 %) is a step and no growth: it is left out, what came before stays; a
/// cleanup also takes back what had been added shortly before it.
fn changes(history: &History, name: &str) -> Option<(Vec<Change>, i64)> {
    let events = history
        .events(&Query {
            kind: Some("mnt".to_owned()),
            since: None,
            until: None,
        })
        .unwrap_or_default();
    let mut found = Vec::new();
    let mut last: Option<(i64, i64, i64)> = None;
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
        if let Some((time, before, was_free)) = last {
            #[allow(clippy::cast_precision_loss)]
            let (swapped, cleaned) = {
                let (total, was) = ((used + free) as f64, (before + was_free) as f64);
                (
                    total > was * 1.05 || total < was * 0.95,
                    (used as f64) < (before as f64) * 0.9,
                )
            };
            if cleaned && !swapped {
                forecast::take_back(&mut found, event.time, before - used);
            } else if !swapped && event.time > time {
                found.push(Change {
                    end: event.time,
                    seconds: event.time - time,
                    bytes: used - before,
                });
            }
        }
        last = Some((event.time, used, free));
    }
    Some((found, last?.2))
}

/// For each way of `outlook` how its mean miss moved, night by night.
#[must_use]
pub fn storage_course(history: &History, name: &str, outlook: &Outlook) -> Vec<Vec<(i64, i64)>> {
    let all = changes(history, name).map_or_else(Vec::new, |(all, _)| all);
    outlook
        .ways
        .iter()
        .map(|way| forecast::course(&all, way.method, way.half_life))
        .collect()
}

/// The forecast (V-445, V-523, V-531) from the whole history. `None` with
/// less than 2 days of data.
#[must_use]
pub fn storage_outlook(history: &History, now: i64, name: &str) -> Option<Outlook> {
    let (all, free) = changes(history, name)?;
    let span: i64 = all.iter().map(|c| c.seconds).sum();
    if span < FORECAST_SHOWN_FROM {
        return None;
    }
    let (ways, used) = forecast::ways(&all, now, free);
    let way = ways[used];
    Some(Outlook {
        days: way.days,
        at_least: way.at_least,
        at_most: way.at_most,
        per_day: way.per_day,
        data_days: span / 86_400,
        ways,
        used,
    })
}

/// The time of the newest measurement of `name`: a forecast stays the same
/// until there is another one.
#[must_use]
pub fn storage_measured(history: &History, name: &str) -> Option<i64> {
    let events = history
        .events(&Query {
            kind: Some("mnt".to_owned()),
            since: None,
            until: None,
        })
        .unwrap_or_default();
    events
        .iter()
        .rev()
        .find(|event| event.data.get("p").and_then(Value::as_str) == Some(name))
        .map(|event| event.time)
}

/// Days until the file system `name` (`root`, `backup`, `raid`) is full, if
/// there is data enough for a message.
#[must_use]
pub fn storage_days(history: &History, now: i64, name: &str) -> Option<i64> {
    storage_outlook(history, now, name)
        .filter(|o| o.data_days * 86_400 >= FORECAST_MIN_SPAN)
        // Messages stay with the average until the other way has proven
        // itself (V-531).
        .and_then(|o| o.ways[0].days)
}

/// Once per night after the measurements: under 14 days left an alert, under
/// 30 days an info message on Mondays only.
pub fn storage_forecast(history: &History, notify: &dyn Notify, now: i64, is_monday: bool) {
    for (name, label) in [
        ("root", "the system disk"),
        ("backup", "the backup disk"),
        ("raid", "the data disk"),
        ("pi", "the backup disk of the Pi"),
    ] {
        // The Pi tells its disk only with a new copy.
        if name == "pi" && storage_measured(history, name).is_none_or(|at| now - at > 3 * 86_400) {
            continue;
        }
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
    fn a_number_shows_after_two_days_and_a_message_after_a_week() {
        let (_dir, history) = open();
        mnt(&history, NOW - 6 * DAY, "root", 1000, 9000);
        mnt(&history, NOW - 5 * DAY, "root", 1020, 8980);
        assert_eq!(storage_outlook(&history, NOW, "root"), None, "1 day");
        mnt(&history, NOW - DAY, "root", 1100, 8900);
        let seen = storage_outlook(&history, NOW, "root").unwrap();
        assert_eq!(
            (seen.days, seen.per_day, seen.data_days),
            (Some(445), 20, 5)
        );
        assert_eq!(storage_days(&history, NOW, "root"), None);
        mnt(&history, NOW, "root", 1140, 8860);
        mnt(&history, NOW + DAY, "root", 1160, 8840);
        assert!(storage_days(&history, NOW + DAY, "root").is_some());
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
        assert!(
            calm.at_least.unwrap() < calm.days.unwrap()
                && calm.days.unwrap() < calm.at_most.unwrap(),
            "{calm:?}"
        );
        // 50 000 bytes in the last 8 days: that ends far sooner.
        mnt(&history, NOW - 9 * DAY, "root", 3900, 96_100);
        mnt(&history, NOW - DAY, "root", 53_900, 46_100);
        let surge = storage_outlook(&history, NOW, "root").unwrap();
        assert!(
            surge.days.unwrap() < 100 && surge.days < calm.days,
            "{surge:?}"
        );
    }

    #[test]
    fn what_came_and_went_again_is_no_growth() {
        // Server 2026-12-28: emptier than 19 days before, yet "full in 107 days".
        let (_dir, history) = open();
        for (day, used) in [(19, 6500), (9, 6500), (6, 7100), (5, 6200), (0, 5900)] {
            mnt(&history, NOW - day * DAY, "raid", used, 10_000 - used);
        }
        let seen = storage_outlook(&history, NOW, "raid").unwrap();
        assert!(seen.per_day <= 0, "{}", seen.per_day);
        assert_eq!(seen.days, None);
    }

    #[test]
    fn a_cleanup_or_a_disk_swap_is_left_out_and_the_rest_stays() {
        let (_dir, history) = open();
        mnt(&history, NOW - 25 * DAY, "backup", 5000, 5000);
        mnt(&history, NOW - 15 * DAY, "backup", 5500, 4500);
        // Cleanup: used falls by more than 10 %.
        mnt(&history, NOW - 10 * DAY, "backup", 3000, 7000);
        mnt(&history, NOW, "backup", 3500, 6500);
        let seen = storage_outlook(&history, NOW, "backup").unwrap();
        assert_eq!(
            (seen.data_days, seen.per_day, seen.days),
            (20, 50, Some(130))
        );

        let (_dir, history) = open();
        mnt(&history, NOW - 25 * DAY, "backup", 1000, 1000);
        mnt(&history, NOW - 12 * DAY, "backup", 1500, 4500); // bigger disk
        mnt(&history, NOW - 2 * DAY, "backup", 1600, 4400);
        assert_eq!(storage_days(&history, NOW, "backup"), Some(440));
    }

    #[test]
    fn without_growth_there_is_a_rate_and_no_date() {
        let (_dir, history) = open();
        mnt(&history, NOW - 20 * DAY, "root", 1000, 9000);
        mnt(&history, NOW - DAY, "root", 1000, 9000);
        let seen = storage_outlook(&history, NOW, "root").unwrap();
        assert_eq!((seen.days, seen.at_least, seen.per_day), (None, None, 0));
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
