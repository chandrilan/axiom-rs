//! What the configuration asks for and nothing has delivered yet (V-370):
//! the archive of a new service before its first backup, the first look of
//! the Pi at the ports. The monitor remembers when it first missed each one,
//! by name, so that a new entry is no alert and a forgotten one is.

use super::state::state_file;
use crate::log::Logger;
use crate::paths::Paths;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;

/// The look of the Pi at the ports (V-357).
pub const PORTS: &str = "ports";
/// Before the name of an archive.
const ARCHIVE: &str = "archive:";

fn file(paths: &Paths) -> PathBuf {
    state_file(paths, "monitor-awaited")
}

fn read(paths: &Paths) -> BTreeMap<String, i64> {
    crate::kv::read(&file(paths))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (name, at) = line.split_once('\t')?;
            Some((name.to_owned(), at.parse().ok()?))
        })
        .collect()
}

/// Since when the archive `name` is missed; `now` if this is the first look.
#[must_use]
pub fn archive_since(paths: &Paths, name: &str, now: i64) -> i64 {
    since(paths, &format!("{ARCHIVE}{name}"), now)
}

/// Since when `what` is missed; `now` if this is the first look.
#[must_use]
pub fn since(paths: &Paths, what: &str, now: i64) -> i64 {
    read(paths).get(what).copied().unwrap_or(now).min(now)
}

/// The archives the configuration expects and no backup ever saved.
fn archives(paths: &Paths) -> Option<Vec<String>> {
    let expected = super::checks::expected_archives(paths)?;
    let saved = crate::backup::manifest::read(&paths.backup_archives_file()).unwrap_or_default();
    Some(
        expected
            .into_iter()
            .filter(|name| !saved.contains_key(name))
            .collect(),
    )
}

/// Notes what is missed now and forgets what came or is no longer asked for.
/// With lists that cannot be read the archives stay as they are.
pub fn note(paths: &Paths, logger: &Logger, now: i64) {
    let before = read(paths);
    let mut missed: Vec<String> = match archives(paths) {
        Some(names) => names.iter().map(|n| format!("{ARCHIVE}{n}")).collect(),
        None => before
            .keys()
            .filter(|k| k.starts_with(ARCHIVE))
            .cloned()
            .collect(),
    };
    if super::checks::wanted_ports(paths).is_some()
        && crate::offsite::OpenPorts::read(paths).is_none()
    {
        missed.push(PORTS.to_owned());
    }
    let after: BTreeMap<String, i64> = missed
        .into_iter()
        .map(|name| {
            let at = before.get(&name).copied().unwrap_or(now);
            (name, at)
        })
        .collect();
    if after == before {
        return;
    }
    let mut text = String::new();
    for (name, at) in &after {
        let _ = writeln!(text, "{name}\t{at}");
    }
    if crate::fsutil::write_atomic(&file(paths), text.as_bytes(), 0o600).is_err() {
        logger.warn("Cannot record what the monitor is waiting for.");
    }
}

/// The line of `axiom monitor status`; empty if every archive was saved.
#[must_use]
pub fn status_line(paths: &Paths) -> String {
    let names: Vec<String> = read(paths)
        .into_keys()
        .filter_map(|k| k.strip_prefix(ARCHIVE).map(str::to_owned))
        .collect();
    if names.is_empty() {
        String::new()
    } else {
        format!("waiting-for-the-first-backup: {}\n", names.join(", "))
    }
}
