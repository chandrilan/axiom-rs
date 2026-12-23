//! One measurement per minute: processor, memory, network, disks and
//! temperatures from `/proc` and `/sys`, and the containers per project.
//! What cannot be read is left out.

use super::store::Store;
use super::{Env, stacks::Found};
use crate::error::Result;
use crate::exec::Command;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

fn text(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

#[allow(clippy::cast_precision_loss)] // counters shown with three digits
fn real(number: u64) -> f64 {
    number as f64
}

/// The counters that only grow; two readings give a rate.
fn counters(root: &Path) -> BTreeMap<String, u64> {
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
    for line in text(&root.join("proc/net/dev")).lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        // Bridges and the ends of containers count everything twice.
        if !root
            .join("sys/class/net")
            .join(name.trim())
            .join("device")
            .exists()
        {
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
    for line in text(&root.join("proc/diskstats")).lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if let Some(name) = fields.get(2)
            && root.join("sys/block").join(name).join("device").exists()
            && let Some(busy) = fields.get(12).and_then(|v| v.parse().ok())
        {
            found.insert(format!("busy.{name}"), busy);
        }
    }
    found
}

/// Percent and rates from two readings `seconds` apart.
fn rates(
    old: &BTreeMap<String, u64>,
    new: &BTreeMap<String, u64>,
    seconds: f64,
) -> Vec<(String, f64)> {
    // A counter that is smaller now started again (boot).
    let step = |key: &str| Some(real(new.get(key)?.checked_sub(*old.get(key)?)?));
    let mut found = Vec::new();
    if let (Some(all), Some(idle), Some(wait)) =
        (step("cpu.all"), step("cpu.idle"), step("cpu.wait"))
        && all > 0.0
    {
        found.push(("cpu".to_owned(), (all - idle) / all * 100.0));
        found.push(("iowait".to_owned(), wait / all * 100.0));
    }
    for key in ["net.in", "net.out"] {
        if let Some(bytes) = step(key) {
            found.push((key.to_owned(), bytes / seconds));
        }
    }
    let busiest = new
        .keys()
        .filter(|k| k.starts_with("busy."))
        .filter_map(|k| step(k))
        .fold(None, |most: Option<f64>, ms| {
            Some(most.map_or(ms, |m| m.max(ms)))
        });
    if let Some(ms) = busiest {
        found.push(("disk.busy".to_owned(), (ms / 10.0 / seconds).min(100.0)));
    }
    found
}

fn memory(root: &Path) -> Vec<(String, f64)> {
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

/// The hottest processor and disk sensor.
fn temperatures(root: &Path) -> Vec<(String, f64)> {
    let mut hottest: BTreeMap<&str, f64> = BTreeMap::new();
    for chip in fs::read_dir(root.join("sys/class/hwmon"))
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
    {
        let kind = match text(&chip.path().join("name")).trim() {
            "coretemp" | "k10temp" | "zenpower" | "cpu_thermal" => "temp.cpu",
            "drivetemp" | "nvme" => "temp.disk",
            _ => continue,
        };
        // Sensor 1 is the whole package or disk.
        if let Ok(milli) = text(&chip.path().join("temp1_input")).trim().parse::<f64>() {
            let value = hottest.entry(kind).or_insert(f64::MIN);
            *value = value.max(milli / 1000.0);
        }
    }
    hottest
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect()
}

/// `45.2MiB` in bytes.
fn bytes(text: &str) -> Option<f64> {
    const UNITS: [(&str, f64); 9] = [
        ("KiB", 1024.0),
        ("MiB", 1_048_576.0),
        ("GiB", 1_073_741_824.0),
        ("TiB", 1_099_511_627_776.0),
        ("kB", 1.0e3),
        ("MB", 1.0e6),
        ("GB", 1.0e9),
        ("TB", 1.0e12),
        ("B", 1.0),
    ];
    let text = text.trim();
    let (number, factor) = UNITS
        .iter()
        .find_map(|(unit, factor)| Some((text.strip_suffix(unit)?, factor)))?;
    Some(number.trim().parse::<f64>().ok()? * factor)
}

/// Processor and memory per project from `docker stats`.
fn containers(stats: &str, found: &Found) -> Vec<(String, f64)> {
    let mut sums: BTreeMap<String, f64> = BTreeMap::new();
    for line in stats.lines() {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let field = |key: &str| value.get(key).and_then(Value::as_str).unwrap_or("");
        let Some(stack) = found.stack_of(field("Name")) else {
            continue;
        };
        if let Ok(cpu) = field("CPUPerc").trim_end_matches('%').parse::<f64>() {
            *sums.entry(format!("cpu:{stack}")).or_default() += cpu;
        }
        if let Some(used) = field("MemUsage").split('/').next().and_then(bytes) {
            *sums.entry(format!("mem:{stack}")).or_default() += used;
        }
    }
    sums.into_iter().collect()
}

/// Takes one measurement.
///
/// # Errors
/// The database cannot be written.
pub fn record(env: &Env<'_>, store: &Store, found: &Found) -> Result<()> {
    let root = env.paths.root();
    let new = counters(root);
    let mut values = memory(root);
    values.extend(temperatures(root));
    if let Some((time, old)) = store
        .get("counters")
        .and_then(|t| serde_json::from_str::<(i64, BTreeMap<String, u64>)>(&t).ok())
        && let Ok(seconds) = u32::try_from(env.now - time)
        && (1..=900).contains(&seconds)
    {
        values.extend(rates(&old, &new, f64::from(seconds)));
    }
    store.put(
        "counters",
        &serde_json::to_string(&(env.now, &new)).unwrap_or_default(),
    )?;
    if !found.stacks.is_empty() {
        let command = Command::new(
            "docker",
            &["stats", "--no-stream", "--format", "json"],
            Duration::from_secs(30),
        );
        if let Ok(out) = env.runner.run(&command)
            && out.success()
        {
            values.extend(containers(&out.stdout, found));
        }
    }
    store.measure(env.now, &values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_readings_give_percent_and_rates_and_a_restart_gives_nothing() {
        let old = BTreeMap::from([
            ("cpu.all".to_owned(), 1000),
            ("cpu.idle".to_owned(), 800),
            ("cpu.wait".to_owned(), 10),
            ("net.in".to_owned(), 5000),
            ("busy.sda".to_owned(), 100),
        ]);
        let new = BTreeMap::from([
            ("cpu.all".to_owned(), 2000),
            ("cpu.idle".to_owned(), 1550),
            ("cpu.wait".to_owned(), 30),
            ("net.in".to_owned(), 11_000),
            ("busy.sda".to_owned(), 30_100),
        ]);
        let shown = |v: Vec<(String, f64)>| {
            v.into_iter()
                .map(|(k, v)| format!("{k}={v:.1}"))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            shown(rates(&old, &new, 60.0)),
            ["cpu=25.0", "iowait=2.0", "net.in=100.0", "disk.busy=50.0"]
        );
        assert!(rates(&new, &old, 60.0).is_empty());
    }

    #[test]
    fn sizes_of_docker_are_bytes() {
        assert_eq!(
            bytes(" 1.5MiB ").map(|b| format!("{b:.0}")),
            Some("1572864".to_owned())
        );
        assert_eq!(
            bytes("900B").map(|b| format!("{b:.0}")),
            Some("900".to_owned())
        );
        assert_eq!(bytes("--"), None);
    }
}
