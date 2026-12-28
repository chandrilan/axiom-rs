//! The daily snapshots of the data (V-457, V-470): what the backup reads
//! stays for a few nights, to fetch a deleted or damaged file back without
//! Borg, and every subvolume in `SNAPSHOT_PATHS` is saved at the same moment.
//!
//! They lie at the top of the mounted file system,
//! `<mount>/.axiom-daily/<day>/<name>`, readable by root only: a service that
//! walks its data does not meet read-only copies of it.

use crate::exec::{Command, Runner, tail_lines};
use crate::snapshot::Layout;
use crate::timefmt::format_epoch;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The folder of the daily snapshots.
pub const FOLDER: &str = ".axiom-daily";
/// `SNAPSHOT_KEEP_NIGHTS` unless set, for the system snapshots too (V-457).
pub const KEEP: u64 = 3;
const LIMIT: Duration = Duration::from_mins(5);

/// What keeping them needs from the outside.
pub struct Snapshots<'a> {
    pub runner: &'a dyn Runner,
    /// `/` in production, a temporary directory in tests.
    pub root: &'a Path,
    pub zone: &'a jiff::tz::TimeZone,
    pub now: i64,
    pub say: &'a dyn Fn(&str),
}

/// `sub/dir` below the mount as one name; the mount itself is named after its
/// folder, `root` for `/` (V-506).
fn name(mount: &Path, path: &Path) -> String {
    let rest = path.strip_prefix(mount).unwrap_or(path);
    let words: Vec<_> = rest
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect();
    let own = mount
        .file_name()
        .map_or_else(|| "root".to_owned(), |n| n.to_string_lossy().into_owned());
    match words.join("+") {
        joined if joined.is_empty() => own,
        // A subvolume with the name of the mount must not take its place.
        joined if joined == own => format!("{own}+{joined}"),
        joined => joined,
    }
}

/// `YYYY-MM-DD`; nothing else in the folder is ever removed.
fn is_day(name: &str) -> bool {
    name.len() == 10
        && name.char_indices().all(|(i, c)| {
            if i == 4 || i == 7 {
                c == '-'
            } else {
                c.is_ascii_digit()
            }
        })
}

impl Snapshots<'_> {
    fn btrfs(&self, args: &[&str]) -> Result<(), String> {
        let command = Command::new("btrfs", args, LIMIT);
        let out = self
            .runner
            .run(&command)
            .map_err(|e| e.message().to_owned())?;
        if out.success() {
            Ok(())
        } else {
            Err(tail_lines(&out.stderr, 2))
        }
    }

    /// Today's snapshot of the subvolume `path`, taken from `from` (the
    /// subvolume itself or a snapshot of it); an existing one stays.
    fn take(&self, layout: &Layout<'_>, path: &Path, from: &Path, day: &str) -> Result<(), String> {
        let mount = layout.mount_of_subvolume(path)?;
        let folder = layout.folder(path, FOLDER)?;
        let target = folder.join(day).join(name(&mount, path));
        let shown = target.display().to_string();
        if target.exists() {
            return Ok(());
        }
        std::fs::create_dir_all(folder.join(day)).map_err(|e| e.to_string())?;
        {
            use std::os::unix::fs::PermissionsExt;
            // The copies must not open what a folder above the original closes.
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| e.to_string())?;
        }
        let from = from.display().to_string();
        self.btrfs(&["subvolume", "snapshot", "-r", &from, &shown])?;
        (self.say)(&format!("Daily snapshot: {shown}"));
        Ok(())
    }

    /// Removes the days up to `last` below `folder`.
    fn expire(&self, folder: &Path, last: &str) -> Result<(), String> {
        let Ok(days) = std::fs::read_dir(folder) else {
            return Ok(());
        };
        let mut old: Vec<PathBuf> = days
            .flatten()
            .filter(|e| {
                let name = e.file_name();
                name.to_str().is_some_and(|n| is_day(n) && n <= last)
            })
            .map(|e| e.path())
            .collect();
        old.sort();
        for day in old {
            for entry in std::fs::read_dir(&day)
                .map_err(|e| e.to_string())?
                .flatten()
            {
                let shown = entry.path().display().to_string();
                self.btrfs(&["subvolume", "delete", &shown])?;
            }
            std::fs::remove_dir(&day).map_err(|e| format!("{}: {e}", day.display()))?;
        }
        // Gone with the last day; not empty is fine.
        let _ = std::fs::remove_dir(folder);
        Ok(())
    }

    /// Keeps the snapshots of the backup (`taken`: subvolume and its
    /// snapshot), saves every path of `paths`, and removes what is older than
    /// `keep` nights. `false`: something is missing or stays.
    #[must_use]
    pub fn keep(&self, taken: &[(PathBuf, PathBuf)], paths: &[String], keep: u64) -> bool {
        let fail = |what: &str| (self.say)(&format!("Daily snapshot FAILED: {what}"));
        let layout = match Layout::read(self.runner, self.root) {
            Ok(layout) => layout,
            // Nothing to keep: a machine without `findmnt` answers is none to tell about.
            Err(_) if paths.is_empty() && taken.is_empty() => return true,
            Err(reason) => {
                fail(&reason);
                return false;
            }
        };
        let day = format_epoch(self.now, self.zone, "%F");
        let mut complete = true;
        let chosen = paths.iter().map(|p| (Path::new(p), Path::new(p)));
        // The system has its own way back (V-460).
        let read = taken
            .iter()
            .filter(|(path, _)| path != Path::new("/"))
            .map(|(path, from)| (path.as_path(), from.as_path()));
        for (path, from) in read.chain(chosen) {
            if let Err(reason) = self.take(&layout, path, from, &day) {
                fail(&format!("{}: {reason}", path.display()));
                complete = false;
            }
        }
        let back = i64::try_from(keep).unwrap_or(3) * 86_400;
        let last = format_epoch(self.now - back, self.zone, "%F");
        for mount in layout.btrfs_targets() {
            let relative = mount.strip_prefix("/").unwrap_or(&mount);
            let folder = self.root.join(relative).join(FOLDER);
            if let Err(reason) = self.expire(&folder, &last) {
                fail(&reason);
                complete = false;
            }
        }
        complete
    }
}

#[cfg(test)]
mod tests;
