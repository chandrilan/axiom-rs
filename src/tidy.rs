//! `axiom storage tidy [--dry-run]` (V-654): once a week, per folder, how
//! much is allocated but in no file (`compsize`). A named folder is written
//! anew only where that pays and it fits into what is free; the result is a
//! line of the next nightly message. Without names, the folders of the
//! database containers. Folders the last defragmentation left out are
//! measured and reported too.

use crate::backup::borg_size;
use crate::exec::{Command, Output, Runner};
use crate::storage::require_available_space;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

/// What the next nightly message says: the time, then one line per finding.
pub const REPORT: &str = "tidy-report";
/// The folders the last defragmentation left out.
pub const SKIPPED: &str = "defrag-skipped";
/// A rewrite pays from this much waste, and a fifth of the folder.
const PAYS: u64 = 1 << 30;
const BESIDE_KIB: u64 = 5 * 1024 * 1024;
const ASK: Duration = Duration::from_mins(30);
const HUNG: Duration = Duration::from_hours(24);

/// What `compsize -b` says in its line `TOTAL`, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub disk: u64,
    pub uncompressed: u64,
    pub referenced: u64,
}

impl Size {
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let line = text.lines().find(|l| l.starts_with("TOTAL"))?;
        let mut numbers = line.split_whitespace().skip(2).map(|n| n.parse().ok());
        Some(Self {
            disk: numbers.next()??,
            uncompressed: numbers.next()??,
            referenced: numbers.next()??,
        })
    }

    /// Allocated but in no file.
    #[must_use]
    pub fn waste(&self) -> u64 {
        self.uncompressed.saturating_sub(self.referenced)
    }

    #[must_use]
    pub fn pays(&self) -> bool {
        self.waste() >= PAYS && self.waste().saturating_mul(5) >= self.uncompressed
    }
}

/// The folders of the database containers, from `docker inspect` lines
/// `image<TAB>source…`.
#[must_use]
pub fn database_folders(text: &str) -> Vec<String> {
    let mut found: Vec<String> = text
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(image, _)| crate::web::stacks::is_store_image(image))
        .flat_map(|(_, mounts)| mounts.split('\t'))
        .filter(|m| m.starts_with('/') && Path::new(m).extension().is_none_or(|e| e != "sock"))
        .map(str::to_owned)
        .collect();
    found.sort();
    found.dedup();
    found
}

/// What a run needs from the outside.
pub struct Tidy<'a> {
    pub runner: &'a dyn Runner,
    pub say: &'a dyn Fn(&str),
    /// Why the run has to stop for maintenance now.
    pub busy: &'a dyn Fn() -> Option<String>,
}

impl Tidy<'_> {
    /// Measures `named` (empty: the database folders) and `skipped`, rewrites
    /// what pays of the former, and returns the lines of the report.
    ///
    /// # Errors
    /// `compsize` or Docker cannot be asked.
    pub fn run(
        &self,
        named: &[String],
        skipped: &[String],
        dry: bool,
    ) -> Result<Vec<String>, String> {
        let named = if named.is_empty() {
            self.databases()?
        } else {
            named.to_vec()
        };
        let mut lines = Vec::new();
        let mut measured = 0;
        for (number, folder) in named.iter().enumerate() {
            (self.say)(&format!(
                "storage tidy: measuring {folder} ({} of {}).",
                number + 1,
                named.len()
            ));
            let Some(before) = self.measure(folder)? else {
                continue;
            };
            measured += 1;
            (self.say)(&format!(
                "storage tidy: {folder}: {} on disk, {} allocated but in no file.",
                borg_size(before.disk),
                borg_size(before.waste())
            ));
            if !before.pays() {
                continue;
            }
            if let Err(reason) = fits(self.runner, folder, before) {
                lines.push(format!(
                    "Tidy: {folder} wastes {}, but {reason}.",
                    borg_size(before.waste())
                ));
                continue;
            }
            if dry {
                (self.say)(&format!("A real run would now rewrite {folder}"));
                continue;
            }
            if let Some(reason) = (self.busy)() {
                (self.say)(&format!("storage tidy: stopped, {reason}."));
                break;
            }
            lines.push(self.rewrite(folder, before)?);
        }
        for folder in skipped.iter().filter(|f| !named.contains(f)) {
            if let Some(size) = self.measure(folder)?.filter(Size::pays) {
                lines.push(format!(
                    "Tidy: the defragmentation left out {folder}, which wastes {}.",
                    borg_size(size.waste())
                ));
            }
        }
        if lines.is_empty() && measured > 0 {
            lines.push(format!(
                "Tidy: measured {measured} folder(s); nothing to rewrite."
            ));
        }
        Ok(lines)
    }

    fn ask(&self, program: &str, args: &[&str], limit: Duration) -> Result<Output, String> {
        self.runner
            .run(&Command::new(program, args, limit))
            .map_err(|error| error.message().to_owned())
    }

    fn databases(&self) -> Result<Vec<String>, String> {
        let ids = self.ask("docker", &["ps", "-q"], ASK)?;
        if !ids.success() {
            return Err("docker ps failed".to_owned());
        }
        let ids: Vec<&str> = ids.stdout.split_whitespace().collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let format = "{{.Config.Image}}{{range .Mounts}}\t{{.Source}}{{end}}";
        let mut args = vec!["inspect", "--format", format];
        args.extend(ids);
        let out = self.ask("docker", &args, ASK)?;
        if !out.success() {
            return Err("docker inspect failed".to_owned());
        }
        Ok(database_folders(&out.stdout))
    }

    /// `None`: not on Btrfs, not there or empty.
    fn measure(&self, folder: &str) -> Result<Option<Size>, String> {
        let out = self.ask("compsize", &["-b", "--", folder], HUNG)?;
        if out.status_number() == 127 {
            return Err("compsize is missing (apt-get install btrfs-compsize)".to_owned());
        }
        Ok(out.success().then(|| Size::parse(&out.stdout)).flatten())
    }

    fn rewrite(&self, folder: &str, before: Size) -> Result<String, String> {
        let args = [
            "-c3",
            "btrfs",
            "filesystem",
            "defragment",
            "-r",
            "-czstd",
            folder,
        ];
        let mut command = Command::new("ionice", &args, HUNG);
        command.kill_after = Duration::from_mins(1);
        let out = self
            .runner
            .run(&command)
            .map_err(|error| error.message().to_owned())?;
        // A running program's file may be left as it is.
        if !out.success() {
            (self.say)(&format!(
                "storage tidy: not every file of {folder} could be rewritten."
            ));
        }
        let _ = self.ask("btrfs", &["filesystem", "sync", folder], ASK);
        let mut line = format!("Tidy: rewrote {folder}");
        if let Some(after) = self.measure(folder)? {
            let _ = write!(
                line,
                ": {} -> {} on disk",
                borg_size(before.disk),
                borg_size(after.disk)
            );
        }
        line.push_str("; snapshots keep the old blocks until they expire.");
        Ok(line)
    }
}

