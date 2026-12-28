//! `axiom backup check [--full|--quick]`: the weekly integrity check of the
//! Borg repository, with a restore sample after a successful check.
//!
//! The check holds the exclusive repository lock. A check that cannot run (repository busy, AIO active, mount missing) is recorded
//! as `deferred`, reported and never counts as a success.

use crate::aio::State;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::exec::{Command, LogOptions, Output, run_or_stop, stopped_reason, tail_lines};
use crate::fsutil::write_atomic;
use crate::job::Env;
use crate::lock::{Locks, Mode as LockMode};
use crate::notify::{Level, Why};
use crate::record::Evidence;
use serde_json::json;
use std::fmt::Write as _;
use std::sync::mpsc;
use std::time::Duration;

/// Counts the weekly checks in a row that found the repository busy.
const DEFERRED_KEY: &str = "borg-check-deferred";

/// The lock and state name of the one repository (V-121).
pub const REPOSITORY: &str = "aio-borg";
/// A check waits for a busy repository or AIO as long as it takes: a backup
/// that lasts longer must not make the check give up.
const WAIT_ATTEMPTS: u32 = u32::MAX;
const WAIT_DELAY: Duration = Duration::from_mins(1);
const QUICK_TIMEOUT: Duration = Duration::from_hours(8);
const FULL_TIMEOUT: Duration = Duration::from_hours(72);
/// One alert when the data verification still runs after a day.
pub const FULL_WARN_AFTER: Duration = Duration::from_hours(24);
const DETAIL_LINES: usize = 40;
const SAMPLE_TIMEOUT: Duration = Duration::from_mins(15);
const SAMPLE_MAX_BYTES: u64 = 1_048_576;
/// At most this many suitable files are looked at; the sample is drawn from
/// all of them (not from the first few), so over the days every part of the
/// archive can be read (V-063).
const SAMPLE_SCAN_LIMIT: u32 = 2_000_000;
const NOTE_EVERY: i64 = 300;
/// Regular file (a mode of ten characters starting with `-`), exactly three
/// tab-separated fields, size 1 to `max`, no control character in the path.
/// One of them is drawn evenly (reservoir sampling, seeded with the day, so
/// the same day gives the same file; a small generator of its own, because
/// the `srand` of `mawk` is not reproducible); after `limit` suitable files awk stops.
const SAMPLE_AWK: &str = r#"BEGIN { state = seed % 2147483646 + 1 }
length($1) == 10 && $1 ~ /^-[-rwxsStT]+$/ && NF == 3 && $2 + 0 >= 1 && $2 + 0 <= max && $3 !~ /[[:cntrl:]]/ { n++; state = state * 48271 % 2147483647; if (state / 2147483647 * n < 1) { size = $2; path = $3 } if (n >= limit) exit 3 }
END { if (n > 0) print size "\t" path }"#;
/// Lists the files of an archive; awk stops after enough candidates and Borg
/// may then die of the closed pipe, which is fine.
const SAMPLE_LIST: &str = r#"borg list --format "{mode}{TAB}{size}{TAB}{path}{NUL}" "$1" 2>/dev/null | tr "\0\n" "\n\001" | awk -F"\t" -v max="$2" -v limit="$3" -v seed="$4" "$5"
s=("${PIPESTATUS[@]}"); b=${s[0]}; a=${s[2]}
[ "$a" -eq 3 ] && exit 0
[ "$a" -eq 0 ] || exit "$a"
exit "$b""#;

/// How thorough a check is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    /// `borg check --verify-data`: reads and decrypts everything.
    Full,
    /// `borg check --repository-only`.
    Quick,
}

impl Depth {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Quick => "quick",
        }
    }

    /// Data verification in the first week of January, April, July and
    /// October, otherwise only the repository structure.
    #[must_use]
    pub fn for_date(date: jiff::civil::Date) -> Self {
        if date.day() <= 7 && date.month() % 3 == 1 {
            Self::Full
        } else {
            Self::Quick
        }
    }
}

