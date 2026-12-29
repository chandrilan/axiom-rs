//! The run itself: AIO backup, apt refresh and plan, policy, installation,
//! image updates, final stages. Every way out puts the services back.

use super::aio::Transaction;
use super::apt::Mode;
use super::aptblock::{Apt, Security};
use super::{AioBackup, Updates, apt};
use crate::error::{Error, Result};
use crate::job::RunFailure;
use crate::lock::MaintenanceLock;
use crate::notify::{Level, Why};
use serde_json::Value;
use std::fmt::Write as _;
use std::time::Duration;

impl Updates<'_> {
    /// `axiom updates run`.
    ///
    /// The caller holds the maintenance lock. If the services were stopped,
    /// they are restored before this returns; the caller concludes the run
    /// marker with [`RunFailure::ending`].
    ///
    /// # Errors
    /// The reason the run stopped, after incident and message were written.
    pub fn run(&mut self, proof: &MaintenanceLock) -> std::result::Result<(), RunFailure> {
        let outcome = self.run_inner(proof);
        // Every way out puts the services back.
        if self.managed.stopped() || self.aio_stopped {
            self.env.logger.warn(
                "Attempting to restore managed services and AIO before leaving the updates run.",
            );
            self.restore_services(Some(proof));
        }
        self.docker_lock = None;
        outcome
    }

    pub(super) fn begin_marker(&mut self, proof: &MaintenanceLock) -> Result<()> {
        let boot_id =
            crate::reboot::boot_id(self.env.paths).unwrap_or_else(|| "unknown".to_owned());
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
        self.marker = true;
        Ok(())
    }

    pub(super) fn finish_marker(&mut self) {
        if let Err(error) = self.state.finish(self.run_id()) {
            self.env.logger.warn(&format!(
                "Cannot remove the run marker: {}",
                error.message()
            ));
        }
        self.marker = false;
    }

    /// A failed stage after the marker was written: incident and alert, the
    /// marker stays for the recovery.
    fn fail(&self, incident: &str, title: &str, detail: &str, message: &str) -> RunFailure {
        self.incident(incident);
        self.env.notify.notify(
            Level::Alert(Why::ActionNeeded("axiom status")),
            title,
            &format!("{detail} The run marker is retained for recovery."),
            None,
        );
        RunFailure {
            error: Error::failure(message),
            safe: false,
        }
    }

    /// For the nightly message: the installed packages with old and new
    /// version.
    pub(super) fn record_apt_facts(&self) {
        let env = self.env;
        let run = env.comment_run_id();
        for line in apt::log_lines(&self.changes) {
            env.logger.info(&line);
        }
        for change in &self.changes {
            env.facts.add(env.logger, "apt_package", &change.entry());
            if let Some(history) = env.history {
                let old = change.old.clone().unwrap_or_else(|| "new".to_owned());
                history.record(
                    env.logger,
                    env.now,
                    "pkg",
                    None,
                    &[
                        ("run", Value::from(run.clone())),
                        ("n", Value::from(change.name.clone())),
                        ("o", Value::from(old)),
                        ("v", Value::from(change.new.clone())),
                    ],
                );
            }
        }
    }

    /// Warnings (cleanup problems) turn an informational completion into an
    /// alert when they repeat three nights in a row (V-230).
    fn report_completion(&self, title: &str, body: &str) {
        let state = if self.warnings.is_empty() {
            "ok"
        } else {
            "warn"
        };
        self.history(
            "upd",
            &[
                ("st", Value::from(state)),
                ("apt", Value::from(self.changes.len())),
                ("ctr", Value::from(self.containers_updated)),
            ],
        );
        let mut body = body.to_owned();
        if !self.unrelated_units.is_empty() {
            let _ = write!(
                body,
                " Failed systemd unit(s) that do not concern the services: {} ('systemctl status' says why).",
                self.unrelated_units.join(" ")
            );
        }
        let body = body.as_str();
        if self.warnings.is_empty() {
            self.env.notify.notify(Level::Info, title, body, None);
        } else {
            let (level, text) = crate::streak::level(
                self.env.paths,
                "updates-warnings",
                self.env.now,
                &format!("{body} Warnings: {}", self.warnings.join(" ")),
                Why::ActionNeeded("axiom status"),
            );
            self.env
                .notify
                .notify(level, &format!("{title} with warnings"), &text, None);
        }
    }

    /// Nothing is installed in this run: report it, but still run the
    /// shared final stages (health checks).
    fn defer(&mut self, reason: &str) -> std::result::Result<(), RunFailure> {
        // V-174: containers already restarted with the pulled images are
        // checked and reported (or put back) also when the apt work waits.
        self.image_stages()?;
        self.final_stages()?;
        self.finish_marker();
        // V-157: a deferral resolves itself; an alert only when it repeats.
        let (level, text) = crate::streak::level(
            self.env.paths,
            "updates-deferred",
            self.env.now,
            &format!("{reason} {}", self.crowdsec_reason),
            Why::ActionNeeded("axiom updates run --dry-run"),
        );
        self.env
            .notify
            .notify(level, "AXIOM updates deferred", &text, None);
        self.env.logger.info(&format!("Updates deferred: {reason}"));
        Ok(())
    }

    /// The stages of the run, after the images that the backup has already
    /// started were judged. A rollback does not stop the apt work, but the
    /// run ends as failed.
    fn run_inner(&mut self, proof: &MaintenanceLock) -> std::result::Result<(), RunFailure> {
        let rolled_back = self.settle_started_images(proof)?;
        self.run_stages(proof)?;
        rolled_back.map_or(Ok(()), Err)
    }

    /// V-237: the restart after the backup already runs the images of
    /// tonight's pull. If one of them is broken, the system is unhealthy and
    /// the preflight would end the run before the check that puts the old
    /// image back. So with a pull on record an unhealthy system is first
    /// looked at from that side; the preflight judges what is left.
    ///
    /// `Ok(Some(_))`: images were put back and everything is healthy again.
    fn settle_started_images(
        &mut self,
        proof: &MaintenanceLock,
    ) -> std::result::Result<Option<RunFailure>, RunFailure> {
        let on_record = |path: std::path::PathBuf| std::fs::symlink_metadata(path).is_ok();
        if !self.kinds.containers
            || !on_record(self.env.paths.image_pending_file())
            // Services that wait for their restoration are the recovery's.
            || on_record(self.env.paths.backup_services_file())
            || self.check_health().healthy
            || !self
                .command(Duration::from_secs(30), "docker", &["info"])
                .success()
            || self.begin_marker(proof).is_err()
        {
            return Ok(None);
        }
        self.env.logger.warn(
            "The system is not healthy after the restart with the pulled images; they are checked first.",
        );
        match self.image_stages() {
            Ok(()) => {
                self.finish_marker();
                Ok(None)
            }
            Err(failure) if failure.safe => {
                self.finish_marker();
                Ok(Some(failure))
            }
            Err(failure) => Err(failure),
        }
    }

    /// V-174, V-237: the run ends early, but the restart after the backup may
    /// already run the pulled images. They are checked and reported, or put
    /// back, whatever stopped the run.
    fn settle_images_before_ending(&mut self, why: &str) {
        if self.kinds.containers
            && let Err(failure) = self.image_stages()
        {
            self.env.logger.warn(&format!(
                "The container check after {why} failed: {}",
                failure.error.message()
            ));
        }
    }

    fn run_stages(&mut self, proof: &MaintenanceLock) -> std::result::Result<(), RunFailure> {
        let early = |message: String| RunFailure {
            error: Error::failure(message),
            safe: true,
        };
        let health = self.check_health();
        if !health.healthy {
            return Err(early(format!(
                "Update preflight is unsafe: {}",
                health.reason
            )));
        }
        self.unrelated_units = health.unrelated;
        self.begin_marker(proof)
            .map_err(|error| RunFailure { error, safe: true })?;
        if !self.kinds.system {
            // Only the containers: no AIO backup, no apt.
            self.container_stage()?;
            self.final_stages()?;
            self.finish_marker();
            self.report_completion(
                "AXIOM container updates completed",
                "Only the container update was requested.",
            );
            return Ok(());
        }

        self.aio_gate(proof)?;
        let (plan, policy) = self.plan_apt()?;
        match policy.mode {
            Mode::None => return self.nothing_to_install(),
            Mode::Apply => {}
            Mode::Deferred => return self.install_security_only(plan.as_ref(), &policy),
        }

        let mut title = "AXIOM apt updates completed";
        if policy.docker {
            title = "AXIOM Docker updates completed";
            if let Some(why) = self.install_docker(proof)? {
                return self.defer(&why);
            }
        } else {
            self.install_apt()?;
        }
        self.after_apt(title, &policy)
    }

    /// The AIO backup and the health after it; what blocks the apt stages.
    fn aio_gate(&mut self, proof: &MaintenanceLock) -> std::result::Result<(), RunFailure> {
        let logger = self.env.logger;
        let aio_status = self.attempt_aio_backup(proof);
        if aio_status == 2 && self.aio_status == AioBackup::Blocked {
            // A busy AIO repository (for example the quarterly data
            // verification) only defers what needs a backup: Docker and
            // containerd updates and the image stages. Other apt updates do
            // not depend on the backup, so the run goes on without it.
            logger.warn("The AIO Borg repository is locked; the AIO backup is skipped and Docker/containerd updates are deferred.");
            // V-172: the nightly report names why the Docker updates are missing.
            self.env.facts.add(
                logger,
                "docker_postponed",
                "the AIO repository is busy, backup skipped",
            );
            self.env.notify.notify(
                Level::Info,
                "AXIOM AIO backup skipped",
                &format!(
                    "{} Docker/containerd and image updates wait for the next run; other apt updates continue.",
                    self.aio_reason
                ),
                None,
            );
        } else if aio_status == 2 {
            self.incident(&format!(
                "AIO is not in a verified safe state: {}",
                self.aio_reason
            ));
            // V-172: the nightly report names why the Docker updates are missing.
            self.env.facts.add(
                logger,
                "docker_postponed",
                "the AIO backup is not confirmed",
            );
            self.env.notify.notify(
                Level::Alert(Why::ActionNeeded("axiom aio status")),
                "AXIOM updates blocked by AIO state",
                &self.aio_reason,
                None,
            );
            self.settle_images_before_ending("the blocked AIO gate");
            // V-205: with AIO running again nothing is left to recover.
            let safe = self.control().is_running();
            return Err(RunFailure {
                error: Error::failure(
                    "AIO is not in a verified safe state; apt updates were not started.",
                ),
                safe,
            });
        }
        let health = self.check_health();
        if !health.healthy {
            self.settle_images_before_ending("the AIO backup");
            return Err(RunFailure {
                error: Error::failure(format!(
                    "System health changed during AIO backup: {}",
                    health.reason
                )),
                safe: false,
            });
        }
        Ok(())
    }

    /// Refreshes the package lists and decides what may be installed.
    fn plan_apt(&mut self) -> std::result::Result<(Option<apt::Plan>, apt::Policy), RunFailure> {
        self.phase("apt-refresh");
        let planned = self.refresh_and_plan();
        if !planned.refresh_valid || planned.plan.is_err() {
            // V-011: the reason of the simulation, not the success text of the
            // refresh that preceded it.
            let reason = match (&planned.refresh_valid, &planned.plan) {
                (true, Err(why)) => why.clone(),
                _ => planned.refresh_reason,
            };
            self.settle_images_before_ending("the failed apt refresh");
            self.finish_marker();
            self.incident(&format!("apt refresh or simulation failed: {reason}"));
            self.env.notify.notify(
                Level::Alert(Why::ActionNeeded("apt-get update")),
                "AXIOM apt refresh failed",
                &format!("{reason} No package installation was attempted."),
                None,
            );
            return Err(RunFailure {
                error: Error::failure(
                    "apt refresh or simulation failed; no packages were installed.",
                ),
                safe: true,
            });
        }
        let plan = planned.plan.ok();
        let policy = apt::evaluate(planned.refresh_valid, plan.as_ref());
        self.removals_allowed = policy.removals;
        if let Some(plan) = &plan {
            self.changes.clone_from(&plan.changes);
        }
        Ok((plan, policy))
    }

    /// A night without apt packages: images and the final stages.
    fn nothing_to_install(&mut self) -> std::result::Result<(), RunFailure> {
        let logger = self.env.logger;
        self.image_stages()?;
        self.final_stages()?;
        self.finish_marker();
        self.report_completion(
            "AXIOM update checks completed",
            &format!(
                "No apt package updates were available. {}",
                self.crowdsec_reason
            ),
        );
        logger.info("No apt package updates are available.");
        Ok(())
    }

    /// V-197: removals the plan does not replace hold back the whole plan;
    /// the security packages that need no removal are installed on their own.
    fn install_security_only(
        &mut self,
        plan: Option<&apt::Plan>,
        policy: &apt::Policy,
    ) -> std::result::Result<(), RunFailure> {
        let Some(plan) = plan.filter(|p| !p.removals.is_empty()) else {
            return self.defer(&policy.reason);
        };
        self.phase("apt-security");
        let block = Apt {
            runner: self.env.runner,
            sleep: self.sleep,
        };
        match block.install_security(plan) {
            Security::NoneInPlan => self.defer(&policy.reason),
            Security::Held(names) => {
                self.env.notify.notify(
                            Level::Alert(Why::ActionNeeded("apt list --upgradable")),
                            "AXIOM security updates held back",
                            &format!(
                                "The security update(s) {} cannot be installed without removing packages; they wait for the operator. {}",
                                names.join(", "),
                                policy.reason
                            ),
                            None,
                        );
                self.defer(&policy.reason)
            }
            Security::Failed(reason) => {
                self.apply_reason.clone_from(&reason);
                Err(self.fail(
                    &format!("apt transaction failed: {reason}"),
                    "AXIOM apt transaction failed",
                    &crate::error::sentence(&reason),
                    &format!("apt transaction failed: {reason}"),
                ))
            }
            Security::Installed(changes) => {
                let names: Vec<String> = changes.iter().map(|c| c.name.clone()).collect();
                self.changes = changes;
                self.record_apt_facts();
                let health = self.check_health();
                if !health.healthy {
                    let reason = health.reason;
                    return Err(self.fail(
                        &format!("System health degraded after apt: {reason}"),
                        "AXIOM system health degraded after apt",
                        &crate::error::sentence(&reason),
                        &format!("Post-update system health check failed: {reason}"),
                    ));
                }
                self.defer(&format!(
                            "Security update(s) installed ({}); the rest of the plan waits for the operator. {}",
                            names.join(", "),
                            policy.reason
                        ))
            }
        }
    }

    /// All or nothing: Docker/containerd packages need today's backups, a
    /// free AIO repository and stopped services. `Some` says why the whole
    /// plan waits for the next night.
    fn install_docker(
        &mut self,
        proof: &MaintenanceLock,
    ) -> std::result::Result<Option<String>, RunFailure> {
        let today = self.backup_today();
        if !self.aio_confirmed() || !today {
            let yes = |value: bool| if value { "yes" } else { "no" };
            return Ok(Some(if self.env.aio {
                format!(
                    "The plan contains Docker/containerd packages, which need a confirmed AIO backup and a confirmed backup from today (AIO backup: {}, backup of today: {}); all updates wait for the next run.",
                    self.aio_status.as_str(),
                    yes(today)
                )
            } else {
                "The plan contains Docker/containerd packages, which need a confirmed backup from today (there is none); all updates wait for the next run.".to_owned()
            }));
        }
        self.phase("docker-maintenance-preflight");
        match self.docker_transaction(proof) {
            Ok(()) => {}
            Err(Transaction::Busy(reason)) => {
                return Ok(Some(format!(
                    "{reason} The plan contains Docker/containerd packages; all updates wait for the next run."
                )));
            }
            Err(Transaction::Failed) => {
                let reason = self.apply_reason.clone();
                return Err(self.fail(
                    &format!("Docker/containerd update transaction failed: {reason}"),
                    "AXIOM Docker update transaction failed",
                    &crate::error::sentence(&reason),
                    &format!("Docker/containerd update transaction failed: {reason}"),
                ));
            }
        }
        Ok(None)
    }

    /// The dist-upgrade without Docker, with the health check after it.
    fn install_apt(&mut self) -> std::result::Result<(), RunFailure> {
        self.phase("apt-install");
        match self.apply_dist_upgrade() {
            Ok(()) => if self.removals_allowed {
                "The apt dist-upgrade completed."
            } else {
                "The apt dist-upgrade (--no-remove) completed."
            }
            .clone_into(&mut self.apply_reason),
            Err(reason) => {
                self.apply_reason.clone_from(&reason);
                return Err(self.fail(
                    &format!("apt transaction failed: {reason}"),
                    "AXIOM apt transaction failed",
                    &crate::error::sentence(&reason),
                    &format!("apt transaction failed: {reason}"),
                ));
            }
        }
        // The packages are installed from here on: they belong in the
        // nightly message even if a later stage fails.
        self.record_apt_facts();
        let health = self.check_health();
        if !health.healthy {
            let reason = health.reason;
            return Err(self.fail(
                &format!("System health degraded after apt: {reason}"),
                "AXIOM system health degraded after apt",
                &crate::error::sentence(&reason),
                &format!("Post-update system health check failed: {reason}"),
            ));
        }
        Ok(())
    }

    /// Cleanup, images, final stages and the message.
    fn after_apt(
        &mut self,
        title: &str,
        policy: &apt::Policy,
    ) -> std::result::Result<(), RunFailure> {
        let logger = self.env.logger;
        self.phase("apt-cleanup");
        self.cleanup_packages();
        self.image_stages()?;
        self.final_stages()?;
        let ready = self.wait_aio_ready();
        if !ready.state.ready() {
            return Err(self.fail(
                &format!(
                    "AIO did not return to a confirmed healthy idle state after the updates: {} ({})",
                    ready.state, ready.reason
                ),
                "Nextcloud AIO health degraded after the updates",
                &format!("{}: {}.", ready.state, ready.reason),
                "AIO did not return to a confirmed healthy idle state after the updates.",
            ));
        }
        self.finish_marker();
        let aio = if self.env.aio {
            format!(
                "AIO backup: {} ({}). ",
                self.aio_status.as_str(),
                self.aio_reason
            )
        } else {
            String::new()
        };
        self.report_completion(
            title,
            &format!(
                "{aio}{} {} {}",
                self.apply_reason, policy.reason, self.crowdsec_reason
            ),
        );
        logger.info(if self.env.aio {
            "Authorized apt updates completed; systemd and AIO health were verified."
        } else {
            "Authorized apt updates completed; systemd health was verified."
        });
        Ok(())
    }
}
