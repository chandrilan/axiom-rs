//! Offsite delivery on the server: `axiom offsite serve` (the forced SSH
//! command of `backup-puller`) and `axiom offsite check`.
//!
//! A session exports the Borg repository read-only (bind mount) under
//! a shared repository lock and lets `rrsync` serve exactly one pull. The
//! gate refuses when anything could make the copy inconsistent.

use crate::config::Config;
use crate::error::{Error, Result};
use crate::exec::{Command, LogOptions, run_logged};
use crate::fsutil::{OwnerCheck, write_atomic};
use crate::job::Env;
use crate::lock::{Lock, Locks, Mode};
use crate::notify::{Level, Why};
use crate::record::Evidence;
use crate::state::{RunState, RunStatus};
use serde_json::json;
use std::fmt::Write as _;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The user whose forced command starts a session.
pub const PULL_USER: &str = "backup-puller";
const MANIFEST: &str = "OFFSITE-MANIFEST.txt";
const POLL: Duration = Duration::from_secs(30);
const NOTE_EVERY: u64 = 300;
const UMOUNT_ATTEMPTS: u32 = 5;
const REQUEST_SHOWN: usize = 200;
/// The folder of the AIO repository on the backup disk when the configured
/// path does not say otherwise (V-132).
pub const DEFAULT_AIO_FOLDER: &str = "nextcloud-aio";

/// The three limits, in seconds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub wait: u64,
    pub max_age: u64,
    pub max_session: u64,
    /// Folder of the AIO repository on the backup disk (V-132).
    pub aio_folder: String,
}

impl Settings {
    /// # Errors
    /// A value is outside its range (exit 3).
    pub fn from_config(config: &Config, paths: &crate::paths::Paths) -> Result<Self> {
        let value =
            |key: &str, default: u64| -> Result<u64> { Ok(config.ranged(key)?.unwrap_or(default)) };
        Ok(Self {
            wait: value("OFFSITE_WAIT_SECONDS", 5400)?,
            max_age: value("OFFSITE_MAX_AGE_SECONDS", 129_600)?,
            max_session: value("OFFSITE_MAX_SESSION_SECONDS", 28_800)?,
            aio_folder: crate::borgcheck::aio_folder(config, paths),
        })
    }
}

/// A success marker that passed every check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confirmed {
    pub timestamp: i64,
    pub run_id: String,
}

/// Why the gate says no.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub reason: String,
    /// A later attempt may succeed (something is busy).
    pub retry: bool,
}

fn blocked(reason: impl Into<String>) -> Refusal {
    Refusal {
        reason: reason.into(),
        retry: false,
    }
}

fn busy(reason: impl Into<String>) -> Refusal {
    Refusal {
        reason: reason.into(),
        retry: true,
    }
}

/// What a granted gate holds until the session ends.
pub struct Granted {
    pub locks: Vec<Lock>,
    /// `None` where AIO is switched off: the local backup alone counts.
    pub aio: Option<Confirmed>,
    pub manual: Confirmed,
    pub stale: bool,
    pub age: i64,
    pub notes: Vec<String>,
}

/// Reads and judges one success marker.
///
/// # Errors
/// The reason the marker is not acceptable.
pub fn read_marker(
    file: &Path,
    id: &str,
    hostname: &str,
    now: i64,
    owner: OwnerCheck,
) -> std::result::Result<Confirmed, Refusal> {
    let meta = std::fs::symlink_metadata(file).ok();
    let Some(meta) = meta.filter(|m| m.file_type().is_file()) else {
        return Err(blocked(format!(
            "No confirmed successful {id} backup is recorded."
        )));
    };
    if owner == OwnerCheck::Root && meta.uid() != 0 {
        return Err(blocked(format!(
            "The {id} success marker is not root-owned."
        )));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(blocked(format!(
            "The {id} success marker permissions are too broad."
        )));
    }
    let text = std::fs::read_to_string(file)
        .map_err(|_| blocked(format!("The {id} success marker is malformed.")))?;
    let fields = crate::kv::strict(&text, &["format", "timestamp", "hostname", "run_id"]).map_err(
        |flaw| match flaw {
            crate::kv::Flaw::Malformed => blocked(format!("The {id} success marker is malformed.")),
            crate::kv::Flaw::Field => blocked(format!(
                "The {id} success marker has an unknown or duplicate field."
            )),
        },
    )?;
    let (Some(format), Some(timestamp), Some(host), Some(run_id)) = (
        fields.get("format"),
        fields.get("timestamp"),
        fields.get("hostname"),
        fields.get("run_id"),
    ) else {
        return Err(blocked(format!(
            "The {id} success marker has invalid or missing fields."
        )));
    };
    let host_ok = host
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric())
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    let run_ok = !run_id.is_empty()
        && run_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "T._-".contains(c));
    let stamp = timestamp
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| timestamp.parse::<i64>().ok())
        .flatten();
    let (true, true, true, Some(stamp)) = (*format == "1", host_ok, run_ok, stamp) else {
        return Err(blocked(format!(
            "The {id} success marker has invalid or missing fields."
        )));
    };
    if *host != hostname {
        return Err(blocked(format!(
            "The {id} success marker belongs to a different hostname."
        )));
    }
    if stamp > now {
        return Err(blocked(format!(
            "The {id} success marker is dated in the future."
        )));
    }
    Ok(Confirmed {
        timestamp: stamp,
        run_id: (*run_id).to_owned(),
    })
}

/// The pieces both commands share.
pub struct Offsite<'a> {
    pub env: &'a Env<'a>,
    pub locks: &'a Locks,
    pub settings: Settings,
    pub hostname: &'a str,
    pub owner: OwnerCheck,
    pub sleep: &'a dyn Fn(Duration),
    pub clock: &'a dyn Fn() -> i64,
}