/// The settings of the check.
#[derive(Clone, Debug)]
pub struct Settings {
    pub repository: String,
    pub passphrase: String,
    pub restore_sample: bool,
    pub backup_mount: std::path::PathBuf,
}

impl Settings {
    /// Reads the repositories and passphrases; `BORG_REPO` and
    /// `BORG_PASSPHRASE` are required.
    ///
    /// # Errors
    /// A required setting is missing.
    pub fn from_config(config: &Config, paths: &crate::paths::Paths) -> Result<Self> {
        let backup_mount = paths.backup_mount();
        let need = |key: &str| {
            config
                .text(key)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| Error::config(format!("{key} is not set.")))
        };
        Ok(Self {
            repository: need("BORG_REPO")?.trim_end_matches('/').to_owned(),
            passphrase: need("BORG_PASSPHRASE")?,
            restore_sample: config.flag("BORG_RESTORE_SAMPLE").unwrap_or(true),
            backup_mount,
        })
    }

    pub(crate) fn repository_for(&self, id: &str) -> Option<&str> {
        (id == REPOSITORY).then_some(self.repository.as_str())
    }

    pub(crate) fn passphrase_for(&self, _id: &str) -> &str {
        &self.passphrase
    }
}

/// Where the repository is: `BORG_REPO`, shared by AXIOM and AIO (V-122).
#[must_use]
pub fn repository(config: &Config) -> String {
    config
        .text("BORG_REPO")
        .unwrap_or_default()
        .trim_end_matches('/')
        .to_owned()
}

/// The folder on the backup disk that holds the repository
/// (`<mount>/<folder>/borg`); the default folder if the path has another shape.
#[must_use]
pub fn aio_folder(config: &Config, paths: &crate::paths::Paths) -> String {
    let repository = repository(config);
    std::path::Path::new(&repository)
        .strip_prefix(paths.backup_mount())
        .ok()
        .filter(|rest| rest.components().count() == 2)
        .and_then(|rest| rest.components().next())
        .map_or_else(
            || crate::offsite::DEFAULT_AIO_FOLDER.to_owned(),
            |c| c.as_os_str().to_string_lossy().into_owned(),
        )
}

/// The warning for a leftover of the old operation with two repositories
/// (V-122): `AIO_BORG_REPO` is gone, the key is ignored.
#[must_use]
pub fn old_keys_warning(config: &Config) -> Option<String> {
    let set = |key: &str| config.text(key).is_some_and(|v| !v.is_empty());
    (set("AIO_BORG_REPO") || set("AIO_BORG_PASSPHRASE")).then(|| {
        "AIO_BORG_REPO / AIO_BORG_PASSPHRASE are no longer used (one repository, BORG_REPO): delete the lines from the configuration.".to_owned()
    })
}

/// The configured repository as `(id, path)`.
#[must_use]
pub fn configured_repositories(config: &Config) -> Vec<(&'static str, String)> {
    vec![(REPOSITORY, repository(config))]
}

/// How one repository ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Ok,
    Failed,
    Deferred,
    /// Stopped by a signal (Ctrl+C, SIGTERM): no result, incident or alert (V-158).
    Interrupted,
}

impl Verdict {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Failed => "failed",
            Self::Deferred => "deferred",
            Self::Interrupted => "interrupted",
        }
    }
}

/// The restore sample of a repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sample {
    Ok,
    Failed,
    Skipped,
    Off,
}

impl Sample {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
            Self::Off => "off",
        }
    }
}

/// The result of one repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub verdict: Verdict,
    pub reason: String,
    pub exit_status: i32,
    pub sample: Sample,
}

/// What the check needs from the outside world.
pub struct BorgCheck<'a> {
    pub env: &'a Env<'a>,
    pub settings: &'a Settings,
    pub locks: &'a Locks,
    pub sleep: &'a dyn Fn(Duration),
    /// Seconds since the epoch, read again each time.
    pub clock: &'a dyn Fn() -> i64,
    /// How many times a busy repository or AIO is retried.
    pub attempts: u32,
    /// After this long the data verification triggers one alert.
    pub warn_after: Duration,
}

