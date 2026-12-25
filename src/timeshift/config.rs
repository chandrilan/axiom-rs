//! The Timeshift configuration AXIOM wants, the deviations from it, and
//! `axiom timeshift setup [--dry-run | --restore FILE]`.

use super::{LIST_COMMAND_LIMIT, Settings, read_snapshots};
use crate::btrfs::Root;
use crate::error::{Error, Result};
use crate::exec::{Command, LogOptions, run_logged};
use crate::fsutil;
use crate::job::Env;
use crate::lock::MaintenanceLock;
use crate::paths::Paths;
use crate::timefmt::format_epoch;
use serde_json::{Map, Value};
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Cron files that Timeshift writes while a schedule is on.
const CRON_NAMES: [&str; 2] = ["timeshift-hourly", "timeshift-boot"];
const SCHEDULES: [&str; 5] = [
    "schedule_monthly",
    "schedule_weekly",
    "schedule_daily",
    "schedule_hourly",
    "schedule_boot",
];

fn excludes_list(paths: &Paths) -> PathBuf {
    paths.config_dir().join("timeshift-excludes.list")
}

/// Lines of the exclude list: comments (`#…`), surrounding blanks and
/// empty lines removed.
fn list_entries(text: &str) -> Vec<String> {
    text.split('\n')
        .map(|line| line.split('#').next().unwrap_or("").trim().to_owned())
        .filter(|line| !line.is_empty())
        .collect()
}

/// rsync reads `- PATTERN` and `PATTERN` alike: compare without the dash.
fn bare(entry: &str) -> &str {
    entry.strip_prefix("- ").unwrap_or(entry)
}

fn string_of(value: &str) -> Value {
    Value::String(value.to_owned())
}

/// The configuration AXIOM wants, derived from `current` (device, apps and
/// existing excludes are kept). Values are JSON strings, as Timeshift reads
/// them.
///
/// # Errors
/// If `exclude` is present but not a list of strings.
pub fn desired(
    current: &Map<String, Value>,
    list: &str,
    settings: &Settings,
    root: Option<&Root>,
) -> Result<Map<String, Value>> {
    let mut map = current.clone();
    // V-383: a system on `@` is snapshotted by Btrfs itself, on its own disk.
    if let Some(root) = root {
        map.insert("btrfs_mode".to_owned(), string_of("true"));
        map.insert("backup_device_uuid".to_owned(), string_of(&root.uuid));
        map.insert("parent_device_uuid".to_owned(), string_of(""));
        for key in [
            "include_btrfs_home_for_backup",
            "include_btrfs_home_for_restore",
        ] {
            map.insert(
                key.to_owned(),
                string_of(if root.home { "true" } else { "false" }),
            );
        }
    }
    for key in SCHEDULES {
        map.insert(key.to_owned(), string_of("false"));
    }
    map.insert("count_monthly".to_owned(), string_of("0"));
    map.insert(
        "count_weekly".to_owned(),
        string_of(&settings.keep_weekly.to_string()),
    );
    map.insert(
        "count_daily".to_owned(),
        string_of(&settings.keep_daily.to_string()),
    );
    map.insert("count_hourly".to_owned(), string_of("0"));
    map.insert("count_boot".to_owned(), string_of("0"));
    map.insert("stop_cron_emails".to_owned(), string_of("true"));
    let mut old: Vec<String> = Vec::new();
    match current.get("exclude") {
        None | Some(Value::Null) => {}
        Some(Value::Array(items)) => {
            for item in items {
                let Value::String(text) = item else {
                    return Err(Error::failure("Cannot build the Timeshift configuration."));
                };
                old.push(text.clone());
            }
        }
        Some(_) => return Err(Error::failure("Cannot build the Timeshift configuration.")),
    }
    let have: Vec<&str> = old.iter().map(|e| bare(e)).collect();
    let add: Vec<String> = list_entries(list)
        .into_iter()
        .filter(|entry| !have.contains(&bare(entry)))
        .collect();
    let exclude: Vec<Value> = old.iter().cloned().chain(add).map(Value::String).collect();
    map.insert("exclude".to_owned(), Value::Array(exclude));
    Ok(map)
}

fn render(map: &Map<String, Value>) -> Result<String> {
    let mut text = serde_json::to_string_pretty(&Value::Object(map.clone()))
        .map_err(|e| Error::failure(format!("Cannot build the Timeshift configuration: {e}")))?;
    text.push('\n');
    Ok(text)
}

