//! The AIO part of the update run: the readiness waits, the backup before
//! the update, the Nextcloud version and the containers with a new image.

use super::{AioBackup, Updates};
use crate::aio::control::{Control, Held};
use crate::aio::{Inspection, State};
use crate::exec::{Command, LogOptions, Output, run_logged};
use crate::lock::{MaintenanceLock, Mode};
use crate::notify::Level;
use regex::Regex;
use std::sync::OnceLock;
use std::time::Duration;

/// 12 x 10 s: two minutes for the mastercontainer after a Docker restart.
const MASTER_WAIT_ATTEMPTS: u32 = 12;
/// 30 x 10 s: five minutes for AIO to leave "busy" while its containers
/// start after a Docker restart.
const BUSY_WAIT_ATTEMPTS: u32 = 30;
const WAIT_DELAY: Duration = Duration::from_secs(10);
/// 60 x 10 s: about ten minutes for AIO to settle after an AIO update.
const SETTLE_ATTEMPTS: u32 = 60;
/// The Nextcloud container may not run yet for a minute.
const SETTLE_STOPPED_ALLOWED: u32 = 6;

fn version_pattern() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"^[0-9][0-9A-Za-z.+~-]{0,40}$").expect("static pattern"))
}

fn container_pattern() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"^nextcloud-aio-[a-z0-9-]+$").expect("static pattern"))
}

/// The Nextcloud version and the image id of every AIO container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Snapshot {
    pub version: String,
    /// `(name, sha256:...)`
    pub images: Vec<(String, String)>,
}

