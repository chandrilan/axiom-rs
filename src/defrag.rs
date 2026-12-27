//! `axiom storage defrag [--dry-run]` (V-462): every half year the extents
//! smaller than 32 MiB are written anew, one subvolume after the other. What
//! is large already is left alone, so later runs are short. Snapshots stop
//! sharing what is rewritten, therefore only with room to spare. A pass runs
//! until every subvolume was done once (V-485): what maintenance or a restart
//! cut off is noted and goes on afterwards.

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
        if !dry {
            self.note(&done);
        }
        let mut code = 0;
        for fs in list {
            let folders = match layout.subvolume_folders(&fs.uuid) {
                Ok(folders) => folders,
                Err(reason) => {
                    (self.say)(&format!("storage defrag FAILED: {reason}"));
                    code = 1;
                    continue;
                }
            };
            for folder in folders {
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
                let args = [
                    "-c3",
                    "btrfs",
                    "filesystem",
                    "defragment",
                    "-r",
                    "-t",
                    "32M",
                ];
                let args: Vec<&str> = args.into_iter().chain([shown.as_str()]).collect();
                if dry {
                    (self.say)(&format!("A real run would now defragment {shown}"));
                    continue;
                }
                if let Some(reason) = (self.busy)() {
                    (self.say)(&format!("storage defrag: stopped, {reason}."));
                    return code;
                }
                (self.say)(&format!("storage defrag: {shown}"));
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
