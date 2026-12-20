//! The boot: which boot this is, whether a reboot was planned, and the files
//! that remember it.

use crate::error::{Error, Result};
use crate::fsutil;
use crate::job::Env;
use crate::paths::Paths;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

/// A planned reboot that is still in the same boot after this long did not
/// happen.
pub const REBOOT_GRACE: i64 = 600;

/// What kind of boot this is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    FirstRecord,
    SameBoot,
    /// Evidence of unfinished maintenance exists although no reboot did.
    RecoveryPending,
    PlannedReboot,
    UnplannedReboot,
}

/// The boot and what is known about the one before.
#[derive(Clone, Debug)]
pub struct Boot {
    pub id: String,
    pub previous_id: String,
    pub kind: Kind,
}

/// The file with the last recorded boot.
#[must_use]
pub fn state_file(paths: &Paths) -> PathBuf {
    paths.state_dir().join("boot-state")
}

/// The archive of an interrupted run's marker that versions before V-207
/// wrote; nothing writes it any more, the next recovery removes it.
#[must_use]
pub fn legacy_interrupted_archive(paths: &Paths) -> PathBuf {
    paths.state_dir().join("last-interrupted-run")
}

/// The first line `key=value` of a regular file (no symlink).
#[must_use]
pub fn state_value(file: &std::path::Path, key: &str) -> Option<String> {
    let meta = fs::symlink_metadata(file).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let prefix = format!("{key}=");
    fs::read_to_string(file)
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix(&prefix).map(str::to_owned))
}

/// The marker of the planned reboot, fully parsed, or `None` if it does
/// not hold up (several keys twice, unknown keys, empty values, …).
fn parse_marker(paths: &Paths) -> Option<BTreeMap<String, String>> {
    let file = paths.planned_reboot_file();
    let meta = fs::symlink_metadata(&file).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let text = fs::read_to_string(&file).ok()?;
    let mut fields = BTreeMap::new();
    for line in text.lines() {
        let (key, value) = line.split_once('=')?;
        if value.is_empty() && key != "summary" {
            return None;
        }
        if !matches!(
            key,
            "format" | "reason" | "created_at" | "boot_id" | "run_id" | "summary"
        ) {
            return None;
        }
        if fields.insert(key.to_owned(), value.to_owned()).is_some() {
            return None;
        }
    }
    Some(fields)
}

/// A marker is only proof of a planned reboot if it is bound to the boot
/// recorded just before this one and carries every required field.
#[must_use]
pub fn planned_marker_valid(paths: &Paths, previous_boot: &str, now: i64) -> bool {
    let Some(fields) = parse_marker(paths) else {
        return false;
    };
    let get = |key: &str| fields.get(key).map_or("", String::as_str);
    let run_id = get("run_id");
    let created = get("created_at");
    get("format") == "1"
        && crate::reboot::valid_boot_id(get("boot_id"))
        && get("boot_id") == previous_boot
        && !get("reason").is_empty()
        && !run_id.is_empty()
        && run_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !created.is_empty()
        && created.len() <= 12
        && created.bytes().all(|b| b.is_ascii_digit())
        && created.parse::<i64>().is_ok_and(|c| c <= now + 300)
}

/// Persists the boot id (after a verified recovery only, so a failed one
/// still classifies as a reboot).
///
/// # Errors
/// Fails if the file cannot be written.
pub fn record(paths: &Paths, boot_id: &str, now: i64) -> Result<()> {
    if !crate::reboot::valid_boot_id(boot_id) {
        return Err(Error::failure("The boot id is not valid."));
    }
    let text = format!("format=1\nboot_id={boot_id}\nupdated_at={now}\n");
    fsutil::write_atomic(&state_file(paths), text.as_bytes(), 0o600)
}

/// Compares the boot id with the recorded one. Fails closed: without a
/// readable boot id nothing is recovered.
///
/// # Errors
/// The boot id cannot be read, or an invalid marker cannot be removed.
pub fn classify(env: &Env<'_>) -> Result<Boot> {
    let paths = env.paths;
    let Some(id) = crate::reboot::boot_id(paths) else {
        let path = paths.proc_dir().join("sys/kernel/random/boot_id");
        env.logger.error(&format!(
            "Cannot read the current boot id from {}.",
            path.display()
        ));
        return Err(Error::config("Cannot read the current boot id."));
    };
    let mut boot = Boot {
        id,
        previous_id: "unknown".to_owned(),
        kind: Kind::FirstRecord,
    };
    let file = state_file(paths);
    if fs::symlink_metadata(&file).is_err() {
        return Ok(boot);
    }
    if let Some(recorded) = state_value(&file, "boot_id") {
        if recorded == boot.id {
            boot.kind = Kind::SameBoot;
            return Ok(boot);
        }
        boot.previous_id = recorded;
    }
    if planned_marker_valid(paths, &boot.previous_id, env.now) {
        boot.kind = Kind::PlannedReboot;
        return Ok(boot);
    }
    let marker = paths.planned_reboot_file();
    if fs::symlink_metadata(&marker).is_ok() {
        env.recorder().note_incident(
            "reboot",
            "An invalid planned-reboot marker was found; the boot is classified as unplanned.",
            None,
        );
        fs::remove_file(&marker).map_err(|_| {
            env.logger
                .error("Could not remove the invalid planned-reboot marker.");
            Error::failure("Could not remove the invalid planned-reboot marker.")
        })?;
    }
    boot.kind = Kind::UnplannedReboot;
    Ok(boot)
}
