//! `axiom storage pull`: pulls the exported repository from the server
//! into the `@backup` subvolume of the Btrfs disk, checks the manifest and
//! the repositories, snapshots read-only and applies the retention rules.

use super::{EXIT_BUSY, EXIT_RETRY, EXIT_UNDELIVERED, Pi, iec};
use crate::exec::{Command, Output, head_tail_lines, stopped_reason, tail_lines};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

type Key = fn(jiff::civil::DateTime) -> String;
const MANIFEST: &str = "OFFSITE-MANIFEST.txt";
/// The least age a manifest may have when the transfer is judged; a longer
/// session limit of the server raises it (V-248).
const MANIFEST_MAX_AGE: i64 = 43_200;
/// What the transfer may take beyond the session limit of the server.
const MANIFEST_SLACK: i64 = 3600;
const MONITOR_MAX_AGE: i64 = 7200;
/// The line the server prints when it pauses the session (V-120).
const PAUSE_MARKER: &str = "offsite session paused";
/// What `offsite serve` says when an older session still holds its lock
/// (V-126) and when a full repository check runs (V-150): neither is a failure.
const BUSY_MARKERS: [&str; 2] = [
    "another offsite session is already active",
    "offsite transfer postponed",
];
/// How the server words a refusal; the reason follows.
const REFUSED: &str = "offsite transfer refused: ";
/// rsync statuses that mean "the connection broke" (protocol error, timeout,
/// connection timeout, ssh status 255).
const CONNECTION_STATUSES: [i32; 4] = [12, 30, 35, 255];
/// A failed update is tried again after this long, and reported from this
/// many tries on.
const UPDATE_AGAIN: i64 = 3600;
const UPDATE_WARN: i64 = 3;
/// So many failed pulls in a row over so many seconds are an alert (V-188,
/// V-360). Less is normal: the router reconnects every morning, and the next
/// start is minutes away. A little under half an hour, because the starts are
/// not on the second.
const ALERT_AFTER: u32 = 3;
const ALERT_SECONDS: i64 = 29 * 60;
/// So many snapshots stay whatever the disk says.
const FLOOR: usize = 7;
/// Seconds between two alerts while the pulls keep failing: a day, and enough
/// more that the damping of equal alerts (24 hours) does not swallow it.
const REMIND_AFTER: i64 = 86_400 + 600;
const BTRFS: u64 = 600;
/// The repository is `<aio_folder>/borg` with the folder from the manifest
/// (V-132), by default this one.
const DEFAULT_AIO_FOLDER: &str = "nextcloud-aio";

/// A failed pull: the reason for the message and the output kept with it.
#[derive(Debug)]
pub struct Failure {
    pub reason: String,
    pub output: String,
}

fn fail(reason: impl Into<String>) -> Failure {
    Failure {
        reason: reason.into(),
        output: String::new(),
    }
}

/// What one transfer did.
#[derive(Debug, PartialEq, Eq)]
enum Transfer {
    Done {
        bytes: Option<u64>,
        files: Option<u64>,
    },
    /// The server paused the session: nothing is wrong, the next pull goes on.
    Paused { bytes: Option<u64> },
    /// The server serves someone else or checks the repository.
    Busy,
}

/// What the server says of itself.
struct ServerState {
    busy: bool,
    /// Time of the older confirmed backup.
    backup: i64,
    /// The ports that listen there, if it wants to know which are open (V-346).
    ports: Option<BTreeSet<u16>>,
    /// The AXIOM of the server (V-427).
    version: Option<crate::selfupdate::Version>,
}

/// The failed pulls in a row, kept between the starts.
#[derive(Debug, Default, PartialEq, Eq)]
struct Failures {
    count: u32,
    since: i64,
    /// When the last alert went out; 0 if none did.
    alerted_at: i64,
}

/// What retention left behind.
#[derive(Debug, Default)]
struct Retained {
    kept: usize,
    removed: usize,
    foreign: usize,
    /// How the kept snapshots spread over the rules.
    rule: String,
    /// What did not work.
    problem: Option<String>,
}

/// What the manifest says.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Manifest {
    pub stale: bool,
    /// Folder of the repository (`<folder>/borg`); the default for older servers.
    pub aio_folder: String,
    pub note: Option<String>,
    pub detail: String,
    pub watchdog: Option<String>,
}

fn fields(text: &str) -> BTreeMap<&str, &str> {
    crate::kv::pairs(text).collect()
}

fn numeric(value: Option<&&str>, digits: usize) -> Option<i64> {
    let v = value?;
    (!v.is_empty() && v.len() <= digits && v.bytes().all(|b| b.is_ascii_digit()))
        .then(|| v.parse().ok())
        .flatten()
}

/// The time of the AIO backup: `Some(None)` from a server without Nextcloud
/// AIO, which says so (`aio=off`, V-298); `None` if it is missing.
#[allow(clippy::option_option)]
fn aio_time(map: &BTreeMap<&str, &str>) -> Option<Option<i64>> {
    if map.get("aio") == Some(&"off") {
        Some(None)
    } else {
        numeric(map.get("aio_backup_timestamp"), 12).map(Some)
    }
}

