//! What AXIOM knows about Btrfs (V-378): which file systems there are, their
//! devices, profiles and error counters. Found by itself; `BTRFS_MOUNTS` in
//! `config.toml` names them instead, or `off`.
//!
//! Btrfs keeps running on one device of a mirror and the kernel reports nothing by
//! itself, so a device that drops out is only seen here.

use crate::exec::{Command, Runner};
use crate::paths::Paths;
use std::path::{Path, PathBuf};
use std::time::Duration;

const LIMIT: Duration = Duration::from_mins(1);

/// One mounted Btrfs file system, however often its subvolumes are mounted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileSystem {
    pub uuid: String,
    /// The shortest of its mount points.
    pub mount: String,
    /// All of them, the shortest first.
    pub mounts: Vec<String>,
}

/// One member of a file system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: u64,
    /// `/dev/…`; `None` while the kernel has no device for it.
    pub path: Option<String>,
    /// The sum of its error counters.
    pub errors: u64,
    /// Writes that did not reach it: what it holds there is old.
    pub lost_writes: u64,
}

fn answer(runner: &dyn Runner, program: &str, args: &[&str]) -> Option<(i32, String)> {
    let out = runner.run(&Command::new(program, args, LIMIT)).ok()?;
    out.code().map(|code| (code, out.stdout))
}

/// The arguments that list every mounted Btrfs.
pub const FINDMNT: [&str; 6] = ["-J", "-l", "-t", "btrfs", "-o", "TARGET,UUID"];

/// The mounted Btrfs file systems; with `chosen` only those mounted there.
///
/// # Errors
/// A text with the reason: `findmnt` did not answer, or a chosen mount point
/// holds no Btrfs.
pub fn file_systems(runner: &dyn Runner, chosen: Option<&str>) -> Result<Vec<FileSystem>, String> {
    let chosen: Vec<&str> = match chosen.map(str::trim) {
        Some("off") => return Ok(Vec::new()),
        Some(list) => list.split([',', ' ']).filter(|m| !m.is_empty()).collect(),
        None => Vec::new(),
    };
    let failed = || "findmnt did not answer".to_owned();
    let (code, text) = answer(runner, "findmnt", &FINDMNT).ok_or_else(failed)?;
    // Status 1 without output: there is none.
    if code == 1 && text.trim().is_empty() {
        return match chosen.first() {
            Some(mount) => Err(format!("{mount} holds no mounted Btrfs")),
            None => Ok(Vec::new()),
        };
    }
    if code != 0 {
        return Err(failed());
    }
    let root: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("findmnt printed no JSON: {e}"))?;
    let list = root
        .get("filesystems")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "findmnt printed no list".to_owned())?;
    let mut found: Vec<(String, String)> = list
        .iter()
        .filter_map(|entry| {
            let field = |name: &str| entry.get(name)?.as_str().map(str::to_owned);
            Some((field("target")?, field("uuid")?))
        })
        .collect();
    found.sort_by_key(|(target, _)| (target.len(), target.clone()));
    let mut out: Vec<FileSystem> = Vec::new();
    for (target, uuid) in &found {
        let wanted = chosen.is_empty() || chosen.contains(&target.as_str());
        if wanted && !out.iter().any(|f| &f.uuid == uuid) {
            let mounts = found.iter().filter(|(_, u)| u == uuid);
            out.push(FileSystem {
                uuid: uuid.clone(),
                mount: target.clone(),
                mounts: mounts.map(|(t, _)| t.clone()).collect(),
            });
        }
    }
    match chosen
        .iter()
        .find(|m| !found.iter().any(|(target, _)| target == **m))
    {
        Some(mount) => Err(format!("{mount} holds no mounted Btrfs")),
        None => Ok(out),
    }
}

fn sys(paths: &Paths, uuid: &str) -> PathBuf {
    paths.root().join("sys/fs/btrfs").join(uuid)
}

/// The profiles in use for `data`, `metadata` or `system`, such as `raid1` or `single`:
/// the directories the kernel makes for them.
#[must_use]
pub fn profiles(paths: &Paths, uuid: &str, kind: &str) -> Vec<String> {
    let dir = sys(paths, uuid).join("allocation").join(kind);
    let mut found: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| name == "single" || name == "dup" || name.starts_with("raid"))
        .collect();
    found.sort();
    found
}

