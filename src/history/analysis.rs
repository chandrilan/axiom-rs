//! Evaluations of the archive that other areas use: the run time limit of
//! the monitor and the storage forecast.
//!
//! The run time limit only looks at the previous and the current UTC month,
//! the forecast reads the whole history. A missing or unreadable archive
//! means "no data".

use super::forecast::{self, Point, Until, Way};
use super::show::previous_utc_month_start;
use super::{Event, History, Query};
use crate::notify::{Level, Notify, Why};
use crate::paths::Paths;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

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

/// How the file system `name` fills (V-617): the bytes a day, the days until
/// it is full (none without growth), the days it lasts in 9 of 10 cases and
/// in 1 of 10, the days of data behind it, and when it reaches the fill level
/// the monitor alerts at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outlook {
    pub days: Option<i64>,
    pub at_least: Option<i64>,
    pub at_most: Option<i64>,
    pub per_day: i64,
    pub data_days: i64,
    /// Both ways, the average first: the numbers above are its.
    pub ways: [Way; 2],
    /// The fill level in percent and the days until then; 0 once reached.
    pub limit: u8,
    pub until_limit: Until,
}

/// So far ahead of the clock a measurement still counts, in seconds.
const AHEAD_OF_CLOCK: i64 = 600;

/// The measurements, without those dated after `now`: a clock that ran ahead
/// wrote them, and the newest would stand for the disk until then (V-618).
fn measurements(history: &History, now: i64) -> Vec<Event> {
    history
        .events(&Query {
            kind: Some("mnt".to_owned()),
            since: None,
            until: Some(now.saturating_add(AHEAD_OF_CLOCK)),
        })
        .unwrap_or_default()
}

/// The event that starts the forecast of a disk anew (V-660).
const RESET: &str = "forecast_reset";

/// From when on the forecast of `name` counts (V-660): the newest reset.
/// Older measurements stay in the archive and in the chart.
#[must_use]
pub fn forecast_since(history: &History, now: i64, name: &str) -> Option<i64> {
    history
        .events(&Query {
            kind: Some(RESET.to_owned()),
            since: None,
            until: Some(now.saturating_add(AHEAD_OF_CLOCK)),
        })
        .unwrap_or_default()
        .iter()
        .filter(|event| event.data.get("p").and_then(Value::as_str) == Some(name))
        .map(|event| event.time)
        .max()
}

/// The forecast of `name` counts only what is measured after `now` (V-660).
///
/// # Errors
/// Fails if the archive cannot be written.
pub fn forecast_reset(history: &History, now: i64, name: &str) -> crate::error::Result<()> {
    history.try_record(now, RESET, None, &[("p", Value::from(name))])
}

/// The event that leaves one step of a disk out of its forecast (V-668), or
/// takes it back in. The step is named by the measurement it starts with.
const SKIP: &str = "forecast_skip";
/// So far back `forecast-skip` lists the steps, in seconds.
const STEPS_LISTED: i64 = 30 * 86_400;

/// The starts of the steps of `name` that are left out, oldest first.
#[must_use]
pub fn forecast_skips(history: &History, now: i64, name: &str) -> Vec<i64> {
    let mut found = std::collections::BTreeSet::new();
    let events = history
        .events(&Query {
            kind: Some(SKIP.to_owned()),
            since: None,
            until: Some(now.saturating_add(AHEAD_OF_CLOCK)),
        })
        .unwrap_or_default();
    // In the order written: the last word about a step counts.
    for event in &events {
        if event.data.get("p").and_then(Value::as_str) != Some(name) {
            continue;
        }
        let Some(from) = integer(event.data.get("from")) else {
            continue;
        };
        if integer(event.data.get("x")) == Some(0) {
            found.remove(&from);
        } else {
            found.insert(from);
        }
    }
    found.into_iter().collect()
}

/// Leaves the step of `name` that starts at `from` out of the forecast, or
/// takes it back in (V-668).
///
/// # Errors
/// Fails if the archive cannot be written.
pub fn forecast_skip(
    history: &History,
    now: i64,
    name: &str,
    from: i64,
    skip: bool,
) -> crate::error::Result<()> {
    history.try_record(
        now,
        SKIP,
        None,
        &[
            ("p", Value::from(name)),
            ("from", Value::from(from)),
            ("x", Value::from(i64::from(skip))),
        ],
    )
}

