//! `axiom restore system` (V-398): from a live system, partition the new
//! system disk as recorded, bring everything back from the night's Borg
//! archive (`…-full`, V-461; of older days the archive `system-disk` and the
//! services from theirs), or all of it from the second copy on a data disk
//! (V-421), and write the boot loader. Only the named system disk is written over; other disks are only
//! filled where a backup target is missing on them.
//!
//! It runs without a configuration: a live system has none.

use super::copy::{self, Part};
use super::layout::{self, DataMount, Layout, Partition, ask, entries, text_of};
use crate::backup::retention::FULL;
use crate::error::{Error, Result};
use crate::exec::{Command, Runner};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{BufRead, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where the file systems are mounted while they are filled.
const WORK: &str = "/run/axiom-restore";
/// Series that AIO restores itself.
const AIO_SERIES: [&str; 3] = [
    "nextcloud-aio",
    "additional-docker-volumes",
    "additional-host-mounts",
];
const SYSTEM_SERIES: &str = "-system-disk";
const QUICK: Duration = Duration::from_mins(5);
const LONG: Duration = Duration::from_hours(48);
pub const USAGE: &str = "Usage: axiom restore system --disk DEVICE (--repo REPOSITORY [--state DAY] | --copy DIRECTORY) [--data MOUNTPOINT=DEVICE]... [--without MOUNTPOINT]... [--yes]";

/// Where the system comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A Borg repository (`BORG_PASSPHRASE` in the environment).
    Repository { repository: String, state: String },
    /// The copy on a data disk (V-421).
    Copy(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub disk: String,
    pub source: Source,
    /// Another device than the recorded one, per mount point.
    pub data: BTreeMap<String, String>,
    /// Mount points that stay away.
    pub without: Vec<String>,
    /// Do not ask before the disk is written over.
    pub yes: bool,
}

/// # Errors
/// A word that does not fit, or one that is missing.
pub fn parse(words: &[&str]) -> Result<Request> {
    let wrong = || Error::usage(USAGE);
    let (mut disk, mut repository, mut copy) = (None, None, None);
    let (mut state, mut yes) = (None, false);
    let (mut data, mut without) = (BTreeMap::new(), Vec::new());
    let mut words = words.iter();
    while let Some(word) = words.next() {
        if *word == "--yes" {
            yes = true;
            continue;
        }
        let value = (*words.next().ok_or_else(wrong)?).to_owned();
        match *word {
            "--disk" => disk = Some(value),
            "--repo" => repository = Some(value),
            "--state" => state = Some(value),
            "--copy" => copy = Some(PathBuf::from(value)),
            "--without" => without.push(value),
            "--data" => {
                let (mount, device) = value.split_once('=').ok_or_else(wrong)?;
                data.insert(mount.to_owned(), device.to_owned());
            }
            _ => return Err(wrong()),
        }
    }
    let source = match (repository, copy, state) {
        (Some(repository), None, state) => Source::Repository {
            repository,
            state: state.unwrap_or_else(|| "latest".to_owned()),
        },
        (None, Some(copy), None) => Source::Copy(copy),
        _ => return Err(wrong()),
    };
    Ok(Request {
        disk: disk.filter(|d| d.starts_with("/dev/")).ok_or_else(wrong)?,
        source,
        data,
        without,
        yes,
    })
}

/// The device of a partition: `/dev/sda2`, `/dev/nvme0n1p2`.
#[must_use]
pub fn node(disk: &str, number: u32) -> String {
    let gap = if disk.ends_with(|c: char| c.is_ascii_digit()) {
        "p"
    } else {
        ""
    };
    format!("{disk}{gap}{number}")
}

/// Bytes the new disk must hold.
#[must_use]
pub fn needed(layout: &Layout) -> u64 {
    let others: u64 = layout
        .disk
        .partitions
        .iter()
        .filter(|p| p.mount != "/")
        .map(|p| p.size * layout.disk.sector)
        .sum();
    others + layout.used + layout.used / 10 + 16 * 1024 * 1024
}

/// The script for `sfdisk`: the recorded partitions in their old order. The
/// one of the system takes what the new disk has left.
///
/// # Errors
/// A table this cannot write (logical partitions).
pub fn table(layout: &Layout, disk: &str, bytes: u64, sector: u64) -> Result<String> {
    let old = &layout.disk;
    if old.label == "dos" && old.partitions.iter().any(|p| p.number > 4) {
        return Err(Error::failure(
            "The old disk had logical partitions (MBR): partition by hand.",
        ));
    }
    let mut partitions: Vec<&Partition> = old.partitions.iter().collect();
    partitions.sort_by_key(|p| p.start);
    let sectors = |p: &Partition| (p.size * old.sector).div_ceil(sector);
    // 1 MiB before the first partition and the backup table at the end.
    let spare = 4 * 1024 * 1024 / sector;
    let others: u64 = partitions
        .iter()
        .filter(|p| p.mount != "/")
        .map(|p| sectors(p))
        .sum();
    let rest = (bytes / sector).saturating_sub(others + spare);
    let mut script = format!("label: {}\n", old.label);
    for (index, p) in partitions.iter().enumerate() {
        let mut fields = Vec::new();
        if p.mount != "/" {
            fields.push(format!("size={}", sectors(p)));
        } else if index + 1 < partitions.len() {
            let mib = 1024 * 1024 / sector;
            fields.push(format!("size={}", rest / mib * mib));
        }
        fields.push(format!("type={}", p.kind));
        if old.label == "gpt" {
            fields.push(format!("uuid={}", p.uuid));
            if !p.name.is_empty() {
                fields.push(format!("name=\"{}\"", p.name));
            }
            if !p.attrs.is_empty() {
                fields.push(format!("attrs=\"{}\"", p.attrs));
            }
        }
        if p.bootable {
            fields.push("bootable".to_owned());
        }
        let _ = writeln!(script, "{} : {}", node(disk, p.number), fields.join(", "));
    }
    Ok(script)
}

/// The command that makes the file system of a partition; none for a
/// partition without one.
///
/// # Errors
/// A file system this cannot make.
pub fn format(p: &Partition, device: &str) -> Result<Option<(&'static str, Vec<String>)>> {
    let mut args: Vec<String> = Vec::new();
    let mut add = |words: &[&str]| args.extend(words.iter().map(|w| (*w).to_owned()));
    let program = match p.fs.as_str() {
        "" => return Ok(None),
        "vfat" => {
            add(&["-i", &p.fs_uuid.replace('-', "")]);
            if !p.label.is_empty() {
                add(&["-n", &p.label]);
            }
            "mkfs.vfat"
        }
        "ext4" | "btrfs" | "swap" => {
            match p.fs.as_str() {
                "ext4" => add(&["-F", "-q"]),
                "btrfs" => add(&["-f", "-q"]),
                _ => {}
            }
            add(&["-U", &p.fs_uuid]);
            if !p.label.is_empty() {
                add(&["-L", &p.label]);
            }
            match p.fs.as_str() {
                "ext4" => "mkfs.ext4",
                "btrfs" => "mkfs.btrfs",
                _ => "mkswap",
            }
        }
        other => {
            return Err(Error::failure(format!(
                "The old disk had a file system '{other}': this cannot be restored."
            )));
        }
    };
    add(&[device]);
    Ok(Some((program, args)))
}

/// `/etc/fstab` with the new UUIDs and without the mounts that stay away.
#[must_use]
pub fn fstab(text: &str, renamed: &BTreeMap<String, String>, without: &[String]) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let mount = fields
            .get(1)
            .filter(|_| !fields[0].starts_with('#'))
            .copied()
            .unwrap_or_default();
        if without.iter().any(|w| w == mount) {
            out.push_str("# left out by axiom restore system: ");
            out.push_str(line);
        } else if let Some(uuid) = renamed.get(mount) {
            let mut changed = fields.clone();
            let source = format!("UUID={uuid}");
            changed[0] = &source;
            out.push_str(&changed.join(" "));
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

/// Whether `name` is a night's archive with everything in it (V-461).
fn is_full(name: &str) -> bool {
    crate::restore::split_name(name).is_some_and(|(_, _, s)| s.ends_with(FULL))
}

/// The archives to extract, the one with the system first: the night's one
/// archive, or those of a day before there was one.
///
/// # Errors
/// The day has no system archive.
pub fn archives(listed: &str, state: &str) -> Result<Vec<String>> {
    let all = crate::restore::state_archives(listed, state)?;
    let series = |name: &str| crate::restore::split_name(name).map(|(_, _, s)| s);
    let stamp = |name: &str| crate::restore::split_name(name).map(|(_, s, _)| s);
    let newest = |suffix: &str| {
        all.iter()
            .filter(|a| series(a).is_some_and(|s| s.ends_with(suffix)))
            .max_by_key(|a| stamp(a))
            .cloned()
    };
    let system = newest(SYSTEM_SERIES);
    // Strictly newer: a day with `system-disk` of the same run is an old one,
    // with a service that happens to be called `full`.
    if let Some(full) = newest(FULL)
        && system.as_ref().is_none_or(|s| stamp(s) < stamp(&full))
    {
        return Ok(vec![full]);
    }
    let system = system.ok_or_else(|| {
        Error::failure(
            "That day has no archive with the system; choose another with --state ('axiom restore list').",
        )
    })?;
    let host = series(&system)
        .and_then(|s| s.strip_suffix(SYSTEM_SERIES).map(str::to_owned))
        .unwrap_or_default();
    let others = all.into_iter().filter(|a| {
        series(a).is_some_and(|s| {
            s == host
                || s.strip_prefix(&format!("{host}-"))
                    .is_some_and(|rest| rest != "system-disk" && !AIO_SERIES.contains(&rest))
        })
    });
    Ok(std::iter::once(system).chain(others).collect())
}

/// How the night's one archive is extracted (V-461): first everything but
/// what belongs on the data disks, then, with these mounted, the targets on
/// them that are not left as they are.
#[must_use]
pub fn held_back(layout: &Layout) -> Vec<String> {
    let mut found: Vec<String> = layout
        .targets
        .iter()
        .filter_map(|t| data_mount_of(layout, t))
        // The content only: the mount point itself is part of the system.
        .map(|d| format!("{}/*", d.target.trim_start_matches('/')))
        .collect();
    found.sort();
    found.dedup();
    found
}

/// The targets of the second step; `left` stay as they are.
#[must_use]
pub fn brought_later(layout: &Layout, left: &[String]) -> Vec<String> {
    layout
        .targets
        .iter()
        .filter(|t| data_mount_of(layout, t).is_some() && !left.contains(t))
        .map(|t| t.trim_start_matches('/').to_owned())
        .collect()
}

/// The mount of the record that holds `path`, if it is on another disk.
#[must_use]
pub fn data_mount_of<'a>(layout: &'a Layout, path: &str) -> Option<&'a DataMount> {
    let below = |at: &str| Path::new(path).starts_with(at);
    let own = layout
        .mounts
        .iter()
        .map(|m| m.target.as_str())
        .filter(|at| below(at))
        .map(str::len)
        .max()
        .unwrap_or(0);
    layout
        .data
        .iter()
        .filter(|d| below(&d.target) && d.target.len() > own)
        .max_by_key(|d| d.target.len())
}