/// A profile that keeps a second copy on another device.
#[must_use]
pub fn mirrored(profile: &str) -> bool {
    matches!(
        profile,
        "raid1" | "raid1c3" | "raid1c4" | "raid10" | "raid5" | "raid6"
    )
}

/// A Btrfs on one device that keeps its metadata only once (V-473).
#[must_use]
pub fn metadata_warnings(runner: &dyn Runner, paths: &Paths, chosen: Option<&str>) -> Vec<String> {
    // What cannot be read is the monitor's to report.
    file_systems(runner, chosen)
        .unwrap_or_default()
        .iter()
        .filter(|fs| members(runner, &fs.mount).is_ok_and(|d| d.len() == 1))
        .filter(|fs| profiles(paths, &fs.uuid, "metadata").iter().any(|p| p == "single"))
        .map(|fs| {
            format!(
                "The Btrfs at {0} keeps its metadata only once: one bad block there can cost the whole file system. \"sudo btrfs balance start -mconvert=dup {0}\" keeps it twice.",
                fs.mount
            )
        })
        .collect()
}

/// The disks `smartd.conf` names without `-d removable`: `smartd` exits when
/// one of them is missing at its start.
fn smartd_required(conf: &str) -> Vec<String> {
    let mut default = false;
    let mut found = Vec::new();
    for line in conf.replace("\\\n", " ").lines() {
        let line = line.split('#').next().unwrap_or_default();
        let words: Vec<&str> = line.split_whitespace().collect();
        let removable = words.windows(2).any(|w| w == ["-d", "removable"]);
        match words.first() {
            Some(&"DEFAULT") => default = removable,
            // It takes only what is there, and reads no further.
            Some(&"DEVICESCAN") => break,
            Some(device) if !removable && !default => found.push((*device).to_owned()),
            _ => {}
        }
    }
    found
}

/// The kernel name behind a device file, its links followed.
fn kernel_name(paths: &Paths, device: &str) -> Option<String> {
    let file = paths.root().join(device.strip_prefix('/')?);
    let real = std::fs::canonicalize(file).ok()?;
    Some(real.file_name()?.to_str()?.to_owned())
}

/// A disk of a mirror for which `smartd` needs `-d removable` (V-496): else one
/// missing disk at boot leaves every disk unwatched.
#[must_use]
pub fn smartd_warnings(runner: &dyn Runner, paths: &Paths, chosen: Option<&str>) -> Vec<String> {
    let conf = std::fs::read_to_string(paths.root().join("etc/smartd.conf")).unwrap_or_default();
    let listed = smartd_required(&conf);
    if listed.is_empty() {
        return Vec::new();
    }
    let mut disks = Vec::new();
    for fs in file_systems(runner, chosen).unwrap_or_default() {
        if !["data", "metadata"]
            .iter()
            .any(|kind| profiles(paths, &fs.uuid, kind).iter().any(|p| mirrored(p)))
        {
            continue;
        }
        for device in members(runner, &fs.mount).unwrap_or_default() {
            let Some(name) = device.path.as_deref().and_then(|p| kernel_name(paths, p)) else {
                continue;
            };
            // Below a `dm-multipath` mapping is the disk `smartd` watches.
            let below = paths.root().join("sys/class/block").join(&name);
            disks.extend(
                std::fs::read_dir(below.join("slaves"))
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned()),
            );
            disks.push(name);
        }
    }
    listed
        .iter()
        .filter(|line| kernel_name(paths, line).is_some_and(|name| disks.contains(&name)))
        .map(|line| {
            format!("/etc/smartd.conf lists {line}, a disk of a Btrfs mirror, without \"-d removable\": if it is missing when smartd starts, smartd exits and watches no disk at all. Add \"-d removable\" to its line, then \"sudo systemctl restart smartmontools\".")
        })
        .collect()
}

/// The arguments of `btrfs device stats` with JSON output.
#[must_use]
pub fn device_stats_args(mount: &str) -> [&str; 5] {
    ["--format", "json", "device", "stats", mount]
}

/// The error counters of every device in `btrfs --format json device stats`.
const DEVICE_COUNTERS: [&str; 5] = [
    "write_io_errs",
    "read_io_errs",
    "flush_io_errs",
    "corruption_errs",
    "generation_errs",
];

