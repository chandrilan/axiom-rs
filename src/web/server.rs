//! The server itself (V-344): containers that started again by themselves or
//! ran out of memory, how long everything took after a system start, open
//! packages, and the power the processor takes. Reads only.

use super::Env;
use super::stacks::{Detail, Found};
use super::store::{Store, failed};
use super::view::rows;
use crate::error::Result;
use crate::exec::Command;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::Duration;

const DAY: i64 = 86_400;
/// What starts later than this after the system start does not belong to it.
const START: i64 = 3600;
/// So often at most a program is asked again.
const PAUSE: i64 = 600;
/// The states between two runs, in the key-value table.
const MISHAPS: &str = "mishaps";
const BOOT: &str = "boot";
const PACKAGES: &str = "packages";
const ENERGY: &str = "energy";
/// The last starts, the newest last (V-542).
const STARTS: &str = "starts";
const MOST_STARTS: usize = 10;

/// Whether the system before this start was shut down properly: journald then
/// writes that it stops. `None` if the journal cannot say.
fn ended_properly(env: &Env<'_>) -> Option<bool> {
    let command = Command::new(
        "journalctl",
        &["-b", "-1", "-n", "20", "-o", "cat", "--no-pager"],
        Duration::from_secs(20),
    );
    let out = env.runner.run(&command).ok()?;
    (out.success() && !out.stdout.trim().is_empty()).then(|| out.stdout.contains("Journal stopped"))
}

/// Every start with how the one before ended, told apart by the restarts
/// AXIOM planned itself.
fn starts(env: &Env<'_>, store: &Store) -> Value {
    let planned = super::view::events(env, "rbt", 400);
    let list: Vec<(i64, Option<bool>)> = kept(store, STARTS).unwrap_or_default();
    list.iter()
        .rev()
        .map(|(at, proper)| {
            let ours = planned
                .iter()
                .any(|e| (*at - 300..*at + 3600).contains(&e.time));
            let how = match proper {
                _ if ours => "planned",
                Some(true) => "ordered",
                Some(false) => "unexpected",
                None => "",
            };
            json!([at, how])
        })
        .collect()
}

fn text(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn kept<T: for<'a> Deserialize<'a>>(store: &Store, key: &str) -> Option<T> {
    serde_json::from_str(&store.get(key)?).ok()
}

/// Reads everything of this module.
///
/// # Errors
/// The database cannot be written.
pub fn record(env: &Env<'_>, store: &Store, found: &Found) -> Result<()> {
    mishaps(env, store, found)?;
    start(env, store, found)?;
    packages(env, store)?;
    power(env, store)
}

// ---- containers

/// The counters of one container at the last look.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Counted {
    id: String,
    restarts: u32,
    /// The start that ended without memory, by the word of Docker.
    oom: Option<i64>,
    /// Processes the kernel ended for want of memory.
    kills: u64,
}

/// When the first look was, and the counters of the last one.
type Looked = (i64, BTreeMap<String, Counted>);

fn count(env: &Env<'_>, detail: &Detail, before: Option<&Counted>) -> Counted {
    let root = env.paths.root();
    let before = before.filter(|b| b.id == detail.id);
    // Without a process there is no group to read; the old number stays.
    let kills = (detail.pid > 0)
        .then(|| text(&root.join(format!("proc/{}/cgroup", detail.pid))))
        .and_then(|groups| {
            let group = groups.lines().find_map(|l| l.strip_prefix("0::/"))?;
            text(&root.join("sys/fs/cgroup").join(group).join("memory.events"))
                .lines()
                .find_map(|l| l.strip_prefix("oom_kill ")?.trim().parse().ok())
        });
    Counted {
        id: detail.id.clone(),
        restarts: detail.restarts,
        oom: if detail.oom {
            detail.started
        } else {
            before.and_then(|b| b.oom)
        },
        kills: kills.unwrap_or_else(|| before.map_or(0, |b| b.kills)),
    }
}

