//! `axiom status`: a read-only view over boot, runs, backup freshness,
//! incidents, AIO and the managed services. Missing information is
//! reported, never an error.

use crate::aio;
use crate::exec::{Command, Runner};
use crate::lists::List;
use crate::log::Logger;
use crate::monitor;
use crate::paths::Paths;
use crate::state::Marker;
use crate::tick::command::Schedule;
use jiff::tz::TimeZone;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use super::boot;

pub mod extras;

/// What the report reads.
pub struct Status<'a> {
    pub paths: &'a Paths,
    pub runner: &'a dyn Runner,
    pub logger: &'a Logger,
    pub now: i64,
    pub zone: TimeZone,
    /// Whether Docker is installed.
    pub has_docker: bool,
    /// `AIO_ENABLED` (V-298).
    pub aio: bool,
    /// The roles of this machine; a pure storage-node has no services,
    /// backup of its own or monitor to report.
    pub roles: crate::roles::Roles,
    /// The mount point of the backup disk on a storage-node.
    pub mount: &'a str,
    /// `OFFSITE_PULL_OVERDUE_SECONDS`, to mark a late pull.
    pub pull_overdue: Option<i64>,
}

fn epoch(text: &str) -> Option<i64> {
    (!text.is_empty() && text.len() <= 12 && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

fn marker_at(file: &Path) -> Option<Marker> {
    let meta = fs::symlink_metadata(file).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    toml::from_str(&fs::read_to_string(file).ok()?).ok()
}

impl Status<'_> {
    fn marker_lines(marker: Option<&Marker>, out: &mut dyn Write) {
        if let Some(m) = marker {
            let _ = writeln!(out, "  run_id={}", m.run_id);
            let _ = writeln!(out, "  started_at={}", m.started_at);
            let _ = writeln!(out, "  phase={}", m.phase);
            let _ = writeln!(out, "  status={}", m.status.as_str());
            if let Some(cause) = m.cause {
                let _ = writeln!(out, "  cause={}", cause.as_str());
            }
        }
    }

    fn age(&self, file: &Path, key: &str) -> Option<i64> {
        crate::kv::value(file, key)
            .as_deref()
            .and_then(epoch)
            .map(|t| (self.now - t).max(0))
    }

    /// The last check of the Borg repository and how long ago it ended.
    fn borg_check(&self, out: &mut dyn Write) {
        let id = crate::borgcheck::REPOSITORY;
        let file = self.paths.state_dir().join(format!("borg-check-{id}"));
        let Some(status) = crate::kv::value(&file, "status") else {
            let _ = writeln!(out, "borg-check {id}: no result yet");
            return;
        };
        let mode = crate::kv::value(&file, "mode").unwrap_or_else(|| "unknown".to_owned());
        let finished = crate::kv::value(&file, "finished_at")
            .as_deref()
            .and_then(epoch)
            .unwrap_or(0);
        let _ = writeln!(
            out,
            "borg-check {id}: {status} ({mode}), {} h ago",
            (self.now - finished).max(0) / 3600
        );
    }

    /// The open findings of the nightly health checks, if there are any
    /// (V-091: `status` is the one place for the state of the machine).
    fn health(&self, out: &mut dyn Write) {
        let findings = crate::health::open_findings(self.paths);
        if findings.is_empty() {
            return;
        }
        let _ = writeln!(out, "health: {} open finding(s)", findings.len());
        for (severity, key, detail) in &findings {
            let _ = writeln!(out, "  {severity} {key}: {detail}");
        }
    }

    /// Writes the whole report.
    #[allow(clippy::too_many_lines)]
    pub fn report(&self, schedule: &Schedule<'_>, out: &mut dyn Write) {
        let paths = self.paths;
        let state_dir = paths.state_dir();
        let _ = writeln!(out, "AXIOM status");
        let _ = writeln!(out, "roles: {}", self.roles);
        match crate::reboot::boot_id(paths) {
            Some(id) => {
                let _ = writeln!(out, "boot-id: {id}");
            }
            None => {
                let _ = writeln!(
                    out,
                    "boot-id: unknown (cannot read {})",
                    paths.proc_dir().join("sys/kernel/random/boot_id").display()
                );
            }
        }
        match crate::kv::value(&boot::state_file(paths), "boot_id") {
            Some(id) => {
                let _ = writeln!(out, "last-recorded-boot: {id}");
            }
            None => {
                let _ = writeln!(out, "last-recorded-boot: none");
            }
        }
        if paths.planned_reboot_file().exists() {
            let _ = writeln!(out, "planned-reboot: marker exists");
        }
        extras::running(paths, self.now, out);
        if self.roles.has(crate::roles::Role::Storage) {
            extras::pi(paths, self.mount, self.now, out);
        }
        if !self.roles.has(crate::roles::Role::Service) {
            let _ = schedule.status(out);
            return;
        }
        extras::offsite_server(paths, self.now, self.pull_overdue, out);
        extras::offsite_session(paths, self.now, out);
        extras::pi_version(paths, self.now, out);
        let nightly = state_dir.join("last-nightly");
        match crate::kv::value(&nightly, "status") {
            Some(status) => match crate::kv::value(&nightly, "finished_at")
                .as_deref()
                .and_then(epoch)
            {
                Some(at) => {
                    let _ = writeln!(
                        out,
                        "last-nightly: {status}, finished {}s ago",
                        (self.now - at).max(0)
                    );
                }
                None => {
                    let _ = writeln!(out, "last-nightly: {status}");
                }
            },
            None => {
                let _ = writeln!(out, "last-nightly: none");
            }
        }
        let active = marker_at(&paths.run_marker());
        let is_file = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file());
        if is_file(&paths.run_marker()) {
            let _ = writeln!(out, "active-run: present");
            Self::marker_lines(active.as_ref(), out);
        } else {
            let _ = writeln!(out, "active-run: none");
        }
        match self.age(&paths.backup_success_file(), "timestamp") {
            Some(age) => {
                let _ = writeln!(out, "last-successful-backup: {age}s ago");
            }
            None => {
                let _ = writeln!(out, "last-successful-backup: none");
            }
        }
        // V-438: only where a copy was ever made.
        for set in crate::aio::kept::sets(paths) {
            let _ = writeln!(
                out,
                "kept-aio-snapshot: {}s ago ({}) {}",
                (self.now - set.at).max(0),
                if set.before_restore {
                    "before a restore"
                } else if set.clean {
                    "clean stop"
                } else {
                    "unclean stop"
                },
                set.folders.join(" ")
            );
        }
        match self.age(&paths.aio_success_file(), "timestamp") {
            _ if !self.aio => {}
            Some(age) => {
                let _ = writeln!(out, "last-successful-aio-backup: {age}s ago");
            }
            None => {
                let _ = writeln!(out, "last-successful-aio-backup: none");
            }
        }
        let mut incidents: Vec<String> = fs::read_dir(&state_dir)
            .into_iter()
            .flatten()
            .filter_map(std::result::Result::ok)
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| {
                n.starts_with("incident-") && Path::new(n).extension().is_some_and(|e| e == "txt")
            })
            .collect();
        incidents.sort();
        if incidents.is_empty() {
            let _ = writeln!(out, "incidents: none");
        } else {
            let _ = writeln!(out, "recent incidents:");
            for name in &incidents[incidents.len().saturating_sub(5)..] {
                let _ = writeln!(out, "  {name}");
            }
        }
        if self.has_docker || !self.aio {
            let found = aio::inspect_if(self.aio, self.runner, self.logger);
            let _ = writeln!(out, "aio-state: {} ({})", found.state, found.reason);
        } else {
            let _ = writeln!(out, "aio-state: unknown (docker is not installed)");
        }
        let list = crate::lists::config_file(paths);
        match crate::lists::entries_quiet(paths, List::ManagedCompose, false) {
            Ok(files) => {
                for file in files.iter().map(String::as_str) {
                    let command = Command::new(
                        "docker",
                        &[
                            "compose",
                            "-f",
                            file,
                            "ps",
                            "--services",
                            "--status",
                            "running",
                        ],
                        Duration::from_secs(30),
                    );
                    match self.runner.run(&command) {
                        Ok(found) if found.success() => {
                            let names: Vec<&str> = found.stdout.split_whitespace().collect();
                            let shown = if names.is_empty() {
                                "none".to_owned()
                            } else {
                                names.join(", ")
                            };
                            let _ = writeln!(out, "services running in {file}: {shown}");
                        }
                        failed => {
                            let why = failed
                                .map_or_else(|e| e.message().to_owned(), |found| found.combined());
                            let why = why.lines().map(str::trim).rfind(|l| !l.is_empty());
                            let why = self.logger.redactor().apply(why.unwrap_or("no answer"));
                            let _ = writeln!(out, "services running in {file}: unknown ({why})");
                        }
                    }
                }
            }
            Err(_) => {
                let _ = writeln!(out, "managed-compose: list is missing ({})", list.display());
            }
        }
        let _ = write!(out, "{}", monitor::status(paths, &self.zone, self.now));
        self.health(out);
        self.borg_check(out);
        for line in crate::progress::status_lines(paths, self.now) {
            let _ = writeln!(out, "{line}");
        }
        crate::scripts::status(paths, self.now, out);
        let _ = schedule.status(out);
    }
}

#[cfg(test)]
mod tests;