/// The devices in `btrfs --format json device stats`.
///
/// # Errors
/// A text with the reason, if the output is not the JSON of version 1.
pub fn devices(text: &str) -> Result<Vec<Device>, String> {
    let root: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("not JSON: {error}"))?;
    if root.pointer("/__header/version").and_then(|v| v.as_str()) != Some("1") {
        return Err("unsupported btrfs JSON format version".to_owned());
    }
    let list = root
        .get("device-stats")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "no device-stats list".to_owned())?;
    list.iter()
        .map(|device| {
            let number = |name: &str| {
                device
                    .get(name)
                    .and_then(serde_json::Value::as_u64)
                    .ok_or_else(|| format!("a device lacks {name}"))
            };
            let mut errors = 0;
            for counter in DEVICE_COUNTERS {
                errors += number(counter)?;
            }
            let path = device
                .get("device")
                .and_then(serde_json::Value::as_str)
                // A device that is not there is named `devid:2`.
                .filter(|p| p.starts_with('/'))
                .map(str::to_owned);
            Ok(Device {
                id: number("devid")?,
                path,
                errors,
                lost_writes: number("write_io_errs")? + number("flush_io_errs")?,
            })
        })
        .collect()
}

/// The sum of all error counters of `btrfs --format json device stats`.
///
/// # Errors
/// As [`devices`].
pub fn device_errors(text: &str) -> Result<u64, String> {
    Ok(devices(text)?.iter().map(|d| d.errors).sum())
}

/// The members of one file system, as the kernel sees them now.
///
/// # Errors
/// `btrfs` did not answer or printed something unknown.
pub fn members(runner: &dyn Runner, mount: &str) -> Result<Vec<Device>, String> {
    match answer(runner, "btrfs", &device_stats_args(mount)) {
        Some((0, text)) => devices(&text),
        _ => Err("btrfs device stats failed".to_owned()),
    }
}

/// The ids of the members the kernel calls missing, or does not write to: one
/// that shows up after a `degraded` mount loses the first flag and is still
/// not used until the file system is mounted anew.
#[must_use]
pub fn missing(paths: &Paths, uuid: &str) -> Vec<u64> {
    let dir = sys(paths, uuid).join("devinfo");
    let mut found: Vec<u64> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let flag = |name: &str, value: &str| {
                std::fs::read_to_string(e.path().join(name)).is_ok_and(|t| t.trim() == value)
            };
            flag("missing", "1") || flag("writeable", "0")
        })
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .collect();
    found.sort_unstable();
    found
}

/// The space of one disk, from `btrfs device usage -b`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Room {
    /// The device without its folder.
    pub name: String,
    pub size: u64,
    /// What no chunk has taken.
    pub unallocated: u64,
}

/// The arguments of `btrfs device usage` in bytes.
#[must_use]
pub fn device_usage_args(mount: &str) -> [&str; 4] {
    ["device", "usage", "-b", mount]
}

/// How the chunks of a file system are laid out over its disks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub disks: Vec<Room>,
    /// Data is kept on two disks: a new chunk needs room on two.
    pub mirrored: bool,
}

/// Room a disk should keep for new chunks; a tenth of a small one (V-456).
const ROOM: u64 = 10 << 30;
/// Below this a disk takes no new chunk any more (V-467).
const CHUNK: u64 = 1 << 30;

impl Usage {
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut usage = Self::default();
        let (mut name, mut size) = (None, 0);
        for line in text.lines() {
            if let Some((path, _)) = line.split_once(", ID:") {
                name = path.rsplit('/').next().map(str::to_owned);
                size = 0;
                continue;
            }
            let Some((key, value)) = line.trim().split_once(':') else {
                continue;
            };
            let number = value.trim().parse::<u64>();
            if let Some(profile) = key.strip_prefix("Data,") {
                usage.mirrored |= mirrored(&profile.to_ascii_lowercase());
            } else if key == "Device size" {
                size = number.unwrap_or(0);
            } else if key == "Unallocated"
                && let Ok(unallocated) = number
                && let Some(name) = name.take()
            {
                usage.disks.push(Room {
                    name,
                    size,
                    unallocated,
                });
            }
        }
        usage
    }

    /// Btrfs can soon make no new chunk and reports "no space" although `df`
    /// shows free space.
    #[must_use]
    pub fn tight(&self) -> bool {
        self.lacks(ROOM)
    }

    /// Btrfs can make no new chunk at all (V-467).
    #[must_use]
    pub fn exhausted(&self) -> bool {
        self.lacks(CHUNK)
    }

    /// Fewer disks than a new chunk needs have `room` left, or a tenth of
    /// their size on a small one.
    fn lacks(&self, room: u64) -> bool {
        let needed = if self.mirrored { 2 } else { 1 };
        let roomy = self
            .disks
            .iter()
            .filter(|d| d.unallocated >= room.min(d.size / 10))
            .count();
        !self.disks.is_empty() && roomy < needed
    }

    /// `sda 1.2 GiB, sdb 0 B`
    #[must_use]
    pub fn unallocated_text(&self) -> String {
        self.disks
            .iter()
            .map(|d| format!("{} {}", d.name, crate::pi::iec(d.unallocated)))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// The `dm-multipath` mappings (V-395): the name below `/dev/mapper`, and
/// whether a disk is behind it now.
#[must_use]
pub fn mappings(paths: &Paths) -> Vec<(String, bool)> {
    let block = paths.root().join("sys/block");
    let mut found: Vec<(String, bool)> = std::fs::read_dir(block)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let dir = entry.path();
            let text = |name: &str| std::fs::read_to_string(dir.join("dm").join(name)).ok();
            if !text("uuid")?.starts_with("mpath-") {
                return None;
            }
            let filled = std::fs::read_dir(dir.join("slaves"))
                .is_ok_and(|mut slaves| slaves.next().is_some());
            Some((text("name")?.trim().to_owned(), filled))
        })
        .collect();
    found.sort();
    found
}

