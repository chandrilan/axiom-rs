//! The stages of a run besides the packages themselves: apt calls, the image
//! stages, `CrowdSec`, the image cleanup, the endpoint checks and the
//! `WordPress` version.

use super::Updates;
use super::apt::{self, Plan};
use crate::exec::{Command, Output, tail_lines};
use crate::fsutil;
use crate::job::RunFailure;
use crate::log::Level as LogLevel;
use regex::Regex;
use std::collections::BTreeMap;
use std::fs;
use std::time::Duration;

const HEALTHCHECK_ROUNDS: u32 = 12;
const HEALTHCHECK_DELAY: Duration = Duration::from_secs(15);
const WORDPRESS_FILE_PATTERN: &str = r"^[0-9]+\.[0-9]+(\.[0-9]+)?[A-Za-z0-9.+~-]{0,20}$";

/// The outcome of the index refresh and the simulation.
pub(super) struct Planned {
    pub refresh_valid: bool,
    /// The reason text of the refresh (also used when the simulation fails).
    pub refresh_reason: String,
    pub plan: Result<Plan, String>,
}

impl Updates<'_> {
    /// A call whose output may hold repository URLs or credentials: the
    /// output is not logged.
    fn capture(
        &self,
        limit: Duration,
        program: &str,
        args: &[&str],
        noninteractive: bool,
    ) -> Output {
        let mut command = Command::new(program, args, limit);
        if noninteractive {
            command = command
                .env("DEBIAN_FRONTEND", "noninteractive")
                .env("NEEDRESTART_MODE", "l");
        }
        self.env
            .runner
            .run(&command)
            .unwrap_or_else(|error| Output::exited(127, "", error.message()))
    }

    /// Refreshes the indexes, then simulates. A failed refresh invalidates
    /// the plan and is never taken for an empty update set.
    pub(super) fn refresh_and_plan(&self) -> Planned {
        let refresh = self.capture(Duration::from_mins(30), "apt-get", &["update"], false);
        let status = refresh.status_number();
        let failed_text = Regex::new(r"(?im)^(Err:|E:)|Failed to fetch|Some index files failed")
            .expect("static pattern")
            .is_match(&refresh.combined());
        let reason = if status != 0 {
            Some(format!("apt-get update failed with exit status {status}."))
        } else if failed_text {
            Some("apt-get update reported failed or incomplete repository indexes.".to_owned())
        } else {
            None
        };
        if let Some(reason) = reason {
            return Planned {
                refresh_valid: false,
                refresh_reason: reason,
                plan: Err(
                    "No plan is valid because apt-get update failed or was incomplete.".to_owned(),
                ),
            };
        }
        Planned {
            refresh_valid: true,
            refresh_reason: "apt package indexes were refreshed successfully during this run."
                .to_owned(),
            plan: self.simulate_dist_upgrade(),
        }
    }

    fn simulate_dist_upgrade(&self) -> Result<Plan, String> {
        let output = self.command(Duration::from_mins(10), "apt-get", &["-s", "dist-upgrade"]);
        let status = output.status_number();
        if status != 0 {
            return Err(format!(
                "apt-get simulation failed with exit status {status}."
            ));
        }
        apt::parse_simulation(&output.combined())
    }

    /// Installs the whole plan: `dist-upgrade` without removals. Needrestart
    /// only lists what needs a restart; the one controlled reboot of the
    /// night does the restarting.
    pub(super) fn apply_dist_upgrade(&self) -> Result<(), String> {
        let output = self.capture(
            Duration::from_hours(2),
            "apt-get",
            &[
                "-y",
                "--no-remove",
                "-o",
                "Dpkg::Options::=--force-confdef",
                "-o",
                "Dpkg::Options::=--force-confold",
                "dist-upgrade",
            ],
            true,
        );
        let status = output.status_number();
        if status == 0 {
            Ok(())
        } else {
            Err(format!(
                "The apt dist-upgrade (--no-remove) failed with exit status {status}."
            ))
        }
    }

    /// `autoremove` and `clean`; a failure is a warning and an incident,
    /// never an abort.
    pub(super) fn cleanup_packages(&mut self) {
        let logger = self.env.logger;
        let mut statuses = [0, 0];
        let steps: [(&str, &[&str], u64, bool); 2] = [
            ("autoremove", &["-y", "autoremove"], 3600, true),
            ("clean", &["clean"], 600, false),
        ];
        for (index, (name, args, seconds, noninteractive)) in steps.into_iter().enumerate() {
            let output = self.capture(
                Duration::from_secs(seconds),
                "apt-get",
                args,
                noninteractive,
            );
            let status = output.status_number();
            statuses[index] = status;
            if status != 0 {
                for line in tail_lines(&output.combined(), crate::exec::LOG_TAIL_LINES).lines() {
                    logger.log(LogLevel::Out, &format!("apt-get {name}: {line}"));
                }
            }
        }
        if statuses == [0, 0] {
            return;
        }
        let reason = format!(
            "apt cleanup failed (autoremove exit status {}, clean exit status {}).",
            statuses[0], statuses[1]
        );
        self.add_warning(&reason);
        self.incident(&reason);
    }

    /// Hub update and upgrade, service restart, then the service must be
    /// active. Independent from the package transaction.
    fn crowdsec(&mut self) -> Result<(), ()> {
        if !(self.has_tool)("cscli") {
            "CrowdSec CLI is not installed; hub maintenance was skipped."
                .clone_into(&mut self.crowdsec_reason);
            return Ok(());
        }
        let steps: [(&str, &str, &[&str], u64, &str); 4] = [
            (
                "cscli",
                "cscli hub update failed with exit status",
                &["hub", "update"],
                600,
                "",
            ),
            (
                "cscli",
                "cscli hub upgrade failed with exit status",
                &["hub", "upgrade"],
                1800,
                "",
            ),
            (
                "systemctl",
                "Restarting the CrowdSec service failed with exit status",
                &["restart", "crowdsec"],
                120,
                "",
            ),
            (
                "systemctl",
                "CrowdSec is not confirmed active after restart (exit status",
                &["is-active", "--quiet", "crowdsec"],
                30,
                ")",
            ),
        ];
        for (program, failure, args, seconds, tail) in steps {
            let output = self.command(Duration::from_secs(seconds), program, args);
            let status = output.status_number();
            if status != 0 {
                self.crowdsec_reason = format!("{failure} {status}{tail}.");
                return Err(());
            }
        }
        "CrowdSec hub update and upgrade completed; the service is active."
            .clone_into(&mut self.crowdsec_reason);
        Ok(())
    }

    /// Removes only dangling images; tagged images, stopped containers and
    /// volumes stay.
    fn prune_images(&mut self) {
        let output = self.command(Duration::from_mins(10), "docker", &["image", "prune", "-f"]);
        if !output.success() {
            let reason = "docker image prune failed.";
            self.add_warning(reason);
            self.incident(reason);
        }
    }

    /// Containers that were just recreated need time to answer: the
    /// endpoints that fail are checked again in rounds.
    fn healthchecks(&self) -> Result<(), String> {
        let mut pending: Vec<&String> = self.lists.healthchecks.iter().collect();
        for round in 1..=HEALTHCHECK_ROUNDS {
            pending.retain(|url| {
                let out = self.command(
                    Duration::from_secs(20),
                    "curl",
                    &["-fsS", "-m", "10", "-o", "/dev/null", url],
                );
                !out.success()
            });
            if pending.is_empty() || round == HEALTHCHECK_ROUNDS {
                break;
            }
            self.env.logger.info(&format!(
                "{} endpoint(s) did not answer yet (round {round} of {HEALTHCHECK_ROUNDS}); checking again in {}s.",
                pending.len(),
                HEALTHCHECK_DELAY.as_secs()
            ));
            (self.sleep)(HEALTHCHECK_DELAY);
        }
        if pending.is_empty() {
            Ok(())
        } else {
            let urls: Vec<&str> = pending.iter().map(|u| u.as_str()).collect();
            Err(format!(
                "One or more configured endpoints failed: {}",
                urls.join(" ")
            ))
        }
    }

    /// `CrowdSec`, image cleanup, endpoint checks, `WordPress` version: the
    /// stages of every run that ends well.
    pub(super) fn final_stages(&mut self) -> Result<(), RunFailure> {
        self.phase("crowdsec");
        if self.crowdsec().is_err() {
            let reason = self.crowdsec_reason.clone();
            return Err(self.abort(
                "AXIOM CrowdSec maintenance failed",
                &crate::error::sentence(&reason),
                &format!("CrowdSec hub maintenance failed: {reason}"),
            ));
        }
        self.phase("image-prune");
        self.prune_images();
        self.phase("healthchecks");
        if let Err(reason) = self.healthchecks() {
            return Err(self.abort(
                "AXIOM endpoint health checks failed",
                &crate::error::sentence(&reason),
                &format!("Post-update endpoint health checks failed: {reason}"),
            ));
        }
        self.wordpress_check();
        self.version_hints();
        Ok(())
    }

    /// Watchtower, framed by the rollback tags.
    pub(super) fn image_stages(&mut self) -> Result<(), RunFailure> {
        self.rollback.snapshot();
        if let Err(reason) = self.run_watchtower() {
            self.rollback.finish((self.clock)());
            return Err(self.abort(
                "AXIOM Watchtower update failed",
                &crate::error::sentence(&reason),
                &format!("Watchtower update transaction failed: {reason}"),
            ));
        }
        self.rollback.finish((self.clock)());
        Ok(())
    }

    /// The running containers with an official `wordpress` image and the
    /// version their files report.
    fn wordpress_versions(&self) -> BTreeMap<String, String> {
        let mut found = BTreeMap::new();
        let listing = self.command(
            Duration::from_secs(15),
            "docker",
            &["ps", "--format", "json"],
        );
        if !listing.success() {
            return found;
        }
        let image =
            Regex::new(r"^(docker\.io/)?(library/)?wordpress(:|@|$)").expect("static pattern");
        let valid = Regex::new(WORDPRESS_FILE_PATTERN).expect("static pattern");
        let assignment = Regex::new(r"(?m)^\$wp_version\s*=\s*'([^']*)'").expect("static pattern");
        let Ok(containers) = crate::dockerps::parse(&listing.stdout) else {
            self.env.logger.warn(
                "The output of docker ps has an unknown format; no WordPress version was read.",
            );
            return found;
        };
        for container in containers {
            let (name, image_name) = (container.name.as_str(), container.image.as_str());
            let name_ok = name.starts_with(|c: char| c.is_ascii_alphanumeric())
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
            if !name_ok || !image.is_match(image_name.trim()) {
                continue;
            }
            let file = self.command(
                Duration::from_secs(20),
                "docker",
                &["exec", name, "cat", "/var/www/html/wp-includes/version.php"],
            );
            if !file.success() {
                continue;
            }
            let Some(version) = assignment
                .captures(&file.combined())
                .map(|c| c[1].to_owned())
                .filter(|v| valid.is_match(v))
            else {
                continue;
            };
            found.insert(name.to_owned(), version);
        }
        found
    }

    /// For the nightly message: a `WordPress` container whose major.minor
    /// version changed since the last run (6.8 to 6.9, not a patch update).
    /// Best effort: nothing here fails a run; the first run only saves.
    pub(super) fn wordpress_check(&self) {
        let file = self.env.paths.wordpress_versions_file();
        let valid = Regex::new(WORDPRESS_FILE_PATTERN).expect("static pattern");
        let mut known: BTreeMap<String, String> = BTreeMap::new();
        let regular = fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file());
        if regular && let Ok(text) = fs::read_to_string(&file) {
            for line in text.lines() {
                if let Some((name, version)) = line.split_once('\t')
                    && !name.is_empty()
                    && valid.is_match(version)
                {
                    known.insert(name.to_owned(), version.to_owned());
                }
            }
        }
        let series = |version: &str| {
            let mut parts = version.split('.');
            format!(
                "{}.{}",
                parts.next().unwrap_or_default(),
                parts.next().unwrap_or_default()
            )
        };
        for (name, version) in self.wordpress_versions() {
            if let Some(old) = known.get(&name)
                && series(old) != series(&version)
            {
                self.env.facts.add(
                    self.env.logger,
                    "wordpress_version",
                    &format!("{name}|{old}|{version}"),
                );
                self.history(
                    "wp",
                    &[
                        ("n", name.clone().into()),
                        ("o", old.clone().into()),
                        ("v", version.clone().into()),
                    ],
                );
            }
            known.insert(name, version);
        }
        let mut lines: Vec<String> = known.iter().map(|(n, v)| format!("{n}\t{v}\n")).collect();
        lines.sort();
        let data: String = lines.concat();
        if !data.is_empty()
            && let Err(e) = fsutil::write_atomic(&file, data.as_bytes(), 0o600)
        {
            self.env.logger.warn(&format!(
                "The WordPress version record {} could not be written: {e}.",
                file.display()
            ));
        }
    }
}
