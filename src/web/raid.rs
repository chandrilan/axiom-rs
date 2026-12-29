//! The mirrors for the map and the page "Storage": every Btrfs with more than
//! one device, each with its member disks.

use super::{Env, store::Store};
use crate::btrfs::{self, Device, FileSystem};
use crate::exec::Command;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::time::Duration;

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
    let unmirrored = unmirrored(env, &fs.uuid);
    let rejoin = env.paths.state_dir().join("btrfs-rejoin");
    let pending =
        crate::kv::value(&rejoin, &format!("{}.check", fs.uuid)).is_some_and(|v| v == "yes");
    let (doing, progress) = activity(env, fs);
    let scrub = btrfs_says(env, &["scrub", "status", &fs.mount]).and_then(|t| scrub(env, &t));
    let (mirrored, single) = amounts(env, &fs.uuid);
    let free: Vec<(String, u64)> = btrfs_says(env, &btrfs::device_usage_args(&fs.mount))
        .map(|t| btrfs::Usage::parse(&t).disks)
        .unwrap_or_default()
        .into_iter()
        .map(|d| (d.name, d.unallocated))
        .collect();
    json!({
        "mirrored": mirrored, "single": single, "free": free,
        "unmirrored": unmirrored, "pending": pending, "progress": progress, "scrub": scrub,
        "id": volume(env, &fs.mounts), "name": fs.mount, "active": true,
        "level": (!profiles.is_empty()).then(|| format!("btrfs {}", profiles.join(" + "))),
        "members": names, "state": state, "work": null, "doing": doing, "disks": disks,
    })
}

/// What runs on a file system besides a scrub, and how much of it is done.
fn activity(env: &Env<'_>, fs: &FileSystem) -> (Option<String>, Option<f64>) {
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
    let progress = match doing.as_deref() {
        Some("balance") => {
            btrfs_says(env, &["balance", "status", &fs.mount]).and_then(|t| balance_done(&t))
        }
        Some("device replace") => btrfs_says(env, &["replace", "status", "-1", &fs.mount])
            .and_then(|t| percent_before(&t, "% done")),
        _ => None,
    };
    (doing, progress)
}

/// Whether anything has no second copy. Metadata and the system chunks too:
/// one `single` chunk is enough to lose the file system with a disk.
fn unmirrored(env: &Env<'_>, uuid: &str) -> bool {
    ["data", "metadata", "system"].iter().any(|kind| {
        btrfs::profiles(env.paths, uuid, kind)
            .iter()
            .any(|p| !btrfs::mirrored(p))
    })
}

/// Bytes of data, metadata and system chunks in use that have a second copy
/// on another disk, and those that have none (V-432).
fn amounts(env: &Env<'_>, uuid: &str) -> (u64, u64) {
    let dir = env
        .paths
        .root()
        .join("sys/fs/btrfs")
        .join(uuid)
        .join("allocation");
    let (mut mirrored, mut single) = (0, 0);
    for kind in ["data", "metadata", "system"] {
        for profile in btrfs::profiles(env.paths, uuid, kind) {
            let used = number(&dir.join(kind).join(&profile).join("used_bytes")).unwrap_or(0);
            if btrfs::mirrored(&profile) {
                mirrored += used;
            } else {
                single += used;
            }
        }
    }
    (mirrored, single)
}

/// What `btrfs` prints; `balance status` ends with 1 while a balance runs.
fn btrfs_says(env: &Env<'_>, args: &[&str]) -> Option<String> {
    let command = Command::new("btrfs", args, Duration::from_mins(1));
    let out = env.runner.run(&command).ok()?;
    out.code().filter(|code| *code <= 1).map(|_| out.stdout)
}

/// The number right before `mark`, such as `12.3` in `12.3% done`.
fn percent_before(text: &str, mark: &str) -> Option<f64> {
    let before = &text[..text.find(mark)?];
    let number = before
        .rsplit(|c: char| !(c.is_ascii_digit() || c == '.'))
        .next()?;
    number.parse().ok()
}