fn read_object(path: &Path) -> Option<Map<String, Value>> {
    match serde_json::from_str(&fs::read_to_string(path).ok()?).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

/// Where the live configuration differs from AXIOM's.
#[must_use]
pub fn deviations(paths: &Paths, settings: &Settings, root: Option<&Root>) -> Vec<String> {
    let conf = paths.timeshift_conf();
    if !conf.exists() {
        return vec![format!("{} is missing", conf.display())];
    }
    let current = read_object(&conf);
    let text = |key: &str, default: &str| -> String {
        let value = current.as_ref().and_then(|m| m.get(key));
        match value {
            None | Some(Value::Null | Value::Bool(false)) => default.to_owned(),
            Some(Value::String(s)) => s.clone(),
            Some(other) => other.to_string(),
        }
    };
    let mut found = Vec::new();
    for key in SCHEDULES {
        let on = if current.is_some() {
            text(key, "false") != "false"
        } else {
            true
        };
        if on {
            found.push(format!(
                "{key} is on: Timeshift schedules snapshots itself again"
            ));
        }
    }
    if current.is_none() || text("count_daily", "") != settings.keep_daily.to_string() {
        found.push(format!("count_daily is not {}", settings.keep_daily));
    }
    if current.is_none() || text("count_weekly", "") != settings.keep_weekly.to_string() {
        found.push(format!("count_weekly is not {}", settings.keep_weekly));
    }
    if let Some(root) = root {
        if text("btrfs_mode", "") != "true" || text("backup_device_uuid", "") != root.uuid {
            found.push("btrfs_mode is off although / is Btrfs".to_owned());
        }
        // What a rollback of `@` must not take back.
        for dir in KEPT_APART {
            if is_part_of_its_parent(&paths.root().join(dir)) {
                found.push(format!(
                    "/{dir} is no subvolume of its own: a rollback would reset it"
                ));
            }
        }
    }
    // Btrfs snapshots know no exclude list.
    let missing = match (&current, fs::read_to_string(excludes_list(paths))) {
        _ if root.is_some() => String::new(),
        (Some(map), Ok(list)) => {
            let have: Vec<String> = match map.get("exclude") {
                Some(Value::Array(items)) => items
                    .iter()
                    .filter_map(|v| v.as_str().map(|s| bare(s).to_owned()))
                    .collect(),
                _ => Vec::new(),
            };
            list_entries(&list)
                .into_iter()
                .filter(|entry| !have.iter().any(|h| h == bare(entry)))
                .collect::<Vec<_>>()
                .join(" ")
        }
        (Some(_), Err(_)) => format!("({} is missing)", excludes_list(paths).display()),
        _ => "(the file is not valid JSON)".to_owned(),
    };
    if !missing.is_empty() {
        found.push(format!("excludes missing: {missing}"));
    }
    for name in CRON_NAMES {
        let file = paths.cron_dir().join(name);
        if file.exists() {
            found.push(format!("{} exists", file.display()));
        }
    }
    found
}

const KEPT_APART: [&str; 3] = ["var/lib/docker", "var/lib/axiom", "var/log"];

/// An existing folder that is not the top of a Btrfs subvolume (those have
/// the inode 256).
fn is_part_of_its_parent(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(dir).is_ok_and(|m| m.is_dir() && m.ino() != 256)
}

/// What `axiom timeshift setup` does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupMode {
    /// Show the difference, change nothing.
    DryRun,
    /// Write the configuration (needs the maintenance lock).
    Apply,
    /// Put back a copy made by an earlier `Apply`.
    Restore(PathBuf),
}

/// Checks shared by every mode: the files must be there and valid.
fn preconditions(paths: &Paths, root: Option<&Root>) -> Result<Map<String, Value>> {
    let conf = paths.timeshift_conf();
    let is_file = fs::symlink_metadata(&conf).is_ok_and(|m| m.is_file());
    if !is_file {
        return Err(Error::config(format!(
            "{} is missing; set up Timeshift once (device) first.",
            conf.display()
        )));
    }
    let list = excludes_list(paths);
    if root.is_none() && !list.is_file() {
        return Err(Error::config(format!("{} is missing.", list.display())));
    }
    read_object(&conf).ok_or_else(|| {
        Error::config(format!(
            "{} is not valid JSON; nothing was changed.",
            conf.display()
        ))
    })
}

/// A private temporary file next to the run files, removed on drop.
struct Temp(PathBuf);