/// The change from one measurement to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub from: i64,
    /// None while the next measurement has not come.
    pub to: Option<i64>,
    pub bytes: i64,
    pub skipped: bool,
}

/// The steps of the last 30 days, the newest last, to choose from.
#[must_use]
pub fn forecast_steps(
    history: &History,
    now: i64,
    name: &str,
    live: Option<(u64, u64)>,
) -> Vec<Step> {
    let Some((mut all, _)) = points(history, now, name) else {
        return Vec::new();
    };
    let under_way = append(&mut all, now, live).is_some();
    leave_out(&mut all, &forecast_skips(history, now, name));
    let count = all.len();
    all.windows(2)
        .enumerate()
        .filter(|(_, pair)| pair[1].time > pair[0].time && pair[1].time > now - STEPS_LISTED)
        .map(|(i, pair)| Step {
            from: pair[0].time,
            to: (!under_way || i + 2 < count).then_some(pair[1].time),
            bytes: pair[1].used - pair[0].used,
            skipped: pair[1].skipped,
        })
        .collect()
}

/// Adds what is used now, `(used, size)`, as one more measurement, and gives
/// its free bytes.
fn append(all: &mut Vec<Point>, now: i64, live: Option<(u64, u64)>) -> Option<i64> {
    let ((used, size), last) = (live?, all.last()?);
    let (used, total) = (i64::try_from(used).ok()?, i64::try_from(size).ok()?);
    if now <= last.time {
        return None;
    }
    let point = Point {
        time: now,
        used,
        total,
        disk: last.disk.clone(),
        kind: last.kind.clone(),
        skipped: false,
    };
    all.push(point);
    Some(total.saturating_sub(used).max(0))
}

/// Marks the steps that start at one of `skips`.
fn leave_out(all: &mut [Point], skips: &[i64]) {
    for i in 1..all.len() {
        all[i].skipped = skips.contains(&all[i - 1].time);
    }
}

/// The measurements of `name` since the last reset and its free bytes now.
fn points(history: &History, now: i64, name: &str) -> Option<(Vec<Point>, i64)> {
    let since = forecast_since(history, now, name);
    let events = measurements(history, now);
    let mut found = Vec::new();
    let mut free_now = 0;
    for event in events
        .iter()
        .filter(|event| event.data.get("p").and_then(Value::as_str) == Some(name))
        .filter(|event| since.is_none_or(|since| event.time > since))
    {
        let (Some(used), Some(free)) = (
            integer(event.data.get("u")).filter(|v| *v >= 0),
            integer(event.data.get("f")).filter(|v| *v >= 0),
        ) else {
            continue;
        };
        found.push(Point {
            time: event.time,
            used,
            total: used.saturating_add(free),
            disk: event
                .data
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_owned),
            kind: event
                .data
                .get("t")
                .and_then(Value::as_str)
                .map(str::to_owned),
            skipped: false,
        });
        free_now = free;
    }
    (!found.is_empty()).then_some((found, free_now))
}

/// For each way of `outlook` how its mean miss moved, night by night.
#[must_use]
pub fn storage_course(
    history: &History,
    now: i64,
    name: &str,
    outlook: &Outlook,
) -> Vec<Vec<(i64, i64)>> {
    let mut all = points(history, now, name).map_or_else(Vec::new, |(all, _)| all);
    leave_out(&mut all, &forecast_skips(history, now, name));
    forecast::courses(&all, &outlook.ways)
}

/// The forecast (V-445, V-523, V-617) from the whole history. `None` with
/// less than 2 days of data.
#[must_use]
pub fn storage_outlook(history: &History, now: i64, name: &str) -> Option<Outlook> {
    storage_outlook_live(history, now, name, None)
}

