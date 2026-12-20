//! The safety gate before and after every step of the updates: systemd,
//! the package system, leftovers of earlier runs and the health of the
//! Docker containers. Read-only; every doubt is an error.

use crate::exec::{Attempt, Command, LogOptions, Output, retry, run_logged};
use crate::job::Env;
use crate::state::{RunState, RunStatus};
use std::fs;
use std::time::Duration;

/// Attempts and pause of the repeated gate after containers were recreated:
/// a container may be "restarting" for a moment while it waits for its
/// database (B-121).
const SETTLE_ATTEMPTS: u32 = 6;
const SETTLE_DELAY: Duration = Duration::from_secs(10);
/// Waiting for the Docker daemon after a package transaction.
const DOCKER_ATTEMPTS: u32 = 30;
const DOCKER_DELAY: Duration = Duration::from_secs(10);

/// What the gate needs to know about the running job.
#[derive(Clone, Copy, Debug)]
pub struct Context<'a> {
    pub state: &'a RunState,
    /// This run's own marker is the one on disk.
    pub run_active: bool,
    /// This run stopped managed services (the plan file is its own).
    pub services_stopped: bool,
    /// Failed systemd units that do not block the updates
    /// (`updates.ignore_units`, V-199).
    pub ignored_units: &'a [String],
}

/// The result of the gate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Health {
    pub healthy: bool,
    pub reason: String,
}

fn call(env: &Env<'_>, limit: u64, program: &str, args: &[&str]) -> Option<Output> {
    let command = Command::new(program, args, Duration::from_secs(limit));
    run_logged(env.runner, env.logger, &command, LogOptions::default())
        .ok()
        .filter(Output::success)
}

/// The container names of `docker ps` that count, tolerated ones removed.
/// AIO service containers other than Nextcloud and Apache only degrade AIO.
fn critical_names(env: &Env<'_>, output: &str) -> String {
    let (mut kept, mut tolerated) = (Vec::new(), Vec::new());
    for name in output.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if crate::aio::is_noncore_service(name) {
            tolerated.push(name);
        } else {
            kept.push(name);
        }
    }
    if !tolerated.is_empty() {
        env.logger.warn(&format!(
            "Tolerating the unhealthy or restarting AIO service container(s) {}: they only degrade AIO and do not block maintenance.",
            tolerated.join(" ")
        ));
    }
    kept.join(" ")
}

fn marker_errors(env: &Env<'_>, context: &Context<'_>, errors: &mut Vec<String>) {
    let plan = env.paths.backup_services_file();
    if fs::symlink_metadata(&plan).is_ok() && !context.services_stopped {
        errors.push("managed services have an unfinished restoration record".to_owned());
    }
    if fs::symlink_metadata(context.state.path()).is_ok() && !context.run_active {
        match context.state.read() {
            Err(_) | Ok(None) => {
                errors.push("the previous maintenance run marker is unsafe".to_owned());
            }
            Ok(Some(marker)) if marker.status != RunStatus::FailedRecovered => {
                errors.push("an unfinished previous maintenance run requires recovery".to_owned());
            }
            Ok(Some(_)) => {}
        }
    }
}

