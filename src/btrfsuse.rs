//! V-649: where the space of a Btrfs went. What the subvolumes hold, what only
//! snapshots hold, and what is allocated but in no file: an extent stays whole
//! as long as one block of it is in use, so blocks overwritten in part keep
//! their place.
//!
//! The top of the file system is mounted read-only for a moment. Sizes of
//! files are what they are uncompressed: with compression the last part is a
//! lower bound.

use crate::btrfs::FileSystem;
use crate::exec::{Command, Runner};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const QUICK: Duration = Duration::from_mins(5);
/// `du` walks every file; not a limit for the work, an end for one that hangs.
const LONG: Duration = Duration::from_hours(2);
/// So many names go to one `du`.
const AT_ONCE: usize = 500;
/// Folders whose subvolumes keep old states, also those that are no snapshots
/// (a system replaced by a rollback).
const KEPT: [&str; 4] = [
    ".axiom-daily",
    ".axiom-snapshot",
    ".axiom-kept",
    "@axiom-snapshots",
];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Split {
    /// Bytes of data that btrfs counts as used.
    pub used: u64,
    /// Live subvolumes and what each holds; the top level is `/`.
    pub live: Vec<(String, u64)>,
    /// What only snapshots and replaced systems hold.
    pub snapshots: u64,
    /// Allocated but in no file.
    pub unreferenced: u64,
    /// Mounted with compression: the last number is a lower bound.
    pub compressed: bool,
}

fn run(
    runner: &dyn Runner,
    program: &str,
    args: &[&str],
    limit: Duration,
) -> Result<String, String> {
    let out = runner
        .run(&Command::new(program, args, limit))
        .map_err(|e| e.message().to_owned())?;
    if out.success() && !out.is_truncated() {
        Ok(out.stdout)
    } else {
        Err(format!(
            "{program} failed: {}",
            crate::exec::tail_lines(&out.stderr, 2)
        ))
    }
}

/// The top of the file system, mounted while this lives.
struct Top<'a> {
    runner: &'a dyn Runner,
    dir: PathBuf,
}

impl Drop for Top<'_> {
    fn drop(&mut self) {
        let dir = self.dir.display().to_string();
        if run(self.runner, "umount", &[&dir], QUICK).is_ok() {
            let _ = fs::remove_dir(&self.dir);
        }
    }
}

/// The paths of `btrfs subvolume list`, inside the file system.
pub(crate) fn paths_of(list: &str) -> Vec<PathBuf> {
    list.lines()
        .filter_map(|line| line.split_once(" path "))
        .map(|(_, path)| PathBuf::from(path.strip_prefix("<FS_TREE>/").unwrap_or(path)))
        .collect()
}

/// Whether it lies in a folder that keeps old states.
pub(crate) fn old(path: &Path) -> bool {
    path.components()
        .any(|c| KEPT.iter().any(|k| c.as_os_str() == *k))
}

/// The sum of exclusive and shared bytes of every line of `du -s --raw`: the
/// bytes of the files, each extent once per argument.
fn referenced(text: &str) -> u64 {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let _total = words.next()?.parse::<u64>().ok()?;
            let exclusive = words.next()?.parse::<u64>().ok()?;
            let shared = words.next()?.parse::<u64>().ok()?;
            Some(exclusive + shared)
        })
        .sum()
}

/// The used bytes of data from `btrfs filesystem df -b`.
fn data_used(text: &str) -> Option<u64> {
    let line = text.lines().find(|l| l.starts_with("Data"))?;
    line.split_once("used=")?.1.trim().parse().ok()
}

/// What of `folder` (path `inside` the file system) belongs to its own
/// subvolume: everything but the subvolumes below it.
fn own(folder: &Path, inside: &Path, subvolumes: &[PathBuf], found: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = inside.join(entry.file_name());
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() && subvolumes.contains(&path) {
            continue;
        }
        if kind.is_dir() && subvolumes.iter().any(|s| s.starts_with(&path)) {
            own(&entry.path(), &path, subvolumes, found);
        } else if kind.is_dir() || kind.is_file() {
            found.push(entry.path().display().to_string());
        }
    }
}

/// # Errors
/// The top cannot be mounted, or `btrfs` does not answer.
pub fn split(runner: &dyn Runner, run_dir: &Path, fs: &FileSystem) -> Result<Split, String> {
    split_saying(runner, run_dir, fs, &|_| {})
}

