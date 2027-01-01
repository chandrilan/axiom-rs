//! One measurement per minute: processor, memory, network, disks and
//! temperatures from `/proc` and `/sys`, and the containers per project.
//! What cannot be read is left out.

use super::store::Store;
use super::{Env, stacks::Found};
use crate::error::Result;
use std::collections::BTreeMap;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// A file of the kernel. Behind `take` no size is asked for first, which
/// such a file cannot tell anyway (V-574).
fn text(path: &Path) -> String {
    let mut found = String::new();
    match fs::File::open(path).map(|f| f.take(1 << 24).read_to_string(&mut found)) {
        Ok(Ok(_)) => found,
        _ => String::new(),
    }
}

/// Where the values of a container lie, by its name and first process: asked
/// once, not at every sample (V-574).
pub(super) type Groups = BTreeMap<(String, u32), PathBuf>;

#[allow(clippy::cast_precision_loss)] // counters shown with three digits
fn real(number: u64) -> f64 {
    number as f64
}

/// The counters that only grow; two readings give a rate.
pub(super) fn counters(root: &Path) -> BTreeMap<String, u64> {
    let mut found = BTreeMap::new();
    let stat = text(&root.join("proc/stat"));
    if let Some(line) = stat.lines().find(|l| l.starts_with("cpu ")) {
        let ticks: Vec<u64> = line
            .split_whitespace()
            .skip(1)
            .take(8)
            .filter_map(|v| v.parse().ok())
            .collect();
        if ticks.len() == 8 {
            found.insert("cpu.all".to_owned(), ticks.iter().sum());
            found.insert("cpu.idle".to_owned(), ticks[3] + ticks[4]);
            found.insert("cpu.wait".to_owned(), ticks[4]);
        }
    }
    let (mut received, mut sent) = (0, 0);
    // The network of the first process: the live feed has one of its own,
    // where only `lo` is and every counter of the outside stayed 0.
    let mut dev = text(&root.join("proc/1/net/dev"));
    if dev.is_empty() {
        dev = text(&root.join("proc/net/dev"));
    }
    let physical = |name: &str| {
        ["sys/class/net", "proc/1/root/sys/class/net"]
            .iter()
            .any(|dir| root.join(dir).join(name).join("device").exists())
    };
    for line in dev.lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        // Bridges and the ends of containers count everything twice.
        if !physical(name.trim()) {
            continue;
        }
        let values: Vec<u64> = rest
            .split_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect();
        if values.len() >= 16 {
            received += values[0];
            sent += values[8];
        }
    }
    found.insert("net.in".to_owned(), received);
    found.insert("net.out".to_owned(), sent);
    for (kind, key) in PRESSURES {
        if let Some(waited) = waited(&root.join("proc/pressure").join(kind)) {
            found.insert(key.to_owned(), waited);
        }
    }
    found
}

const PRESSURES: [(&str, &str); 3] = [("cpu", "psi.cpu"), ("memory", "psi.mem"), ("io", "psi.io")];

/// Microseconds in which at least one task waited, from a pressure file.
fn waited(file: &Path) -> Option<u64> {
    text(file)
        .lines()
        .find_map(|l| l.strip_prefix("some "))?
        .split_whitespace()
        .find_map(|f| f.strip_prefix("total="))?
        .parse()
        .ok()
}

/// Microseconds waited as percent of the time.
fn percent_waited(microseconds: f64, seconds: f64) -> f64 {
    (microseconds / seconds / 10_000.0).min(100.0)
}