/// Whether the member is a `dm-multipath` mapping, and if so whether a disk
/// is behind it. Its device file stays when the disk is gone.
#[must_use]
pub fn mapping(paths: &Paths, device: &Device) -> Option<bool> {
    let name = device.path.as_deref()?.strip_prefix("/dev/mapper/")?;
    let mut all = mappings(paths).into_iter();
    all.find(|(n, _)| n == name).map(|(_, filled)| filled)
}

/// The directory of a block device in `/sys`, also of a partition.
fn class(paths: &Paths, device: &str) -> Option<PathBuf> {
    let name = device.strip_prefix("/dev/")?;
    Some(paths.root().join("sys/class/block").join(name))
}

/// Members that are USB disks used directly although `/etc/multipath.conf`
/// is there: a dropout then costs an unmount again (V-395).
#[must_use]
pub fn raw_members(paths: &Paths, devices: &[Device]) -> Vec<String> {
    if devices.len() < 2 || !paths.root().join("etc/multipath.conf").exists() {
        return Vec::new();
    }
    devices
        .iter()
        .filter_map(|d| d.path.clone())
        .filter(|path| {
            class(paths, path)
                .and_then(|dir| std::fs::canonicalize(dir).ok())
                .is_some_and(|dir| dir.to_string_lossy().contains("/usb"))
        })
        .collect()
}

/// Members that are gone although the file system still counts on them: the
/// kernel calls them missing, their device file disappeared, or no disk is
/// behind their mapping.
#[must_use]
pub fn gone(paths: &Paths, uuid: &str, devices: &[Device]) -> Vec<u64> {
    let mut out = missing(paths, uuid);
    for device in devices {
        let there = device.path.as_ref().is_some_and(|path| {
            paths
                .root()
                .join(Path::new(path).strip_prefix("/").unwrap_or(Path::new(path)))
                .exists()
        });
        let there = there && mapping(paths, device) != Some(false);
        if !there && !out.contains(&device.id) {
            out.push(device.id);
        }
    }
    out.sort_unstable();
    out
}

/// Block devices that carry this file system and are not among the members
/// that work: a disk that came back under a new name, which Btrfs does not take back
/// while it is mounted. A disk below a mapping is not one of them.
#[must_use]
pub fn returned(runner: &dyn Runner, paths: &Paths, uuid: &str, devices: &[Device]) -> Vec<String> {
    let gone = gone(paths, uuid, devices);
    let works = |path: &str| {
        devices
            .iter()
            .any(|d| d.path.as_deref() == Some(path) && !gone.contains(&d.id))
    };
    // blkid lists a mapping from its cache although no disk is behind it.
    let empty: Vec<String> = mappings(paths)
        .into_iter()
        .filter(|(_, filled)| !filled)
        .map(|(name, _)| format!("/dev/mapper/{name}"))
        .collect();
    let tag = format!("UUID={uuid}");
    let Some((0, text)) = answer(runner, "blkid", &["-t", &tag, "-o", "device"]) else {
        return Vec::new();
    };
    text.lines()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .filter(|path| !works(path) && !empty.iter().any(|e| e == path))
        .filter(|path| {
            class(paths, path)
                .and_then(|dir| std::fs::read_dir(dir.join("holders")).ok())
                .is_none_or(|mut holders| holders.next().is_none())
        })
        .map(str::to_owned)
        .collect()
}