impl Temp {
    fn create(dir: &Path, content: &str) -> Result<Self> {
        fsutil::create_private_dir(dir)?;
        let path = dir.join(format!(
            ".axiom.tmp{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos())
        ));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| Error::failure(format!("Cannot create a temporary file: {e}")))?;
        file.set_permissions(fs::Permissions::from_mode(0o600)).ok();
        file.write_all(content.as_bytes())
            .map_err(|e| Error::failure(format!("Cannot write a temporary file: {e}")))?;
        Ok(Self(path))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// `axiom timeshift setup` and `--dry-run`.
///
/// `lock` is needed to write; a dry run changes nothing and passes `None`.
///
/// # Errors
/// Configuration errors (exit 3) for missing or invalid files, a failure
/// if a file cannot be written or Timeshift no longer finds its device.
pub fn setup(
    env: &Env<'_>,
    settings: &Settings,
    mode: &SetupMode,
    lock: Option<&MaintenanceLock>,
    out: &mut dyn Write,
) -> Result<()> {
    let paths = env.paths;
    let root = super::layout(env, settings);
    let current = preconditions(paths, root.as_ref())?;
    let conf = paths.timeshift_conf();
    if let SetupMode::Restore(file) = mode {
        return restore(env, file, lock.ok_or_else(missing_lock)?);
    }
    let wanted = wanted(env, settings, &current, root.as_ref())?;
    if *mode == SetupMode::DryRun {
        let temp = Temp::create(&paths.run_dir(), &wanted)?;
        let shown = conf.display().to_string();
        let new = temp.0.display().to_string();
        let diff = Command::new(
            "diff",
            &[
                "-u",
                "--label",
                &shown,
                "--label",
                "as AXIOM sets it",
                &shown,
                &new,
            ],
            Duration::from_mins(1),
        );
        if let Ok(output) = env.runner.run(&diff) {
            let _ = out.write_all(output.stdout.as_bytes());
        }
        for name in CRON_NAMES {
            let file = paths.cron_dir().join(name);
            if file.exists() {
                let _ = writeln!(out, "would remove {}", file.display());
            }
        }
        return Ok(());
    }
    let lock = lock.ok_or_else(missing_lock)?;
    apply(
        env,
        settings,
        &conf,
        wanted.as_bytes(),
        root.is_some(),
        lock,
    )
}

fn wanted(
    env: &Env<'_>,
    settings: &Settings,
    current: &Map<String, Value>,
    root: Option<&Root>,
) -> Result<String> {
    let list = fs::read_to_string(excludes_list(env.paths));
    let list = match list {
        Ok(list) => list,
        Err(_) if root.is_some() => String::new(),
        Err(_) => return Err(Error::failure("Cannot build the Timeshift configuration.")),
    };
    render(&desired(current, &list, settings, root)?)
}

/// The nightly step switches a system on `@` to the Btrfs mode by itself
/// (V-383), with the same copy of the old file as `setup`.
pub(super) fn follow_layout(
    env: &Env<'_>,
    settings: &Settings,
    root: &Root,
    lock: &MaintenanceLock,
) -> Result<()> {
    let conf = env.paths.timeshift_conf();
    let current = preconditions(env.paths, Some(root))?;
    let is = |key: &str, value: &str| current.get(key).and_then(Value::as_str) == Some(value);
    if is("btrfs_mode", "true") && is("backup_device_uuid", &root.uuid) {
        return Ok(());
    }
    env.logger
        .info("The system is on Btrfs: Timeshift is switched to its Btrfs mode.");
    let wanted = wanted(env, settings, &current, Some(root))?;
    apply(env, settings, &conf, wanted.as_bytes(), true, lock)
}

fn missing_lock() -> Error {
    Error::failure("Another AXIOM maintenance run is active; Timeshift setup was not started.")
}

fn apply(
    env: &Env<'_>,
    settings: &Settings,
    conf: &Path,
    wanted: &[u8],
    btrfs: bool,
    _lock: &MaintenanceLock,
) -> Result<()> {
    let paths = env.paths;
    let state = paths.state_dir();
    let base = format_epoch(env.now, &env.zone, "%Y%m%dT%H%M%S");
    // Never overwrite an earlier copy (two runs in one second): it may be
    // the only way back.
    let mut stamp = base.clone();
    let mut suffix = 0;
    while state.join(format!("timeshift.json.{stamp}")).exists() {
        suffix += 1;
        stamp = format!("{base}-{suffix}");
    }
    let backup = state.join(format!("timeshift.json.{stamp}"));
    let keep_copy = |from: &Path, to: &Path| {
        fs::read(from)
            .and_then(|data| fsutil::write_atomic(to, &data, 0o600).map_err(std::io::Error::other))
            .map_err(|_| Error::failure(format!("Cannot keep a copy of {}.", from.display())))
    };
    fsutil::create_private_dir(&state)?;
    keep_copy(conf, &backup)?;
    for name in CRON_NAMES {
        let file = paths.cron_dir().join(name);
        if file.exists() {
            keep_copy(&file, &state.join(format!("{name}.{stamp}")))?;
        }
    }
    let mode = fs::metadata(conf).map_or(0o644, |m| m.permissions().mode() & 0o7777);
    fsutil::write_atomic(conf, wanted, mode).map_err(|_| {
        Error::failure(format!(
            "Cannot replace {}; the old file is unchanged.",
            conf.display()
        ))
    })?;
    for name in CRON_NAMES {
        let file = paths.cron_dir().join(name);
        match fs::remove_file(&file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                return Err(Error::failure(format!(
                    "Cannot remove {}; the new configuration is already in place, undo with: axiom timeshift setup --restore {}",
                    file.display(),
                    backup.display()
                )));
            }
        }
    }
    env.logger.info(&format!(
        "Timeshift configuration written; copy of the old one: {} (undo: axiom timeshift setup --restore {}).",
        backup.display(),
        backup.display()
    ));
    // Timeshift must still find its device and snapshots. `--list` ends
    // with 1 when there is no snapshot.
    let list = Command::new("timeshift", &["--list", "--scripted"], LIST_COMMAND_LIMIT);
    let output =
        run_logged(env.runner, env.logger, &list, LogOptions::default()).map_err(|error| {
            Error::failure(format!(
                "{}; the new configuration is already in place, undo with: axiom timeshift setup --restore {}",
                error.message(),
                backup.display()
            ))
        })?;
    // An unreadable snapshot directory is not "no snapshots" (V-069): status
    // 1 only excuses a directory that was read and is empty.
    let snapshots = if btrfs {
        Ok(super::parse_list(&output.stdout))
    } else {
        read_snapshots(&settings.snapshot_dir)
    };
    let code = super::status_number(&output);
    let empty = matches!(&snapshots, Ok(found) if found.is_empty());
    if code != 0 && !(code == 1 && empty) {
        let unreadable = if snapshots.is_err() {
            " (the snapshot directory cannot be read)"
        } else {
            ""
        };
        return Err(Error::failure(format!(
            "timeshift --list ended with status {code} after the change{unreadable}; undo with: axiom timeshift setup --restore {}",
            backup.display()
        )));
    }
    env.logger.info(&format!(
        "Timeshift finds its device; {} snapshot(s).",
        snapshots.map_or(0, |found| found.len())
    ));
    Ok(())
}