/// Percent and rates from two readings `seconds` apart.
pub(super) fn rates(
    old: &BTreeMap<String, u64>,
    new: &BTreeMap<String, u64>,
    seconds: f64,
) -> Vec<(String, f64)> {
    // A counter that is smaller now started again (boot). A service that was
    // not there before began at zero.
    let units = old.keys().any(|k| k.starts_with("u."));
    let step = |key: &str| {
        let before = old.get(key).copied();
        let before = before.or_else(|| (units && key.starts_with("u.")).then_some(0));
        Some(real(new.get(key)?.checked_sub(before?)?))
    };
    let mut found = Vec::new();
    if let (Some(all), Some(idle), Some(wait)) =
        (step("cpu.all"), step("cpu.idle"), step("cpu.wait"))
        && all > 0.0
    {
        found.push(("cpu".to_owned(), (all - idle) / all * 100.0));
        found.push(("iowait".to_owned(), wait / all * 100.0));
    }
    for key in ["disk.read", "disk.write"] {
        if let Some(bytes) = step(key) {
            found.push((key.to_owned(), bytes / seconds));
        }
    }
    // Also those of the counting table (V-674).
    for key in new.keys().filter(|k| k.starts_with("net.")) {
        if let Some(bytes) = step(key) {
            found.push((key.clone(), bytes / seconds));
        }
    }
    for key in new.keys().filter(|k| k.starts_with("vol.")) {
        if let Some(bytes) = step(key) {
            found.push((key.clone(), bytes / seconds));
        }
    }
    for key in new.keys() {
        // Percent of one core, as Docker says it; bytes a second.
        if let Some(value) = step(key) {
            if key.starts_with("c.cpu:") {
                found.push((key.clone(), value / seconds / 10_000.0));
            } else if key.starts_with("u.cpu:") {
                let percent = value / seconds / 10_000.0;
                if percent >= UNIT_LEAST.0 {
                    found.push((key.clone(), percent));
                }
            } else if ["c.io:", "c.net:", "c.rx:", "c.tx:"]
                .iter()
                .any(|p| key.starts_with(p))
            {
                found.push((key.clone(), value / seconds));
            } else if key.starts_with("psi.") {
                found.push((key.clone(), percent_waited(value, seconds)));
            }
        }
    }
    // Of a container what it waited for most: processor, memory or disks.
    let mut most: BTreeMap<&str, f64> = BTreeMap::new();
    for key in new.keys() {
        if let Some(rest) = key.strip_prefix("c.psi.")
            && let Some((_, name)) = rest.split_once(':')
            && let Some(value) = step(key)
        {
            let so_far = most.entry(name).or_default();
            *so_far = so_far.max(percent_waited(value, seconds));
        }
    }
    found.extend(most.into_iter().map(|(n, v)| (format!("c.psi:{n}"), v)));
    found.extend(volume_rates(old, new, seconds));
    found
}

/// Of every volume how busy it is (V-519), from the members below it: of a
/// mirror the busier disk counts, the time per operation is that of all.
fn volume_rates(
    old: &BTreeMap<String, u64>,
    new: &BTreeMap<String, u64>,
    seconds: f64,
) -> Vec<(String, f64)> {
    let mut most: BTreeMap<String, f64> = BTreeMap::new();
    let mut spent: BTreeMap<&str, (f64, f64)> = BTreeMap::new();
    for (key, now) in new {
        let Some((volume, rest)) = key.strip_prefix("vd.").and_then(|k| k.split_once('.')) else {
            continue;
        };
        let (Some((_, what)), Some(passed)) = (
            rest.rsplit_once('.'),
            old.get(key).and_then(|before| now.checked_sub(*before)),
        ) else {
            continue;
        };
        let passed = real(passed);
        let (curve, value) = match what {
            "busy" => ("busy", (passed / 10.0 / seconds).min(100.0)),
            "ms" => {
                spent.entry(volume).or_default().0 += passed;
                ("time", passed / 10.0 / seconds)
            }
            "queue" => ("queue", passed / 1000.0 / seconds),
            _ => {
                spent.entry(volume).or_default().1 += passed;
                continue;
            }
        };
        let so_far = most.entry(format!("vol.{curve}.{volume}")).or_default();
        *so_far = so_far.max(value);
    }
    for (volume, (ms, done)) in spent {
        if done > 0.0 {
            most.insert(format!("vol.await.{volume}"), ms / done);
        }
    }
    most.into_iter().collect()
}

pub(super) fn memory(root: &Path) -> Vec<(String, f64)> {
    let info = text(&root.join("proc/meminfo"));
    let kib = |key: &str| {
        info.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
            .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
    };
    let mut found = Vec::new();
    if let (Some(all), Some(free)) = (kib("MemTotal"), kib("MemAvailable")) {
        found.push(("mem.used".to_owned(), real(all.saturating_sub(free) * 1024)));
        found.push(("mem.all".to_owned(), real(all * 1024)));
        // What the kernel keeps of files and gives back when it is needed.
        if let (Some(empty), Some(cached)) = (kib("MemFree"), kib("Cached")) {
            let cache = (cached + kib("Buffers").unwrap_or(0) + kib("SReclaimable").unwrap_or(0))
                .saturating_sub(kib("Shmem").unwrap_or(0));
            found.push(("mem.cache".to_owned(), real(cache * 1024)));
            found.push(("mem.free".to_owned(), real(empty * 1024)));
        }
    }
    if let (Some(all), Some(free)) = (kib("SwapTotal"), kib("SwapFree")) {
        found.push((
            "swap.used".to_owned(),
            real(all.saturating_sub(free) * 1024),
        ));
    }
    if let Some(load) = text(&root.join("proc/loadavg"))
        .split_whitespace()
        .next()
        .and_then(|v| v.parse().ok())
    {
        found.push(("load".to_owned(), load));
    }
    found
}

