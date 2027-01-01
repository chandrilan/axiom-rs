//! V-767: every process of the server, minute by minute, so that a moment of a
//! chart can be opened: the path of the program, never its arguments, the
//! container or service it belongs to, processor, memory, swap and disks.
//! Each minute stays seven days long; what of each was used a day, on average
//! and at most, stays for good.
//!
//! For the ranges of seconds the feed looks at them as often as it reads its
//! other values ([`Sampler`]); these looks stay an hour, in memory.

use super::{Env, dir, sample::unit_name, store::Store, write_public};
use crate::error::Result;
use crate::exec::Command;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

/// So long a minute is kept, in seconds.
const KEEP: i64 = 7 * 86400;
/// Under this name the ticks of the last look are kept. There are 100 a
/// second (`USER_HZ`), so a tick a second is one percent of one core.
const KEY: &str = "proc-used";

/// What one process used: processor ticks and bytes of its disks since it
/// started, memory and swap of now.
#[derive(Default, Clone, Copy)]
struct Use {
    ticks: u64,
    disk: u64,
    memory: u64,
    swap: u64,
}

/// Name and use of one process.
fn used(dir: &Path) -> Option<(String, Use)> {
    let stat = fs::read_to_string(dir.join("stat")).ok()?;
    // The name stands in brackets and may hold anything, brackets too.
    let (head, tail) = stat.rsplit_once(')')?;
    let name = head.split_once('(')?.1.to_owned();
    let fields: Vec<&str> = tail.split_whitespace().collect();
    // Counted from the state: user and system time are the 12th and 13th.
    let ticks = fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;
    let read = |file: &str| fs::read_to_string(dir.join(file)).unwrap_or_default();
    let field = |text: &str, key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
            .unwrap_or(0)
    };
    let (status, io) = (read("status"), read("io"));
    let used = Use {
        ticks,
        disk: field(&io, "read_bytes:") + field(&io, "write_bytes:"),
        // Only what is its own: counted with what is shared, 43 processes of
        // one program would hold more than their service.
        memory: field(&status, "RssAnon:") * 1024,
        swap: field(&status, "VmSwap:") * 1024,
    };
    Some((name, used))
}

/// Processor ticks and disk bytes of each process at a look.
type Counters = BTreeMap<u32, (u64, u64)>;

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

/// Whom a process belongs to: its container, else its service under the same
/// name as in the charts; nothing for the kernel.
fn unit(cgroup: &str, containers: &BTreeMap<String, String>) -> String {
    let path = cgroup.trim_end().split_once("::").map_or("", |(_, p)| p);
    let mut last = "";
    for part in path.split('/').filter(|p| !p.is_empty()) {
        last = part;
        // A slice is looked into, everything else counts as a whole.
        if part == "user.slice" || part.strip_suffix(".slice").is_none() {
            break;
        }
    }
    let container = last
        .strip_prefix("docker-")
        .and_then(|l| l.strip_suffix(".scope"))
        .and_then(|id| containers.get(id));
    match container {
        Some(name) => name.clone(),
        None if last.is_empty() => String::new(),
        None => unit_name(last),
    }
}

