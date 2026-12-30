//! The data of the page "Resources" (V-384): every curve over one of the
//! ranges, per server and per container. `res.json` holds the last hour and
//! day and is written with every page, `res-long.json` the week and all days.

use super::Env;
use super::stacks::Found;
use super::store::{Store, failed};
use crate::error::Result;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;

const HOUR: i64 = 3600;
const DAY: i64 = 86_400;
/// Projects and databases have charts of their own.
const LEFT_OUT: &str = "k NOT LIKE 'conn:%' AND k NOT LIKE 'ops:%' AND k NOT LIKE 'cpu:%' AND k NOT LIKE 'mem:%'\
     AND k NOT LIKE 'h.%' AND k NOT IN ('disk.busy', 'disk.wait')";

/// Three significant digits are all a chart shows.
fn short(value: f64) -> Value {
    if value == 0.0 || !value.is_finite() {
        return json!(0);
    }
    let factor = 10f64.powf(2.0 - value.abs().log10().floor());
    let rounded = (value * factor).round() / factor;
    if rounded.fract() == 0.0 && rounded.abs() < 9.0e15 {
        #[allow(clippy::cast_possible_truncation)]
        return json!(rounded as i64);
    }
    json!(rounded)
}

/// A container, program or service of the host: it has no value in a minute
/// in which it did not run, and used nothing then (V-665).
pub(super) fn part_time(key: &str) -> bool {
    ["c.", "p.", "u."].iter().any(|p| key.starts_with(p))
}

/// A container has one curve; the server also the highest value of each step.
fn has_peak(key: &str) -> bool {
    !key.starts_with("c.") && !key.starts_with("p.") && !key.starts_with("u.")
}

/// Sum, number and highest value of one step.
#[derive(Clone, Copy)]
pub(super) struct Step {
    sum: f64,
    /// What the sum lost to rounding.
    lost: f64,
    number: u32,
    pub(super) highest: f64,
}

const EMPTY: Step = Step {
    sum: 0.0,
    lost: 0.0,
    number: 0,
    highest: f64::MIN,
};

impl Step {
    /// The summation of `AVG` in `SQLite` (Kahan, Babuska, Neumaier), so that
    /// the values are the same to the last bit.
    fn add(&mut self, value: f64) {
        let sum = self.sum + value;
        self.lost += if self.sum.abs() > value.abs() {
            (self.sum - sum) + value
        } else {
            (value - sum) + self.sum
        };
        self.sum = sum;
        self.number += 1;
        self.highest = self.highest.max(value);
    }

    /// `None` for a step without a value.
    pub(super) fn average(&self) -> Option<f64> {
        (self.number > 0).then(|| (self.sum + self.lost) / f64::from(self.number))
    }
}

/// The measurements `sql` gives (time, key, value, from `start` on) in steps
/// of `step` seconds, per key that `wanted` lets through; a line ends with its
/// last value. Added up here: for `GROUP BY` `SQLite` sorts every row first,
/// which takes several times as long (millions of rows for the weeks).
pub(super) fn steps(
    store: &Store,
    sql: &str,
    start: i64,
    step: i64,
    count: usize,
    wanted: fn(&str) -> bool,
) -> Result<BTreeMap<String, Vec<Step>>> {
    let mut found: HashMap<String, Vec<Step>> = HashMap::new();
    let mut statement = store.db.prepare(sql).map_err(failed)?;
    let mut rows = statement.query([start]).map_err(failed)?;
    while let Some(row) = rows.next().map_err(failed)? {
        let time: i64 = row.get(0).map_err(failed)?;
        let Ok(at) = usize::try_from((time - start) / step) else {
            continue;
        };
        if at >= count {
            continue;
        }
        let key = row
            .get_ref(1)
            .map_err(failed)?
            .as_str()
            .map_err(|e| failed(e.into()))?;
        let value: f64 = row.get(2).map_err(failed)?;
        if !found.contains_key(key) {
            if !wanted(key) {
                continue;
            }
            found.insert(key.to_owned(), Vec::new());
        }
        if let Some(line) = found.get_mut(key) {
            if line.len() <= at {
                line.resize(at + 1, EMPTY);
            }
            line[at].add(value);
        }
    }
    Ok(found.into_iter().collect())
}