impl Offsite<'_> {
    fn export(&self) -> PathBuf {
        self.env.paths.offsite_export_dir()
    }

    fn source(&self, folder: &str) -> PathBuf {
        self.env.paths.backup_mount().join(folder)
    }

    fn mountpoint(&self, path: &Path) -> bool {
        let shown = path.display().to_string();
        self.env
            .runner
            .run(&Command::new(
                "mountpoint",
                &["-q", "--", &shown],
                Duration::from_secs(15),
            ))
            .is_ok_and(|out| out.success())
    }

    fn checked(&self, command: &Command) -> bool {
        run_logged(
            self.env.runner,
            self.env.logger,
            command,
            LogOptions::default(),
        )
        .is_ok_and(|out| out.success())
    }

    /// Both repositories on the backup volume, real directories.
    fn check_mounts(&self) -> std::result::Result<(), Refusal> {
        let mount = self.env.paths.backup_mount();
        if !self.mountpoint(&mount) {
            return Err(blocked(format!(
                "The backup volume is not mounted: {}.",
                mount.display()
            )));
        }
        let path = self.source(&self.settings.aio_folder);
        if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
            return Err(blocked(format!(
                "The repository directory is missing or is a symlink: {}.",
                path.display()
            )));
        }
        Ok(())
    }

    /// Timeshift must not copy the exported repositories.
    ///
    /// # Errors
    /// The reason it would.
    fn timeshift_excludes_export(&self) -> std::result::Result<(), Refusal> {
        let conf = self.env.paths.timeshift_conf();
        let text = match std::fs::read_to_string(&conf) {
            Ok(text) => text,
            // No Timeshift configuration: nothing to exclude.
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => {
                return Err(blocked(format!(
                    "The Timeshift configuration {} cannot be read ({err}); whether it excludes the exported repositories is unknown.",
                    conf.display()
                )));
            }
        };
        let value: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        if value["btrfs_mode"] == "true" {
            return Ok(());
        }
        let export = self.export().display().to_string();
        let wanted = [format!("- {export}/**"), format!("{export}/**")];
        let excluded = value["exclude"]
            .as_array()
            .is_some_and(|list| list.iter().any(|e| wanted.iter().any(|w| e == w.as_str())));
        if excluded {
            Ok(())
        } else {
            Err(blocked(format!(
                "Timeshift does not exclude {export} (see {}): its hourly run would copy the exported repositories and keep the mounts busy.",
                conf.display()
            )))
        }
    }

    fn run_marker_allows(&self) -> std::result::Result<(), Refusal> {
        let state = RunState::new(self.env.paths.run_marker());
        let path = state.path().to_path_buf();
        if let Ok(meta) = std::fs::symlink_metadata(&path)
            && !meta.file_type().is_file()
        {
            return Err(blocked("The active-run marker is not a regular file."));
        }
        match state.read() {
            Ok(None) => Ok(()),
            Ok(Some(marker)) if marker.status == RunStatus::Done => {
                self.env.logger.warn(
                    "The last maintenance run failed, but its system state was verified as safe; the offsite transfer may continue.",
                );
                Ok(())
            }
            Ok(Some(marker)) => Err(busy(format!(
                "An unfinished AXIOM run is recorded (status {}); recovery must inspect it first.",
                marker.describe()
            ))),
            Err(_) => Err(blocked("The active-run marker is not a regular file.")),
        }
    }

    /// One attempt to get read access to both repositories.
    ///
    /// # Errors
    /// The reason, and whether waiting may help.
    pub fn try_acquire(&self) -> std::result::Result<Granted, Refusal> {
        self.check_mounts()?;
        self.timeshift_excludes_export()?;
        if self.locks.is_held("maintenance") {
            return Err(busy("A maintenance run is active."));
        }
        if self.locks.is_held("nightly") {
            return Err(busy("A nightly run is active."));
        }
        self.run_marker_allows()?;
        let id = crate::borgcheck::REPOSITORY;
        let Ok(Some(held)) = self.locks.repository(id, Mode::Shared) else {
            return Err(busy(format!(
                "Repository {id} is being written or checked."
            )));
        };
        // Between the first look and the locks something may have changed.
        let again = self.check_mounts().and_then(|()| self.run_marker_allows());
        if let Err(refusal) = again {
            drop(held);
            return Err(refusal);
        }
        let now = (self.clock)();
        let aio = self
            .env
            .aio
            .then(|| {
                read_marker(
                    &self.env.paths.aio_success_file(),
                    "aio-borg",
                    self.hostname,
                    now,
                    self.owner,
                )
            })
            .transpose();
        let manual = read_marker(
            &self.env.paths.backup_success_file(),
            "axiom-backup",
            self.hostname,
            now,
            self.owner,
        );
        let (aio, manual) = match (aio, manual) {
            (Ok(a), Ok(m)) => (a, m),
            (Err(refusal), _) | (_, Err(refusal)) => {
                drop(held);
                return Err(refusal);
            }
        };
        let oldest = aio
            .as_ref()
            .map_or(manual.timestamp, |a| a.timestamp.min(manual.timestamp));
        let age = now - oldest;
        let limit = i64::try_from(self.settings.max_age).unwrap_or(i64::MAX);
        let stale = age > limit;
        let mut notes = Vec::new();
        if stale {
            notes.push(format!(
                "The backups are older than the limit of {limit}s (oldest {age}s)."
            ));
        }
        Ok(Granted {
            locks: vec![held],
            aio,
            manual,
            stale,
            age,
            notes,
        })
    }

    /// Waits for access while the reason is one that passes.
    ///
    /// # Errors
    /// The last reason, with the time waited when it ran out.
    pub fn acquire(&self) -> std::result::Result<Granted, Refusal> {
        let polls = self.settings.wait.div_ceil(POLL.as_secs()).max(1);
        let mut last_note = 0u64;
        let mut waited = 0u64;
        for poll in 1..=polls {
            match self.try_acquire() {
                Ok(granted) => return Ok(granted),
                Err(refusal) if !refusal.retry => return Err(refusal),
                Err(refusal) => {
                    if poll == polls {
                        return Err(blocked(format!(
                            "Timed out after {}s: {}",
                            self.settings.wait, refusal.reason
                        )));
                    }
                    self.env.logger.debug(&format!(
                        "Offsite session waits (poll {poll} of {polls}): {}",
                        refusal.reason
                    ));
                    if waited == 0 || waited - last_note >= NOTE_EVERY {
                        last_note = waited;
                        self.env.logger.info(&format!(
                            "Offsite session waits (up to {}s): {}",
                            self.settings.wait, refusal.reason
                        ));
                    }
                }
            }
            (self.sleep)(POLL);
            waited += POLL.as_secs();
        }
        Err(blocked("Timed out."))
    }

    /// One directory of the export tree: real, root-owned and not too open.
    fn export_dir_ok(&self, dir: &Path, is_srv: bool) -> std::result::Result<(), String> {
        let meta =
            std::fs::symlink_metadata(dir).map_err(|_| format!("{} is missing.", dir.display()))?;
        if !meta.is_dir() {
            return Err(format!("{} is not a real directory.", dir.display()));
        }
        if self.owner == OwnerCheck::Root && meta.uid() != 0 {
            return Err(format!("{} must be owned by root.", dir.display()));
        }
        let loose = if is_srv { 0o022 } else { 0o077 };
        if meta.mode() & loose != 0 {
            return Err(format!("{} has too broad permissions.", dir.display()));
        }
        Ok(())
    }

    /// V-161: the mount point folder is derived from the repository folder
    /// (renamed once: `nextcloud-aio` to `server-backup`), so AXIOM creates
    /// it (0700) when `/srv` and the export directory themselves are fine.
    /// Whatever else is wrong is left to `export_paths_ok`.
    fn ensure_export_folders(&self) {
        use std::os::unix::fs::DirBuilderExt;
        if self.export_dir_ok(&self.env.paths.srv_dir(), true).is_err()
            || self.export_dir_ok(&self.export(), false).is_err()
        {
            return;
        }
        let folder = &self.settings.aio_folder;
        let target = self.export().join(folder);
        if std::fs::symlink_metadata(&target).is_ok() {
            return;
        }
        match std::fs::DirBuilder::new().mode(0o700).create(&target) {
            Ok(()) => self.env.logger.info(&format!(
                "Created the export mount point {}.",
                target.display()
            )),
            Err(err) => self.env.logger.warn(&format!(
                "Cannot create the export mount point {}: {err}",
                target.display()
            )),
        }
    }

    fn export_paths_ok(&self) -> std::result::Result<(), String> {
        let srv = self.env.paths.srv_dir();
        let export = self.export();
        self.export_dir_ok(&srv, true)?;
        self.export_dir_ok(&export, false)?;
        let folder = &self.settings.aio_folder;
        let target = export.join(folder);
        // A mounted target shows the permissions of the repository folder;
        // its own are judged once it is free. Above it, the export is private.
        if !self.mountpoint(&target) {
            self.export_dir_ok(&target, false)?;
        }
        Ok(())
    }
}