/// The system disk in the layout the snapshots and the backup know:
/// `/` is the subvolume `@` of a Btrfs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    pub uuid: String,
    /// `/dev/…` the system is mounted from.
    pub device: String,
    /// `/home` is the subvolume `@home`.
    pub home: bool,
}

/// `None` for every other layout, and when `findmnt` does not answer.
#[must_use]
pub fn root_layout(runner: &dyn Runner) -> Option<Root> {
    let root = btrfs_mount(runner, "/")?;
    if root.subvolume != "/@" {
        return None;
    }
    let home = btrfs_mount(runner, "/home")
        .is_some_and(|home| home.uuid == root.uuid && home.subvolume == "/@home");
    Some(Root {
        uuid: root.uuid,
        device: root.device,
        home,
    })
}

/// A Btrfs mounted at `target`.
struct BtrfsMount {
    uuid: String,
    subvolume: String,
    device: String,
}

fn btrfs_mount(runner: &dyn Runner, target: &str) -> Option<BtrfsMount> {
    let args = ["-J", "-o", "FSTYPE,UUID,FSROOT,SOURCE", "-M", target];
    let (code, text) = answer(runner, "findmnt", &args)?;
    let found: serde_json::Value = serde_json::from_str(&text).ok()?;
    let entry = found.pointer("/filesystems/0")?;
    let field = |name: &str| entry.get(name)?.as_str().map(str::to_owned);
    if code != 0 || field("fstype")? != "btrfs" {
        return None;
    }
    // `/dev/sda2[/@]`
    let source = field("source")?;
    Some(BtrfsMount {
        uuid: field("uuid")?,
        subvolume: field("fsroot")?,
        device: source.split('[').next().unwrap_or_default().to_owned(),
    })
}

