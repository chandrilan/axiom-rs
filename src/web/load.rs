//! What is read from and written to every disk, and by which service (V-341):
//! the whole disk from `/proc/diskstats`, a container from the `io.stat` of
//! its cgroup (version 2). Sums per hour. Also the arrays of mdadm and the
//! SMART values since the beginning.

use super::Env;
use super::stacks::Found;
use super::store::{Store, failed};
use super::view::{events, rows};
use crate::error::Result;
use rusqlite::params;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

const DAY: i64 = 86_400;
/// The last readings, in the key-value table.
const KEPT: &str = "io";
/// Read and written bytes since the start of the disk or container.
type Pair = (u64, u64);

fn text(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

/// The device (`8:0`) behind every mount of AXIOM; of a partition its disk,
/// because a cgroup counts only whole disks.
fn devices(env: &Env<'_>) -> Vec<(&'static str, String)> {
    let root = env.paths.root();
    let mounts = text(&root.join("proc/self/mountinfo"));
    let mut wanted = vec![("system", "/".to_owned())];
    let shown = |path: &Path| format!("/{}", path.strip_prefix(root).unwrap_or(path).display());
    wanted.extend(env.paths.data_mount().map(|m| ("data", shown(&m))));
    wanted.push(("backup", shown(&env.paths.backup_mount())));
    wanted
        .into_iter()
        .filter_map(|(id, mount)| {
            let device = mounts.lines().rev().find_map(|line| {
                let fields: Vec<&str> = line.split(' ').collect();
                (*fields.get(4)? == mount).then(|| fields[2].to_owned())
            })?;
            let place = root.join("sys/dev/block").join(&device);
            let whole = place.join("partition").exists().then(|| {
                let disk = fs::canonicalize(&place).ok()?;
                Some(text(&disk.parent()?.join("dev")).trim().to_owned())
            });
            Some((id, whole.flatten().unwrap_or(device)))
        })
        .collect()
}

/// `8:0 rbytes=1 wbytes=2 rios=3 …`
fn cgroup(stat: &str, device: &str) -> Option<Pair> {
    let line = stat
        .lines()
        .find_map(|l| l.strip_prefix(device)?.strip_prefix(' '))?;
    let field = |key: &str| {
        line.split(' ')
            .find_map(|f| f.strip_prefix(key)?.parse::<u64>().ok())
    };
    Some((field("rbytes=")?, field("wbytes=")?))
}

/// Disk and container (empty: everything) → the counters now.
fn counters(env: &Env<'_>, found: &Found) -> BTreeMap<String, Pair> {
    let root = env.paths.root();
    let devices = devices(env);
    let mut list = BTreeMap::new();
    for line in text(&root.join("proc/diskstats")).lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 10 {
            continue;
        }
        let device = format!("{}:{}", f[0], f[1]);
        for (id, _) in devices.iter().filter(|(_, d)| *d == device) {
            if let (Ok(read), Ok(written)) = (f[5].parse::<u64>(), f[9].parse::<u64>()) {
                // Sectors of 512 bytes, whatever the disk uses.
                list.insert(format!("{id}/"), (read * 512, written * 512));
            }
        }
    }
    for (name, detail) in found.details.iter().filter(|(_, d)| d.pid > 0) {
        let groups = text(&root.join(format!("proc/{}/cgroup", detail.pid)));
        let Some(group) = groups.lines().find_map(|l| l.strip_prefix("0::/")) else {
            continue;
        };
        let stat = text(&root.join("sys/fs/cgroup").join(group).join("io.stat"));
        for (id, device) in &devices {
            if let Some(pair) = cgroup(&stat, device) {
                list.insert(format!("{id}/{name}"), pair);
            }
        }
    }
    list
}

/// What was added since the last reading; a smaller counter began anew.
fn added(old: Pair, new: Pair) -> Pair {
    let step = |a: u64, b: u64| b.checked_sub(a).unwrap_or(b);
    (step(old.0, new.0), step(old.1, new.1))
}