/// The pieces of a running session that cleanup needs.
struct Session {
    mounted: Vec<PathBuf>,
    manifest: Option<PathBuf>,
}

impl Offsite<'_> {
    fn mount_exports(&self, session: &mut Session) -> std::result::Result<(), String> {
        self.ensure_export_folders();
        self.export_paths_ok()?;
        let limit = Duration::from_mins(1);
        let folder = &self.settings.aio_folder;
        let target = self.export().join(folder);
        let source = self.source(folder);
        // V-243: this session holds the exclusive lock, so a mount here is
        // the rest of one that was killed.
        if self.mountpoint(&target) {
            self.release_leftover(&target);
            self.export_paths_ok()?;
        }
        if self.mountpoint(&target) {
            return Err(format!(
                "{} is already mounted (left over from an earlier session) and could not be released. Unmount it manually.",
                target.display()
            ));
        }
        let (src, dst) = (source.display().to_string(), target.display().to_string());
        if !self.checked(&Command::new("mount", &["--bind", &src, &dst], limit)) {
            return Err(format!("Cannot bind-mount {src}."));
        }
        session.mounted.push(target.clone());
        if !self.checked(&Command::new(
            "mount",
            &["-o", "remount,bind,ro", &dst],
            limit,
        )) {
            return Err(format!("Cannot remount {dst} read-only."));
        }
        Ok(())
    }

    /// Lets go of the export mount of a session that ended without cleaning
    /// up; without this every later pull was refused until somebody came.
    fn release_leftover(&self, target: &Path) {
        let shown = target.display().to_string();
        if self.checked(&Command::new(
            "umount",
            &["--", &shown],
            Duration::from_mins(1),
        )) {
            let text =
                format!("an export mount left over from a killed session was released: {shown}");
            self.env.logger.warn(&text);
            self.env
                .recorder()
                .note_incident("offsite-stale-mount", &text, None);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn write_manifest(
        &self,
        session: &mut Session,
        granted: &Granted,
        monitor_last_run: &str,
    ) -> std::result::Result<(), String> {
        // V-298: without AIO there is no time to compare.
        let aio = granted.aio.as_ref().map_or_else(
            || "aio=off\n".to_owned(),
            |a| {
                format!(
                    "aio_backup_timestamp={}\naio_backup_run_id={}\n",
                    a.timestamp, a.run_id
                )
            },
        );
        let text = format!(
            "format=1\nsession_id={}\ncreated_at={}\nhostname={}\ngate=passed\nstale={}\nshared_repository=yes\naio_folder={}\nmax_age_seconds={}\nmax_session_seconds={}\n{aio}manual_backup_timestamp={}\nmanual_backup_run_id={}\nmonitor_last_run={monitor_last_run}\n",
            self.env.logger.run_id().as_str(),
            (self.clock)(),
            self.hostname,
            if granted.stale { "yes" } else { "no" },
            self.settings.aio_folder,
            self.settings.max_age,
            self.settings.max_session,
            granted.manual.timestamp,
            granted.manual.run_id,
        );
        let path = self.export().join(MANIFEST);
        write_atomic(&path, text.as_bytes(), 0o644).map_err(|e| e.message().to_owned())?;
        session.manifest = Some(path);
        Ok(())
    }

    /// Removes the manifest and the bind mounts, in reverse order.
    fn cleanup(&self, session: &Session) {
        let _cleanup = crate::signals::CleanupGuard::begin();
        let env = self.env;
        if let Some(manifest) = &session.manifest {
            let _ = std::fs::remove_file(manifest);
        }
        for target in session.mounted.iter().rev() {
            let shown = target.display().to_string();
            let mut done = false;
            for attempt in 1..=UMOUNT_ATTEMPTS {
                if self.checked(&Command::new("umount", &[&shown], Duration::from_mins(1))) {
                    done = true;
                    break;
                }
                if attempt < UMOUNT_ATTEMPTS {
                    (self.sleep)(Duration::from_secs(2));
                }
            }
            if done {
                continue;
            }
            let holders = env
                .runner
                .run(&Command::new(
                    "fuser",
                    &["-vm", &shown],
                    Duration::from_secs(15),
                ))
                .map(|o| crate::exec::tail_lines(&o.combined(), 15))
                .unwrap_or_default();
            env.logger.warn(&format!(
                "The export mount {shown} is busy after the session. Holders:\n{holders}"
            ));
            if self.checked(&Command::new(
                "umount",
                &["-l", &shown],
                Duration::from_mins(1),
            )) {
                let mut evidence = Evidence::begin(
                    "An export mount was busy and had to be detached lazily.",
                    env.logger.run_id().as_str(),
                );
                evidence.add_text("holders", &holders);
                let _ = env.recorder().keep_evidence("offsite", evidence);
                // V-157: the transfer is not affected; nothing for the operator to do now.
                env.notify.notify(
                    Level::Info,
                    "AXIOM offsite export mount was busy",
                    "A process still used an export mount after the session; it was detached with umount -l. The transfer itself is not affected. Check which process kept it busy.",
                    None,
                );
            } else {
                env.logger.error(&format!(
                    "Could not unmount {shown} after the offsite session."
                ));
                env.notify.notify(
                    Level::Alert(Why::ActionNeeded("axiom offsite check")),
                    "AXIOM offsite cleanup incomplete",
                    &format!(
                        "A bind mount or the manifest of an offsite session could not be removed. Check {}.",
                        self.export().display()
                    ),
                    None,
                );
            }
        }
    }

    fn history(&self, fields: &[(&str, serde_json::Value)], kind: &str) {
        if let Some(history) = self.env.history {
            history.record(self.env.logger, (self.clock)(), kind, None, fields);
        }
    }

    fn refuse(&self, reason: &str, request: &str) -> Error {
        let env = self.env;
        env.logger
            .warn(&format!("Offsite transfer refused: {reason}"));
        self.history(&[("st", json!("refused"))], "offg");
        eprint_line(&format!("axiom: offsite transfer refused: {reason}"));
        env.recorder().note_incident(
            "offsite-refused",
            "The offsite pull was refused.",
            Some(reason),
        );
        // V-157: a refused pull is retried by the Pi; the second day in a row is an alert.
        let (urgency, text) = crate::streak::level_after(
            env.paths,
            "offsite-refused",
            env.now,
            &format!(
                "{reason} The Pi pull was not served; no new offsite snapshot will be created for it."
            ),
            2,
            Why::DataAtRisk,
        );
        // The Pi asks every few minutes and tells its result; until the second
        // day the log is enough.
        if urgency.is_alert() {
            env.notify
                .notify(urgency, "AXIOM offsite transfer refused", &text, None);
        }
        let mut evidence = Evidence::begin(reason, env.logger.run_id().as_str());
        evidence.add_text(
            "request",
            &request.chars().take(REQUEST_SHOWN).collect::<String>(),
        );
        let export = self.export().display().to_string();
        evidence.add_command(
            env.runner,
            "export directory",
            Duration::from_secs(15),
            &["ls", "-la", &export],
        );
        let _ = env.recorder().keep_evidence("offsite", evidence);
        Error::failure(format!("Offsite transfer refused: {reason}"))
    }

    /// The answer to the state request, or `None` for any other request; a Pi
    /// that names its version gets it too, so one connection is enough (V-360). One
    /// line `busy=yes|no backup=<epoch>`, where `backup` is the time of the
    /// older one of the two confirmed backups (0 if there is none). It comes
    /// from the locks and the success markers that exist anyway (V-125).
    #[must_use]
    pub fn state_answer(&self, sudo_user: Option<&str>, request: Option<&str>) -> Option<String> {
        if sudo_user != Some(PULL_USER) {
            return None;
        }
        let request = request?;
        if let Some(version) = request.strip_prefix(HELLO) {
            self.note_pi_version(version).ok()?;
        } else if request != STATE_REQUEST {
            return None;
        }
        let busy = ["maintenance", "nightly", "offsite-session"]
            .iter()
            .any(|name| self.locks.is_held(name));
        let now = (self.clock)();
        let stamp = |file: PathBuf, id: &str| {
            read_marker(&file, id, self.hostname, now, self.owner)
                .map_or(0, |marker| marker.timestamp)
        };
        let backup = if self.env.aio {
            stamp(self.env.paths.aio_success_file(), "aio-borg")
        } else {
            stamp(self.env.paths.backup_success_file(), "axiom-backup")
        };
        // V-427: a Pi with an older version follows this one.
        let mut answer = format!(
            "busy={} backup={backup} version={}",
            if busy { "yes" } else { "no" },
            env!("CARGO_PKG_VERSION")
        );
        // V-346: only with the cockpit somebody looks at the answer.
        if let Ok(web) = crate::web::settings_of(self.env.paths)
            && web.enabled
        {
            let mut ports = crate::web::outside::listening(self.env.paths.root());
            ports.extend(web.ports.unwrap_or_default());
            let ports: Vec<String> = ports.iter().map(u16::to_string).collect();
            let _ = write!(answer, " ports={}", ports.join(","));
        }
        Some(answer)
    }

    /// The forced command of the Pi. `request` is `SSH_ORIGINAL_COMMAND`.
    ///
    /// # Errors
    /// Refused or failed transfers (exit 1) and misuse (exit 2).
    #[allow(clippy::too_many_lines)]
    pub fn serve(
        &self,
        sudo_user: Option<&str>,
        request: Option<&str>,
        monitor_last_run: &str,
    ) -> Result<()> {
        let env = self.env;
        if sudo_user != Some(PULL_USER) {
            return Err(Error::usage(
                "offsite serve is only available to the forced command of backup-puller.",
            ));
        }
        let request = request.unwrap_or_default();
        // A good one was answered by `state_answer` already.
        if let Some(version) = request.strip_prefix(HELLO) {
            return self.note_pi_version(version);
        }
        if let Some(result) = request.strip_prefix(RESULT) {
            return self.note_result(result);
        }
        if let Some(found) = request.strip_prefix(PORTS) {
            return self.note_ports(found);
        }
        if !valid_request(request) {
            return Err(Error::usage(
                "Only a read-only rsync pull (rsync --server --sender) is served.",
            ));
        }
        env.logger.info(&format!(
            "Offsite session requested: {}",
            request.chars().take(REQUEST_SHOWN).collect::<String>()
        ));
        let Some(_session_lock) =
            self.locks
                .acquire("offsite-session", Mode::Exclusive, Duration::ZERO)?
        else {
            env.logger.warn("Another offsite session is active.");
            eprint_line(
                "axiom: offsite transfer refused: another offsite session is already active.",
            );
            return Err(Error::failure("Another offsite session is active."));
        };
        // V-150: a full repository check holds the repositories for hours; the
        // Pi pulls again later, nobody needs to be alarmed.
        if let Some(reason) = crate::repohold::reason(env.paths, &env.zone) {
            env.logger
                .info(&format!("Offsite transfer postponed: {reason}."));
            self.history(&[("st", json!("paused"))], "offg");
            eprint_line(&format!("axiom: offsite transfer postponed: {reason}"));
            return Err(Error::failure(format!(
                "Offsite transfer postponed: {reason}."
            )));
        }
        let granted = match self.acquire() {
            Ok(granted) => granted,
            Err(refusal) => return Err(self.refuse(&refusal.reason, request)),
        };
        for note in &granted.notes {
            env.logger
                .warn(&format!("{note} The transfer is served and marked stale."));
        }
        let mut session = Session {
            mounted: Vec::new(),
            manifest: None,
        };
        let prepared = self
            .mount_exports(&mut session)
            .and_then(|()| self.write_manifest(&mut session, &granted, monitor_last_run));
        if let Err(reason) = prepared {
            self.cleanup(&session);
            drop(granted);
            return Err(self.refuse(&reason, request));
        }
        self.history(
            &[
                ("st", json!(if granted.stale { "stale" } else { "ok" })),
                ("age", json!(granted.age)),
            ],
            "offg",
        );
        env.logger.info(
            "Offsite session started: the repository is exported read-only and protected by a shared lock.",
        );
        let export = self.export().display().to_string();
        let command = Command::new(
            "rrsync",
            &["-ro", &export],
            Duration::from_secs(self.settings.max_session),
        )
        .env("SSH_ORIGINAL_COMMAND", request)
        .yield_to(self.locks.demand_dir())
        .inherit_stdio_keeping_stderr();
        self.forget_old_demands();
        let mounts_before = self.export_mounts();
        let result = run_logged(env.runner, env.logger, &command, LogOptions::default());
        let outcome = self.conclude(&result, request, &mounts_before);
        self.cleanup(&session);
        drop(granted);
        outcome
    }

    /// Announcements of earlier days must not stop a new session at once.
    fn forget_old_demands(&self) {
        let dir = self.locks.demand_dir();
        let _ = std::fs::create_dir_all(&dir);
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_none_or(|age| age > Duration::from_mins(10));
            if old {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// The mount lines of the backup disk and the export, as the kernel lists
    /// them now: compared at the start and at the end of a failed session.
    fn export_mounts(&self) -> String {
        let export = self.export().display().to_string();
        let mount = self.env.paths.backup_mount().display().to_string();
        std::fs::read_to_string(self.env.paths.proc_dir().join("mounts"))
            .unwrap_or_default()
            .lines()
            .filter(|line| {
                line.split_whitespace()
                    .nth(1)
                    .is_some_and(|point| point.starts_with(&export) || point.starts_with(&mount))
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[allow(clippy::too_many_lines)]
    fn conclude(
        &self,
        result: &Result<crate::exec::Output>,
        request: &str,
        mounts_before: &str,
    ) -> Result<()> {
        let env = self.env;
        let max = self.settings.max_session;
        let out = match result {
            Ok(out) => out,
            Err(error) => {
                if let Some(signal) = error.signal() {
                    return Err(Error::interrupted(signal));
                }
                // rrsync could not even be started: the Pi must hear of it.
                let message = format!("rrsync could not be started: {}", error.message());
                env.logger.error(&message);
                env.recorder().note_incident(
                    "offsite-failed",
                    "The offsite session could not be started.",
                    Some(&message),
                );
                // V-235: the Pi asks again in 15 minutes.
                let (level, text) = crate::streak::level_after(
                    env.paths,
                    "offsite-session",
                    env.now,
                    &format!("{message} The Pi cannot receive a snapshot."),
                    2,
                    Why::DataAtRisk,
                );
                if !level.is_alert() {
                    crate::notify::note_known_failure();
                }
                env.notify
                    .notify(level, "AXIOM offsite session failed", &text, None);
                return Err(Error::failure(message));
            }
        };
        // A pause is no failure (V-120): someone needs the repository, or the
        // upper limit of the session is reached. The Pi keeps the partial
        // transfer and continues with its next pull.
        let reached_limit = matches!(out.status, crate::exec::Status::TimedOut);
        if matches!(out.status, crate::exec::Status::Yielded) || reached_limit {
            let why = if reached_limit {
                format!("the upper limit of {max}s is reached")
            } else {
                "the repository is needed elsewhere".to_owned()
            };
            env.logger.info(&format!("Offsite session paused: {why}."));
            eprint_line(&format!(
                "axiom: offsite session paused: {why}; the transfer continues with the next pull."
            ));
            record_session(env, (self.clock)(), "paused", out.elapsed.as_secs(), &why);
            self.history(&[("st", json!("paused"))], "pip");
            return Ok(());
        }
        if out.success() {
            env.logger.info("Offsite session finished.");
            let now = (self.clock)();
            // The copy holds what was in the repository when the session
            // began (V-345).
            let began = now - i64::try_from(out.elapsed.as_secs()).unwrap_or(0);
            let body = format!("format=1\nserved_at={now}\nstarted_at={began}\n");
            if write_atomic(&env.paths.offsite_pull_file(), body.as_bytes(), 0o600).is_err() {
                env.logger.warn(&format!(
                    "Cannot record the time of the offsite pull in {}.",
                    env.paths.offsite_pull_file().display()
                ));
            }
            record_session(env, (self.clock)(), "ok", out.elapsed.as_secs(), "");
            self.history(&[("st", json!("ok"))], "pip");
            return Ok(());
        }
        // The connection broke (the router reconnects every morning) or the Pi
        // stopped: it goes on with its next pull and alerts by itself from the
        // third failure in a row on (V-188); a Pi that stays away is an alert
        // of the monitor. Here it is a line in the log with evidence.
        let message = format!("rrsync ended with status {}.", out.status_number());
        env.logger.warn(&format!(
            "The offsite session ended early: {message} The Pi tries again."
        ));
        record_session(
            env,
            (self.clock)(),
            "failed",
            out.elapsed.as_secs(),
            &message,
        );
        // The request, the system state and what rrsync wrote to stderr
        // (stdout is the data stream and stays out).
        let mut evidence = Evidence::begin(
            "The offsite session ended early.",
            env.logger.run_id().as_str(),
        );
        evidence.add_text(
            "session",
            &format!(
                "rrsync ended with status {} after {}s (limit {max}s)",
                out.status_number(),
                out.elapsed.as_secs()
            ),
        );
        evidence.add_text(
            "request",
            &request.chars().take(REQUEST_SHOWN).collect::<String>(),
        );
        evidence.add_text(
            "rrsync output",
            &crate::exec::tail_lines(&out.combined(), 100),
        );
        evidence.add_text("mounts at the start of the session", mounts_before);
        evidence.add_text("mounts now", &self.export_mounts());
        evidence.add_text(
            "kernel messages during the session",
            &crate::timeshift::kernel_excerpt_since(env, out.elapsed.as_secs() / 60 + 2),
        );
        evidence.add_system_state(env.runner, None, &[env.paths.backup_mount().as_path()]);
        let _ = env.recorder().keep_evidence("offsite", evidence);
        Err(Error::failure(message))
    }
}

/// The time the monitor last ran (epoch seconds) or `none`.
#[must_use]
pub fn monitor_last_run(paths: &crate::paths::Paths) -> String {
    crate::kv::epoch(&paths.state_dir().join("monitor-last-run"), "last_run")
        .map_or_else(|| "none".to_owned(), |t| t.to_string())
}

/// The request in which the Pi asks what there is to fetch (V-125).
pub const STATE_REQUEST: &str = "axiom-state";

/// The short request in which the Pi names its AXIOM version (V-102).
pub const HELLO: &str = "axiom-hello ";

/// The request in which the Pi tells how its pull ended (V-189).
pub const RESULT: &str = "axiom-result ";

/// The request in which the Pi tells which ports are open (V-346).
pub const PORTS: &str = "axiom-ports ";

/// The ports the Pi found open.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenPorts {
    pub at: i64,
    /// How many were tried.
    pub checked: u64,
    /// `None`: the Pi has no way there.
    pub v4: Option<Vec<u16>>,
    pub v6: Option<Vec<u16>>,
}

impl OpenPorts {
    /// Reads `checked=30 v4=22,443 v6=`; a family without a way is missing.
    #[must_use]
    pub fn parse(text: &str, at: i64) -> Option<Self> {
        let mut found = Self {
            at,
            ..Self::default()
        };
        let ports = |value: &str| -> Option<Option<Vec<u16>>> {
            value
                .split(',')
                .filter(|p| !p.is_empty())
                .map(|p| p.parse().ok())
                .collect::<Option<Vec<u16>>>()
                .map(Some)
        };
        for word in text.split_whitespace() {
            match word.split_once('=')? {
                ("checked", value) => found.checked = value.parse().ok()?,
                ("v4", value) => found.v4 = ports(value)?,
                ("v6", value) => found.v6 = ports(value)?,
                // A newer Pi may say more.
                _ => {}
            }
        }
        (text.len() <= 2000 && found.checked > 0 && (found.v4.is_some() || found.v6.is_some()))
            .then_some(found)
    }

    /// The last answer of the Pi.
    #[must_use]
    pub fn read(paths: &crate::paths::Paths) -> Option<Self> {
        let text = crate::kv::read(&ports_file(paths))?;
        let (at, found) = text.trim().split_once(' ')?;
        Self::parse(found, at.strip_prefix("at=")?.parse().ok()?)
    }
}

fn ports_file(paths: &crate::paths::Paths) -> PathBuf {
    paths.state_dir().join("last-pi-ports")
}

/// A reason in the characters the result request may carry, one line.
#[must_use]
pub fn plain_reason(text: &str) -> String {
    text.chars()
        .map(|c| if reason_char(c) { c } else { ' ' })
        .take(200)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn reason_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || " .,:()/_-".contains(c)
}

/// How a pull ended, as the Pi told it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PullResult {
    /// When the server heard of it.
    pub at: i64,
    /// `ok`, `stale` or `failed`.
    pub status: String,
    pub seconds: Option<u64>,
    pub bytes: Option<u64>,
    /// Snapshots on the Pi.
    pub kept: Option<u64>,
    /// How full the disk of the Pi is, in percent.
    pub disk: Option<u64>,
    pub reason: String,
}

impl PullResult {
    /// Whether a new copy exists on the Pi.
    #[must_use]
    pub fn arrived(&self) -> bool {
        self.status == "ok" || self.status == "stale"
    }

    /// Reads `status=… key=value … [reason=text to the end]`; `None` if
    /// anything in it is not what the Pi sends.
    #[must_use]
    pub fn parse(text: &str, at: i64) -> Option<Self> {
        if text.len() > 600 {
            return None;
        }
        let (head, reason) = text.split_once("reason=").unwrap_or((text, ""));
        if !reason.chars().all(reason_char) {
            return None;
        }
        let mut found = Self {
            at,
            reason: reason.trim().to_owned(),
            ..Self::default()
        };
        for word in head.split_whitespace() {
            let (key, value) = word.split_once('=')?;
            let number = || -> Option<Option<u64>> {
                (value.len() <= 18)
                    .then(|| value.parse().ok())
                    .flatten()
                    .map(Some)
            };
            match key {
                "status" if ["ok", "stale", "failed"].contains(&value) => {
                    value.clone_into(&mut found.status);
                }
                "seconds" => found.seconds = number()?,
                "bytes" => found.bytes = number()?,
                "kept" => found.kept = number()?,
                "disk" => found.disk = number()?,
                "status" => return None,
                // A newer Pi may say more.
                _ => {}
            }
        }
        (!found.status.is_empty()).then_some(found)
    }

    fn write(&self, paths: &crate::paths::Paths) -> Result<()> {
        let mut body = format!("format=1\nat={}\nstatus={}\n", self.at, self.status);
        for (key, value) in [
            ("seconds", self.seconds),
            ("bytes", self.bytes),
            ("kept", self.kept),
            ("disk", self.disk),
        ] {
            if let Some(value) = value {
                let _ = writeln!(body, "{key}={value}");
            }
        }
        let _ = writeln!(body, "reason={}", self.reason);
        write_atomic(&result_file(paths), body.as_bytes(), 0o600)
    }

    /// The last result the Pi told.
    #[must_use]
    pub fn read(paths: &crate::paths::Paths) -> Option<Self> {
        let file = result_file(paths);
        let value = |key: &str| crate::kv::value(&file, key);
        let number = |key: &str| value(key).and_then(|v| v.parse().ok());
        Some(Self {
            at: value("at")?.parse().ok()?,
            status: value("status")?,
            seconds: number("seconds"),
            bytes: number("bytes"),
            kept: number("kept"),
            disk: number("disk"),
            reason: value("reason").unwrap_or_default(),
        })
    }
}

fn result_file(paths: &crate::paths::Paths) -> PathBuf {
    paths.state_dir().join("last-pi-result")
}

/// When the last offsite session ended, whatever its result.
#[must_use]
pub fn session_ended(paths: &crate::paths::Paths) -> Option<i64> {
    let file = paths.state_dir().join("last-offsite-session");
    crate::kv::value(&file, "finished_at")?.parse().ok()
}

/// When a pull was last served completely.
#[must_use]
pub fn last_served(paths: &crate::paths::Paths) -> Option<i64> {
    crate::kv::value(&paths.offsite_pull_file(), "served_at")?
        .parse()
        .ok()
}

/// What the server knows of the Pi's version: `(version, seen_at)`.
#[must_use]
pub fn pi_version(paths: &crate::paths::Paths) -> Option<(String, i64)> {
    let file = paths.pi_version_file();
    let version = crate::kv::value(&file, "version")?;
    let seen = crate::kv::value(&file, "seen_at")?.parse().ok()?;
    Some((version, seen))
}

/// A sentence for the status and the night message if the Pi runs another
/// AXIOM version than this server; `None` if equal or not yet known.
#[must_use]
pub fn pi_version_note(paths: &crate::paths::Paths) -> Option<String> {
    let (version, _) = pi_version(paths)?;
    let own = env!("CARGO_PKG_VERSION");
    (version != own).then(|| {
        format!("The Pi runs AXIOM {version}, this server {own}; update the older one (axiom self-update).")
    })
}

/// `^rsync --server --sender [A-Za-z0-9 ._/=,@%+:~-]{0,900}$`
#[must_use]
pub fn valid_request(request: &str) -> bool {
    let Some(rest) = request.strip_prefix("rsync --server --sender ") else {
        return false;
    };
    rest.chars().count() <= 900
        && rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || " ._/=,@%+:~-".contains(c))
}

fn eprint_line(text: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr(), "{text}");
}

/// One line of `offsite check`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub level: &'static str,
    pub text: String,
}

impl Offsite<'_> {
    /// V-189: keeps how the pull ended, and sends the message that waited
    /// for it.
    fn note_result(&self, text: &str) -> Result<()> {
        let result = PullResult::parse(text, (self.clock)())
            .ok_or_else(|| Error::usage("The result of the Pi is not a result."))?;
        result.write(self.env.paths)?;
        self.env.logger.info(&format!(
            "The Pi reports its pull: {}{}{}.",
            result.status,
            if result.reason.is_empty() { "" } else { ", " },
            result.reason.trim_end_matches('.')
        ));
        crate::nightly::report::Reporter {
            paths: self.env.paths,
            locks: self.locks,
            notify: self.env.notify,
            logger: self.env.logger,
            zone: &self.env.zone,
            hostname: self.hostname,
            now: (self.clock)(),
        }
        .step(false);
        Ok(())
    }

    /// V-346: keeps which ports the Pi found open.
    fn note_ports(&self, text: &str) -> Result<()> {
        let at = (self.clock)();
        OpenPorts::parse(text, at)
            .ok_or_else(|| Error::usage("The ports of the Pi are no list of ports."))?;
        write_atomic(
            &ports_file(self.env.paths),
            format!("at={at} {}\n", text.trim()).as_bytes(),
            0o600,
        )
    }

    /// V-102: keeps the version the Pi names; serves no data.
    fn note_pi_version(&self, version: &str) -> Result<()> {
        let valid = !version.is_empty()
            && version.len() <= 40
            && version
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c));
        if !valid {
            return Err(Error::usage("The version of the Pi is not a version."));
        }
        let body = format!("version={version}\nseen_at={}\n", (self.clock)());
        write_atomic(&self.env.paths.pi_version_file(), body.as_bytes(), 0o600)
            .map_err(|e| Error::failure(e.message()))?;
        Ok(())
    }

    /// The read-only rehearsal of the gate; never touches a lock.
    ///
    /// # Errors
    /// The number of problems, when there are any.
    #[allow(clippy::too_many_lines)]
    pub fn check(&self, has_rrsync: bool, out: &mut dyn std::io::Write) -> Result<()> {
        let mut lines: Vec<Line> = Vec::new();
        let mut add = |level: &'static str, text: String| lines.push(Line { level, text });
        match self.check_mounts() {
            Ok(()) => add(
                "ok",
                "the backup volume and the repository folders are there".to_owned(),
            ),
            Err(r) => add("FAIL", r.reason),
        }
        match self.run_marker_allows() {
            Ok(()) => add("ok", "no unfinished run is recorded".to_owned()),
            Err(r) => add("FAIL", r.reason),
        }
        let now = (self.clock)();
        for (id, file) in [
            ("aio-borg", self.env.paths.aio_success_file()),
            ("axiom-backup", self.env.paths.backup_success_file()),
        ]
        .into_iter()
        .filter(|(id, _)| self.env.aio || *id != "aio-borg")
        {
            match read_marker(&file, id, self.hostname, now, self.owner) {
                Ok(marker) => {
                    let age = now - marker.timestamp;
                    if age > i64::try_from(self.settings.max_age).unwrap_or(i64::MAX) {
                        add(
                            "WARN",
                            format!(
                                "{id} backup stale: {age}s old, run {}. The transfer would be served and marked stale.",
                                marker.run_id
                            ),
                        );
                    } else {
                        add(
                            "ok",
                            format!("{id} backup confirmed, run {}", marker.run_id),
                        );
                    }
                }
                Err(r) => add("FAIL", r.reason),
            }
        }
        match self.export_paths_ok() {
            Ok(()) => add(
                "ok",
                "the export paths are root-owned and private".to_owned(),
            ),
            Err(reason) => add("FAIL", reason),
        }
        let folder = &self.settings.aio_folder;
        let target = self.export().join(folder);
        if !std::fs::symlink_metadata(&target).is_ok_and(|m| m.is_dir()) {
            add(
                "FAIL",
                format!("the export mount point is missing: {}", target.display()),
            );
        } else if self.mountpoint(&target) {
            add("note", format!("{} is still mounted", target.display()));
        } else {
            add(
                "ok",
                format!("the export mount point is ready: {}", target.display()),
            );
        }
        match self.timeshift_excludes_export() {
            Ok(()) => add("ok", "Timeshift does not copy the export".to_owned()),
            Err(r) => add("FAIL", r.reason),
        }
        if has_rrsync {
            add("ok", "rrsync is installed".to_owned());
        } else {
            add("FAIL", "rrsync is not installed".to_owned());
        }
        let problems = lines.iter().filter(|l| l.level == "FAIL").count();
        let mut text = String::new();
        for line in &lines {
            let mark = match line.level {
                "ok" => crate::ui::Mark::Ok,
                "WARN" => crate::ui::Mark::Warn,
                _ => crate::ui::Mark::Fail,
            };
            let _ = writeln!(text, "{}", crate::ui::mark_line(mark, "", &line.text));
        }
        let _ = writeln!(
            text,
            "{}",
            crate::ui::mark_line(
                crate::ui::Mark::Note,
                "",
                "locks were not probed: a read-only check never touches them"
            )
        );
        let _ = out.write_all(text.as_bytes());
        if problems > 0 {
            return Err(Error::failure(format!(
                "The offsite gate would refuse a transfer ({problems} problem(s))."
            )));
        }
        self.env
            .logger
            .info("The offsite gate would currently allow a transfer.");
        Ok(())
    }
}

