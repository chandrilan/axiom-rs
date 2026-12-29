//! AXIOM about itself (V-354): the schedule with how long every job usually
//! takes, the ticks and the monitor, what was sent and held back, and how
//! much its own files take.

use super::Env;
use super::feed;
use super::store::{Store, failed};
use super::view::rows;
use crate::error::Result;
use crate::history::Query;
use rusqlite::params;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

const DAY: i64 = 86_400;

/// Keeps when every job began and ended: the files say it only of the newest
/// run.
///
/// # Errors
/// The database cannot be written.
pub fn record(env: &Env<'_>, store: &Store) -> Result<()> {
    for (job, run) in feed::runs(env.paths) {
        if let (Some(end), Some(code)) = (run.end, run.code) {
            store
                .db
                .execute(
                    "INSERT OR IGNORE INTO jobrun VALUES (?1,?2,?3,?4)",
                    params![job, run.start, end, code],
                )
                .map_err(failed)?;
        }
    }
    Ok(())
}

/// The jobs of the schedule: next and last run, how long it took and how
/// long it usually takes (the middle of the last ten good runs).
///
/// # Errors
/// The database cannot be read.
pub fn jobs(env: &Env<'_>, store: &Store) -> Result<Value> {
    let schedule = crate::tick::conf::Config::load(env.paths);
    let state = crate::tick::state::State::load(env.paths);
    let results = crate::jobresult::all(env.paths);
    let local = jiff::Timestamp::from_second(env.now)
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
        .to_zoned_datetime(env.zone.clone())
        .datetime();
    let epoch = |t: jiff::civil::DateTime| {
        env.zone
            .to_ambiguous_zoned_datetime(t)
            .compatible()
            .map_or(0, |z| z.timestamp().as_second())
    };
    let once = crate::tick::once::Once::read(env.paths);
    let mut list = Vec::new();
    for job in &schedule.jobs {
        let pending = once.job(&job.name);
        // A run moved by `schedule once` (V-420): its slot gives way.
        let skipped = pending.skip.as_deref().and_then(|s| s.parse().ok());
        let after = |at| {
            crate::schedule::next_slot(&job.expr, at).and_then(|next| {
                if Some(next) == skipped {
                    crate::schedule::next_slot(&job.expr, next)
                } else {
                    Some(next)
                }
            })
        };
        let moved = pending.at.and_then(|at| {
            let at = jiff::Timestamp::from_second(at).ok()?;
            Some(env.zone.to_datetime(at))
        });
        let Some(next) = moved.or_else(|| after(local)) else {
            continue;
        };
        // What comes in the next day: the line of time shows all of it.
        let mut coming = Vec::new();
        let mut at = next;
        while coming.len() < 100 && epoch(at) < env.now + DAY {
            coming.push(epoch(at));
            match after(at) {
                Some(then) if then > at => at = then,
                _ => break,
            }
        }
        let ended = results.iter().find(|r| r.job == job.name);
        let kept = state.job(&job.name);
        let mut took: Vec<i64> = rows(
            store,
            "SELECT ended - start FROM jobrun WHERE job = ?1 AND code = 0
             ORDER BY start DESC LIMIT 10",
            &[&job.name],
            1,
        )?
        .iter()
        .filter_map(|r| r[0].as_i64())
        .collect();
        took.sort_unstable();
        list.push(json!({
            "name": job.name, "when": job.expr_text, "own": job.script.is_some(),
            "next": next.strftime("%Y-%m-%dT%H:%M").to_string(),
            "last": ended.map(|r| r.when), "ok": ended.map(|r| r.code == 0),
            "why": ended.and_then(|r| r.reason.clone()),
            "at": epoch(next), "coming": coming,
            // Every minute or so: a line, not single marks.
            "often": coming.len() >= 48,
            "began": kept.start, "usual": took.get(took.len() / 2),
            "paused": kept.paused.filter(|t| *t > env.now),
        }));
    }
    Ok(Value::Array(list))
}

/// The size of a file or of everything in a folder.
fn size(path: &Path) -> u64 {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| size(&e.path()))
            .sum(),
        Ok(meta) if meta.is_file() => meta.len(),
        _ => 0,
    }
}