fn fits(runner: &dyn Runner, folder: &str, size: Size) -> Result<(), String> {
    let needed = size.uncompressed / 1024 + BESIDE_KIB;
    require_available_space(runner, Path::new(folder), needed, 0)
        .map_err(|_| "a new copy does not fit into what is free".to_owned())
}

/// Keeps the report for the nightly message.
///
/// # Errors
/// The file cannot be written.
pub fn keep(paths: &crate::paths::Paths, lines: &[String], now: i64) -> crate::error::Result<()> {
    let text = lines
        .iter()
        .fold(format!("{now}\n"), |all, line| all + line + "\n");
    crate::fsutil::write_atomic(&paths.state_dir().join(REPORT), text.as_bytes(), 0o600)
}

/// The lines of a report of the last day.
#[must_use]
pub fn fresh(paths: &crate::paths::Paths, now: i64) -> Vec<String> {
    let text = std::fs::read_to_string(paths.state_dir().join(REPORT)).unwrap_or_default();
    let mut lines = text.lines();
    let recent = lines
        .next()
        .and_then(|t| t.parse::<i64>().ok())
        .is_some_and(|at| (0..86_400).contains(&(now - at)));
    if recent {
        lines.map(str::to_owned).collect()
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::RoutedRunner;

    const COMPSIZE: &str = "Processed 10 files, 5 regular extents (5 refs), 0 inline.\nType       Perc     Disk Usage   Uncompressed Referenced\nTOTAL       99%     8000000000   8100000000   5000000000\nnone       100%     8000000000   8100000000   5000000000\n";

    #[test]
    fn the_total_of_compsize_says_what_is_wasted() {
        let size = Size::parse(COMPSIZE).unwrap();
        assert_eq!(size.waste(), 3_100_000_000);
        assert!(size.pays());
        assert_eq!(Size::parse("No files.\n"), None);
    }

    #[test]
    fn only_folders_of_databases_are_taken() {
        let text =
            "postgres:16\t/var/lib/docker/volumes/db/_data\nnginx\t/srv/www\nredis\t/run/x.sock\n";
        assert_eq!(database_folders(text), ["/var/lib/docker/volumes/db/_data"]);
    }

    #[test]
    fn a_folder_is_rewritten_only_where_it_pays() {
        let runner = RoutedRunner::new();
        runner.route("compsize -b -- /srv/full", Output::exited(0, COMPSIZE, ""));
        runner.route(
            "compsize -b -- /srv/tight",
            Output::exited(0, "TOTAL 100% 5000000000 5000000000 4900000000\n", ""),
        );
        runner.route(
            "df -Pk -- /srv/full",
            Output::exited(0, "h\nd 100000000 1 99999999 1% /srv\n", ""),
        );
        runner.route(
            "df -Pi -- /srv/full",
            Output::exited(0, "h\nd 0 0 0 - /srv\n", ""),
        );
        runner.route(
            "ionice -c3 btrfs filesystem defragment -r -czstd /srv/full",
            Output::exited(0, "", ""),
        );
        let say = |_: &str| {};
        let busy = || None;
        let tidy = Tidy {
            runner: &runner,
            say: &say,
            busy: &busy,
        };
        let folders = ["/srv/full".to_owned(), "/srv/tight".to_owned()];
        let lines = tidy.run(&folders, &[], false).unwrap();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].starts_with("Tidy: rewrote /srv/full"), "{lines:?}");
        let rewritten = runner
            .calls()
            .iter()
            .filter(|c| c.program == "ionice")
            .count();
        assert_eq!(rewritten, 1);
    }
}