/// Reads the counters and adds up what is new.
///
/// # Errors
/// The database cannot be written.
pub fn record(env: &Env<'_>, store: &Store, found: &Found) -> Result<()> {
    let new = counters(env, found);
    let old = store
        .get(KEPT)
        .and_then(|t| serde_json::from_str::<(i64, BTreeMap<String, Pair>)>(&t).ok());
    store.put(KEPT, &json!([env.now, new]).to_string())?;
    let Some((time, old)) = old else {
        return Ok(());
    };
    // After a longer gap nobody knows to which hour it belongs.
    let Some(seconds) = u32::try_from(env.now - time)
        .ok()
        .filter(|s| (1..=900).contains(s))
    else {
        return Ok(());
    };
    let mut sums: BTreeMap<(&str, &str), Pair> = BTreeMap::new();
    for (key, pair) in &new {
        let (Some((disk, name)), Some(before)) = (key.split_once('/'), old.get(key)) else {
            continue;
        };
        let stack = if name.is_empty() {
            Some("")
        } else {
            found.stack_of(name)
        };
        let (Some(stack), more) = (stack, added(*before, *pair)) else {
            continue;
        };
        let sum = sums.entry((disk, stack)).or_default();
        *sum = (sum.0 + more.0, sum.1 + more.1);
    }
    let hour = env.now - env.now.rem_euclid(3600);
    let number = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
    let step = store.db.unchecked_transaction().map_err(failed)?;
    let mut rates = Vec::new();
    for ((disk, stack), (read, written)) in sums {
        if stack.is_empty() {
            #[allow(clippy::cast_precision_loss)] // shown with three digits
            for (way, bytes) in [("r", read), ("w", written)] {
                rates.push((
                    format!("io.{way}.{disk}"),
                    bytes as f64 / f64::from(seconds),
                ));
            }
        }
        if read + written > 0 {
            step.execute(
                "INSERT INTO load VALUES (?1,?2,?3,?4,?5)
                 ON CONFLICT DO UPDATE SET r = r + excluded.r, w = w + excluded.w",
                params![hour, disk, stack, number(read), number(written)],
            )
            .map_err(failed)?;
        }
    }
    step.commit().map_err(failed)?;
    store.measure(env.now, &rates)
}

/// Read and written per disk and service (empty: the whole disk) in 24 hours
/// and in 30 days.
///
/// # Errors
/// The database cannot be read.
pub fn read(env: &Env<'_>, store: &Store) -> Result<Value> {
    let since = |from: i64| {
        rows(
            store,
            "SELECT disk, stack, SUM(r), SUM(w) FROM load WHERE t > ?1 GROUP BY 1, 2",
            &[&from],
            4,
        )
    };
    let first = rows(store, "SELECT MIN(t) FROM load", &[], 1)?;
    Ok(json!({
        "since": first[0][0],
        "day": since(env.now - DAY)?,
        "month": since(env.now - 30 * DAY)?,
    }))
}

/// The arrays of `/proc/mdstat`: name, level, members, state (`UU`), and
/// what runs with its percentage.
#[must_use]
pub fn raid(env: &Env<'_>) -> Value {
    let mut list: Vec<Value> = Vec::new();
    for line in text(&env.paths.mdstat()).lines() {
        if let Some((name, rest)) = line.split_once(" : ")
            && name.starts_with("md")
        {
            let words: Vec<&str> = rest.split_whitespace().collect();
            let members: Vec<&str> = words
                .iter()
                .filter_map(|w| w.split_once('[').map(|(disk, _)| disk))
                .collect();
            let level = words.iter().find(|w| w.starts_with("raid"));
            list.push(
                json!({"name": name, "active": words.first() == Some(&"active"),
                "level": level, "members": members, "state": null, "work": null}),
            );
            continue;
        }
        let Some(array) = list.last_mut() else {
            continue;
        };
        let inside = |w: &str| Some(w.strip_prefix('[')?.strip_suffix(']')?.to_owned());
        if let Some(state) = line
            .split_whitespace()
            .filter_map(inside)
            .find(|s| !s.is_empty() && s.bytes().all(|b| matches!(b, b'U' | b'_')))
        {
            array["state"] = json!(state);
        }
        for kind in ["resync", "recovery", "check", "reshape"] {
            if let Some((_, rest)) = line.split_once(&format!("{kind} ="))
                && let Some(percent) = rest
                    .split('%')
                    .next()
                    .and_then(|p| p.trim().parse::<f64>().ok())
            {
                array["work"] = json!([kind, percent]);
            }
        }
    }
    Value::Array(list)
}