/// What happened between two looks: restarts by Docker, lacks of memory.
fn between(old: Option<&Counted>, new: &Counted) -> (i64, i64) {
    let fresh = Counted::default();
    // A new container begins at zero.
    let old = old.filter(|o| o.id == new.id).unwrap_or(&fresh);
    // Every start has a memory group of its own, which counts from zero.
    let kills = new.kills.checked_sub(old.kills).unwrap_or(new.kills);
    let said = i64::from(new.oom.is_some() && new.oom != old.oom);
    (
        i64::from(new.restarts.saturating_sub(old.restarts)),
        i64::try_from(kills).unwrap_or(0).max(said),
    )
}

fn mishaps(env: &Env<'_>, store: &Store, found: &Found) -> Result<()> {
    if found.details.is_empty() {
        return Ok(());
    }
    let before: Option<Looked> = kept(store, MISHAPS);
    let old = before.as_ref().map(|(_, list)| list);
    let mut new = BTreeMap::new();
    for (name, detail) in &found.details {
        let last = old.and_then(|o| o.get(name));
        let now = count(env, detail, last);
        // The first look at all says nothing about when.
        if old.is_some() {
            let (restarts, kills) = between(last, &now);
            for (kind, n) in [("restart", restarts), ("memory", kills)] {
                if n > 0 {
                    store
                        .db
                        .execute(
                            "INSERT OR REPLACE INTO mishap VALUES (?1,?2,?3,?4)",
                            params![env.now, name, kind, n],
                        )
                        .map_err(failed)?;
                }
            }
        }
        new.insert(name.clone(), now);
    }
    let since = before.as_ref().map_or(env.now, |(since, _)| *since);
    store.put(MISHAPS, &json!([since, new]).to_string())
}

/// So many restarts within an hour are no accident.
const AGAIN: i64 = 3;
/// They must lie this far apart: after the nightly backup a container may
/// try a few times until its database answers.
const APART: i64 = 600;
/// So long a finding stays after the last time.
const LINGER: i64 = 6 * 3600;

/// Containers with a number.
type Falls = Vec<(String, i64)>;