impl<'a> BorgCheck<'a> {
    #[must_use]
    pub fn new(
        env: &'a Env<'a>,
        settings: &'a Settings,
        locks: &'a Locks,
        sleep: &'a dyn Fn(Duration),
        clock: &'a dyn Fn() -> i64,
    ) -> Self {
        Self {
            env,
            settings,
            locks,
            sleep,
            clock,
            attempts: WAIT_ATTEMPTS,
            warn_after: FULL_WARN_AFTER,
        }
    }

    /// Marks the full check as running and tells the info room how long it
    /// is expected to take (the last full check's time, else a day).
    fn announce_full(&self, id: &str) -> Option<crate::repohold::Guard<'_>> {
        let env = self.env;
        let last = std::fs::read_to_string(env.paths.state_dir().join(format!("borg-check-{id}")))
            .ok()
            .and_then(|text| {
                let field = |key: &str| {
                    text.lines()
                        .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
                        .map(str::to_owned)
                };
                (field("mode")? == "full").then_some(())?;
                let (start, end) = (
                    field("started_at")?.parse::<i64>().ok()?,
                    field("finished_at")?.parse::<i64>().ok()?,
                );
                (end > start).then_some(end - start)
            })
            .unwrap_or(86_400);
        let guard = crate::repohold::begin(env.paths, self.clock, last);
        let until = crate::repohold::reason(env.paths, &env.zone)
            .unwrap_or_else(|| "a full repository check is running".to_owned());
        env.notify.notify(
            Level::Info,
            "AXIOM Borg data verification started",
            &format!(
                "Backups, updates and the offsite pull pause until it ends; the night catches up afterwards ({until})."
            ),
            None,
        );
        guard
    }

    fn borg(&self, id: &str, seconds: Duration, args: &[&str]) -> Command {
        Command::new("borg", args, seconds)
            .env("BORG_REPO", self.settings.repository_for(id).unwrap_or(""))
            // a renamed repository folder is a documented operation (V-132)
            .env("BORG_RELOCATED_REPO_ACCESS_IS_OK", "yes")
            .env("BORG_PASSPHRASE", self.settings.passphrase_for(id))
    }

    fn run(&self, command: &Command) -> Output {
        run_or_stop(
            self.env.runner,
            self.env.logger,
            command,
            LogOptions::default(),
        )
    }

    /// Runs `command`; for a full check an alert goes out if it still runs
    /// after `warn_after`.
    fn run_watched(&self, id: &str, command: &Command, watch: bool) -> Output {
        let name = format!("borg-check-{id}");
        let extra = String::new;
        let spec = crate::progress::Spec {
            name: &name,
            interval: crate::progress::INTERVAL,
            stall_after: crate::progress::STALL_AFTER,
            extra: &extra,
        };
        // V-171: every check shows its progress and alerts when nothing moves.
        crate::progress::watch(self.env, &spec, || self.run_warned(command, watch))
    }

    fn run_warned(&self, command: &Command, watch: bool) -> Output {
        if !watch || self.warn_after.is_zero() {
            return self.run(command);
        }
        let (done, wait) = mpsc::channel::<()>();
        let notify = self.env.notify;
        let warn_after = self.warn_after;
        let limit = command.timeout.as_secs();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                if wait.recv_timeout(warn_after) == Err(mpsc::RecvTimeoutError::Timeout) {
                    let hours = warn_after.as_secs() / 3600;
                    notify.notify(
                        // Nothing to do (V-230); a standstill alerts (V-171).
                        Level::Info,
                        "AXIOM: borg is taking very long",
                        &format!("It has been running for more than {hours} hours; the time limit is {} hours. Nothing needs to be done unless it ends in an error.", limit / 3600),
                        None,
                    );
                }
            });
            let out = self.run(command);
            let _ = done.send(());
            out
        })
    }

    /// Waits for the exclusive repository lock until it is free.
    fn acquire(&self, id: &str) -> Result<Option<crate::lock::Lock>> {
        for attempt in 1..=self.attempts {
            if let Some(lock) = self.locks.repository(id, LockMode::Exclusive)? {
                return Ok(Some(lock));
            }
            if attempt < self.attempts {
                (self.sleep)(WAIT_DELAY);
            }
        }
        Ok(None)
    }

    /// Nextcloud AIO writes to its repository on its own schedule: wait while
    /// it is busy or cannot be judged; refuse during a restore.
    fn wait_for_aio(&self) -> std::result::Result<(), String> {
        let mut last_note: Option<i64> = None;
        for attempt in 1..=self.attempts {
            let found = self.env.inspect_aio();
            match found.state {
                State::Busy | State::Unknown => {
                    let now = (self.clock)();
                    if last_note.is_none_or(|t| now - t >= NOTE_EVERY) {
                        last_note = Some(now);
                        self.env.logger.info(&format!(
                            "Borg check waits for Nextcloud AIO (state: {}), attempt {attempt}, {}s apart.",
                            found.state,
                            WAIT_DELAY.as_secs()
                        ));
                    }
                }
                State::Restore => return Err("Nextcloud AIO is restoring a backup".to_owned()),
                _ => return Ok(()),
            }
            if attempt < self.attempts {
                (self.sleep)(WAIT_DELAY);
            }
        }
        Err(
            "Nextcloud AIO stayed busy or could not be judged for the whole waiting time"
                .to_owned(),
        )
    }

    fn evidence(
        &self,
        id: &str,
        depth: Depth,
        status: i32,
        reason: &str,
        output: &str,
    ) -> Evidence {
        let env = self.env;
        let mut evidence = Evidence::begin(
            &format!("Borg check ({}) of {id} failed: {reason}", depth.as_str()),
            env.logger.run_id().as_str(),
        );
        evidence.add_text("borg exit status", &status.to_string());
        evidence.add_text("borg check output", &tail_lines(output, 300));
        let mount = self.settings.backup_mount.display().to_string();
        evidence.add_command(
            env.runner,
            "backup volume",
            Duration::from_secs(15),
            &["df", "-h", &mount],
        );
        evidence.add_command(
            env.runner,
            "docker ps -a",
            Duration::from_secs(15),
            &["docker", "ps", "-a", "--format", "{{.Names}} {{.Status}}"],
        );
        evidence
    }

    /// After a successful check one small file of the newest archive is
    /// really restored and compared by checksum. The day number picks the
    /// file, so over the weeks different parts of the repository are read.
    #[allow(clippy::too_many_lines)]
    fn restore_sample(&self, id: &str) -> (Sample, String) {
        if !self.settings.restore_sample {
            return (Sample::Off, String::new());
        }
        let env = self.env;
        let run_dir = env.paths.run_dir();
        // Leftovers of a sample killed in the middle.
        if let Ok(entries) = std::fs::read_dir(&run_dir) {
            for entry in entries.flatten() {
                let old = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age > Duration::from_hours(3));
                if entry.file_name().to_string_lossy().starts_with(".sample.")
                    && entry.path().is_dir()
                    && old
                {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }
        let listed = self.run(&self.borg(id, SAMPLE_TIMEOUT, &["list", "--json", "--last", "60"]));
        if !listed.success() {
            return (
                Sample::Failed,
                format!("the newest archive of {id} could not be listed"),
            );
        }
        let archive = match sample_archive(&listed.stdout, (self.clock)() / 86_400) {
            Ok(name) => name,
            Err(reason) => {
                return (
                    Sample::Failed,
                    format!(
                        "the archive list of {id} has an unknown format ({reason}); update AXIOM or Borg"
                    ),
                );
            }
        };
        if archive.is_empty() {
            return (
                Sample::Skipped,
                format!("{id} has no archive to take a sample from"),
            );
        }
        let reference = format!("::{archive}");
        let max = SAMPLE_MAX_BYTES.to_string();
        let limit = SAMPLE_SCAN_LIMIT.to_string();
        let seed = ((self.clock)() / 86_400).to_string();
        let files = files_command(self, id, &reference, &[&max, &limit, &seed]);
        let listing = self.run(&files);
        if !listing.success() {
            return (
                Sample::Failed,
                format!("the files of the newest archive of {id} could not be listed"),
            );
        }
        let lines: Vec<&str> = listing.stdout.lines().filter(|l| !l.is_empty()).collect();
        if lines.is_empty() {
            return (
                Sample::Skipped,
                format!(
                    "the newest archive of {id} holds no regular file up to {SAMPLE_MAX_BYTES} bytes"
                ),
            );
        }
        let day = (self.clock)() / 86_400;
        let index = usize::try_from(day).unwrap_or(0) % lines.len();
        let line = lines[index];
        let (size, path) = line.split_once('\t').unwrap_or(("", ""));
        let Ok(size) = size.parse::<u64>() else {
            return (
                Sample::Failed,
                format!("the file list of {id} was not understood"),
            );
        };
        if path.is_empty() {
            return (
                Sample::Failed,
                format!("the file list of {id} was not understood"),
            );
        }
        let Some(directory) = SampleDir::create(&run_dir) else {
            return (
                Sample::Skipped,
                "no temporary directory for the restore sample".to_owned(),
            );
        };
        let extract = self
            .borg(id, SAMPLE_TIMEOUT, &["extract", &reference, path])
            .cwd(directory.path());
        if !self.run(&extract).success() {
            return (
                Sample::Failed,
                format!("restoring a sample file from the newest archive of {id} failed"),
            );
        }
        let extracted = directory.path().join(path);
        let regular = std::fs::symlink_metadata(&extracted).is_ok_and(|m| m.file_type().is_file());
        if !regular {
            return (
                Sample::Failed,
                format!("the restored sample file of {id} is missing"),
            );
        }
        let actual = std::fs::metadata(&extracted).map_or(0, |m| m.len());
        let shown = extracted.display().to_string();
        let hash = self
            .env
            .runner
            .run(&Command::new(
                "sha256sum",
                &["--", &shown],
                Duration::from_mins(5),
            ))
            .ok()
            .filter(Output::success)
            .and_then(|o| o.stdout.split_whitespace().next().map(str::to_owned))
            .unwrap_or_default();
        drop(directory);
        if actual != size {
            return (
                Sample::Failed,
                format!(
                    "the restored sample file of {id} has {actual} bytes, the archive lists {size}"
                ),
            );
        }
        let checksum = self.run(&self.borg(
            id,
            SAMPLE_TIMEOUT,
            &["list", "--format", "{sha256}{NL}", &reference, path],
        ));
        if !checksum.success() {
            return (
                Sample::Failed,
                format!("the reference checksum of the sample file of {id} could not be read"),
            );
        }
        let expected = checksum.stdout.lines().next().unwrap_or("");
        let valid =
            hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if !valid || hash != expected {
            return (
                Sample::Failed,
                format!(
                    "the restored sample file of {id} does not match the checksum of the archive"
                ),
            );
        }
        (
            Sample::Ok,
            format!("{size} bytes restored, sha256 {} matches", &hash[..12]),
        )
    }

    /// Checks one repository and records the result. Never aborts the other
    /// repository.
    #[must_use]
    pub fn check_one(&self, id: &str, depth: Depth) -> Outcome {
        let env = self.env;
        let started = (self.clock)();
        let mut outcome = Outcome {
            verdict: Verdict::Deferred,
            reason: String::new(),
            exit_status: 0,
            sample: Sample::Off,
        };
        let repository = self.settings.repository_for(id).unwrap_or("").to_owned();
        let (args, limit): (&[&str], Duration) = match depth {
            Depth::Full => (&["check", "--verify-data"], FULL_TIMEOUT),
            Depth::Quick => (&["check", "--repository-only"], QUICK_TIMEOUT),
        };
        let mounted =
            crate::storage::require_mountpoint(env.runner, &self.settings.backup_mount).is_ok();
        let is_dir = std::fs::symlink_metadata(&repository).is_ok_and(|m| m.is_dir());
        let held;
        if !mounted {
            "the backup file system is not mounted".clone_into(&mut outcome.reason);
            held = None;
        } else if !is_dir {
            outcome.verdict = Verdict::Failed;
            outcome.reason =
                format!("the repository path is missing or is a symlink: {repository}");
            outcome.exit_status = 2;
            held = None;
        } else {
            // AIO is waited for before the lock is taken, so that its backup
            // and the offsite pull are not blocked for nothing (V-063); the
            // state is looked at again under the lock.
            let early = self.wait_for_aio();
            if early.is_ok() {
                if let Ok(Some(lock)) = self.acquire(id) {
                    held = Some(lock);
                } else {
                    "the repository stayed locked by another AXIOM task for the whole waiting time"
                        .clone_into(&mut outcome.reason);
                    self.finish(id, depth, started, &outcome);
                    return outcome;
                }
            } else {
                held = None;
            }
            let aio = match early {
                Ok(()) => self.wait_for_aio(),
                other => other,
            };
            if let Err(reason) = aio {
                outcome.reason = reason;
            } else {
                env.logger
                    .info(&format!("Checking {id} ({}).", depth.as_str()));
                // V-150: a full check holds the repository for hours; the
                // others wait quietly and the info room hears it once.
                let _hold = (depth == Depth::Full)
                    .then(|| self.announce_full(id))
                    .flatten();
                let out = self.run_watched(id, &self.borg(id, limit, args), depth == Depth::Full);
                let output = out.combined();
                if out.success() {
                    outcome.verdict = Verdict::Ok;
                    outcome.reason = format!(
                        "the check found no problems in {}s",
                        ((self.clock)() - started).max(0)
                    );
                    let (sample, why) = self.restore_sample(id);
                    outcome.sample = sample;
                    match sample {
                        Sample::Ok | Sample::Skipped => {
                            let _ = write!(outcome.reason, "; restore sample: {why}");
                        }
                        Sample::Failed => {
                            outcome.exit_status = 3;
                            outcome.verdict = Verdict::Failed;
                            outcome.reason =
                                format!("the check passed, but the restore sample failed: {why}");
                            self.fail(id, depth, &outcome, &output);
                        }
                        Sample::Off => {}
                    }
                } else {
                    outcome.verdict = Verdict::Failed;
                    outcome.exit_status = out.status_number();
                    outcome.reason = if let Some(why) = stopped_reason(limit, &out) {
                        format!("the check {why}")
                    } else {
                        format!("borg check exited with status {}", outcome.exit_status)
                    };
                    self.fail(id, depth, &outcome, &output);
                }
            }
        }
        drop(held);
        if outcome.verdict != Verdict::Ok
            && let Some(signal) = crate::signals::stopping()
        {
            // What failed after the stop request is a consequence of it: the
            // earlier result stays, nothing is raised (V-158).
            outcome.verdict = Verdict::Interrupted;
            outcome.exit_status = 128 + signal;
            outcome.reason = format!("stopped by {}", crate::signals::name(signal));
        }
        self.finish(id, depth, started, &outcome);
        outcome
    }

    fn fail(&self, id: &str, depth: Depth, outcome: &Outcome, output: &str) {
        let details = tail_lines(output, DETAIL_LINES);
        self.env.recorder().raise(
            "borg-check-failed",
            &format!(
                "Borg check ({}) of {id} failed: {}",
                depth.as_str(),
                outcome.reason
            ),
            Some(self.evidence(id, depth, outcome.exit_status, &outcome.reason, output)),
            Some(&details),
        );
    }

    /// Records the result (file and history) and logs it.
    fn finish(&self, id: &str, depth: Depth, started: i64, outcome: &Outcome) {
        let env = self.env;
        if outcome.verdict == Verdict::Interrupted {
            env.logger.warn(&format!(
                "Borg check of {id} was stopped: {}.",
                outcome.reason
            ));
            return;
        }
        let finished = (self.clock)();
        let reason = env
            .logger
            .redactor()
            .apply(&outcome.reason.replace('\n', " "));
        let text = format!(
            "format=1\nstatus={}\nmode={}\nstarted_at={started}\nfinished_at={finished}\nexit_status={}\nreason={reason}\nsample={}\n",
            outcome.verdict.as_str(),
            depth.as_str(),
            outcome.exit_status,
            outcome.sample.as_str()
        );
        let file = env.paths.state_dir().join(format!("borg-check-{id}"));
        if write_atomic(&file, text.as_bytes(), 0o600).is_err() {
            env.logger
                .warn(&format!("Cannot record the check result of {id}."));
        }
        if let Some(history) = env.history {
            history.record(
                env.logger,
                finished,
                "bchk",
                None,
                &[
                    ("r", json!(id)),
                    ("st", json!(outcome.verdict.as_str())),
                    ("mode", json!(depth.as_str())),
                    ("d", json!((finished - started).max(0))),
                    ("sm", json!(outcome.sample.as_str())),
                ],
            );
        }
        match outcome.verdict {
            Verdict::Ok => env
                .logger
                .info(&format!("Borg check of {id}: ok ({}).", depth.as_str())),
            Verdict::Failed => env.logger.error(&format!(
                "Borg check of {id} FAILED ({}): {}",
                depth.as_str(),
                outcome.reason
            )),
            Verdict::Deferred => env.logger.warn(&format!(
                "Borg check of {id} was deferred ({}): {}",
                depth.as_str(),
                outcome.reason
            )),
            Verdict::Interrupted => {}
        }
    }

    /// The depth this day calls for, without a choice.
    fn depth(&self, chosen: Option<Depth>) -> Depth {
        chosen.unwrap_or_else(|| {
            let stamp = jiff::Timestamp::from_second((self.clock)()).unwrap_or_default();
            Depth::for_date(self.env.zone.to_datetime(stamp).date())
        })
    }

    /// What a person should know before starting this check by hand
    /// (V-488): how long the last one of its depth took.
    #[must_use]
    pub fn outlook(&self, chosen: Option<Depth>) -> String {
        let mode = self.depth(chosen).as_str();
        let last = self.env.history.and_then(|history| {
            history
                .events(&crate::history::Query {
                    kind: Some("bchk".to_owned()),
                    ..crate::history::Query::default()
                })
                .ok()?
                .into_iter()
                .rev()
                // A deferred check did not read anything.
                .find(|e| e.data["mode"] == mode && e.data["st"] != Verdict::Deferred.as_str())
                .map(|e| (e.time, e.data["d"].as_i64().unwrap_or_default()))
        });
        let took = last.map_or_else(
            || format!("How long a {mode} check takes is not known yet."),
            |(at, seconds)| {
                format!(
                    "The last {mode} check took {} ({}).",
                    crate::timefmt::duration(seconds),
                    crate::timefmt::format_epoch(at, &self.env.zone, "%Y-%m-%d")
                )
            },
        );
        format!("{took} Ctrl+C stops it without harm; the last result stays.")
    }

    /// `borg check [--full|--quick]`; without a choice the date decides.
    ///
    /// # Errors
    /// A failed or deferred check, after the alert was sent.
    pub fn run_all(&self, chosen: Option<Depth>) -> Result<()> {
        let env = self.env;
        let depth = self.depth(chosen);
        // V-150: a second check during a full one is no failure and no alert.
        if let Some(reason) = crate::repohold::reason(env.paths, &env.zone) {
            env.logger.info(&format!(
                "Borg integrity check skipped: {reason}; it is running already."
            ));
            return Ok(());
        }
        env.logger
            .info(&format!("Borg integrity check, mode: {}.", depth.as_str()));
        let id = REPOSITORY;
        let outcome = self.check_one(id, depth);
        if outcome.verdict == Verdict::Interrupted {
            return Err(Error::interrupted(
                crate::signals::pending().unwrap_or(outcome.exit_status - 128),
            ));
        }
        let text = format!("{id}: {} - {}\n", outcome.verdict.as_str(), outcome.reason);
        let failed = outcome.verdict == Verdict::Failed;
        let deferred = outcome.verdict == Verdict::Deferred;
        let mode = depth.as_str();
        if !deferred {
            crate::streak::clear(env.paths, DEFERRED_KEY);
        }
        if failed {
            env.notify.notify(
                Level::Alert(Why::DataAtRisk),
                &format!("AXIOM Borg check ({mode}) found a problem"),
                &text,
                None,
            );
        } else if deferred {
            // V-230: a busy repository is free again next time.
            let (level, text) = crate::streak::level_after(
                env.paths,
                DEFERRED_KEY,
                env.now,
                &text,
                2,
                Why::DataAtRisk,
            );
            if !level.is_alert() {
                crate::notify::note_known_failure();
            }
            env.notify.notify(
                level,
                &format!("AXIOM Borg check ({mode}) could not run completely"),
                &text,
                None,
            );
        } else {
            // V-209: a success says what was checked, in both depths.
            let (title, scope) = match depth {
                Depth::Full => (
                    "AXIOM Borg data verification completed",
                    "full (all data read and verified)",
                ),
                Depth::Quick => (
                    "AXIOM Borg check (quick) completed",
                    "quick (repository structure only, no data read)",
                ),
            };
            env.notify.notify(
                Level::Info,
                title,
                &format!("Depth: {scope}\nErrors: none\n{text}"),
                None,
            );
        }
        if failed {
            return Err(Error::failure("A Borg repository check failed."));
        }
        if deferred {
            return Err(Error::failure("A Borg repository check was deferred."));
        }
        env.logger
            .info(&format!("The repository passed the {mode} check."));
        Ok(())
    }
}