/// The SMART values of every night: disk → time, temperature, reallocated
/// and pending sectors, hours of operation.
#[must_use]
pub fn smart(env: &Env<'_>) -> Value {
    let mut lines: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for event in events(env, "smart", 36_500) {
        let field = |key: &str| event.data.get(key).cloned().unwrap_or(Value::Null);
        if let Some(disk) = event.data.get("dev").and_then(Value::as_str) {
            lines.entry(disk.to_owned()).or_default().push(json!([
                event.time,
                field("tc"),
                field("rs"),
                field("pc"),
                field("h")
            ]));
        }
    }
    join_renamed(&mut lines);
    json!(lines)
}

/// A disk was once named by its model alone, now by the model and the end of
/// its serial number (V-056). The old line belongs to the new name: left
/// alone, the page shows one disk twice. With two disks of one model it
/// cannot be told whose it was, so it goes.
fn join_renamed(lines: &mut BTreeMap<String, Vec<Value>>) {
    let tailed = |name: &str, model: &str| {
        name.strip_prefix(model)
            .and_then(|rest| rest.strip_prefix('-'))
            .is_some_and(|tail| tail.len() == 4 && tail.bytes().all(|b| b.is_ascii_alphanumeric()))
    };
    let at = |v: Option<&Value>| v.and_then(|v| v[0].as_i64());
    let names: Vec<String> = lines.keys().cloned().collect();
    for model in &names {
        let heirs: Vec<&String> = names.iter().filter(|n| tailed(n, model)).collect();
        let ended = at(lines.get(model).and_then(|l| l.last()));
        // Only a line that ended before every successor began.
        if heirs.is_empty() || heirs.iter().any(|h| at(lines[*h].first()) < ended) {
            continue;
        }
        let Some(mut old) = lines.remove(model) else {
            continue;
        };
        if let [heir] = heirs[..] {
            let new = lines.entry(heir.clone()).or_default();
            old.append(new);
            *new = old;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    const NOW: i64 = 1_798_000_200;
    static ZONE: jiff::tz::TimeZone = jiff::tz::TimeZone::UTC;

    fn env<'a>(b: &'a Bench, settings: &'a super::super::Settings, now: i64) -> Env<'a> {
        Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            history: Some(&b.history),
            settings,
            hostname: "",
            now,
            zone: &ZONE,
            fetch: &|_, _| Ok(()),
        }
    }

    #[test]
    fn a_disk_that_got_a_new_name_is_one_line() {
        let line = |times: &[i64]| times.iter().map(|t| json!([t, 40, 0, 0, 1])).collect();
        let mut lines: BTreeMap<String, Vec<Value>> = [
            // Renamed: one successor takes the history over.
            ("TOSHIBA_MQ04UBD200", line(&[1, 2])),
            ("TOSHIBA_MQ04UBD200-124T", line(&[3])),
            // A pair of one model: the old line cannot be given to either.
            ("SSD_128-00000", line(&[1])),
            ("SSD_128-00000-8256", line(&[2])),
            ("SSD_128-00000-9HNT", line(&[2])),
            // Still measured under the short name: another disk.
            ("ST2000", line(&[1, 9])),
            ("ST2000-AB12", line(&[5])),
        ]
        .into_iter()
        .map(|(name, l): (&str, Vec<Value>)| (name.to_owned(), l))
        .collect();
        join_renamed(&mut lines);
        assert_eq!(
            lines.keys().collect::<Vec<_>>(),
            [
                "SSD_128-00000-8256",
                "SSD_128-00000-9HNT",
                "ST2000",
                "ST2000-AB12",
                "TOSHIBA_MQ04UBD200-124T"
            ]
        );
        assert_eq!(lines["TOSHIBA_MQ04UBD200-124T"].len(), 3);
    }

    #[test]
    fn disks_and_containers_are_added_up_per_hour() {
        let b = Bench::new();
        let settings = super::super::Settings::default();
        let store = Store::open(&b.dir.path().join("web.db")).unwrap();
        // A partition of a disk, as in `/sys`.
        b.write("sys/devices/sda/dev", "8:0\n");
        b.write("sys/devices/sda/sda2/partition", "2\n");
        fs::create_dir_all(b.dir.path().join("sys/dev/block")).unwrap();
        std::os::unix::fs::symlink(
            b.dir.path().join("sys/devices/sda/sda2"),
            b.dir.path().join("sys/dev/block/8:2"),
        )
        .unwrap();
        b.write(
            "proc/self/mountinfo",
            "22 1 8:2 / / rw - ext4 /dev/sda2 rw\n",
        );
        b.write("proc/7/cgroup", "0::/system.slice/docker-abc.scope\n");
        let stacks = super::super::stacks::parse(
            &json!({"Names": "app", "State": "running", "Status": "Up", "Image": "x", "Networks": "a",
                "Labels": "com.docker.compose.project=shop"})
            .to_string(),
        )
        .unwrap();
        let mut found = Found {
            stacks,
            ..Found::default()
        };
        found.details.insert(
            "app".to_owned(),
            super::super::stacks::Detail {
                pid: 7,
                ..Default::default()
            },
        );
        let turn = |now: i64, disk: (u64, u64), app: (u64, u64)| {
            b.write(
                "proc/diskstats",
                &format!(
                    "8 0 sda 9 0 {} 0 9 0 {} 0 0 0 0\n8 2 sda2 1 0 5 0 1 0 5 0 0 0 0\n",
                    disk.0, disk.1
                ),
            );
            b.write(
                "sys/fs/cgroup/system.slice/docker-abc.scope/io.stat",
                &format!(
                    "9:127 rbytes=1 wbytes=1\n8:0 rbytes={} wbytes={} rios=1\n",
                    app.0, app.1
                ),
            );
            record(&env(&b, &settings, now), &store, &found).unwrap();
        };
        turn(NOW, (1000, 1000), (0, 500));
        turn(NOW + 60, (1100, 1200), (512, 1500));
        // The container was started again and wrote 40 since.
        turn(NOW + 120, (1100, 1200), (0, 40));
        let seen = read(&env(&b, &settings, NOW + 120), &store).unwrap();
        assert_eq!(
            seen["day"],
            json!([
                ["system", "", 51_200, 102_400],
                ["system", "shop", 512, 1040]
            ])
        );
        // After a long gap nothing is guessed.
        turn(NOW + 9000, (9000, 9000), (0, 9000));
        let seen = read(&env(&b, &settings, NOW + 9000), &store).unwrap();
        assert_eq!(seen["day"][0][2], 51_200);
    }

    #[test]
    fn the_raid_is_read_with_what_it_is_doing() {
        let b = Bench::new();
        b.write(
            "proc/mdstat",
            "Personalities : [raid1]\nmd127 : active raid1 sdb1[1] sdd1[0](F)\n      1953381376 blocks super 1.2 [2/1] [U_]\n      [==>..]  recovery = 12.6% (1/2) finish=9min\n      bitmap: 0/15 pages [0KB], 65536KB chunk\n\nunused devices: <none>\n",
        );
        let settings = super::super::Settings::default();
        assert_eq!(
            raid(&env(&b, &settings, NOW)),
            json!([{"name": "md127", "active": true, "level": "raid1", "members": ["sdb1", "sdd1"],
                "state": "U_", "work": ["recovery", 12.6]}])
        );
    }

    #[test]
    fn smart_values_become_one_line_per_disk() {
        let b = Bench::new();
        let settings = super::super::Settings::default();
        let fields = [
            ("dev", json!("MODEL-1234")),
            ("tc", json!(31)),
            ("rs", json!(0)),
            ("pc", json!(0)),
            ("h", json!(900)),
        ];
        b.history.record(&b.logger, NOW - 9, "smart", None, &fields);
        assert_eq!(
            smart(&env(&b, &settings, NOW)),
            json!({"MODEL-1234": [[NOW - 9, 31, 0, 0, 900]]})
        );
    }
}