/// [`unit`], but the page job of the schedule, which runs in the unit of the
/// timer, is its own line, as in the charts (V-768).
fn owner(dir: &Path, cgroup: &str, containers: &BTreeMap<String, String>) -> String {
    let found = unit(cgroup, containers);
    let page = found == "axiom-tick"
        && fs::read(dir.join("cmdline")).is_ok_and(|c| {
            let mut words = c.split(|b| *b == 0).skip(1);
            words.next() == Some(b"web") && words.next() == Some(b"update")
        });
    if page { "axiom-web".to_owned() } else { found }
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

/// `[path, percent of one core, bytes, how many, unit, swap, bytes a second
/// of the disks]` of the busiest, and the counters of every process for the
/// next look.
fn gather(
    env: &Env<'_>,
    containers: &BTreeMap<String, String>,
    before: &Counters,
    seconds: i64,
) -> (Vec<Value>, Counters) {
    let mut found: BTreeMap<(String, String), (Use, u32)> = BTreeMap::new();
    let mut seen = Counters::new();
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
        let Some((name, used)) = used(&entry.path()) else {
            continue;
        };
        seen.insert(pid, (used.ticks, used.disk));
        // One that is new has run since it started: all it used counts.
        let old = before.get(&pid).copied().unwrap_or_default();
        let cgroup = fs::read_to_string(entry.path().join("cgroup")).unwrap_or_default();
        let (of, count) = found
            .entry((
                path(&entry.path(), &name),
                owner(&entry.path(), &cgroup, containers),
            ))
            .or_default();
        of.ticks += used.ticks.saturating_sub(old.0);
        of.disk += used.disk.saturating_sub(old.1);
        of.memory += used.memory;
        of.swap += used.swap;
        *count += 1;
    }
    let seconds = u64::try_from(seconds).unwrap_or(1).max(1);
    // What uses nothing at all, as most threads of the kernel, says nothing.
    let list = found
        .into_iter()
        .filter(|(_, (u, _))| u.ticks + u.memory + u.swap + u.disk > 0)
        .map(|((path, unit), (used, count))| {
            #[allow(clippy::cast_precision_loss)]
            let share = (used.ticks * 10 / seconds) as f64 / 10.0;
            let disk = used.disk / seconds;
            json!([path, share, used.memory, count, unit, used.swap, disk])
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
        .and_then(|t| serde_json::from_str::<(i64, Counters)>(&t).ok());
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
    let none = Counters::new();
    let (minute, seen) = gather(
        env,
        &containers(env),
        before.as_ref().unwrap_or(&none),
        seconds,
    );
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
    add_to_day(&folder, env.now, &minute)?;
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

/// The looks of the feed lie in files of so many seconds, and stay so long.
const PART: i64 = 300;
const FINE: i64 = 3900;
/// They lie in memory and count against the limit of the feed: no more than
/// this many bytes, the oldest go first.
const FINE_BYTES: u64 = 12 << 20;
/// Id of the group of each running container → its name, from the first
/// process of each.
fn groups(env: &Env<'_>, running: &BTreeMap<String, (u32, bool)>) -> BTreeMap<String, String> {
    running
        .iter()
        .filter_map(|(name, (pid, _))| {
            let of = env.paths.proc_dir().join(pid.to_string()).join("cgroup");
            let text = fs::read_to_string(of).ok()?;
            let id = text.trim_end().rsplit('/').next()?;
            let id = id.strip_prefix("docker-")?.strip_suffix(".scope")?;
            Some((id.to_owned(), name.clone()))
        })
        .collect()
}

/// Looks at the programs for the feed.
#[derive(Default)]
pub struct Sampler {
    last: Option<(i64, Counters)>,
}

impl Sampler {
    /// A look, if the last one is `pace` seconds old: a line `[time, seconds,
    /// programs]` in the file of its five minutes in `folder`.
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn tick(
        &mut self,
        env: &Env<'_>,
        folder: &Path,
        pace: i64,
        running: &BTreeMap<String, (u32, bool)>,
    ) -> Result<()> {
        if self
            .last
            .as_ref()
            .is_some_and(|(at, _)| (0..pace).contains(&(env.now - at)))
        {
            return Ok(());
        }
        let (seconds, before) = match self.last.take() {
            Some((at, before)) if env.now - at <= 900 => (env.now - at, Some(before)),
            _ => (0, None),
        };
        let none = Counters::new();
        let (look, seen) = gather(
            env,
            &groups(env, running),
            before.as_ref().unwrap_or(&none),
            seconds,
        );
        self.last = Some((env.now, seen));
        if before.is_none() {
            return Ok(());
        }
        let file = folder.join(format!("procs-{}", env.now - env.now.rem_euclid(PART)));
        let new = !file.exists();
        let mut to = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&file)?;
        writeln!(to, "{}", json!([env.now, seconds, look]))?;
        if new {
            to.set_permissions(fs::Permissions::from_mode(0o644))?;
            drop_old(folder, env.now, FINE_BYTES);
        }
        Ok(())
    }
}

/// The files of the looks with their beginning, the oldest first.
fn parts(folder: &Path) -> Vec<(i64, std::path::PathBuf)> {
    let mut found: Vec<_> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let start = name.to_str()?.strip_prefix("procs-")?.parse().ok()?;
            Some((start, e.path()))
        })
        .collect();
    found.sort();
    found
}

/// Removes the looks older than an hour, and the oldest beyond `most` bytes.
fn drop_old(folder: &Path, now: i64, most: u64) {
    let mut kept = 0;
    for (start, file) in parts(folder).into_iter().rev() {
        kept += fs::metadata(&file).map_or(0, |m| m.len());
        if start < now - FINE || kept > most {
            let _ = fs::remove_file(file);
        }
    }
}