/// [`storage_outlook`] with what is used now, `(used, size)`, as one more
/// measurement (V-667): what was cleared or added since the night counts at
/// once, and the days are counted from there.
#[must_use]
pub fn storage_outlook_live(
    history: &History,
    now: i64,
    name: &str,
    live: Option<(u64, u64)>,
) -> Option<Outlook> {
    let (mut all, mut free) = points(history, now, name)?;
    free = append(&mut all, now, live).unwrap_or(free);
    leave_out(&mut all, &forecast_skips(history, now, name));
    let span: i64 = forecast::changes(&all).iter().map(|c| c.seconds).sum();
    if span < FORECAST_SHOWN_FROM {
        return None;
    }
    let limit = crate::storage::fill_limit(name);
    let last = all.last()?;
    let mark = i128::from(last.total) * i128::from(limit) / 100 - i128::from(last.used);
    let mark = i64::try_from(mark.max(0)).unwrap_or(i64::MAX);
    let (ways, until_limit) = forecast::ways(&all, now, free, mark);
    let way = ways[0];
    Some(Outlook {
        days: way.days,
        at_least: way.at_least,
        at_most: way.at_most,
        per_day: way.per_day,
        data_days: span / 86_400,
        ways,
        limit,
        until_limit,
    })
}

/// The time of the newest measurement of `name`: a forecast stays the same
/// until there is another one.
#[must_use]
pub fn storage_measured(history: &History, now: i64, name: &str) -> Option<i64> {
    measurements(history, now)
        .iter()
        .rev()
        .find(|event| event.data.get("p").and_then(Value::as_str) == Some(name))
        .map(|event| event.time)
}

/// The forecast of `name`, if there is data enough for a message.
fn for_message(history: &History, now: i64, name: &str) -> Option<Outlook> {
    storage_outlook(history, now, name).filter(|o| o.data_days * 86_400 >= FORECAST_MIN_SPAN)
}

/// What was last told as "1 case in 10", per disk.
const WARNED: &str = "storage-warned";
/// So few days in 1 of 10 cases are an alert.
const SOON: i64 = 7;

