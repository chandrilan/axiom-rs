//! `axiom storage defrag [--dry-run]` (V-462, V-651, V-687): every quarter on a
//! server, once a year on a Pi, every
//! extent is written anew, compressed, one subvolume after the other. That
//! frees the space that is allocated but in no file. Snapshots keep the old
//! blocks until they expire and share nothing with the new ones, therefore a
//! subvolume is only taken when it fits into what is free. A pass runs
//! until every subvolume was done once (V-485): what maintenance or a restart
//! cut off is noted and goes on afterwards.

use crate::backup::borg_size;
use crate::btrfs::file_systems;
use crate::exec::{Command, Runner};
use crate::fsutil;
use crate::snapshot::Layout;
use crate::storage::{disk_use, require_available_space};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::time::Duration;

/// The state file of an unfinished pass.
pub const RECORD: &str = "defrag-left";
/// Used space above which nothing is rewritten: 15 % must be free.
const MAX_USE: u32 = 85;
/// And at least this much, for small file systems.
const MIN_FREE_KIB: u64 = 20 * 1024 * 1024;
/// What stays free beside the copy of a subvolume.
const BESIDE_KIB: u64 = 5 * 1024 * 1024;
const ASK: Duration = Duration::from_mins(30);
/// Not a time limit for the work, only an end for a command that hangs.
const HUNG: Duration = Duration::from_hours(7 * 24);

/// What a run needs from the outside.
pub struct Defrag<'a> {
    pub runner: &'a dyn Runner,
    /// `/` in production, a temporary directory in tests.
    pub root: &'a Path,
    /// The folders this pass has done; it exists while a pass is unfinished.
    pub record: &'a Path,
    pub say: &'a dyn Fn(&str),
    /// Why the run has to stop for maintenance now.
    pub busy: &'a dyn Fn() -> Option<String>,
}

