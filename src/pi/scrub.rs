//! `axiom storage scrub [--dry-run]`: the monthly Btrfs scrub of the
//! backup disk and its report.

/// The round of the scrub job: one line per file system, `running` or
/// `done` (V-737). It stays over a restart.
pub const ROUND: &str = "var/lib/offsite-scrub/round";
const SIGTERM: i32 = 15;

use super::{EXIT_BUSY, EXIT_UNDELIVERED, Pi, iec};
use crate::btrfs::{device_errors, device_stats_args};
use crate::exec::{Command, stopped_reason, tail_lines};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

const LIMIT: u64 = 86_400;
/// The repository of the copy is checked again after this many seconds: with
/// a scrub every month, every quarter (V-694).
const REPO_CHECK_AFTER: i64 = 80 * 86_400;
const REPO_CHECKED: &str = "var/lib/offsite-scrub/repo-checked";
/// The throwaway writable snapshot the check runs on, at the top of the disk.
const REPO_CHECK_SNAPSHOT: &str = "@repo-check";
const BTRFS: u64 = 600;
const MAX_FILES: usize = 10;
/// Why the repository of the copy is not known to be sound.
enum Repo {
    Unchecked(String),
    Damaged(String),
}

const COUNTERS: [&str; 7] = [
    "read_errors",
    "csum_errors",
    "verify_errors",
    "super_errors",
    "malloc_errors",
    "uncorrectable_errors",
    "unverified_errors",
];

/// V-761: how far the scrub of each Btrfs that runs now is, in the words
/// of `btrfs scrub status`.
#[must_use]
pub fn how_far(runner: &dyn crate::exec::Runner) -> Vec<String> {
    let mut lines = Vec::new();
    for fs in crate::btrfs::file_systems(runner, None).unwrap_or_default() {
        let command = Command::new(
            "btrfs",
            &["scrub", "status", &fs.mount],
            std::time::Duration::from_secs(20),
        );
        let Ok(out) = runner.run(&command) else {
            continue;
        };
        if !out.success() || !out.stdout.contains("running") {
            continue;
        }
        for line in out.stdout.lines() {
            let line = line.trim();
            if line.starts_with("Time left:") || line.starts_with("Bytes scrubbed:") {
                lines.push(format!("{}: {line}", fs.mount));
            }
        }
    }
    lines
}

/// The numbers of `btrfs scrub status -R`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub state: String,
    pub values: BTreeMap<String, u64>,
    /// The output as `btrfs` printed it (shown by `--dry-run`).
    pub raw: String,
}