/// Messages, ticks, monitor and sizes.
#[must_use]
pub fn read(env: &Env<'_>) -> Value {
    let state = env.paths.state_dir();
    let sent: Vec<Value> = env
        .history
        .and_then(|h| {
            h.events(&Query {
                kind: Some("msg".to_owned()),
                since: Some(env.now - 7 * DAY),
                until: None,
            })
            .ok()
        })
        .unwrap_or_default()
        .iter()
        .rev()
        .take(40)
        .map(|e| json!([e.time, e.data.get("l"), e.data.get("s"), e.data.get("c")]))
        .collect();
    // Held back because the same was said already, until the next nightly
    // report names it.
    let mut held: Vec<(String, u32)> = Vec::new();
    for line in crate::kv::read(&state.join(crate::notify::SUPPRESSED_FILE))
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.is_empty())
    {
        match held.iter_mut().find(|(s, _)| s == line) {
            Some(item) => item.1 += 1,
            None => held.push((line.to_owned(), 1)),
        }
    }
    let waiting: Vec<String> = fs::read_dir(env.paths.undelivered_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some(crate::kv::read(&e.path())?.lines().next()?.to_owned()))
        .take(20)
        .collect();
    let tick = env.paths.run_dir().join("tick-status");
    let sizes: Vec<(&str, u64)> = [
        ("web.db", state.join("web.db")),
        ("web-search", super::search::dir(env.paths)),
        ("history.db", env.paths.history_db()),
        ("log", env.paths.log_dir()),
        ("incidents", state.join("evidence")),
    ]
    .into_iter()
    .map(|(name, path)| (name, size(&path)))
    .map(|(name, bytes)| match name {
        // The incident files lie beside the evidence, in the state folder.
        "incidents" => (name, bytes + incidents_size(&state)),
        _ => (name, bytes),
    })
    .collect();
    json!({
        "sent": sent, "held": held, "waiting": waiting, "sizes": sizes,
        "tick": [
            crate::kv::epoch(&tick, "last_tick"), crate::kv::value(&tick, "state"),
            crate::kv::epoch(&tick, "duration_ms"),
        ],
        "monitor": [
            crate::kv::epoch(&state.join("monitor-last-run"), "last_run"),
            crate::kv::epoch(&state.join("monitor-hold"), "until").filter(|t| *t > env.now),
        ],
    })
}

fn incidents_size(state: &Path) -> u64 {
    fs::read_dir(state).map_or(0, |dir| {
        dir.filter_map(std::result::Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with("incident-"))
            .filter_map(|e| e.metadata().ok())
            .map(|m| m.len())
            .sum()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn the_schedule_knows_what_comes_and_how_long_it_takes() {
        let b = Bench::new();
        b.write("etc/axiom/schedule.conf", "nightly = 03:00\n");
        fs::create_dir_all(b.paths.state_dir()).unwrap();
        let store = Store::open(&b.paths.state_dir().join("web.db")).unwrap();
        let zone = jiff::tz::TimeZone::UTC;
        let settings = super::super::Settings::default();
        // 2026-12-23 11:00 UTC.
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
        for (start, took, code) in [(100, 60, 0), (200, 5, 1), (300, 80, 0), (400, 70, 0)] {
            b.write(
                "run/axiom/output/nightly",
                &format!("#run {start} 1\n#end {} {code}\n", start + took),
            );
            record(&env, &store).unwrap();
            record(&env, &store).unwrap();
        }
        // One that runs has no end yet.
        b.write("run/axiom/output/nightly", "#run 500 1\n");
        record(&env, &store).unwrap();
        let jobs = jobs(&env, &store).unwrap();
        let nightly = &jobs[0];
        assert_eq!(nightly["name"], "nightly");
        assert_eq!(nightly["usual"], 70);
        assert_eq!(nightly["coming"], json!([now + 16 * 3600]));
        assert_eq!(nightly["often"], false);
    }

    #[test]
    fn what_was_held_back_is_counted() {
        let b = Bench::new();
        b.write("var/lib/axiom/alert-suppressed", "a\nb\na\n");
        b.write("var/lib/axiom/undelivered/x-1.txt", "alert: disk\n\ntext\n");
        b.write("var/lib/axiom/history.db", "12345");
        let zone = jiff::tz::TimeZone::UTC;
        let settings = super::super::Settings::default();
        let seen = read(&Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            history: None,
            settings: &settings,
            hostname: "",
            now: 5,
            zone: &zone,
            fetch: &|_, _| Ok(()),
        });
        assert_eq!(seen["held"], json!([["a", 2], ["b", 1]]));
        assert_eq!(seen["waiting"], json!(["alert: disk"]));
    }
}
