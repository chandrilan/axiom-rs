//! The managed Compose services around the backup: record what runs, stop
//! it, put it back and check that it is back.

use super::{Backup, RunFailure};
use crate::error::Error;
use crate::exec::{Command, LogOptions, Output, run_logged};
use crate::notify::Level;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs;
use std::time::Duration;

const PS_LIMIT: Duration = Duration::from_secs(30);
const COMPOSE_LIMIT: Duration = Duration::from_mins(5);
const RESTORE_WAIT_ATTEMPTS: u32 = 6;
const RESTORE_WAIT_DELAY: Duration = Duration::from_secs(10);

/// The services that ran before the stop, per Compose file.
#[derive(Debug, Default)]
pub struct Plan {
    entries: Vec<(String, Vec<String>)>,
    stopped: bool,
    alerted: bool,
}

impl Plan {
    /// Whether services were stopped and not yet restored.
    pub fn stopped(&self) -> bool {
        self.stopped
    }
}

fn valid_service(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

impl Backup<'_> {
    fn compose(&self, limit: Duration, args: &[&str]) -> Output {
        let command = Command::new("docker", args, limit);
        run_logged(
            self.env.runner,
            self.env.logger,
            &command,
            LogOptions::default(),
        )
        .unwrap_or_else(|error| Output::exited(127, "", error.message()))
    }

    /// The services Compose reports as running (stdout only: warnings go to
    /// stderr), or the exit status of the failed call.
    fn running_services(&self, file: &str) -> std::result::Result<Vec<String>, i32> {
        let out = self.compose(
            PS_LIMIT,
            &[
                "compose",
                "-f",
                file,
                "ps",
                "--services",
                "--status",
                "running",
            ],
        );
        if out.success() {
            Ok(out
                .stdout
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect())
        } else {
            Err(super::status_of(&out))
        }
    }

    fn record_plan(&self) -> crate::error::Result<()> {
        let mut text = String::new();
        for (file, services) in &self.services.entries {
            let _ = writeln!(text, "{file}\t{}", services.join(" "));
        }
        crate::fsutil::write_atomic(
            &self.env.paths.backup_services_file(),
            text.as_bytes(),
            0o600,
        )
        .map_err(|e| {
            Error::failure(format!(
                "Cannot persist backup service state: {}",
                e.message()
            ))
        })
    }

    /// Records what runs now. An existing plan belongs to a run whose
    /// services were never restored; it is not overwritten.
    fn capture_services(&mut self) -> crate::error::Result<()> {
        let plan_file = self.env.paths.backup_services_file();
        if fs::symlink_metadata(&plan_file).is_ok() {
            return Err(Error::failure(format!(
                "Managed services have an unrestored service plan ({}); nothing was stopped. As root, run 'axiom boot recover': it starts what that run left stopped.",
                plan_file.display()
            )));
        }
        self.services.entries.clear();
        for file in &self.lists.compose {
            let services = self.running_services(file).map_err(|status| {
                Error::failure(format!(
                    "Cannot determine running services for {file} (exit status {status})."
                ))
            })?;
            if !services.iter().all(|s| valid_service(s)) {
                return Err(Error::failure(format!(
                    "Compose returned an invalid service name for {file}."
                )));
            }
            self.services.entries.push((file.clone(), services));
        }
        self.record_plan()
    }

    /// Stops the whole project of every file that has running services, in
    /// reverse order; containers and networks go, volumes stay.
    fn stop_services(&mut self) -> crate::error::Result<bool> {
        self.capture_services()?;
        self.services.stopped = true;
        self.safe.set(false);
        let files: Vec<String> = self
            .services
            .entries
            .iter()
            .rev()
            .filter(|(_, s)| !s.is_empty())
            .map(|(f, _)| f.clone())
            .collect();
        for file in files {
            self.phase("stopping-services");
            if !self
                .compose(COMPOSE_LIMIT, &["compose", "-f", &file, "down"])
                .success()
            {
                self.env.logger.warn(&format!(
                    "Stopping managed services failed for {file}; backup will not start."
                ));
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Stops the services; on failure restores them and aborts.
    pub(super) fn stop_or_abort(&mut self) -> std::result::Result<(), RunFailure> {
        match self.stop_services() {
            Err(error) => return Err(RunFailure { error, safe: true }),
            Ok(true) => return Ok(()),
            Ok(false) => {}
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
            Level::Alert,
            "AXIOM backup aborted",
            "A managed service could not be stopped safely. Borg was not started.",
            None,
        );
        Err(self.fail(Error::failure(
            "Backup aborted because a managed service could not be stopped.",
        )))
    }

    /// Starts what ran before, checks it and retries what is missing. The
    /// plan file stays after a failure (and with `keep_plan`, which boot
    /// recovery uses until its whole verification is done).
    pub(super) fn restore_services(&mut self, keep_plan: bool) -> bool {
        if !self.services.stopped {
            return true;
        }
        let logger = self.env.logger;
        let mut failed = false;
        let entries = self.services.entries.clone();
        for (file, names) in entries.iter().filter(|(_, s)| !s.is_empty()) {
            let mut up = vec!["compose", "-f", file.as_str(), "up", "-d"];
            up.extend(names.iter().map(String::as_str));
            if !self.compose(COMPOSE_LIMIT, &up).success() {
                logger.warn(&format!(
                    "Compose reported a start error for {file}; checking and retrying missing services individually."
                ));
            }
            let Ok(found) = self.running_services(file) else {
                logger.error(&format!("Could not verify restored services in {file}."));
                failed = true;
                continue;
            };
            let mut running: HashSet<String> = found.into_iter().collect();
            for service in names {
                if running.contains(service) {
                    continue;
                }
                logger.warn(&format!(
                    "Previously running service {service} is not running yet; retrying it individually."
                ));
                let started = self
                    .compose(COMPOSE_LIMIT, &["compose", "-f", file, "up", "-d", service])
                    .success();
                if started && let Ok(found) = self.running_services(file) {
                    running = found.into_iter().collect();
                }
            }
            // One bounded wait for the whole set, not one per service.
            for attempt in 1..=RESTORE_WAIT_ATTEMPTS {
                let missing: Vec<&str> = names
                    .iter()
                    .filter(|s| !running.contains(*s))
                    .map(String::as_str)
                    .collect();
                if missing.is_empty() {
                    break;
                }
                logger.info(&format!(
                    "Waiting for service(s) {} to run (attempt {attempt} of {RESTORE_WAIT_ATTEMPTS}).",
                    missing.join(" ")
                ));
                (self.sleep)(RESTORE_WAIT_DELAY);
                if let Ok(found) = self.running_services(file) {
                    running = found.into_iter().collect();
                }
            }
            for service in names {
                if !running.contains(service) {
                    logger.error(&format!(
                        "Previously running service {service} is not running after restoration."
                    ));
                    failed = true;
                }
            }
        }
        if failed {
            self.env.notify.set_matrix_stopped(true);
            if !self.services.alerted {
                self.services.alerted = true;
                self.env.notify.notify(
                    Level::Alert,
                    "AXIOM could not restore managed services",
                    "At least one previously running Compose service could not be restarted or verified. Check the local run marker and restore service availability.",
                    None,
                );
            }
            return false;
        }
        if !keep_plan && fs::remove_file(self.env.paths.backup_services_file()).is_err() {
            logger.error("Could not remove the completed backup service-state file.");
            return false;
        }
        self.services.stopped = false;
        logger.info("All previously running managed services were restored and verified.");
        true
    }

    /// Pulls the database images while the services stand still: restoring
    /// then recreates exactly the containers whose image changed. A failure
    /// is a warning; the old image stays.
    pub(super) fn pull_database_images(&mut self) {
        self.phase("database-pull");
        let logger = self.env.logger;
        let files = self.lists.database.clone();
        for file in files {
            let real = self.env.paths.root().join(file.trim_start_matches('/'));
            let regular = fs::symlink_metadata(&real).is_ok_and(|m| m.file_type().is_file());
            if !regular {
                continue;
            }
            let project = file.rsplit('/').nth(1).unwrap_or_default().to_owned();
            let out = self.compose(
                Duration::from_mins(1),
                &["compose", "-f", &file, "config", "--images"],
            );
            if !out.success() {
                logger.warn(&format!(
                    "The images of the {project} project could not be resolved; they are not pulled."
                ));
                continue;
            }
            for image in out.stdout.lines().map(str::trim).filter(|l| !l.is_empty()) {
                self.pull_one(&project, image);
            }
        }
    }

    fn pull_one(&self, project: &str, image: &str) {
        let logger = self.env.logger;
        let before = self.image_id_via_docker(image);
        let pulled = {
            let command = Command::new("docker", &["pull", "-q", image], Duration::from_mins(10));
            run_logged(self.env.runner, logger, &command, LogOptions::default())
                .is_ok_and(|o| o.success())
        };
        if !pulled {
            logger.warn(&format!(
                "The {project} image {image} could not be pulled; the current image stays in use."
            ));
            return;
        }
        let Some(after) = self.image_id_via_docker(image) else {
            logger.warn(&format!(
                "The ID of the pulled image {image} could not be read."
            ));
            return;
        };
        if before.as_deref() == Some(after.as_str()) {
            return;
        }
        if let Some(before) = &before {
            let tag = previous_tag(image);
            let command = Command::new("docker", &["tag", before, &tag], PS_LIMIT);
            let tagged = run_logged(self.env.runner, logger, &command, LogOptions::default())
                .is_ok_and(|o| o.success());
            if !tagged {
                logger.warn(&format!(
                    "The previous {project} image {image} could not be tagged as {tag}."
                ));
            }
            logger.info(&format!(
                "Database image {project}: {image} changed from {} to {}; the previous image is tagged {tag}.",
                short(before, 19),
                short(&after, 19)
            ));
        }
        self.env.facts.add(
            logger,
            "watchtower_database",
            &format!("{project}|{image}|{}", short(&after, 12)),
        );
    }

    fn image_id_via_docker(&self, image: &str) -> Option<String> {
        let command = Command::new(
            "docker",
            &["image", "inspect", "--format", "{{.Id}}", image],
            PS_LIMIT,
        );
        let out = run_logged(
            self.env.runner,
            self.env.logger,
            &command,
            LogOptions::default(),
        )
        .ok()?;
        let id = out.stdout.trim().to_owned();
        (out.success() && id.starts_with("sha256:")).then_some(id)
    }
}

fn short(text: &str, len: usize) -> &str {
    text.get(..len).unwrap_or(text)
}

/// `axiom-previous/<repository>:previous`: without digest and tag, other
/// characters than `a-z0-9._-` become `-`.
fn previous_tag(image: &str) -> String {
    let mut name = image.split('@').next().unwrap_or(image).to_owned();
    let last = name.rsplit('/').next().unwrap_or_default().to_owned();
    if last.contains(':')
        && let Some(cut) = name.rfind(':')
    {
        name.truncate(cut);
    }
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("axiom-previous/{clean}:previous")
}

#[cfg(test)]
pub(super) fn previous_tag_for_tests(image: &str) -> String {
    previous_tag(image)
}
