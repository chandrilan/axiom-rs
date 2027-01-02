//! The AIO part of the update run: the readiness waits, the backup before
//! the update, the Nextcloud version and the containers with a new image.

use super::{AioBackup, Updates};
use crate::aio::Inspection;
use crate::aio::control::{Control, Held};
use crate::aio::control::{PATIENT_ATTEMPTS, PATIENT_DELAY};
use crate::exec::{Command, LogOptions, Output, run_or_stop};

/// An AIO backup of at least this many seconds with almost no new data read
/// everything again (V-182).
const REREAD_SECONDS: u64 = 7200;
use crate::fsutil;
use crate::lock::{MaintenanceLock, Mode};
use crate::notify::{Level, Why};
use regex::Regex;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::sync::OnceLock;
use std::time::Duration;

/// The Nextcloud container may not run yet for a minute.
const SETTLE_STOPPED_ALLOWED: u32 = 36;

fn version_pattern() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"^[0-9][0-9A-Za-z.+~-]{0,40}$").expect("static pattern"))
}

fn container_pattern() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"^nextcloud-aio-[a-z0-9-]+$").expect("static pattern"))
}

/// What the last run saw of AIO. An update that happens during a run that
/// fails before its second snapshot is still found by the next run, because
/// that run compares with this record and not only with its own start.
#[derive(Default)]
struct Record {
    version: Option<String>,
    images: BTreeMap<String, String>,
    /// The `org.opencontainers.image.version` label seen last, when there is one.
    labels: BTreeMap<String, String>,
}

fn image_pattern() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"^sha256:[0-9a-f]{12,64}$").expect("static pattern"))
}

/// The Nextcloud version and the image id of every AIO container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Snapshot {
    pub version: String,
    /// `(name, sha256:...)`
    pub images: Vec<(String, String)>,
    /// `(name, label)` of the image version label, for the containers that have one.
    pub labels: Vec<(String, String)>,
}

