//! The mirrors for the map and the page "Storage": the arrays of mdadm and
//! every Btrfs with more than one device, each with its member disks.

use super::{Env, load};
use crate::btrfs::{self, Device, FileSystem};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

/// The name of the kernel for a member (`sdb`, `dm-0`), as `/proc/diskstats`
/// lists it.
fn kernel(env: &Env<'_>, name: &str) -> Option<String> {
    let block = env.paths.root().join("sys/block");
    let mapping = fs::read_dir(&block)
        .into_iter()
        .flatten()
        .flatten()
        .find(|e| fs::read_to_string(e.path().join("dm/name")).is_ok_and(|n| n.trim() == name));
    mapping.map_or_else(
        || Some(name.to_owned()),
        |e| e.file_name().into_string().ok(),
    )
}

/// The model of a disk, also of the one behind a mapping or a partition.
fn model(env: &Env<'_>, kernel: &str) -> Option<String> {
    let dir = env.paths.root().join("sys/class/block").join(kernel);
    let below = fs::read_dir(dir.join("slaves"))
        .ok()
        .and_then(|mut all| all.next()?.ok())
        .map(|e| e.path());
    let disk = below.unwrap_or(dir);
    let read = |dir: &Path| fs::read_to_string(dir.join("device/model")).ok();
    // A partition lies in the folder of its disk.
    let text = read(&disk).or_else(|| read(fs::canonicalize(&disk).ok()?.parent()?))?;
    Some(text.trim().to_owned()).filter(|t| !t.is_empty())
}

fn member(env: &Env<'_>, name: &str, errors: Option<u64>, gone: bool) -> Value {
    let kernel = kernel(env, name);
    let model = kernel.as_deref().and_then(|k| model(env, k));
    json!({"name": name, "kernel": kernel, "model": model, "errors": errors, "gone": gone})
}

