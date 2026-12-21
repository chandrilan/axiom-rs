//! The jobs of a storage-node (the offsite Raspberry Pi) as subcommands
//! (V-003, V-078): `axiom storage pull|scrub` and `axiom disk-check`. They
//! read the same `config.toml` and `secrets.toml` as every other command.

#![allow(clippy::must_use_candidate)]

pub mod disk;
pub mod message;
pub mod pull;
pub mod scrub;
pub mod update;

use crate::exec::{Command, Runner};
use crate::lock::{Lock, Locks, Mode};
use crate::redact::Redactor;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How many snapshots of the Pi are kept (`PULL_KEEP_*`, V-119).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keep {
    pub daily: usize,
    pub weekly: usize,
    pub monthly: usize,
    /// Stale snapshots kept when a stale pull is the newest.
    pub stale: usize,
}

impl Default for Keep {
    fn default() -> Self {
        Self {
            daily: 7,
            weekly: 4,
            monthly: 6,
            stale: 3,
        }
    }
}

/// How the Pi reaches the server (V-119): the defaults are what the Pi
/// always used; `OFFSITE_*` and `PULL_*` in `config.toml` override them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// `user@host` of the export account.
    pub target: String,
    pub port: String,
    /// The private SSH key.
    pub key: String,
    /// Total time of one pull in seconds.
    pub limit: u64,
    /// Seconds without data after which rsync gives up (as text for rsync).
    pub idle: String,
    pub keep: Keep,
}

impl Default for Link {
    fn default() -> Self {
        Self {
            target: "backup-puller@example.org".to_owned(),
            port: "2222".to_owned(),
            key: "/home/pi/.ssh/offsite-backup".to_owned(),
            limit: 72_000,
            idle: "900".to_owned(),
            keep: Keep::default(),
        }
    }
}

impl Link {
    /// Reads `OFFSITE_TARGET`, `OFFSITE_PORT`, `OFFSITE_KEY`,
    /// `PULL_LIMIT_HOURS` (1-72) and `PULL_IDLE_MINUTES` (1-60).
    ///
    /// # Errors
    /// Configuration error for a value out of its range or with spaces.
    pub fn from_config(config: &crate::config::Config) -> crate::error::Result<Self> {
        use crate::error::Error;
        let mut link = Self::default();
        let word = |key: &str, into: &mut String| -> crate::error::Result<()> {
            if let Some(value) = config.text(key).filter(|v| !v.is_empty()) {
                if value.contains(char::is_whitespace) || value.starts_with('-') {
                    return Err(Error::config(format!(
                        "{key} must be one word and must not start with '-'."
                    )));
                }
                value.clone_into(into);
            }
            Ok(())
        };
        word("OFFSITE_TARGET", &mut link.target)?;
        word("OFFSITE_PORT", &mut link.port)?;
        word("OFFSITE_KEY", &mut link.key)?;
        if link.port.parse::<u16>().is_err() {
            return Err(Error::config("OFFSITE_PORT must be a port number."));
        }
        let ranged = |key: &str, low: u64, high: u64| -> crate::error::Result<Option<u64>> {
            match config.integer(key) {
                None => Ok(None),
                Some(v) if (low..=high).contains(&v) => Ok(Some(v)),
                Some(_) => Err(Error::config(format!(
                    "{key} must be between {low} and {high}."
                ))),
            }
        };
        if let Some(hours) = ranged("PULL_LIMIT_HOURS", 1, 72)? {
            link.limit = hours * 3600;
        }
        if let Some(minutes) = ranged("PULL_IDLE_MINUTES", 1, 60)? {
            link.idle = (minutes * 60).to_string();
        }
        let count =
            |key: &str, low: u64, high: u64, into: &mut usize| -> crate::error::Result<()> {
                if let Some(v) = ranged(key, low, high)? {
                    *into = usize::try_from(v).unwrap_or(*into);
                }
                Ok(())
            };
        count("PULL_KEEP_DAILY", 1, 365, &mut link.keep.daily)?;
        count("PULL_KEEP_WEEKLY", 0, 104, &mut link.keep.weekly)?;
        count("PULL_KEEP_MONTHLY", 0, 120, &mut link.keep.monthly)?;
        count("PULL_KEEP_STALE", 1, 30, &mut link.keep.stale)?;
        Ok(link)
    }
}

