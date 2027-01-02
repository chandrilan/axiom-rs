//! The copies of every service (V-345): original, Borg, Pi, each with its
//! age; what the last nights added; how long a service was away; and what a
//! complete restore has to read, with the speed at which the last full check
//! read the repository.

use super::Env;
use super::stacks::Found;
use super::view::events;
use crate::history::Event;
use crate::kv;
use crate::services::project_name;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// So many days of archives and absences are shown.
pub(super) const DAYS: i64 = 14;
/// Longer than this nothing is away for a run: its end was never noted.
const LONGEST: i64 = 86_400;
const AIO: &str = crate::aio::control::PROJECT;

fn number(event: &Event, key: &str) -> Option<i64> {
    event.data.get(key)?.as_i64()
}

fn word<'a>(event: &'a Event, key: &str) -> &'a str {
    event.data.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Joins `stop` and `start` of the event `svc`: project, from, to. What has
/// no end is left out: it is away now, or nobody noted its end.
fn joined(events: &[Event]) -> Vec<(String, i64, i64)> {
    let mut open: BTreeMap<&str, i64> = BTreeMap::new();
    let mut found = Vec::new();
    for event in events {
        let name = word(event, "n");
        if word(event, "st") == "stop" {
            // A second try to stop: away since the first one.
            let since = open.entry(name).or_insert(event.time);
            if event.time - *since > LONGEST {
                *since = event.time;
            }
        } else if let Some(since) = open.remove(name)
            && event.time - since <= LONGEST
        {
            found.push((name.to_owned(), since, event.time));
        }
    }
    found
}

/// The name of a folder of Compose files → the project on the map.
fn on_map<'a>(found: &'a Found, folder: &'a str) -> &'a str {
    found
        .stacks
        .iter()
        .find(|(_, s)| {
            s.compose
                .as_deref()
                .is_some_and(|c| project_name(c) == folder)
        })
        .map_or(folder, |(id, _)| id)
}

/// When which project was away: project, from, to.
#[must_use]
pub fn away(env: &Env<'_>, found: &Found, days: i64) -> Value {
    joined(&events(env, "svc", days))
        .iter()
        .map(|(name, from, to)| json!([on_map(found, name), from, to]))
        .collect()
}

/// When the Pi fetched: from, to, how it ended. A session that broke off has
/// no end in the history and is left out.
#[must_use]
pub fn fetches(env: &Env<'_>, days: i64) -> Value {
    let mut begun = None;
    let mut found = Vec::new();
    let mut both = events(env, "offg", days);
    both.extend(events(env, "pip", days));
    both.sort_by_key(|e| e.time);
    for event in &both {
        match event.kind.as_str() {
            "offg" => begun = matches!(word(event, "st"), "ok" | "stale").then_some(event.time),
            "pip" => {
                if let Some(from) = begun.take() {
                    found.push(json!([from, event.time, word(event, "st")]));
                }
            }
            _ => {}
        }
    }
    json!(found)
}

/// Bytes per second and when: the newest full check that ended well reads
/// and unpacks everything in the repository.
fn speed(env: &Env<'_>) -> Option<(i64, i64)> {
    let check = events(env, "bchk", 400).into_iter().rev().find(|e| {
        word(e, "mode") == "full" && word(e, "st") == "ok" && number(e, "d").is_some_and(|d| d > 0)
    })?;
    let size = events(env, "repo", 400)
        .iter()
        .filter(|e| word(e, "n") == word(&check, "r"))
        .min_by_key(|e| (e.time - check.time).abs())
        .and_then(|e| number(e, "b"))?;
    Some((size / number(&check, "d")?, check.time))
}

/// Sessions of the Pi closer to the last one than this belong to its fetch.
const FETCH_SPAN: i64 = 6 * 3600;

