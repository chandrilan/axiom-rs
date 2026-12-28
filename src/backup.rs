//! The local Borg backup (`axiom backup run`): the managed Compose services
//! stand still while Borg reads the data, and every way out puts them back.

mod aio;
pub use aio::Outcome as AioOutcome;
pub mod manifest;
pub mod retention;
#[cfg(test)]
mod tests;

use crate::config::Config;
use crate::error::{Error, Result};
use crate::exec::{Command, LogOptions, Output, run_logged, run_or_stop, tail_lines};
use crate::fsutil;
use crate::job::Env;
use crate::lock::{Locks, MaintenanceLock, Mode};
use crate::notify::{Level, Why};
use crate::record::Evidence;
use crate::services::Managed;
use crate::snapshot;
use crate::state::{Ending, RunState};
use crate::storage;
use serde_json::json;
use std::cell::Cell;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A backup disk this full (percent) gets no new archive.
pub(crate) const DISK_MAX_PERCENT: u32 = 97;
/// Names AIO gives its archives (`<stamp>-nextcloud-aio` and, with the
/// additional backups switched on, `<stamp>-additional-docker-volumes` and
/// `<stamp>-additional-host-mounts`; one run, one stamp). Each is a series of
/// its own in the retention (V-141).
const AIO_ARCHIVE_NAMES: [&str; 3] = [
    "nextcloud-aio",
    "additional-docker-volumes",
    "additional-host-mounts",
];
/// Defaults of `BACKUP_KEEP_DAILY` and `BACKUP_KEEP_MONTHLY`.
pub(crate) const KEEP_DAILY: u32 = 30;
pub(crate) const KEEP_MONTHLY: u32 = 6;
/// Retention on a disk that is still full after the normal prune.
const EMERGENCY_KEEP_DAILY: u32 = 15;
const EMERGENCY_KEEP_MONTHLY: u32 = 3;
const REPOSITORY_ID: &str = "aio-borg";
const EXCLUDES: [&str; 8] = [
    "*/.cache/tealdeer",
    "*/.local/share/tldr",
    "/home/backup-puller/backup",
    // Logs of all stacks (V-037); `sh:` keeps `*` inside one directory level.
    "sh:/opt/docker/*/log",
    "/opt/docker/caddy/not-cs-log",
    // The copy of the system on a data disk (V-421).
    "*/.axiom-system",
    // Snapshots that wait for AIO's archive (V-450).
    "*/.axiom-kept",
    // The daily snapshots of chosen data (V-457).
    "*/.axiom-daily",
];

/// The repository is shared with AIO (V-121): wait for the other writer's Borg
/// lock, and give the cache resync after its archives more time.
const SHARED_LOCK_WAIT: &str = "3600";
const INFO_LIMIT: Duration = Duration::from_hours(3);
const SYNC_LIMIT: Duration = Duration::from_mins(5);
/// Defaults (hours) of `BACKUP_CREATE_LIMIT_HOURS`, `BACKUP_PRUNE_LIMIT_HOURS`
/// and `BACKUP_COMPACT_LIMIT_HOURS` (V-119).
const CREATE_HOURS: u32 = 6;
const PRUNE_HOURS: u32 = 2;
const COMPACT_HOURS: u32 = 6;

/// What the run needs from the configuration.
#[derive(Clone, Debug)]
pub struct Settings {
    pub hostname: String,
    pub repository: String,
    pub passphrase: String,
    /// `BACKUP_KEEP_DAILY`: days with a kept backup state (V-141).
    pub keep_daily: u32,
    /// `BACKUP_KEEP_MONTHLY`: months with a kept backup state.
    pub keep_monthly: u32,
    /// Time limits of `borg create`, `prune`/`delete` and `compact`.
    pub create_limit: Duration,
    pub prune_limit: Duration,
    pub compact_limit: Duration,
    pub aio_own: bool,
    /// `SNAPSHOT_KEEP_NIGHTS`: so many nights the snapshots stay.
    pub daily_nights: u64,
    /// Subvolumes saved with them though the backup does not read them.
    pub daily_paths: Vec<String>,
    /// V-460: the snapshot of `/` stays as the way back.
    pub way_back: bool,
}

fn hours(count: u32) -> Duration {
    Duration::from_hours(u64::from(count))
}

impl Settings {
    /// Reads `HOSTNAME`, `BORG_REPO` and `BORG_PASSPHRASE`.
    ///
    /// # Errors
    /// Configuration error if one of them is missing.
    pub fn from_config(config: &Config) -> Result<Self> {
        let need = |key: &str| {
            config
                .text(key)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| Error::config(format!("{key} is not set.")))
        };
        let keep = |key: &str, default: u32| -> Result<u32> {
            Ok(config
                .ranged(key)?
                .and_then(|found| u32::try_from(found).ok())
                .unwrap_or(default))
        };
        Ok(Self {
            aio_own: config.aio_own_backup(),
            daily_nights: config
                .ranged("SNAPSHOT_KEEP_NIGHTS")?
                .unwrap_or(crate::dailysnap::KEEP),
            daily_paths: config.paths("SNAPSHOT_PATHS").to_vec(),
            way_back: !crate::nightly::skipped_steps(config.text("NIGHTLY_SKIP"))
                .iter()
                .any(|step| step == "snapshot"),
            keep_daily: keep("BACKUP_KEEP_DAILY", KEEP_DAILY)?,
            keep_monthly: keep("BACKUP_KEEP_MONTHLY", KEEP_MONTHLY)?,
            create_limit: hours(keep("BACKUP_CREATE_LIMIT_HOURS", CREATE_HOURS)?),
            prune_limit: hours(keep("BACKUP_PRUNE_LIMIT_HOURS", PRUNE_HOURS)?),
            compact_limit: hours(keep("BACKUP_COMPACT_LIMIT_HOURS", COMPACT_HOURS)?),
            hostname: need("HOSTNAME")?,
            repository: need("BORG_REPO")?,
            passphrase: need("BORG_PASSPHRASE")?,
        })
    }
}

/// The three versioned lists a backup uses.
#[derive(Clone, Debug, Default)]
pub struct Lists {
    /// What Borg saves.
    pub targets: Vec<String>,
    /// Managed Compose files in startup order.
    pub compose: Vec<String>,
    /// `[[service]]` entries (V-134); none = everything is one unit.
    pub services: Vec<crate::lists::ServiceDef>,
}

/// One service of the configuration and what it keeps; all of them lie in
/// the one archive of a night (V-461).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    /// Name in the manifest; empty for a setup without services.
    pub name: String,
    pub paths: Vec<String>,
}

/// What is stopped and started together (V-134).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    /// Compose files to stop and start, in startup order.
    pub compose: Vec<String>,
    pub saved: Vec<Saved>,
}