/// Once per night after the measurements: a disk that reaches the fill level
/// of the monitor in under 14 days, or in 1 of 10 cases in under 7, is an
/// alert; under 30 days an info message on Mondays only. A level already
/// reached is the monitor's to tell, but it does not look at the Pi.
pub fn storage_forecast(
    history: &History,
    paths: &Paths,
    notify: &dyn Notify,
    now: i64,
    is_monday: bool,
) {
    let file = paths.state_dir().join(WARNED);
    let before = std::fs::read_to_string(&file).unwrap_or_default();
    // The "1 case in 10" already told, in days, per disk (V-621).
    let mut told: BTreeMap<String, i64> = before
        .lines()
        .filter_map(|line| line.split_once(' '))
        .filter_map(|(name, days)| Some((name.to_owned(), days.parse().ok()?)))
        .collect();
    for (name, label) in [
        ("root", "the system disk"),
        ("backup", "the backup disk"),
        ("raid", "the data disk"),
        ("pi", "the backup disk of the Pi"),
    ] {
        // The Pi tells its disk only with a new copy.
        if name == "pi"
            && storage_measured(history, now, name).is_none_or(|at| now - at > 3 * 86_400)
        {
            continue;
        }
        let Some(outlook) = for_message(history, now, name) else {
            continue;
        };
        let (limit, until) = (outlook.limit, outlook.until_limit);
        let reached = until.days == Some(0);
        // Forgotten only once it is clearly over: 6 and 7 days in turns
        // would else be told every other night.
        if until.at_least.is_none_or(|days| days >= 2 * SOON) {
            told.remove(name);
        }
        if reached && name != "pi" {
            continue;
        }
        let subject = format!("AXIOM storage forecast: {label}");
        let alert = |text: String| {
            notify.notify(
                Level::Alert(Why::ActionNeeded("axiom history show --days 30")),
                &subject,
                &format!("{text} Free space or extend it before then."),
                None,
            );
        };
        match (until.days, until.at_least) {
            _ if reached => alert(format!("{label} is over {limit} % full.")),
            (Some(days), _) if days < 14 => alert(format!(
                "At the current growth, {label} is {limit} % full in about {days} days."
            )),
            (_, Some(days)) if days < SOON => {
                if told.get(name).is_none_or(|last| days < *last) {
                    told.insert(name.to_owned(), days);
                    alert(format!(
                        "{label} can be {limit} % full within {} days (1 case in 10).",
                        days.max(1)
                    ));
                }
            }
            (Some(days), _) if days < 30 && is_monday => {
                notify.notify(
                    Level::Info,
                    &subject,
                    &format!(
                        "At the current growth, {label} is {limit} % full in about {days} days."
                    ),
                    None,
                );
            }
            _ => {}
        }
    }
    let after: String = told.iter().fold(String::new(), |all, (name, days)| {
        all + name + " " + &days.to_string() + "\n"
    });
    if after != before {
        // Lost, the warning only comes once more.
        let _ = crate::fsutil::write_atomic(&file, after.as_bytes(), 0o600);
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
        assert_eq!(for_message(&history, NOW, "root"), None);
        mnt(&history, NOW, "root", 1140, 8860);
        mnt(&history, NOW + DAY, "root", 1160, 8840);
        assert!(for_message(&history, NOW + DAY, "root").is_some());
        assert_eq!(for_message(&history, NOW, "raid"), None);
    }

    #[test]
    fn a_long_history_gives_the_range_around_the_number() {
        let (_dir, history) = open();
        // 300 days with 10 bytes a day, a little up and down.
        for day in 0..30 {
            let used = 1000 + day * 100 + (day % 2) * 20;
            mnt(
                &history,
                NOW - (300 - day * 10) * DAY,
                "root",
                used,
                10_000 - used,
            );
        }
        let found = storage_outlook(&history, NOW, "root").unwrap();
        assert!(
            found.at_least.unwrap() <= found.days.unwrap()
                && found.days.unwrap() <= found.at_most.unwrap()
                && found.at_least < found.at_most,
            "{found:?}"
        );
        assert!(found.until_limit.days < found.days, "{found:?}");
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
    fn a_disk_swap_is_left_out_and_the_rest_stays() {
        let (_dir, history) = open();
        mnt(&history, NOW - 25 * DAY, "backup", 1000, 1000);
        mnt(&history, NOW - 12 * DAY, "backup", 1500, 4500); // bigger disk
        mnt(&history, NOW - 2 * DAY, "backup", 1600, 4400);
        assert_eq!(
            for_message(&history, NOW, "backup").unwrap().days,
            Some(440)
        );
    }

    #[test]
    fn a_measurement_from_a_clock_that_ran_ahead_is_left_out() {
        let (_dir, history) = open();
        mnt(&history, NOW - 10 * DAY, "root", 1000, 9000);
        mnt(&history, NOW, "root", 2000, 8000);
        let before = storage_outlook(&history, NOW, "root").unwrap();
        mnt(&history, NOW + 30 * DAY, "root", 9000, 1000);
        assert_eq!(storage_measured(&history, NOW, "root"), Some(NOW));
        assert_eq!(storage_outlook(&history, NOW, "root"), Some(before));
    }

    #[test]
    fn a_reset_starts_the_forecast_of_one_disk_anew() {
        let (_dir, history) = open();
        for name in ["root", "raid"] {
            mnt(&history, NOW - 20 * DAY, name, 9000, 1000);
            mnt(&history, NOW - 11 * DAY, name, 3000, 7000);
        }
        forecast_reset(&history, NOW - 10 * DAY, "root").unwrap();
        assert_eq!(storage_outlook(&history, NOW, "root"), None, "no data yet");
        mnt(&history, NOW - 9 * DAY, "root", 3000, 7000);
        mnt(&history, NOW, "root", 3900, 6100);
        let seen = storage_outlook(&history, NOW, "root").unwrap();
        assert_eq!((seen.per_day, seen.data_days), (100, 9));
        assert!(storage_outlook(&history, NOW, "raid").unwrap().per_day < 0);
        assert_eq!(forecast_since(&history, NOW, "root"), Some(NOW - 10 * DAY));
        assert_eq!(forecast_since(&history, NOW, "raid"), None);
    }

    /// V-667: a clean-up after the night counts at once.
    #[test]
    fn what_is_used_now_is_the_newest_measurement() {
        let (_dir, history) = open();
        mnt(&history, NOW - 11 * DAY, "root", 1000, 9000);
        mnt(&history, NOW - DAY, "root", 7000, 3000);
        let nights = storage_outlook(&history, NOW, "root").unwrap();
        assert_eq!(nights.days, Some(5));
        let live = storage_outlook_live(&history, NOW, "root", Some((800, 10_000))).unwrap();
        assert_eq!((live.days, live.data_days), (None, 11));
    }

    /// V-668: the step the operator names is left out, and no other.
    #[test]
    fn the_named_step_is_left_out_until_taken_back() {
        let (_dir, history) = open();
        mnt(&history, NOW - 20 * DAY, "root", 1000, 9000);
        mnt(&history, NOW - 11 * DAY, "root", 1900, 8100);
        mnt(&history, NOW - DAY, "root", 2900, 7100);
        let live = Some((900, 10_000));
        let steps = forecast_steps(&history, NOW, "root", live);
        let last = steps.last().unwrap();
        assert_eq!((last.from, last.to, last.bytes), (NOW - DAY, None, -2000));
        forecast_skip(&history, NOW, "root", last.from, true).unwrap();
        let seen = storage_outlook_live(&history, NOW, "root", live).unwrap();
        assert_eq!((seen.per_day, seen.data_days), (100, 19));
        // The night after gives the step its end; it stays the same step.
        mnt(&history, NOW + DAY, "root", 1000, 9000);
        let later = storage_outlook(&history, NOW + DAY, "root").unwrap();
        assert_eq!((later.per_day, later.data_days), (100, 19));
        assert!(forecast_skips(&history, NOW + DAY, "raid").is_empty());
        forecast_skip(&history, NOW + DAY, "root", last.from, false).unwrap();
        let back = storage_outlook(&history, NOW + DAY, "root").unwrap();
        assert_eq!(back.data_days, 21);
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
        let (dir, history) = open();
        let paths = Paths::with_root(dir.path());
        // root: 90 % in 7 days (growth 100 a day, 700 to go)
        mnt(&history, NOW - 10 * DAY, "root", 1000, 2000);
        mnt(&history, NOW, "root", 2000, 1000);
        // backup: 92 % in 16 days
        mnt(&history, NOW - 10 * DAY, "backup", 1000, 3000);
        mnt(&history, NOW, "backup", 2000, 2000);
        // raid: far away
        mnt(&history, NOW - 10 * DAY, "raid", 1000, 99_000);
        mnt(&history, NOW, "raid", 1001, 98_999);

        let notify = RecordingNotify::new(Channel::Matrix);
        storage_forecast(&history, &paths, &notify, NOW, false);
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
            "At the current growth, the system disk is 90 % full in about 7 days. Free space or extend it before then."
        );

        let notify = RecordingNotify::new(Channel::Matrix);
        storage_forecast(&history, &paths, &notify, NOW, true);
        let sent = notify.sent();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].0, Level::Info);
        assert_eq!(
            sent[1].2,
            "At the current growth, the backup disk is 92 % full in about 16 days."
        );
    }

    #[test]
    fn a_reached_level_is_left_to_the_monitor_except_for_the_pi() {
        let (dir, history) = open();
        let paths = Paths::with_root(dir.path());
        for name in ["root", "pi"] {
            mnt(&history, NOW - 10 * DAY, name, 9400, 600);
            mnt(&history, NOW, name, 9500, 500);
        }
        let notify = RecordingNotify::new(Channel::Matrix);
        storage_forecast(&history, &paths, &notify, NOW, false);
        let sent = notify.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!(
            sent[0].1,
            "AXIOM storage forecast: the backup disk of the Pi"
        );
        assert!(sent[0].2.contains("over 92 % full"), "{}", sent[0].2);
    }

    #[test]
    fn one_case_in_ten_comes_again_only_when_it_gets_closer() {
        let (dir, history) = open();
        let paths = Paths::with_root(dir.path());
        std::fs::create_dir_all(paths.state_dir()).unwrap();
        // Usually nothing, now and then a large upload.
        let mut used = 1000;
        for day in (0..40).rev() {
            used += if day % 13 == 0 { 2000 } else { 1 };
            mnt(&history, NOW - day * DAY, "raid", used, 12_650 - used);
        }
        let seen = for_message(&history, NOW, "raid").unwrap();
        let days = seen.until_limit.at_least.unwrap();
        assert!(
            days < SOON && seen.until_limit.days.unwrap() >= 14,
            "{seen:?}"
        );
        let sent = |at: i64| {
            let notify = RecordingNotify::new(Channel::Matrix);
            storage_forecast(&history, &paths, &notify, at, false);
            notify.sent().len()
        };
        assert_eq!((sent(NOW), sent(NOW)), (1, 0));
        // Told as later than it is now: closer, so told again.
        std::fs::write(paths.state_dir().join(WARNED), "raid 30\n").unwrap();
        assert_eq!(sent(NOW), 1);
    }
}