/// What the run does with the recorded data disks.
struct Disks {
    /// Device per mount point.
    device: BTreeMap<String, String>,
    /// New UUIDs for `fstab`.
    renamed: BTreeMap<String, String>,
}

struct Restore<'a> {
    runner: &'a dyn Runner,
    request: &'a Request,
    out: &'a mut dyn Write,
    /// `BORG_PASSPHRASE`, of a repository source.
    passphrase: String,
}

impl Restore<'_> {
    fn say(&mut self, text: &str) {
        let _ = writeln!(self.out, "{text}");
        let _ = self.out.flush();
    }

    fn call(&self, command: &Command) -> Result<String> {
        let out = self.runner.run(command).map_err(|e| {
            Error::failure(format!(
                "{} could not be started: {}",
                command.program,
                e.message()
            ))
        })?;
        if out.success() {
            Ok(out.stdout)
        } else {
            Err(Error::failure(format!(
                "{} failed with exit status {}: {}",
                command.display(),
                out.status_number(),
                crate::exec::tail_lines(&out.combined(), 8)
            )))
        }
    }

    fn run(&self, program: &str, args: &[&str]) -> Result<String> {
        self.call(&Command::new(program, args, QUICK))
    }

    fn long(&self, program: &str, args: &[&str]) -> Result<String> {
        self.call(&Command::new(program, args, LONG))
    }

    fn borg(&self, repository: &str, args: &[&str]) -> Command {
        Command::new("borg", args, LONG)
            .env("BORG_REPO", repository)
            .env("BORG_PASSPHRASE", &self.passphrase)
            .env("BORG_RELOCATED_REPO_ACCESS_IS_OK", "yes")
    }

    fn blocks(&self) -> Result<Vec<Value>> {
        let args = [
            "-J",
            "-l",
            "-p",
            "-b",
            "-o",
            "NAME,TYPE,PKNAME,UUID,SIZE,LOG-SEC,MOUNTPOINT",
        ];
        entries(&ask(self.runner, "lsblk", &args)?, "blockdevices")
    }

    /// The disk (or partition) a mounted path lies on.
    fn device_of(&self, path: &Path) -> Result<String> {
        let shown = path.display().to_string();
        let source = self.run("findmnt", &["-n", "-o", "SOURCE", "--target", &shown])?;
        Ok(source
            .trim()
            .split('[')
            .next()
            .unwrap_or_default()
            .to_owned())
    }

    /// Refuses a system disk that is in use or holds what must survive.
    fn check_disk(&self, layout: &Layout, blocks: &[Value]) -> Result<(u64, u64)> {
        let disk = self.request.disk.as_str();
        let found = blocks
            .iter()
            .find(|b| text_of(b, "name") == disk && text_of(b, "type") == "disk")
            .ok_or_else(|| Error::failure(format!("{disk} is no whole disk.")))?;
        let number = |key: &str| {
            found
                .get(key)
                .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
                .unwrap_or_default()
        };
        let (bytes, sector) = (number("size"), number("log-sec").max(512));
        let on_it: Vec<&Value> = blocks
            .iter()
            .filter(|b| text_of(b, "name") == disk || text_of(b, "pkname") == disk)
            .collect();
        let refuse =
            |why: String| Err(Error::failure(format!("{disk} is not written over: {why}")));
        if let Some(used) = on_it.iter().find(|b| !text_of(b, "mountpoint").is_empty()) {
            return refuse(format!(
                "{} is mounted at {}.",
                text_of(used, "name"),
                text_of(used, "mountpoint")
            ));
        }
        let holds = |device: &str| on_it.iter().any(|b| text_of(b, "name") == device);
        for data in &layout.data {
            if on_it.iter().any(|b| text_of(b, "uuid") == data.uuid) {
                return refuse(format!("it holds {}.", data.target));
            }
        }
        for (mount, device) in &self.request.data {
            if holds(device) {
                return refuse(format!("{device} of {mount} lies on it."));
            }
        }
        let source = match &self.request.source {
            Source::Repository { repository, .. } => Path::new(repository),
            Source::Copy(copy) => copy,
        };
        // A repository over SSH is no path.
        if source.exists() && holds(&self.device_of(source)?) {
            return refuse("the backup lies on it.".to_owned());
        }
        let twice = layout.disk.partitions.iter().find(|p| {
            !p.fs_uuid.is_empty()
                && blocks
                    .iter()
                    .any(|b| text_of(b, "uuid") == p.fs_uuid && !on_it.contains(&b))
        });
        if let Some(p) = twice {
            return refuse(format!(
                "another disk carries the UUID {} of the old system; disconnect the old system disk.",
                p.fs_uuid
            ));
        }
        if bytes < needed(layout) {
            return refuse(format!(
                "it holds {bytes} bytes, the system needs {}.",
                needed(layout)
            ));
        }
        Ok((bytes, sector))
    }

    /// The device of every data mount; nothing is written before all are known.
    fn check_data(&mut self, layout: &Layout, blocks: &[Value]) -> Result<Disks> {
        let mut disks = Disks {
            device: BTreeMap::new(),
            renamed: BTreeMap::new(),
        };
        let known = |mount: &String| layout.data.iter().any(|d| &d.target == mount);
        if let Some(unknown) = self
            .request
            .data
            .keys()
            .chain(&self.request.without)
            .find(|m| !known(m))
        {
            return Err(Error::usage(format!(
                "The old system had no disk at {unknown} in /etc/fstab."
            )));
        }
        for data in &layout.data {
            if self.request.without.contains(&data.target) {
                continue;
            }
            if let Some(device) = self.request.data.get(&data.target) {
                let uuid = self.run("blkid", &["-s", "UUID", "-o", "value", device])?;
                let uuid = uuid.trim();
                if uuid != data.uuid {
                    disks.renamed.insert(data.target.clone(), uuid.to_owned());
                }
                disks.device.insert(data.target.clone(), device.clone());
            } else if let Some(found) = blocks.iter().find(|b| text_of(b, "uuid") == data.uuid) {
                disks
                    .device
                    .insert(data.target.clone(), text_of(found, "name"));
            } else {
                return Err(Error::failure(format!(
                    "The disk of {target} is not there (UUID {uuid}). Set up a new one and name it with --data {target}=DEVICE, or leave it out with --without {target}.",
                    target = data.target,
                    uuid = data.uuid
                )));
            }
        }
        Ok(disks)
    }

    /// The record, from the first archive that holds it.
    fn fetch_layout(&mut self) -> Result<(Layout, Vec<String>)> {
        let (repository, state) = match &self.request.source {
            Source::Repository { repository, state } => (repository, state),
            Source::Copy(copy) => {
                let file = in_copy(&copy_set(copy)?, layout::FILE)?;
                let text = std::fs::read_to_string(&file)
                    .map_err(|e| Error::failure(format!("{}: {e}", file.display())))?;
                return Ok((Layout::parse(&text)?, Vec::new()));
            }
        };
        let listed = self.call(&self.borg(repository, &["list", "--short"]))?;
        let found = archives(&listed, state)?;
        for name in &found {
            let reference = format!("::{name}");
            let args = ["extract", "--stdout", &reference, layout::FILE];
            if let Ok(out) = self.runner.run(&self.borg(repository, &args))
                && out.status_number() <= 1
                && !out.stdout.trim().is_empty()
            {
                return Ok((Layout::parse(&out.stdout)?, found));
            }
        }
        Err(Error::failure(format!(
            "No archive of that day holds {}: the backup is older than this way of restoring.",
            layout::FILE
        )))
    }

    fn partition(&mut self, layout: &Layout, bytes: u64, sector: u64) -> Result<()> {
        let disk = self.request.disk.clone();
        let script = table(layout, &disk, bytes, sector)?;
        self.say(&format!("Partitioning {disk}."));
        self.run("wipefs", &["-a", &disk])?;
        self.call(
            &Command::new(
                "sfdisk",
                &["--wipe", "always", "--wipe-partitions", "always", &disk],
                QUICK,
            )
            .stdin(script),
        )?;
        self.run("udevadm", &["settle"])?;
        for p in &layout.disk.partitions {
            if let Some((program, args)) = format(p, &node(&disk, p.number))? {
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                self.run(program, &args)?;
            }
        }
        self.run("udevadm", &["settle"])?;
        Ok(())
    }

    fn mount(&self, args: &[&str], at: &Path) -> Result<()> {
        std::fs::create_dir_all(at)
            .map_err(|e| Error::failure(format!("{}: {e}", at.display())))?;
        let at = at.display().to_string();
        let mut all = args.to_vec();
        all.push(&at);
        self.run("mount", &all).map(drop)
    }

    fn root_node(&self, layout: &Layout) -> Result<String> {
        layout
            .disk
            .partitions
            .iter()
            .find(|p| p.mount == "/")
            .map(|p| node(&self.request.disk, p.number))
            .ok_or_else(|| Error::failure("The record names no partition for /."))
    }

    /// Mounts the subvolumes of the system and its other partitions below
    /// `target`.
    fn mount_system(&self, layout: &Layout, target: &Path) -> Result<()> {
        let device = self.root_node(layout)?;
        for m in &layout.mounts {
            let option = format!("subvol={}", m.subvolume);
            self.mount(&["-o", &option, &device], &below(target, &m.target))?;
        }
        let mut rest: Vec<&Partition> = layout
            .disk
            .partitions
            .iter()
            .filter(|p| p.mount.starts_with('/') && p.mount != "/")
            .collect();
        rest.sort_by_key(|p| p.mount.len());
        for p in rest {
            self.mount(
                &[&node(&self.request.disk, p.number)],
                &below(target, &p.mount),
            )?;
        }
        Ok(())
    }

    /// Empty subvolumes as the old system had them.
    fn create_subvolumes(&self, layout: &Layout, top: &Path) -> Result<()> {
        let mut names: Vec<&str> = layout.mounts.iter().map(|m| m.subvolume.as_str()).collect();
        names.sort_unstable();
        for name in names {
            self.create_subvolume(&top.join(name))?;
        }
        Ok(())
    }

    fn create_subvolume(&self, at: &Path) -> Result<()> {
        if at.exists() {
            return Ok(());
        }
        if let Some(parent) = at.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| Error::failure(format!("{}: {e}", parent.display())))?;
        }
        self.run("btrfs", &["subvolume", "create", &at.display().to_string()])
            .map(drop)
    }

    /// Makes the folder `at` a subvolume with the same content.
    fn make_subvolume_of(&self, at: &Path) -> Result<()> {
        if !at.is_dir() {
            return self.create_subvolume(at);
        }
        let mut aside = at.as_os_str().to_owned();
        aside.push(".axiom-restore");
        let aside = PathBuf::from(aside);
        let failed = |e: std::io::Error| Error::failure(format!("{}: {e}", at.display()));
        std::fs::rename(at, &aside).map_err(failed)?;
        self.create_subvolume(at)?;
        let from = format!("{}/.", aside.display());
        self.long(
            "cp",
            &["-a", "--reflink=auto", &from, &at.display().to_string()],
        )?;
        std::fs::remove_dir_all(&aside).map_err(failed)
    }

    /// `borg extract` of `paths` (none: all) of one archive into `target`.
    fn extract_one(
        &mut self,
        repository: &str,
        name: &str,
        target: &Path,
        paths: &[String],
        excludes: &[String],
    ) -> Result<()> {
        self.say(&format!("Extracting {name}."));
        let reference = format!("::{name}");
        let mut args = vec!["extract", "--numeric-ids", "--sparse", "--progress"];
        for pattern in excludes {
            args.extend(["--exclude", pattern]);
        }
        args.push(&reference);
        args.extend(paths.iter().map(String::as_str));
        let command = self.borg(repository, &args).cwd(target).inherit_stdio();
        let out = self
            .runner
            .run(&command)
            .map_err(|e| Error::failure(format!("borg could not be started: {e}")))?;
        // 1: a warning, such as an extended attribute that was refused.
        if out.status_number() > 1 {
            return Err(Error::failure(format!(
                "borg extract of {name} failed with exit status {}.",
                out.status_number()
            )));
        }
        if out.status_number() == 1 {
            self.say(&format!("Borg warned while extracting {name}; see above."));
        }
        Ok(())
    }

    /// From the repository: the system, then the data.
    fn extract(
        &mut self,
        layout: &Layout,
        disks: &Disks,
        repository: &str,
        found: &[String],
        target: &Path,
    ) -> Result<()> {
        let excluded = |left: &[String]| -> Vec<String> {
            left.iter()
                .map(|t| format!("pp:{}", t.trim_start_matches('/')))
                .collect()
        };
        let mut left: Vec<String> = Vec::new();
        if let [night] = found
            && is_full(night)
        {
            self.extract_one(repository, night, target, &[], &held_back(layout))?;
            left = self.mount_data(layout, disks, target)?;
            let later = brought_later(layout, &left);
            if !later.is_empty() {
                self.extract_one(repository, night, target, &later, &excluded(&left))?;
            }
        } else {
            for (index, name) in found.iter().enumerate() {
                if index == 1 {
                    left = self.mount_data(layout, disks, target)?;
                }
                self.extract_one(repository, name, target, &[], &excluded(&left))?;
            }
            if found.len() == 1 {
                left = self.mount_data(layout, disks, target)?;
            }
        }
        // Only now: borg replaces an empty folder, an empty subvolume with it.
        for path in &layout.nested {
            self.make_subvolume_of(&below(target, path))?;
        }
        for path in &layout.targets {
            if !left.contains(path) && !below(target, path).exists() {
                self.say(&format!(
                    "NOT RESTORED: {path} is in no archive of that day ('axiom restore list', 'axiom restore get')."
                ));
            }
        }
        Ok(())
    }

    /// Mounts the data disks that hold backup targets; the targets that are
    /// left as they are.
    fn mount_data(&mut self, layout: &Layout, disks: &Disks, target: &Path) -> Result<Vec<String>> {
        let mut mounts: Vec<&DataMount> = Vec::new();
        let mut left = Vec::new();
        for path in &layout.targets {
            match data_mount_of(layout, path) {
                Some(d) if self.request.without.contains(&d.target) => {
                    self.say(&format!("Left out: {path} (--without {}).", d.target));
                    left.push(path.clone());
                }
                Some(d) if !mounts.iter().any(|m| m.target == d.target) => mounts.push(d),
                _ => {}
            }
        }
        mounts.sort_by_key(|m| m.target.len());
        for data in mounts {
            let Some(device) = disks.device.get(&data.target) else {
                continue;
            };
            let at = below(target, &data.target);
            let elsewhere = self
                .run("findmnt", &["-n", "-f", "-o", "TARGET", "--source", device])
                .ok()
                .map(|t| t.trim().to_owned())
                .filter(|t| !t.is_empty());
            let subvolume = data.options.split(',').find(|o| o.starts_with("subvol="));
            match (elsewhere, subvolume) {
                (Some(mounted), None) => self.mount(&["--bind", &mounted], &at)?,
                (_, Some(option)) => self.mount(&["-o", option, device], &at)?,
                (None, None) => self.mount(&[device], &at)?,
            }
        }
        for path in &layout.targets {
            if data_mount_of(layout, path).is_some()
                && !left.contains(path)
                && has_content(&below(target, path))
            {
                self.say(&format!("Kept as it is on the data disk: {path}."));
                left.push(path.clone());
            }
        }
        Ok(left)
    }

    /// From the copy on a data disk (V-421): receive every subvolume and put
    /// a writable one in its place.
    fn receive(&mut self, layout: &Layout, copy: &Path, top: &Path, target: &Path) -> Result<()> {
        let set = copy_set(copy)?;
        let parts = Part::read(&set)?;
        let incoming = top.join(".axiom-received");
        let folder = |at: &Path| {
            std::fs::create_dir_all(at)
                .map_err(|e| Error::failure(format!("{}: {e}", at.display())))
        };
        folder(&incoming)?;
        for part in &parts {
            self.say(&format!("Receiving {}.", part.at));
            let from = set.join(&part.name).display().to_string();
            let to = incoming.display().to_string();
            self.long(
                "bash",
                &[
                    "-c",
                    r#"set -o pipefail; btrfs send -q "$1" | btrfs receive -q "$2""#,
                    "axiom",
                    &from,
                    &to,
                ],
            )?;
        }
        let writable = |from: &Path, to: &Path| {
            let (from, to) = (from.display().to_string(), to.display().to_string());
            self.run("btrfs", &["subvolume", "snapshot", &from, &to])
        };
        // The mounted subvolumes first; a part without a copy stays empty.
        for m in &layout.mounts {
            let at = top.join(&m.subvolume);
            match parts.iter().find(|p| p.at == m.target) {
                Some(part) => {
                    folder(at.parent().unwrap_or(top))?;
                    writable(&incoming.join(&part.name), &at)?;
                }
                None => self.create_subvolume(&at)?,
            }
        }
        self.mount_system(layout, target)?;
        for path in &layout.nested {
            let at = below(target, path);
            // The snapshot of its parent holds an empty folder in its place.
            let _ = std::fs::remove_dir(&at);
            match parts.iter().find(|p| &p.at == path) {
                Some(part) => drop(writable(&incoming.join(&part.name), &at)?),
                None => self.create_subvolume(&at)?,
            }
        }
        for part in &parts {
            let at = incoming.join(&part.name).display().to_string();
            self.run("btrfs", &["subvolume", "delete", &at])?;
        }
        let _ = std::fs::remove_dir(&incoming);
        Ok(())
    }

    /// What no archive holds, and what differs on the new machine.
    fn finish(&mut self, layout: &Layout, disks: &Disks, target: &Path) -> Result<()> {
        self.say("Creating the folders and swap files that no archive holds.");
        for (path, mode) in [
            ("var/log", 0o755),
            ("var/cache", 0o755),
            ("var/tmp", 0o1777),
            ("tmp", 0o1777),
            ("var/lib/docker", 0o710),
            ("var/lib/containerd", 0o711),
            ("var/lib/apt/lists/partial", 0o755),
            ("var/cache/apt/archives/partial", 0o755),
        ] {
            make_folder(&target.join(path), mode, None)?;
        }
        for folder in &layout.log_dirs {
            make_folder(
                &target.join(&folder.path),
                folder.mode,
                Some((folder.uid, folder.gid)),
            )?;
        }
        for swap in &layout.swapfiles {
            let at = below(target, &swap.path);
            // A copy by `btrfs send` holds no usable swap file.
            let _ = std::fs::remove_file(&at);
            if let Some(parent) = at.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| Error::failure(format!("{}: {e}", parent.display())))?;
            }
            let size = format!("{}k", swap.bytes / 1024);
            let at = at.display().to_string();
            self.long("btrfs", &["filesystem", "mkswapfile", "--size", &size, &at])?;
        }
        if !disks.renamed.is_empty() || !self.request.without.is_empty() {
            let file = target.join("etc/fstab");
            let text = std::fs::read_to_string(&file)
                .map_err(|e| Error::failure(format!("{}: {e}", file.display())))?;
            let changed = fstab(&text, &disks.renamed, &self.request.without);
            crate::fsutil::write_atomic(&file, changed.as_bytes(), 0o644)?;
        }
        // The copy was taken in the middle of a run that does not go on here.
        for name in ["active-run", "backup-services", "planned-reboot"] {
            let _ = std::fs::remove_file(target.join("var/lib/axiom").join(name));
        }
        // Nothing of AXIOM runs on a half restored server: no backup of
        // missing data over the good ones.
        let root = format!("--root={}", target.display());
        if let Err(error) = self.run(
            "systemctl",
            &[&root, "disable", "axiom-tick.timer", "axiom-monitor.timer"],
        ) {
            self.say(&format!("WARNING: {}", error.message()));
        }
        Ok(())
    }

    fn boot_loader(&mut self, layout: &Layout, target: &Path) -> Result<()> {
        self.say("Writing the initramfs and the boot loader.");
        for name in ["dev", "sys"] {
            let at = target.join(name);
            self.mount(&["--rbind", &format!("/{name}")], &at)?;
            self.run("mount", &["--make-rslave", &at.display().to_string()])?;
        }
        self.mount(&["-t", "proc", "proc"], &target.join("proc"))?;
        self.mount(&["-t", "tmpfs", "tmpfs"], &target.join("run"))?;
        let root = target.display().to_string();
        let inside = |words: &[&str]| {
            let mut args = vec![root.as_str()];
            args.extend(words);
            self.long("chroot", &args)
        };
        let mut refused = None;
        inside(&["update-initramfs", "-u", "-k", "all"])?;
        if layout.uefi {
            let esp = layout
                .disk
                .partitions
                .iter()
                .find(|p| p.fs == "vfat" && p.mount.starts_with('/'))
                .map(|p| format!("--efi-directory={}", p.mount))
                .ok_or_else(|| Error::failure("The record names no EFI partition."))?;
            let install = ["grub-install", "--target=x86_64-efi", &esp, "--recheck"];
            // The entry in the firmware; some firmware refuses it.
            let entry = inside(&install);
            // The fallback path, which every firmware finds.
            let mut fallback = install.to_vec();
            fallback.extend(["--removable", "--no-nvram"]);
            inside(&fallback)?;
            refused = entry.err();
        } else {
            inside(&["grub-install", "--target=i386-pc", &self.request.disk])?;
        }
        inside(&["update-grub"])?;
        if let Some(error) = refused {
            self.say(&format!(
                "WARNING: the firmware got no boot entry, it starts from the fallback path: {}",
                error.message()
            ));
        }
        Ok(())
    }

    fn confirm(&mut self, layout: &Layout, input: &mut dyn BufRead) -> Result<()> {
        let disk = self.request.disk.clone();
        self.say(&format!(
            "\nEverything on {disk} is lost. It gets {} partitions as the old system disk had them.",
            layout.disk.partitions.len()
        ));
        if self.request.yes {
            return Ok(());
        }
        self.say(&format!("Type {disk} to go on:"));
        let mut answer = String::new();
        input
            .read_line(&mut answer)
            .map_err(|e| Error::failure(e.to_string()))?;
        if answer.trim() == disk {
            Ok(())
        } else {
            Err(Error::usage("Nothing was changed."))
        }
    }

    fn all(&mut self, input: &mut dyn BufRead, work: &Path, uefi: bool) -> Result<()> {
        let (layout, found) = self.fetch_layout()?;
        if layout.uefi != uefi {
            let name = |uefi: bool| if uefi { "UEFI" } else { "BIOS" };
            return Err(Error::failure(format!(
                "The old system started by {}, this live system by {}: start the live system the same way.",
                name(layout.uefi),
                name(uefi)
            )));
        }
        let blocks = self.blocks()?;
        let (bytes, sector) = self.check_disk(&layout, &blocks)?;
        let disks = self.check_data(&layout, &blocks)?;
        // Fails before the disk is written over, not after.
        table(&layout, &self.request.disk, bytes, sector)?;
        for p in &layout.disk.partitions {
            format(p, "")?;
        }
        self.confirm(&layout, input)?;
        self.partition(&layout, bytes, sector)?;

        let (top, target) = (work.join("top"), work.join("target"));
        let device = self.root_node(&layout)?;
        self.mount(&["-o", "subvolid=5", &device], &top)?;
        match self.request.source.clone() {
            Source::Repository { repository, .. } => {
                self.create_subvolumes(&layout, &top)?;
                self.mount_system(&layout, &target)?;
                self.extract(&layout, &disks, &repository, &found, &target)?;
            }
            Source::Copy(copy) => self.receive(&layout, &copy, &top, &target)?,
        }
        self.finish(&layout, &disks, &target)?;
        self.boot_loader(&layout, &target)
    }
}