/// A private scratch directory that is removed again when dropped.
struct SampleDir(std::path::PathBuf);

impl SampleDir {
    fn create(parent: &std::path::Path) -> Option<Self> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let path = parent.join(format!(".sample.{}.{nanos}", std::process::id()));
        crate::fsutil::create_private_dir(&path).ok()?;
        Some(Self(path))
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for SampleDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The archive the restore sample is taken from, out of
/// `borg list --json --last N`: the newest archive of one series (V-122 (6)),
/// every day of another one (AXIOM's services, AIO's series), so that over
/// the days each kind of archive is restored once in a while. Empty if the
/// list is empty.
fn sample_archive(text: &str, day: i64) -> std::result::Result<String, String> {
    let root: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("not JSON: {error}"))?;
    let archives = root
        .get("archives")
        .and_then(serde_json::Value::as_array)
        .ok_or("no archives list")?;
    // series -> (stamp, name) of the newest; archives of an unknown form are
    // one series of their own, the last one listed counts.
    let mut newest: std::collections::BTreeMap<String, (String, String)> =
        std::collections::BTreeMap::new();
    for archive in archives {
        let name = archive
            .get("name")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| "an archive has no name".to_owned())?;
        let (stamp, series) = crate::restore::split_name(name)
            .map_or((String::new(), String::new()), |(_, stamp, series)| {
                (stamp, series)
            });
        let entry = newest.entry(series).or_default();
        if stamp >= entry.0 {
            *entry = (stamp, name.to_owned());
        }
    }
    let count = i64::try_from(newest.len()).unwrap_or(1).max(1);
    let pick = usize::try_from(day.rem_euclid(count)).unwrap_or(0);
    Ok(newest
        .into_values()
        .nth(pick)
        .map(|(_, name)| name)
        .unwrap_or_default())
}

/// The command that lists the candidate files of an archive.
fn files_command(check: &BorgCheck<'_>, id: &str, reference: &str, numbers: &[&str; 3]) -> Command {
    let [max, limit, seed] = numbers;
    Command::new(
        "bash",
        &[
            "-c",
            SAMPLE_LIST,
            "_",
            reference,
            max,
            limit,
            seed,
            SAMPLE_AWK,
        ],
        SAMPLE_TIMEOUT,
    )
    .env("BORG_REPO", check.settings.repository_for(id).unwrap_or(""))
    // a renamed repository folder is a documented operation (V-132)
    .env("BORG_RELOCATED_REPO_ACCESS_IS_OK", "yes")
    .env("BORG_PASSPHRASE", check.settings.passphrase_for(id))
}

#[cfg(test)]
mod tests;