impl Status {
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut status = Self {
            raw: text.trim_end().to_owned(),
            ..Self::default()
        };
        for line in text.lines() {
            let line = line.trim();
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim();
            if key == "Status" {
                value.clone_into(&mut status.state);
            } else if let Ok(number) = value.parse::<u64>() {
                status.values.insert(key.to_owned(), number);
            }
        }
        status
    }

    /// All counters the verdict rests on are present: a missing one would
    /// count as 0 and make a changed format look like a clean scrub.
    fn complete(&self) -> bool {
        COUNTERS
            .iter()
            .chain(&[
                "corrected_errors",
                "data_bytes_scrubbed",
                "tree_bytes_scrubbed",
            ])
            .all(|key| self.values.contains_key(*key))
    }

    fn get(&self, key: &str) -> u64 {
        self.values.get(key).copied().unwrap_or(0)
    }

    /// Errors that remain after the repairs: `(read + csum + verify -
    /// corrected)` (not below zero) plus the others. Not the super blocks: they
    /// never count as corrected, and the kernel writes them anew with the next
    /// commit; a disk that was away always has an old one.
    #[must_use]
    pub fn hard_errors(&self) -> u64 {
        let soft = self.get("read_errors") + self.get("csum_errors") + self.get("verify_errors");
        soft.saturating_sub(self.get("corrected_errors"))
            + self.get("malloc_errors")
            + self.get("uncorrectable_errors")
            + self.get("unverified_errors")
    }

    #[must_use]
    pub fn scrubbed_bytes(&self) -> u64 {
        self.get("data_bytes_scrubbed") + self.get("tree_bytes_scrubbed")
    }

    fn counters(&self) -> String {
        COUNTERS
            .iter()
            .map(|c| format!("{c}={}", self.get(c)))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// File names from kernel lines `BTRFS (warning|error) … (path: …)`.
#[must_use]
pub fn affected_files(dmesg: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for line in dmesg.lines() {
        if !(line.contains("BTRFS warning")
            || line.contains("BTRFS error")
            || line.contains("BTRFS: warning")
            || line.contains("BTRFS: error"))
        {
            continue;
        }
        if let Some(start) = line.find("(path: ") {
            let rest = &line[start + 7..];
            if let Some(end) = rest.rfind(')') {
                let path = rest[..end].to_owned();
                if !path.is_empty() && !found.contains(&path) {
                    found.push(path);
                }
            }
        }
    }
    found.truncate(MAX_FILES);
    found
}

impl Pi<'_> {
    fn scrub_status(&self) -> Option<Status> {
        let mount = self.mount().display().to_string();
        self.text("btrfs", &["scrub", "status", "-R", &mount], BTRFS)
            .map(|t| Status::parse(&t))
    }

    /// `borg check --repository-only` on a writable snapshot of the newest
    /// good copy, when due (V-694). It needs no passphrase. `None`: not due
    /// or nothing to check.
    fn repository_check(&self) -> Option<Result<(), Repo>> {
        let stamp = self.at(REPO_CHECKED);
        let now = (self.clock)();
        let last = std::fs::read_to_string(&stamp)
            .ok()
            .and_then(|t| t.trim().parse::<i64>().ok());
        if last.is_some_and(|last| (0..REPO_CHECK_AFTER).contains(&(now - last))) {
            return None;
        }
        let (good, _) = self.valid_snapshots();
        let newest = good.iter().rfind(|s| !s.stale)?;
        let from = self
            .snapshots_dir()
            .join(&newest.name)
            .display()
            .to_string();
        let work = self.mount().join(REPO_CHECK_SNAPSHOT);
        let to = work.display().to_string();
        let remove = || {
            if std::fs::symlink_metadata(&work).is_ok() {
                let _ = self.btrfs(&["subvolume", "delete", &to]);
            }
        };
        remove();
        if !self
            .btrfs(&["subvolume", "snapshot", &from, &to])
            .is_some_and(|o| o.success())
        {
            return Some(Err(Repo::Unchecked(
                "the repository was not checked: no snapshot for it could be made".to_owned(),
            )));
        }
        self.step("borg check of the copy's repository (this can take hours)");
        let result = self.check_repositories(&work);
        remove();
        if let Some(folder) = stamp.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        if result.is_ok()
            && let Err(error) =
                crate::fsutil::write_atomic(&stamp, format!("{now}\n").as_bytes(), 0o600)
        {
            (self.say)(&format!(
                "offsite-scrub: the check cannot be noted: {error}"
            ));
        }
        Some(result)
    }

    fn check_repositories(&self, work: &Path) -> Result<(), Repo> {
        let mut found = 0;
        for entry in std::fs::read_dir(work).into_iter().flatten().flatten() {
            let repository = entry.path().join("borg");
            if !repository.join("config").is_file() {
                continue;
            }
            found += 1;
            // Locks that came with the copy; nobody else uses this one.
            let _ = std::fs::remove_dir_all(repository.join("lock.exclusive"));
            let _ = std::fs::remove_file(repository.join("lock.roster"));
            let path = repository.display().to_string();
            let mut command = Command::new(
                "ionice",
                &["-c3", "borg", "check", "--repository-only", &path],
                Duration::from_secs(LIMIT),
            )
            .env("BORG_RELOCATED_REPO_ACCESS_IS_OK", "yes");
            command.kill_after = Duration::from_mins(1);
            let out = self.runner.run(&command).map_err(|error| {
                Repo::Unchecked(format!(
                    "the repository was not checked: {}",
                    error.message()
                ))
            })?;
            // 127: borg is not there.
            if out.status_number() == 127 {
                return Err(Repo::Unchecked(
                    "the repository was not checked: borg is missing (apt-get install borgbackup)"
                        .to_owned(),
                ));
            }
            if stopped_reason(Duration::from_secs(LIMIT), &out).is_some() {
                return Err(Repo::Unchecked(
                    "the repository check took over a day and was stopped".to_owned(),
                ));
            }
            if !out.success() {
                return Err(Repo::Damaged(tail_lines(&out.combined(), 8)));
            }
        }
        if found == 0 {
            return Err(Repo::Unchecked(
                "the repository was not checked: the copy holds none".to_owned(),
            ));
        }
        Ok(())
    }

    fn deliver_scrub(&self, message: &str, code: i32) -> i32 {
        if (self.send)(message) {
            return code;
        }
        let _ = self.keep_evidence(
            "var/lib/offsite-scrub",
            "scrub-undelivered",
            &format!("reason: the report could not be delivered (result status {EXIT_UNDELIVERED})\n\n{message}\n"),
        );
        (self.say)("offsite-scrub: the report could not be delivered.");
        EXIT_UNDELIVERED
    }

    fn scrub_failed(&self, reason: &str, output: &str) -> i32 {
        let mut message = format!("⚠️ Offsite scrub FAILED: {reason}");
        let mount = self.mount().display().to_string();
        let evidence = format!(
            "reason: {reason}\n\n{message}\n\n== output\n{}\n== scrub status\n{}\n== dmesg\n{}\n",
            tail_lines(output, 80),
            self.text("btrfs", &["scrub", "status", "-R", &mount], BTRFS)
                .unwrap_or_default(),
            tail_lines(&self.text("dmesg", &[], 30).unwrap_or_default(), 80),
        );
        if let Some(file) = self.keep_evidence("var/lib/offsite-scrub", "scrub", &evidence) {
            // The output of the tool stays in the file (V-189).
            let _ = write!(message, "\nEvidence: {}", file.display());
        }
        let code = self.deliver_scrub(&message, 1);
        (self.say)(&message);
        code
    }

    /// The scrub; the process exit status.
    #[must_use]
    pub fn scrub(&self, args: &[&str]) -> i32 {
        self.scrub_run(args, false)
    }

    /// The scrub of one file system in the round of the job (V-737): what a
    /// restart cut off goes on with `btrfs scrub resume`, what the round had
    /// finished is left out. [`end_round`](Self::end_round) closes it.
    #[must_use]
    pub fn scrub_in_round(&self, args: &[&str]) -> i32 {
        if !args.is_empty() {
            return self.scrub_and_balance(args);
        }
        let mount = self.mount().display().to_string();
        let mut round = self.round();
        let before = round.iter().position(|(_, m)| *m == mount);
        if before.is_some_and(|at| round[at].0 == "done") {
            (self.say)(&format!(
                "offsite-scrub: {mount} was checked before the restart."
            ));
            return 0;
        }
        let at = before.unwrap_or_else(|| {
            round.push(("running".to_owned(), mount.clone()));
            round.len() - 1
        });
        self.keep_round(&round);
        let code = self.scrub_run(args, before.is_some());
        // A shutdown leaves the mark, and the tick starts the job again.
        if crate::signals::pending() == Some(SIGTERM) {
            return code;
        }
        if code != EXIT_BUSY {
            "done".clone_into(&mut round[at].0);
            self.keep_round(&round);
        }
        if code == 0 && self.balance(false) == EXIT_BUSY {
            (self.say)("offsite-scrub: another run is active; no balance now.");
        }
        code
    }

    /// Every file system had its turn: the next run starts a new round. A
    /// shutdown or a scrub that is still to do keeps it.
    pub fn end_round(&self) {
        if crate::signals::pending() != Some(SIGTERM)
            && self.round().iter().all(|(state, _)| state == "done")
        {
            let _ = std::fs::remove_file(self.at(ROUND));
        }
    }

    fn round(&self) -> Vec<(String, String)> {
        std::fs::read_to_string(self.at(ROUND))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.split_once(' '))
            .map(|(state, mount)| (state.to_owned(), mount.to_owned()))
            .collect()
    }

    fn keep_round(&self, round: &[(String, String)]) {
        let text = round.iter().fold(String::new(), |all, (state, mount)| {
            all + state + " " + mount + "\n"
        });
        let file = self.at(ROUND);
        let kept = file
            .parent()
            .is_some_and(|dir| std::fs::create_dir_all(dir).is_ok())
            && crate::fsutil::write_atomic(&file, text.as_bytes(), 0o600).is_ok();
        if !kept {
            (self.say)("offsite-scrub: the round cannot be noted; a restart starts it anew.");
        }
    }

    #[allow(clippy::too_many_lines)]
    fn scrub_run(&self, args: &[&str], cut_off: bool) -> i32 {
        let mount = self.mount_text();
        let dry = match args {
            [] => false,
            ["--dry-run"] => true,
            [other, ..] => {
                (self.say)(&format!(
                    "offsite-scrub: unknown option {other} (only --dry-run)."
                ));
                return 2;
            }
        };
        let _lock = match self.lock("offsite-scrub") {
            Ok(Some(lock)) => lock,
            Ok(None) => {
                (self.say)("offsite-scrub: another run is still active; this start does nothing.");
                return EXIT_BUSY;
            }
            // A lock that cannot be taken at all is a failure, not "busy".
            Err(error) if dry => {
                (self.say)(&format!("offsite-scrub: {}", error.message()));
                return 2;
            }
            Err(error) => return self.scrub_failed(error.message(), ""),
        };
        if !self.ensure_mounted() {
            if dry {
                (self.say)(&format!("offsite-scrub: {mount} is not mounted."));
                return 2;
            }
            return self.scrub_failed(&format!("the backup disk is not mounted at {mount}."), "");
        }
        if !self.is_btrfs() {
            if dry {
                (self.say)(&format!(
                    "offsite-scrub: {mount} is not a Btrfs file system."
                ));
                return 2;
            }
            return self.scrub_failed(&format!("{mount} is not a Btrfs file system."), "");
        }
        let mount = self.mount().display().to_string();
        if !dry {
            self.step(&format!("{mount} is mounted and Btrfs"));
        }
        let before = self.scrub_status();
        if before.as_ref().is_some_and(|s| s.state == "running") {
            (self.say)("offsite-scrub: a scrub is already running; this start does nothing.");
            return EXIT_BUSY;
        }
        let devices = self
            .text("btrfs", &device_stats_args(&mount), BTRFS)
            .and_then(|t| device_errors(&t).ok());
        if dry {
            (self.say)("offsite-scrub: dry run, no scrub is started and no message is sent.");
            (self.say)(&format!("Backup volume: {mount} (btrfs)"));
            (self.say)("Last scrub status:");
            (self.say)(&before.map_or_else(|| "unreadable".to_owned(), |s| s.raw));
            (self.say)(&format!(
                "Device error counters (sum): {}",
                devices.map_or_else(|| "unreadable".to_owned(), |n| n.to_string())
            ));
            return 0;
        }
        let started = (self.clock)();
        let resume = cut_off
            && before
                .as_ref()
                .is_some_and(|s| s.state == "aborted" || s.state == "interrupted");
        let verb = if resume { "resume" } else { "start" };
        self.step(if resume {
            "the scrub that was cut off goes on (this can take hours)"
        } else {
            "scrub started; it runs until every block is checked (this can take hours)"
        });
        let mut command = Command::new(
            "ionice",
            &["-c3", "btrfs", "scrub", verb, "-B", "-R", &mount],
            Duration::from_secs(LIMIT),
        );
        command.kill_after = Duration::from_mins(1);
        let Ok(out) = self.runner.run(&command) else {
            return self.scrub_failed("btrfs scrub could not be started.", "");
        };
        let output = out.combined();
        let status_code = out.status_number();
        if crate::signals::pending() == Some(SIGTERM) {
            (self.say)("offsite-scrub: cut off by a shutdown; it goes on after the restart.");
            crate::notify::note_known_failure();
            return status_code.max(1);
        }
        if stopped_reason(Duration::from_secs(LIMIT), &out).is_some() {
            let _ = self.run("btrfs", &["scrub", "cancel", &mount], BTRFS);
            return self.scrub_failed(
                &format!("the scrub exceeded {LIMIT}s and was stopped. Nothing is known about the unchecked part."),
                &output,
            );
        }
        if status_code != 0 && status_code != 3 {
            return self.scrub_failed(
                &format!("btrfs scrub start ended with status {status_code}."),
                &output,
            );
        }
        let Some(status) = self.scrub_status().filter(|s| s.state == "finished") else {
            return self.scrub_failed(
                "btrfs scrub status does not report a finished scrub.",
                &output,
            );
        };
        if !status.complete() {
            return self.scrub_failed(
                "btrfs scrub status lacks error counters (format changed?); the scrub result is unknown.",
                &output,
            );
        }
        self.step(&format!("scrub finished: {}", status.counters()));
        let hard = status.hard_errors();
        if status_code == 3 && hard == 0 {
            return self.scrub_failed(
                "btrfs scrub start ended with status 3 (uncorrectable errors), but the counters show none.",
                &output,
            );
        }
        let after = self
            .text("btrfs", &device_stats_args(&mount), BTRFS)
            .and_then(|t| device_errors(&t).ok());
        let duration = crate::timefmt::duration((self.clock)() - started);
        let size = iec(status.scrubbed_bytes());
        let disk = self.disk_summary().unwrap_or_default();
        if hard > 0 {
            let files = affected_files(&self.text("dmesg", &[], 30).unwrap_or_default());
            let mut message = format!(
                "❌ Offsite scrub FOUND ERRORS: {}\nChecked {size} in {duration} · {disk}\n",
                status.counters()
            );
            if files.is_empty() {
                message.push_str("No affected file names in the kernel log (see dmesg and btrfs scrub status -R).\n");
            } else {
                message.push_str("Affected files (kernel log, up to 10):\n");
                for file in &files {
                    let _ = writeln!(message, "• {file}");
                }
            }
            message.push_str("Repair: delete the affected file in @backup; the next pull fetches it from the server. Older snapshots keep the bad block until retention removes them (docs: Notfall Offsite).");
            let _ = self.keep_evidence("var/lib/offsite-scrub", "scrub", &message);
            let code = self.deliver_scrub(&message, 1);
            (self.say)(&message);
            return code;
        }
        let mut warnings = Vec::new();
        if status.get("corrected_errors") > 0 {
            warnings.push(format!(
                "{} errors were corrected",
                status.get("corrected_errors")
            ));
        }
        if status.get("super_errors") > 0 {
            warnings.push(format!(
                "{} super blocks were damaged or old (Btrfs writes them anew)",
                status.get("super_errors")
            ));
        }
        match after {
            None => warnings.push("the device error counters cannot be read".to_owned()),
            Some(n) if n > 0 => warnings.push(format!("the device error counters are at {n}")),
            Some(_) => {}
        }
        let mut summary = format!("Checked {size} in {duration} · {disk} · 0 errors");
        match self.repository_check() {
            None => {}
            Some(Ok(())) => summary.push_str("\nThe Borg repository of the copy is sound."),
            Some(Err(Repo::Unchecked(reason))) => warnings.push(reason),
            Some(Err(Repo::Damaged(output))) => {
                let message = format!(
                    "❌ Offsite repository check FAILED\nborg check found the copy of the repository damaged, though the disk reads it without errors. Check the repository on the server (borg check), then pull again.\n{output}"
                );
                let _ = self.keep_evidence("var/lib/offsite-scrub", "repo-check", &message);
                let code = self.deliver_scrub(&message, 1);
                (self.say)(&message);
                return code;
            }
        }
        if warnings.is_empty() {
            return self.deliver_scrub(&format!("✅ Offsite scrub OK\n{summary}"), 0);
        }
        let message = format!(
            "⚠️ Offsite scrub OK, but {}\n{summary}",
            warnings.join(", ")
        );
        let _ = self.keep_evidence("var/lib/offsite-scrub", "scrub", &message);
        self.deliver_scrub(&message, 0)
    }
}

#[cfg(test)]
mod tests;