/// The days that are packed already, from `start` on: the rows of a day go
/// with its packing, and the weeks reach further back than the rows.
fn add_packed(
    store: &Store,
    lines: &mut BTreeMap<String, Vec<Step>>,
    start: i64,
    step: i64,
    count: usize,
) -> Result<()> {
    let end = start.saturating_add(step.saturating_mul(i64::try_from(count).unwrap_or(0)));
    let mut day = start - start.rem_euclid(DAY);
    while day < end {
        let (times, of) = super::pack::samples(store, day)?;
        day += DAY;
        for (key, values) in of.iter().filter(|(key, _)| shown(key)) {
            for (time, value) in times.iter().zip(values) {
                let (Some(value), Ok(at)) =
                    (value, usize::try_from((time - start).div_euclid(step)))
                else {
                    continue;
                };
                if at >= count {
                    continue;
                }
                let line = lines.entry(key.clone()).or_default();
                if line.len() <= at {
                    line.resize(at + 1, EMPTY);
                }
                line[at].add(*value);
            }
        }
    }
    Ok(())
}

/// `count` steps of `step` seconds from `start` on: per key the average and
/// the highest value of each, `null` where nothing was measured.
fn range(store: &Store, start: i64, step: i64, count: usize) -> Result<Value> {
    let sql = "SELECT t, k, v FROM sample WHERE t >= ?1";
    let mut found = steps(store, sql, start, step, count, shown)?;
    add_packed(store, &mut found, start, step, count)?;
    // Those count over every minute that was measured.
    let measured: Vec<u32> = found
        .get("cpu")
        .map(|line| line.iter().map(|one| one.number).collect())
        .unwrap_or_default();
    for (_, line) in found.iter_mut().filter(|(key, _)| part_time(key)) {
        for (one, minutes) in line.iter_mut().zip(&measured) {
            if one.number > 0 {
                one.number = one.number.max(*minutes);
            }
        }
    }
    let lines = found
        .into_iter()
        .map(|(key, line)| {
            let mut values = (vec![Value::Null; count], vec![Value::Null; count]);
            for (at, one) in line.iter().enumerate() {
                if let Some(average) = one.average() {
                    values.0[at] = short(average);
                    values.1[at] = short(one.highest);
                }
            }
            (key, values)
        })
        .collect();
    Ok(written(start, step, lines))
}

/// The last `steps` steps of `step` seconds, the running one from `last` on.
/// Those that are over stay as they are and are worked out once; only the
/// running one is read anew (V-536, V-623).
fn kept_range(store: &Store, name: &str, last: i64, step: i64, steps: usize) -> Result<Value> {
    let of = format!("{last}/{}", crate::version());
    let kept = store
        .get(name)
        .and_then(|t| serde_json::from_str::<(String, Value)>(&t).ok())
        .filter(|(kept_of, _)| *kept_of == of);
    let mut whole = if let Some((_, closed)) = kept {
        closed
    } else {
        let back = step * i64::try_from(steps - 1).unwrap_or(0);
        let closed = range(store, last - back, step, steps - 1)?;
        store.put(name, &json!([of, closed]).to_string())?;
        closed
    };
    let running = range(store, last, step, 1)?;
    for part in ["avg", "max"] {
        let (Some(lines), Some(last)) = (whole[part].as_object_mut(), running[part].as_object())
        else {
            continue;
        };
        for key in last.keys() {
            lines
                .entry(key.clone())
                .or_insert_with(|| Value::Array(vec![Value::Null; steps - 1]));
        }
        for (key, line) in lines {
            if let Some(line) = line.as_array_mut() {
                line.push(last.get(key).map_or(Value::Null, |v| v[0].clone()));
            }
        }
    }
    Ok(whole)
}