/// The backup disk.
pub const MOUNT: &str = "/mnt/backup";
/// Exit status: another run is active.
pub const EXIT_BUSY: i32 = 3;
/// Exit status: the message could not be delivered.
pub const EXIT_UNDELIVERED: i32 = 4;
/// Exit status: the pull failed, the next start tries again, and it is too
/// early for an alert (V-188).
pub const EXIT_RETRY: i32 = 5;

/// What a Pi command needs from the outside.
pub struct Pi<'a> {
    /// `/` in production, a temporary directory in tests.
    pub root: PathBuf,
    /// The mount point of the data disk (`STORAGE_MOUNT`, default [`MOUNT`]).
    pub mount: &'a str,
    pub runner: &'a dyn Runner,
    pub zone: jiff::tz::TimeZone,
    pub clock: &'a dyn Fn() -> i64,
    pub sleep: &'a dyn Fn(Duration),
    /// The connection to the server.
    pub link: Link,
    /// Sends a message; true if it was delivered.
    pub send: &'a dyn Fn(&str) -> bool,
    /// Progress and hints for the operator (stderr).
    pub say: &'a dyn Fn(&str),
}

impl<'a> Pi<'a> {
    /// A path below the installation root.
    #[must_use]
    pub fn at(&self, absolute: &str) -> PathBuf {
        self.root.join(absolute.trim_start_matches('/'))
    }

    #[must_use]
    pub fn mount(&self) -> PathBuf {
        self.at(self.mount)
    }

    /// The mount point as written in messages.
    #[must_use]
    pub fn mount_text(&self) -> &'a str {
        self.mount
    }

    /// Runs a probe or tool; `None` if it could not even be started.
    pub fn run(&self, program: &str, args: &[&str], seconds: u64) -> Option<crate::exec::Output> {
        self.runner
            .run(&Command::new(program, args, Duration::from_secs(seconds)))
            .ok()
    }

    /// True if the command exited with status 0.
    pub fn ok(&self, program: &str, args: &[&str], seconds: u64) -> bool {
        self.run(program, args, seconds)
            .is_some_and(|o| o.success())
    }

    /// The stdout of a successful command.
    pub fn text(&self, program: &str, args: &[&str], seconds: u64) -> Option<String> {
        self.run(program, args, seconds)
            .filter(crate::exec::Output::success)
            .map(|o| o.stdout)
    }

    /// One step of a job, for the person at the terminal or the log of the
    /// timer: a plain line with the time (V-095).
    pub fn step(&self, line: &str) {
        let at = crate::timefmt::format_epoch((self.clock)(), &self.zone, "%H:%M:%S");
        (self.say)(&format!("{at} {line}"));
    }

    /// An exclusive lock in the run directory; `None` if another run holds it.
    ///
    /// # Errors
    /// The lock directory cannot be used.
    pub fn lock(&self, name: &str) -> crate::error::Result<Option<Lock>> {
        let locks = Locks::open(self.at("run"))?;
        locks.acquire(name, Mode::Exclusive, Duration::ZERO)
    }

    /// Makes sure the backup disk is mounted (one `mount` attempt).
    pub fn ensure_mounted(&self) -> bool {
        let mount = self.mount().display().to_string();
        if self.ok("mountpoint", &["-q", "--", &mount], 30) {
            return true;
        }
        let _ = self.run("mount", &[&mount], 60);
        self.ok("mountpoint", &["-q", "--", &mount], 30)
    }

    /// True if the mounted file system is Btrfs.
    pub fn is_btrfs(&self) -> bool {
        let mount = self.mount().display().to_string();
        self.text("findmnt", &["-no", "FSTYPE", "--", &mount], 30)
            .is_some_and(|t| t.trim() == "btrfs")
    }

    /// Used and total bytes of the backup disk.
    pub fn disk_usage(&self) -> Option<(u64, u64)> {
        let mount = self.mount().display().to_string();
        let text = self.text("df", &["-P", "-B1", "--", &mount], 30)?;
        let line = text.lines().last()?;
        let fields: Vec<&str> = line.split_whitespace().collect();
        let total: u64 = fields.get(1)?.parse().ok()?;
        let used: u64 = fields.get(2)?.parse().ok()?;
        Some((used, total))
    }

    /// `used of total (percent)` of the backup disk.
    pub fn disk_summary(&self) -> Option<String> {
        let (used, total) = self.disk_usage()?;
        let percent = (used * 100).checked_div(total).unwrap_or(0);
        Some(format!("Disk {} of {} ({percent}%)", iec(used), iec(total)))
    }

    /// Keeps `text` (secrets redacted, at most 64 KiB) in `<dir>/evidence`
    /// and the newest ten files; returns the file.
    pub fn keep_evidence(&self, dir: &str, label: &str, text: &str) -> Option<PathBuf> {
        let folder = self.at(dir).join("evidence");
        std::fs::create_dir_all(&folder).ok()?;
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700));
        }
        let stamp = crate::timefmt::format_epoch((self.clock)(), &self.zone, "%Y%m%dT%H%M%S");
        // Two files of one label in one second get a counter after the stamp
        // (it still sorts by time).
        let mut file = folder.join(format!("{label}-{stamp}.txt"));
        let mut n = 1;
        while file.exists() && n < 1000 {
            n += 1;
            file = folder.join(format!("{label}-{stamp}{n}.txt"));
        }
        let mut body = Redactor::new().apply(text);
        if body.len() > 65_536 {
            let mut cut = 65_536;
            while !body.is_char_boundary(cut) {
                cut -= 1;
            }
            body.truncate(cut);
        }
        crate::fsutil::write_atomic(&file, body.as_bytes(), 0o600).ok()?;
        let mut files: Vec<PathBuf> = std::fs::read_dir(&folder)
            .ok()?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .collect();
        // Oldest first by the stamp in the name, not by the label; the file
        // just written is never pruned.
        files.sort_by_key(|f| {
            let name = f.file_name().map(|n| n.to_string_lossy().into_owned());
            let name = name.unwrap_or_default();
            let stem = name.strip_suffix(".txt").unwrap_or(&name).to_owned();
            (stem.rsplit('-').next().unwrap_or("").to_owned(), name)
        });
        let mut excess = files.len().saturating_sub(10);
        for old in &files {
            if excess == 0 {
                break;
            }
            if *old != file {
                let _ = std::fs::remove_file(old);
                excess -= 1;
            }
        }
        Some(file)
    }
}