/// Judges the manifest of the transfer.
///
/// # Errors
/// The reason the transfer must not be accepted.
#[allow(clippy::too_many_lines)]
pub fn verify_manifest(
    text: Option<&str>,
    now: i64,
    zone: &jiff::tz::TimeZone,
) -> Result<Manifest, Failure> {
    let Some(text) = text else {
        return Err(fail(
            "the server sent no offsite manifest; the transfer was not protected by the server-side gate.",
        ));
    };
    let map = fields(text);
    if map.get("format") != Some(&"1") || map.get("gate") != Some(&"passed") {
        return Err(fail("the offsite manifest is not from a passed gate."));
    }
    let session_ok = map.get("session_id").is_some_and(|s| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "T._-".contains(c))
    });
    let created = numeric(map.get("created_at"), 12);
    let aio = aio_time(&map);
    let manual = numeric(map.get("manual_backup_timestamp"), 12);
    let max_age = match map.get("max_age_seconds") {
        None => None,
        Some(v) => {
            Some(numeric(Some(v), 7).ok_or_else(|| fail("the offsite manifest is malformed."))?)
        }
    };
    // Servers before V-248 do not say their session limit.
    let max_session = match map.get("max_session_seconds") {
        None => 0,
        Some(v) => numeric(Some(v), 7).ok_or_else(|| fail("the offsite manifest is malformed."))?,
    };
    let stale_field = map.get("stale").copied().unwrap_or("");
    let shared_field = map.get("shared_repository").copied().unwrap_or("");
    let aio_folder = map.get("aio_folder").copied().unwrap_or(DEFAULT_AIO_FOLDER);
    // One plain folder name: it becomes a path below the backup folder.
    let plain = !aio_folder.is_empty()
        && aio_folder != "."
        && aio_folder != ".."
        && aio_folder
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if !plain {
        return Err(fail("the offsite manifest is malformed."));
    }
    let (true, Some(created), Some(aio), Some(manual), true, true) = (
        session_ok,
        created,
        aio,
        manual,
        ["yes", "no", ""].contains(&stale_field),
        ["yes", "no", ""].contains(&shared_field),
    ) else {
        return Err(fail("the offsite manifest is malformed."));
    };
    let age = now - created;
    let oldest = MANIFEST_MAX_AGE.max(max_session + MANIFEST_SLACK);
    if !(-600..=oldest).contains(&age) {
        return Err(fail(format!(
            "the offsite manifest is not from this transfer (age {age}s)."
        )));
    }
    let limit = max_age.unwrap_or(129_600);
    let mut stale = stale_field == "yes";
    let mut note = None;
    if created - manual > limit || aio.is_some_and(|t| created - t > limit) {
        stale = true;
    }
    if stale {
        note = Some(format!(
            "the server backups are older than the limit of {}: AXIOM {} old{}",
            crate::timefmt::duration(limit),
            crate::timefmt::duration(created - manual),
            aio.map_or_else(String::new, |t| format!(
                ", AIO {} old",
                crate::timefmt::duration(created - t)
            ))
        ));
    }
    let shown = |t: i64| crate::timefmt::format_epoch(t, zone, "%Y-%m-%d %H:%M");
    let detail = format!(
        "Server backups: AXIOM {}{}",
        shown(manual),
        aio.map_or_else(String::new, |t| format!(", AIO {}", shown(t)))
    );
    let watchdog = match map.get("monitor_last_run").copied() {
        Some("none") => Some("the AXIOM monitor on the server has never recorded a run".to_owned()),
        Some(v) if numeric(Some(&v), 12).is_some() => {
            let t = numeric(Some(&v), 12).unwrap_or(0);
            // Against the start of the session, not the end of the transfer (V-129).
            let ago = created - t;
            if (0..=MONITOR_MAX_AGE).contains(&ago) {
                None
            } else {
                Some(format!(
                    "the AXIOM monitor on the server last ran {} ({ago}s ago; limit {MONITOR_MAX_AGE}s)",
                    shown(t)
                ))
            }
        }
        _ => Some("the AXIOM monitor on the server recorded an invalid last run".to_owned()),
    };
    Ok(Manifest {
        aio_folder: aio_folder.to_owned(),
        stale,
        note,
        detail,
        watchdog,
    })
}

/// One valid snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub name: String,
    pub stale: bool,
}

/// The date and time in a snapshot name `YYYY-MM-DD_HHMM`, with seconds
/// (`HHMMSS`) for a second snapshot of the same minute (V-502).
#[must_use]
pub fn parse_name(name: &str) -> Option<jiff::civil::DateTime> {
    let (date, time) = name.split_once('_')?;
    if !matches!(time.len(), 4 | 6) || !time.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let date: jiff::civil::Date = date.parse().ok()?;
    let hour: i8 = time[..2].parse().ok()?;
    let minute: i8 = time[2..4].parse().ok()?;
    let second: i8 = match &time[4..] {
        "" => 0,
        seconds => seconds.parse().ok()?,
    };
    jiff::civil::DateTime::new(
        date.year(),
        date.month(),
        date.day(),
        hour,
        minute,
        second,
        0,
    )
    .ok()
}

/// `2026-12-12_1001` as people read it: `2026-12-12 10:01`.
fn snapshot_time(name: &str) -> String {
    parse_name(name).map_or_else(
        || name.to_owned(),
        |d| d.strftime("%Y-%m-%d %H:%M").to_string(),
    )
}

/// What retention does.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub delete: Vec<String>,
    pub daily: usize,
    pub weekly: usize,
    pub monthly: usize,
}

/// The retention rules. `stale_run`: the new snapshot is stale, so only
/// stale snapshots beyond the newest `KEEP_STALE` are removed.
#[must_use]
pub fn retention(snapshots: &[Snapshot], stale_run: bool) -> Plan {
    retention_with(snapshots, stale_run, super::Keep::default())
}