/// Where the copy `set` holds the file `path` of the old system: in the part
/// of the innermost subvolume above it (V-455).
///
/// # Errors
/// The list of the parts is unreadable.
pub fn in_copy(set: &Path, path: &str) -> Result<PathBuf> {
    let path = Path::new("/").join(path);
    Part::read(set)?
        .iter()
        .filter_map(|part| Some((part, path.strip_prefix(&part.at).ok()?)))
        .max_by_key(|(part, _)| part.at.len())
        .map(|(part, rest)| set.join(&part.name).join(rest))
        .ok_or_else(|| Error::failure(format!("{} has no part for /.", set.display())))
}

/// `path` of the old system below `target`.
fn below(target: &Path, path: &str) -> PathBuf {
    match path.trim_start_matches('/') {
        "" => target.to_path_buf(),
        rest => target.join(rest),
    }
}

fn has_content(path: &Path) -> bool {
    match std::fs::read_dir(path) {
        Ok(mut entries) => entries.next().is_some(),
        Err(_) => path.exists(),
    }
}

fn make_folder(at: &Path, mode: u32, owner: Option<(u32, u32)>) -> Result<()> {
    let failed = |e: std::io::Error| Error::failure(format!("{}: {e}", at.display()));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(mode)
        .create(at)
        .map_err(failed)?;
    // Beyond the umask, also for the sticky bit.
    std::fs::set_permissions(at, std::fs::Permissions::from_mode(mode)).map_err(failed)?;
    if let Some((uid, gid)) = owner {
        std::os::unix::fs::chown(at, Some(uid), Some(gid)).map_err(failed)?;
    }
    Ok(())
}

