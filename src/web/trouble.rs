//! What was disturbed and when, and what was updated before it (V-347).
//!
//! The monitor keeps a problem only for some hours after its end; from here
//! on every one it reported stays in `web.db`. The updates come from the
//! history.

use super::Env;
use super::stacks::Found;
use super::store::{Store, failed};
use super::view::events;
use crate::error::Result;
use crate::history::Event;
use crate::monitor::causes::Causes;
use crate::monitor::state::{Store as Monitor, state_file};
use rusqlite::params;
use serde_json::{Value, json};
use std::collections::BTreeSet;

const DAY: i64 = 86_400;
/// So far back the page looks.
const SHOWN: i64 = 26 * 7 * DAY;
const MOST: i64 = 600;
/// A cause may be noticed so much later than its consequence.
const LATER: i64 = 900;
/// The updates of so many days are shown.
const UPDATES: i64 = 90;
/// A check that found nothing wrong this long after the last failure was not
/// looked at in between: the monitor was held or the schedule paused.
const UNWATCHED: i64 = 1800;
/// Updates with a smaller gap between them belong to the same night.
const GAP: i64 = 6 * 3600;

/// New versions are news, no disturbance.
fn news(key: &str) -> bool {
    key.starts_with("versions:") || key.starts_with("upstream:")
}

/// Takes over what the monitor knows now.
///
/// # Errors
/// The database cannot be written.
pub fn record(env: &Env<'_>, store: &Store) -> Result<()> {
    if store.get("trouble-from").is_none() {
        store.put("trouble-from", &env.now.to_string())?;
    }
    // A file that cannot be read ends no problem.
    let Ok((monitor, _)) = Monitor::try_load(&state_file(env.paths, "monitor-state.tsv")) else {
        return Ok(());
    };
    let change = store.db.unchecked_transaction().map_err(failed)?;
    for (key, e) in monitor.entries() {
        // Never reported, or failing again but not long enough to count.
        if news(key) || e.alerted == 0 || (e.recovered > 0 && e.recovered < e.first) {
            continue;
        }
        // It ends when it was last seen failing if nobody looked for long
        // after that (V-451): the fault does not get that time.
        let unwatched = e.recovered - e.last_seen;
        let (ended, text) = if e.recovered > 0 && unwatched > UNWATCHED {
            let gap = crate::timefmt::duration(unwatched.unsigned_abs());
            let note = format!("{} (not looked at again for {gap})", e.detail.trim_end());
            (Some(e.last_seen), note)
        } else {
            ((e.recovered > 0).then_some(e.recovered), e.detail.clone())
        };
        change
            .execute(
                "INSERT INTO trouble (key, start, ended, seen, text) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (key, start) DO UPDATE SET ended = ?3, seen = ?4, text = ?5",
                params![key, e.first, ended, env.now, text],
            )
            .map_err(failed)?;
    }
    // The monitor dropped it without an end, such as a check that is gone.
    change
        .execute(
            "UPDATE trouble SET ended = seen WHERE ended IS NULL AND seen < ?1",
            [env.now],
        )
        .map_err(failed)?;
    change.commit().map_err(failed)
}

struct Row {
    key: String,
    start: i64,
    ended: Option<i64>,
    text: String,
}

fn kept(env: &Env<'_>, store: &Store) -> Result<Vec<Row>> {
    let mut statement = store
        .db
        .prepare_cached(
            "SELECT key, start, ended, text FROM trouble
             WHERE start >= ?1 OR ended IS NULL ORDER BY start DESC LIMIT ?2",
        )
        .map_err(failed)?;
    statement
        .query_map([env.now - SHOWN, MOST], |r| {
            Ok(Row {
                key: r.get(0)?,
                start: r.get(1)?,
                ended: r.get(2)?,
                text: r.get(3)?,
            })
        })
        .map_err(failed)?
        .collect::<rusqlite::Result<_>>()
        .map_err(failed)
}

/// The place in the list of what explains the entry `at`.
fn cause(rows: &[Row], at: usize, causes: &Causes) -> Option<usize> {
    let one = &rows[at];
    let during = |r: &Row| r.start <= one.start + LATER && r.ended.is_none_or(|e| e >= one.start);
    let found: Vec<usize> = (0..rows.len())
        .filter(|i| during(&rows[*i]) && causes.explains(&rows[*i].key, &one.key))
        .collect();
    // The first in the chain: what nothing else explains.
    found
        .iter()
        .find(|i| {
            found
                .iter()
                .all(|o| !causes.explains(&rows[*o].key, &rows[**i].key))
        })
        .or(found.first())
        .copied()
}

fn word<'a>(event: &'a Event, key: &str) -> &'a str {
    event.data.get(key).and_then(Value::as_str).unwrap_or("")
}

fn project<'a>(found: &'a Found, container: &str) -> Option<&'a str> {
    found
        .stacks
        .iter()
        .find(|(_, s)| s.containers.iter().any(|c| c.name == container))
        .map(|(id, _)| &**id)
}