fn find_root(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

impl Lists {
    /// The names this setup expects in every night's archive (the manifest);
    /// none without `[[service]]`.
    #[must_use]
    pub fn expected_archives(&self) -> Vec<String> {
        self.groups()
            .into_iter()
            .flat_map(|g| g.saved)
            .map(|a| a.name)
            .filter(|n| !n.is_empty())
            .collect()
    }

    /// Everything one night saves: the paths of all groups, without those
    /// that lie inside another one.
    #[must_use]
    pub fn paths(&self) -> Vec<String> {
        outermost(
            &self
                .groups()
                .into_iter()
                .flat_map(|g| g.saved)
                .flat_map(|s| s.paths)
                .collect::<Vec<_>>(),
        )
    }

    /// The groups of one run. Without `[[service]]`: one group with all
    /// targets and all files. Otherwise services joined by `needs` (both
    /// directions) are stopped together, so that dependent data stays
    /// consistent; a service that several others need is stopped once. What
    /// no service owns is `rest`, which stops nothing.
    #[must_use]
    pub fn groups(&self) -> Vec<Group> {
        if self.services.is_empty() {
            return vec![Group {
                compose: self.compose.clone(),
                saved: vec![Saved {
                    name: String::new(),
                    paths: self.targets.clone(),
                }],
            }];
        }
        let count = self.services.len();
        let mut parent: Vec<usize> = (0..count).collect();
        for (i, def) in self.services.iter().enumerate() {
            for need in &def.needs {
                if let Some(j) = self.services.iter().position(|d| &d.name == need) {
                    let (a, b) = (find_root(&mut parent, i), find_root(&mut parent, j));
                    parent[a.max(b)] = a.min(b);
                }
            }
        }
        let mut members: Vec<Vec<usize>> = Vec::new();
        let mut seen: Vec<usize> = Vec::new();
        for i in 0..count {
            let r = find_root(&mut parent, i);
            if let Some(at) = seen.iter().position(|x| *x == r) {
                members[at].push(i);
            } else {
                seen.push(r);
                members.push(vec![i]);
            }
        }
        let mut groups: Vec<Group> = members
            .iter()
            .map(|ids| Group {
                // Startup order of the managed list, not of the services.
                compose: self
                    .compose
                    .iter()
                    .filter(|file| {
                        ids.iter()
                            .any(|i| self.services[*i].compose.as_ref() == Some(*file))
                    })
                    .cloned()
                    .collect(),
                saved: ids
                    .iter()
                    .map(|i| Saved {
                        name: self.services[*i].name.clone(),
                        paths: self.services[*i].paths.clone(),
                    })
                    .collect(),
            })
            .collect();
        let owned: Vec<String> = self
            .services
            .iter()
            .flat_map(|d| d.paths.iter().cloned())
            .collect();
        let rest: Vec<String> = self
            .targets
            .iter()
            .filter(|t| !owned.contains(t))
            .cloned()
            .collect();
        if !rest.is_empty() {
            // A service of the operator may be called `rest` itself: what no
            // service owns joins it, so that the manifest names it once.
            let taken = groups
                .iter_mut()
                .flat_map(|g| g.saved.iter_mut())
                .find(|a| a.name == "rest");
            if let Some(saved) = taken {
                saved.paths.extend(rest);
            } else {
                groups.push(Group {
                    compose: Vec::new(),
                    saved: vec![Saved {
                        name: "rest".to_owned(),
                        paths: rest,
                    }],
                });
            }
        }
        groups
    }
}

/// `paths` without repetitions and without what lies inside another of them.
fn outermost(paths: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for path in paths {
        let inside = paths
            .iter()
            .any(|other| other != path && Path::new(path).starts_with(other));
        if !inside && !out.contains(path) {
            out.push(path.clone());
        }
    }
    out
}

/// Whether there is anything but folders at or below `path`; what cannot be
/// looked into counts as something.
fn holds_files(path: &Path) -> bool {
    let Ok(found) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !found.is_dir() {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return true;
    };
    entries.flatten().any(|entry| holds_files(&entry.path()))
}

/// The exclude rules of the archive with the system: the general ones, then
/// the targets, which stay whole, then what the system leaves out. A folder
/// with a target inside is only left out itself, Borg still looks into it
/// (`-pp:`; `--exclude` would not).
fn system_rules(targets: &[String]) -> Vec<String> {
    let targets: Vec<&str> = targets.iter().map(|t| t.trim_start_matches('/')).collect();
    EXCLUDES
        .iter()
        .map(|e| (*e).to_owned())
        .chain(targets.iter().map(|t| format!("+pp:{t}")))
        .chain(snapshot::SYSTEM_EXCLUDES.iter().map(|e| {
            if targets.iter().any(|t| Path::new(t).starts_with(e)) {
                format!("-pp:{e}")
            } else {
                (*e).to_owned()
            }
        }))
        .collect()
}

/// The snapshot of the system, and the paths it does not show.
struct System {
    view: snapshot::View,
    outside: Vec<String>,
}

pub use crate::job::RunFailure;

/// V-461: the series of the time with an archive per service (and one of the
/// system) end with the first night archive that holds their data; their
/// newest state then expires like the others. The system's only ends with an
/// archive that holds the system.
fn ended(keys: &[String], series: &[Vec<String>]) -> Vec<bool> {
    let newest = |key: &str| {
        keys.iter()
            .position(|k| k == key)
            .and_then(|i| series[i].iter().max())
    };
    let full = format!("host{}", retention::FULL);
    keys.iter()
        .zip(series)
        .map(|(key, stamps)| {
            let Some(suffix) = key.strip_prefix("host") else {
                return false;
            };
            let last = stamps.iter().max();
            suffix != retention::FULL
                && (newest(&full) > last
                    || (!suffix.is_empty() && suffix != "-system-disk" && newest("host") > last))
        })
        .collect()
}

/// What a snapshot of a group is made of, or why Borg has to read the live
/// data while the services stand.
fn group_parts(
    layout: &snapshot::Layout<'_>,
    group: &Group,
) -> std::result::Result<snapshot::Parts, String> {
    let mut parts = snapshot::Parts::default();
    for saved in &group.saved {
        for path in &saved.paths {
            if !Path::new(path).exists() {
                return Err(format!("{path} does not exist"));
            }
            let found = layout.parts(Path::new(path))?;
            parts.pieces.extend(found.pieces);
        }
    }
    snapshot::sort(&mut parts.pieces);
    parts.pieces.dedup();
    Ok(parts)
}

/// What the next run will do with snapshots, for the dry run (V-418).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnapshotPlan {
    /// The system disk is saved from a snapshot of `/`.
    pub system: bool,
    /// Per group of [`Lists::groups`]: whether a snapshot holds it, or why the
    /// services stand while Borg reads.
    pub groups: Vec<std::result::Result<(), String>>,
}

/// Looks only: which groups a snapshot can hold at this moment.
#[must_use]
pub fn snapshot_plan(env: &Env<'_>, lists: &Lists) -> SnapshotPlan {
    let layout = snapshot::Layout::read(env.runner, env.paths.root());
    let system = crate::btrfs::root_layout(env.runner).is_some()
        && layout.as_ref().is_ok_and(|l| l.system().is_ok());
    let groups = lists
        .groups()
        .iter()
        .map(|group| match &layout {
            Ok(layout) => group_parts(layout, group).map(drop),
            Err(reason) => Err(reason.clone()),
        })
        .collect();
    SnapshotPlan { system, groups }
}