/// `1.5GiB` style sizes (`numfmt --to=iec --suffix=B`).
#[must_use]
pub fn iec(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["", "K", "M", "G", "T", "P"];
    #[allow(clippy::cast_precision_loss)]
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes}B")
    } else if value < 10.0 {
        format!("{:.1}{}B", (value * 10.0).ceil() / 10.0, UNITS[unit])
    } else {
        format!("{:.0}{}B", value.ceil(), UNITS[unit])
    }
}

/// `N d H h`, `N h M min`, `N min S s`, `N s`.
#[must_use]
pub fn span(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (d, h, m, s) = (
        seconds / 86_400,
        seconds % 86_400 / 3600,
        seconds % 3600 / 60,
        seconds % 60,
    );
    if d > 0 {
        format!("{d} d {h} h")
    } else if h > 0 {
        format!("{h} h {m} min")
    } else if m > 0 {
        format!("{m} min {s} s")
    } else {
        format!("{s} s")
    }
}

/// Reads `/etc/offsite-backup.env`: a regular file owned by root without
/// group or world access. Returns the settings or the hint text for exit 2.
///
/// # Errors
/// The hint to print (`offsite-<x>: …`).
pub fn read_env(
    file: &Path,
    who: &str,
    check_owner: bool,
) -> Result<BTreeMap<String, String>, String> {
    use std::os::unix::fs::MetadataExt;
    let shown = file.display();
    let meta = std::fs::symlink_metadata(file)
        .map_err(|_| format!("offsite-{who}: {shown} is missing."))?;
    if !meta.file_type().is_file() {
        return Err(format!("offsite-{who}: {shown} must be a regular file."));
    }
    if check_owner && meta.uid() != 0 {
        return Err(format!("offsite-{who}: {shown} must be owned by uid 0."));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(format!(
            "offsite-{who}: {shown} must not be accessible by group or others (use mode 0600)."
        ));
    }
    let text = std::fs::read_to_string(file)
        .map_err(|_| format!("offsite-{who}: {shown} cannot be read."))?;
    let mut found = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        if let Some((key, value)) = line.split_once('=') {
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                .unwrap_or(value);
            found.insert(key.trim().to_owned(), value.to_owned());
        }
    }
    Ok(found)
}

/// A sender that calls `shoutrrr send`.
pub fn shoutrrr_sender<'a>(runner: &'a dyn Runner, url: &'a str) -> impl Fn(&str) -> bool + 'a {
    move |message: &str| {
        runner
            .run(&Command::new(
                "shoutrrr",
                &["send", "--url", url, "--message", message],
                Duration::from_mins(1),
            ))
            .is_ok_and(|o| o.success())
    }
}

#[cfg(test)]
mod tests;