/// One update: time, kind, name, before, after and its Compose project.
type Update = (i64, &'static str, String, String, String, Option<String>);

fn updates(env: &Env<'_>, found: &Found) -> Vec<Update> {
    let mut list: Vec<Update> = Vec::new();
    let mut seen = BTreeSet::new();
    // The restart after the backup and the update run name the same change;
    // the earlier one is when it happened.
    let mut containers: Vec<Event> = ["ctr", "ctu"]
        .iter()
        .flat_map(|kind| events(env, kind, UPDATES))
        .collect();
    containers.sort_by_key(|e| e.time);
    for e in &containers {
        let name = word(e, "n");
        if seen.insert((name.to_owned(), word(e, "v").to_owned())) {
            list.push((
                e.time,
                "container",
                name.to_owned(),
                word(e, "ov").to_owned(),
                word(e, "nv").to_owned(),
                project(found, name).map(str::to_owned),
            ));
        }
    }
    for (kind, shown, name, before) in [
        ("pkg", "package", "n", "o"),
        ("nc", "nextcloud", "", "o"),
        ("inst", "program", "component", "ov"),
    ] {
        for e in &events(env, kind, UPDATES) {
            let (old, new) = (word(e, before), word(e, "v"));
            let name = word(e, name);
            // `inst` is written every day, also without a change, and names
            // again what a container or Nextcloud brought.
            let known = kind == "inst"
                && (old.is_empty()
                    || list.iter().any(|u| {
                        (0..=26 * 3600).contains(&(e.time - u.0))
                            && (u.2.contains(name) || u.4 == new)
                    }));
            if old != new && !known {
                let stack = (kind == "nc").then(|| crate::aio::control::PROJECT.to_owned());
                list.push((
                    e.time,
                    shown,
                    name.to_owned(),
                    old.to_owned(),
                    new.to_owned(),
                    stack,
                ));
            }
        }
    }
    list.sort_by_key(|u| u.0);
    list
}

/// The updates night by night, the newest first, each with the disturbances
/// that began within a day after it.
fn nights(updates: &[Update], rows: &[Row], explained: &[Option<usize>]) -> Vec<Value> {
    let mut nights: Vec<&[Update]> = updates.chunk_by(|a, b| b.0 - a.0 < GAP).collect();
    nights.reverse();
    nights
        .iter()
        .map(|night| {
            let (first, last) = (night[0].0, night[night.len() - 1].0);
            let after: Vec<usize> = (0..rows.len())
                .filter(|i| {
                    explained[*i].is_none() && (first..=last + DAY).contains(&rows[*i].start)
                })
                .collect();
            let items: Vec<Value> = night
                .iter()
                .map(|(_, kind, name, old, new, stack)| json!([kind, name, old, new, stack]))
                .collect();
            json!({"at": first, "items": items, "after": after})
        })
        .collect()
}

/// What the page shows: every disturbance with the place of its cause in the
/// list, and the updates.
///
/// # Errors
/// The database cannot be read.
pub fn read(env: &Env<'_>, store: &Store, found: &Found) -> Result<Value> {
    let rows = kept(env, store)?;
    let causes = Causes::of(env.paths);
    let explained: Vec<Option<usize>> = (0..rows.len()).map(|i| cause(&rows, i, &causes)).collect();
    let list: Vec<Value> = rows
        .iter()
        .zip(&explained)
        .map(|(r, cause)| {
            let stack = r
                .key
                .strip_prefix("container:")
                .and_then(|name| project(found, name))
                .or_else(|| causes.project(&r.key))
                .filter(|id| found.stacks.contains_key(*id));
            json!([r.key, r.start, r.ended, r.text, cause, stack])
        })
        .collect();
    let from = store
        .get("trouble-from")
        .and_then(|t| t.parse::<i64>().ok());
    Ok(json!({
        "from": from, "list": list,
        "updates": nights(&updates(env, found), &rows, &explained),
    }))
}

#[cfg(test)]
mod tests {
    use super::super::Settings;
    use super::super::stacks::parse;
    use super::*;
    use crate::testing::Bench;
    use std::fmt::Write as _;

    /// 2026-12-23 11:00 UTC.
    const NOW: i64 = 1_798_023_600;

    fn with<R>(b: &Bench, now: i64, job: impl FnOnce(&Env<'_>, &Store) -> R) -> R {
        let settings = Settings::default();
        let env = Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            history: Some(&b.history),
            settings: &settings,
            hostname: "server",
            now,
            zone: &jiff::tz::TimeZone::UTC,
            fetch: &|_, _| Ok(()),
        };
        let store = Store::open(&b.dir.path().join("web.db")).unwrap();
        job(&env, &store)
    }

    fn state(b: &Bench, lines: &[(&str, i64, i64, i64)]) {
        let mut text = String::new();
        for (key, first, alerted, recovered) in lines {
            let _ = write!(
                text,
                "{key}\t3\t{first}\t{alerted}\t{alerted}\t{first}\tdown"
            );
            if *recovered > 0 {
                let _ = write!(text, "\t{recovered}");
            }
            text.push('\n');
        }
        b.write("var/lib/axiom/monitor-state.tsv", &text);
    }

    #[test]
    fn a_disturbance_stays_after_the_monitor_forgot_it() {
        let b = Bench::new();
        let list = |now| {
            with(&b, now, |env, store| {
                record(env, store).unwrap();
                read(env, store, &Found::default()).unwrap()["list"].clone()
            })
        };
        state(
            &b,
            &[
                ("disk:/", NOW - 900, NOW - 300, 0),
                ("res:load", NOW - 60, 0, 0),
                ("versions:x:update", NOW - 900, NOW, 0),
            ],
        );
        assert_eq!(
            list(NOW),
            json!([["disk:/", NOW - 900, null, "down", null, null]])
        );
        // Over, then failing again without being reported yet.
        state(&b, &[("disk:/", NOW - 900, NOW - 300, NOW + 60)]);
        assert_eq!(list(NOW + 60)[0][2], NOW + 60);
        state(&b, &[("disk:/", NOW + 120, NOW - 300, NOW + 60)]);
        assert_eq!(list(NOW + 180).as_array().unwrap().len(), 1);
        // A check that is gone ends when it was last seen.
        state(&b, &[("script:x", NOW + 200, NOW + 200, 0)]);
        assert_eq!(list(NOW + 240)[0][2], Value::Null);
        state(&b, &[]);
        assert_eq!(list(NOW + 600)[0][2], NOW + 240);
    }

    #[test]
    fn a_fault_does_not_get_the_time_nobody_looked() {
        let b = Bench::new();
        // Failing from 13 h ago, last seen 40 minutes later, found well now.
        let (began, seen) = (NOW - 13 * 3600, NOW - 13 * 3600 + 2400);
        b.write(
            "var/lib/axiom/monitor-state.tsv",
            &format!("systemd:failed\t3\t{began}\t{began}\t{began}\t{seen}\tfailed units: a.service \t{NOW}\n"),
        );
        let list = with(&b, NOW, |env, store| {
            record(env, store).unwrap();
            read(env, store, &Found::default()).unwrap()["list"].clone()
        });
        assert_eq!(list[0][2], seen);
        assert!(
            list[0][3]
                .as_str()
                .unwrap()
                .starts_with("failed units: a.service (not looked at again for "),
            "{list}"
        );
    }

    #[test]
    fn updates_stand_with_the_disturbances_after_them() {
        let b = Bench::new();
        b.write("etc/axiom/config.toml", "");
        b.write(
            "etc/axiom/services.toml",
            "[[service]]\nname = \"postgres\"\ncompose = \"/opt/docker/postgres/compose.yml\"\npaths = [\"/opt/docker/postgres\"]\n[[service]]\nname = \"matrix\"\ncompose = \"/opt/docker/matrix/compose.yml\"\npaths = [\"/opt/docker/matrix\"]\nneeds = [\"postgres\"]\n",
        );
        let night = NOW - 9 * 3600;
        let put = |time, kind, fields: &[(&str, &str)]| {
            let fields: Vec<(&str, Value)> = fields.iter().map(|(k, v)| (*k, json!(v))).collect();
            b.history.try_record(time, kind, None, &fields).unwrap();
        };
        let change = [
            ("n", "postgres"),
            ("v", "sha1"),
            ("ov", "17.1"),
            ("nv", "17.2"),
        ];
        put(night, "ctr", &change);
        put(night + 600, "ctu", &change);
        put(
            night + 700,
            "pkg",
            &[("n", "openssl"), ("o", "1"), ("v", "2")],
        );
        put(night + 800, "nc", &[("o", "35"), ("v", "35")]);
        put(
            night + 900,
            "inst",
            &[("component", "postgres"), ("ov", "17.1"), ("v", "17.2")],
        );
        put(
            night + 900,
            "inst",
            &[("component", "borg"), ("ov", "1.4.0"), ("v", "1.4.1")],
        );
        put(night + 900, "inst", &[("component", "samba"), ("v", "4")]);
        state(
            &b,
            &[
                ("container:postgres", night + 3600, night + 4000, 0),
                ("http:matrix", night + 3500, night + 4000, 0),
                ("disk:/", night - 60, night, 0),
            ],
        );
        let found = Found {
            stacks: parse(
                "{\"Names\":\"postgres\",\"State\":\"running\",\"Status\":\"Up\",\"Image\":\"postgres:17\",\"Networks\":\"a\",\"Labels\":\"com.docker.compose.project=postgres\"}\n",
            )
            .unwrap(),
            ..Found::default()
        };
        let shown = with(&b, NOW, |env, store| {
            record(env, store).unwrap();
            read(env, store, &found).unwrap()
        });
        // The database explains the address, not the other way round.
        assert_eq!(shown["list"][0][0], "container:postgres");
        assert_eq!(shown["list"][0][5], "postgres");
        assert_eq!(shown["list"][1][4], 0);
        assert_eq!(
            shown["updates"],
            json!([{"at": night, "after": [0], "items": [
                ["container", "postgres", "17.1", "17.2", "postgres"],
                ["package", "openssl", "1", "2", null],
                ["program", "borg", "1.4.0", "1.4.1", null],
            ]}])
        );
    }
}