/// Which disk of the map a mirror is.
fn volume(env: &Env<'_>, mounts: &[String]) -> Option<&'static str> {
    let root = env.paths.root();
    let shown = |path: &Path| format!("/{}", path.strip_prefix(root).unwrap_or(path).display());
    let has = |mount: &str| mounts.iter().any(|m| m == mount);
    if env.paths.data_mount().is_some_and(|m| has(&shown(&m))) {
        Some("data")
    } else if has(&shown(&env.paths.backup_mount())) {
        Some("backup")
    } else {
        has("/").then_some("system")
    }
}

/// Where the arrays of mdadm are mounted.
fn mounted(env: &Env<'_>, array: &str) -> Vec<String> {
    let root = env.paths.root();
    let Ok(node) = fs::read_to_string(root.join("sys/block").join(array).join("dev")) else {
        return Vec::new();
    };
    fs::read_to_string(root.join("proc/self/mountinfo"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split(' ').collect();
            (*fields.get(2)? == node.trim()).then(|| (*fields.get(4).unwrap_or(&"")).to_owned())
        })
        .collect()
}

fn mirror(env: &Env<'_>, fs: &FileSystem, devices: &[Device]) -> Value {
    let gone = btrfs::gone(env.paths, &fs.uuid, devices);
    let disks: Vec<Value> = devices
        .iter()
        .map(|d| {
            let name = d.path.as_deref().and_then(|p| p.rsplit('/').next());
            let name = name.map_or_else(|| format!("devid {}", d.id), str::to_owned);
            member(env, &name, Some(d.errors), gone.contains(&d.id))
        })
        .collect();
    let names: Vec<Value> = disks.iter().map(|d| d["name"].clone()).collect();
    let state: String = devices
        .iter()
        .map(|d| if gone.contains(&d.id) { '_' } else { 'U' })
        .collect();
    let profiles = btrfs::profiles(env.paths, &fs.uuid, "data");
    // A balance or the replacement of a disk, as the kernel names it.
    let doing = fs::read_to_string(
        env.paths
            .root()
            .join("sys/fs/btrfs")
            .join(&fs.uuid)
            .join("exclusive_operation"),
    )
    .ok()
    .map(|t| t.trim().to_owned())
    .filter(|t| !t.is_empty() && t != "none");
    json!({
        "id": volume(env, &fs.mounts), "name": fs.mount, "active": true,
        "level": (!profiles.is_empty()).then(|| format!("btrfs {}", profiles.join(" + "))),
        "members": names, "state": state, "work": null, "doing": doing, "disks": disks,
    })
}

/// Every mirror, those of mdadm first.
#[must_use]
pub fn read(env: &Env<'_>) -> Value {
    let mut list = match load::raid(env) {
        Value::Array(list) => list,
        _ => Vec::new(),
    };
    for array in &mut list {
        let name = array["name"].as_str().unwrap_or_default().to_owned();
        let state = array["state"].as_str().unwrap_or_default().to_owned();
        let disks: Vec<Value> = array["members"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|m| member(env, m, None, false))
            .collect();
        array["id"] = json!(volume(env, &mounted(env, &name)));
        // mdadm does not say which one is missing.
        array["short"] = json!(state.matches('_').count());
        array["disks"] = json!(disks);
    }
    let systems = btrfs::file_systems(env.runner, None).unwrap_or_default();
    for fs in &systems {
        let devices = btrfs::members(env.runner, &fs.mount).unwrap_or_default();
        if devices.len() > 1 {
            list.push(mirror(env, fs, &devices));
        }
    }
    Value::Array(list)
}

fn number(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// What the members of a Btrfs hold together and how much of it is taken, on
/// the disks (a mirror counts twice).
fn raw(dir: &Path) -> (Option<u64>, Option<u64>) {
    let size = fs::read_dir(dir.join("devices"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| number(&e.path().join("size")))
        .reduce(|a, b| a + b)
        .map(|sectors| sectors * 512);
    let used = ["data", "metadata", "system"]
        .iter()
        .filter_map(|kind| number(&dir.join("allocation").join(kind).join("disk_used")))
        .reduce(|a, b| a + b);
    (size, used)
}

/// Read, write and checksum errors of one member.
fn errors(dir: &Path, devid: u64) -> [Option<u64>; 3] {
    let text =
        fs::read_to_string(dir.join(format!("devinfo/{devid}/error_stats"))).unwrap_or_default();
    ["read_errs", "write_errs", "corruption_errs"].map(|name| {
        text.lines().find_map(|line| {
            let (key, value) = line.split_once(' ')?;
            (key == name).then(|| value.trim().parse().ok())?
        })
    })
}

/// Every mounted Btrfs, also one with a single disk, for "Storage" (V-425).
#[must_use]
pub fn pools(env: &Env<'_>) -> Value {
    let mut list = Vec::new();
    for fs in btrfs::file_systems(env.runner, None).unwrap_or_default() {
        let devices = btrfs::members(env.runner, &fs.mount).unwrap_or_default();
        if devices.is_empty() {
            continue;
        }
        let dir = env.paths.root().join("sys/fs/btrfs").join(&fs.uuid);
        let gone = btrfs::gone(env.paths, &fs.uuid, &devices);
        let (size, used) = raw(&dir);
        let disks: Vec<Value> = devices
            .iter()
            .map(|d| {
                let name = d.path.as_deref().and_then(|p| p.rsplit('/').next());
                let name = name.map_or_else(|| format!("devid {}", d.id), str::to_owned);
                let [read, write, checksum] = errors(&dir, d.id);
                json!({"name": name, "gone": gone.contains(&d.id), "read": read, "write": write, "checksum": checksum})
            })
            .collect();
        list.push(json!({"name": fs.mount, "size": size, "used": used, "disks": disks}));
    }
    Value::Array(list)
}

/// The names of the kernel of every member, for the live values.
#[must_use]
pub fn members(mirrors: &Value) -> Vec<String> {
    let mut found: Vec<String> = mirrors
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["disks"].as_array())
        .flatten()
        .filter_map(|d| d["kernel"].as_str().map(str::to_owned))
        .collect();
    found.sort();
    found.dedup();
    found
}