/// Everything one backup run owns.
pub struct Backup<'a> {
    env: &'a Env<'a>,
    settings: &'a Settings,
    lists: &'a Lists,
    state: &'a RunState,
    /// Seconds since the epoch, read again each time (duration of the run).
    clock: &'a dyn Fn() -> i64,
    services: Managed<'a>,
    safe: Cell<bool>,
    /// What each Borg call said, for the evidence file.
    borg_log: String,
    /// The time stamp of this run's archives, AIO's too, so that
    /// the archives of one run are one backup state (V-141). Fixed at the
    /// start of the run; Borg's own placeholder would give each archive its
    /// own second.
    run_stamp: String,
    /// What Borg reads from a snapshot instead of the live tree (V-096):
    /// the binds, and the folder it runs in.
    view: Option<(Vec<(PathBuf, PathBuf)>, PathBuf)>,
    sleep: &'a dyn Fn(Duration),
    /// What became of AIO, where this run backs it up (V-411).
    aio: aio::Outcome,
    /// V-463: the snapshots of the system, for the second copy after the run.
    system_view: Option<snapshot::View>,
}

/// Borg exit status of a call that did not end normally counts as critical.
fn status_of(output: &Output) -> i32 {
    output.code().unwrap_or(99)
}

/// What `borg create --json` says: name, sizes as text and in bytes
/// (both "original|deduplicated").
#[derive(Debug, PartialEq, Eq)]
struct Created {
    name: String,
    sizes: String,
    bytes: String,
    original: u64,
    /// After compression, before deduplication; if Borg printed it.
    packed: Option<u64>,
    new: u64,
    /// `nfiles` of the statistics, if Borg printed it.
    files: Option<u64>,
}

/// Name and sizes of `borg create --json`.
fn parse_create(text: &str) -> std::result::Result<Created, String> {
    let root: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("not JSON: {error}"))?;
    let archive = root.get("archive").ok_or("no archive object")?;
    let name = archive
        .get("name")
        .and_then(serde_json::Value::as_str)
        .filter(|n| !n.is_empty())
        .ok_or("no archive name")?;
    let size = |field: &str| {
        archive
            .pointer(&format!("/stats/{field}"))
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| format!("no {field}"))
    };
    let (original, new) = (size("original_size")?, size("deduplicated_size")?);
    Ok(Created {
        name: name.to_owned(),
        sizes: format!("{}|{}", borg_size(original), borg_size(new)),
        bytes: format!("{original}|{new}"),
        original,
        packed: size("compressed_size").ok(),
        new,
        files: archive
            .pointer("/stats/nfiles")
            .and_then(serde_json::Value::as_u64),
    })
}

/// Decimal units with two decimals, like the text output of Borg.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn borg_size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "kB", "MB", "GB", "TB", "PB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.2} {}", UNITS[unit])
    }
}

