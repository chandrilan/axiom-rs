//! `axiom timeshift remove-incomplete NAME` (V-112): removes the directory
//! a crashed Timeshift run left without `info.json`. Never automatic: the
//! operator names the directory.

use super::{Settings, is_snapshot_name, read_snapshots};
use crate::error::{Error, Result};
use crate::job::Env;
use crate::lock::MaintenanceLock;
use std::io::Write;

/// Removes the incomplete snapshot `name`.
///
/// # Errors
/// The name is no snapshot name, the snapshot is complete, Timeshift works
/// in Btrfs mode, a mount lies below the directory, or removing fails.
pub fn remove_incomplete(
    env: &Env<'_>,
    settings: &Settings,
    name: &str,
    _held: &MaintenanceLock,
    out: &mut dyn Write,
) -> Result<()> {
    if !is_snapshot_name(name) {
        return Err(Error::usage(
            "The name must look like a snapshot directory: YYYY-MM-DD_HH-MM-SS.",
        ));
    }
    let found = read_snapshots(&settings.snapshot_dir).map_err(|e| {
        Error::failure(format!(
            "{} cannot be read: {e}",
            settings.snapshot_dir.display()
        ))
    })?;
    let Some(snapshot) = found.iter().find(|s| s.name == name) else {
        return Err(Error::failure(format!(
            "There is no directory {name} in {}.",
            settings.snapshot_dir.display()
        )));
    };
    if snapshot.complete {
        return Err(Error::failure(format!(
            "{name} has a readable info.json: it is a real snapshot. Remove it with 'timeshift --delete --snapshot {name}'."
        )));
    }
    let btrfs = std::fs::read_to_string(env.paths.timeshift_conf())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .is_some_and(|v| v.get("btrfs_mode").and_then(serde_json::Value::as_str) == Some("true"));
    if btrfs {
        return Err(Error::failure(
            "Timeshift works in Btrfs mode: its snapshots are subvolumes; remove this one with 'btrfs subvolume delete'.",
        ));
    }
    let dir = settings.snapshot_dir.join(name);
    let shown = dir.display().to_string();
    let mounts = std::fs::read_to_string(env.paths.proc_dir().join("mounts")).unwrap_or_default();
    if mounts
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .any(|point| point == shown || point.starts_with(&format!("{shown}/")))
    {
        return Err(Error::failure(format!(
            "Something is still mounted below {shown}; release it first (axiom timeshift status shows stale mounts)."
        )));
    }
    std::fs::remove_dir_all(&dir)
        .map_err(|e| Error::failure(format!("{shown} could not be removed: {e}")))?;
    env.logger.info(&format!(
        "Removed the incomplete Timeshift directory {shown}."
    ));
    let _ = writeln!(out, "removed incomplete snapshot {name}");
    Ok(())
}