/// Containers that start again and again, and those that ran out of memory
/// (V-358): name, restarts within an hour, and name, times. Empty without a
/// cockpit, which does the counting.
#[must_use]
pub fn falling(paths: &crate::paths::Paths, now: i64) -> (Falls, Falls) {
    let read = || -> rusqlite::Result<Vec<(String, String, i64, i64)>> {
        let db = rusqlite::Connection::open_with_flags(
            paths.state_dir().join("web.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.prepare("SELECT c, kind, t, n FROM mishap WHERE t > ?1 AND t <= ?2 ORDER BY t")?
            .query_map([now - LINGER - 3600, now], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect()
    };
    let mut restarts: BTreeMap<String, Vec<(i64, i64)>> = BTreeMap::new();
    let mut memory: BTreeMap<String, i64> = BTreeMap::new();
    for (name, kind, at, n) in read().unwrap_or_default() {
        if kind == "restart" {
            restarts.entry(name).or_default().push((at, n));
        } else if at > now - LINGER {
            *memory.entry(name).or_default() += n;
        }
    }
    let worst = |list: &[(i64, i64)]| {
        list.iter()
            .filter(|(end, _)| *end > now - LINGER)
            .filter_map(|(end, _)| {
                let hour = list.iter().filter(|(t, _)| (end - 3599..=*end).contains(t));
                let (first, sum) = hour.fold((*end, 0), |(f, s), (t, n)| (f.min(*t), s + n));
                (sum >= AGAIN && end - first >= APART).then_some(sum)
            })
            .max()
    };
    let restarts = restarts
        .into_iter()
        .filter_map(|(name, list)| Some((name, worst(&list)?)))
        .collect();
    (restarts, memory.into_iter().collect())
}

// ---- system start

/// `Startup finished in 8.2s (firmware) + 1min 20.1s (userspace) = …` in
/// thousandths of a second.
fn phases(text: &str) -> Vec<(String, i64)> {
    let Some(line) = text
        .lines()
        .find_map(|l| l.strip_prefix("Startup finished in "))
    else {
        return Vec::new();
    };
    let list = line.split(" = ").next().unwrap_or(line);
    list.split(" + ")
        .filter_map(|part| {
            let (time, name) = part.strip_suffix(')')?.split_once(" (")?;
            let mut ms = 0.0;
            for word in time.split(' ') {
                let at = word.find(|c: char| c.is_ascii_alphabetic())?;
                let factor = match &word[at..] {
                    "h" => 3_600_000.0,
                    "min" => 60_000.0,
                    "s" => 1000.0,
                    "ms" => 1.0,
                    _ => return None,
                };
                ms += word[..at].parse::<f64>().ok()? * factor;
            }
            #[allow(clippy::cast_possible_truncation)] // hours at most
            Some((name.to_owned(), ms.round() as i64))
        })
        .collect()
}

/// This system start: its id, when it was, when `systemd` was asked last.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Boot {
    id: String,
    at: i64,
    asked: i64,
}

fn start(env: &Env<'_>, store: &Store, found: &Found) -> Result<()> {
    let (Some(id), Some(at)) = (
        crate::reboot::boot_id(env.paths),
        super::view::boot_time(env.paths.root()),
    ) else {
        return Ok(());
    };
    // The clock may be set after the start: the first reading counts.
    let mut boot = kept::<Boot>(store, BOOT)
        .filter(|b| b.id == id)
        .unwrap_or(Boot { id, at, asked: 0 });
    let mut list: Vec<(i64, Option<bool>)> = kept(store, STARTS).unwrap_or_default();
    if !list.iter().any(|(at, _)| *at == boot.at) {
        list.push((boot.at, ended_properly(env)));
        list.drain(..list.len().saturating_sub(MOST_STARTS));
        store.put(STARTS, &json!(list).to_string())?;
    }
    let known = !rows(
        store,
        "SELECT 1 FROM bootphase WHERE boot = ?1 LIMIT 1",
        &[&boot.at],
        1,
    )?
    .is_empty();
    if !known && (env.now - boot.asked >= PAUSE || env.now - boot.at < START) {
        boot.asked = env.now;
        let ask = Command::new("systemd-analyze", &["time"], Duration::from_secs(10));
        // It fails until the last unit has started.
        let answer = env
            .runner
            .run(&ask)
            .ok()
            .filter(crate::exec::Output::success);
        for (name, ms) in phases(&answer.map(|a| a.stdout).unwrap_or_default()) {
            store
                .db
                .execute(
                    "INSERT OR IGNORE INTO bootphase VALUES (?1,?2,?3)",
                    params![boot.at, name, ms],
                )
                .map_err(failed)?;
        }
    }
    for stack in found.stacks.values() {
        for container in &stack.containers {
            let started = found
                .details
                .get(&container.name)
                .filter(|d| d.pid > 0)
                .and_then(|d| d.started)
                .filter(|s| (0..START).contains(&(s - boot.at)));
            if let Some(started) = started {
                store
                    .db
                    .execute(
                        "INSERT OR IGNORE INTO bootup VALUES (?1,?2,?3,NULL)",
                        params![boot.at, container.name, started],
                    )
                    .map_err(failed)?;
            }
            if container.state == "up" && env.now - boot.at < START {
                store
                    .db
                    .execute(
                        "UPDATE bootup SET ready = ?3 WHERE boot = ?1 AND c = ?2 AND ready IS NULL",
                        params![boot.at, container.name, env.now],
                    )
                    .map_err(failed)?;
            }
        }
    }
    store.put(BOOT, &json!(boot).to_string())
}

// ---- packages

/// What apt would install now, from its own lists; nothing is fetched. It is
/// asked again when the lists or the installed packages changed.
fn packages(env: &Env<'_>, store: &Store) -> Result<()> {
    let root = env.paths.root();
    let changed = |path: &str| fs::metadata(root.join(path)).map_or(0, |m| m.mtime());
    let (lists, status) = (
        changed("var/lib/apt/lists/partial"),
        changed("var/lib/dpkg/status"),
    );
    if status == 0 {
        return Ok(());
    }
    let before: Option<Value> = kept(store, PACKAGES);
    if let Some(before) = &before {
        let same = before["lists"] == lists && before["status"] == status;
        if same || (0..PAUSE).contains(&(env.now - before["at"].as_i64().unwrap_or(0))) {
            return Ok(());
        }
    }
    let ask = Command::new("apt-get", &["-s", "dist-upgrade"], Duration::from_mins(2));
    let plan = env
        .runner
        .run(&ask)
        .ok()
        .filter(crate::exec::Output::success)
        .and_then(|out| crate::updates::apt::parse_simulation(&out.combined()).ok());
    let list: Option<Vec<Value>> = plan.map(|plan| {
        plan.changes
            .iter()
            .map(|c| {
                json!([
                    c.name,
                    c.old,
                    c.new,
                    c.security,
                    plan.docker.contains(&c.name)
                ])
            })
            .collect()
    });
    let new = json!({"at": env.now, "lists": lists, "status": status, "open": list});
    store.put(PACKAGES, &new.to_string())
}

// ---- power

/// What a counter of the processor stands for, by its name.
fn part(name: &str) -> Option<&'static str> {
    if name.starts_with("package") {
        Some("power.cpu")
    } else if name == "dram" {
        Some("power.ram")
    } else if name == "psys" {
        Some("power.board")
    } else {
        // Cores and graphics are parts of the package.
        None
    }
}

/// Counter → part, millionths of a joule, and where it begins anew.
fn energy(root: &Path) -> BTreeMap<String, (&'static str, u64, u64)> {
    fs::read_dir(root.join("sys/class/powercap"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            // `intel-rapl-mmio` shows the same counters a second time.
            if !name.starts_with("intel-rapl:") {
                return None;
            }
            let of = |file: &str| text(&entry.path().join(file)).trim().to_owned();
            let part = part(&of("name"))?;
            let most = of("max_energy_range_uj").parse().unwrap_or(0);
            Some((name, (part, of("energy_uj").parse().ok()?, most)))
        })
        .collect()
}

fn power(env: &Env<'_>, store: &Store) -> Result<()> {
    let new = energy(env.paths.root());
    if new.is_empty() {
        return Ok(());
    }
    let old: Option<(i64, BTreeMap<String, u64>)> = kept(store, ENERGY);
    let now: BTreeMap<&String, u64> = new.iter().map(|(k, (_, uj, _))| (k, *uj)).collect();
    store.put(ENERGY, &json!([env.now, now]).to_string())?;
    // The counter runs over after about an hour, so a longer gap says nothing.
    let Some((seconds, old)) = old.and_then(|(time, old)| {
        let seconds = u32::try_from(env.now - time).ok()?;
        (1..=900).contains(&seconds).then_some((seconds, old))
    }) else {
        return Ok(());
    };
    let mut watts: BTreeMap<&str, f64> = BTreeMap::new();
    for (name, (part, uj, most)) in &new {
        let Some(before) = old.get(name) else {
            continue;
        };
        let used = uj
            .checked_sub(*before)
            .or_else(|| (uj + most).checked_sub(*before));
        #[allow(clippy::cast_precision_loss)] // shown with three digits
        if let Some(used) = used {
            *watts.entry(part).or_default() += used as f64 / 1e6 / f64::from(seconds);
        }
    }
    // Many boards do not wire the counter of the whole platform and it says
    // next to nothing; it cannot take less than the processor on it.
    if let (Some(board), Some(cpu)) = (watts.get("power.board"), watts.get("power.cpu"))
        && board < cpu
    {
        watts.remove("power.board");
    }
    let watts: Vec<(String, f64)> = watts
        .into_iter()
        // More than any processor takes: the counter began anew.
        .filter(|(_, w)| *w < 2000.0)
        .map(|(k, w)| (k.to_owned(), w))
        .collect();
    store.measure(env.now, &watts)
}

// ---- for the page

/// Everything for `data.json`.
///
/// # Errors
/// The database cannot be read.
pub fn read(env: &Env<'_>, store: &Store, found: &Found) -> Result<Value> {
    let since = kept::<(i64, Value)>(store, MISHAPS).map(|(since, _)| since);
    let falls = rows(
        store,
        "SELECT c, kind, SUM(CASE WHEN t > ?1 THEN n ELSE 0 END),
                SUM(CASE WHEN t > ?2 THEN n ELSE 0 END), SUM(n), MAX(t)
         FROM mishap WHERE t > ?3 GROUP BY 1, 2 ORDER BY 6 DESC",
        &[
            &(env.now - DAY),
            &(env.now - 7 * DAY),
            &(env.now - 30 * DAY),
        ],
        6,
    )?;
    let falls: Vec<Value> = falls
        .into_iter()
        .map(|mut row| {
            let stack = found.stack_of(row[0].as_str().unwrap_or(""));
            row.insert(1, json!(stack));
            Value::Array(row)
        })
        .collect();
    let pending = text(&env.paths.root().join("run/reboot-required.pkgs"));
    let mut pending: Vec<&str> = pending.lines().filter(|l| !l.is_empty()).collect();
    pending.sort_unstable();
    pending.dedup();
    Ok(json!({
        "since": since, "falls": falls,
        "boot": last_start(store, found)?, "starts": starts(env, store),
        "packages": kept::<Value>(store, PACKAGES), "pending": pending,
    }))
}

/// The newest system start step by step, and how long the ones before took.
fn last_start(store: &Store, found: &Found) -> Result<Value> {
    let Some(boot) = kept::<Boot>(store, BOOT) else {
        return Ok(Value::Null);
    };
    let phases = rows(
        store,
        "SELECT phase, ms FROM bootphase WHERE boot = ?1 ORDER BY rowid",
        &[&boot.at],
        2,
    )?;
    let mut services: BTreeMap<&str, (i64, Option<i64>)> = BTreeMap::new();
    for row in rows(
        store,
        "SELECT c, started - boot, ready - boot FROM bootup WHERE boot = ?1",
        &[&boot.at],
        3,
    )? {
        let (Some(stack), Some(started)) = (
            row[0].as_str().and_then(|c| found.stack_of(c)),
            row[1].as_i64(),
        ) else {
            continue;
        };
        let ready = row[2].as_i64();
        services
            .entry(stack)
            .and_modify(|(s, r)| {
                *s = started.min(*s);
                // Ready is a service when its last container is.
                *r = r.zip(ready).map(|(a, b)| a.max(b));
            })
            .or_insert((started, ready));
    }
    let list: Vec<Value> = services
        .iter()
        .map(|(id, (started, ready))| json!([id, started, ready]))
        .collect();
    let earlier = rows(
        store,
        "SELECT boot, MAX(COALESCE(ready, started)) - boot FROM bootup WHERE boot < ?1
         GROUP BY 1 ORDER BY 1 DESC LIMIT 10",
        &[&boot.at],
        2,
    )?;
    Ok(json!({"at": boot.at, "phases": phases, "services": list, "earlier": earlier}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    const NOW: i64 = 1_798_000_200;
    static ZONE: jiff::tz::TimeZone = jiff::tz::TimeZone::UTC;

    struct Rig {
        b: Bench,
        settings: super::super::Settings,
        store: Store,
    }

    impl Rig {
        fn new() -> Self {
            let b = Bench::new();
            let store = Store::open(&b.dir.path().join("web.db")).unwrap();
            Self {
                b,
                settings: super::super::Settings::default(),
                store,
            }
        }

        fn at(&self, now: i64, found: &Found) -> Value {
            let env = Env {
                paths: &self.b.paths,
                runner: self.b.runner.as_ref(),
                logger: &self.b.logger,
                history: None,
                settings: &self.settings,
                hostname: "",
                now,
                zone: &ZONE,
                fetch: &|_, _| Ok(()),
            };
            record(&env, &self.store, found).unwrap();
            read(&env, &self.store, found).unwrap()
        }
    }

    fn found(status: &str, detail: Detail) -> Found {
        Found {
            stacks: super::super::stacks::parse(
                &json!({"Names": "app", "State": "running", "Status": status, "Image": "x",
                    "Networks": "a", "Labels": "com.docker.compose.project=shop"})
                .to_string(),
            )
            .unwrap(),
            details: BTreeMap::from([("app".to_owned(), detail)]),
            ..Found::default()
        }
    }

    #[test]
    fn restarts_and_lacks_of_memory_are_counted_when_they_happen() {
        let rig = Rig::new();
        let group = "sys/fs/cgroup/system.slice/docker-a.scope/memory.events";
        rig.b
            .write("proc/7/cgroup", "0::/system.slice/docker-a.scope\n");
        rig.b.write(group, "low 0\noom 2\noom_kill 2\n");
        let app = |id: &str, restarts: u32, oom: bool, started: i64| {
            found(
                "Up",
                Detail {
                    id: id.to_owned(),
                    pid: 7,
                    restarts,
                    oom,
                    started: Some(started),
                    ..Detail::default()
                },
            )
        };
        // What was before the first look has no time.
        let seen = rig.at(NOW, &app("a", 5, false, 1));
        assert_eq!(seen["falls"], json!([]));
        assert_eq!(seen["since"], NOW);
        rig.b.write(group, "oom_kill 3\n");
        rig.at(NOW + 60, &app("a", 7, true, 2));
        // The same state again is nothing new.
        let seen = rig.at(NOW + 120, &app("a", 7, true, 2));
        assert_eq!(
            seen["falls"],
            json!([
                ["app", "shop", "memory", 1, 1, 1, NOW + 60],
                ["app", "shop", "restart", 2, 2, 2, NOW + 60]
            ])
        );
        // Made anew by an update: it counts from zero.
        rig.b.write(group, "oom_kill 0\n");
        let seen = rig.at(NOW + 2 * DAY, &app("b", 1, false, 3));
        assert_eq!(
            seen["falls"][0],
            json!(["app", "shop", "restart", 1, 3, 3, NOW + 2 * DAY])
        );
    }

    #[test]
    fn a_system_start_is_recorded_once_with_its_services() {
        assert_eq!(
            phases(
                "Startup finished in 8.254s (firmware) + 312ms (loader) + 1min 20.5s (userspace) = 1min 29s\ngraphical.target reached"
            ),
            [
                ("firmware".to_owned(), 8254),
                ("loader".to_owned(), 312),
                ("userspace".to_owned(), 80_500)
            ]
        );
        let rig = Rig::new();
        rig.b.write(
            "proc/sys/kernel/random/boot_id",
            "11111111-2222-3333-4444-555555555555\n",
        );
        rig.b.write("proc/stat", &format!("btime {}\n", NOW - 100));
        rig.b.route(
            "systemd-analyze time",
            "Startup finished in 2.5s (kernel) + 20s (userspace) = 22.5s\n",
        );
        let app = |status: &str, started: i64| {
            found(
                status,
                Detail {
                    pid: 7,
                    started: Some(started),
                    ..Detail::default()
                },
            )
        };
        rig.at(NOW, &app("Up 1 second (health: starting)", NOW - 40));
        // The clock was set: still the same start.
        rig.b.write("proc/stat", &format!("btime {}\n", NOW - 98));
        rig.at(NOW + 60, &app("Up (healthy)", NOW - 40));
        // A restart hours later changes nothing.
        let seen = rig.at(NOW + 9000, &app("Up (healthy)", NOW + 8000));
        assert_eq!(
            seen["boot"],
            json!({"at": NOW - 100, "phases": [["kernel", 2500], ["userspace", 20_000]],
                "services": [["shop", 60, 160]], "earlier": []})
        );
    }

    #[test]
    fn open_packages_are_asked_for_when_something_changed() {
        let rig = Rig::new();
        rig.b.write("var/lib/dpkg/status", "");
        rig.b
            .write("run/reboot-required.pkgs", "linux-base\nlibc6\nlibc6\n");
        let ask = "apt-get -s dist-upgrade";
        rig.b.route(ask, "Inst openssl [3.0.1] (3.0.2 Debian-Security:12/stable-security [amd64])\nInst curl [7.1] (7.2 Debian:12/stable [amd64])\n2 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n");
        let seen = rig.at(NOW, &Found::default());
        assert_eq!(seen["pending"], json!(["libc6", "linux-base"]));
        assert_eq!(
            seen["packages"]["open"],
            json!([
                ["openssl", "3.0.1", "3.0.2", true, false],
                ["curl", "7.1", "7.2", false, false]
            ])
        );
        // Nothing changed: not asked, so the broken answer does not matter.
        rig.b.route_exit(ask, 100, "");
        let seen = rig.at(NOW + DAY, &Found::default());
        assert_eq!(seen["packages"]["at"], NOW);
        let status = fs::File::open(rig.b.dir.path().join("var/lib/dpkg/status")).unwrap();
        status
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(5))
            .unwrap();
        let seen = rig.at(NOW + 2 * DAY, &Found::default());
        assert_eq!(seen["packages"]["open"], Value::Null);
    }

    #[test]
    fn power_comes_from_the_counter_also_when_it_runs_over() {
        let rig = Rig::new();
        let zone = |name: &str, kind: &str, uj: u64| {
            let dir = format!("sys/class/powercap/{name}");
            rig.b.write(&format!("{dir}/name"), &format!("{kind}\n"));
            rig.b
                .write(&format!("{dir}/max_energy_range_uj"), "1000000000\n");
            rig.b.write(&format!("{dir}/energy_uj"), &format!("{uj}\n"));
        };
        let watts = |now: i64| {
            rows(
                &rig.store,
                "SELECT k, v FROM sample WHERE t = ?1",
                &[&now],
                2,
            )
            .unwrap()
        };
        zone("intel-rapl:0", "package-0", 500_000_000);
        zone("intel-rapl:0:0", "core", 1);
        zone("intel-rapl-mmio:0", "package-0", 500_000_000);
        rig.at(NOW, &Found::default());
        zone("intel-rapl:0", "package-0", 980_000_000);
        rig.at(NOW + 60, &Found::default());
        assert_eq!(watts(NOW + 60), [[json!("power.cpu"), json!(8.0)]]);
        zone("intel-rapl:0", "package-0", 580_000_000);
        rig.at(NOW + 120, &Found::default());
        assert_eq!(watts(NOW + 120), [[json!("power.cpu"), json!(10.0)]]);
        // A platform counter that is not wired is left out, a real one counts.
        zone("intel-rapl:1", "psys", 0);
        zone("intel-rapl:0", "package-0", 580_000_000);
        rig.at(NOW + 180, &Found::default());
        zone("intel-rapl:1", "psys", 4_000_000);
        zone("intel-rapl:0", "package-0", 940_000_000);
        rig.at(NOW + 240, &Found::default());
        assert_eq!(watts(NOW + 240), [[json!("power.cpu"), json!(6.0)]]);
        zone("intel-rapl:1", "psys", 724_000_000);
        zone("intel-rapl:0", "package-0", 300_000_000);
        rig.at(NOW + 300, &Found::default());
        assert_eq!(
            watts(NOW + 300),
            [
                [json!("power.board"), json!(12.0)],
                [json!("power.cpu"), json!(6.0)]
            ]
        );
    }

    #[test]
    fn a_container_that_starts_again_and_again_is_told_from_a_slow_start() {
        let b = Bench::new();
        assert_eq!(falling(&b.paths, 0), (Vec::new(), Vec::new()));
        let store = Store::open(&b.paths.state_dir().join("web.db")).unwrap();
        let now = 1_798_023_600;
        let note = |ago: i64, name: &str, kind: &str, n: i64| {
            store
                .db
                .execute(
                    "INSERT INTO mishap VALUES (?1,?2,?3,?4)",
                    params![now - ago, name, kind, n],
                )
                .unwrap();
        };
        // Waited for its database after the backup.
        note(3000, "slow", "restart", 3);
        note(2940, "slow", "restart", 1);
        // Twice a day is seldom enough.
        note(9000, "rare", "restart", 1);
        note(300, "rare", "restart", 1);
        for ago in [9000, 8000, 7000] {
            note(ago, "loop", "restart", 1);
        }
        for ago in [LINGER + 9000, LINGER + 8000, LINGER + 7000] {
            note(ago, "over", "restart", 1);
        }
        note(LINGER + 60, "before", "memory", 1);
        note(LINGER - 60, "hungry", "memory", 2);
        assert_eq!(
            falling(&b.paths, now),
            (vec![("loop".to_owned(), 3)], vec![("hungry".to_owned(), 2)])
        );
    }
}
