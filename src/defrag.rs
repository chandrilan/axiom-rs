//! `axiom storage defrag [--dry-run]` (V-462): every half year the extents
//! smaller than 32 MiB are written anew, one subvolume after the other. What
//! is large already is left alone, so later runs are short. Snapshots stop
//! sharing what is rewritten, therefore only with room to spare.

use crate::btrfs::file_systems;
use crate::exec::{Command, Runner, stopped_reason};
use crate::snapshot::Layout;
use crate::storage::disk_use;
use std::path::Path;
use std::time::Duration;

/// Used space above which nothing is rewritten: 30 % must be free.
const MAX_USE: u32 = 70;
/// A run ends after this time; the next one goes on where nothing is left to
/// do quickly.
const BUDGET: i64 = 4 * 3600;

/// What a run needs from the outside.
pub struct Defrag<'a> {
    pub runner: &'a dyn Runner,
    /// `/` in production, a temporary directory in tests.
    pub root: &'a Path,
    pub clock: &'a dyn Fn() -> i64,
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
                return 1;
            }
        };
        let end = (self.clock)() + BUDGET;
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
                // Asked every time: rewriting takes space that snapshots hold.
                if disk_use(self.runner, Path::new(&fs.mount)).is_none_or(|used| used > MAX_USE) {
                    (self.say)(&format!(
                        "storage defrag: {} has less than {} % free space (or it cannot be read); left as it is.",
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
                let left = u64::try_from(end - (self.clock)()).unwrap_or(0);
                if left == 0 {
                    (self.say)("storage defrag: the time of this run is over.");
                    return code;
                }
                (self.say)(&format!("storage defrag: {shown}"));
                let mut command = Command::new("ionice", &args, Duration::from_secs(left));
                command.kill_after = Duration::from_mins(1);
                match self.runner.run(&command) {
                    Ok(out) if stopped_reason(Duration::from_secs(left), &out).is_some() => {
                        (self.say)("storage defrag: the time of this run is over.");
                        return code;
                    }
                    Ok(out) if out.success() => {}
                    // A swap file or a running program cannot be rewritten.
                    Ok(out) => (self.say)(&format!(
                        "storage defrag: not every file of {shown} could be rewritten: {}",
                        crate::exec::tail_lines(&out.stderr, 2)
                    )),
                    Err(error) => {
                        (self.say)(&format!("storage defrag FAILED: {}", error.message()));
                        return 1;
                    }
                }
            }
        }
        code
    }
}

#[cfg(test)]
mod tests;