impl<'a> Updates<'a> {
    pub(super) fn control(&self) -> Control<'a> {
        Control::new(self.env, &self.hostname, self.sleep, self.clock)
    }

    fn docker_output(&self, limit: Duration, args: &[&str]) -> Output {
        let command = Command::new("docker", args, limit);
        run_logged(
            self.env.runner,
            self.env.logger,
            &command,
            LogOptions::default(),
        )
        .unwrap_or_else(|error| Output::exited(127, "", error.message()))
    }

    /// A bounded wait for idle after a stage that restarts containers; the
    /// last inspection is kept for the evidence files.
    pub(super) fn wait_aio_ready(&mut self) -> Inspection {
        let waited = self
            .control()
            .wait_until_idle(BUSY_WAIT_ATTEMPTS, WAIT_DELAY, 0);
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
        let mut args = vec!["inspect", "--format", "{{.Name}} {{.Image}}"];
        args.extend(names);
        let inspected = self.docker_output(Duration::from_secs(30), &args);
        if !inspected.success() {
            return none(version);
        }
        let images = inspected
            .combined()
            .lines()
            .filter_map(|line| {
                let (name, image) = line.split_once(' ')?;
                Some((name.trim_start_matches('/').to_owned(), image.to_owned()))
            })
            .collect();
        Snapshot { version, images }
    }

    /// A changed Nextcloud version is announced by Matrix and e-mail; one
    /// that could be read before but not afterwards is an alert.
    fn announce_nextcloud(&self, old: &str, new: &str) {
        if !version_pattern().is_match(old) {
            return;
        }
        if !version_pattern().is_match(new) {
            self.env.notify.notify(
                Level::Alert,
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
    fn record_aio_facts(&mut self, before: &Snapshot) {
        // After an AIO update Nextcloud needs a while before occ answers
        // with the new version: wait for AIO before the second snapshot.
        let _ = self
            .control()
            .wait_until_idle(SETTLE_ATTEMPTS, WAIT_DELAY, SETTLE_STOPPED_ALLOWED);
        let after = self.aio_snapshot();
        let env = self.env;
        env.facts.add(env.logger, "aio_backup", "confirmed");
        env.facts.add(
            env.logger,
            "nextcloud_version",
            &format!("{}|{}", before.version, after.version),
        );
        self.history(
            "nc",
            &[
                ("v", after.version.clone().into()),
                ("o", before.version.clone().into()),
            ],
        );
        for (name, image) in &after.images {
            let known = before.images.iter().any(|(n, i)| n == name && i == image);
            if name.starts_with("nextcloud-aio-") && image.starts_with("sha256:") && !known {
                env.facts.add(
                    env.logger,
                    "aio_update",
                    &format!("{name}|{}", image.trim_start_matches("sha256:")),
                );
            }
        }
        self.announce_nextcloud(&before.version, &after.version);
    }

    /// Runs the AIO daily backup under this maintenance run. An uncertain
    /// backup is only a warning when AIO is independently confirmed healthy
    /// and idle; a busy, stopped or unknown AIO blocks the apt work.
    /// Returns the Bash status: 0 confirmed, 1 unconfirmed but healthy,
    /// 2 blocked or critical.
    pub(super) fn attempt_aio_backup(&mut self, proof: &MaintenanceLock) -> u8 {
        self.aio_status = AioBackup::NotRun;
        "AIO backup has not been attempted.".clone_into(&mut self.aio_reason);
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
        let result = self.control().daily_backup(held);
        drop(lock);
        let reason = match result {
            Ok(reason) => {
                self.aio_status = AioBackup::Confirmed;
                self.aio_reason = reason;
                self.record_aio_facts(&before);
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
            return 2;
        }
        // An unconfirmed backup can still have updated Nextcloud; AIO is
        // healthy again, so compare.
        let after = self.aio_snapshot();
        self.announce_nextcloud(&before.version, &after.version);
        self.aio_status = AioBackup::Unconfirmed;
        self.aio_reason = format!(
            "{reason} AIO is nevertheless confirmed healthy/idle; a plan with Docker waits for a confirmed backup."
        );
        self.env.notify.notify(
            Level::Alert,
            "Nextcloud AIO backup not confirmed",
            &self.aio_reason,
            None,
        );
        1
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
        let reason = match self.control().daily_backup(held) {
            Ok(reason) => reason,
            Err(reason) => {
                self.env.notify.notify(
                    Level::Alert,
                    "Nextcloud AIO backup not confirmed",
                    &format!("{reason}. The backup was not recorded as successful."),
                    None,
                );
                return Err(RunFailure {
                    error: Error::failure(format!(
                        "Nextcloud AIO backup could not be confirmed: {reason}"
                    )),
                    safe: false,
                });
            }
        };
        self.phase("aio-backup-reporting");
        self.record_aio_facts(&before);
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
        let mut failed = false;
        if (self.managed.stopped() || self.aio_stopped)
            && !super::gate::wait_for_docker(self.env, self.sleep)
        {
            self.env.notify.notify(
                Level::Alert,
                "AXIOM Docker recovery deferred",
                "The Docker daemon did not become responsive; managed services and AIO were not started blindly.",
                None,
            );
            return false;
        }
        if self.managed.stopped() && !self.managed.restore(false) {
            failed = true;
        }
        if self.aio_stopped {
            failed |= !self.restore_aio(proof);
        }
        !failed
    }

    fn restore_aio(&mut self, proof: Option<&MaintenanceLock>) -> bool {
        let control = self.control();
        let mut state = control.inspect();
        // Right after a Docker restart the mastercontainer may not be up
        // yet ("unavailable"); AIO also reports "busy" or "unknown" for a
        // while after its containers start. Each wait has its own bound.
        let (mut master_wait, mut busy_wait) = (0, 0);
        loop {
            if state.state == State::Unavailable && master_wait < MASTER_WAIT_ATTEMPTS {
                master_wait += 1;
            } else if matches!(state.state, State::Busy | State::Unknown)
                && busy_wait < BUSY_WAIT_ATTEMPTS
            {
                busy_wait += 1;
            } else {
                break;
            }
            (self.sleep)(WAIT_DELAY);
            state = control.inspect();
        }
        self.aio_seen = format!("{} {}", state.state, state.reason);
        match state.state {
            State::Idle | State::Degraded => {
                self.aio_stopped = false;
                true
            }
            State::Stopped => {
                let started = match (&self.docker_lock, proof) {
                    (Some(lock), Some(proof)) => match Held::new(proof, lock) {
                        Ok(held) => control.start(held),
                        Err(error) => Err(error.message().to_owned()),
                    },
                    _ => Err("AIO start requires the AXIOM maintenance lock and exclusive aio-borg repository lock.".to_owned()),
                };
                match started {
                    Ok(_) => {
                        self.aio_stopped = false;
                        true
                    }
                    Err(reason) => {
                        self.env.notify.notify(
                            Level::Alert,
                            "Nextcloud AIO restart not confirmed",
                            &reason,
                            None,
                        );
                        false
                    }
                }
            }
            other => {
                self.env.notify.notify(
                    Level::Alert,
                    "Nextcloud AIO restart deferred",
                    &format!(
                        "AIO is in state {other} ({}); AXIOM will not issue a start request from an unverified state.",
                        state.reason
                    ),
                    None,
                );
                false
            }
        }
    }

    /// Docker and containerd packages need everything stopped: AIO and
    /// every managed Compose project.
    fn verify_quiescence(&mut self) -> Result<(), String> {
        let control = self.control();
        let state = control.inspect();
        self.aio_seen = format!("{} {}", state.state, state.reason);
        if state.state != State::Stopped {
            return Err(format!(
                "AIO service state is {}, not confirmed stopped.",
                state.state
            ));
        }
        if !control.services_stopped() {
            return Err(
                "At least one AIO service container is still running or could not be inspected."
                    .to_owned(),
            );
        }
        if !self.managed.all_stopped() {
            return Err(
                "At least one managed Compose service is still running or could not be inspected."
                    .to_owned(),
            );
        }
        Ok(())
    }

    /// Installs the plan with Docker/containerd packages: only with AIO and
    /// every managed Compose project stopped and verified, under the AIO
    /// repository lock. `Err(Busy)` means nothing was stopped, `Err(Failed)`
    /// leaves the recovery to the caller.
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
        self.aio_stopped = true;
        let stopped = match self.docker_lock.as_ref().map(|lock| Held::new(proof, lock)) {
            Some(Ok(held)) => self.control().stop(held),
            _ => Err("AIO stop requires the AXIOM maintenance lock and exclusive aio-borg repository lock.".to_owned()),
        };
        if let Err(reason) = stopped {
            return fail(
                self,
                format!("Could not safely stop AIO before Docker/containerd updates: {reason}"),
            );
        }
        if !matches!(self.managed.stop(), Ok(true)) {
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