/// Every temperature sensor and fan; `temp.cpu` and `temp.disk` are the
/// hottest of their kind.
pub(crate) fn temperatures(root: &Path) -> Vec<(String, f64)> {
    let mut hottest: BTreeMap<&str, f64> = BTreeMap::new();
    let mut found = Vec::new();
    for chip in fs::read_dir(root.join("sys/class/hwmon"))
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
    {
        let name = text(&chip.path().join("name")).trim().to_owned();
        let kind = match name.as_str() {
            "coretemp" | "k10temp" | "zenpower" | "cpu_thermal" => Some("temp.cpu"),
            "drivetemp" | "nvme" => Some("temp.disk"),
            _ => None,
        };
        for entry in fs::read_dir(chip.path())
            .into_iter()
            .flatten()
            .filter_map(std::result::Result::ok)
        {
            let file = entry.file_name().to_string_lossy().into_owned();
            let Some(sensor) = file.strip_suffix("_input") else {
                continue;
            };
            let Ok(value) = text(&entry.path()).trim().parse::<f64>() else {
                continue;
            };
            let label = text(&chip.path().join(format!("{sensor}_label")));
            let label = if label.trim().is_empty() {
                sensor
            } else {
                label.trim()
            };
            if sensor.starts_with("temp") {
                found.push((format!("temp.{name}.{label}"), value / 1000.0));
                // Sensor 1 is the whole package or disk.
                if sensor == "temp1"
                    && let Some(kind) = kind
                {
                    let most = hottest.entry(kind).or_insert(f64::MIN);
                    *most = most.max(value / 1000.0);
                }
            } else if sensor.starts_with("fan") {
                found.push((format!("fan.{name}.{label}"), value));
            }
        }
    }
    found.extend(hottest.into_iter().map(|(k, v)| (k.to_owned(), v)));
    found
}

/// What the whole disks have read and written, in bytes.
pub(super) fn disks(root: &Path) -> BTreeMap<String, u64> {
    let mut found = BTreeMap::new();
    for line in text(&root.join("proc/diskstats")).lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let number = |at: usize| fields.get(at).and_then(|v| v.parse::<u64>().ok());
        if let Some(name) = fields.get(2)
            && root.join("sys/block").join(name).join("device").exists()
            && let (Some(read), Some(written)) = (number(5), number(9))
        {
            // Sectors of 512 bytes, whatever the disk uses.
            *found.entry("disk.read".to_owned()).or_insert(0) += read * 512;
            *found.entry("disk.write".to_owned()).or_insert(0) += written * 512;
        }
    }
    found
}