/// The looks of the feed that make up the time from `from` to `to`, as a JSON
/// array: those after its beginning, up to the first at or after its end.
#[must_use]
pub fn looks(folder: &Path, from: i64, to: i64) -> String {
    let mut found = Vec::new();
    'files: for (start, file) in parts(folder) {
        if start + PART <= from {
            continue;
        }
        for line in fs::read_to_string(file).unwrap_or_default().lines() {
            let at = line
                .trim_start_matches('[')
                .split(',')
                .next()
                .and_then(|t| t.parse::<i64>().ok());
            match at {
                // A look far after the end does not stand for it.
                Some(at) if at > from && at < to + 15 => {
                    found.push(line.to_owned());
                    if at >= to {
                        break 'files;
                    }
                }
                _ => {}
            }
        }
    }
    format!("[{}]", found.join(","))
}

/// One program in the summary of a day: path, unit, most of them at once, the
/// sums of processor, memory, swap and disks over the minutes, and the highest
/// of each.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Line(String, String, u64, [f64; 4], [f64; 4]);

/// The summary of a day (UTC): so many minutes were measured, and what each
/// program used in them.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Day {
    n: u32,
    p: Vec<Line>,
}

fn add_to_day(folder: &Path, now: i64, minute: &[Value]) -> Result<()> {
    let file = folder.join(format!("day-{}.json", now - now.rem_euclid(86400)));
    let mut day: Day = fs::read_to_string(&file)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    day.n += 1;
    for entry in minute {
        let text = |i: usize| entry[i].as_str().unwrap_or_default();
        let (path, unit) = (text(0), text(4));
        let found = day.p.iter().position(|l| l.0 == path && l.1 == unit);
        let at = found.unwrap_or_else(|| {
            day.p.push(Line(
                path.to_owned(),
                unit.to_owned(),
                0,
                [0.0; 4],
                [0.0; 4],
            ));
            day.p.len() - 1
        });
        let line = &mut day.p[at];
        line.2 = line.2.max(entry[3].as_u64().unwrap_or(0));
        for (k, i) in [1, 2, 5, 6].into_iter().enumerate() {
            let value = entry[i].as_f64().unwrap_or(0.0);
            line.3[k] += value;
            line.4[k] = line.4[k].max(value);
        }
    }
    write_public(
        &file,
        serde_json::to_string(&day).unwrap_or_default().as_bytes(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn the_looks_of_the_feed_give_the_time_asked_for() {
        let b = Bench::new();
        let folder = b.paths.run_dir().join("live");
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("procs-3000"),
            "[3001,1,[]]\n[3004,3,[]]\n[3007,3,[]]\n",
        )
        .unwrap();
        assert_eq!(looks(&folder, 3001, 3002), "[[3004,3,[]]]");
        assert_eq!(
            looks(&folder, 3000, 3007),
            "[[3001,1,[]],[3004,3,[]],[3007,3,[]]]"
        );
        assert_eq!(looks(&folder, 3100, 3200), "[]");
    }

    #[test]
    fn the_page_job_of_the_timer_is_its_own_line() {
        let b = Bench::new();
        let dir = b.paths.proc_dir().join("9");
        let cgroup = "0::/system.slice/axiom-tick.service\n";
        b.write("proc/9/cmdline", "axiom\0web\0update\0");
        assert_eq!(owner(&dir, cgroup, &BTreeMap::new()), "axiom-web");
        b.write("proc/9/cmdline", "axiom\0schedule\0tick\0");
        assert_eq!(owner(&dir, cgroup, &BTreeMap::new()), "axiom-tick");
    }

    #[test]
    fn old_looks_and_those_beyond_the_limit_go() {
        let b = Bench::new();
        let folder = b.paths.run_dir().join("live");
        fs::create_dir_all(&folder).unwrap();
        for start in [1000, 9000, 9300] {
            fs::write(folder.join(format!("procs-{start}")), "123456").unwrap();
        }
        drop_old(&folder, 9400, 8);
        assert_eq!(parts(&folder).len(), 1);
        assert!(folder.join("procs-9300").exists());
    }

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
        b.write("proc/7/status", "RssAnon:\t  4 kB\n");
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
            format!("[[{},[[\"[srv]\",10.0,4096,1,\"app\",0,0]]]]", now + 60)
        );
        assert!(!old.join("0.json").exists());
        // The summary of the day stays.
        assert_eq!(
            fs::read_to_string(old.join("day-3542400.json")).unwrap(),
            "{\"n\":1,\"p\":[[\"[srv]\",\"app\",1,[10.0,4096.0,0.0,0.0],[10.0,4096.0,0.0,0.0]]]}"
        );
    }
}
