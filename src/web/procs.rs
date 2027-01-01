//! V-767: every process of the server, minute by minute, so that a moment of a
//! chart can be opened: the path of the program, never its arguments, the
//! container or unit it belongs to, processor and memory. Of each minute the
//! busiest by processor and by memory stay, seven days long.

use super::{Env, dir, store::Store, write_public};
use crate::error::Result;
use crate::exec::Command;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

/// So many of each minute are kept, by processor and by memory.
const TOP: usize = 30;
/// So long a minute is kept, in seconds.
const KEEP: i64 = 7 * 86400;
/// Under this name the ticks of the last look are kept. There are 100 a
/// second (`USER_HZ`), so a tick a second is one percent of one core.
const KEY: &str = "proc-ticks";

/// Name, processor ticks used and memory in bytes of one process.
fn used(dir: &Path) -> Option<(String, u64, u64)> {
    let stat = fs::read_to_string(dir.join("stat")).ok()?;
    // The name stands in brackets and may hold anything, brackets too.
    let (head, tail) = stat.rsplit_once(')')?;
    let name = head.split_once('(')?.1.to_owned();
    let fields: Vec<&str> = tail.split_whitespace().collect();
    // Counted from the state: user and system time are the 12th and 13th.
    let ticks = fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;
    let memory = fs::read_to_string(dir.join("status"))
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.strip_prefix("VmRSS:"))
                .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
        })
        .unwrap_or(0);
    Some((name, ticks, memory * 1024))
}

/// Id of each running container → its name.
fn containers(env: &Env<'_>) -> BTreeMap<String, String> {
    let command = Command::new(
        "docker",
        &["ps", "--no-trunc", "--format", "{{.ID}} {{.Names}}"],
        Duration::from_secs(10),
    );
    match env.runner.run(&command) {
        Ok(out) if out.success() => out
            .stdout
            .lines()
            .filter_map(|l| l.split_once(' '))
            .map(|(id, name)| (id.to_owned(), name.to_owned()))
            .collect(),
        _ => BTreeMap::new(),
    }
}

/// Whom a process belongs to: its container, else its unit; nothing for the
/// kernel.
fn unit(cgroup: &str, containers: &BTreeMap<String, String>) -> String {
    let last = cgroup.trim_end().rsplit('/').next().unwrap_or("");
    let container = last
        .strip_prefix("docker-")
        .and_then(|l| l.strip_suffix(".scope"))
        .and_then(|id| containers.get(id));
    container.cloned().unwrap_or_else(|| {
        last.strip_suffix(".service")
            .or_else(|| last.strip_suffix(".scope"))
            .unwrap_or(last)
            .to_owned()
    })
}

/// The path of the program; a thread of the kernel has no file and is named
/// in brackets.
fn path(dir: &Path, name: &str) -> String {
    let found = fs::read_link(dir.join("exe")).map_or_else(
        |_| format!("[{}]", name.split('/').next().unwrap_or(name)),
        |p| {
            p.to_string_lossy()
                .trim_end_matches(" (deleted)")
                .to_owned()
        },
    );
    found
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect()
}

/// `[path, percent of one core, bytes, how many, unit]` of the busiest, and
/// the ticks of every process for the next look.
fn gather(
    env: &Env<'_>,
    before: &BTreeMap<u32, u64>,
    seconds: i64,
) -> (Vec<Value>, BTreeMap<u32, u64>) {
    let containers = containers(env);
    let mut found: BTreeMap<(String, String), (u64, u64, u32)> = BTreeMap::new();
    let mut seen = BTreeMap::new();
    for entry in fs::read_dir(env.paths.proc_dir())
        .into_iter()
        .flatten()
        .flatten()
    {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let Some((name, ticks, memory)) = used(&entry.path()) else {
            continue;
        };
        seen.insert(pid, ticks);
        // One that is new has run since it started: all it used counts.
        let ran = ticks.saturating_sub(before.get(&pid).copied().unwrap_or(0));
        let cgroup = fs::read_to_string(entry.path().join("cgroup")).unwrap_or_default();
        let of = found
            .entry((path(&entry.path(), &name), unit(&cgroup, &containers)))
            .or_default();
        of.0 += ran;
        of.1 += memory;
        of.2 += 1;
    }
    let all: Vec<_> = found.into_iter().collect();
    let mut kept = BTreeSet::new();
    for by_memory in [false, true] {
        let mut order: Vec<usize> = (0..all.len()).collect();
        order.sort_by_key(|&i| {
            let (ran, memory, _) = all[i].1;
            std::cmp::Reverse(if by_memory { memory } else { ran })
        });
        kept.extend(order.into_iter().take(TOP));
    }
    let seconds = u64::try_from(seconds).unwrap_or(1).max(1);
    let list = kept
        .into_iter()
        .map(|i| {
            let ((path, unit), (ran, memory, count)) = &all[i];
            #[allow(clippy::cast_precision_loss)]
            let share = (ran * 10 / seconds) as f64 / 10.0;
            json!([path, share, memory, count, unit])
        })
        .collect();
    (list, seen)
}