impl Defrag<'_> {
    /// The exit status: 1 if a file system could not be looked at.
    #[must_use]
    pub fn run(&self, chosen: Option<&str>, dry: bool) -> i32 {
        let found = file_systems(self.runner, chosen)
            .and_then(|list| Ok((list, Layout::read(self.runner, self.root)?)));
        let (list, layout) = match found {
            Ok(found) => found,
            Err(reason) => {
                (self.say)(&format!("storage defrag FAILED: {reason}"));
                // Said once; an unfinished pass is not tried every minute.
                if !dry {
                    self.forget();
                }
                return 1;
            }
        };
        let mut done: BTreeSet<String> = fs::read_to_string(self.record)
            .map(|text| text.lines().map(str::to_owned).collect())
            .unwrap_or_default();
        let skipped = self.record.with_file_name(crate::tidy::SKIPPED);
        if !dry {
            if done.is_empty() {
                let _ = fs::remove_file(&skipped);
            }
            self.note(&done);
        }
        let mut code = 0;
        for fs in list {
            let before = (!dry).then(|| self.used(&fs.mount)).flatten();
            let folders = match layout.subvolume_folders(&fs.uuid) {
                Ok(folders) => folders,
                Err(reason) => {
                    (self.say)(&format!("storage defrag FAILED: {reason}"));
                    code = 1;
                    continue;
                }
            };
            let all = folders.len();
            for (number, folder) in folders.into_iter().enumerate() {
                let shown = folder.display().to_string();
                if done.contains(&shown) {
                    continue;
                }
                // Asked every time: rewriting takes space that snapshots hold.
                if !self.has_room(Path::new(&fs.mount)) {
                    (self.say)(&format!(
                        "storage defrag: {} has less than {} % or 20 GiB free (or it cannot be read); left as it is.",
                        fs.mount,
                        100 - MAX_USE
                    ));
                    break;
                }
                let args = ["-c3", "btrfs", "filesystem", "defragment", "-r", "-czstd"];
                let args: Vec<&str> = args.into_iter().chain([shown.as_str()]).collect();
                if dry {
                    (self.say)(&format!("A real run would now defragment {shown}"));
                    continue;
                }
                if let Some(reason) = (self.busy)() {
                    (self.say)(&format!("storage defrag: stopped, {reason}."));
                    return code;
                }
                if let Err(reason) = self.fits(&fs.mount, &shown) {
                    (self.say)(&format!("storage defrag: {shown} {reason}; left as it is."));
                    let mut left = fs::read_to_string(&skipped).unwrap_or_default();
                    left.push_str(&shown);
                    left.push('\n');
                    let _ = fsutil::write_atomic(&skipped, left.as_bytes(), 0o600);
                    continue;
                }
                (self.say)(&format!(
                    "storage defrag: {shown} ({} of {all})",
                    number + 1
                ));
                let mut command = Command::new("ionice", &args, HUNG);
                command.kill_after = Duration::from_mins(1);
                match self.runner.run(&command) {
                    Ok(out) if out.success() => {}
                    // A swap file or a running program cannot be rewritten.
                    Ok(out) => (self.say)(&format!(
                        "storage defrag: not every file of {shown} could be rewritten: {}",
                        crate::exec::tail_lines(&out.stderr, 2)
                    )),
                    Err(error) => {
                        (self.say)(&format!("storage defrag FAILED: {}", error.message()));
                        self.forget();
                        return 1;
                    }
                }
                done.insert(shown);
                self.note(&done);
            }
            if let Some(before) = before {
                self.report(&fs.mount, before);
            }
        }
        if !dry {
            self.forget();
        }
        code
    }

    fn has_room(&self, mount: &Path) -> bool {
        disk_use(self.runner, mount).is_some_and(|used| used <= MAX_USE)
            && require_available_space(self.runner, mount, MIN_FREE_KIB, 0).is_ok()
    }

    /// The bytes in use, after what is still in memory was written.
    fn used(&self, mount: &str) -> Option<u64> {
        let sync = Command::new("btrfs", &["filesystem", "sync", mount], ASK);
        let _ = self.runner.run(&sync);
        let command = Command::new("df", &["-P", "-B1", "--", mount], ASK);
        let out = self
            .runner
            .run(&command)
            .ok()
            .filter(crate::exec::Output::success)?;
        crate::nightly::measure::parse_df(&out.stdout).map(|(used, _)| used)
    }

    fn report(&self, mount: &str, before: u64) {
        let Some(after) = self.used(mount) else {
            return;
        };
        (self.say)(&if after <= before {
            format!(
                "storage defrag: {mount}: {} freed.",
                borg_size(before - after)
            )
        } else {
            format!(
                "storage defrag: {mount}: {} more in use; snapshots keep the old blocks until they expire.",
                borg_size(after - before)
            )
        });
    }

    /// A rewrite takes as much as the subvolume holds, until the snapshots of
    /// before have expired.
    fn fits(&self, mount: &str, folder: &str) -> Result<(), String> {
        let command = Command::new("du", &["-sx", "--block-size=1", "--", folder], ASK);
        let size = self
            .runner
            .run(&command)
            .ok()
            .filter(crate::exec::Output::success)
            .and_then(|o| o.stdout.split_whitespace().next()?.parse::<u64>().ok())
            .ok_or("could not be measured")?;
        let needed = (size / 1024 + BESIDE_KIB).max(MIN_FREE_KIB);
        require_available_space(self.runner, Path::new(mount), needed, 0)
            .map_err(|_| format!("holds {}, more than fits beside it", borg_size(size)))
    }

    fn note(&self, done: &BTreeSet<String>) {
        let text = done
            .iter()
            .fold(String::new(), |all, folder| all + folder + "\n");
        if let Err(error) = fsutil::write_atomic(self.record, text.as_bytes(), 0o600) {
            (self.say)(&format!(
                "storage defrag: cannot note the progress; a cut-off run starts over: {error}"
            ));
        }
    }

    fn forget(&self) {
        let _ = fs::remove_file(self.record);
    }
}

#[cfg(test)]
mod tests;