/// No look back begins later than this (the year 5138).
const LATEST: i64 = 100_000_000_000;

/// A window of the past (V-552) as the page shows a range, from the files of
/// the days: `from` in seconds, `count` steps of `step` seconds.
#[must_use]
pub fn past(dir: &Path, query: &str) -> Value {
    let number = |key: &str| {
        query
            .split('&')
            .find_map(|p| p.strip_prefix(key)?.strip_prefix('='))
            .and_then(|v| v.parse::<i64>().ok())
    };
    let (Some(from), Some(step @ (60 | 300 | 3600)), Some(count @ 1..=400)) =
        (number("from"), number("step"), number("n"))
    else {
        return Value::Null;
    };
    // Bounded: the days are added up from here.
    let from = from.clamp(0, LATEST);
    let from = from - from % step;
    let end = from.saturating_add(step * count);
    let steps = usize::try_from(count).unwrap_or(0);
    // Per key: sum, number and highest value of each step.
    let mut lines: BTreeMap<String, Vec<(f64, u32, f64)>> = BTreeMap::new();
    let mut day = from - from % DAY;
    while day < end {
        let read = ["n", "m"]
            .iter()
            .find_map(|kind| fs::read(dir.join(format!("{day}{kind}"))).ok())
            .and_then(|data| super::pack::unpack_samples(&data).ok());
        day += DAY;
        let Some((times, of)) = read else { continue };
        for (key, values) in of.iter().filter(|(key, _)| shown(key)) {
            for (time, value) in times.iter().zip(values) {
                let Some(value) = value.filter(|_| (from..end).contains(time)) else {
                    continue;
                };
                let line = lines
                    .entry(key.clone())
                    .or_insert_with(|| vec![(0.0, 0, f64::MIN); steps]);
                if let Some(at) = usize::try_from((time - from) / step)
                    .ok()
                    .and_then(|i| line.get_mut(i))
                {
                    *at = (at.0 + value, at.1 + 1, at.2.max(value));
                }
            }
        }
    }
    let measured: Vec<u32> = lines
        .get("cpu")
        .map(|line| line.iter().map(|at| at.1).collect())
        .unwrap_or_default();
    // As in `range`: over every minute.
    for (_, line) in lines.iter_mut().filter(|(key, _)| part_time(key)) {
        for (at, minutes) in line.iter_mut().zip(&measured) {
            if at.1 > 0 {
                at.1 = at.1.max(*minutes);
            }
        }
    }
    let lines = lines
        .into_iter()
        .map(|(key, line)| {
            let part = |pick: fn(&(f64, u32, f64)) -> f64| {
                line.iter()
                    .map(|at| {
                        if at.1 == 0 {
                            Value::Null
                        } else {
                            short(pick(at))
                        }
                    })
                    .collect()
            };
            (key, (part(|at| at.0 / f64::from(at.1)), part(|at| at.2)))
        })
        .collect();
    written(from, step, lines)
}

/// The keys [`LEFT_OUT`] lets through.
fn shown(key: &str) -> bool {
    !["conn:", "ops:", "cpu:", "mem:", "h."]
        .iter()
        .any(|p| key.starts_with(p))
        && !["disk.busy", "disk.wait"].contains(&key)
}

fn written(start: i64, step: i64, lines: BTreeMap<String, (Vec<Value>, Vec<Value>)>) -> Value {
    let mut average = Map::new();
    let mut peak = Map::new();
    for (key, (values, highest)) in lines {
        if has_peak(&key) {
            peak.insert(key.clone(), Value::Array(highest));
        }
        average.insert(key, Value::Array(values));
    }
    json!({"start": start, "step": step, "avg": average, "max": peak})
}

