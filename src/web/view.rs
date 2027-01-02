//! `data.json`: everything the page shows, from named fields only.

use super::caddy::Outcome;
use super::country::Countries;
use super::place::{Place, Places};
use super::stacks::{self, Found};
use super::store::{BIN, CLASSES, Store, failed, quantile};
use super::{Env, Settings};
use crate::error::Result;
use crate::history::{Event, Query};
use crate::timefmt::format_epoch;
use rusqlite::params;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Raised when a field changes its meaning: an open page then loads itself
/// again.
const FORMAT: u32 = 6;
const DAY: i64 = 86_400;
/// How often the running versions are asked for (a call per program).
const VERSIONS_EVERY: i64 = 900;

/// What an update found out before the snapshot is built.
pub struct Seen<'a> {
    pub found: &'a Found,
    pub log: &'a Outcome,
    pub places: &'a Places,
    pub land: Option<&'a Countries>,
    pub outside: Value,
}

fn rounded(value: f64) -> Value {
    let shown = if value.abs() >= 100.0 {
        value.round()
    } else {
        (value * 100.0).round() / 100.0
    };
    json!(shown)
}

fn map(env: &Env<'_>, found: &Found, settings: &Settings) -> Value {
    let data = env.paths.data_mount();
    let on_data = |mounts: &[String]| {
        data.as_ref()
            .is_some_and(|disk| mounts.iter().any(|m| Path::new(m).starts_with(disk)))
    };
    let list: Vec<Value> = found
        .stacks
        .iter()
        .map(|(id, stack)| {
            json!({
                "id": id,
                "state": stack.state(),
                "store": stack.is_store(),
                "containers": stack.containers.iter().map(|c| json!({
                    "name": c.name, "image": c.image, "version": c.version,
                    "state": c.state, "status": c.status,
                    "store": c.is_store(), "data": on_data(&c.mounts),
                    "mounts": c.mounts, "networks": c.networks,
                    "rights": found.details.get(&c.name).map(|d| json!({
                        "privileged": d.privileged, "capabilities": d.capabilities,
                        "user": d.user, "host": d.host_network,
                    })),
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({"proxy": settings.proxy, "stacks": list, "links": found.links, "problem": found.problem})
}

/// Worked out once for every measurement and version: replaying the past
/// takes too long for every minute.
fn once<T: serde::Serialize + serde::de::DeserializeOwned>(
    store: &Store,
    key: &str,
    measured: i64,
    work: impl FnOnce() -> Option<T>,
) -> Option<T> {
    let of = format!("{measured}/{}", crate::version());
    let kept = store
        .get(key)
        .and_then(|t| serde_json::from_str::<(String, T)>(&t).ok());
    if let Some((kept_of, found)) = kept
        && kept_of == of
    {
        return Some(found);
    }
    let found = work()?;
    // Not kept, it is only worked out again.
    let _ = store.put(key, &json!([of, found]).to_string());
    Some(found)
}

/// For parts that hardly move within minutes (V-536): worked out anew every
/// `seconds` and by every new version.
fn kept_for(
    env: &Env<'_>,
    store: &Store,
    key: &str,
    seconds: i64,
    work: impl FnOnce() -> Result<Value>,
) -> Result<Value> {
    let of = format!("{}/{}", env.now.div_euclid(seconds), crate::version());
    let kept = store
        .get(key)
        .and_then(|t| serde_json::from_str::<(String, Value)>(&t).ok());
    if let Some((kept_of, found)) = kept
        && kept_of == of
    {
        return Ok(found);
    }
    let found = work()?;
    store.put(key, &json!([of, found]).to_string())?;
    Ok(found)
}

/// Under which name a result for a disk is kept: a reset (V-660) makes it
/// another one, though nothing new was measured.
fn kept_key(what: &str, history: &crate::history::History, now: i64, name: &str) -> String {
    let since = crate::history::forecast_since(history, now, name).unwrap_or(0);
    let skips = crate::history::forecast_skips(history, now, name);
    format!("{what}:{name}:{since}:{skips:?}")
}

/// From when on the forecast of a disk counts, for the chart.
fn since(env: &Env<'_>, name: &str) -> Option<i64> {
    crate::history::forecast_since(env.history?, env.now, name)
}

/// The forecast of a disk.
fn outlook(
    now: i64,
    history: &crate::history::History,
    store: &Store,
    name: &str,
    live: Option<(u64, u64)>,
) -> Option<crate::history::Outlook> {
    let kept = if live.is_some() { "outlook" } else { "nights" };
    let measured = crate::history::storage_measured(history, now, name)?;
    // Worked out anew with a measurement, and when a percent of the disk more
    // or less is used (V-667).
    let percent = live.map_or(0, |(used, size)| used.saturating_mul(100) / size.max(1));
    once(
        store,
        &kept_key(kept, history, now, name),
        measured
            .saturating_mul(1000)
            .saturating_add(i64::try_from(percent).unwrap_or(0)),
        || crate::history::storage_outlook_live(history, now, name, live),
    )
}

/// The ways of the forecast as the page shows them.
fn ways(env: &Env<'_>, store: &Store, name: &str, found: &crate::history::Outlook) -> Value {
    let course = env.history.and_then(|history| {
        let measured = crate::history::storage_measured(history, env.now, name)?;
        let key = kept_key("course", history, env.now, name);
        once(store, &key, measured, || {
            Some(crate::history::storage_course(
                history, env.now, name, found,
            ))
        })
    });
    json!({"all": found.ways, "course": course})
}

fn disks(env: &Env<'_>, store: &Store) -> Value {
    let mut mounts: Vec<(&str, &str, PathBuf)> = vec![("system", "root", PathBuf::from("/"))];
    mounts.extend(env.paths.data_mount().map(|m| ("data", "raid", m)));
    mounts.push(("backup", "backup", env.paths.backup_mount()));
    let pi = pi_disk(env, store);
    Value::Array(
        mounts
            .into_iter()
            .map(|(id, name, mount)| {
                let live = stacks::disk(env, &mount);
                let (used, all) = live.unzip();
                // The calculation that raises the alert, up to now.
                let outlook = env
                    .history
                    .and_then(|h| outlook(env.now, h, store, name, live));
                let full_in = outlook.and_then(|o| o.days);
                let range = outlook.map(|o| (o.at_least, o.at_most));
                let trend = outlook.map(|o| (o.per_day, o.data_days));
                let ways = outlook.map(|o| ways(env, store, name, &o));
                // Files that can still be made, in percent used.
                let inodes = rustix::fs::statvfs(&mount)
                    .ok()
                    .filter(|s| s.f_files > 0)
                    .map(|s| 100 - s.f_ffree.saturating_mul(100) / s.f_files);
                let limit = outlook.map(|o| (o.limit, o.until_limit.days));
                // The services are measured at night only: what they add
                // stands beside the pace of the nights, not the live one.
                let nights = env
                    .history
                    .and_then(|h| self::outlook(env.now, h, store, name, None))
                    .map(|o| o.ways.map(|w| w.per_day));
                json!({"id": id, "name": name, "used": used, "all": all, "full_in": full_in, "range": range, "trend": trend, "limit": limit, "ways": ways, "inodes": inodes, "since": since(env, name), "nights": nights})
            })
            .chain(pi)
            .collect(),
    )
}

/// The backup disk of the Pi, as far as the Pi told it.
fn pi_disk(env: &Env<'_>, store: &Store) -> Option<Value> {
    let last = events(env, "mnt", 36_500)
        .into_iter()
        .rev()
        .find(|e| e.data.get("p").and_then(Value::as_str) == Some("pi"))?;
    let number = |key: &str| last.data.get(key).and_then(Value::as_u64);
    let (used, free) = (number("u")?, number("f")?);
    let outlook = env
        .history
        .and_then(|h| outlook(env.now, h, store, "pi", None));
    Some(json!({
        "id": "pi-disk", "name": "pi", "used": used, "all": used + free,
        "full_in": outlook.and_then(|o| o.days),
        "range": outlook.map(|o| (o.at_least, o.at_most)),
        "trend": outlook.map(|o| (o.per_day, o.data_days)),
        "limit": outlook.map(|o| (o.limit, o.until_limit.days)),
        "ways": outlook.map(|o| ways(env, store, "pi", &o)),
        "told": last.time,
        "since": since(env, "pi"),
    }))
}

pub(super) fn events(env: &Env<'_>, kind: &str, days: i64) -> Vec<Event> {
    env.history
        .and_then(|h| {
            h.events(&Query {
                kind: (!kind.is_empty()).then(|| kind.to_owned()),
                since: Some(env.now - days * DAY),
                until: None,
            })
            .ok()
        })
        .unwrap_or_default()
}

/// The steps of the last nights: run, name, exit status, start and end.
fn nights(env: &Env<'_>) -> Value {
    Value::Array(
        events(env, "step", 90)
            .iter()
            .filter_map(|e| {
                let took = e.data.get("d")?.as_i64()?;
                Some(json!([
                    e.data.get("run")?,
                    e.data.get("s")?,
                    e.data.get("st")?,
                    e.time - took,
                    e.time
                ]))
            })
            .collect(),
    )
}

/// What the steps of the nights consist of (V-550): the phases the runs
/// entered and when services went away and came back.
fn inside(env: &Env<'_>, kind: &str, field: &str) -> Value {
    events(env, kind, 35)
        .iter()
        .filter_map(|e| Some(json!([e.time, e.data.get(field)?])))
        .collect()
}

/// The use of the disks in percent, once per night.
fn growth(env: &Env<'_>) -> Value {
    let mut lines: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for event in events(env, "mnt", 36_500) {
        let number = |key: &str| event.data.get(key).and_then(Value::as_u64);
        let (Some(name), Some(used), Some(free)) = (
            event.data.get("p").and_then(Value::as_str),
            number("u"),
            number("f"),
        ) else {
            continue;
        };
        let all = (used + free).max(1);
        let tenths = u128::from(used) * 1000 / u128::from(all);
        lines.entry(name.to_owned()).or_default().push(json!([
            event.time,
            u64::try_from(tenths).unwrap_or(0),
            used
        ]));
    }
    json!(lines)
}

fn problems(env: &Env<'_>) -> Value {
    let muted = crate::monitor::muted::Muted::load(env.paths);
    let (store, _) = crate::monitor::state::Store::load(&crate::monitor::state::state_file(
        env.paths,
        "monitor-state.tsv",
    ));
    let mut list: Vec<Value> = store
        .entries()
        .iter()
        .filter(|(key, e)| e.open() && !muted.dismissed(key))
        .map(|(key, e)| json!({"key": key, "text": e.detail, "since": e.first}))
        .collect();
    let known: Vec<String> = store.entries().keys().cloned().collect();
    list.extend(
        crate::health::open_findings(env.paths)
            .into_iter()
            .filter(|(_, key, _)| !known.contains(&format!("health:{key}")))
            .map(|(_, key, text)| json!({"key": format!("health:{key}"), "text": text, "since": null})),
    );
    let lines = crate::health::finding_lines(env.paths);
    for finding in &mut list {
        let kept = finding["key"]
            .as_str()
            .and_then(|k| k.strip_prefix("health:"))
            .and_then(|k| lines.get(k));
        if let Some(kept) = kept {
            finding["lines"] = json!(kept);
        }
    }
    Value::Array(list)
}

fn versions(env: &Env<'_>, store: &Store) -> Result<Value> {
    if let Some((at, kept)) = store
        .get("versions")
        .and_then(|t| serde_json::from_str::<(i64, Value)>(&t).ok())
        && (0..VERSIONS_EVERY).contains(&(env.now - at))
    {
        return Ok(kept);
    }
    let loaded = crate::versions::spec::load(env.paths);
    let rows = crate::versions::rows(env.runner, env.paths, &loaded.components, env.now);
    let list: Value = rows
        .iter()
        .map(|(row, status)| {
            json!({
                "name": row.title,
                "running": row.running.as_ref().map(|v| &v.text),
                "latest": row.latest.as_ref().map(|v| &v.text),
                "new": *status == crate::versions::Status::Update,
                "notes": row.notes.as_ref().filter(|n| n.starts_with("https://")),
            })
        })
        .collect();
    store.put("versions", &json!([env.now, list]).to_string())?;
    Ok(list)
}

/// The rows of a query as lists of JSON values.
pub(super) fn rows(
    store: &Store,
    sql: &str,
    parameters: &[&dyn rusqlite::ToSql],
    columns: usize,
) -> Result<Vec<Vec<Value>>> {
    let mut statement = store.db.prepare_cached(sql).map_err(failed)?;
    statement
        .query_map(parameters, |row| {
            (0..columns)
                .map(|i| {
                    Ok(match row.get_ref(i)? {
                        rusqlite::types::ValueRef::Integer(n) => json!(n),
                        rusqlite::types::ValueRef::Real(n) => rounded(n),
                        rusqlite::types::ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
                        _ => Value::Null,
                    })
                })
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(failed)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failed)
}

/// Answer times: the middle and the slowest five percent, per key.
fn times(store: &Store, by: &str, since: i64) -> Result<BTreeMap<String, Value>> {
    // Times over all services are without the cockpit's own requests (V-468).
    let without = if by == "stack" {
        String::new()
    } else {
        format!(" AND stack != '{}'", super::caddy::COCKPIT)
    };
    let sql = format!(
        "SELECT CAST({by} AS TEXT), class, SUM(n) FROM lat WHERE t >= ?1{without} GROUP BY 1, 2"
    );
    let mut counts: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    for row in rows(store, &sql, &[&since], 3)? {
        let (Some(key), Some(class), Some(n)) = (row[0].as_str(), row[1].as_u64(), row[2].as_u64())
        else {
            continue;
        };
        let list = counts
            .entry(key.to_owned())
            .or_insert_with(|| vec![0; CLASSES.len()]);
        if let Some(slot) = usize::try_from(class).ok().and_then(|c| list.get_mut(c)) {
            *slot += n;
        }
    }
    Ok(counts
        .into_iter()
        .map(|(key, c)| (key, json!([quantile(&c, 50), quantile(&c, 95)])))
        .collect())
}

/// Comparison with earlier days, the slowest paths, the failed ones and the
/// number of visitors.
fn closer(env: &Env<'_>, store: &Store, start: i64) -> Result<Value> {
    // The same hours of yesterday and of last week, if they were recorded.
    let since: Option<i64> = store
        .db
        .query_row("SELECT MIN(t) FROM agg", [], |row| row.get(0))
        .map_err(failed)?;
    let mut before = serde_json::Map::new();
    for (name, days) in [("day", 1), ("week", 7)] {
        let from = start - days * DAY;
        if since.is_some_and(|t| t <= from) {
            let sums = rows(
                store,
                "SELECT src, stack, SUM(n), SUM(CASE verdict WHEN 'failed' THEN n ELSE 0 END), SUM(bytes)
                 FROM agg WHERE t >= ?1 AND t < ?2 GROUP BY 1, 2",
                &[&from, &(env.now - days * DAY)],
                5,
            )?;
            before.insert(name.to_owned(), json!(sums));
        }
    }
    // Asked for at least three times; the middle value, so that one slow
    // answer does not count.
    let slowest = rows(
        store,
        "SELECT stack, line, src = 'server', c, ms, top FROM (
             SELECT stack, line, src, ms, ROW_NUMBER() OVER w AS place,
                    COUNT(*) OVER p AS c, MAX(ms) OVER p AS top
             FROM req WHERE t >= ?1 AND ms IS NOT NULL
             WINDOW p AS (PARTITION BY stack, line, src = 'server'), w AS (p ORDER BY ms))
         WHERE c >= 3 AND place = (c + 1) / 2 ORDER BY ms DESC LIMIT 60",
        &[&start],
        6,
    )?;
    let errors = rows(
        store,
        "SELECT stack, line, status, COUNT(*), MIN(t), MAX(t), src = 'server' FROM req
         WHERE t >= ?1 AND verdict = 'failed' GROUP BY 1, 2, 3, 7 ORDER BY 6 DESC LIMIT 80",
        &[&(env.now - 7 * DAY)],
        7,
    )?;
    let addresses: i64 = store
        .db
        .query_row(
            "SELECT COUNT(DISTINCT ip) FROM req WHERE t >= ?1",
            [start],
            |row| row.get(0),
        )
        .map_err(failed)?;
    Ok(json!({"before": before, "slowest": slowest, "errors": errors, "addresses": addresses}))
}

/// The single requests of the last minutes, which the map plays as they
/// were: time, origin, answer, project, country.
fn played(env: &Env<'_>, store: &Store, seen: &Seen<'_>) -> Result<Vec<Vec<Value>>> {
    let mut list = rows(
        store,
        "SELECT t, src, verdict, stack, ip FROM req WHERE t >= ?1 ORDER BY t DESC LIMIT 1500",
        &[&(env.now - 180)],
        5,
    )?;
    for row in &mut list {
        row[4] = json!(country(seen, row[4].as_str().unwrap_or("")));
    }
    list.reverse();
    Ok(list)
}

/// `home`, a country, or empty if it is not known.
fn country<'a>(seen: &Seen<'a>, ip: &str) -> &'a str {
    if seen.places.of(ip) == Place::Outside {
        seen.land.and_then(|l| l.of(ip)).unwrap_or("")
    } else {
        "home"
    }
}

/// Where the running hour ends.
fn next_hour(now: i64) -> i64 {
    now - now.rem_euclid(3600) + 3600
}

/// Requests per country: all, failed, attack attempts, addresses.
fn world(env: &Env<'_>, store: &Store, seen: &Seen<'_>) -> Result<Value> {
    if seen.land.is_none() {
        return Ok(Value::Null);
    }
    let mut spans = serde_json::Map::new();
    for (name, days) in [("day", 1), ("week", 7)] {
        let mut sums: BTreeMap<&str, [i64; 4]> = BTreeMap::new();
        for row in rows(
            store,
            "SELECT ip, SUM(n), SUM(failed), SUM(scanner) FROM hits WHERE t >= ?1 GROUP BY ip",
            &[&(next_hour(env.now) - days * DAY)],
            4,
        )? {
            let sum = sums
                .entry(country(seen, row[0].as_str().unwrap_or("")))
                .or_default();
            for (i, slot) in sum.iter_mut().take(3).enumerate() {
                *slot += row[i + 1].as_i64().unwrap_or(0);
            }
            sum[3] += 1;
        }
        spans.insert(name.to_owned(), json!(sums));
    }
    Ok(Value::Object(spans))
}

/// Fewer than this in one hour is never unusual: requests, failed ones, bytes.
const FLOOR: [i64; 3] = [500, 100, 500_000_000];
/// How far above the highest usual hour it has to be.
const ABOVE: i64 = 3;
/// Days that make up "usual", and how many must have been recorded.
const USUAL: i64 = 14;
const KNOWN: i64 = 7;

/// Hours of the last day in which a service had far more requests, failed
/// ones or sent bytes from outside than ever at that time of day in the two
/// weeks before (V-388). Per service and kind the highest hour.
fn unusual(env: &Env<'_>, store: &Store) -> Result<Value> {
    let now = env.now / 3600;
    let first: Option<i64> = store
        .db
        .query_row("SELECT MIN(t) FROM agg", [], |row| row.get(0))
        .map_err(failed)?;
    let Some(first) = first.map(|t| t / 3600) else {
        return Ok(Value::Null);
    };
    // Too new to know what is usual.
    if now - first < (KNOWN + 1) * 24 {
        return Ok(Value::Null);
    }
    let mut hours: BTreeMap<String, BTreeMap<i64, [i64; 3]>> = BTreeMap::new();
    for row in rows(
        store,
        "SELECT stack, t / 3600, SUM(n), SUM(CASE verdict WHEN 'failed' THEN n ELSE 0 END),
                SUM(bytes) FROM agg WHERE t >= ?1 AND src != 'server' GROUP BY 1, 2",
        &[&((now - (USUAL + 2) * 24) * 3600)],
        5,
    )? {
        hours
            .entry(row[0].as_str().unwrap_or("").to_owned())
            .or_default()
            .insert(
                row[1].as_i64().unwrap_or(0),
                [2, 3, 4].map(|i| row[i].as_i64().unwrap_or(0)),
            );
    }
    let mut found = Vec::new();
    for (stack, seen) in &hours {
        for (kind, name) in ["requests", "failed", "bytes"].into_iter().enumerate() {
            let highest = (now - 23..=now)
                .filter_map(|hour| {
                    let n = seen.get(&hour)?[kind];
                    // The same time of day, an hour to each side.
                    let usual = (1..=USUAL)
                        .flat_map(|day| (-1..=1).map(move |by| hour - day * 24 + by))
                        .filter_map(|h| seen.get(&h).map(|x| x[kind]))
                        .max()
                        .unwrap_or(0);
                    (n >= FLOOR[kind] && n > usual * ABOVE).then_some((n, hour * 3600, usual))
                })
                .max();
            if let Some((n, at, usual)) = highest {
                found.push(json!([stack, name, at, n, usual]));
            }
        }
    }
    Ok(Value::Array(found))
}

/// What one country did in one range.
#[derive(Default)]
struct Land {
    /// Project → all, failed, attack attempts.
    stacks: BTreeMap<String, [i64; 3]>,
    /// The same for every step of the range.
    times: Vec<[i64; 3]>,
    /// Addresses asked for in attack attempts.
    tried: BTreeMap<String, i64>,
}

/// What a click on a country shows: which services, when, and what was tried.
fn lands(env: &Env<'_>, store: &Store, seen: &Seen<'_>) -> Result<Value> {
    if seen.land.is_none() {
        return Ok(Value::Null);
    }
    let mut spans = serde_json::Map::new();
    for (name, step, count) in [("day", 3600, 24), ("week", DAY, 7)] {
        // Whole hours: the sums are kept by the hour (V-631).
        let from = next_hour(env.now) - step * count;
        let count = usize::try_from(count).unwrap_or(0);
        let mut all: BTreeMap<&str, Land> = BTreeMap::new();
        for row in rows(
            store,
            "SELECT ip, stack, (t - ?1) / ?2, SUM(n), SUM(failed), SUM(scanner) FROM hits
             WHERE t >= ?1 GROUP BY 1, 2, 3",
            &[&from, &step],
            6,
        )? {
            let land = all
                .entry(country(seen, row[0].as_str().unwrap_or("")))
                .or_default();
            land.times.resize(count, [0; 3]);
            let at = usize::try_from(row[2].as_i64().unwrap_or(0))
                .unwrap_or(0)
                .min(count.saturating_sub(1));
            let stack = row[1].as_str().unwrap_or("").to_owned();
            let sums = [3, 4, 5].map(|i| row[i].as_i64().unwrap_or(0));
            for (i, n) in sums.into_iter().enumerate() {
                land.stacks.entry(stack.clone()).or_default()[i] += n;
                if let Some(slot) = land.times.get_mut(at) {
                    slot[i] += n;
                }
            }
        }
        for row in rows(
            store,
            "SELECT ip, line, SUM(n) FROM tries WHERE t >= ?1 GROUP BY 1, 2",
            &[&from],
            3,
        )? {
            if let Some(land) = all.get_mut(country(seen, row[0].as_str().unwrap_or(""))) {
                let line = row[1].as_str().unwrap_or("").to_owned();
                *land.tried.entry(line).or_default() += row[2].as_i64().unwrap_or(0);
            }
        }
        let all: BTreeMap<&str, Value> = all
            .into_iter()
            .filter(|(c, _)| *c != "home")
            .map(|(c, land)| {
                let mut stacks: Vec<(String, [i64; 3])> = land.stacks.into_iter().collect();
                stacks.sort_by(|a, b| b.1[0].cmp(&a.1[0]).then_with(|| a.0.cmp(&b.0)));
                stacks.truncate(8);
                let mut tried: Vec<(String, i64)> = land.tried.into_iter().collect();
                tried.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                tried.truncate(5);
                (
                    c,
                    json!({"stacks": stacks, "times": land.times, "tried": tried}),
                )
            })
            .collect();
        spans.insert(
            name.to_owned(),
            json!({"from": from, "step": step, "lands": all}),
        );
    }
    Ok(Value::Object(spans))
}

/// The last hour by minute for the moving picture at the top: requests,
/// failed ones, processor, temperature.
fn pulse(env: &Env<'_>, store: &Store) -> Result<Value> {
    let from = env.now - env.now.rem_euclid(60) - 3600;
    let requests = rows(
        store,
        "SELECT (t - ?1) / 60, COUNT(*), SUM(verdict = 'failed') FROM req WHERE t >= ?1 GROUP BY 1",
        &[&from],
        3,
    )?;
    let lines = rows(
        store,
        "SELECT k, (t - ?1) / 60, v FROM sample WHERE t >= ?1 AND k IN ('cpu', 'temp.cpu') ORDER BY t",
        &[&from],
        3,
    )?;
    Ok(json!({"from": from, "requests": requests, "lines": lines}))
}

/// V-672: per service and side what came in and went out, over a day, a week
/// and thirty days, and since when it is counted.
fn volume(env: &Env<'_>, store: &Store) -> Result<Vec<Vec<Value>>> {
    rows(
        store,
        "SELECT stack, side,
                SUM(CASE WHEN t >= ?1 THEN received ELSE 0 END), SUM(CASE WHEN t >= ?1 THEN sent ELSE 0 END),
                SUM(CASE WHEN t >= ?2 THEN received ELSE 0 END), SUM(CASE WHEN t >= ?2 THEN sent ELSE 0 END),
                SUM(received), SUM(sent), MIN(t)
         FROM volume WHERE t >= ?3 GROUP BY 1, 2",
        &[&(env.now - DAY), &(env.now - 7 * DAY), &(env.now - 30 * DAY)],
        9,
    )
}

fn traffic(env: &Env<'_>, store: &Store, seen: &Seen<'_>) -> Result<Value> {
    let log = seen.log;
    if env.settings.caddy_logs.is_empty() {
        return Ok(Value::Null);
    }
    let start = env.now - env.now.rem_euclid(BIN) - DAY + BIN;
    let hour = env.now - 3600;
    // 288 sums of five minutes: requests, failed, of people, their failed, bytes.
    let bins = rows(
        store,
        "SELECT t, SUM(n), SUM(CASE verdict WHEN 'failed' THEN n ELSE 0 END),
                SUM(CASE WHEN src IN ('device','home','app','browser') THEN n ELSE 0 END),
                SUM(CASE WHEN verdict = 'failed' AND src IN ('device','home','app','browser') THEN n ELSE 0 END),
                SUM(bytes)
         FROM agg WHERE t >= ?1 GROUP BY t ORDER BY t",
        &[&start],
        6,
    )?;
    let flows = rows(
        store,
        "SELECT src, verdict, stack, SUM(n), SUM(bytes) FROM agg WHERE t >= ?1 GROUP BY 1, 2, 3",
        &[&start],
        5,
    )?;
    let recent = rows(
        store,
        "SELECT src, verdict, stack, COUNT(*), SUM(bytes) FROM req WHERE t >= ?1 GROUP BY 1, 2, 3",
        &[&hour],
        5,
    )?;
    let hours = rows(
        store,
        "SELECT stack, (t - ?1) / 1800, SUM(n) FROM agg WHERE t >= ?1 GROUP BY 1, 2",
        &[&start],
        3,
    )?;
    let days = rows(
        store,
        "SELECT t / 3600 * 3600, SUM(n) FROM agg WHERE t >= ?1 GROUP BY 1 ORDER BY 1",
        &[&(env.now - 28 * DAY)],
        2,
    )?;
    // Of every kind of answer some, so that rare ones are not pushed out.
    let tail = rows(
        store,
        "SELECT t, src, who, ip, verdict, stack, line, status, ms, program FROM (
             SELECT *, ROW_NUMBER() OVER (PARTITION BY src, verdict, stack ORDER BY t DESC) AS place
             FROM req WHERE t >= ?1)
         WHERE place <= 12 ORDER BY t DESC LIMIT 600",
        &[&(env.now - DAY)],
        10,
    )?;
    let programs = rows(
        store,
        "SELECT src, program, n FROM (
             SELECT src, program, COUNT(*) AS n,
                    ROW_NUMBER() OVER (PARTITION BY src ORDER BY COUNT(*) DESC) AS place
             FROM req WHERE t >= ?1 GROUP BY 1, 2)
         WHERE place <= 6 ORDER BY src, n DESC",
        &[&start],
        3,
    )?;
    let guests = rows(
        store,
        "SELECT ip, COUNT(*), MIN(t), MAX(t), COUNT(DISTINCT line), SUM(verdict = 'ok') FROM req
         WHERE t >= ?1 AND ip IN (SELECT ip FROM req WHERE src = 'scanner' AND t >= ?1)
         GROUP BY ip ORDER BY 2 DESC LIMIT 12",
        &[&(env.now - DAY)],
        6,
    )?;
    // Comparisons, slowest paths, errors: five minutes old is as good (V-539).
    let looked = kept_for(env, store, "kept:closer", 300, || closer(env, store, start))?;
    let mut tried = store
        .db
        .prepare_cached(
            "SELECT line FROM req WHERE t >= ?2 AND ip = ?1 AND src = 'scanner' GROUP BY line ORDER BY COUNT(*) DESC LIMIT 3",
        )
        .map_err(failed)?;
    let guests: Vec<Value> = guests
        .into_iter()
        .map(|mut guest| {
            let lines: Vec<String> = tried
                .query_map(
                    params![guest[0].as_str().unwrap_or(""), env.now - DAY],
                    |row| row.get(0),
                )
                .map(|found| found.filter_map(std::result::Result::ok).collect())
                .unwrap_or_default();
            guest.push(json!(lines));
            Value::Array(guest)
        })
        .collect();
    Ok(json!({
        "volume": volume(env, store)?,
        "line": super::count::months(store),
        "start": start, "bin": BIN, "bins": bins, "flows": flows, "hour": recent, "halves": hours,
        "days": days, "tail": tail, "programs": programs, "before": looked["before"], "slowest": looked["slowest"], "errors": looked["errors"], "guests": guests, "addresses": looked["addresses"],
        "times": times(store, "stack", start)?, "slow": times(store, "t", start)?,
        "all": times(store, "'all'", start)?,
        "played": played(env, store, seen)?,
        // Countries over a day and a week: ten minutes old is as good.
        "world": kept_for(env, store, "kept:world", 600, || world(env, store, seen))?,
        "lands": kept_for(env, store, "kept:lands", 600, || lands(env, store, seen))?, "unusual": unusual(env, store)?,
        "logs": log.logs, "unread": log.unread, "unknown": log.unknown,
    }))
}

/// The curves of the page, without those of containers, programs and
/// databases.
fn server_curve(key: &str) -> bool {
    !["conn:", "ops:", "c.", "p.", "h."]
        .iter()
        .any(|p| key.starts_with(p))
}

/// The measurements of the last day in quarters of an hour, the newest
/// values, and the usual range from the last week.
fn measured(env: &Env<'_>, store: &Store) -> Result<Value> {
    let start = env.now - env.now.rem_euclid(900) - DAY + 900;
    let sql = "SELECT t, k, v FROM sample WHERE t >= ?1";
    // Far more steps than a day has: a clock that was ahead leaves later ones.
    let series: Vec<Value> =
        super::resources::steps(store, sql, start, 900, 100_000, server_curve)?
            .into_iter()
            .flat_map(|(key, line)| {
                line.into_iter()
                    .enumerate()
                    .filter_map(move |(at, one)| Some(json!([key, at, rounded(one.average()?)])))
            })
            .collect();
    let newest = rows(
        store,
        "SELECT k, v FROM sample WHERE t = (SELECT MAX(t) FROM sample) AND k NOT LIKE 'conn:%' AND k NOT LIKE 'ops:%' AND k NOT LIKE 'c.%' AND k NOT LIKE 'p.%' AND k NOT LIKE 'h.%'",
        &[],
        2,
    )?;
    // Without the outer two percent on each side. A week hardly changes within
    // an hour, and reading it costs half a second.
    let usual = kept_for(env, store, "kept:usual", 3600, || {
        Ok(json!(rows(
            store,
            "SELECT k, MIN(v), MAX(v), COUNT(*) FROM (
                 SELECT k, v, PERCENT_RANK() OVER (PARTITION BY k ORDER BY v) AS place
                 FROM sample WHERE t >= ?1 AND t % 300 < 60 AND k NOT LIKE 'conn:%' AND k NOT LIKE 'ops:%' AND k NOT LIKE 'c.%' AND k NOT LIKE 'p.%' AND k NOT LIKE 'h.%')
             WHERE place BETWEEN 0.02 AND 0.98 GROUP BY k",
            &[&(env.now - 7 * DAY)],
            4,
        )?))
    })?;
    Ok(json!({"start": start, "bin": 900, "series": series, "now": newest, "usual": usual}))
}

/// `long.json`: every day since the beginning.
///
/// # Errors
/// The database cannot be read.
pub fn long(env: &Env<'_>, store: &Store) -> Result<Value> {
    let days = rows(
        store,
        "SELECT t, stack, src = 'server', SUM(n), SUM(failed), SUM(bytes)
         FROM daily GROUP BY 1, 2, 3 ORDER BY 1",
        &[],
        6,
    )?;
    let mut lines = serde_json::Map::new();
    for key in [
        "cpu",
        "mem.used",
        "temp.cpu",
        "temp.disk",
        "net.in",
        "net.out",
        "net.internet.in",
        "net.internet.out",
        "net.home.in",
        "net.home.out",
        "power.cpu",
    ] {
        lines.insert(
            key.to_owned(),
            json!(rows(
                store,
                "SELECT t, avg, low, high FROM dayline WHERE k = ?1 ORDER BY t",
                &[&key],
                4,
            )?),
        );
    }
    let size =
        |name: &str| std::fs::metadata(env.paths.state_dir().join(name)).map_or(0, |m| m.len());
    Ok(
        json!({"at": env.now, "days": days, "lines": lines, "databases": super::databases::long(store)?, "space": super::space::long(store)?, "smart": super::load::smart(env), "bytes": size("web.db") + size("history.db")}),
    )
}

/// Every systemd service and its state (V-426).
fn units(env: &Env<'_>) -> Vec<[String; 4]> {
    let call = crate::exec::Command::new(
        "systemctl",
        &crate::failedunits::ALL,
        std::time::Duration::from_secs(30),
    );
    env.runner.run(&call).map_or_else(
        |_| Vec::new(),
        |out| crate::failedunits::services(&out.stdout),
    )
}

/// Builds the whole snapshot.
///
/// # Errors
/// The database cannot be read.
pub fn build(
    env: &Env<'_>,
    store: &Store,
    seen: &Seen<'_>,
    lap: &mut dyn FnMut(&str),
) -> Result<Value> {
    let found = seen.found;
    let night = crate::nightly::state::read(env.paths);
    let (copied, copy) = stacks::second_copy(env);
    let pi = crate::offsite::pi_version(env.paths);
    let (doors, domains) = super::door::read(env, store, found)?;
    let btrfs = super::raid::found(env);
    let mut data = json!({
        "format": FORMAT,
        "at": env.now,
        "offset": format_epoch(env.now, env.zone, "%:z"),
        "cores": super::resources::cores(env),
        "host": env.hostname,
        "axiom": crate::version(),
        "source": crate::selfupdate::SOURCE_URL,
        "gate": super::gate::in_use(env.paths),
        "map": timed(lap, "map", map(env, found, env.settings)),
        "doors": doors,
        "domains": domains,
        "disks": timed(lap, "disks", disks(env, store)),
        "problems": problems(env),
        "alerts": {
            "until": crate::kv::epoch(&env.paths.state_dir().join("monitor-hold"), "until")
                .filter(|until| *until > env.now),
            "muted": crate::monitor::muted::Muted::load(env.paths).keys().collect::<Vec<_>>(),
        },
        "restart": env.paths.root().join("run/reboot-required").exists(),
        "boot": boot_time(env.paths.root()),
        "backup": crate::kv::epoch(&env.paths.backup_success_file(), "timestamp"),
        "night": night.map(|n| json!({
            "at": n.finished_at, "status": n.status, "seconds": n.duration_seconds,
        })),
        "copy": {"at": copied, "status": copy, "version": pi.as_ref().map(|p| &p.0), "seen": pi.as_ref().map(|p| p.1)},
        "nights": timed(lap, "nights", nights(env)),
        "backups": timed(lap, "backups", super::backups::read(env, found)),
        "fetches": super::backups::fetches(env, super::backups::DAYS),
        "growth": timed(lap, "growth", growth(env)),
        "jobs": super::own::jobs(env, store)?,
        "own": super::own::read(env),
        // Until the stream is there, and without it once a minute.
        "live": super::feed::Watch::default().look(env.paths, env.history, env.now),
        "versions": timed(lap, "versions", versions(env, store)?),
        "journal": journal(env),
        "traffic": timed(lap, "traffic", traffic(env, store, seen)?),
        "measured": timed(lap, "measured", measured(env, store)?),
        "pulse": timed(lap, "pulse", pulse(env, store)?),
        "outside": seen.outside,
        "trouble": timed(lap, "trouble", super::trouble::read(env, store, found)?),
        "databases": timed(lap, "databases", kept_for(env, store, "kept:databases", 300, || super::databases::read(env, store, found))?),
        "safety": timed(lap, "safety", super::safety::read(env, store, &|ip| country(seen, ip).to_owned())?),
        "space": super::space::read(store),
        "unused": super::space::unused(store),
        "btrfsuse": super::space::used_up(store),
        "load": timed(lap, "load", super::load::read(env, store)?),
        "raid": super::raid::read(env, &btrfs),
        "server": timed(lap, "server", super::server::read(env, store, found)?),
    });
    // V-773: on its own, the list above is as long as the macro takes.
    data["failed"] = json!(super::wish::failures(&events(env, "action", 1), env.now));
    // Added on their own: one literal more would be too deep for the macro.
    data["pools"] = super::raid::pools(env, store, &btrfs);
    data["start"] = json!(super::wish::start_page(env.paths));
    data["phases"] = inside(env, "phase", "p");
    data["stops"] = inside(env, "svc", "st");
    let half_lives = data["disks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|disk| {
            let half_life = disk["ways"]["all"][0]["half_life"].as_u64()?;
            Some((
                disk["id"].as_str()?.to_owned(),
                u16::try_from(half_life).ok()?,
            ))
        })
        .collect();
    let mut growth = super::space::growth(store, &half_lives)?;
    for disk in data["disks"].as_array_mut().into_iter().flatten() {
        let id = disk["id"].as_str().unwrap_or_default().to_owned();
        disk["services"] = json!(growth.remove(&id));
    }
    data["roles"] = super::raid::roles(env, store, &btrfs);
    super::raid::dropouts(env, store, &mut data["raid"]);
    data["units"] = json!(units(env));
    Ok(data)
}

/// The fields of an event the page words itself (V-770).
const TOLD: [&str; 13] = [
    "st",
    "d",
    "n",
    "o",
    "v",
    "ov",
    "nv",
    "u",
    "c",
    "what",
    "key",
    "by",
    "component",
];

/// The last events worth a line of their own.
fn journal(env: &Env<'_>) -> Vec<Value> {
    events(env, "", 3)
        .iter()
        .rev()
        .filter(|e| {
            !matches!(
                e.kind.as_str(),
                "mnt" | "repo" | "inst" | "step" | "svc" | "arc" | "phase"
            )
        })
        .take(60)
        .map(|e| {
            // What the page says in words of its own; the text is for the
            // kinds it has none for.
            let told: serde_json::Map<String, Value> = TOLD
                .iter()
                .filter_map(|k| Some(((*k).to_owned(), e.data.get(*k)?.clone())))
                .collect();
            json!([
                e.time,
                e.kind,
                crate::history::show::describe(e)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
                told
            ])
        })
        .collect()
}

/// `value`, once `lap` has heard that it is worked out.
fn timed<T>(lap: &mut dyn FnMut(&str), part: &str, value: T) -> T {
    lap(&format!("  {part}"));
    value
}

pub(super) fn boot_time(root: &Path) -> Option<i64> {
    std::fs::read_to_string(root.join("proc/stat"))
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn an_hour_far_above_the_usual_of_that_time_of_day_is_unusual() {
        let b = Bench::new();
        let store = Store::open(&b.paths.state_dir().join("web.db")).unwrap();
        let zone = jiff::tz::TimeZone::UTC;
        let settings = crate::web::Settings::default();
        let now = 1_798_023_600;
        let env = Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            history: None,
            settings: &settings,
            hostname: "",
            now,
            zone: &zone,
            fetch: &|_, _| Ok(()),
        };
        let add = |t: i64, stack: &str, src: &str, n: i64| {
            store
                .db
                .execute(
                    "INSERT INTO agg VALUES (?1,?2,?3,'ok',?4,0)",
                    params![t, stack, src, n],
                )
                .unwrap();
        };
        // Without a week of history nothing is said.
        add(now - 3600, "blog", "browser", 5000);
        assert_eq!(unusual(&env, &store).unwrap(), Value::Null);
        for day in 1..=10 {
            add(now - day * DAY - 3600, "blog", "browser", 1000);
            // Busy every night: usual, however many.
            add(now - day * DAY - 7200, "sync", "app", 9000);
        }
        add(now - 7200, "sync", "app", 9500);
        // The server asking itself does not count.
        add(now - 300, "own", "server", 90_000);
        assert_eq!(
            unusual(&env, &store).unwrap(),
            json!([["blog", "requests", (now - 3600) / 3600 * 3600, 5000, 1000]])
        );
    }
}