/// The newest complete copy below `dir` (the data disk or its folder).
///
/// # Errors
/// There is none.
pub fn copy_set(dir: &Path) -> Result<PathBuf> {
    [dir.join(copy::FOLDER), dir.to_path_buf()]
        .iter()
        .find_map(|d| copy::complete(d).pop())
        .ok_or_else(|| {
            Error::failure(format!(
                "{} holds no complete copy of the system.",
                dir.display()
            ))
        })
}

/// `axiom restore system`: the whole way. `input` answers the question.
///
/// # Errors
/// What stopped it. Until the question is answered nothing was changed.
pub fn run(
    runner: &dyn Runner,
    request: &Request,
    passphrase: Option<&str>,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Result<()> {
    let passphrase = match (&request.source, passphrase) {
        (Source::Repository { .. }, None) => {
            return Err(Error::usage(
                "Set the passphrase first: read -rs BORG_PASSPHRASE; export BORG_PASSPHRASE",
            ));
        }
        (_, found) => found.unwrap_or_default().to_owned(),
    };
    let work = Path::new(WORK);
    let mut restore = Restore {
        runner,
        request,
        out,
        passphrase,
    };
    let outcome = restore.all(input, work, Path::new("/sys/firmware/efi").is_dir());
    // Every way out unmounts; what was not mounted is no error.
    let mut left = false;
    for name in ["target", "top"] {
        let at = work.join(name);
        if at.exists() {
            let at = at.display().to_string();
            let _ = restore.run("umount", &["-R", &at]);
            left |= restore.run("findmnt", &["-n", "-M", &at]).is_ok();
        }
    }
    if left {
        restore.say(&format!(
            "WARNING: something below {WORK} is still mounted; restart the live system before anything else."
        ));
    }
    outcome?;
    restore.say(
        "\nDone. Remove the live system and restart. Then:\n  1. sudo axiom start    (starts the services; Nextcloud is restored in the AIO interface)\n  2. sudo axiom check\n  3. sudo axiom setup --enable-timers",
    );
    Ok(())
}

/// The programs `run` needs.
#[must_use]
pub fn tools(request: &Request) -> Vec<&'static str> {
    let mut tools = vec![
        "btrfs", "sfdisk", "wipefs", "lsblk", "findmnt", "blkid", "udevadm", "mount", "chroot",
    ];
    if matches!(request.source, Source::Repository { .. }) {
        tools.push("borg");
    }
    tools
}
