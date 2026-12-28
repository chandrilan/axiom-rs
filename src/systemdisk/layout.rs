//! The record of the system disk (V-398): partitions, file systems with their
//! UUIDs, subvolumes and the other disks of `/etc/fstab`. It is written before
//! the system archive, so every copy of the system carries it, and only for a
//! root on the Btrfs subvolume `@`.

use crate::error::{Error, Result};
use crate::exec::{Command, Runner};
use crate::fsutil;
use crate::job::Env;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::Duration;

/// Where the record lies, relative to the root of the system.
pub const FILE: &str = "var/lib/axiom/system-layout.json";
const FORMAT: u32 = 1;
const LIMIT: Duration = Duration::from_mins(2);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    pub format: u32,
    /// The system was started by UEFI, else by the BIOS.
    pub uefi: bool,
    pub disk: Disk,
    /// Bytes used on `/`.
    pub used: u64,
    /// The mounted subvolumes of the system, `/` among them.
    pub mounts: Vec<Subvolume>,
    /// Subvolumes inside them that are not mounted themselves.
    pub nested: Vec<String>,
    pub swapfiles: Vec<Swapfile>,
    /// Entries of `/etc/fstab` on other disks.
    pub data: Vec<DataMount>,
    /// The backup targets.
    pub targets: Vec<String>,
    /// The folders below `/var/log`, which no archive holds.
    pub log_dirs: Vec<Folder>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disk {
    /// `gpt` or `dos`.
    pub label: String,
    /// Bytes of one sector.
    pub sector: u64,
    pub partitions: Vec<Partition>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Partition {
    pub number: u32,
    /// First sector and length in sectors.
    pub start: u64,
    pub size: u64,
    pub kind: String,
    pub uuid: String,
    pub name: String,
    pub attrs: String,
    pub bootable: bool,
    /// File system, empty for none.
    pub fs: String,
    pub fs_uuid: String,
    pub label: String,
    /// Where it is mounted (empty for none).
    pub mount: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subvolume {
    pub target: String,
    /// The path inside the file system, such as `@home`.
    pub subvolume: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Swapfile {
    pub path: String,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataMount {
    pub target: String,
    pub uuid: String,
    pub fstype: String,
    pub options: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub path: String,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
}

impl Layout {
    /// # Errors
    /// The text is no record this version understands.
    pub fn parse(text: &str) -> Result<Self> {
        let found: Self = serde_json::from_str(text).map_err(|e| {
            Error::failure(format!("The record of the system disk is unreadable: {e}"))
        })?;
        if found.format != FORMAT {
            return Err(Error::failure(format!(
                "The record of the system disk has format {}; this AXIOM reads {FORMAT}.",
                found.format
            )));
        }
        Ok(found)
    }
}

/// One program that only reads; its output.
pub(super) fn ask(runner: &dyn Runner, program: &str, args: &[&str]) -> Result<String> {
    let out = runner
        .run(&Command::new(program, args, LIMIT))
        .map_err(|e| Error::failure(format!("{program} could not be started: {}", e.message())))?;
    if out.success() {
        Ok(out.stdout)
    } else {
        Err(Error::failure(format!(
            "{program} {} failed: {}",
            args.join(" "),
            crate::exec::tail_lines(&out.stderr, 2)
        )))
    }
}

/// The entries of a JSON answer under `key`.
pub(super) fn entries(text: &str, key: &str) -> Result<Vec<Value>> {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v.get(key)?.as_array().cloned())
        .ok_or_else(|| Error::failure(format!("A program printed no list of {key}.")))
}

pub(super) fn text_of(entry: &Value, key: &str) -> String {
    entry
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn number_of(entry: &Value, key: &str) -> u64 {
    entry
        .get(key)
        .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
        .unwrap_or_default()
}

/// The number at the end of `/dev/sda2` or `/dev/nvme0n1p2`.
fn partition_number(node: &str) -> Option<u32> {
    let digits = node.len() - node.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    node.get(node.len() - digits..)?.parse().ok()
}

/// Reads how the system disk looks. `None`: `/` is not the Btrfs subvolume
/// `@`, so there is no system archive to restore either.
///
/// # Errors
/// A program failed, or the system lies on something this record cannot
/// describe (more than one disk, encryption, LVM, RAID).
#[allow(clippy::too_many_lines)] // one record, field by field
pub fn read(runner: &dyn Runner, base: &Path, targets: &[String]) -> Result<Option<Layout>> {
    let Some(root) = crate::btrfs::root_layout(runner) else {
        return Ok(None);
    };
    let blocks = entries(
        &ask(
            runner,
            "lsblk",
            &[
                "-J",
                "-l",
                "-p",
                "-o",
                "NAME,TYPE,FSTYPE,UUID,LABEL,PKNAME,LOG-SEC",
            ],
        )?,
        "blockdevices",
    )?;
    let block = |name: &str| blocks.iter().find(|b| text_of(b, "name") == name);
    let unsupported = |what: &str| Error::failure(format!("{what}: this cannot be restored."));
    if blocks
        .iter()
        .filter(|b| text_of(b, "uuid") == root.uuid)
        .count()
        > 1
    {
        return Err(unsupported("The system lies on several devices"));
    }
    let part = block(&root.device)
        .filter(|b| text_of(b, "type") == "part")
        .ok_or_else(|| unsupported("/ is not on a plain partition"))?;
    let disk = text_of(part, "pkname");
    let sector = block(&disk).map_or(512, |b| number_of(b, "log-sec").max(512));
    let table: Value = serde_json::from_str(&ask(runner, "sfdisk", &["--json", &disk])?)
        .map_err(|e| Error::failure(format!("sfdisk printed no JSON: {e}")))?;
    let table = table
        .get("partitiontable")
        .ok_or_else(|| Error::failure("sfdisk printed no partition table."))?;
    let mounted = entries(
        &ask(
            runner,
            "findmnt",
            &["-J", "-l", "-o", "TARGET,FSTYPE,UUID,FSROOT,SOURCE"],
        )?,
        "filesystems",
    )?;
    let partitions = table
        .get("partitions")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::failure("sfdisk printed no partitions."))?
        .iter()
        .map(|p| {
            let node = text_of(p, "node");
            let found = block(&node);
            let of = |key: &str| found.map(|b| text_of(b, key)).unwrap_or_default();
            let mount = if node == root.device {
                "/".to_owned()
            } else {
                mounted
                    .iter()
                    .find(|m| text_of(m, "source") == node)
                    .map(|m| text_of(m, "target"))
                    .unwrap_or_default()
            };
            Ok(Partition {
                number: partition_number(&node)
                    .ok_or_else(|| unsupported("A partition has no number"))?,
                start: number_of(p, "start"),
                size: number_of(p, "size"),
                kind: text_of(p, "type"),
                uuid: text_of(p, "uuid"),
                name: text_of(p, "name"),
                attrs: text_of(p, "attrs"),
                bootable: p.get("bootable").and_then(Value::as_bool).unwrap_or(false),
                fs: of("fstype"),
                fs_uuid: of("uuid"),
                label: of("label"),
                mount,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let subvolume_of = |m: &Value| Subvolume {
        target: text_of(m, "target"),
        subvolume: text_of(m, "fsroot").trim_start_matches('/').to_owned(),
    };
    let mut mounts: Vec<Subvolume> = mounted
        .iter()
        .filter(|m| text_of(m, "fstype") == "btrfs" && text_of(m, "uuid") == root.uuid)
        .map(subvolume_of)
        .filter(|m| !crate::snapshot::is_snapshot(Path::new(&m.target)))
        .collect();
    mounts.sort_by_key(|m| (m.target.matches('/').count(), m.target.clone()));
    mounts.dedup_by(|a, b| a.target == b.target);
    let nested = crate::snapshot::Layout::read(runner, base)
        .and_then(|layout| layout.unmounted_subvolumes())
        .map_err(Error::failure)?;
    let used = ask(runner, "df", &["-B1", "--output=used", "/"])?
        .split_whitespace()
        .find_map(|w| w.parse().ok())
        .ok_or_else(|| Error::failure("df printed no size."))?;
    Ok(Some(Layout {
        format: FORMAT,
        uefi: base.join("sys/firmware/efi").is_dir(),
        disk: Disk {
            label: text_of(table, "label"),
            sector,
            partitions,
        },
        used,
        mounts,
        nested,
        swapfiles: swapfiles(&std::fs::read_to_string(base.join("proc/swaps")).unwrap_or_default()),
        data: data_mounts(runner, &blocks, &disk)?,
        targets: targets.to_vec(),
        log_dirs: folders(&base.join("var/log"), "var/log"),
    }))
}

/// `/proc/swaps`: the files, not the partitions.
fn swapfiles(text: &str) -> Vec<Swapfile> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let (path, kind, kib) = (words.next()?, words.next()?, words.next()?);
            (kind == "file").then(|| {
                Some(Swapfile {
                    path: path.to_owned(),
                    // The first page is the header.
                    bytes: (kib.parse::<u64>().ok()? + 4) * 1024,
                })
            })?
        })
        .collect()
}

fn data_mounts(runner: &dyn Runner, blocks: &[Value], disk: &str) -> Result<Vec<DataMount>> {
    let listed = ask(
        runner,
        "findmnt",
        &["-J", "-l", "--fstab", "-o", "TARGET,SOURCE,FSTYPE,OPTIONS"],
    )?;
    let on_system = |b: &&Value| text_of(b, "name") == disk || text_of(b, "pkname") == disk;
    Ok(entries(&listed, "filesystems")?
        .iter()
        .filter_map(|entry| {
            let (target, source) = (text_of(entry, "target"), text_of(entry, "source"));
            let found = blocks.iter().find(|b| match source.split_once('=') {
                Some(("UUID", uuid)) => text_of(b, "uuid") == uuid,
                Some(("LABEL", label)) => text_of(b, "label") == label,
                _ => text_of(b, "name") == source,
            });
            let uuid = match (source.split_once('='), found) {
                (_, Some(b)) if on_system(&b) => return None,
                (_, Some(b)) => text_of(b, "uuid"),
                // A disk that is not there just now.
                (Some(("UUID", uuid)), None) => uuid.to_owned(),
                _ => return None,
            };
            target.starts_with('/').then(|| DataMount {
                target,
                uuid,
                fstype: text_of(entry, "fstype"),
                options: text_of(entry, "options"),
            })
        })
        .collect())
}

/// Every folder below `dir`, named below `prefix`.
fn folders(dir: &Path, prefix: &str) -> Vec<Folder> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_dir() {
            continue;
        }
        let path = format!("{prefix}/{}", entry.file_name().to_string_lossy());
        found.push(Folder {
            mode: meta.mode() & 0o7777,
            uid: meta.uid(),
            gid: meta.gid(),
            path: path.clone(),
        });
        found.extend(folders(&entry.path(), &path));
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

/// Writes the record before a backup. A failure is a warning: the backup
/// itself does not depend on it.
pub fn record(env: &Env<'_>, targets: &[String]) {
    let written = read(env.runner, env.paths.root(), targets).and_then(|found| {
        let Some(layout) = found else { return Ok(()) };
        let text =
            serde_json::to_string_pretty(&layout).map_err(|e| Error::failure(e.to_string()))?;
        fsutil::write_atomic(&env.paths.root().join(FILE), text.as_bytes(), 0o600)
    });
    if let Err(error) = written {
        env.logger.warn(&format!(
            "The layout of the system disk was not recorded: {}",
            error.message()
        ));
    }
}

/// The name of the program beside a backup.
pub const BINARY: &str = "axiom-binary";

/// V-429: the installed program beside a backup, so that a restore needs no
/// download and fits what it restores. A failure is a warning.
pub fn keep_binary(env: &Env<'_>, dir: &Path) {
    let Ok(program) = std::fs::read(env.paths.root().join("usr/local/bin/axiom")) else {
        return;
    };
    let file = dir.join(BINARY);
    if std::fs::read(&file).is_ok_and(|there| there == program) {
        return;
    }
    if let Err(error) = crate::fsutil::write_atomic(&file, &program, 0o755) {
        env.logger.warn(&format!(
            "Cannot keep a copy of AXIOM as {}: {error}.",
            file.display()
        ));
    }
}