impl<'a> Backup<'a> {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        env: &'a Env<'a>,
        settings: &'a Settings,
        lists: &'a Lists,
        state: &'a RunState,
        clock: &'a dyn Fn() -> i64,
        sleep: &'a dyn Fn(Duration),
    ) -> Self {
        Self {
            env,
            settings,
            lists,
            state,
            clock,
            services: {
                let mut services = Managed::new(env, state, &lists.compose, clock, sleep);
                services.keep_proxy();
                services
            },
            safe: Cell::new(true),
            borg_log: String::new(),
            run_stamp: String::new(),
            view: None,
            sleep,
            aio: aio::Outcome::default(),
            system_view: None,
        }
    }

    fn run_id(&self) -> &str {
        self.env.logger.run_id().as_str()
    }

    fn phase(&self, phase: &str) {
        if let Err(error) = self.state.set_phase(self.run_id(), phase) {
            self.env.logger.warn(&format!(
                "Cannot record the phase {phase}: {}",
                error.message()
            ));
        }
    }

    fn mount(&self) -> std::path::PathBuf {
        self.env.paths.backup_mount()
    }

    /// A Borg call: repository and passphrase only in its environment.
    fn borg(&mut self, limit: Duration, args: &[String]) -> Output {
        let mut refs: Vec<&str> = args.iter().map(String::as_str).collect();
        if !refs.is_empty() {
            refs.splice(1..1, ["--lock-wait", SHARED_LOCK_WAIT]);
        }
        let passphrase = &self.settings.passphrase;
        let command = match &self.view {
            None => Command::new("borg", &refs, limit),
            Some((binds, folder)) => {
                let wrapped = snapshot::wrapped(binds, folder, "borg", &refs);
                let wrapped: Vec<&str> = wrapped.iter().map(String::as_str).collect();
                Command::new("unshare", &wrapped, limit)
            }
        };
        let command = command
            .env("BORG_REPO", &self.settings.repository)
            // a renamed repository folder is a documented operation (V-132)
            .env("BORG_RELOCATED_REPO_ACCESS_IS_OK", "yes")
            .env("BORG_PASSPHRASE", passphrase);
        // AIO's archive is one of many per night: Borg must not forget its
        // files meanwhile and read all of them again (V-411).
        let command = if self.settings.aio_own {
            command.env("BORG_FILES_CACHE_TTL", "200")
        } else {
            command
        };
        let output = run_or_stop(
            self.env.runner,
            self.env.logger,
            &command,
            LogOptions::default(),
        );
        let mut text = output.stdout.clone();
        text.push_str(&output.stderr);
        let status = output
            .code()
            .map_or_else(|| "none".to_owned(), |c| c.to_string());
        let _ = writeln!(
            self.borg_log,
            "== {} (exit status {status})\n{}",
            command.display(),
            tail_lines(&text, 100)
        );
        output
    }

    fn borg_words(&mut self, limit: Duration, words: &[&str]) -> Output {
        let args: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
        self.borg(limit, &args)
    }

    /// An incident with an evidence file (never fails the caller).
    fn incident(&self, reason: &str) {
        let env = self.env;
        let mut evidence = Evidence::begin(reason, self.run_id());
        let calls = tail_lines(&self.borg_log, 300);
        evidence.add_text("Borg calls of this run", &calls);
        let phase = self.state.read().ok().flatten().map(|m| m.phase);
        evidence.add_system_state(env.runner, phase.as_deref(), &[self.mount().as_path()]);
        let recorder = env.recorder();
        let file = recorder.keep_evidence("backup", evidence);
        let details = file.map(|f| format!("evidence: {}", f.display()));
        recorder.note_incident("backup", reason, details.as_deref());
    }

    fn fail(&self, error: Error) -> RunFailure {
        RunFailure {
            error,
            // A stopped AIO keeps the marker for the recovery (V-411).
            safe: self.safe.get() && !self.aio.stopped,
        }
    }

    /// Whether the disk is too full (or unreadable) and why.
    fn disk_full(&self) -> Option<(Option<u32>, String)> {
        storage::disk_full(self.env.runner, &self.mount(), DISK_MAX_PERCENT)
    }

    fn prune(&mut self, daily: u32, monthly: u32) -> bool {
        self.prune_states_with(daily, monthly) == 0
            && self
                .borg_words(self.settings.compact_limit, &["compact"])
                .success()
    }

    /// Frees space on a full disk. `Ok(report)` when the disk is fine
    /// afterwards (the report is empty if nothing was needed), `Err(report)`
    /// when it is still full, unreadable or Borg failed.
    fn free_space_if_full(&mut self) -> std::result::Result<String, String> {
        let Some((used, before)) = self.disk_full() else {
            return Ok(String::new());
        };
        if used.is_none() {
            return Err(format!("{before}. Nothing was pruned"));
        }
        self.phase("borg-prune-disk-full");
        self.env.logger.warn(&format!(
            "{before}; pruning with the normal retention ({} daily, {} monthly) first.",
            self.settings.keep_daily, self.settings.keep_monthly
        ));
        if !self.prune(self.settings.keep_daily, self.settings.keep_monthly) {
            return Err(format!(
                "{before}; prune or compact with the normal retention failed"
            ));
        }
        let Some((used, now)) = self.disk_full() else {
            return Ok(format!(
                "{before}; prune and compact with the normal retention freed enough space"
            ));
        };
        if used.is_none() {
            return Err(format!("{before}; after the normal prune {now}"));
        }
        // The emergency retention is never longer than the normal one.
        let emergency_daily = EMERGENCY_KEEP_DAILY.min(self.settings.keep_daily);
        let emergency_monthly = EMERGENCY_KEEP_MONTHLY.min(self.settings.keep_monthly);
        self.env.logger.warn(&format!(
            "{now} after the normal prune; pruning with the emergency retention ({emergency_daily} daily, {emergency_monthly} monthly)."
        ));
        if !self.prune(emergency_daily, emergency_monthly) {
            return Err(format!(
                "{before}; prune or compact with the emergency retention failed"
            ));
        }
        let emergency = format!("{emergency_daily} daily, {emergency_monthly} monthly");
        match self.disk_full() {
            None => Ok(format!(
                "{before}; the emergency retention ({emergency}) freed enough space"
            )),
            Some((_, still)) => Err(format!(
                "{before}; still {still} after the emergency retention ({emergency})"
            )),
        }
    }

    fn check_hostname(&self) -> Result<()> {
        let command = Command::new("hostname", &[], Duration::from_secs(10));
        let out = self.env.runner.run(&command).ok().filter(Output::success);
        let Some(out) = out else {
            return Err(Error::failure("Cannot determine the system hostname."));
        };
        if out.stdout.trim() == self.settings.hostname {
            Ok(())
        } else {
            Err(Error::config(
                "Configured HOSTNAME does not match the system hostname; refusing to create or prune archives under a different name.",
            ))
        }
    }

    fn check_repository(&self) -> Result<()> {
        let mount = self.mount();
        for path in self.env.paths.required_mounts() {
            storage::require_mountpoint(self.env.runner, &path).map_err(Error::failure)?;
        }
        let repository = self.settings.repository.trim_end_matches('/');
        // `<mount>/<folder>/borg`: the folder is the one AIO uses (V-132).
        let shaped = Path::new(repository)
            .strip_prefix(&mount)
            .is_ok_and(|rest| rest.components().count() == 2 && rest.ends_with("borg"));
        if !shaped {
            return Err(Error::config(format!(
                "BORG_REPO must point to the Borg repository at {}/<folder>/borg.",
                mount.display()
            )));
        }
        let real = Path::new(repository);
        let is_dir = std::fs::symlink_metadata(real).is_ok_and(|m| m.file_type().is_dir());
        if !is_dir {
            return Err(Error::failure(format!(
                "The configured Borg repository is missing or is not a real directory: {repository}."
            )));
        }
        let resolved = real
            .canonicalize()
            .map_err(|_| Error::failure("Cannot resolve the configured Borg repository path."))?;
        if resolved != real {
            return Err(Error::failure(
                "The configured Borg repository path contains a symlink or non-canonical component.",
            ));
        }
        storage::require_available_space(self.env.runner, &mount, 1, 1).map_err(Error::failure)
    }

    /// After the stop of the services; on a failure restores them and aborts.
    fn stopped_or_abort(&mut self, stopped: bool) -> std::result::Result<(), RunFailure> {
        if self.services.stopped() {
            self.safe.set(false);
        }
        if stopped {
            return Ok(());
        }
        self.phase("restoring-services");
        if !self.restore_services(false) {
            let reason = "A service stop failed and restoration was incomplete.";
            self.incident(reason);
            return Err(self.fail(Error::failure(reason)));
        }
        self.safe.set(true);
        self.incident("A managed service could not be stopped safely; Borg was not started.");
        self.env.notify.notify(
            Level::Alert(Why::DataAtRisk),
            "AXIOM backup aborted",
            "A managed service could not be stopped safely. Borg was not started.",
            None,
        );
        Err(self.fail(Error::failure(
            "Backup aborted because a managed service could not be stopped.",
        )))
    }

    fn start_or_fail(
        &mut self,
        files: &[String],
        reason: &str,
    ) -> std::result::Result<(), RunFailure> {
        if self.services.start_files(files) {
            return Ok(());
        }
        self.incident(reason);
        Err(self.fail(Error::failure(reason)))
    }

    /// Starts every group whose snapshot is taken. With a pulled update they
    /// start with the old images (V-459); where those cannot be held, the
    /// group loses its snapshot and stands while Borg reads (V-212).
    fn start_after_snapshots(
        &mut self,
        groups: &[Group],
        views: &mut [Option<snapshot::View>],
    ) -> std::result::Result<(), RunFailure> {
        const REASON: &str = "A service did not start again after its snapshot.";
        let files = |views: &[Option<snapshot::View>]| -> Vec<String> {
            groups
                .iter()
                .zip(views)
                .filter(|(_, view)| view.is_some())
                .flat_map(|(group, _)| group.compose.iter().cloned())
                .collect()
        };
        let lanes = |views: &[Option<snapshot::View>]| -> Vec<Vec<String>> {
            groups
                .iter()
                .zip(views)
                .filter(|(_, view)| view.is_some())
                .map(|(group, _)| group.compose.clone())
                .collect()
        };
        let (env, now) = (self.env, (self.clock)());
        let started = files(views);
        if crate::updates::containers::has_pulled(env, &started, now) {
            let up = lanes(views);
            let done =
                crate::updates::containers::start_with_old_images(env, &started, now, || {
                    // V-507: inside the window of the old images.
                    self.services.raise(&up);
                    self.start_or_fail(&started, REASON)
                });
            if let Some(done) = done {
                return done;
            }
            for (group, view) in groups.iter().zip(views.iter_mut()) {
                if crate::updates::containers::has_pulled(env, &group.compose, now)
                    && let Some(mut view) = view.take()
                {
                    self.remove_snapshots(&mut view);
                }
            }
        }
        self.services.raise(&lanes(views));
        self.start_or_fail(&files(views), REASON)
    }

    /// Snapshots an interrupted run left behind.
    fn sweep_snapshots(&self) {
        if let Ok(layout) = snapshot::Layout::read(self.env.runner, self.env.paths.root()) {
            for reason in snapshot::sweep(&layout) {
                self.env.logger.warn(&reason);
            }
        }
    }

    fn remove_snapshots(&self, view: &mut snapshot::View) {
        for reason in view.drop_all(self.env.runner) {
            self.env.logger.warn(&reason);
        }
    }

    /// The snapshots of a stopped group; `None`: Borg reads it as it stands.
    fn snapshot_group(&self, group: &Group, n: usize) -> Option<snapshot::View> {
        let taken =
            snapshot::Layout::read(self.env.runner, self.env.paths.root()).and_then(|layout| {
                let parts = group_parts(&layout, group)?;
                // The snapshots of all groups exist side by side.
                snapshot::View::take(&layout, &parts.pieces, &format!("{}-{n}", self.run_id()))
            });
        match taken {
            Ok(view) => Some(view),
            Err(reason) => {
                self.env.logger.info(&format!(
                    "No snapshot, the services stand meanwhile: {reason}."
                ));
                None
            }
        }
    }

    /// V-470: what Borg is about to read stays as the snapshots of the day.
    fn keep_daily_snapshots<'v>(&self, views: impl Iterator<Item = &'v snapshot::View>) {
        let taken: Vec<(PathBuf, PathBuf)> = views
            .flat_map(snapshot::View::pairs)
            .map(|(from, at)| (from.to_path_buf(), at.to_path_buf()))
            .collect();
        let env = self.env;
        let complete = crate::dailysnap::Snapshots {
            runner: env.runner,
            root: env.paths.root(),
            zone: &env.zone,
            now: env.now,
            say: &|text| env.logger.info(text),
        }
        .keep(
            &taken,
            &self.settings.daily_paths,
            self.settings.daily_nights,
        );
        if !complete {
            env.logger
                .warn("Not every daily snapshot of the data is there; the log says which.");
        }
    }

    /// The system disk on `@` (V-096): the system snapshots stay on that
    /// disk, so the night's archive is the copy elsewhere. Taken while the
    /// services stand, so it holds what they keep there as they left it.
    fn snapshot_system(&self) -> (i32, Option<System>) {
        if self.services_layout().is_none() {
            return (0, None);
        }
        let taken =
            snapshot::Layout::read(self.env.runner, self.env.paths.root()).and_then(|layout| {
                let pieces = layout.system()?;
                let view =
                    snapshot::View::take(&layout, &pieces, &format!("{}-system", self.run_id()))?;
                let outside = self
                    .lists
                    .paths()
                    .iter()
                    .flat_map(|path| layout.outside(&pieces, Path::new(path)))
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>();
                Ok(System {
                    view,
                    outside: outermost(&outside),
                })
            });
        match taken {
            Ok(system) => (0, Some(system)),
            Err(reason) => {
                self.incident(&format!(
                    "The system was not saved: no snapshot of / ({reason}). A swap file in / prevents it; give it a subvolume of its own."
                ));
                (1, None)
            }
        }
    }

    /// V-460: before Borg, so that the way back is there if it fails.
    fn keep_way_back(&self, snapshot: &Path, proof: &MaintenanceLock) {
        let Some(root) = self.services_layout().filter(|_| self.settings.way_back) else {
            return;
        };
        if let Err(error) =
            crate::systemsnap::keep(self.env, &root, snapshot, proof, self.settings.daily_nights)
        {
            self.env.logger.warn(&format!(
                "The snapshot of / was not kept as the way back: {}",
                crate::error::sentence(error.message())
            ));
        }
    }

    fn services_layout(&self) -> Option<crate::btrfs::Root> {
        crate::btrfs::root_layout(self.env.runner)
    }

    /// Records what runs; nothing is stopped yet.
    fn begin_services(&mut self) -> std::result::Result<(), RunFailure> {
        let began = self.services.begin();
        if self.services.stopped() {
            self.safe.set(false);
        }
        began.map_err(|error| RunFailure { error, safe: true })
    }

    fn restore_services(&mut self, keep_plan: bool) -> bool {
        self.services.restore(keep_plan)
    }

    /// The one `borg create` of the night (V-461): `<stamp>-<host>-full` with
    /// the system in it, `<stamp>-<host>` without.
    fn create_night(
        &mut self,
        system: Option<&System>,
        views: &[Option<snapshot::View>],
    ) -> (i32, Option<Created>) {
        let mut data: Vec<(PathBuf, PathBuf)> = views
            .iter()
            .flatten()
            .flat_map(|view| view.binds.clone())
            .collect();
        snapshot::sort_binds(&mut data);
        let targets = self.lists.paths();
        let host = &self.settings.hostname;
        let stamp = if self.run_stamp.is_empty() {
            "{utcnow:%Y%m%d_%H%M%S}".to_owned()
        } else {
            self.run_stamp.clone()
        };
        let Some((system, top)) =
            system.and_then(|s| Some((s, s.view.binds.first().map(|(from, _)| from.clone())?)))
        else {
            let target = format!("{stamp}-{host}");
            let excludes: Vec<String> = EXCLUDES.iter().map(|e| (*e).to_owned()).collect();
            if !data.is_empty() {
                self.view = Some((data, PathBuf::from("/")));
            }
            let made = self.create_archive(&target, "", &excludes, &targets);
            self.view = None;
            return made;
        };
        let target = format!("{stamp}-{host}{}", retention::FULL);
        // The snapshot's own path differs every night, and Borg would read
        // every file again: it is shown at one that does not change.
        let folder = self.env.paths.run_dir().join("backup-view");
        if let Err(error) = fsutil::create_private_dir(&folder) {
            self.incident(&format!(
                "Cannot create {}: {}",
                folder.display(),
                error.message()
            ));
            return (2, None);
        }
        let mut binds = vec![(top, folder.clone())];
        binds.extend(system.view.binds[1..].iter().map(|(from, at)| {
            (
                from.clone(),
                folder.join(at.strip_prefix("/").unwrap_or(at)),
            )
        }));
        binds.extend(data);
        let mut paths = vec![".".to_owned()];
        paths.extend(system.outside.iter().cloned());
        self.view = Some((binds, folder));
        let made = self.create_archive(&target, "", &system_rules(&targets), &paths);
        self.view = None;
        made
    }

    /// `borg create` of the archive `target`; `series` names it in the
    /// history.
    fn create_archive(
        &mut self,
        target: &str,
        series: &str,
        excludes: &[String],
        paths: &[String],
    ) -> (i32, Option<Created>) {
        let began = (self.clock)();
        self.phase("borg-create");
        let mut args: Vec<String> = ["create", "--json", "--compression", "zstd,3"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        for pattern in excludes {
            if pattern.starts_with("+pp:") || pattern.starts_with("-pp:") {
                args.push(format!("--pattern={pattern}"));
            } else {
                args.push("--exclude".to_owned());
                args.push(pattern.clone());
            }
        }
        args.push(format!("::{target}"));
        args.extend(paths.iter().cloned());
        let env = self.env;
        let limit = self.settings.create_limit;
        let extra = String::new;
        // V-171: progress and an alert when nothing moves for 30 minutes.
        let spec = crate::progress::Spec {
            name: "backup-create",
            interval: crate::progress::INTERVAL,
            stall_after: crate::progress::STALL_AFTER,
            extra: &extra,
        };
        let output = crate::progress::watch(env, &spec, || self.borg(limit, &args));
        let status = status_of(&output);
        if status < 2 {
            let made = self.parse_created(&output);
            if let Some(made) = &made {
                self.history_archive(series, made, (self.clock)() - began);
            }
            return (status, made);
        }
        (status, None)
    }

    /// The end of a night in which `borg create` failed critically:
    /// everything is restored, nothing is pruned.
    fn critical_failure(&mut self, status: i32) -> RunFailure {
        self.phase("restoring-services");
        if !self.restore_services(false) {
            let reason = "Borg create failed and service restoration was incomplete.";
            self.incident(reason);
            return self.fail(Error::failure(reason));
        }
        self.safe.set(true);
        self.incident(&format!(
            "borg create failed with critical exit status {status}; prune and compact were not run."
        ));
        self.env.notify.notify(
            Level::Alert(Why::DataAtRisk),
            "AXIOM Borg backup failed",
            &format!(
                "borg create exited with status {status}. Prune and compact were not run; updates are not part of this package."
            ),
            None,
        );
        self.fail(Error::failure(format!(
            "Borg create failed with critical exit status {status}."
        )))
    }

    /// The configured services of which the night's archive holds nothing
    /// to speak of: a path is missing or without any file.
    fn without_data(&self) -> Vec<String> {
        self.lists
            .groups()
            .iter()
            .flat_map(|group| &group.saved)
            .filter(|saved| !saved.name.is_empty())
            .filter(|saved| !saved.paths.iter().all(|p| holds_files(Path::new(p))))
            .map(|saved| saved.name.clone())
            .collect()
    }

    /// V-140: every service the configuration expects is in the night's
    /// archive; one that is not is an incident, the rest goes to the
    /// manifest.
    fn confirm_archives(&self, night: Option<&Created>, without: &[String]) {
        let Some(night) = night else {
            return;
        };
        // An archive without a single file means a target that was not there.
        if night.files == Some(0) {
            self.incident(&format!(
                "Borg created an archive without any file: {}. A configured target may be missing or empty.",
                night.name
            ));
        }
        let expected = self.lists.expected_archives();
        if expected.is_empty() {
            return;
        }
        let confirmed: Vec<String> = expected
            .into_iter()
            .filter(|name| !without.contains(name))
            .collect();
        if let Err(error) = manifest::record(
            &self.env.paths.backup_archives_file(),
            &confirmed,
            (self.clock)(),
        ) {
            self.env.logger.warn(&format!(
                "Cannot write the archive manifest: {}",
                error.message()
            ));
        }
        if !without.is_empty() {
            self.incident(&format!(
                "These configured services have no data in the archive (a path is missing or empty): {}.",
                without.join(", ")
            ));
        }
    }

    fn parse_created(&self, output: &Output) -> Option<Created> {
        match parse_create(&output.stdout) {
            Ok(created) => Some(created),
            Err(reason) => {
                self.incident(&format!(
                    "The output of borg create has an unknown format ({reason}); the archive name and sizes are missing from the report. Update AXIOM or Borg."
                ));
                None
            }
        }
    }

    /// For the nightly message: archive name and sizes of `create --json`;
    /// with AIO's one line with the summed sizes.
    fn record_archive_facts(&self, created: &[Created]) {
        let facts = self.env.facts;
        let Some(first) = created.first() else {
            return;
        };
        let name = if created.len() == 1 {
            first.name.clone()
        } else {
            // Without a suffix: `<date>_<time>-<host>`.
            let stem = retention::stamp_of(&first.name, &self.settings.hostname)
                .unwrap_or_else(|| first.name.clone());
            format!(
                "{stem}-{} ({} archives)",
                self.settings.hostname,
                created.len()
            )
        };
        let original: u64 = created.iter().map(|c| c.original).sum();
        let new: u64 = created.iter().map(|c| c.new).sum();
        facts.add(self.env.logger, "backup_archive", &name);
        facts.add(
            self.env.logger,
            "backup_size",
            &format!("{}|{}", borg_size(original), borg_size(new)),
        );
        facts.add(
            self.env.logger,
            "backup_bytes",
            &format!("{original}|{new}"),
        );
        facts.add(self.env.logger, "backup_count", &created.len().to_string());
        facts.add(self.env.logger, "backup_repository", REPOSITORY_ID);
    }

    /// The freshness marker, only after create, sync and restoration.
    fn record_success(&self) -> bool {
        let body = format!(
            "format=1\ntimestamp={}\nhostname={}\nrun_id={}\n",
            (self.clock)(),
            self.settings.hostname,
            self.run_id()
        );
        fsutil::write_atomic(
            &self.env.paths.backup_success_file(),
            body.as_bytes(),
            0o600,
        )
        .is_ok()
    }

    fn sync(&self, limit: Duration) -> i32 {
        let command = Command::new("sync", &[], limit);
        run_logged(
            self.env.runner,
            self.env.logger,
            &command,
            LogOptions::default(),
        )
        .map_or(127, |o| status_of(&o))
    }

    /// Everything after a successful create that needs the services down or
    /// just restored; returns the sync and marker statuses.
    fn after_create(&mut self) -> std::result::Result<(i32, i32), RunFailure> {
        self.phase("restoring-services");
        if !self.restore_services(false) {
            let reason = "Borg create finished, but service restoration was incomplete.";
            self.incident(reason);
            return Err(self.fail(Error::failure(reason)));
        }
        self.safe.set(!self.aio.stopped);
        // The restart may have started pulled images (V-136, 6).
        crate::updates::containers::observe_restart(self.env, (self.clock)());
        self.phase("sync");
        let sync = self.sync(SYNC_LIMIT);
        let marker = i32::from(!(sync == 0 && self.record_success()));
        if sync == 0 {
            self.record_aio_success();
        }
        Ok((sync, marker))
    }

    fn housekeeping(&mut self) -> (i32, i32, i32) {
        self.phase("borg-prune");
        let mut prune = self.prune_states();
        if prune == 0 {
            prune = self.remove_checkpoints();
        }
        self.phase("borg-compact");
        let compact = status_of(&self.borg_words(self.settings.compact_limit, &["compact"]));
        self.phase("final-sync");
        let sync = self.sync(SYNC_LIMIT);
        (prune, compact, sync)
    }

    /// Deletes what interrupted runs left behind (V-247): `….checkpoint`
    /// archives of this host's series that are older than a day. Borg hides
    /// them, so the retention never sees them; only after a successful run,
    /// else a checkpoint may be the progress of a first large backup. Returns
    /// the worst status of the list and delete calls.
    fn remove_checkpoints(&mut self) -> i32 {
        let listed = self.borg_words(
            self.settings.prune_limit,
            &["list", "--short", "--consider-checkpoints"],
        );
        let status = status_of(&listed);
        if status >= 2 {
            return status;
        }
        // The stamps of the archive names are UTC.
        let cutoff = crate::timefmt::format_epoch(
            (self.clock)() - 86_400,
            &jiff::tz::TimeZone::UTC,
            "%Y%m%d_%H%M%S",
        );
        let old: Vec<String> = listed
            .stdout
            .lines()
            .map(str::trim)
            .filter(|name| {
                retention::checkpoint_base(name)
                    .and_then(|base| retention::stamp_of(base, &self.settings.hostname))
                    .is_some_and(|stamp| stamp < cutoff)
            })
            .map(str::to_owned)
            .collect();
        let mut worst = status;
        for name in old {
            let target = format!("::{name}");
            let out = self.borg_words(self.settings.prune_limit, &["delete", "--list", &target]);
            worst = worst.max(status_of(&out));
        }
        worst
    }

    /// The archives of one run are
    /// kept or removed together, AIO's included (V-141). Returns the worst
    /// status of the list and delete calls.
    fn prune_states(&mut self) -> i32 {
        self.prune_states_with(self.settings.keep_daily, self.settings.keep_monthly)
    }

    /// The same with a given retention (the emergency one). Every suffix is a
    /// series of its own, the services of older nights too, so that archives
    /// of one run with different stamps never replace each other; the states
    /// are the days and months over all series. Returns the worst status of
    /// the list and delete calls.
    fn prune_states_with(&mut self, daily: u32, monthly: u32) -> i32 {
        let host = self.settings.hostname.clone();
        // Every archive of the repository; what is not ours has no stamp
        // of these series and stays untouched.
        let listed = self.borg_words(self.settings.prune_limit, &["list", "--short"]);
        let status = status_of(&listed);
        if status >= 2 {
            return status;
        }
        let names: Vec<String> = listed.stdout.lines().map(|n| n.trim().to_owned()).collect();
        // (series, stamp) of an archive: this host's, AIO's three.
        let classify = |name: &str| -> Option<(String, String)> {
            if let Some((stamp, suffix)) = retention::series_of(name, &host) {
                return Some((format!("host{suffix}"), stamp));
            }
            AIO_ARCHIVE_NAMES.iter().find_map(|aio| {
                retention::stamp_of(name, aio).map(|stamp| (format!("aio-{aio}"), stamp))
            })
        };
        let mut keys: Vec<String> = names
            .iter()
            .filter_map(|n| classify(n).map(|(key, _)| key))
            .collect();
        keys.sort();
        keys.dedup();
        let series: Vec<Vec<String>> = keys
            .iter()
            .map(|key| {
                names
                    .iter()
                    .filter_map(|n| classify(n))
                    .filter(|(k, _)| k == key)
                    .map(|(_, stamp)| stamp)
                    .collect()
            })
            .collect();
        let kept = retention::keep(
            &series,
            &ended(&keys, &series),
            daily as usize,
            monthly as usize,
        );
        let mut worst = status;
        for name in &names {
            let Some((key, stamp)) = classify(name) else {
                continue;
            };
            let Some(index) = keys.iter().position(|k| *k == key) else {
                continue;
            };
            if kept[index].contains(&stamp) {
                continue;
            }
            let target = format!("::{name}");
            let out = self.borg_words(self.settings.prune_limit, &["delete", "--list", &target]);
            worst = worst.max(status_of(&out));
        }
        worst
    }

    /// The event `arc`: one archive, what it holds and how long it took.
    fn history_archive(&self, name: &str, made: &Created, seconds: i64) {
        let Some(history) = self.env.history else {
            return;
        };
        let mut fields = vec![
            ("n", json!(name)),
            ("o", json!(made.original)),
            ("w", json!(made.new)),
            ("d", json!(seconds)),
        ];
        fields.extend(made.packed.map(|v| ("c", json!(v))));
        fields.extend(made.files.map(|v| ("f", json!(v))));
        history.record(self.env.logger, (self.clock)(), "arc", None, &fields);
    }

    fn history_bkp(&self, status: &str, seconds: i64) {
        if let Some(history) = self.env.history {
            history.record(
                self.env.logger,
                self.env.now,
                "bkp",
                None,
                &[("st", json!(status)), ("d", json!(seconds))],
            );
        }
    }

    fn begin_marker(&self, proof: &MaintenanceLock) -> Result<()> {
        let boot_id =
            std::fs::read_to_string(self.env.paths.proc_dir().join("sys/kernel/random/boot_id"))
                .map_or_else(|_| "unknown".to_owned(), |t| t.trim().to_owned());
        let warning = self.state.begin(
            proof,
            self.run_id(),
            &boot_id,
            std::process::id(),
            self.env.now,
        )?;
        if let Some(text) = warning {
            self.env.logger.warn(&text);
        }
        Ok(())
    }

    /// `axiom backup run`.
    ///
    /// The caller holds the maintenance lock. On failure the services were
    /// restored if they had been stopped (or the failure says they were
    /// not); the caller concludes the run marker with `RunFailure::safe`.
    ///
    /// # Errors
    /// The reason the run stopped, after incident and message were written.
    pub fn run(
        &mut self,
        proof: &MaintenanceLock,
        locks: &Locks,
    ) -> std::result::Result<(), RunFailure> {
        let outcome = self.run_inner(proof, locks);
        // Every way out puts the services back.
        if self.services.stopped() {
            self.env
                .logger
                .warn("Attempting to restore managed services before leaving the backup run.");
            if self.restore_services(false) {
                self.safe.set(!self.aio.stopped);
            }
        }
        self.start_left_aio(proof);
        // V-421: with the services back; beside the backup, not part of it.
        let mut view = self.system_view.take();
        if outcome.is_ok() {
            let root = view
                .as_ref()
                .and_then(|view| view.binds.first())
                .map(|(from, _)| from.as_path());
            crate::systemdisk::copy::run(self.env, root);
        }
        if let Some(view) = &mut view {
            self.remove_snapshots(view);
        }
        outcome.and_then(|()| self.aio_verdict())
    }

    #[allow(clippy::too_many_lines)]
    fn run_inner(
        &mut self,
        proof: &MaintenanceLock,
        locks: &Locks,
    ) -> std::result::Result<(), RunFailure> {
        let early = |error: Error| RunFailure { error, safe: true };
        self.check_hostname().map_err(early)?;
        self.check_repository().map_err(early)?;
        // V-150: a full check (AXIOM's own or somebody's by hand) holds the
        // repository; waiting for it is no failure.
        if let Some(reason) = crate::repohold::reason(self.env.paths, &self.env.zone) {
            self.env
                .logger
                .info(&format!("Backup postponed: {reason}."));
            return Ok(());
        }
        if let Some(reason) = crate::repohold::foreign(
            self.env.paths,
            self.env.runner,
            Path::new(self.settings.repository.trim_end_matches('/')),
        ) {
            self.env
                .logger
                .info(&format!("Backup postponed: {reason}."));
            if let Some((level, text)) =
                crate::repohold::foreign_notice(self.env.paths, self.env.now, &reason)
            {
                self.env.notify.notify(
                    level,
                    "AXIOM backup waits for a foreign process",
                    &text,
                    None,
                );
            }
            return Ok(());
        }
        crate::repohold::clear_foreign(self.env.paths);
        let Some(repository) = locks
            .repository(REPOSITORY_ID, Mode::Exclusive)
            .map_err(early)?
        else {
            return Err(early(Error::failure(
                "The Borg repository is busy; backup was deferred.",
            )));
        };
        if !self.borg_words(INFO_LIMIT, &["info"]).success() {
            let reason =
                "The Borg repository failed its read-only access check; no services were stopped.";
            self.incident(reason);
            return Err(early(Error::failure(reason)));
        }
        self.begin_marker(proof).map_err(early)?;
        self.phase("backup-preflight");
        self.safe.set(true);
        let started = (self.clock)();
        self.run_stamp = jiff::Timestamp::from_second(started)
            .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
            .strftime("%Y%m%d_%H%M%S")
            .to_string();

        match self.free_space_if_full() {
            Err(report) => {
                let _ = self.state.finish(self.run_id());
                let reason = format!("Backup not started: {report}. No services were stopped.");
                self.incident(&reason);
                // V-234: said at once, also at night.
                self.env.notify.notify_direct(
                    Level::Alert(Why::DataAtRisk),
                    "AXIOM backup not started: backup disk full",
                    &format!(
                        "{} No services were stopped and no archive was created. Free space on the backup disk{}.",
                        crate::error::sentence(&report),
                        if self.env.aio { "; the AIO backup is held back as well" } else { "" }
                    ),
                    None,
                );
                return Err(early(Error::failure(format!(
                    "Backup not started: {report}."
                ))));
            }
            Ok(report) if !report.is_empty() => {
                self.incident(&format!(
                    "The backup disk was full: {report}. The backup continues."
                ));
                self.env.notify.notify(
                    Level::Alert(Why::ActionNeeded("axiom status")),
                    "AXIOM backup disk was full: space freed",
                    &format!(
                        "{} The backup continues. Check what fills the backup disk.",
                        crate::error::sentence(&report)
                    ),
                    None,
                );
            }
            Ok(_) => {}
        }

        crate::web::store::copies(self.env.paths, self.env.logger);
        self.begin_services()?;
        self.sweep_snapshots();
        // V-398: inside the archive, so that it says what it was taken from.
        crate::systemdisk::layout::record(self.env, &self.lists.targets);
        // V-429: beside the repository.
        if let Some(beside) = Path::new(self.settings.repository.trim_end_matches('/')).parent() {
            crate::systemdisk::copy::keep_binary(self.env, beside);
        }
        // V-503: one standstill for AIO and the services, so that all
        // snapshots show the same moment.
        let held = if self.settings.aio_own {
            Some(crate::aio::control::Held::new(proof, &repository).map_err(early)?)
        } else {
            None
        };
        // V-458: all services stop, all snapshots are taken, all start again.
        // V-507: AIO and the groups stop side by side.
        let groups = self.lists.groups();
        let lanes: Vec<Vec<String>> = groups.iter().map(|g| g.compose.clone()).collect();
        let lanes = self.services.begin_stop(&lanes);
        let env = self.env;
        let (mut aio, done) = std::thread::scope(|scope| {
            let down = lanes
                .as_deref()
                .map(|lanes| scope.spawn(move || crate::services::down_all(env, lanes)));
            let aio = held.and_then(|held| self.aio_halt(held));
            (aio, down.and_then(|down| down.join().ok()))
        });
        let stopped = done.is_some_and(|done| self.services.end_stop(&done));
        if let Err(mut failure) = self.stopped_or_abort(stopped) {
            // AIO must not wait for the recovery.
            self.start_left_aio(proof);
            failure.safe = !self.aio.stopped && !self.services.stopped();
            return Err(failure);
        }
        let without = self.without_data();
        if let Some(aio) = &mut aio {
            self.aio_snapshot_halted(aio);
        }
        let (mut create, system) = self.snapshot_system();
        let mut views: Vec<Option<snapshot::View>> = groups
            .iter()
            .enumerate()
            .map(|(n, group)| self.snapshot_group(group, n))
            .collect();
        self.start_after_snapshots(&groups, &mut views)?;
        // V-470: what AXIOM saves itself is a snapshot of the day.
        self.keep_daily_snapshots(
            views
                .iter()
                .flatten()
                .chain(aio.as_ref().and_then(|aio| aio.view.as_ref())),
        );
        if let Some((top, _)) = system.as_ref().and_then(|s| s.view.binds.first()) {
            self.keep_way_back(top, proof);
        }
        let aio_made = held
            .zip(aio)
            .and_then(|(held, aio)| self.aio_save(held, aio));
        let (status, made) = self.create_night(system.as_ref(), &views);
        self.system_view = system.map(|system| system.view);
        for view in views.iter_mut().flatten() {
            self.remove_snapshots(view);
        }
        if status >= 2 {
            // V-212: no new image without a confirmed backup.
            for group in &groups {
                crate::updates::containers::hold_old_images(
                    self.env,
                    &group.compose,
                    (self.clock)(),
                );
            }
        } else {
            create = create.max(status);
        }
        self.confirm_archives(made.as_ref(), &without);
        // AIO's last: the report takes its name from the first.
        let created: Vec<Created> = made.into_iter().chain(aio_made).collect();
        self.record_archive_facts(&created);
        if status >= 2 {
            return Err(self.critical_failure(status));
        }
        let (sync, marker) = self.after_create()?;
        let (prune, compact, final_sync) = self.housekeeping();

        self.phase("reporting");
        let seconds = (self.clock)() - started;
        let result = format!(
            "create={create}, prune={prune}, compact={compact}, sync={sync}, final-sync={final_sync}, services=restored, freshness-marker={}; duration={seconds}s",
            i32::from(marker == 0)
        );
        self.services.report_not_staying_up();
        if create == 1 || prune != 0 || compact != 0 || sync != 0 || final_sync != 0 || marker != 0
        {
            self.env
                .logger
                .warn(&format!("Backup completed with warnings: {result}"));
            self.history_bkp("warn", seconds);
            self.incident(&format!("Backup completed with warnings: {result}"));
            // V-157: the archive exists; warnings are an alert only when they repeat.
            let (level, text) = crate::streak::level(
                self.env.paths,
                "backup-warnings",
                self.env.now,
                &format!(
                    "{} The backup archive was created, but review the Borg output.",
                    crate::error::sentence(&result)
                ),
                Why::ActionNeeded("axiom backup check --quick"),
            );
            self.env
                .notify
                .notify(level, "AXIOM backup completed with warnings", &text, None);
            self.finish_marker();
            return Ok(());
        }
        self.env
            .facts
            .add(self.env.logger, "backup_duration", &seconds.to_string());
        self.history_bkp("ok", seconds);
        self.env
            .notify
            .notify(Level::Info, "AXIOM backup completed", &result, None);
        self.finish_marker();
        self.env
            .logger
            .info(&format!("Backup run completed: {result}"));
        Ok(())
    }

    /// The run marker goes, unless AIO still has to be started by the
    /// recovery.
    fn finish_marker(&self) {
        if !self.aio.stopped {
            let _ = self.state.finish(self.run_id());
        }
    }

    /// The marker ending that matches a failure.
    #[must_use]
    pub fn ending(failure: &RunFailure) -> Ending {
        failure.ending()
    }
}