/// [`retention`] with the rules of `PULL_KEEP_*` (V-119).
#[must_use]
pub fn retention_with(snapshots: &[Snapshot], stale_run: bool, keep: super::Keep) -> Plan {
    let mut plan = Plan::default();
    if stale_run {
        let mut stale: Vec<&Snapshot> = snapshots.iter().filter(|s| s.stale).collect();
        stale.sort_by(|a, b| b.name.cmp(&a.name));
        plan.delete = stale
            .into_iter()
            .skip(keep.stale)
            .map(|s| s.name.clone())
            .collect();
        plan.delete.sort();
        return plan;
    }
    let mut good: Vec<&Snapshot> = snapshots.iter().filter(|s| !s.stale).collect();
    good.sort_by(|a, b| b.name.cmp(&a.name));
    let mut kept: BTreeSet<&str> = BTreeSet::new();
    let rules: [(usize, Key); 3] = [
        (keep.daily, |d| d.date().to_string()),
        (keep.weekly, |d| {
            let w = d.date().iso_week_date();
            format!("{}-{:02}", w.year(), w.week())
        }),
        (keep.monthly, |d| format!("{}-{:02}", d.year(), d.month())),
    ];
    let mut counts = [0usize; 3];
    for (index, (limit, key)) in rules.iter().enumerate() {
        let mut periods = BTreeSet::new();
        for snapshot in &good {
            if *limit == 0 || periods.len() >= *limit {
                break;
            }
            if kept.contains(snapshot.name.as_str()) {
                continue;
            }
            let Some(date) = parse_name(&snapshot.name) else {
                continue;
            };
            if periods.insert(key(date)) {
                kept.insert(&snapshot.name);
                counts[index] += 1;
            }
        }
    }
    plan.delete = good
        .iter()
        .filter(|s| !kept.contains(s.name.as_str()))
        .map(|s| s.name.clone())
        .collect();
    plan.delete.sort();
    [plan.daily, plan.weekly, plan.monthly] = counts;
    plan
}

fn parse_stats(output: &str) -> (Option<u64>, Option<u64>) {
    let number = |label: &str| {
        output.lines().find_map(|l| {
            let rest = l.strip_prefix(label)?;
            let digits: String = rest
                .trim()
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == ',' || *c == '.')
                .filter(char::is_ascii_digit)
                .collect();
            digits.parse().ok()
        })
    };
    (
        number("Total transferred file size:"),
        number("Number of regular files transferred:")
            .or_else(|| number("Number of files transferred:")),
    )
}