/// Adds this minute to the file of its hour and drops what is older than
/// seven days.
///
/// # Errors
/// A file or the database cannot be written.
pub fn record(env: &Env<'_>, store: &Store) -> Result<()> {
    let last = store
        .get(KEY)
        .and_then(|t| serde_json::from_str::<(i64, BTreeMap<u32, u64>)>(&t).ok());
    if last
        .as_ref()
        .is_some_and(|(at, _)| (0..30).contains(&(env.now - at)))
    {
        return Ok(());
    }
    let (seconds, before) = match last {
        Some((at, before)) if (1..=900).contains(&(env.now - at)) => (env.now - at, Some(before)),
        _ => (0, None),
    };
    let none = BTreeMap::new();
    let (minute, seen) = gather(env, before.as_ref().unwrap_or(&none), seconds);
    store.put(
        KEY,
        &serde_json::to_string(&(env.now, &seen)).unwrap_or_default(),
    )?;
    // The first look has no load yet.
    if before.is_none() {
        return Ok(());
    }
    let folder = dir(env.paths).join("procs");
    fs::create_dir_all(&folder)?;
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755))?;
    let file = folder.join(format!("{}.json", env.now - env.now.rem_euclid(3600)));
    let mut minutes: Vec<Value> = fs::read_to_string(&file)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    minutes.push(json!([env.now, minute]));
    write_public(&file, json!(minutes).to_string().as_bytes())?;
    for entry in fs::read_dir(&folder)?.flatten() {
        let hour = entry
            .file_name()
            .to_str()
            .and_then(|n| n.strip_suffix(".json")?.parse::<i64>().ok());
        if hour.is_some_and(|h| h < env.now - KEEP - 3600) {
            let _ = fs::remove_file(entry.path());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn a_minute_is_kept_with_paths_and_owners_for_seven_days() {
        let b = Bench::new();
        let zone = jiff::tz::TimeZone::UTC;
        let settings = super::super::Settings::default();
        let store = Store::open(&b.paths.state_dir().join("web.db")).unwrap();
        let env = |now: i64| Env {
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
        b.route(
            "docker ps --no-trunc --format {{.ID}} {{.Names}}",
            "ab12 app\n",
        );
        let stat = |ticks: u64| format!("7 (srv) S 1 7 7 0 -1 0 0 0 0 0 {ticks} 0 0 0 20\n");
        b.write("proc/7/stat", &stat(100));
        b.write("proc/7/status", "VmRSS:\t  4 kB\n");
        b.write("proc/7/cgroup", "0::/system.slice/docker-ab12.scope\n");
        let old = dir(&b.paths).join("procs");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("0.json"), "[]").unwrap();
        let now = 1_000 * 3600 + 60;
        record(&env(now), &store).unwrap();
        b.write("proc/7/stat", &stat(700));
        record(&env(now + 60), &store).unwrap();
        let kept = fs::read_to_string(old.join("3600000.json")).unwrap();
        assert_eq!(
            kept,
            format!("[[{},[[\"[srv]\",10.0,4096,1,\"app\"]]]]", now + 60)
        );
        assert!(!old.join("0.json").exists());
    }
}
