//! `axiom timeshift status` (read only).

use super::Settings;
use crate::error::{Error, Result};
use crate::job::Env;
use jiff::civil::DateTime;
use serde_json::Value;
use std::fmt::Write as _;
use std::io::Write;

/// Unix time of a snapshot name (`YYYY-MM-DD_HH-MM-SS`, local time).
fn name_epoch(name: &str, zone: &jiff::tz::TimeZone) -> Option<i64> {
    let (date, time) = name.split_once('_')?;
    let moment: DateTime = format!("{date}T{}", time.replace('-', ":")).parse().ok()?;
    Some(
        moment
            .to_zoned_datetime(zone.clone())
            .ok()?
            .timestamp()
            .as_second(),
    )
}

/// Prints the status. `installed`: whether the `timeshift` program exists.
///
/// # Errors
/// Fails only if the output cannot be written.
pub fn status(
    env: &Env<'_>,
    settings: &Settings,
    installed: bool,
    out: &mut dyn Write,
) -> Result<()> {
    let paths = env.paths;
    let mut report = String::new();
    if settings.enabled(paths, installed) {
        report.push_str("nightly-snapshot: on\n");
    } else {
        report.push_str("nightly-snapshot: off (TIMESHIFT_ENABLED or timeshift not installed)\n");
    }
    let conf = paths.timeshift_conf();
    if conf.exists() {
        let parsed: Option<Value> = std::fs::read_to_string(&conf)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok());
        let line = |key: &str, default: &str| -> Option<String> {
            let value = parsed.as_ref()?.as_object()?.get(key);
            Some(match value {
                None | Some(Value::Null | Value::Bool(false)) => default.to_owned(),
                Some(Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
            })
        };
        match (
            line("backup_device_uuid", "none"),
            line("btrfs_mode", ""),
            line("count_daily", "?"),
            line("count_weekly", "?"),
        ) {
            (Some(device), Some(btrfs), Some(daily), Some(weekly)) => {
                let mode = if btrfs == "true" { "btrfs" } else { "rsync" };
                let _ = writeln!(report, "device: {device}");
                let _ = writeln!(report, "mode: {mode}");
                let _ = writeln!(report, "keep: {daily} daily, {weekly} weekly");
            }
            _ => report.push_str("configuration: not readable\n"),
        }
    }
    for mount in super::stale_mounts(env.paths) {
        let _ = writeln!(
            report,
            "stale-mount: {mount} (the Timeshift process is gone; the next snapshot step releases it)"
        );
    }
    let root = super::layout(env, settings);
    match super::snapshots(env, settings, root.is_some()) {
        Ok(found) => {
            // A directory without a readable info.json is what a crashed or
            // interrupted Timeshift run leaves; Timeshift does not list it,
            // and it is no way back.
            let (snapshots, incomplete): (Vec<_>, Vec<_>) =
                found.into_iter().partition(|s| s.complete);
            let own = snapshots.iter().filter(|s| s.is_axiom()).count();
            let _ = writeln!(report, "snapshots: {} ({own} by AXIOM)", snapshots.len());
            if let Some(newest) = snapshots.last() {
                let age = name_epoch(&newest.name, &env.zone)
                    .map_or(-1, |epoch| (env.now - epoch) / 3600);
                let _ = writeln!(report, "newest: {} ({age} h old)", newest.name);
            }
            for broken in incomplete {
                let _ = writeln!(
                    report,
                    "incomplete: {} (no readable info.json: a crashed or interrupted run; not a way back, AXIOM never deletes it by itself; check it, then 'axiom timeshift remove-incomplete NAME')",
                    broken.name
                );
            }
        }
        Err(_) => {
            let _ = writeln!(
                report,
                "snapshots: {} cannot be read",
                settings.snapshot_dir.display()
            );
        }
    }
    let found = super::deviations(paths, settings, root.as_ref());
    if found.is_empty() {
        report.push_str("deviations: none\n");
    } else {
        for entry in found {
            let _ = writeln!(report, "deviation: {entry}");
        }
    }
    out.write_all(report.as_bytes())
        .map_err(|e| Error::failure(format!("cannot write output: {e}")))
}