impl Pi<'_> {
    fn backup_dir(&self) -> PathBuf {
        self.mount().join("@backup")
    }

    pub(super) fn snapshots_dir(&self) -> PathBuf {
        self.mount().join("@snapshots")
    }

    pub(super) fn btrfs(&self, args: &[&str]) -> Option<Output> {
        self.run("btrfs", args, BTRFS)
    }

    fn is_subvolume(&self, path: &Path) -> bool {
        let shown = path.display().to_string();
        self.btrfs(&["subvolume", "show", &shown])
            .is_some_and(|o| o.success())
    }

    fn is_readonly(&self, path: &Path) -> bool {
        let shown = path.display().to_string();
        self.btrfs(&["property", "get", "-ts", &shown, "ro"])
            .is_some_and(|o| o.success() && o.stdout.trim() == "ro=true")
    }

    fn checks(&self, name: &str) -> Result<(), Failure> {
        let mount = self.mount_text();
        if !self.ensure_mounted() {
            let lsblk = self.text("lsblk", &[], 30).unwrap_or_default();
            return Err(fail(format!(
                "the backup disk is not mounted at {mount}. {}",
                lsblk.trim()
            )));
        }
        if !self.is_btrfs() {
            return Err(fail(format!("{mount} is not a Btrfs file system.")));
        }
        if !self.is_subvolume(&self.backup_dir()) {
            return Err(fail("@backup is not a Btrfs subvolume."));
        }
        let snaps = self.snapshots_dir();
        if !std::fs::symlink_metadata(&snaps).is_ok_and(|m| m.is_dir()) {
            return Err(fail("@snapshots does not exist or is a symbolic link."));
        }
        if parse_name(name).is_none() {
            return Err(fail(format!(
                "the snapshot name {name} has the wrong format."
            )));
        }
        if std::fs::symlink_metadata(snaps.join(name)).is_ok() {
            return Err(fail(format!("the snapshot {name} already exists.")));
        }
        Ok(())
    }

    /// The name of a snapshot taken at `at`: to the minute, and with the
    /// seconds where that one is taken already (V-502).
    fn free_name(&self, at: i64) -> String {
        let name = crate::timefmt::format_epoch(at, &self.zone, "%Y-%m-%d_%H%M");
        if std::fs::symlink_metadata(self.snapshots_dir().join(&name)).is_ok() {
            return crate::timefmt::format_epoch(at, &self.zone, "%Y-%m-%d_%H%M%S");
        }
        name
    }

    /// V-125: what the server says about the backups; if it does not answer,
    /// the pull goes on as before. The question names the version of this Pi
    /// (V-102), at every start and not only when something is fetched (V-286).
    fn server_state(&self) -> Option<ServerState> {
        let hello = format!("axiom-hello {}", env!("CARGO_PKG_VERSION"));
        // A server up to 0.15.0 takes the version and answers nothing.
        self.ask(&hello).or_else(|| self.ask("axiom-state"))
    }

    fn ask(&self, request: &str) -> Option<ServerState> {
        let out = self.run("ssh", &self.ssh_args(&[&self.link.target, request]), 90)?;
        if !out.success() {
            return None;
        }
        let line = out.stdout.lines().find(|l| l.starts_with("busy="))?;
        let mut busy = None;
        let mut backup = None;
        let mut ports = None;
        let mut version = None;
        for part in line.split_whitespace() {
            match part.split_once('=') {
                Some(("busy", v)) => busy = Some(v == "yes"),
                Some(("backup", v)) => backup = v.parse::<i64>().ok(),
                Some(("ports", v)) => ports = Some(super::ports::list(v)),
                Some(("version", v)) => version = crate::selfupdate::Version::parse(v),
                _ => {}
            }
        }
        Some(ServerState {
            busy: busy?,
            backup: backup?,
            ports,
            version,
        })
    }

    /// V-427: the server runs a newer AXIOM, so this one updates itself to
    /// exactly that version: the signed release, taken back by itself if it
    /// fails the self test. A failed try is repeated after an hour and
    /// reported from the third on, then once a day. An update whose `setup`
    /// did not finish is set up again, although the version is already right.
    fn follow(&self, server: Option<crate::selfupdate::Version>) {
        let Some(own) = crate::selfupdate::Version::parse(env!("CARGO_PKG_VERSION")) else {
            return;
        };
        let file = self.at("var/lib/offsite-pull/self-update");
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let mut words = text.split_whitespace();
        let noted = words.next().and_then(crate::selfupdate::Version::parse);
        let number = |word: Option<&str>| word.and_then(|w| w.parse::<i64>().ok()).unwrap_or(0);
        let (at, tries) = (number(words.next()), number(words.next()));
        let done = words.next() == Some("done");
        let unfinished = noted == Some(own) && !done;
        let Some(target) = server
            .filter(|server| *server > own)
            .or(unfinished.then_some(own))
        else {
            return;
        };
        let now = (self.clock)();
        let same = noted == Some(target);
        if same && (0..UPDATE_AGAIN).contains(&(now - at)) {
            return;
        }
        let tries = if same { tries + 1 } else { 1 };
        // Without the note it could be tried every five minutes.
        let kept = file
            .parent()
            .is_some_and(|dir| std::fs::create_dir_all(dir).is_ok())
            && std::fs::write(&file, format!("{target} {now} {tries}\n")).is_ok();
        if !kept {
            return;
        }
        let version = target.to_string();
        let args: &[&str] = if target == own {
            (self.say)(&format!(
                "offsite-pull: the update to AXIOM {version} was not finished; running setup."
            ));
            &["setup"]
        } else {
            (self.say)(&format!(
                "offsite-pull: the server runs AXIOM {version}; updating this machine."
            ));
            &["self-update", "--version", &version]
        };
        let answer = self.run("axiom", args, 900);
        if answer.as_ref().is_some_and(crate::exec::Output::success) {
            // Kept, so it is not run again at the next start.
            let _ = std::fs::write(&file, format!("{target} {now} 0 done\n"));
            // V-641: else the server shows the old version until the next pull.
            let _ = self.ask(&format!("axiom-hello {version}"));
            return;
        }
        // Its last line says why; without it nobody can tell from here.
        let why = answer.map(|out| out.combined()).unwrap_or_default();
        let why = why
            .lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("it did not answer");
        (self.say)(&format!(
            "offsite-pull: the update did not happen; it is tried again in an hour. It said: {why}"
        ));
        if tries >= UPDATE_WARN && (tries - UPDATE_WARN) % 24 == 0 {
            let message = format!(
                "⚠️ AXIOM update of the Pi FAILED\nThe server runs {version}; {tries} tries did not bring this machine there.\nIt said: {why}\nNext: tried again every hour; look with 'sudo axiom self-update --version {version}'."
            );
            self.deliver(&message, "update-undelivered", 1);
        }
    }

    /// Bytes and files that the newest snapshot does not have as they are
    /// now; `None` without a snapshot.
    fn brought(&self) -> Option<(u64, u64)> {
        let (all, _) = self.valid_snapshots();
        let last = self.snapshots_dir().join(&all.last()?.name);
        let mut folders = vec![PathBuf::new()];
        let (mut bytes, mut files) = (0_u64, 0_u64);
        while let Some(folder) = folders.pop() {
            let entries = std::fs::read_dir(self.backup_dir().join(&folder)).ok()?;
            for entry in entries.filter_map(Result::ok) {
                let name = folder.join(entry.file_name());
                let Ok(new) = entry.metadata() else { continue };
                if new.is_dir() {
                    folders.push(name);
                    continue;
                }
                // The manifest is written for every fetch.
                if !new.is_file() || name == Path::new(MANIFEST) {
                    continue;
                }
                let same = std::fs::symlink_metadata(last.join(&name)).is_ok_and(|old| {
                    old.len() == new.len() && old.modified().ok() == new.modified().ok()
                });
                if !same {
                    bytes = bytes.saturating_add(new.len());
                    files += 1;
                }
            }
        }
        Some((bytes, files))
    }

    fn fetched_stamp_file(&self) -> PathBuf {
        self.at("var/lib/offsite-pull/last-backup")
    }

    fn fetched_stamp(&self) -> i64 {
        std::fs::read_to_string(self.fetched_stamp_file())
            .ok()
            .and_then(|t| t.trim().parse().ok())
            .unwrap_or(0)
    }

    /// Whether the server's newest backup is here already. An older one counts
    /// too, unless the stored time lies in the future: then a clock was wrong,
    /// and the pull runs and sets it right.
    fn fetched(&self, backup: i64) -> bool {
        let stamp = self.fetched_stamp();
        backup == stamp || (backup < stamp && stamp <= (self.clock)())
    }

    /// The arguments of every `ssh` call to the server, then `rest`.
    pub(super) fn ssh_args<'b>(&'b self, rest: &[&'b str]) -> Vec<&'b str> {
        let mut args = vec![
            "-p",
            &self.link.port,
            "-i",
            &self.link.key,
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=30",
        ];
        args.extend_from_slice(rest);
        args
    }

    /// One rsync run (V-188): it ends with the first failure, the partial
    /// files stay (`--partial`), and the next start goes on from there.
    fn transfer(&self) -> Result<Transfer, Failure> {
        let target = format!("{}:/", self.link.target);
        let destination = format!("{}/", self.backup_dir().display());
        let ssh = format!(
            "ssh {}",
            self.ssh_args(&["-o", "ServerAliveInterval=30"]).join(" ")
        );
        let limit = Duration::from_secs(self.link.limit);
        // At a terminal the transfer shows its progress (V-095); the
        // result is still read from the captured statistics.
        let live = std::io::IsTerminal::is_terminal(&std::io::stderr());
        let timeout = format!("--timeout={}", self.link.idle);
        // A Borg repository is plain files and folders: links, devices and
        // set-id bits of the server never reach this disk.
        let mut arguments = vec![
            "-a",
            "--no-links",
            "--no-devices",
            "--no-specials",
            "--chmod=ugo-s",
            "--partial",
            "--delete-after",
            "--stats",
            &timeout,
        ];
        if live {
            arguments.push("--info=progress2");
        }
        arguments.extend(["-e", &ssh, &target, &destination]);
        let mut command = Command::new("rsync", &arguments, limit);
        if live {
            command = command.show_stdout();
        }
        command.kill_after = Duration::from_mins(1);
        let out = self
            .runner
            .run(&command)
            .map_err(|e| fail(format!("rsync could not be started: {}", e.message())))?;
        let output = out.combined();
        let (bytes, files) = parse_stats(&output);
        if out.success() {
            return Ok(Transfer::Done { bytes, files });
        }
        if output.contains(PAUSE_MARKER) {
            return Ok(Transfer::Paused { bytes });
        }
        if BUSY_MARKERS.iter().any(|marker| output.contains(marker)) {
            return Ok(Transfer::Busy);
        }
        let status = out.status_number();
        let refused = output
            .lines()
            .find_map(|l| l.split_once(REFUSED).map(|(_, why)| why.trim()));
        let reason = if stopped_reason(limit, &out).is_some() {
            format!(
                "the transfer was killed or exceeded {} and was stopped.",
                crate::timefmt::duration(i64::try_from(self.link.limit).unwrap_or(i64::MAX))
            )
        } else if let Some(why) = refused {
            format!("the server refused the transfer. {why}")
        } else if status == 24 {
            "the files on the server changed during the transfer (rsync status 24).".to_owned()
        } else if CONNECTION_STATUSES.contains(&status) || output.contains("not responding") {
            format!("the connection broke (rsync status {status}).")
        } else {
            format!("rsync ended with status {status}.")
        };
        Err(Failure { reason, output })
    }

    /// A failed transfer makes no snapshot, so retention never runs, and a
    /// full disk stays full. One old snapshot goes per pull, and never below
    /// [`FLOOR`]: a server that writes the disk full on purpose cannot take
    /// the history with it.
    fn make_room(&self, mut failure: Failure) -> Failure {
        if !failure.output.contains("No space left on device") {
            return failure;
        }
        let (all, _) = self.valid_snapshots();
        let Some(oldest) = all.first().filter(|_| all.len() > FLOOR) else {
            failure.reason.push_str(" The backup disk is full.");
            return failure;
        };
        let path = self.snapshots_dir().join(&oldest.name);
        let path = path.display().to_string();
        let removed = self
            .btrfs(&["subvolume", "delete", &path])
            .is_some_and(|o| o.success());
        let name = &oldest.name;
        let _ = if removed {
            write!(
                failure.reason,
                " The backup disk is full; the oldest snapshot {name} was removed, the next pull goes on."
            )
        } else {
            write!(
                failure.reason,
                " The backup disk is full, and the oldest snapshot {name} could not be removed."
            )
        };
        failure
    }

    fn failures_file(&self) -> PathBuf {
        self.at("var/lib/offsite-pull/failures")
    }

    fn failures(&self) -> Failures {
        let text = std::fs::read_to_string(self.failures_file()).unwrap_or_default();
        let map = fields(&text);
        let number = |key: &str| numeric(map.get(key), 12).unwrap_or(0);
        Failures {
            count: u32::try_from(number("count")).unwrap_or(0),
            since: number("since"),
            alerted_at: number("alerted_at"),
        }
    }

    fn keep_failures(&self, failures: &Failures) {
        let _ = crate::fsutil::create_private_dir(&self.at("var/lib/offsite-pull"));
        let body = format!(
            "count={}\nsince={}\nalerted_at={}\n",
            failures.count, failures.since, failures.alerted_at
        );
        if crate::fsutil::write_atomic(&self.failures_file(), body.as_bytes(), 0o600).is_err() {
            (self.say)("offsite-pull: the number of failed pulls could not be kept.");
        }
    }

    /// Tells the server how the pull ended (V-189): its nightly message shows
    /// it. An older server refuses the request; the pull does not depend on it.
    fn tell_server(&self, result: &str) {
        let request = format!("{}{result}", crate::offsite::RESULT);
        let _ = self.run("ssh", &self.ssh_args(&[&self.link.target, &request]), 90);
    }

    /// A failed pull: counted, kept as evidence, told to the server; an alert
    /// once they fail for half an hour, then at most once a day (V-188, V-360).
    fn failed(&self, name: &str, started: i64, failure: &Failure) -> i32 {
        let now = (self.clock)();
        let mut failures = self.failures();
        failures.count += 1;
        if failures.count == 1 || failures.since == 0 {
            failures.since = started;
        }
        let mount = self.mount().display().to_string();
        let evidence = format!(
            "reason: {}\nfailure: {} in a row\nsnapshot: {name}\nstarted: {started}\n\n== output\n{}\n== findmnt\n{}\n== df\n{}\n",
            failure.reason,
            failures.count,
            tail_lines(&failure.output, 200),
            self.text("findmnt", &["--", &mount], 30)
                .unwrap_or_default(),
            self.text("df", &["-h", "--", &mount], 30)
                .unwrap_or_default(),
        );
        let evidence = self.keep_evidence("var/lib/offsite-pull", "pull", &evidence);
        self.tell_server(&format!(
            "status=failed count={} reason={}",
            failures.count,
            crate::offsite::plain_reason(&failure.reason)
        ));
        let when = |t: i64| crate::timefmt::format_epoch(t, &self.zone, "%Y-%m-%d %H:%M");
        let times = if failures.count == 1 {
            "1 pull failed".to_owned()
        } else {
            format!("{} pulls in a row failed", failures.count)
        };
        let mut message = format!(
            "⚠️ Offsite backup FAILED\nReason: {}\nFailing: {times}, since {}\n",
            failure.reason,
            when(failures.since)
        );
        if let Some(good) = self.valid_snapshots().0.iter().rfind(|s| !s.stale) {
            let _ = writeln!(message, "Last good copy: {}", snapshot_time(&good.name));
        }
        let schedule = crate::tick::conf::Config::load(&crate::paths::Paths::with_root(&self.root))
            .job("storage-pull")
            .expr_text
            .clone();
        let _ = write!(
            message,
            "Next: tried again with the next start ({schedule})"
        );
        if let Some(file) = evidence {
            let _ = write!(message, "\nEvidence: {}", file.display());
        }
        (self.say)(&message);
        let lasting = failures.count >= ALERT_AFTER && now - failures.since >= ALERT_SECONDS;
        let due =
            lasting && (failures.alerted_at == 0 || now - failures.alerted_at >= REMIND_AFTER);
        let mut code = if lasting { 1 } else { EXIT_RETRY };
        if due {
            code = self.deliver(&message, "pull-undelivered", 1);
            if code == 1 {
                failures.alerted_at = now;
            }
        }
        self.keep_failures(&failures);
        code
    }

    /// The pull works again: the count starts anew, and who was alerted hears
    /// that it is over. Without a name there was nothing new to fetch.
    fn recovered(&self, name: Option<&str>) {
        let failures = self.failures();
        if failures.alerted_at > 0 {
            // 0: an all-clear that could not be delivered before.
            let count = match failures.count {
                0 => String::new(),
                count => format!("{count} pulls in a row, "),
            };
            let message = format!(
                "{} Offsite backup works again\n{}\nFailed before: {count}since {}",
                super::message::ALL_CLEAR,
                name.map_or_else(
                    || "The server answers; there is nothing new to fetch".to_owned(),
                    |name| format!("New copy: {}", snapshot_time(name))
                ),
                crate::timefmt::format_epoch(failures.since, &self.zone, "%Y-%m-%d %H:%M")
            );
            if !(self.send)(&message) {
                // Stays for the next pull.
                (self.say)("offsite-pull: the all-clear could not be delivered.");
                self.keep_failures(&Failures {
                    count: 0,
                    ..failures
                });
                return;
            }
        }
        let _ = std::fs::remove_file(self.failures_file());
    }

    fn complete(&self, aio_folder: &str) -> Result<(), Failure> {
        let aio = format!("{aio_folder}/borg");
        {
            let repository = aio.as_str();
            let base = self.backup_dir().join(repository);
            // Real entries only: a symlink could point anywhere.
            let real = |name: &str, dir: bool| {
                std::fs::symlink_metadata(base.join(name)).is_ok_and(|m| {
                    if dir {
                        m.file_type().is_dir()
                    } else {
                        m.file_type().is_file()
                    }
                })
            };
            if !real("config", false) || !real("data", true) {
                return Err(fail(format!(
                    "the repository {repository} is incomplete (config or data is missing)."
                )));
            }
            if base.join("lock.exclusive").exists() {
                return Err(fail(format!(
                    "the repository {repository} contains a Borg exclusive lock (a writer was active or left a stale lock)."
                )));
            }
        }
        Ok(())
    }

    fn snapshot(&self, name: &str) -> Result<PathBuf, Failure> {
        let new = self.snapshots_dir().join(name);
        let (src, dst) = (
            self.backup_dir().display().to_string(),
            new.display().to_string(),
        );
        if !self
            .btrfs(&["subvolume", "snapshot", "-r", &src, &dst])
            .is_some_and(|o| o.success())
        {
            return Err(fail("btrfs subvolume snapshot failed."));
        }
        if !self.is_subvolume(&new) || !self.is_readonly(&new) {
            return Err(fail(format!(
                "the snapshot {name} is not a read-only subvolume."
            )));
        }
        let mount = self.mount().display().to_string();
        if !self
            .btrfs(&["filesystem", "sync", &mount])
            .is_some_and(|o| o.success())
        {
            return Err(fail(format!(
                "btrfs filesystem sync failed after creating the snapshot {name}."
            )));
        }
        Ok(new)
    }

    /// The valid snapshots and the number of foreign entries.
    pub(super) fn valid_snapshots(&self) -> (Vec<Snapshot>, usize) {
        let mut found = Vec::new();
        let mut foreign = 0;
        let Ok(entries) = std::fs::read_dir(self.snapshots_dir()) else {
            return (found, 0);
        };
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            let real_dir = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir());
            if parse_name(&name).is_none()
                || !real_dir
                || !self.is_subvolume(&path)
                || !self.is_readonly(&path)
            {
                foreign += 1;
                continue;
            }
            let stale = std::fs::read_to_string(path.join(MANIFEST))
                .is_ok_and(|t| t.lines().any(|l| l == "stale=yes"));
            found.push(Snapshot { name, stale });
        }
        found.sort_by(|a, b| a.name.cmp(&b.name));
        (found, foreign)
    }

    fn mark_stale(&self) -> std::io::Result<()> {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(self.backup_dir().join(MANIFEST))?;
        writeln!(file, "stale=yes")
    }

    /// Applies the retention rules after the snapshot `new`.
    fn retain(&self, new: &str, stale_run: bool) -> Retained {
        let (all, foreign) = self.valid_snapshots();
        let mut done = Retained {
            kept: all.len(),
            foreign,
            ..Retained::default()
        };
        if all.iter().map(|s| s.name.as_str()).max() != Some(new) {
            done.problem = Some(
                "the new snapshot is not the newest valid one; retention was skipped.".to_owned(),
            );
            return done;
        }
        let plan = retention_with(&all, stale_run, self.link.keep);
        for name in &plan.delete {
            let path = self.snapshots_dir().join(name).display().to_string();
            if self
                .btrfs(&["subvolume", "delete", &path])
                .is_some_and(|o| o.success())
            {
                done.removed += 1;
            } else {
                done.problem = Some(format!("the old snapshot {name} could not be deleted."));
            }
        }
        done.kept -= done.removed;
        done.rule = if stale_run {
            let stale = all.iter().filter(|s| s.stale).count();
            format!("{stale} of them stale before retention")
        } else {
            format!(
                "{} daily, {} weekly, {} monthly",
                plan.daily, plan.weekly, plan.monthly
            )
        };
        done
    }

    fn deliver(&self, message: &str, label: &str, code: i32) -> i32 {
        if (self.send)(message) {
            return code;
        }
        let _ = self.keep_evidence(
            "var/lib/offsite-pull",
            label,
            &format!("reason: the report could not be delivered (result status {EXIT_UNDELIVERED})\n\n{message}\n"),
        );
        (self.say)("offsite-pull: the report could not be delivered.");
        EXIT_UNDELIVERED
    }

    /// `storage pull --dry-run` (V-071): checks what a pull needs (disk, Btrfs
    /// layout, key, the server answering over SSH) and shows what retention
    /// would remove. No transfer, no snapshot, no state, no message. The
    /// process exit status: 0 if a pull could start now, else 1.
    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub fn pull_dry(&self) -> i32 {
        let _lock = match self.lock("offsite-pull") {
            Ok(Some(lock)) => lock,
            Ok(None) => {
                (self.say)("offsite-pull: another run is still active; this start does nothing.");
                return EXIT_BUSY;
            }
            Err(error) => {
                (self.say)(&format!("offsite-pull: {}", error.message()));
                return 1;
            }
        };
        let name = self.free_name((self.clock)());
        let say = |line: &str| (self.say)(line);
        say("Dry run: nothing is transferred, no snapshot is made, nothing is reported.");
        let mut problems = 0;
        let disk = self.checks(&name);
        match &disk {
            Ok(()) => say(&format!(
                "[ok]   backup disk at {} (Btrfs, @backup, @snapshots)",
                self.mount_text()
            )),
            Err(failure) => {
                problems += 1;
                say(&format!("[fail] {}", failure.reason));
            }
        }
        if std::fs::symlink_metadata(self.at(&self.link.key)).is_ok_and(|m| m.file_type().is_file())
        {
            say(&format!("[ok]   SSH key {}", self.link.key));
        } else {
            problems += 1;
            say(&format!("[fail] the SSH key {} is missing", self.link.key));
        }
        // No login and no command: the server only has to answer and refuse
        // (publickey), so no session starts and nothing is served.
        let probe = Command::new(
            "ssh",
            &self.ssh_args(&[
                "-o",
                "PreferredAuthentications=none",
                "-o",
                "PubkeyAuthentication=no",
                &self.link.target,
                "true",
            ]),
            Duration::from_mins(1),
        );
        match self.runner.run(&probe) {
            Ok(out) if out.combined().contains("Permission denied") => {
                say(&format!(
                    "[ok]   {} answers on port {}",
                    self.link.target, self.link.port
                ));
            }
            Ok(out) => {
                problems += 1;
                say(&format!(
                    "[fail] {} does not answer: {}",
                    self.link.target,
                    head_tail_lines(out.combined().trim(), 1, 2)
                ));
            }
            Err(error) => {
                problems += 1;
                say(&format!(
                    "[fail] ssh could not be started: {}",
                    error.message()
                ));
            }
        }
        if disk.is_ok() {
            let (all, foreign) = self.valid_snapshots();
            let plan = retention_with(&all, false, self.link.keep);
            say(&format!(
                "[note] {} snapshot(s) now; the next pull would create {name} and remove {} ({}/{}/{}; rule {}/{}/{})",
                all.len(),
                plan.delete.len(),
                plan.daily,
                plan.weekly,
                plan.monthly,
                self.link.keep.daily,
                self.link.keep.weekly,
                self.link.keep.monthly
            ));
            for old in &plan.delete {
                say(&format!("        would remove {old}"));
            }
            if foreign > 0 {
                say(&format!(
                    "        {foreign} foreign entr(ies) would stay untouched"
                ));
            }
        }
        if problems == 0 {
            say("A pull could start now.");
            0
        } else {
            say(&format!(
                "{problems} check(s) failed: a pull would fail now."
            ));
            1
        }
    }

    /// The whole pull; the process exit status.
    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub fn pull(&self) -> i32 {
        let _lock = match self.lock("offsite-pull") {
            Ok(Some(lock)) => lock,
            Ok(None) => {
                (self.say)("offsite-pull: another run is still active; this start does nothing.");
                return EXIT_BUSY;
            }
            // A lock that cannot be taken at all is a failure, not "busy".
            Err(error) => {
                let now = (self.clock)();
                let name = crate::timefmt::format_epoch(now, &self.zone, "%Y-%m-%d_%H%M");
                return self.failed(&name, now, &fail(error.message()));
            }
        };
        // An unattended start asks first and ends at once when there is
        // nothing to do (V-125); at a terminal the pull always runs.
        let mut served_backup = 0;
        let state = self.server_state();
        if let Some(ServerState {
            busy,
            backup,
            ports,
            version,
        }) = state
        {
            served_backup = backup;
            if !std::io::IsTerminal::is_terminal(&std::io::stderr()) {
                self.follow(version);
                if busy {
                    (self.say)(
                        "offsite-pull: the server is busy with a run; asking again at the next start.",
                    );
                    return 0;
                }
                if backup > 0 && self.fetched(backup) {
                    (self.say)("offsite-pull: no new backup on the server; nothing to fetch.");
                    // Otherwise two short drops days apart would add up.
                    self.recovered(None);
                    if let Some(ports) = ports {
                        self.look_at_ports(&ports);
                    }
                    return 0;
                }
            }
        }
        let started = (self.clock)();
        let name = self.free_name(started);
        self.step(&format!("pull {name}: no other pull is running"));
        let failed = |failure: &Failure| self.failed(&name, started, failure);
        if let Err(failure) = self.checks(&name) {
            return failed(&failure);
        }
        self.step(&format!(
            "backup disk ready at {} (Btrfs, @backup, @snapshots)",
            self.mount().display()
        ));
        let _ = std::fs::remove_file(self.backup_dir().join(MANIFEST));
        self.step("transfer from the server started (rsync over SSH; this takes as long as the changes need)");
        let (bytes, files) = match self.transfer() {
            Ok(Transfer::Done { bytes, files }) => (bytes, files),
            Ok(Transfer::Paused { bytes }) => {
                let done = bytes.map_or_else(String::new, |b| format!(" ({} so far)", iec(b)));
                (self.say)(&format!(
                    "offsite-pull: the server paused the session{done}; the transfer is continued with the next pull, no snapshot yet."
                ));
                return 0;
            }
            Ok(Transfer::Busy) => {
                (self.say)(
                    "offsite-pull: the server serves an older session or checks the repository; the next pull asks again.",
                );
                return 0;
            }
            Err(failure) => return failed(&self.make_room(failure)),
        };
        // I-7: rsync counts only this session; a fetch that was paused or
        // broke off before brought the rest. Against the last snapshot all
        // of it shows.
        let (bytes, files) = match self.brought() {
            Some((b, f)) => (bytes.max(Some(b)), files.max(Some(f))),
            None => (bytes, files),
        };
        let amount = match (bytes, files) {
            (Some(bytes), Some(files)) => format!("{} in {files} file(s)", iec(bytes)),
            _ => "amount unknown".to_owned(),
        };
        self.step(&format!("transfer finished: {amount}"));
        let manifest_text = {
            let path = self.backup_dir().join(MANIFEST);
            std::fs::symlink_metadata(&path)
                .is_ok_and(|m| m.file_type().is_file())
                .then(|| std::fs::read_to_string(path).ok())
                .flatten()
        };
        let manifest = match verify_manifest(manifest_text.as_deref(), (self.clock)(), &self.zone) {
            Ok(m) => m,
            Err(failure) => return failed(&failure),
        };
        self.step(&format!(
            "manifest of the server checked: {}",
            manifest.detail
        ));
        if let Err(failure) = self.complete(&manifest.aio_folder) {
            return failed(&failure);
        }
        self.step("backup complete (repositories and files present)");
        if manifest.stale && self.mark_stale().is_err() {
            return failed(&fail(
                "the stale marker could not be written to the manifest.",
            ));
        }
        if let Err(failure) = self.snapshot(&name) {
            return failed(&failure);
        }
        self.step(&format!("snapshot {name} created, retention follows"));
        if served_backup > 0 {
            let _ = crate::fsutil::create_private_dir(&self.at("var/lib/offsite-pull"));
            let _ = crate::fsutil::write_atomic(
                &self.fetched_stamp_file(),
                format!("{served_backup}\n").as_bytes(),
                0o600,
            );
        }
        let retained = self.retain(&name, manifest.stale);
        let duration = (self.clock)() - started;
        let mut result = format!(
            "status={} snapshot={name} seconds={duration} kept={}",
            if manifest.stale { "stale" } else { "ok" },
            retained.kept
        );
        if let Some(bytes) = bytes {
            let _ = write!(result, " bytes={bytes}");
        }
        if let Some((used, total, free)) = self.disk_space() {
            let percent = (used * 100).checked_div(total).unwrap_or(0);
            // The server keeps the bytes for its forecast.
            let _ = write!(result, " disk={percent} used={used} free={free}");
        }
        self.tell_server(&result);
        self.recovered(Some(&name));

        let snapshot = snapshot_time(&name);
        let mut summary = format!(
            "✅ Offsite backup OK\nNew copy: {snapshot}, {} kept ({}), {} removed\nTransferred: {amount} in {}\n",
            retained.kept,
            retained.rule,
            retained.removed,
            crate::timefmt::duration(duration)
        );
        if let Some(disk) = self.disk_summary() {
            let _ = writeln!(summary, "{disk}");
        }
        if retained.foreign > 0 {
            let _ = writeln!(
                summary,
                "Untouched: {} foreign item(s) in the snapshot directory",
                retained.foreign
            );
        }
        summary.push_str(&manifest.detail);
        (self.say)(&summary);

        // Each of these needs the operator; the good result itself is in the
        // nightly message of the server.
        let mut code = 0;
        if let Some(problem) = &retained.problem {
            let mut message = format!(
                "⚠️ Offsite backup OK, but old snapshots were not cleaned up\nReason: {problem}\nNew copy: {snapshot}"
            );
            if let Some(file) = self.keep_evidence("var/lib/offsite-pull", "retention", &message) {
                let _ = write!(message, "\nEvidence: {}", file.display());
            }
            (self.say)(&message);
            code = self.deliver(&message, "pull-undelivered", 1);
        }
        if let Some(note) = &manifest.note {
            let message = format!(
                "⚠️ Offsite backup is outdated\nReason: {note}.\nNew copy: {snapshot}, marked as stale; the good ones were kept\nTo do: check the nightly run on the server (axiom status)"
            );
            (self.say)(&message);
            code = code.max(self.deliver(&message, "pull-undelivered", 0));
        }
        if let Some(watchdog) = &manifest.watchdog {
            let message = format!(
                "⚠️ The monitor of the server is silent\nReason: {watchdog}\nOffsite backup: OK, new copy {snapshot}\nTo do: check the server (axiom status)"
            );
            (self.say)(&message);
            code = code.max(self.deliver(&message, "pull-undelivered", 0));
        }
        code
    }
}

#[cfg(test)]
mod tests;