/// The critical errors, all of them.
fn critical_errors(env: &Env<'_>, context: &Context<'_>) -> Vec<String> {
    let mut errors = Vec::new();
    // The state is read whatever the exit status says: "degraded" exits 1.
    let state = run_logged(
        env.runner,
        env.logger,
        &Command::new("systemctl", &["is-system-running"], Duration::from_secs(30)),
        LogOptions::default(),
    )
    .ok()
    .and_then(|o| o.combined().lines().next().map(|l| l.trim().to_owned()));
    // V-199: a failed unit the operator listed does not stop the updates;
    // every other one is named in the report.
    let mut blocking = Vec::new();
    let mut ignored = Vec::new();
    let mut inspected = false;
    match call(env, 60, "systemctl", &crate::failedunits::ARGS) {
        None => errors.push("failed systemd units could not be inspected".to_owned()),
        Some(o) => match crate::failedunits::parse(&o.stdout) {
            Err(_) => errors.push("failed systemd units could not be inspected".to_owned()),
            Ok(units) => {
                inspected = true;
                for unit in units {
                    if context.ignored_units.contains(&unit) {
                        ignored.push(unit);
                    } else {
                        blocking.push(unit);
                    }
                }
            }
        },
    }
    if !ignored.is_empty() {
        env.logger.warn(&format!(
            "Tolerating the failed systemd unit(s) {} (updates.ignore_units).",
            ignored.join(" ")
        ));
    }
    // "degraded" only means that a unit failed: with every failed unit
    // listed by the operator the state is as good as "running".
    let degraded_by_ignored_only = inspected
        && blocking.is_empty()
        && !ignored.is_empty()
        && state.as_deref() == Some("degraded");
    if state.as_deref() != Some("running") && !degraded_by_ignored_only {
        errors.insert(0, "systemd is not fully running".to_owned());
    }
    if !blocking.is_empty() {
        errors.push(format!(
            "one or more systemd units are failed: {}",
            blocking.join(" ")
        ));
    }
    // dpkg --audit can succeed while it reports unpacked or unconfigured
    // packages, so its status and its output both count.
    match call(env, 60, "dpkg", &["--audit"]) {
        None => errors.push("dpkg audit could not be completed".to_owned()),
        Some(o) if !o.combined().is_empty() => {
            errors.push("dpkg reports an incomplete package transaction".to_owned());
        }
        Some(_) => {}
    }
    if call(env, 120, "apt-get", &["check"]).is_none() {
        errors.push("apt dependency consistency check failed".to_owned());
    }
    marker_errors(env, context, &mut errors);
    if call(env, 30, "docker", &["info"]).is_none() {
        errors.push("Docker daemon is not responding".to_owned());
    } else {
        for (filter, failed, found) in [
            (
                "health=unhealthy",
                "unhealthy Docker containers could not be inspected",
                "Docker reports unhealthy containers",
            ),
            (
                "status=restarting",
                "restarting Docker containers could not be inspected",
                "Docker containers are stuck restarting",
            ),
        ] {
            match call(
                env,
                30,
                "docker",
                &["ps", "--filter", filter, "--format", "{{.Names}}"],
            ) {
                None => errors.push(failed.to_owned()),
                Some(o) => {
                    let names = critical_names(env, &o.combined());
                    if !names.is_empty() {
                        errors.push(format!("{found}: {names}"));
                    }
                }
            }
        }
    }
    errors
}

/// Checks the system once; every error is logged as a warning.
#[must_use]
pub fn check(env: &Env<'_>, context: &Context<'_>) -> Health {
    let errors = critical_errors(env, context);
    if errors.is_empty() {
        return Health {
            healthy: true,
            reason: "systemd, dpkg, apt dependencies and running Docker containers are healthy."
                .to_owned(),
        };
    }
    for error in &errors {
        env.logger.warn(&crate::error::sentence(error));
    }
    Health {
        healthy: false,
        reason: format!("Critical maintenance errors: {}.", errors.join(" ")),
    }
}

/// The gate again and again until it is green or the attempts are used up;
/// the last result decides, so a lasting problem still fails.
pub fn settled(env: &Env<'_>, context: &Context<'_>, sleep: &dyn Fn(Duration)) -> Health {
    retry(SETTLE_ATTEMPTS, SETTLE_DELAY, sleep, |_| {
        let health = check(env, context);
        if health.healthy {
            Attempt::Done(health)
        } else {
            Attempt::Retry(health)
        }
    })
}

/// Waits for the Docker daemon (a package transaction may restart it after
/// apt has returned).
pub fn wait_for_docker(env: &Env<'_>, sleep: &dyn Fn(Duration)) -> bool {
    retry(DOCKER_ATTEMPTS, DOCKER_DELAY, sleep, |_| {
        if call(env, 30, "docker", &["info"]).is_some() {
            Attempt::Done(true)
        } else {
            Attempt::Retry(false)
        }
    })
}