/// How much of a balance is done: `btrfs` says what is left.
fn balance_done(text: &str) -> Option<f64> {
    percent_before(text, "% left").map(|left| 100.0 - left)
}

/// `btrfs scrub status`: the running or the last scrub of a file system,
/// also one started by hand. Nothing if there never was one.
fn scrub(env: &Env<'_>, text: &str) -> Option<Value> {
    let field = |name: &str| {
        text.lines()
            .find_map(|line| line.trim().strip_prefix(name)?.strip_prefix(':'))
            .map(str::trim)
    };
    let state = field("Status")?;
    let started = field("Scrub started")
        .or_else(|| field("Scrub resumed"))
        .and_then(|t| jiff::civil::DateTime::strptime("%a %b %e %H:%M:%S %Y", t).ok())
        .and_then(|t| env.zone.to_ambiguous_zoned_datetime(t).compatible().ok())
        .map(|t| t.timestamp().as_second());
    let errors = field("Error summary").filter(|e| *e != "no errors found");
    let number = |name: &str| field(name).and_then(|v| v.parse::<u64>().ok());
    Some(json!({
        "state": state, "at": started, "left": field("Time left"),
        "percent": field("Bytes scrubbed").and_then(|v| percent_before(v, "%")),
        "errors": errors, "corrected": number("Corrected"),
        "uncorrectable": number("Uncorrectable"),
    }))
}