/// [`split`] that says how far its long walk over the files is (V-761).
///
/// # Errors
/// As [`split`].
pub fn split_saying(
    runner: &dyn Runner,
    run_dir: &Path,
    fs: &FileSystem,
    say: &dyn Fn(&str),
) -> Result<Split, String> {
    let dir = run_dir.join(format!("use-{}", std::process::id()));
    crate::fsutil::create_private_dir(&dir).map_err(|e| e.message().to_owned())?;
    let shown = dir.display().to_string();
    let what = format!("UUID={}", fs.uuid);
    run(
        runner,
        "mount",
        &["-t", "btrfs", "-o", "ro,subvolid=5", &what, &shown],
        QUICK,
    )?;
    let top = Top { runner, dir };

    let options = run(
        runner,
        "findmnt",
        &["-n", "-o", "OPTIONS", "-M", &fs.mount],
        QUICK,
    )?;
    // Mounted subvolumes are in use, also one that began as a snapshot.
    let mounted: Vec<PathBuf> = run(
        runner,
        "findmnt",
        &["-n", "-l", "-t", "btrfs", "-o", "UUID,FSROOT"],
        QUICK,
    )?
    .lines()
    .filter_map(|line| line.split_once(' '))
    .filter(|(uuid, _)| *uuid == fs.uuid)
    .map(|(_, root)| PathBuf::from(root.trim().trim_start_matches('/')))
    .collect();
    let all = paths_of(&run(
        runner,
        "btrfs",
        &["subvolume", "list", "-a", &shown],
        QUICK,
    )?);
    let snapshots = paths_of(&run(
        runner,
        "btrfs",
        &["subvolume", "list", "-a", "-s", &shown],
        QUICK,
    )?);
    let used = data_used(&run(
        runner,
        "btrfs",
        &["filesystem", "df", "-b", &shown],
        QUICK,
    )?)
    .ok_or("btrfs printed no used data")?;
    let du = |names: &[String]| -> Result<u64, String> {
        let mut sum = 0;
        let parts = names.len().div_ceil(AT_ONCE);
        for (at, part) in names.chunks(AT_ONCE).enumerate() {
            // One call can take long: say it before.
            if parts > 1 {
                say(&format!("Reading the files, part {} of {parts}.", at + 1));
            }
            let mut args = vec!["filesystem", "du", "-s", "--raw", "--"];
            args.extend(part.iter().map(String::as_str));
            sum += referenced(&run(runner, "btrfs", &args, LONG)?);
        }
        Ok(sum)
    };
    let everything = du(std::slice::from_ref(&shown))?;

    let kept = |path: &PathBuf| {
        !mounted.contains(path)
            && (snapshots.contains(path)
                || path
                    .components()
                    .any(|c| KEPT.iter().any(|k| c.as_os_str() == *k)))
    };
    let mut live = Vec::new();
    let tops = std::iter::once(PathBuf::new()).chain(all.iter().filter(|s| !kept(s)).cloned());
    for subvolume in tops {
        let mut names = Vec::new();
        own(&top.dir.join(&subvolume), &subvolume, &all, &mut names);
        let bytes = du(&names)?;
        let name = if subvolume.as_os_str().is_empty() {
            "/".to_owned()
        } else {
            subvolume.display().to_string()
        };
        if bytes > 0 {
            live.push((name, bytes));
        }
    }
    live.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let held: u64 = live.iter().map(|(_, bytes)| bytes).sum();
    Ok(Split {
        used,
        live,
        snapshots: everything.saturating_sub(held),
        unreferenced: used.saturating_sub(everything),
        compressed: options.split(',').any(|o| o.starts_with("compress")),
    })
}

/// The lines of `axiom diagnose`.
#[must_use]
pub fn lines(mount: &str, split: &Split) -> String {
    use crate::backup::borg_size;
    let mut text = format!("{mount}: {} of data in use\n", borg_size(split.used));
    for (name, bytes) in &split.live {
        let _ = writeln!(text, "  {name}: {}", borg_size(*bytes));
    }
    let _ = writeln!(
        text,
        "  held only by snapshots: {}\n  allocated but in no file: {}{}",
        borg_size(split.snapshots),
        if split.compressed { "at least " } else { "" },
        borg_size(split.unreferenced)
    );
    text
}

/// The lines for every Btrfs of the machine.
#[must_use]
pub fn report(runner: &dyn Runner, run_dir: &Path, chosen: Option<&str>) -> String {
    let list = match crate::btrfs::file_systems(runner, chosen) {
        Ok(list) => list,
        Err(reason) => return format!("{reason}\n"),
    };
    if list.is_empty() {
        return "no Btrfs\n".to_owned();
    }
    list.iter()
        .map(|fs| match split(runner, run_dir, fs) {
            Ok(found) => lines(&fs.mount, &found),
            Err(reason) => format!("{}: not measured: {reason}\n", fs.mount),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_outputs_of_btrfs_are_read() {
        let du = "     Total   Exclusive  Set shared  Filename\n  10  7  3  /a\n  5  0  5  /b\n";
        assert_eq!(referenced(du), 15);
        let df = "Data, single: total=595591168, used=387973120\nSystem, DUP: total=1, used=2\n";
        assert_eq!(data_used(df), Some(387_973_120));
        let list = "ID 256 gen 7 top level 5 path @\nID 262 gen 7 top level 258 path <FS_TREE>/@snaps/s2\n";
        assert_eq!(
            paths_of(list),
            [PathBuf::from("@"), PathBuf::from("@snaps/s2")]
        );
    }

    #[test]
    fn the_own_files_of_a_subvolume_leave_the_ones_below_out() {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["data/old/d1", "data/photos"] {
            fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        fs::write(dir.path().join("data/db"), "x").unwrap();
        let below = [PathBuf::from("data/old/d1")];
        let mut found = Vec::new();
        own(
            &dir.path().join("data"),
            Path::new("data"),
            &below,
            &mut found,
        );
        found.sort();
        let shown = |name: &str| dir.path().join(name).display().to_string();
        assert_eq!(found, [shown("data/db"), shown("data/photos")]);
    }
}
