//! Services that stand longer than they should (V-469).
//!
//! AXIOM stops services only for the moment a snapshot takes, and Nextcloud
//! too where AXIOM backs it up (`AIO_OWN_BACKUP`). While a run stops them the
//! checks of the containers are quiet (V-189), so this one looks then. It
//! leaves out what the operator stopped with `axiom stop`, AIO while it
//! updates itself, and an update of Docker. Outside maintenance the checks of
//! the stacks and containers report a stopped service themselves.

use super::system::succeeded_text;
use super::{AIO_CORE_CONTAINERS, Ctx};
use crate::fsutil;
use crate::monitor::CheckResult;
use crate::monitor::state::state_file;
use crate::state::RunState;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;

/// What the keys begin with.
const KEY: &str = "standing:";
/// Nextcloud AIO, which is no project of the managed list.
const AIO: &str = "aio";
/// A look this long ago says nothing about the time since.
const FORGOTTEN_AFTER: i64 = 1800;
/// Phases of a run in which Docker itself is updated.
const DOCKER_UPDATE: [&str; 3] = ["docker-stop", "docker-install", "docker-restore"];

/// Since when each stopped one has been seen stopped.
fn read(text: &str, now: i64) -> BTreeMap<String, i64> {
    text.lines()
        .filter_map(|line| {
            let mut f = line.split('\t');
            let name = f.next()?;
            let since: i64 = f.next()?.parse().ok()?;
            let seen: i64 = f.next()?.parse().ok()?;
            (since <= now && now - seen <= FORGOTTEN_AFTER).then(|| (name.to_owned(), since))
        })
        .collect()
}

/// Whether each service runs now; what cannot be asked is left out.
fn running(ctx: &Ctx, phase: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let stopped = crate::monitor::stopped::list(&ctx.paths);
    let files = crate::lists::entries_quiet(&ctx.paths, crate::lists::List::ManagedCompose, false)
        .unwrap_or_default();
    for file in &files {
        let name = crate::services::project_name(file);
        if stopped.contains(&name) {
            continue;
        }
        let args = [
            "compose",
            "-f",
            file,
            "ps",
            "--services",
            "--status",
            "running",
        ];
        if let Some(text) = succeeded_text(ctx, "docker", &args, 40) {
            out.push((name, text.lines().any(|l| !l.is_empty())));
        }
    }
    if ctx.options.aio_own && phase != "aio-update" {
        let args = ["ps", "--format", "{{.Names}}"];
        if let Some(text) = succeeded_text(ctx, "docker", &args, 20) {
            let names: Vec<&str> = text.lines().collect();
            // AIO's updater runs: AIO updates itself.
            if !names.contains(&"nextcloud-aio-watchtower") {
                let all = AIO_CORE_CONTAINERS.iter().all(|c| names.contains(c));
                out.push((AIO.to_owned(), all));
            }
        }
    }
    out
}

/// One result per service; `quiet` says that maintenance silences the other
/// checks of the services, only then does a stopped one count here.
#[must_use]
pub fn standing(ctx: &Ctx, quiet: bool) -> Vec<CheckResult> {
    let file = state_file(&ctx.paths, "stopped-since");
    let limit = i64::try_from(ctx.settings.stopped_minutes)
        .unwrap_or(0)
        .saturating_mul(60);
    let phase = RunState::new(ctx.paths.run_marker())
        .read()
        .ok()
        .flatten()
        .map(|m| m.phase)
        .unwrap_or_default();
    if limit == 0 || !ctx.options.has_services() || DOCKER_UPDATE.contains(&phase.as_str()) {
        let _ = fs::remove_file(&file);
        return Vec::new();
    }
    let before = read(&fs::read_to_string(&file).unwrap_or_default(), ctx.now);
    let mut after = String::new();
    let mut out = Vec::new();
    for (name, up) in running(ctx, &phase) {
        let key = format!("{KEY}{name}");
        if up {
            out.push(CheckResult::ok(&key));
            continue;
        }
        let since = before.get(&name).copied().unwrap_or(ctx.now);
        let _ = writeln!(after, "{name}\t{since}\t{}", ctx.now);
        if !quiet {
            continue;
        }
        out.push(if ctx.now - since >= limit {
            CheckResult::fail_now(
                &key,
                &format!(
                    "stopped for {} minutes or more while a run holds the maintenance",
                    (ctx.now - since) / 60
                ),
            )
        } else {
            CheckResult::ok(&key)
        });
    }
    if after.is_empty() {
        let _ = fs::remove_file(&file);
    } else {
        let _ = fsutil::write_atomic(&file, after.as_bytes(), 0o600);
    }
    out
}