/// V-748: what the Pi's last fetch was made of. `moved`: what the Pi says it
/// took; `new`: what the backups added since the fetch before it; `net`: by
/// how much the repositories grew or shrank in that time; `since`: what the
/// backups added since the last fetch, for the one to come.
fn fetched_parts(env: &Env<'_>, archives: &[Event]) -> Value {
    let done: Vec<i64> = events(env, "pip", DAYS)
        .iter()
        .filter(|e| word(e, "st") == "ok")
        .map(|e| e.time)
        .collect();
    let Some(&at) = done.last() else {
        return Value::Null;
    };
    // I-14: the sessions of one night are one fetch.
    let first = done.partition_point(|t| *t <= at - FETCH_SPAN);
    let (before, sessions) = done.split_at(first);
    let added = |from: i64, to: i64| -> i64 {
        archives
            .iter()
            .filter(|e| e.time > from && e.time <= to)
            .filter_map(|e| number(e, "w"))
            .sum()
    };
    let since = added(at, env.now);
    let Some(&before) = before.last() else {
        return json!({"since": since});
    };
    let sizes = events(env, "repo", DAYS);
    let size_at = |t: i64| {
        let mut newest: BTreeMap<&str, i64> = BTreeMap::new();
        for e in sizes.iter().filter(|e| e.time <= t) {
            if let Some(bytes) = number(e, "b") {
                newest.insert(word(e, "n"), bytes);
            }
        }
        (!newest.is_empty()).then(|| newest.values().sum::<i64>())
    };
    // The Pi tells the bytes after each session; an older word is of another
    // fetch. The last word alone is all of it only after a single session.
    let told: Vec<i64> = events(env, "pulled", DAYS)
        .iter()
        .filter(|e| sessions.first().is_some_and(|from| e.time >= *from))
        .filter_map(|e| number(e, "b"))
        .collect();
    let moved = if told.is_empty() {
        crate::offsite::PullResult::read(env.paths)
            .filter(|r| sessions.len() == 1 && r.arrived() && r.at >= at - 3600)
            .and_then(|r| r.bytes)
            .and_then(|b| i64::try_from(b).ok())
    } else {
        Some(told.iter().sum())
    };
    json!({
        "at": at,
        "moved": moved,
        "new": added(before, at),
        "net": size_at(at).zip(size_at(before)).map(|(now, then)| now - then),
        "since": since,
    })
}