/// The volumes of the server that are mounted: the name the page knows them
/// by, the mount point and the disks or partitions below (V-424).
pub(super) fn volumes(
    root: &Path,
    mounts: &[(&'static str, String)],
) -> Vec<(&'static str, String, Vec<String>)> {
    let table = text(&root.join("proc/mounts"));
    let entries = |dir: &Path| {
        fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(std::result::Result::ok)
    };
    let mut found = Vec::new();
    for (name, mount) in mounts {
        // The last line counts: what was mounted on top.
        let Some(source) = table.lines().rev().find_map(|line| {
            let mut fields = line.split_whitespace();
            let source = fields.next()?;
            (fields.next()? == mount).then(|| source.strip_prefix("/dev/"))?
        }) else {
            continue;
        };
        let kernel = source
            .strip_prefix("mapper/")
            .and_then(|mapping| {
                entries(&root.join("sys/block"))
                    .find(|e| text(&e.path().join("dm/name")).trim() == mapping)
            })
            .map_or_else(
                || source.to_owned(),
                |e| e.file_name().to_string_lossy().into_owned(),
            );
        // A Btrfs over several disks is named by one of them.
        let members = entries(&root.join("sys/fs/btrfs"))
            .map(|fs| {
                entries(&fs.path().join("devices"))
                    .map(|d| d.file_name().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
            })
            .find(|members| members.contains(&kernel))
            .unwrap_or_else(|| vec![kernel.clone()]);
        found.push((*name, mount.clone(), members));
    }
    found
}

/// How full a file system is, as `df` says it.
fn used_percent(mount: &Path) -> Option<f64> {
    let stat = rustix::fs::statvfs(mount).ok()?;
    let used = stat.f_blocks.saturating_sub(stat.f_bfree);
    let all = used.saturating_add(stat.f_bavail);
    (all > 0).then(|| real(used) / real(all) * 100.0)
}

/// What the volumes have read and written, in bytes, and how full they are.
fn volume_values(
    root: &Path,
    mounts: &[(&'static str, String)],
    counters: &mut BTreeMap<String, u64>,
) -> Vec<(String, f64)> {
    let table = text(&root.join("proc/diskstats"));
    let line = |disk: &str| {
        table
            .lines()
            .map(|line| line.split_whitespace().collect::<Vec<_>>())
            .find(|fields| fields.get(2) == Some(&disk))
    };
    let mut values = Vec::new();
    for (name, mount, members) in volumes(root, mounts) {
        for disk in &members {
            let Some(fields) = line(disk) else { continue };
            let number = |at: usize| fields.get(at).and_then(|v| v.parse::<u64>().ok());
            if let (Some(read), Some(written)) = (number(5), number(9)) {
                *counters.entry(format!("vol.read.{name}")).or_insert(0) += read * 512;
                *counters.entry(format!("vol.write.{name}")).or_insert(0) += written * 512;
            }
            // Operations done, the milliseconds they took, the milliseconds
            // with anything in flight and those of the whole queue.
            if let (
                Some(reads),
                Some(read_ms),
                Some(writes),
                Some(write_ms),
                Some(busy),
                Some(queue),
            ) = (
                number(3),
                number(6),
                number(7),
                number(10),
                number(12),
                number(13),
            ) {
                for (what, value) in [
                    ("done", reads + writes),
                    ("ms", read_ms + write_ms),
                    ("busy", busy),
                    ("queue", queue),
                ] {
                    counters.insert(format!("vd.{name}.{disk}.{what}"), value);
                }
            }
        }
        if let Some(percent) = used_percent(&root.join(mount.trim_start_matches('/'))) {
            values.push((format!("use.{name}"), percent));
        }
    }
    values
}

/// The cgroup files of every running container (V-384): no program is
/// started. Counters go to `counters`, the memory of now is returned.
pub(super) fn containers<'a>(
    root: &Path,
    running: impl Iterator<Item = (&'a str, u32, bool)>,
    counters: &mut BTreeMap<String, u64>,
    groups: &mut Groups,
) -> Vec<(String, f64)> {
    let mut values = Vec::new();
    for (name, pid, host_network) in running {
        let key = (name.to_owned(), pid);
        let group = if let Some(group) = groups.get(&key) {
            group.clone()
        } else {
            let found = text(&root.join(format!("proc/{pid}/cgroup")));
            let Some(group) = found.lines().find_map(|l| l.strip_prefix("0::/")) else {
                continue;
            };
            let group = root.join("sys/fs/cgroup").join(group);
            groups.insert(key.clone(), group.clone());
            group
        };
        let field = |file: &str, key: &str| {
            text(&group.join(file))
                .lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix(' '))
                .and_then(|v| v.trim().parse::<u64>().ok())
        };
        let number = |file: &str| text(&group.join(file)).trim().parse::<u64>().ok();
        if let Some(used) = field("cpu.stat", "usage_usec") {
            counters.insert(format!("c.cpu:{name}"), used);
        } else {
            // Gone or moved: ask again the next time.
            groups.remove(&key);
        }
        // Like Docker: file cache that can go at once does not count.
        if let Some(used) = number("memory.current") {
            let idle = field("memory.stat", "inactive_file").unwrap_or(0);
            values.push((format!("c.mem:{name}"), real(used.saturating_sub(idle))));
        }
        if let Some(swapped) = number("memory.swap.current") {
            values.push((format!("c.swap:{name}"), real(swapped)));
        }
        let io = text(&group.join("io.stat"));
        if !io.is_empty() {
            let bytes: u64 = io
                .split_whitespace()
                .filter_map(|f| {
                    f.strip_prefix("rbytes=")
                        .or_else(|| f.strip_prefix("wbytes="))
                })
                .filter_map(|v| v.parse::<u64>().ok())
                .sum();
            counters.insert(format!("c.io:{name}"), bytes);
        }
        // A container on the network of the host has no counters of its own.
        if !host_network {
            let dev = text(&root.join(format!("proc/{pid}/net/dev")));
            let bytes: Vec<(u64, u64)> = dev
                .lines()
                .filter_map(|l| l.split_once(':'))
                .filter(|(name, _)| name.trim() != "lo")
                .filter_map(|(_, rest)| {
                    let v: Vec<u64> = rest
                        .split_whitespace()
                        .filter_map(|v| v.parse().ok())
                        .collect();
                    (v.len() >= 16).then(|| (v[0], v[8]))
                })
                .collect();
            if !bytes.is_empty() {
                let (received, sent) = bytes
                    .iter()
                    .fold((0, 0), |(r, s), (more_r, more_s)| (r + more_r, s + more_s));
                counters.insert(format!("c.net:{name}"), received + sent);
                // V-677: each way on its own too.
                counters.insert(format!("c.rx:{name}"), received);
                counters.insert(format!("c.tx:{name}"), sent);
            }
        }
        for (kind, _) in PRESSURES {
            if let Some(waited) = waited(&group.join(format!("{kind}.pressure"))) {
                counters.insert(format!("c.psi.{kind}:{name}"), waited);
            }
        }
    }
    values
}

/// So many processes are kept each minute.
const TOP: usize = 5;

/// Name of a program → processor time in hundredths of a second, and memory in
/// bytes.
type Programs = BTreeMap<String, (u64, u64)>;

/// What every program uses. Only the name the kernel holds, never the
/// arguments.
pub fn programs(root: &Path) -> Programs {
    let mut found = Programs::new();
    for entry in fs::read_dir(root.join("proc"))
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
    {
        if !entry
            .file_name()
            .to_string_lossy()
            .bytes()
            .all(|b| b.is_ascii_digit())
        {
            continue;
        }
        let stat = text(&entry.path().join("stat"));
        // `12 (a name) S 1 …`: the name may hold spaces and brackets.
        let Some((head, rest)) = stat.rsplit_once(')') else {
            continue;
        };
        let Some((_, name)) = head.split_once('(') else {
            continue;
        };
        let fields: Vec<&str> = rest.split_whitespace().collect();
        let ticks = |at: usize| {
            fields
                .get(at)
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0)
        };
        let memory = text(&entry.path().join("status"))
            .lines()
            .find_map(|l| l.strip_prefix("VmRSS:"))
            .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
            .unwrap_or(0);
        // A number at the end says which of the same worker it is.
        let name = name.split('/').next().unwrap_or(name).to_owned();
        let of = found.entry(name).or_default();
        of.0 += ticks(11) + ticks(12);
        of.1 += memory * 1024;
    }
    found
}

/// A service or session of the host under `dir` with its cgroup, containers
/// left out: a slice is looked into, everything else counts as a whole.
fn units_in(dir: &Path, found: &mut Vec<(String, std::path::PathBuf)>) {
    for entry in fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
    {
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        // The containers of both cgroup drivers of Docker.
        let container = name.starts_with("docker-") && name.strip_suffix(".scope").is_some();
        if name == "docker" || container {
            continue;
        }
        if name.strip_suffix(".slice").is_some() && name != "user.slice" {
            units_in(&entry.path(), found);
            continue;
        }
        found.push((unit_name(&name), entry.path()));
    }
}

/// The name of a unit as the page shows it: without its kind, and units that
/// are started anew each time under one name.
fn unit_name(unit: &str) -> String {
    let name = unit
        .strip_suffix(".service")
        .or_else(|| unit.strip_suffix(".scope"))
        .unwrap_or(unit);
    match name {
        "init" => return "systemd".to_owned(),
        "user.slice" => return "user sessions".to_owned(),
        _ if name.starts_with("run-") => return "systemd-run".to_owned(),
        _ => {}
    }
    // A job of the schedule runs under its name, the time and the process:
    // every run would be a new service otherwise.
    let name = match name.strip_prefix("axiom-job-") {
        Some(_) => name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '-'),
        None => name.trim_end_matches(|c: char| c.is_ascii_digit()),
    };
    name.trim_end_matches(['-', '@'])
        .chars()
        .filter(|c| !matches!(c, ',' | ';' | '='))
        .collect()
}

/// The processor time and memory of every service of the host (V-524), from
/// its cgroup: nothing is missed that started and ended within it. Counters
/// (`u.cpu:`) go to `counters`, the memory of now is returned.
pub(super) fn units(root: &Path, counters: &mut BTreeMap<String, u64>) -> Vec<(String, f64)> {
    let mut found = Vec::new();
    units_in(&root.join("sys/fs/cgroup"), &mut found);
    let mut memory: BTreeMap<String, u64> = BTreeMap::new();
    for (name, group) in found {
        let field = |file: &str, key: &str| {
            text(&group.join(file))
                .lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix(' '))
                .and_then(|v| v.trim().parse::<u64>().ok())
        };
        if let Some(used) = field("cpu.stat", "usage_usec") {
            *counters.entry(format!("u.cpu:{name}")).or_default() += used;
        }
        if let Ok(used) = text(&group.join("memory.current")).trim().parse::<u64>() {
            let idle = field("memory.stat", "inactive_file").unwrap_or(0);
            *memory.entry(format!("u.mem:{name}")).or_default() += used.saturating_sub(idle);
        }
    }
    memory.into_iter().map(|(k, v)| (k, real(v))).collect()
}

/// So little is not worth a line: percent of one core, and bytes of memory.
pub(super) const UNIT_LEAST: (f64, f64) = (0.05, 10_485_760.0);

/// The largest of the programs of this minute.
fn top(mut list: Vec<(String, f64)>) -> impl Iterator<Item = (String, f64)> {
    list.sort_by(|a, b| b.1.total_cmp(&a.1));
    list.into_iter().take(TOP).filter(|(_, v)| *v > 0.0)
}

/// Processor and memory per project, for the map and the lists.
fn projects(values: &[(String, f64)], found: &Found) -> Vec<(String, f64)> {
    let mut sums: BTreeMap<String, f64> = BTreeMap::new();
    for (key, value) in values {
        for (of, to) in [("c.cpu:", "cpu"), ("c.mem:", "mem")] {
            if let Some(stack) = key.strip_prefix(of).and_then(|n| found.stack_of(n)) {
                *sums.entry(format!("{to}:{stack}")).or_default() += value;
            }
        }
    }
    sums.into_iter().collect()
}

/// The volumes of the server and where they are mounted.
fn mounts(env: &Env<'_>) -> Vec<(&'static str, String)> {
    let root = env.paths.root();
    let shown = |path: &Path| format!("/{}", path.strip_prefix(root).unwrap_or(path).display());
    let mut mounts = vec![
        ("system", "/".to_owned()),
        ("backup", shown(&env.paths.backup_mount())),
    ];
    if let Some(data) = env.paths.data_mount() {
        mounts.push(("data", shown(&data)));
    }
    mounts
}

/// Bytes received, sent, read and written since the start of the server
/// (V-520, V-519), by the name of the curve they belong to.
pub(super) fn since_boot(env: &Env<'_>) -> BTreeMap<String, u64> {
    let root = env.paths.root();
    let mut all = counters(root);
    all.extend(disks(root));
    volume_values(root, &mounts(env), &mut all);
    all.retain(|key, _| {
        ["net.", "disk.", "vol."]
            .iter()
            .any(|kind| key.starts_with(kind))
    });
    all
}

/// Takes one measurement.
///
/// # Errors
/// The database cannot be written.
pub fn record(env: &Env<'_>, store: &Store, found: &Found) -> Result<()> {
    // An extra run between two minutes (V-536) measures nothing: rates over a
    // few seconds would stand beside those of whole minutes.
    let last = store
        .get("counters")
        .and_then(|t| serde_json::from_str::<(i64, serde::de::IgnoredAny)>(&t).ok());
    if last.is_some_and(|(at, _)| (0..30).contains(&(env.now - at))) {
        return Ok(());
    }
    let root = env.paths.root();
    let mut new = counters(root);
    new.extend(disks(root));
    super::count::add(env, &mut new);
    let mut values = memory(root);
    values.extend(temperatures(root));
    values.extend(volume_values(root, &mounts(env), &mut new));
    let running = found
        .details
        .iter()
        .filter(|(_, d)| d.pid > 0)
        .map(|(n, d)| (n.as_str(), d.pid, d.host_network));
    values.extend(containers(root, running, &mut new, &mut Groups::new()));
    // `p.` is every program, `u.` the services of the host.
    let all = programs(root);
    let memory_of = all
        .iter()
        .map(|(n, (_, m))| (format!("p.mem:{n}"), real(*m)));
    values.extend(top(memory_of.collect()));
    for (name, (ticks, _)) in &all {
        new.insert(format!("proc.{name}"), *ticks);
    }
    values.extend(
        units(root, &mut new)
            .into_iter()
            .filter(|(_, v)| *v >= UNIT_LEAST.1),
    );
    // One-shot units count by what their runs used (V-665).
    super::used::counters(env.paths, &mut new);
    if let Some((time, old)) = store
        .get("counters")
        .and_then(|t| serde_json::from_str::<(i64, BTreeMap<String, u64>)>(&t).ok())
        && let Ok(seconds) = u32::try_from(env.now - time)
        && (1..=900).contains(&seconds)
    {
        values.extend(rates(&old, &new, f64::from(seconds)));
        // Percent of one core; a program whose processes ended counts less
        // than before and is left out.
        let busy = new.iter().filter_map(|(k, v)| {
            let name = k.strip_prefix("proc.")?;
            let ran = v.checked_sub(*old.get(k)?)?;
            Some((format!("p.cpu:{name}"), real(ran) / f64::from(seconds)))
        });
        values.extend(top(busy.collect()));
    }
    store.put(
        "counters",
        &serde_json::to_string(&(env.now, &new)).unwrap_or_default(),
    )?;
    values.extend(projects(&values, found));
    super::count::tally(env, store, &values)?;
    if let Some((at, _)) = last {
        bridge(env, store, at, &values)?;
    }
    store.measure(env.now, &values)
}

/// V-724: a run that came late, or too soon after the one before to measure,
/// leaves a minute without a value. What is measured now covers that time, so
/// one such minute gets it; a longer gap stays one. Both are logged.
fn bridge(env: &Env<'_>, store: &Store, last: i64, values: &[(String, f64)]) -> Result<()> {
    let passed = env.now - last;
    let missed = env.now.div_euclid(60) - last.div_euclid(60) - 1;
    // After longer nothing is known: the server was off.
    if missed < 1 || passed > 900 {
        return Ok(());
    }
    env.logger.info(&format!(
        "resources: {missed} minute(s) without a measurement: {passed} s since the one before{}",
        if missed == 1 {
            ", filled from this one"
        } else {
            ", the gap stays"
        }
    ));
    if missed == 1 {
        store.measure(env.now - 60, values)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Incident 2026-12-31: holes of one to two minutes in the curves that
    /// only have minute values, while the server ran: a run that came late
    /// left a minute out.
    #[test]
    fn a_job_of_the_schedule_is_called_by_its_name() {
        assert_eq!(
            unit_name("axiom-job-storage-scrub-1798779600-4711.service"),
            "axiom-job-storage-scrub"
        );
        assert_eq!(unit_name("axiom-tick.service"), "axiom-tick");
    }

    #[test]
    fn one_minute_without_a_measurement_is_filled_from_the_next() {
        let bench = crate::testing::Bench::new();
        let store = Store::open(&bench.dir.path().join("web.db")).unwrap();
        let settings = crate::web::Settings::default();
        let zone = jiff::tz::TimeZone::UTC;
        let values = [("temp.cpu".to_owned(), 41.0)];
        let minutes = |last: i64, now: i64| {
            let env = Env {
                paths: &bench.paths,
                runner: bench.runner.as_ref(),
                logger: &bench.logger,
                history: Some(&bench.history),
                settings: &settings,
                hostname: "",
                now,
                zone: &zone,
                fetch: &|_, _| Ok(()),
            };
            bridge(&env, &store, last, &values).unwrap();
            let count = |sql| store.db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
            count("SELECT COUNT(*) FROM sample")
        };
        // 12:00:59 and 12:01:01 are neighbours: nothing is missing.
        assert_eq!(minutes(59, 61), 0);
        // Two minutes without a value stay a gap, and so does a long pause.
        assert_eq!(minutes(58, 182), 0);
        assert_eq!(minutes(0, 4000), 0);
        // The minute from 60 to 119 got none: it gets this measurement.
        assert_eq!(minutes(58, 123), 1);
    }

    /// Incident 2026-12-31: the one-minute view of the network to the outside
    /// stayed at 0 during a video, because the feed reads in a network of its
    /// own.
    #[test]
    fn the_network_is_read_from_the_first_process() {
        let bench = crate::testing::Bench::new();
        let line = |name: &str, received: u64, sent: u64| {
            format!("  {name}: {received} 1 0 0 0 0 0 0 {sent} 1 0 0 0 0 0 0\n")
        };
        bench.write("proc/net/dev", &line("lo", 7, 7));
        bench.write(
            "proc/1/net/dev",
            &(line("lo", 7, 7) + &line("enp1s0", 4000, 9000) + &line("br-ab", 5, 5)),
        );
        bench.write("proc/1/root/sys/class/net/enp1s0/device/x", "");
        let found = counters(bench.paths.root());
        assert_eq!((found["net.in"], found["net.out"]), (4000, 9000));
    }

    #[test]
    fn a_mirror_counts_both_disks_and_a_mapping_is_found_by_its_name() {
        let bench = crate::testing::Bench::new();
        bench.write(
            "proc/mounts",
            "/dev/sda2 / ext4 rw 0 0\n/dev/mapper/disk-a /mnt/data btrfs rw 0 0\n",
        );
        bench.write("sys/block/dm-0/dm/name", "disk-a\n");
        for disk in ["dm-0", "dm-1"] {
            bench.write(&format!("sys/fs/btrfs/0a1b/devices/{disk}/x"), "");
        }
        let line = |name: &str, read: u64, written: u64| {
            format!("8 0 {name} 0 0 {read} 0 0 0 {written} 0 0 0 0\n")
        };
        bench.write(
            "proc/diskstats",
            &[
                line("sda2", 2, 4),
                line("dm-0", 10, 20),
                line("dm-1", 1, 30),
            ]
            .concat(),
        );
        let mut counters = BTreeMap::new();
        let values = volume_values(
            bench.paths.root(),
            &[("system", "/".to_owned()), ("data", "/mnt/data".to_owned())],
            &mut counters,
        );
        assert_eq!(counters["vol.read.system"], 1024);
        assert_eq!(counters["vol.read.data"], 11 * 512);
        assert_eq!(counters["vol.write.data"], 50 * 512);
        assert!(values.iter().any(|(k, _)| k == "use.system"));
    }

    #[test]
    fn two_readings_give_percent_and_rates_and_a_restart_gives_nothing() {
        let old = BTreeMap::from([
            ("cpu.all".to_owned(), 1000),
            ("cpu.idle".to_owned(), 800),
            ("cpu.wait".to_owned(), 10),
            ("net.in".to_owned(), 5000),
            ("vd.data.sda.busy".to_owned(), 100),
            ("vd.data.sda.done".to_owned(), 10),
            ("vd.data.sda.ms".to_owned(), 50),
            ("vd.data.sda.queue".to_owned(), 900),
            ("psi.io".to_owned(), 0),
            ("c.psi.cpu:app".to_owned(), 0),
            ("c.psi.io:app".to_owned(), 0),
        ]);
        let new = BTreeMap::from([
            ("cpu.all".to_owned(), 2000),
            ("cpu.idle".to_owned(), 1550),
            ("cpu.wait".to_owned(), 30),
            ("net.in".to_owned(), 11_000),
            ("vd.data.sda.busy".to_owned(), 30_100),
            ("vd.data.sda.done".to_owned(), 110),
            ("vd.data.sda.ms".to_owned(), 450),
            ("vd.data.sda.queue".to_owned(), 120_900),
            ("psi.io".to_owned(), 6_000_000),
            ("c.psi.cpu:app".to_owned(), 600_000),
            ("c.psi.io:app".to_owned(), 1_200_000),
        ]);
        let shown = |v: Vec<(String, f64)>| {
            v.into_iter()
                .map(|(k, v)| format!("{k}={v:.1}"))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            shown(rates(&old, &new, 60.0)),
            [
                "cpu=25.0",
                "iowait=2.0",
                "net.in=100.0",
                "psi.io=10.0",
                "c.psi:app=2.0",
                "vol.await.data=4.0",
                "vol.busy.data=50.0",
                "vol.queue.data=2.0",
                "vol.time.data=0.7"
            ]
        );
        assert!(rates(&new, &old, 60.0).is_empty());
    }

    #[test]
    fn programs_are_summed_by_name_and_never_show_arguments() {
        let dir = tempfile::tempdir().unwrap();
        for (pid, name, ticks, kib) in [
            (1, "nginx", 5, 100),
            (2, "nginx", 7, 200),
            (3, "a b)", 1, 0),
        ] {
            let proc_ = dir.path().join(format!("proc/{pid}"));
            fs::create_dir_all(&proc_).unwrap();
            fs::write(
                proc_.join("stat"),
                format!("{pid} ({name}) S 1 1 1 0 -1 0 0 0 0 0 {ticks} 1 0 0"),
            )
            .unwrap();
            fs::write(
                proc_.join("status"),
                format!("Name:\t{name}\nVmRSS:\t{kib} kB\n"),
            )
            .unwrap();
        }
        let found = programs(dir.path());
        assert_eq!(found["nginx"], (14, 307_200));
        assert_eq!(found["a b)"], (2, 0));
    }

    #[test]
    fn services_of_the_host_are_counted_from_their_cgroups_without_containers() {
        let bench = crate::testing::Bench::new();
        let put = |group: &str, used: u64| {
            let dir = format!("sys/fs/cgroup/{group}");
            bench.write(&format!("{dir}/cpu.stat"), &format!("usage_usec {used}\n"));
            bench.write(&format!("{dir}/memory.current"), "3000\n");
            bench.write(&format!("{dir}/memory.stat"), "inactive_file 1000\n");
        };
        put("init.scope", 5);
        put("system.slice/containerd.service", 10);
        put("system.slice/docker-ab.scope", 99);
        put("system.slice/system-getty.slice/getty@tty1.service", 2);
        put("system.slice/axiom-cockpit-job-1798000000.service", 3);
        put("user.slice", 7);
        let mut counters = BTreeMap::new();
        let memory = units(bench.paths.root(), &mut counters);
        assert_eq!(
            counters.keys().collect::<Vec<_>>(),
            [
                "u.cpu:axiom-cockpit-job",
                "u.cpu:containerd",
                "u.cpu:getty@tty",
                "u.cpu:systemd",
                "u.cpu:user sessions",
            ]
        );
        assert_eq!(memory.len(), 5);
        // A service that began between two readings counts from zero.
        let old = BTreeMap::from([("u.cpu:containerd".to_owned(), 0)]);
        let new = BTreeMap::from([("u.cpu:monitor".to_owned(), 600_000)]);
        assert_eq!(rates(&old, &new, 60.0), [("u.cpu:monitor".to_owned(), 1.0)]);
    }
}