/// V-454: a system on Btrfs whose subvolumes have other names than the ones
/// `root_layout` knows loses the snapshot functions without a word.
#[must_use]
pub fn root_name_warnings(runner: &dyn Runner) -> Vec<String> {
    const PAGE: &str = "\"Names of the subvolumes\" in docs/installation.md";
    let Some(root) = btrfs_mount(runner, "/") else {
        return Vec::new();
    };
    let name = |subvolume: &str| match subvolume.trim_start_matches('/') {
        "" => "the top level".to_owned(),
        other => format!("the subvolume {other}"),
    };
    let mut warnings = Vec::new();
    if root.subvolume != "/@" {
        warnings.push(format!(
            "/ is on Btrfs as {}, not as @: own snapshots, the system in the backup, the second copy of the system and \"restore system\" are left out. Move it to @, change subvol= in /etc/fstab, run update-grub and grub-install, restart ({PAGE}).",
            name(&root.subvolume)
        ));
    }
    if let Some(home) = btrfs_mount(runner, "/home")
        && home.uuid == root.uuid
        && home.subvolume != "/@home"
    {
        warnings.push(format!(
            "/home is on the Btrfs of the system as {}, not as @home: the snapshots and the backup of the system leave it out ({PAGE}).",
            name(&home.subvolume)
        ));
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn one_disk_with_its_metadata_once_is_warned_about() {
        let bench = Bench::new();
        bench.route(
            "findmnt -J -l -t btrfs -o TARGET,UUID",
            r#"{"filesystems":[{"target":"/","uuid":"a"}]}"#,
        );
        let device = |id: u32| {
            format!(
                r#"{{"device":"/dev/sda{id}","devid":{id},"write_io_errs":0,"read_io_errs":0,"flush_io_errs":0,"corruption_errs":0,"generation_errs":0}}"#
            )
        };
        let stats = |devices: &str| {
            bench.route(
                "btrfs --format json device stats /",
                &format!(r#"{{"__header":{{"version":"1"}},"device-stats":[{devices}]}}"#),
            );
        };
        let warnings = || metadata_warnings(bench.runner.as_ref(), &bench.paths, None);
        bench.write("sys/fs/btrfs/a/allocation/metadata/single/total_bytes", "1");
        stats(&device(1));
        assert!(warnings()[0].contains("-mconvert=dup /"));
        // Two disks are the check of the mirror's.
        stats(&format!("{},{}", device(1), device(2)));
        assert!(warnings().is_empty());
    }

    #[test]
    fn a_mirror_disk_smartd_insists_on_is_warned_about() {
        let bench = Bench::new();
        bench.route(
            "findmnt -J -l -t btrfs -o TARGET,UUID",
            r#"{"filesystems":[{"target":"/srv","uuid":"a"}]}"#,
        );
        let device = |name: &str, id: u32| {
            format!(
                r#"{{"device":"/dev/{name}","devid":{id},"write_io_errs":0,"read_io_errs":0,"flush_io_errs":0,"corruption_errs":0,"generation_errs":0}}"#
            )
        };
        bench.route(
            "btrfs --format json device stats /srv",
            &format!(
                r#"{{"__header":{{"version":"1"}},"device-stats":[{},{}]}}"#,
                device("dm-0", 1),
                device("sdc", 2)
            ),
        );
        bench.write("sys/fs/btrfs/a/allocation/data/raid1/total_bytes", "1");
        for file in ["dev/dm-0", "dev/sdb", "dev/sdc", "dev/sdd"] {
            bench.write(file, "");
        }
        bench.write("sys/class/block/dm-0/slaves/sdb", "");
        let warnings = |conf: &str| {
            bench.write("etc/smartd.conf", conf);
            smartd_warnings(bench.runner.as_ref(), &bench.paths, None)
        };
        // The disk below a mapping and a disk used directly; another disk not.
        let found = warnings("# /dev/sdc -a\n/dev/sdb -a \\\n  -d sat\n/dev/sdc -a\n/dev/sdd -a\n");
        assert_eq!(found.len(), 2);
        assert!(found[0].contains("/dev/sdb,") && found[1].contains("/dev/sdc,"));
        assert!(
            warnings("/dev/sdb -d sat -d removable\nDEFAULT -d removable\n/dev/sdc -a\n")
                .is_empty()
        );
        assert!(warnings("DEVICESCAN -a\n/dev/sdc -a\n").is_empty());
    }

    fn warnings(root: &str, home: Option<&str>) -> Vec<String> {
        let bench = Bench::new();
        let at = |subvolume: &str| {
            format!(
                r#"{{"filesystems":[{{"fstype":"btrfs","uuid":"a","fsroot":"{subvolume}","source":"/dev/sda2[{subvolume}]"}}]}}"#
            )
        };
        let call = "findmnt -J -o FSTYPE,UUID,FSROOT,SOURCE -M";
        bench.route(&format!("{call} /"), &at(root));
        match home {
            Some(home) => bench.route(&format!("{call} /home"), &at(home)),
            None => bench.route_exit(&format!("{call} /home"), 1, ""),
        }
        root_name_warnings(bench.runner.as_ref())
    }

    #[test]
    fn unallocated_space_is_read_and_judged() {
        let disk = |name: &str, size: u64, free: u64| {
            format!(
                "/dev/{name}, ID: 1\n   Device size: {size}\n   Data,RAID1: 1\n   Unallocated: {free}\n\n"
            )
        };
        let big = 2000 << 30;
        let both = Usage::parse(&(disk("sdb", big, 700 << 30) + &disk("sdd", big, 11 << 30)));
        assert!(both.mirrored && !both.tight());
        assert_eq!(both.unallocated_text(), "sdb 700GB, sdd 11GB");
        // A mirror needs room on two disks.
        let one = Usage::parse(&(disk("sdb", big, 700 << 30) + &disk("sdd", big, 1 << 30)));
        assert!(one.tight() && !one.exhausted());
        let full = Usage::parse(&(disk("sdb", big, 700 << 30) + &disk("sdd", big, 1 << 20)));
        assert!(full.exhausted());
        let single = |free: u64| {
            Usage::parse(&format!(
                "/dev/sda2, ID: 1\n   Device size: {}\n   Data,single: 1\n   Unallocated: {free}\n",
                64_u64 << 30
            ))
        };
        // A tenth is enough on a small disk.
        assert!(!single(7 << 30).tight());
        assert!(single(6 << 30).tight());
        assert!(!Usage::parse("").tight());
    }

    #[test]
    fn other_subvolume_names_of_the_system_are_named() {
        assert!(warnings("/@", None).is_empty());
        assert!(warnings("/@", Some("/@home")).is_empty());
        let debian = warnings("/@rootfs", None);
        assert!(debian[0].contains("the subvolume @rootfs"), "{debian:?}");
        assert!(warnings("/", None)[0].contains("the top level"));
        assert!(warnings("/@", Some("/home"))[0].contains("not as @home"));
    }
}