/// The services with their copies.
#[must_use]
pub fn read(env: &Env<'_>, found: &Found) -> Value {
    let archives = events(env, "arc", DAYS);
    let manifest =
        crate::backup::manifest::read(&env.paths.backup_archives_file()).unwrap_or_default();
    let services = crate::lists::service_defs_of(env.paths).unwrap_or_default();
    // Name of the archive → project on the map.
    let mut names: BTreeMap<String, Option<String>> = services
        .iter()
        .map(|s| {
            let folder = s.compose.as_deref().map(project_name);
            let stack = folder.map(|f| on_map(found, &f).to_owned());
            (s.name.clone(), stack)
        })
        .collect();
    let whole = kv::epoch(&env.paths.backup_success_file(), "timestamp");
    // V-461: one archive a night for all services; its sizes are of all.
    let night: Vec<&Event> = archives
        .iter()
        .filter(|e| word(e, "n").is_empty())
        .collect();
    let shown = |events: &[&Event]| {
        events
            .iter()
            .map(|e| {
                json!([
                    e.time,
                    number(e, "o"),
                    number(e, "c"),
                    number(e, "w"),
                    number(e, "f"),
                    number(e, "d"),
                ])
            })
            .collect::<Vec<_>>()
    };
    if services.is_empty() {
        // One archive with everything.
        if whole.is_some() {
            names.insert(String::new(), None);
        }
    } else if manifest.contains_key("rest") {
        names.entry("rest".to_owned()).or_default();
    }
    let aio = kv::epoch(&env.paths.aio_success_file(), "timestamp");
    if aio.is_some() {
        names.insert(AIO.to_owned(), Some(AIO.to_owned()));
    }
    // The Pi has what was there when its last complete fetch began.
    let pull = env.paths.offsite_pull_file();
    let fetched = kv::epoch(&pull, "started_at").or_else(|| kv::epoch(&pull, "served_at"));
    let list: Vec<Value> = names
        .iter()
        .map(|(name, stack)| {
            let nights: Vec<&Event> = archives.iter().filter(|e| word(e, "n") == name).collect();
            // A service of its own has no sizes: the nights up to the last
            // one that held it are its times (older ones carry its name).
            let own = (name == AIO || services.is_empty()).then_some(&nights);
            let mut times: BTreeSet<i64> = nights.iter().map(|e| e.time).collect();
            if own.is_none()
                && let Some(last) = manifest.get(name).copied()
            {
                times.extend(night.iter().map(|e| e.time).filter(|t| *t <= last));
                times.insert(last);
            }
            // Before the first event only the marker of the last one is known.
            if times.is_empty() {
                times.extend(match name.as_str() {
                    AIO => aio,
                    "" => whole,
                    name => manifest.get(name).copied(),
                });
            }
            let there = fetched.and_then(|t| times.range(..=t).next_back());
            // V-553: one empty or missing path keeps the whole service out of
            // the confirmed ones; the page names it.
            let empty: Vec<&String> = services
                .iter()
                .filter(|s| s.name == *name)
                .flat_map(|s| &s.paths)
                .filter(|p| {
                    !crate::backup::holds_files(&env.paths.root().join(p.trim_start_matches('/')))
                })
                .collect();
            json!({
                "empty": empty,
                "name": name, "stack": stack, "borg": times.last(), "pi": there,
                "nights": own.map_or_else(Vec::new, |found| shown(found)),
            })
        })
        .collect();
    let night = if services.is_empty() {
        Vec::new()
    } else {
        shown(&night)
    };
    json!({"services": list, "night": night, "away": away(env, found, DAYS), "speed": speed(env), "fetch": fetched_parts(env, &archives)})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    const NOW: i64 = 1_798_023_600;

    fn with<T>(b: &Bench, look: impl Fn(&Env<'_>) -> T) -> T {
        let zone = jiff::tz::TimeZone::UTC;
        let settings = super::super::Settings::default();
        look(&Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            history: Some(&b.history),
            settings: &settings,
            hostname: "",
            now: NOW,
            zone: &zone,
            fetch: &|_, _| Ok(()),
        })
    }

    fn note(b: &Bench, at: i64, kind: &str, fields: &[(&str, Value)]) {
        b.history.try_record(at, kind, None, fields).unwrap();
    }

    #[test]
    fn the_fetch_is_told_apart_into_new_data_and_growth() {
        // V-748.
        let b = Bench::new();
        let arc = |at, bytes: i64| note(&b, at, "arc", &[("n", json!("")), ("w", json!(bytes))]);
        let repo = |at, bytes: i64| note(&b, at, "repo", &[("n", json!("r")), ("b", json!(bytes))]);
        repo(NOW - 200_000, 1000);
        note(&b, NOW - 100_000, "pip", &[("st", json!("ok"))]);
        arc(NOW - 50_000, 70);
        repo(NOW - 49_000, 1040);
        note(&b, NOW - 40_000, "pip", &[("st", json!("ok"))]);
        arc(NOW - 1000, 5);
        let told = crate::offsite::PullResult {
            at: NOW - 39_900,
            status: "ok".to_owned(),
            bytes: Some(300),
            ..Default::default()
        };
        std::fs::create_dir_all(b.paths.state_dir()).unwrap();
        std::fs::write(
            b.paths.state_dir().join("last-pi-result"),
            format!("at={}\nstatus=ok\nbytes=300\n", told.at),
        )
        .unwrap();
        let parts = with(&b, |env| fetched_parts(env, &events(env, "arc", DAYS)));
        assert_eq!(
            parts,
            json!({"at": NOW - 40_000, "moved": 300, "new": 70, "net": 40, "since": 5})
        );
    }

    #[test]
    fn two_sessions_of_one_night_are_one_fetch() {
        // I-14: 20 minutes of fetching, then one of 1 s with 386 B.
        let b = Bench::new();
        note(&b, NOW - 100_000, "pip", &[("st", json!("ok"))]);
        note(&b, NOW - 5000, "arc", &[("n", json!("")), ("w", json!(70))]);
        for (at, bytes) in [(NOW - 3000, 3_700), (NOW - 1500, 386)] {
            note(&b, at, "pip", &[("st", json!("ok"))]);
            note(&b, at + 5, "pulled", &[("b", json!(bytes))]);
        }
        let parts = with(&b, |env| fetched_parts(env, &events(env, "arc", DAYS)));
        assert_eq!(parts["moved"], json!(4086));
        assert_eq!(parts["new"], json!(70));
    }

    #[test]
    fn stop_and_start_become_the_time_away_also_over_a_restart() {
        let b = Bench::new();
        for (at, name, what) in [
            (100, "blog", "stop"),
            (110, "chat", "stop"),
            // Tried twice.
            (120, "blog", "stop"),
            (160, "blog", "start"),
            // Never seen again; much later it goes away once more.
            (110 + 2 * LONGEST, "chat", "stop"),
            (150 + 2 * LONGEST, "chat", "start"),
            // Was not away.
            (200 + 2 * LONGEST, "blog", "start"),
            (300 + 2 * LONGEST, "blog", "stop"),
        ] {
            note(
                &b,
                NOW - 3 * LONGEST + at,
                "svc",
                &[("n", json!(name)), ("st", json!(what))],
            );
        }
        let from = NOW - 3 * LONGEST;
        let seen = with(&b, |env| away(env, &Found::default(), 5));
        assert_eq!(
            seen,
            json!([
                ["blog", from + 100, from + 160],
                ["chat", from + 110 + 2 * LONGEST, from + 150 + 2 * LONGEST]
            ])
        );
    }

    #[test]
    fn a_fetch_has_a_beginning_and_an_end() {
        let b = Bench::new();
        for (at, kind, how) in [
            (100, "offg", "ok"),
            // Broke off; the next one goes on.
            (200, "offg", "stale"),
            (260, "pip", "ok"),
            (300, "offg", "refused"),
            (400, "pip", "ok"),
        ] {
            note(&b, NOW - 1000 + at, kind, &[("st", json!(how))]);
        }
        let seen = with(&b, |env| fetches(env, 1));
        assert_eq!(seen, json!([[NOW - 800, NOW - 740, "ok"]]));
    }

    #[test]
    fn the_pi_has_what_was_there_when_its_fetch_began() {
        let b = Bench::new();
        b.write("etc/axiom/config.toml", "HOSTNAME = \"server\"\n");
        b.write("srv/blog/compose.yaml", "");
        b.write(
            "etc/axiom/services.toml",
            "[[service]]\nname = \"blog\"\ncompose = \"/srv/blog/compose.yaml\"\npaths = [\"/srv/blog\"]\n\n[[service]]\nname = \"new\"\npaths = [\"/srv/new\"]\n",
        );
        let day = 86_400;
        for (at, new) in [(NOW - 2 * day, 7), (NOW - day, 9), (NOW - 60, 5)] {
            note(
                &b,
                at,
                "arc",
                &[
                    ("n", json!("")),
                    ("o", json!(100)),
                    ("c", json!(50)),
                    ("w", json!(new)),
                    ("f", json!(3)),
                    ("d", json!(20)),
                ],
            );
        }
        // The last night held "blog"; "new" was never there.
        crate::backup::manifest::record(
            &b.paths.backup_archives_file(),
            &["blog".to_owned()],
            NOW - 50,
        )
        .unwrap();
        b.write(
            "var/lib/axiom/last-offsite-pull",
            &format!(
                "format=1\nserved_at={}\nstarted_at={}\n",
                NOW - 10,
                NOW - 100
            ),
        );
        b.write(
            "var/lib/axiom/last-successful-aio-backup",
            &format!("format=1\ntimestamp={}\n", NOW - 500),
        );
        // 3000 bytes in 100 seconds; the quick check says nothing.
        for (mode, at) in [("full", 50), ("quick", 40)] {
            note(
                &b,
                NOW - at,
                "bchk",
                &[
                    ("r", json!("aio-borg")),
                    ("st", json!("ok")),
                    ("mode", json!(mode)),
                    ("d", json!(100)),
                ],
            );
        }
        note(
            &b,
            NOW - 45,
            "repo",
            &[("n", json!("aio-borg")), ("b", json!(3000))],
        );
        let seen = with(&b, |env| read(env, &Found::default()));
        assert_eq!(seen["speed"], json!([30, NOW - 50]));
        let list = seen["services"].as_array().unwrap();
        // A service whose path is empty or missing is named with it (V-553).
        let empty = |name: &str| list.iter().find(|s| s["name"] == name).unwrap()["empty"].clone();
        assert_eq!(empty("new"), json!(["/srv/new"]));
        assert_eq!(empty("blog"), json!([]));
        assert_eq!(list.len(), 3);
        assert_eq!(list[0]["name"], "blog");
        assert_eq!(list[0]["borg"], NOW - 50);
        assert_eq!(list[0]["pi"], NOW - day);
        assert_eq!(list[0]["nights"], json!([]));
        assert_eq!(seen["night"][2], json!([NOW - 60, 100, 50, 5, 3, 20]));
        // Configured but never saved: that must be visible.
        assert_eq!(
            (&list[1]["name"], &list[1]["borg"]),
            (&json!("new"), &Value::Null)
        );
        assert_eq!(list[2]["pi"], NOW - 500);
    }
}