/// Puts back a copy made by `setup`, with the cron files of the same stamp.
///
/// # Errors
/// A usage error (exit 2) for a file that `setup` did not make, a
/// configuration error for invalid JSON, a failure if writing fails.
pub fn restore(env: &Env<'_>, file: &Path, _lock: &MaintenanceLock) -> Result<()> {
    let paths = env.paths;
    let state = paths.state_dir();
    let stamp = file
        .strip_prefix(&state)
        .ok()
        .and_then(|rel| rel.to_str())
        .and_then(|name| name.strip_prefix("timeshift.json."))
        .filter(|stamp| valid_stamp(stamp))
        .filter(|_| file.is_file())
        .ok_or_else(|| {
            Error::usage(format!(
                "Usage: axiom timeshift setup --restore {}/timeshift.json.<time stamp> (a copy made by setup).",
                state.display()
            ))
        })?
        .to_owned();
    if read_object(file).is_none() {
        return Err(Error::config(format!(
            "{} is not valid JSON.",
            file.display()
        )));
    }
    let install = |from: &Path, to: &Path| -> Result<()> {
        let data = fs::read(from)
            .map_err(|_| Error::failure(format!("Cannot restore {}.", to.display())))?;
        fsutil::write_atomic(to, &data, 0o644)
            .map_err(|_| Error::failure(format!("Cannot restore {}.", to.display())))
    };
    install(file, &paths.timeshift_conf())?;
    for name in CRON_NAMES {
        let copy = state.join(format!("{name}.{stamp}"));
        if copy.is_file() {
            install(&copy, &paths.cron_dir().join(name))?;
        }
    }
    env.logger.info(&format!(
        "Timeshift configuration and cron files restored from {}. Set TIMESHIFT_ENABLED=no if AXIOM should stop taking snapshots.",
        file.display()
    ));
    Ok(())
}

/// `YYYYMMDDTHHMMSS` with an optional `-N` suffix.
fn valid_stamp(stamp: &str) -> bool {
    let (time, suffix) = match stamp.split_once('-') {
        Some((time, suffix)) => (time, Some(suffix)),
        None => (stamp, None),
    };
    let shape = time.len() == 15
        && time.bytes().enumerate().all(|(i, b)| {
            if i == 8 {
                b == b'T'
            } else {
                b.is_ascii_digit()
            }
        });
    shape && suffix.is_none_or(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
}