#[cfg(test)]
mod tests;

/// The state of the second copy for the nightly message (V-082): `ok|AGE`,
/// `late|AGE` (no pull for more than 36 hours), `retry|AGE` (the last session
/// broke off, the last copy is AGE old), `failed|AGE` (the same, but without a
/// fresh copy) or nothing if no session was ever served.
#[must_use]
pub fn night_state(paths: &crate::paths::Paths, now: i64) -> Option<String> {
    let served = crate::kv::value(&paths.offsite_pull_file(), "served_at")
        .and_then(|v| v.parse::<i64>().ok());
    let session = paths.state_dir().join("last-offsite-session");
    let status = crate::kv::value(&session, "status");
    let finished = crate::kv::value(&session, "finished_at").and_then(|v| v.parse::<i64>().ok());
    if status.as_deref() == Some("failed")
        && let Some(at) = finished
        && served.is_none_or(|ok| at >= ok)
    {
        // The copy itself is still fresh: one try broke off, the next follows.
        return Some(match served {
            Some(ok) if now - ok <= 36 * 3600 => format!("retry|{}", (now - ok).max(0)),
            _ => format!("failed|{}", (now - at).max(0)),
        });
    }
    let age = (now - served?).max(0);
    Some(format!(
        "{}|{age}",
        if age > 36 * 3600 { "late" } else { "ok" }
    ))
}

/// Keeps the result of the last offsite session for `axiom status` (V-118).
fn record_session(env: &Env<'_>, now: i64, status: &str, seconds: u64, note: &str) {
    let note = note.replace('\n', " ");
    let body =
        format!("format=1\nfinished_at={now}\nstatus={status}\nseconds={seconds}\nnote={note}\n");
    let _ = write_atomic(
        &env.paths.state_dir().join("last-offsite-session"),
        body.as_bytes(),
        0o600,
    );
}
