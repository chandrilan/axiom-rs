//! The safety gate before and after every step of the updates: systemd,
//! the package system, leftovers of earlier runs and the health of the
//! Docker containers. Read-only; every doubt is an error.

use crate::exec::{Attempt, Command, LogOptions, Output, retry, run_logged};
use crate::job::Env;
use crate::lists::List;
use crate::state::{RunState, RunStatus};
use std::fs;
use std::path::{Path, PathBuf};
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
    /// Failed units the services do not need; they hold nothing up (V-491).
    pub unrelated: Vec<String>,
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
            Ok(Some(marker)) if marker.status != RunStatus::Done => {
                errors.push("an unfinished previous maintenance run requires recovery".to_owned());
            }
            Ok(Some(_)) => {}
        }
    }
}

/// The mount point of a `.mount` or `.automount` unit (`systemd-escape`).
fn mount_point(unit: &str) -> Option<PathBuf> {
    let name = unit
        .strip_suffix(".mount")
        .or_else(|| unit.strip_suffix(".automount"))?;
    if name == "-" {
        return Some(PathBuf::from("/"));
    }
    let mut path = vec![b'/'];
    let mut rest = name.as_bytes();
    while let Some((&first, tail)) = rest.split_first() {
        let hex = tail
            .strip_prefix(b"x")
            .and_then(|t| t.get(..2))
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (first, hex) {
            (b'\\', Some(byte)) => {
                path.push(byte);
                rest = &tail[3..];
                continue;
            }
            (b'-', _) => path.push(b'/'),
            (other, _) => path.push(other),
        }
        rest = tail;
    }
    Some(PathBuf::from(String::from_utf8_lossy(&path).into_owned()))
}

/// What the services rest on: Docker's data, the mounts AXIOM requires, the
/// backup targets and the folders of the Compose files. `None`: unknown.
fn service_paths(env: &Env<'_>) -> Option<Vec<PathBuf>> {
    let list = |which| crate::lists::entries_quiet(env.paths, which, false).ok();
    let mut paths: Vec<PathBuf> = ["/var/lib/docker", "/var/lib/containerd"]
        .into_iter()
        .map(PathBuf::from)
        .collect();
    for mount in env.paths.required_mounts() {
        let below = mount.strip_prefix(env.paths.root()).unwrap_or(&mount);
        paths.push(Path::new("/").join(below));
    }
    paths.extend(list(List::BackupTargets)?.into_iter().map(PathBuf::from));
    paths.extend(list(List::ManagedCompose)?.into_iter().map(PathBuf::from));
    Some(paths)
}

/// V-491: whether the services need this failed unit: Docker itself, or a
/// mount that one of their paths would lie on. Every doubt counts as needed.
fn needed(env: &Env<'_>, unit: &str) -> bool {
    if ["docker.service", "docker.socket", "containerd.service"].contains(&unit) {
        return true;
    }
    let Some(place) = mount_point(unit) else {
        return false;
    };
    let Some(paths) = service_paths(env) else {
        return true;
    };
    let mounts = fs::read_to_string(env.paths.root().join("proc/mounts")).unwrap_or_default();
    // A mount below the failed one carries its paths itself.
    let deeper: Vec<PathBuf> = mounts
        .lines()
        .filter_map(|line| line.split(' ').nth(1))
        .map(|p| PathBuf::from(p.replace("\\040", " ")))
        .filter(|m| *m != place && m.starts_with(&place))
        .collect();
    paths
        .iter()
        .any(|p| p.starts_with(&place) && !deeper.iter().any(|m| p.starts_with(m)))
}

/// The critical errors, all of them, and the failed units that are none.
fn critical_errors(env: &Env<'_>, context: &Context<'_>) -> (Vec<String>, Vec<String>) {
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
    let mut unrelated = Vec::new();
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
                    } else if needed(env, &unit) {
                        blocking.push(unit);
                    } else {
                        unrelated.push(unit);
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
    if !unrelated.is_empty() {
        env.logger.warn(&format!(
            "The failed systemd unit(s) {} have nothing to do with the services; the updates go on.",
            unrelated.join(" ")
        ));
    }
    // "degraded" only means that a unit failed: with no failed unit that
    // counts the state is as good as "running".
    let degraded_by_others_only = inspected
        && blocking.is_empty()
        && !(ignored.is_empty() && unrelated.is_empty())
        && state.as_deref() == Some("degraded");
    if state.as_deref() != Some("running") && !degraded_by_others_only {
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
    (errors, unrelated)
}

/// Checks the system once; every error is logged as a warning.
#[must_use]
pub fn check(env: &Env<'_>, context: &Context<'_>) -> Health {
    let (errors, unrelated) = critical_errors(env, context);
    if errors.is_empty() {
        return Health {
            healthy: true,
            reason: "systemd, dpkg, apt dependencies and running Docker containers are healthy."
                .to_owned(),
            unrelated,
        };
    }
    for error in &errors {
        env.logger.warn(&crate::error::sentence(error));
    }
    Health {
        healthy: false,
        reason: format!("Critical maintenance errors: {}.", errors.join(" ")),
        unrelated,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn the_mount_point_of_a_unit_is_read_back() {
        assert_eq!(mount_point("mnt.mount"), Some("/mnt".into()));
        assert_eq!(
            mount_point("mnt-data\\x2draid.automount"),
            Some("/mnt/data-raid".into())
        );
        assert_eq!(mount_point("-.mount"), Some("/".into()));
        assert_eq!(mount_point("ssh.service"), None);
    }

    #[test]
    fn only_a_mount_that_carries_a_path_of_the_services_counts() {
        // V-491.
        let b = Bench::new();
        b.write(
            "etc/axiom/config.toml",
            "[backup]\ntargets = [\"/srv/photos\"]\n\n[[compose]]\nfile = \"/opt/docker/a/compose.yml\"\n",
        );
        b.write(
            "proc/mounts",
            "/dev/a /mnt/data-raid btrfs rw 0 0\n/dev/b /mnt/data-backup ext4 rw 0 0\n",
        );
        let facts = crate::record::Facts::from_env(&b.paths);
        let env = Env {
            paths: &b.paths,
            runner: &b.runner,
            logger: &b.logger,
            notify: &b.notify,
            history: None,
            facts: &facts,
            now: 0,
            zone: jiff::tz::TimeZone::UTC,
            nightly_run_id: None,
            aio: false,
        };
        for unit in [
            "srv.mount",
            "opt-docker.mount",
            "var-lib-docker.mount",
            "docker.socket",
        ] {
            assert!(needed(&env, unit), "{unit}");
        }
        // Another disk; a parent of a mount that stands on its own.
        for unit in ["media-usb.mount", "mnt.mount", "backup-old.timer"] {
            assert!(!needed(&env, unit), "{unit}");
        }
        // Lists that cannot be read: every mount counts.
        b.write("etc/axiom/config.toml", "not toml");
        assert!(needed(&env, "media-usb.mount"));
    }
}