impl<'a> Updates<'a> {
    pub(super) fn control(&self) -> Control<'a> {
        Control::new(self.env, &self.hostname, self.sleep, self.clock)
    }

    fn docker_output(&self, limit: Duration, args: &[&str]) -> Output {
        let command = Command::new("docker", args, limit);
        run_or_stop(
            self.env.runner,
            self.env.logger,
            &command,
            LogOptions::default(),
        )
    }

    /// A bounded wait for idle after a stage that restarts containers; the
    /// last inspection is kept for the evidence files.
    pub(super) fn wait_aio_ready(&mut self) -> Inspection {
        let waited = self
            .control()
            .wait_until_settled(PATIENT_ATTEMPTS, PATIENT_DELAY, 0, true);
        self.aio_seen = format!("{} {}", waited.last.state, waited.last.reason);
        waited.last
    }

    /// For the nightly message: the Nextcloud version and the image id of
    /// every AIO container. Read only and best effort.
    pub(super) fn aio_snapshot(&self) -> Snapshot {
        let mut version = "unknown".to_owned();
        let status = self.docker_output(
            Duration::from_secs(30),
            &[
                "exec",
                "-u",
                "www-data",
                "nextcloud-aio-nextcloud",
                "php",
                "occ",
                "status",
            ],
        );
        if status.success() {
            let found = status.combined().lines().find_map(|line| {
                let rest = line.trim_start().strip_prefix('-')?;
                rest.trim_start()
                    .strip_prefix("versionstring:")
                    .map(|v| v.trim().to_owned())
            });
            if let Some(found) = found.filter(|v| version_pattern().is_match(v)) {
                version = found;
            }
        }
        let none = |version: String| Snapshot {
            version,
            images: Vec::new(),
            labels: Vec::new(),
        };
        let list = self.docker_output(
            Duration::from_secs(15),
            &["ps", "-a", "--format", "{{.Names}}"],
        );
        if !list.success() {
            return none(version);
        }
        let combined = list.combined();
        let names: Vec<&str> = combined
            .lines()
            .filter(|n| container_pattern().is_match(n))
            .collect();
        if names.is_empty() {
            return none(version);
        }
        let mut args = vec![
            "inspect",
            "--format",
            "{{.Name}} {{.Image}} {{index .Config.Labels \"org.opencontainers.image.version\"}}",
        ];
        args.extend(names);
        let inspected = self.docker_output(Duration::from_secs(30), &args);
        if !inspected.success() {
            return none(version);
        }
        let mut images = Vec::new();
        let mut labels = Vec::new();
        for line in inspected.combined().lines() {
            let mut words = line.split_whitespace();
            let (Some(name), Some(image)) = (words.next(), words.next()) else {
                continue;
            };
            let name = name.trim_start_matches('/').to_owned();
            if let Some(label) = words.next().filter(|l| *l != "<no") {
                labels.push((name.clone(), label.to_owned()));
            }
            images.push((name, image.to_owned()));
        }
        Snapshot {
            version,
            images,
            labels,
        }
    }

    fn load_aio_record(&self) -> Record {
        let file = self.env.paths.aio_record_file();
        let mut record = Record::default();
        if !fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file()) {
            return record;
        }
        let Ok(text) = fs::read_to_string(&file) else {
            return record;
        };
        for line in text.lines() {
            let mut parts = line.split('\t');
            match (parts.next(), parts.next(), parts.next()) {
                (Some("nextcloud"), Some(version), None) if version_pattern().is_match(version) => {
                    record.version = Some(version.to_owned());
                }
                (Some("image"), Some(name), Some(image))
                    if container_pattern().is_match(name) && image_pattern().is_match(image) =>
                {
                    record.images.insert(name.to_owned(), image.to_owned());
                }
                (Some("label"), Some(name), Some(label)) if container_pattern().is_match(name) => {
                    record.labels.insert(name.to_owned(), label.to_owned());
                }
                _ => {}
            }
        }
        record
    }

    fn save_aio_record(&self, record: &Record) {
        let mut text = String::new();
        if let Some(version) = &record.version {
            let _ = writeln!(text, "nextcloud\t{version}");
        }
        for (name, image) in &record.images {
            let _ = writeln!(text, "image\t{name}\t{image}");
        }
        for (name, label) in &record.labels {
            let _ = writeln!(text, "label\t{name}\t{label}");
        }
        let file = self.env.paths.aio_record_file();
        if let Err(error) = fsutil::write_atomic(&file, text.as_bytes(), 0o600) {
            self.env.logger.warn(&format!(
                "The AIO record {} could not be written: {error}; the next run cannot see what this run saw.",
                file.display()
            ));
        }
    }

    /// Compares a snapshot with what the last run saw (with `before`, the
    /// snapshot at the start of this run, while no record exists), reports
    /// AIO containers with a new image and saves the new record. Returns the
    /// Nextcloud version to compare the new one with.
    pub(super) fn reconcile_aio(&self, before: &Snapshot, now: &Snapshot) -> String {
        let env = self.env;
        let mut record = self.load_aio_record();
        let old_version = record
            .version
            .clone()
            .unwrap_or_else(|| before.version.clone());
        for (name, image) in &now.images {
            if !(name.starts_with("nextcloud-aio-") && image_pattern().is_match(image)) {
                continue;
            }
            let previous = record.images.get(name).cloned().or_else(|| {
                before
                    .images
                    .iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, i)| i.clone())
            });
            let label = now
                .labels
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, l)| l.clone())
                .unwrap_or_default();
            if let Some(old_image) = previous.as_ref().filter(|p| *p != image) {
                let id = image.trim_start_matches("sha256:");
                // Versions for the night's message (V-173): the label when the
                // image has one, else the short image ids on both sides.
                let old_label = record
                    .labels
                    .get(name)
                    .cloned()
                    .or_else(|| {
                        before
                            .labels
                            .iter()
                            .find(|(n, _)| n == name)
                            .map(|(_, l)| l.clone())
                    })
                    .unwrap_or_default();
                let old_id: String = old_image
                    .trim_start_matches("sha256:")
                    .chars()
                    .take(12)
                    .collect();
                env.facts.add(
                    env.logger,
                    "aio_update",
                    &format!("{name}|{id}|{old_label}|{label}|{old_id}"),
                );
                self.history(
                    "ctu",
                    &[
                        ("n", Value::from(name.clone())),
                        ("img", Value::from("aio")),
                        ("v", Value::from(id.chars().take(12).collect::<String>())),
                    ],
                );
            }
            record.images.insert(name.clone(), image.clone());
            if !label.is_empty() {
                record.labels.insert(name.clone(), label);
            }
        }
        if version_pattern().is_match(&now.version) {
            record.version = Some(now.version.clone());
        }
        self.save_aio_record(&record);
        old_version
    }

    /// A changed Nextcloud version is announced by Matrix and e-mail; one
    /// that could be read before but not afterwards is an alert.
    fn announce_nextcloud(&self, old: &str, new: &str) {
        if !version_pattern().is_match(old) {
            return;
        }
        if !version_pattern().is_match(new) {
            self.env.notify.notify(
                Level::Info,
                "Nextcloud version not confirmed after the AIO run",
                &format!("Before the run: {old}. Afterwards occ status gave no version. Check: axiom aio status"),
                None,
            );
            return;
        }
        if old != new {
            self.env.notify.notify_both(
                &format!("Nextcloud updated: {old} → {new}"),
                &format!("Nextcloud was updated from {old} to {new} (read with occ status before and after the AIO run)."),
            );
        }
    }

    /// Compares with the state after the AIO run, records the facts and
    /// announces a Nextcloud update.
    fn record_aio_facts(&mut self, before: &Snapshot, started: i64) {
        // After an AIO update Nextcloud needs a while before occ answers
        // with the new version: wait for AIO before the second snapshot.
        let _ = self.control().wait_until_settled(
            PATIENT_ATTEMPTS,
            PATIENT_DELAY,
            SETTLE_STOPPED_ALLOWED,
            true,
        );
        let after = self.aio_snapshot();
        let old_version = self.reconcile_aio(before, &after);
        let env = self.env;
        env.facts.add(env.logger, "aio_backup", "confirmed");
        if let Some(stats) = self.control().archive_stats(started) {
            env.logger.info(&format!(
                "AIO backup finished: {} archive(s), {} ({} new), {}s.",
                stats.archives,
                crate::backup::borg_size(stats.original),
                crate::backup::borg_size(stats.new),
                stats.seconds
            ));
            if stats.seconds >= REREAD_SECONDS && stats.new.saturating_mul(50) < stats.original {
                // V-182: hours for almost no new data means Borg read everything again
                // (cache that no longer fits, e.g. after the repository folder was renamed).
                env.notify.notify_both(
                    "AIO backup read everything again",
                    &format!(
                        "The AIO backup took {} min for {} but only {} were new. Borg probably read the whole data again (its cache did not fit, for example after the repository folder was renamed). The next backup should be fast again; if it is not, look at docs/operations.md, \"Common problems\".",
                        stats.seconds / 60,
                        crate::backup::borg_size(stats.original),
                        crate::backup::borg_size(stats.new)
                    ),
                );
            }
            env.facts.add(
                env.logger,
                "aio_backup_stats",
                &format!(
                    "{}|{}|{}|{}",
                    stats.original, stats.new, stats.seconds, stats.archives
                ),
            );
            self.history(
                "arc",
                &[
                    ("n", crate::aio::control::PROJECT.into()),
                    ("o", stats.original.into()),
                    ("c", stats.packed.into()),
                    ("w", stats.new.into()),
                    ("d", stats.seconds.into()),
                ],
            );
        } else {
            env.logger
                .warn("The AIO Borg log carries no statistics; the night's report omits its size.");
        }
        env.facts.add(
            env.logger,
            "nextcloud_version",
            &format!("{old_version}|{}", after.version),
        );
        self.history(
            "nc",
            &[
                ("v", after.version.clone().into()),
                ("o", old_version.clone().into()),
            ],
        );
        self.announce_nextcloud(&old_version, &after.version);
    }

    /// The Nextcloud version for the night's message, also when the AIO
    /// backup failed or stayed unconfirmed: AIO updates its containers
    /// anyway (V-169).
    pub(super) fn record_version_fact(&self, old: &str, new: &str) {
        self.env.facts.add(
            self.env.logger,
            "nextcloud_version",
            &format!("{old}|{new}"),
        );
    }

    /// The marker of the last verified AIO backup is from today.
    fn aio_backup_today(&self) -> bool {
        let file = self.env.paths.aio_success_file();
        let text = crate::kv::read(&file);
        super::freshness(text.as_deref(), (self.clock)(), &self.env.zone).today
    }

    /// Runs the AIO daily backup under this maintenance run. An uncertain
    /// backup is only a warning when AIO is independently confirmed healthy
    /// and idle; a busy, stopped or unknown AIO blocks the apt work.
    /// Returns the Bash status: 0 confirmed, 1 unconfirmed but healthy,
    /// 2 blocked or critical.
    pub(super) fn attempt_aio_backup(&mut self, proof: &MaintenanceLock) -> u8 {
        self.aio_status = AioBackup::NotRun;
        "AIO backup has not been attempted.".clone_into(&mut self.aio_reason);
        if !self.env.aio {
            self.aio_status = AioBackup::Off;
            crate::aio::SWITCHED_OFF.clone_into(&mut self.aio_reason);
            return 0;
        }
        // V-151: the night has a step of its own for the AIO backup. What it
        // confirmed today is used; what it did not is not repeated here, so
        // that one hang does not stop the AIO backup and the updates alike.
        if self.aio_backup_today() {
            self.aio_status = AioBackup::Confirmed;
            "The AIO backup of today was confirmed earlier (nightly step 'aio-backup')."
                .clone_into(&mut self.aio_reason);
            return 0;
        }
        if self.own_aio {
            "AXIOM backs up AIO in 'backup run' and none of today is confirmed; a plan with Docker waits."
                .clone_into(&mut self.aio_reason);
            return 1;
        }
        if self.env.nightly_run_id.is_some() {
            "The AIO backup step of the night did not confirm a backup today; a plan with Docker waits."
                .clone_into(&mut self.aio_reason);
            return 1;
        }
        let Ok(Some(lock)) = self.locks.repository("aio-borg", Mode::Exclusive) else {
            self.aio_status = AioBackup::Blocked;
            "The AIO Borg repository is already locked; no apt operation will overlap it."
                .clone_into(&mut self.aio_reason);
            return 2;
        };
        self.phase("aio-backup");
        let before = self.aio_snapshot();
        let Ok(held) = Held::new(proof, &lock) else {
            return 2;
        };
        let started = (self.clock)();
        let result = self.control().daily_backup(held);
        drop(lock);
        let reason = match result {
            Ok(reason) => {
                self.aio_status = AioBackup::Confirmed;
                self.aio_reason = reason;
                self.record_aio_facts(&before, started);
                return 0;
            }
            Err(reason) => reason,
        };
        let state = self.control().inspect();
        self.aio_seen = format!("{} {}", state.state, state.reason);
        if !state.state.ready() {
            self.aio_status = AioBackup::Critical;
            self.aio_reason = format!(
                "{reason} AIO is not confirmed healthy/idle afterward (state: {}; {}).",
                state.state, state.reason
            );
            // AIO may have updated its containers or Nextcloud before it
            // failed: record what can still be read, so that this update is
            // neither lost nor reported late without a name.
            let after = self.aio_snapshot();
            let old_version = self.reconcile_aio(&before, &after);
            if version_pattern().is_match(&after.version) {
                self.record_version_fact(&old_version, &after.version);
                self.announce_nextcloud(&old_version, &after.version);
            }
            return 2;
        }
        // An unconfirmed backup can still have updated Nextcloud; AIO is
        // healthy again, so compare.
        let after = self.aio_snapshot();
        let old_version = self.reconcile_aio(&before, &after);
        if version_pattern().is_match(&after.version) {
            self.record_version_fact(&old_version, &after.version);
        }
        self.announce_nextcloud(&old_version, &after.version);
        self.aio_status = AioBackup::Unconfirmed;
        self.aio_reason = format!(
            "{reason} AIO is nevertheless confirmed healthy/idle; a plan with Docker waits for a confirmed backup."
        );
        self.env.notify.notify(
            Level::Alert(Why::DataAtRisk),
            "Nextcloud AIO backup not confirmed",
            &self.aio_reason,
            None,
        );
        1
    }

    /// Around AXIOM's own backup of AIO (V-411): what AIO updated meanwhile
    /// goes to the night's message like after AIO's daily backup. `run`
    /// returns its result and what became of AIO.
    pub fn around_own_backup<T>(
        &mut self,
        run: impl FnOnce() -> (T, crate::backup::AioOutcome),
    ) -> T {
        let before = self.aio_snapshot();
        let (result, outcome) = run();
        if !outcome.touched {
            return result;
        }
        let _ = self.control().wait_until_settled(
            PATIENT_ATTEMPTS,
            PATIENT_DELAY,
            SETTLE_STOPPED_ALLOWED,
            true,
        );
        let after = self.aio_snapshot();
        let old = self.reconcile_aio(&before, &after);
        if outcome.archived {
            // "included": the sizes are part of the backup line.
            self.env
                .facts
                .add(self.env.logger, "aio_backup", "included");
        }
        self.record_version_fact(&old, &after.version);
        self.history(
            "nc",
            &[
                ("v", after.version.clone().into()),
                ("o", old.clone().into()),
            ],
        );
        self.announce_nextcloud(&old, &after.version);
        result
    }

    /// `axiom aio backup`: the AIO daily backup alone, verified, with the
    /// facts for the nightly message.
    ///
    /// # Errors
    /// The reason the backup is not confirmed or the run could not start.
    pub fn aio_backup_run(
        &mut self,
        proof: &MaintenanceLock,
    ) -> std::result::Result<(), crate::job::RunFailure> {
        use crate::error::Error;
        use crate::job::RunFailure;
        let early = |error: Error| RunFailure { error, safe: true };
        if !self.env.aio {
            return Err(early(Error::config(crate::aio::SWITCHED_OFF)));
        }
        let lock = match self.locks.repository("aio-borg", Mode::Exclusive) {
            Ok(Some(lock)) => lock,
            Ok(None) => {
                return Err(early(Error::failure(
                    "The AIO Borg repository is busy; backup was deferred.",
                )));
            }
            Err(error) => return Err(early(error)),
        };
        self.begin_marker(proof).map_err(early)?;
        self.phase("aio-daily-backup");
        let before = self.aio_snapshot();
        let held = Held::new(proof, &lock).map_err(early)?;
        let started = (self.clock)();
        let reason = match self.control().daily_backup(held) {
            Ok(reason) => reason,
            Err(reason) => {
                // V-176: a failed backup must not leave Nextcloud down.
                let restart = self.control().start_after_failed_backup(held);
                let restart = restart.map(|text| format!(" {text}")).unwrap_or_default();
                self.env.notify.notify(
                    Level::Alert(Why::DataAtRisk),
                    "Nextcloud AIO backup not confirmed",
                    &format!(
                        "{}{restart} The backup was not recorded as successful.",
                        crate::error::sentence(&reason)
                    ),
                    None,
                );
                // V-184: with AIO running again nothing is left to recover; an
                // unsafe marker would block `updates` and `reboot` for the rest
                // of the night.
                let safe = self.control().is_running();
                return Err(RunFailure {
                    error: Error::failure(format!(
                        "Nextcloud AIO backup could not be confirmed: {reason}{restart}"
                    )),
                    safe,
                });
            }
        };
        self.phase("aio-backup-reporting");
        self.record_aio_facts(&before, started);
        self.env
            .notify
            .notify(Level::Info, "Nextcloud AIO backup completed", &reason, None);
        self.finish_marker();
        self.env
            .logger
            .info("Nextcloud AIO backup completed and was verified.");
        Ok(())
    }

    /// Puts the managed Compose services and AIO back after a Docker
    /// transaction. Runs on the normal path and from the cleanup after an
    /// interrupted update. Returns whether everything is restored.
    pub(super) fn restore_services(&mut self, proof: Option<&MaintenanceLock>) -> bool {
        let control = self.control();
        let held = match (&self.docker_lock, proof) {
            (Some(lock), Some(proof)) => Held::new(proof, lock).ok(),
            _ => None,
        };
        let restored = control.restore_all(&mut self.managed, &mut self.aio_stopped, held);
        "restored".clone_into(&mut self.aio_seen);
        restored
    }

    /// Docker and containerd packages need everything stopped: AIO and
    /// every managed Compose project.
    fn verify_quiescence(&mut self) -> Result<(), String> {
        let (state, verdict) = self.control().verify_quiescence(&self.managed);
        self.aio_seen = format!("{} {}", state.state, state.reason);
        verdict
    }

    /// Installs the plan with Docker/containerd packages: only with AIO and
    /// every managed Compose project stopped and verified, under the AIO
    /// repository lock. `Err(Busy)` means nothing was stopped, `Err(Failed)`
    /// leaves the recovery to the caller.
    #[allow(clippy::too_many_lines)]
    pub(super) fn docker_transaction(
        &mut self,
        proof: &MaintenanceLock,
    ) -> Result<(), Transaction> {
        match self.locks.repository("aio-borg", Mode::Exclusive) {
            Ok(Some(lock)) => self.docker_lock = Some(lock),
            _ => {
                return Err(Transaction::Busy(
                    "The AIO Borg repository became busy before Docker maintenance.".to_owned(),
                ));
            }
        }
        let fail = |this: &mut Self, reason: String| {
            this.apply_reason = reason;
            Err(Transaction::Failed)
        };
        self.phase("docker-stop");
        self.aio_stopped = self.env.aio;
        let control = self.control();
        let held = match self.docker_lock.as_ref().map(|lock| Held::new(proof, lock)) {
            Some(Ok(held)) => control.ready_to_stop().map(|()| held),
            _ => Err("AIO stop requires the AXIOM maintenance lock and exclusive aio-borg repository lock.".to_owned()),
        };
        // V-546: AIO and the services stop side by side; both end first.
        let stopped = held.and_then(|held| {
            let (services, aio) = self
                .managed
                .stop_beside(|| control.stop(held))
                .map_err(|e| e.message().to_owned())?;
            Ok((services, aio?))
        });
        let services = match stopped {
            Ok((services, _)) => services,
            Err(reason) => {
                return fail(
                    self,
                    format!("Could not safely stop AIO before Docker/containerd updates: {reason}"),
                );
            }
        };
        if !services {
            return fail(
                self,
                "Could not safely stop all managed Compose services; recovery will restore the previously running set."
                    .to_owned(),
            );
        }
        if let Err(reason) = self.verify_quiescence() {
            return fail(
                self,
                format!("Docker quiescence was not confirmed: {reason}"),
            );
        }
        self.phase("docker-install");
        if let Err(reason) = self.apply_dist_upgrade() {
            return fail(self, reason);
        }
        "The apt dist-upgrade (--no-remove) completed.".clone_into(&mut self.apply_reason);
        // The packages are installed from here on: they belong in the
        // nightly message even if a later stage fails.
        self.record_apt_facts();
        if !super::gate::wait_for_docker(self.env, self.sleep) {
            return fail(
                self,
                "Docker daemon did not become responsive after the package transaction; recovery will retry before starting services."
                    .to_owned(),
            );
        }
        let health = self.check_health();
        if !health.healthy {
            return fail(
                self,
                format!(
                    "System health degraded after Docker/containerd updates: {}",
                    health.reason
                ),
            );
        }
        self.phase("docker-restore");
        if !self.restore_services(Some(proof)) {
            return fail(
                self,
                "Managed services or AIO could not be restored and verified (the preceding alert names the cause)."
                    .to_owned(),
            );
        }
        let health = self.settled();
        if !health.healthy {
            return fail(
                self,
                format!(
                    "System health degraded after service restoration: {}",
                    health.reason
                ),
            );
        }
        let ready = self.wait_aio_ready();
        if !ready.state.ready() {
            return fail(
                self,
                format!(
                    "AIO did not return to healthy idle after Docker maintenance: {} ({}).",
                    ready.state, ready.reason
                ),
            );
        }
        self.docker_lock = None;
        Ok(())
    }
}

/// Why the Docker transaction did not complete.
pub(super) enum Transaction {
    /// The AIO repository was busy; nothing was stopped.
    Busy(String),
    /// A step failed; `apply_reason` names it.
    Failed,
}