/// Every day since the beginning.
fn days(store: &Store) -> Result<Value> {
    let sql = format!("SELECT k, t, avg, high FROM dayline WHERE {LEFT_OUT} ORDER BY t");
    let first: Option<i64> = store
        .db
        .query_row("SELECT MIN(t) FROM dayline", [], |row| row.get(0))
        .map_err(failed)?;
    let last: Option<i64> = store
        .db
        .query_row("SELECT MAX(t) FROM dayline", [], |row| row.get(0))
        .map_err(failed)?;
    let (Some(first), Some(last)) = (first, last) else {
        return Ok(written(0, DAY, BTreeMap::new()));
    };
    let count = usize::try_from((last - first) / DAY + 1).unwrap_or(0);
    let mut lines: BTreeMap<String, (Vec<Value>, Vec<Value>)> = BTreeMap::new();
    let mut statement = store.db.prepare(&sql).map_err(failed)?;
    let mut rows = statement.query([]).map_err(failed)?;
    while let Some(row) = rows.next().map_err(failed)? {
        let key: String = row.get(0).map_err(failed)?;
        let t: i64 = row.get(1).map_err(failed)?;
        let at = usize::try_from((t - first) / DAY).unwrap_or(count);
        if at >= count {
            continue;
        }
        let line = lines
            .entry(key)
            .or_insert_with(|| (vec![Value::Null; count], vec![Value::Null; count]));
        line.0[at] = short(row.get(2).map_err(failed)?);
        line.1[at] = short(row.get(3).map_err(failed)?);
    }
    Ok(written(first, DAY, lines))
}

pub(super) fn cores(env: &Env<'_>) -> usize {
    fs::read_to_string(env.paths.root().join("proc/stat"))
        .unwrap_or_default()
        .lines()
        .filter(|l| {
            l.strip_prefix("cpu")
                .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
        })
        .count()
        .max(1)
}

/// The containers and the project of each.
fn projects(found: &Found) -> BTreeMap<&str, &str> {
    found
        .stacks
        .iter()
        .flat_map(|(id, stack)| {
            stack
                .containers
                .iter()
                .map(move |c| (c.name.as_str(), id.as_str()))
        })
        .collect()
}

/// `res.json`: the last hour in minutes and the last day in five minutes.
///
/// # Errors
/// The database cannot be read.
pub fn near(env: &Env<'_>, store: &Store, found: &Found) -> Result<Value> {
    let minute = env.now - env.now.rem_euclid(60);
    let five = env.now - env.now.rem_euclid(300);
    Ok(json!({
        "at": env.now,
        "cores": cores(env),
        "line": env.settings.line,
        "projects": projects(found),
        "boot": super::sample::since_boot(env),
        "hour": range(store, minute - HOUR + 60, 60, 60)?,
        "day": kept_range(store, "kept:near-day", five, 300, 288)?,
    }))
}