/// Keeps when a Btrfs mirror last had a member missing: the page is made
/// every few minutes, so also a dropout that is over by now is seen.
pub fn dropouts(env: &Env<'_>, store: &Store, mirrors: &mut Value) {
    for mirror in mirrors.as_array_mut().into_iter().flatten() {
        if !mirror["level"]
            .as_str()
            .is_some_and(|l| l.starts_with("btrfs"))
        {
            continue;
        }
        let key = format!("dropout:{}", mirror["name"].as_str().unwrap_or_default());
        let missing: Vec<&str> = mirror["disks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|d| d["gone"] == true)
            .filter_map(|d| d["name"].as_str())
            .collect();
        if !missing.is_empty() {
            // Not kept, it is only not shown later.
            let _ = store.put(&key, &json!([env.now, missing.join(", ")]).to_string());
        }
        mirror["dropout"] = store
            .get(&key)
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
    }
}

/// Every mounted Btrfs with its members, asked once per build (V-624).
pub type Found = Vec<(FileSystem, Vec<Device>)>;

#[must_use]
pub fn found(env: &Env<'_>) -> Found {
    btrfs::file_systems(env.runner, None)
        .unwrap_or_default()
        .into_iter()
        .map(|fs| {
            let devices = btrfs::members(env.runner, &fs.mount).unwrap_or_default();
            (fs, devices)
        })
        .collect()
}

/// Every mirror.
#[must_use]
pub fn read(env: &Env<'_>, found: &Found) -> Value {
    let mut list = Vec::new();
    for (fs, devices) in found {
        if devices.len() > 1 {
            list.push(mirror(env, fs, devices));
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

/// What lies below a member as `btrfs` names it.
struct Below {
    bytes: Option<u64>,
    /// The disk, as the page names it (`sda`).
    disk: Option<String>,
    model: Option<String>,
}

/// Behind a mapping (`dm-multipath`) the member has another name in `/sys`
/// than the one `btrfs` says.
fn below(env: &Env<'_>, dir: &Path, name: &str) -> Below {
    let kernel = kernel(env, name);
    let kernel = kernel.as_deref();
    Below {
        bytes: kernel
            .and_then(|k| number(&dir.join("devices").join(k).join("size")))
            .map(|sectors| sectors * 512),
        disk: kernel.and_then(|k| physical(env, k).into_iter().next()),
        model: kernel.and_then(|k| model(env, k)),
    }
}

/// What tells one disk from the other: model and serial number as printed on
/// it, and the USB port it hangs on (as the kernel messages name it).
fn label(env: &Env<'_>, disk: &str) -> (Option<String>, Option<String>, Option<String>) {
    let dir = env.paths.disk_by_id_dir();
    let mut names: Vec<(usize, String)> = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let order = ["ata-", "nvme-", "usb-"]
                .iter()
                .position(|p| name.starts_with(p))?;
            let target = fs::read_link(e.path()).ok()?;
            (target.file_name()? == disk).then_some((order, name))
        })
        .collect();
    names.sort();
    let (model, serial) = names.first().map_or((None, None), |(_, name)| {
        let name = name.split_once('-').map_or(name.as_str(), |(_, rest)| rest);
        // A USB name ends with the unit, "-0:0".
        let name = name.rsplit_once('-').map_or(
            name,
            |(rest, end)| {
                if end.contains(':') { rest } else { name }
            },
        );
        match name.rsplit_once('_') {
            Some((model, serial)) => (Some(model.replace('_', " ")), Some(serial.to_owned())),
            None => (Some(name.replace('_', " ")), None),
        }
    });
    let port = fs::canonicalize(env.paths.root().join("sys/class/block").join(disk))
        .ok()
        .and_then(|real| {
            real.iter()
                .filter_map(|part| part.to_str())
                .rfind(|part| {
                    part.split_once('-').is_some_and(|(bus, at)| {
                        !bus.is_empty()
                            && bus.chars().all(|c| c.is_ascii_digit())
                            && !at.is_empty()
                            && at.chars().all(|c| c.is_ascii_digit() || c == '.')
                    })
                })
                .map(str::to_owned)
        });
    (model, serial, port)
}

/// A missing disk says nothing about itself any more: what was last seen in
/// its place is remembered.
pub fn recall(store: &Store, pools: &mut Value) {
    for pool in pools.as_array_mut().into_iter().flatten() {
        for disk in pool["disks"].as_array_mut().into_iter().flatten() {
            let key = format!("member:{}", disk["of"].as_str().unwrap_or_default());
            if disk["serial"].is_string() && disk["gone"] != true {
                let seen = json!([disk["label"], disk["serial"], disk["port"]]).to_string();
                if store.get(&key).as_deref() != Some(seen.as_str()) {
                    // Not kept, a missing disk is only not named.
                    let _ = store.put(&key, &seen);
                }
            } else if let Some(seen) = store
                .get(&key)
                .and_then(|t| serde_json::from_str::<[Value; 3]>(&t).ok())
            {
                let [label, serial, port] = seen;
                disk["last"] = json!({"label": label, "serial": serial, "port": port});
            }
        }
    }
}

/// Every mounted Btrfs, also one with a single disk, for "Storage" (V-425).
#[must_use]
pub fn pools(env: &Env<'_>, store: &Store, found: &Found) -> Value {
    let mut list = Vec::new();
    for (fs, devices) in found {
        if devices.is_empty() {
            continue;
        }
        let dir = env.paths.root().join("sys/fs/btrfs").join(&fs.uuid);
        let gone = btrfs::gone(env.paths, &fs.uuid, devices);
        let (size, used) = raw(&dir);
        let disks: Vec<Value> = devices
            .iter()
            .map(|d| {
                let name = d.path.as_deref().and_then(|p| p.rsplit('/').next());
                let name = name.map_or_else(|| format!("devid {}", d.id), str::to_owned);
                let [read, write, checksum] = errors(&dir, d.id);
                let below = below(env, &dir, &name);
                let (maker, serial, port) = below
                    .disk
                    .as_deref()
                    .map_or((None, None, None), |disk| label(env, disk));
                json!({"of": format!("{}/{}", fs.uuid, d.id), "label": maker, "serial": serial, "port": port,"name": name, "size": below.bytes, "dev": below.disk, "model": below.model,
                    "gone": gone.contains(&d.id), "read": read, "write": write, "checksum": checksum})
            })
            .collect();
        let profiles = btrfs::profiles(env.paths, &fs.uuid, "data");
        let level = (!profiles.is_empty()).then(|| profiles.join(" + "));
        let scrub = btrfs_says(env, &["scrub", "status", &fs.mount]).and_then(|t| scrub(env, &t));
        // A single disk is not expected to be a mirror.
        let unmirrored = devices.len() > 1 && unmirrored(env, &fs.uuid);
        let (doing, progress) = activity(env, fs);
        list.push(
            json!({"name": fs.mount, "id": volume(env, &fs.mounts), "level": level,
            "unmirrored": unmirrored, "doing": doing, "progress": progress, "scrub": scrub, "size": size, "used": used, "disks": disks}),
        );
    }
    let mut list = Value::Array(list);
    recall(store, &mut list);
    list
}

/// The disks behind a device of the kernel: through mappings and arrays, and
/// of a partition its disk.
fn physical(env: &Env<'_>, kernel: &str) -> Vec<String> {
    let dir = env.paths.root().join("sys/class/block").join(kernel);
    let below: Vec<String> = fs::read_dir(dir.join("slaves"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    if !below.is_empty() {
        return below.iter().flat_map(|k| physical(env, k)).collect();
    }
    let disk = dir.join("partition").exists().then(|| {
        let real = fs::canonicalize(&dir).ok()?;
        real.parent()?.file_name()?.to_str().map(str::to_owned)
    });
    vec![disk.flatten().unwrap_or_else(|| kernel.to_owned())]
}

/// The size of its case as the disk says it ("2.5", "3.5"), asked once and
/// then remembered; empty when the disk does not say.
fn form(env: &Env<'_>, store: &Store, name: &str, disk: &str) -> String {
    let key = format!("form:{name}");
    if let Some(known) = store.get(&key) {
        return known;
    }
    let device = format!("/dev/{disk}");
    for extra in [&[][..], &["-d", "sat"][..]] {
        let mut args = vec!["-j", "-i"];
        args.extend_from_slice(extra);
        args.push(&device);
        let call = Command::new("smartctl", &args, Duration::from_secs(30));
        let Ok(out) = env.runner.run(&call) else {
            break;
        };
        let Ok(said) = serde_json::from_str::<Value>(&out.stdout) else {
            continue;
        };
        if said.get("model_name").is_none() {
            continue;
        }
        let inches = said["form_factor"]["name"]
            .as_str()
            .and_then(|n| n.strip_suffix(" inches"))
            .unwrap_or_default()
            .to_owned();
        // Not kept, it is only asked again.
        let _ = store.put(&key, &inches);
        return inches;
    }
    String::new()
}

/// What every physical disk is for (V-448), by the name SMART knows it by:
/// `{role, n, of, size, dev, usb, inches}`.
#[must_use]
pub fn roles(env: &Env<'_>, store: &Store, found_btrfs: &Found) -> Value {
    let root = env.paths.root();
    let shown = |path: &Path| format!("/{}", path.strip_prefix(root).unwrap_or(path).display());
    let mut mounts = vec![("system", "/".to_owned())];
    mounts.extend(env.paths.data_mount().map(|m| ("data", shown(&m))));
    mounts.push(("backup", shown(&env.paths.backup_mount())));
    let table = fs::read_to_string(root.join("proc/self/mountinfo")).unwrap_or_default();
    let mut found = serde_json::Map::new();
    for (role, mount) in mounts {
        // A Btrfs has no device of its own in the table of mounts.
        let btrfs = found_btrfs.iter().find(|(f, _)| f.mounts.contains(&mount));
        let kernels: Vec<String> = if let Some((_, devices)) = btrfs {
            devices
                .iter()
                .filter_map(|d| d.path.as_deref()?.rsplit('/').next())
                .filter_map(|name| kernel(env, name))
                .collect()
        } else {
            table
                .lines()
                .rev()
                .find_map(|line| {
                    let fields: Vec<&str> = line.split(' ').collect();
                    (*fields.get(4)? == mount).then(|| fields[2].to_owned())
                })
                .and_then(|number| fs::canonicalize(root.join("sys/dev/block").join(number)).ok())
                .and_then(|p| p.file_name()?.to_str().map(str::to_owned))
                .into_iter()
                .collect()
        };
        let mut disks: Vec<String> = kernels.iter().flat_map(|k| physical(env, k)).collect();
        disks.sort();
        disks.dedup();
        for (i, disk) in disks.iter().enumerate() {
            let Some(name) = crate::health::model_from_by_id(&env.paths.disk_by_id_dir(), disk)
            else {
                continue;
            };
            let size = number(&root.join("sys/class/block").join(disk).join("size"));
            // A disk with the system and data on it keeps its first role.
            if found.contains_key(&name) {
                continue;
            }
            // Behind which bus it hangs shows in its path below /sys.
            let usb = fs::canonicalize(root.join("sys/class/block").join(disk)).is_ok_and(|p| {
                p.components()
                    .any(|c| c.as_os_str().to_string_lossy().starts_with("usb"))
            });
            let inches = form(env, store, &name, disk);
            found.insert(
                name,
                json!({"role": role, "n": i + 1, "of": disks.len(), "size": size.map(|s| s * 512), "dev": disk, "usb": usb, "inches": inches}),
            );
        }
    }
    Value::Object(found)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn what_is_mirrored_and_what_is_free_is_counted() {
        let b = Bench::new();
        let settings = super::super::Settings::default();
        let zone = jiff::tz::TimeZone::UTC;
        let env = Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            history: Some(&b.history),
            settings: &settings,
            hostname: "",
            now: 1_798_000_200,
            zone: &zone,
            fetch: &|_, _| Ok(()),
        };
        for (path, used) in [
            ("data/raid1", 400),
            ("data/single", 600),
            ("metadata/raid1", 5),
            ("metadata/dup", 7),
        ] {
            b.write(
                &format!("sys/fs/btrfs/0a1b/allocation/{path}/used_bytes"),
                &format!("{used}\n"),
            );
        }
        assert_eq!(amounts(&env, "0a1b"), (405, 607));
    }

    #[test]
    fn the_scrub_the_balance_and_a_dropout_are_told() {
        let b = Bench::new();
        let settings = super::super::Settings::default();
        let zone = jiff::tz::TimeZone::UTC;
        let env = Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            history: Some(&b.history),
            settings: &settings,
            hostname: "",
            now: 1_798_000_200,
            zone: &zone,
            fetch: &|_, _| Ok(()),
        };
        let running = "UUID:             0a1b\nScrub started:    Tue Dec  1 06:00:00 2026\nStatus:           running\nDuration:         0:10:00\nTime left:        1:20:00\nTotal to scrub:   1.81TiB\nBytes scrubbed:   200.00GiB  (10.79%)\nRate:             300MiB/s\nError summary:    no errors found\n";
        assert_eq!(
            scrub(&env, running).unwrap(),
            json!({"state": "running", "at": 1_796_104_800, "left": "1:20:00", "percent": 10.79,
                "errors": null, "corrected": null, "uncorrectable": null})
        );
        let bad = "Scrub started:    Tue Dec  1 06:00:00 2026\nStatus:           finished\nError summary:    csum=3\n  Corrected:      2\n  Uncorrectable:  1\n  Unverified:     0\n";
        let bad = scrub(&env, bad).unwrap();
        assert_eq!(
            (&bad["errors"], &bad["corrected"], &bad["uncorrectable"]),
            (&json!("csum=3"), &json!(2), &json!(1))
        );
        // As a real mirror answers that was never scrubbed.
        let never = "UUID:             0a1b\n\tno stats available\nTotal to scrub:   1.48TiB\nRate:             0.00B/s\nError summary:    no errors found\n";
        assert_eq!(scrub(&env, never), None);
        let balance = "Balance on '/mnt/data' is running\n3 out of about 10 chunks balanced (4 considered),  70% left\n";
        assert_eq!(balance_done(balance), Some(30.0));
        assert_eq!(
            percent_before("12.3% done, 0 write errs, 0 uncorr. read errs", "% done"),
            Some(12.3)
        );
        let store = Store::open(&b.dir.path().join("web.db")).unwrap();
        let mirror = |gone: bool| json!([{"name": "/mnt/data", "level": "btrfs raid1", "disks": [{"name": "sdb", "gone": gone}]}]);
        let mut list = mirror(true);
        dropouts(&env, &store, &mut list);
        let mut list = mirror(false);
        dropouts(&env, &store, &mut list);
        assert_eq!(list[0]["dropout"], json!([1_798_000_200, "sdb"]));
    }

    #[test]
    fn a_disk_is_named_by_what_it_is_for() {
        let b = crate::testing::Bench::new();
        // The system on a partition of one disk, found behind its number.
        b.write("sys/devices/sda/sda2/partition", "2\n");
        b.write("sys/devices/sda/size", "1000\n");
        for (link, to) in [
            ("sys/dev/block/8:2", "sys/devices/sda/sda2"),
            ("sys/class/block/sda2", "sys/devices/sda/sda2"),
            ("sys/class/block/sda", "sys/devices/sda"),
        ] {
            let link = b.dir.path().join(link);
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(b.dir.path().join(to), link).unwrap();
        }
        fs::create_dir_all(b.dir.path().join("dev/disk/by-id")).unwrap();
        std::os::unix::fs::symlink(
            "../../sda",
            b.dir.path().join("dev/disk/by-id/ata-SSD_128_X1Y2Z3W4"),
        )
        .unwrap();
        b.write(
            "proc/self/mountinfo",
            "22 1 8:2 / / rw - ext4 /dev/sda2 rw\n",
        );
        let settings = super::super::Settings::default();
        let zone = jiff::tz::TimeZone::UTC;
        let env = Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            history: None,
            settings: &settings,
            hostname: "",
            now: 0,
            zone: &zone,
            fetch: &|_, _| Ok(()),
        };
        b.route(
            "smartctl -j -i /dev/sda",
            r#"{"model_name": "SSD 128", "form_factor": {"name": "2.5 inches"}}"#,
        );
        let store = Store::open(&b.dir.path().join("web.db")).unwrap();
        let expected = json!({"SSD_128-Z3W4": {"role": "system", "n": 1, "of": 1, "size": 512_000, "dev": "sda", "usb": false, "inches": "2.5"}});
        assert_eq!(roles(&env, &store, &found(&env)), expected);
        // Asked once: the second time from what was kept.
        let asked = b.runner.calls().len();
        assert_eq!(roles(&env, &store, &found(&env)), expected);
        assert!(
            !b.runner.calls()[asked..]
                .iter()
                .any(|c| c.display().starts_with("smartctl"))
        );
    }

    #[test]
    fn a_mapped_member_is_measured_and_found_below_its_mapping() {
        let b = crate::testing::Bench::new();
        b.write("sys/block/dm-0/dm/name", "EXAMPLE_DISK_1\n");
        b.write("sys/class/block/dm-0/slaves/sdb/dev", "8:16\n");
        b.write("sys/class/block/sdb/size", "100\n");
        b.write("sys/fs/btrfs/0a1b/devices/dm-0/size", "100\n");
        let settings = super::super::Settings::default();
        let zone = jiff::tz::TimeZone::UTC;
        let env = Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            history: None,
            settings: &settings,
            hostname: "",
            now: 0,
            zone: &zone,
            fetch: &|_, _| Ok(()),
        };
        let dir = b.paths.root().join("sys/fs/btrfs/0a1b");
        let found = below(&env, &dir, "EXAMPLE_DISK_1");
        assert_eq!(
            (found.bytes, found.disk.as_deref()),
            (Some(51_200), Some("sdb"))
        );
    }

    #[test]
    fn a_missing_disk_is_named_by_what_was_last_in_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("web.db")).unwrap();
        let pool = |disk: Value| json!([{"disks": [disk]}]);
        recall(
            &store,
            &mut pool(
                json!({"of": "u/1", "label": "WDC X", "serial": "AB12", "port": "2-3.4", "gone": false}),
            ),
        );
        let mut now = pool(json!({"of": "u/1", "serial": null, "gone": true}));
        recall(&store, &mut now);
        assert_eq!(
            now[0]["disks"][0]["last"],
            json!({"label": "WDC X", "serial": "AB12", "port": "2-3.4"})
        );
    }
}
