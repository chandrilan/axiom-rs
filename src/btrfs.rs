//! What AXIOM knows about Btrfs (V-378): which file systems there are, their
//! devices, profiles and error counters. Found by itself; `BTRFS_MOUNTS` in
//! `config.toml` names them instead, or `off`.
//!
//! Btrfs keeps running on one device of a mirror and `/proc/mdstat` knows
//! nothing about it, so a device that drops out is only seen here.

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

/// The profiles in use for `data` or `metadata`, such as `raid1` or `single`:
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

/// The ids of the members the kernel calls missing.
#[must_use]
pub fn missing(paths: &Paths, uuid: &str) -> Vec<u64> {
    let dir = sys(paths, uuid).join("devinfo");
    let mut found: Vec<u64> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            std::fs::read_to_string(e.path().join("missing")).is_ok_and(|t| t.trim() == "1")
        })
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .collect();
    found.sort_unstable();
    found
}

/// Members that are gone although the file system still counts on them: the
/// kernel calls them missing, or their device file disappeared.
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
        if !there && !out.contains(&device.id) {
            out.push(device.id);
        }
    }
    out.sort_unstable();
    out
}

/// Block devices that carry this file system and are not among its members:
/// a disk that came back under a new name, which Btrfs does not take back
/// while it is mounted.
#[must_use]
pub fn returned(runner: &dyn Runner, uuid: &str, devices: &[Device]) -> Vec<String> {
    let tag = format!("UUID={uuid}");
    let Some((0, text)) = answer(runner, "blkid", &["-t", &tag, "-o", "device"]) else {
        return Vec::new();
    };
    text.lines()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .filter(|path| !devices.iter().any(|d| d.path.as_deref() == Some(*path)))
        .map(str::to_owned)
        .collect()
}

/// The system disk in the layout Timeshift and the snapshot backup know:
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
    let look = |target: &str| -> Option<(String, String, String)> {
        let args = ["-J", "-o", "FSTYPE,UUID,FSROOT,SOURCE", "-M", target];
        let (code, text) = answer(runner, "findmnt", &args)?;
        let root: serde_json::Value = serde_json::from_str(&text).ok()?;
        let entry = root.pointer("/filesystems/0")?;
        let field = |name: &str| entry.get(name)?.as_str().map(str::to_owned);
        if code != 0 || field("fstype")? != "btrfs" {
            return None;
        }
        // `/dev/sda2[/@]`
        let source = field("source")?;
        let device = source.split('[').next().unwrap_or_default().to_owned();
        Some((field("uuid")?, field("fsroot")?, device))
    };
    let (uuid, subvolume, device) = look("/")?;
    if subvolume != "/@" {
        return None;
    }
    let home = look("/home").is_some_and(|(u, s, _)| u == uuid && s == "/@home");
    Some(Root { uuid, device, home })
}