/// `res-long.json`: the last two weeks in hours (the one before for comparing)
/// and every day.
///
/// # Errors
/// The database cannot be read.
pub fn far(env: &Env<'_>, store: &Store) -> Result<Value> {
    let hour = env.now - env.now.rem_euclid(HOUR);
    Ok(json!({
        "at": env.now,
        "week": kept_range(store, "kept:far-weeks", hour, HOUR, 336)?,
        "days": days(store)?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// V-665: a service that ran in one of four minutes counts a quarter.
    #[test]
    fn what_did_not_run_counts_over_every_measured_minute() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("web.db")).unwrap();
        for n in 0..4_i64 {
            let mut values = vec![("cpu".to_owned(), 10.0)];
            if n == 0 {
                values.push(("u.cpu:axiom-monitor".to_owned(), 12.0));
                values.push(("c.cpu:job".to_owned(), 40.0));
            }
            store.measure(6000 + n * 60, &values).unwrap();
        }
        let found = range(&store, 6000, 600, 1).unwrap();
        assert_eq!(found["avg"]["u.cpu:axiom-monitor"], json!([3]));
        assert_eq!(found["avg"]["c.cpu:job"], json!([10]));
        store
            .summarize(6200, &jiff::tz::TimeZone::UTC, true)
            .unwrap();
        let days = days(&store).unwrap();
        assert_eq!(days["avg"]["c.cpu:job"], json!([10]));
        assert_eq!(found["avg"]["cpu"], json!([10]));
    }

    #[test]
    fn steps_add_up_as_the_database_does() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("web.db")).unwrap();
        let start = 6000;
        for n in 0..400_i32 {
            // Sizes far apart, so that a plain sum would round differently.
            let value = [1.0e11, 0.1, -3.3, 7.0e-4][usize::try_from(n % 4).unwrap()] * f64::from(n);
            let time = start + i64::from(n) * 7;
            store.measure(time, &[("cpu".to_owned(), value)]).unwrap();
        }
        let sql = "SELECT t, k, v FROM sample WHERE t >= ?1";
        let ours = steps(&store, sql, start, 600, 100, |_| true).unwrap();
        let theirs: Vec<(f64, f64)> = store
            .db
            .prepare("SELECT AVG(v), MAX(v) FROM sample GROUP BY (t - 6000) / 600")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(std::result::Result::unwrap)
            .collect();
        let ours: Vec<(u64, u64)> = ours["cpu"]
            .iter()
            .map(|s| (s.average().unwrap().to_bits(), s.highest.to_bits()))
            .collect();
        let theirs: Vec<(u64, u64)> = theirs
            .iter()
            .map(|(a, m)| (a.to_bits(), m.to_bits()))
            .collect();
        assert_eq!(ours, theirs);
    }

    #[test]
    fn packed_days_are_part_of_the_weeks() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("web.db")).unwrap();
        store.measure(DAY + 60, &[("cpu".to_owned(), 7.0)]).unwrap();
        super::super::pack::tidy(&store, 30 * DAY).unwrap();
        let found = range(&store, DAY, HOUR, 2).unwrap();
        assert!(found.to_string().contains('7'), "{found}");
    }

    #[test]
    fn steps_hold_the_average_and_for_the_server_the_highest_value() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("web.db")).unwrap();
        for (t, v) in [(600, 10.0), (660, 30.0), (900, 5.0)] {
            store
                .measure(
                    t,
                    &[
                        ("cpu".to_owned(), v),
                        ("c.cpu:app".to_owned(), v),
                        ("cpu:blog".to_owned(), v),
                    ],
                )
                .unwrap();
        }
        let seen = range(&store, 600, 300, 3).unwrap();
        assert_eq!(seen["avg"]["cpu"], json!([20, 5, null]));
        assert_eq!(seen["max"]["cpu"], json!([30, 5, null]));
        assert_eq!(seen["avg"]["c.cpu:app"], json!([20, 5, null]));
        assert_eq!(seen["max"]["c.cpu:app"], Value::Null);
        assert_eq!(seen["avg"]["cpu:blog"], Value::Null);
        // The day put together from the steps that are over and the running
        // one is the day worked out in one go, before and after new values.
        let whole = |five: i64| range(&store, five - DAY + 300, 300, 288).unwrap();
        for _ in 0..2 {
            assert_eq!(kept_range(&store, "d", 900, 300, 288).unwrap(), whole(900));
        }
        store
            .measure(
                960,
                &[("cpu".to_owned(), 50.0), ("cpu:new".to_owned(), 1.0)],
            )
            .unwrap();
        assert_eq!(kept_range(&store, "d", 900, 300, 288).unwrap(), whole(900));
        // A window of the past from the file of its day is the same.
        let files = tempfile::tempdir().unwrap();
        fs::write(
            files.path().join("0n"),
            super::super::pack::sample_file(&store, 0).unwrap(),
        )
        .unwrap();
        let back = past(files.path(), "from=600&step=300&n=3");
        assert_eq!(back, range(&store, 600, 300, 3).unwrap());
        assert_eq!(past(files.path(), "from=600&step=1&n=3"), Value::Null);
        assert_eq!(short(1234.0), json!(1230));
        assert_eq!(short(0.012_34), json!(0.0123));
    }
}
