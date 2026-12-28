//! V-450: the snapshots of AIO that wait for their archive. Recorded as soon
//! as they are taken, one line per part that a snapshot shows:
//! `time, clean|unclean|restore, snapshot subvolume, place in it, original
//! place`. The next archive of AIO releases them; the state before a restore
//! (V-497) stays for [`RESTORE_FOR`] at least.

use crate::job::Env;
use crate::paths::Paths;
use crate::snapshot::View;
use crate::{fsutil, kv};
use std::path::Path;
use std::time::Duration;

const LIMIT: Duration = Duration::from_mins(5);

/// The kind of the state before a restore, and how long it outlives archives:
/// a wrong archive is noticed after a day or two, not only at once.
const RESTORE: &str = "restore";
pub const RESTORE_FOR: i64 = 3 * 86_400;

/// What one run kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Set {
    pub at: i64,
    /// AIO had stopped cleanly before.
    pub clean: bool,
    /// Taken before `axiom restore nextcloud`.
    pub before_restore: bool,
    /// The snapshot subvolumes.
    pub folders: Vec<String>,
}

fn lines(paths: &Paths) -> Vec<String> {
    kv::read(&paths.aio_kept_file())
        .unwrap_or_default()
        .lines()
        .filter(|l| l.split('\t').count() == 5)
        .map(str::to_owned)
        .collect()
}

fn field(line: &str, n: usize) -> &str {
    line.split('\t').nth(n).unwrap_or_default()
}

/// The kept sets, oldest first.
#[must_use]
pub fn sets(paths: &Paths) -> Vec<Set> {
    let mut sets: Vec<Set> = Vec::new();
    for line in lines(paths) {
        let Ok(at) = field(&line, 0).parse() else {
            continue;
        };
        let folder = field(&line, 2).to_owned();
        match sets.iter_mut().find(|s| s.at == at) {
            Some(set) => {
                if !set.folders.contains(&folder) {
                    set.folders.push(folder);
                }
            }
            None => sets.push(Set {
                at,
                clean: field(&line, 1) != "unclean",
                before_restore: field(&line, 1) == RESTORE,
                folders: vec![folder],
            }),
        }
    }
    sets.sort_by_key(|s| s.at);
    sets
}

fn write(env: &Env<'_>, lines: &[String]) {
    let file = env.paths.aio_kept_file();
    let done = if lines.is_empty() {
        match std::fs::remove_file(&file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(()),
        }
    } else {
        let text = format!("{}\n", lines.join("\n"));
        fsutil::write_atomic(&file, text.as_bytes(), 0o600).map_err(|e| e.message().to_owned())
    };
    if let Err(reason) = done {
        env.logger.warn(&format!(
            "The list of kept AIO snapshots could not be written: {reason}."
        ));
    }
}

/// Deletes the snapshots of the lines that `drop` picks; a line stays while
/// its snapshot could not be removed.
fn delete(env: &Env<'_>, all: Vec<String>, drop: &dyn Fn(&str) -> bool) -> Vec<String> {
    let mut failed: Vec<String> = Vec::new();
    let mut gone: Vec<String> = Vec::new();
    for line in all.iter().filter(|l| drop(l)) {
        let folder = field(line, 2);
        if gone.iter().chain(&failed).any(|f| f == folder) {
            continue;
        }
        let command = crate::exec::Command::new("btrfs", &["subvolume", "delete", folder], LIMIT);
        let removed = env.runner.run(&command).is_ok_and(|o| o.success());
        if removed || !Path::new(folder).exists() {
            gone.push(folder.to_owned());
        } else {
            env.logger.warn(&format!(
                "The kept AIO snapshot {folder} could not be removed."
            ));
            failed.push(folder.to_owned());
        }
    }
    all.into_iter()
        .filter(|l| !gone.iter().any(|f| f == field(l, 2)))
        .collect()
}

/// Records the snapshots of `view`, before anything else uses them. Of older
/// failures only the first stays: it is the closest to the last good archive.
pub fn keep(env: &Env<'_>, view: &View, at: i64, clean: bool) {
    record(env, view, at, if clean { "clean" } else { "unclean" });
}

/// Records the state before a restore (V-497).
pub fn keep_before_restore(env: &Env<'_>, view: &View, at: i64) {
    record(env, view, at, RESTORE);
}

fn record(env: &Env<'_>, view: &View, at: i64, kind: &str) {
    let new = view.binds.iter().filter_map(|(from, original)| {
        let folder = view.taken().iter().find(|t| from.starts_with(t))?;
        Some(format!(
            "{at}\t{kind}\t{}\t{}\t{}",
            folder.display(),
            from.display(),
            original.display()
        ))
    });
    let new: Vec<String> = new.collect();
    if new.is_empty() {
        return;
    }
    // Of failed backups only the first stays; a restore takes nothing away.
    let first = sets(env.paths)
        .into_iter()
        .find(|s| !s.before_restore)
        .map(|s| s.at.to_string());
    let mut all = delete(env, lines(env.paths), &|l| {
        kind != RESTORE && field(l, 1) != RESTORE && first.as_deref() != Some(field(l, 0))
    });
    all.extend(new);
    write(env, &all);
}

/// An archive of AIO is there: nothing needs to wait any longer.
pub fn release(env: &Env<'_>) {
    let all = lines(env.paths);
    if all.is_empty() {
        return;
    }
    let left = delete(env, all, &|l| {
        field(l, 1) != RESTORE
            || field(l, 0)
                .parse::<i64>()
                .map_or(true, |at| env.now - at >= RESTORE_FOR)
    });
    write(env, &left);
}
