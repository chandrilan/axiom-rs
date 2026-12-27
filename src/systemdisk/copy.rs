//! A second copy of the system on the data disk (V-421): after the backup the
//! snapshots of the system go with `btrfs send` to the Btrfs there, only what
//! changed since the last time. After the loss of the system disk alone,
//! `axiom restore system --copy` brings them back much faster than Borg.
//!
//! Only for a root on the Btrfs subvolume `@` and a data disk with a Btrfs of
//! its own; otherwise nothing happens.

use super::layout::{ask, entries, text_of};
use crate::error::{Error, Result};
use crate::exec::{Command, Runner};
use crate::job::Env;
use crate::notify::Why;
use crate::snapshot::{self, SYSTEM_EXCLUDES};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The folder of the copies on the data disk.
pub const FOLDER: &str = ".axiom-system";
/// The snapshots on the system disk that the next run sends the difference to.
pub const SOURCE: &str = ".axiom-copy";
const MANIFEST: &str = "manifest.json";
/// Copies kept on the data disk.
const KEPT: usize = 2;
const LIMIT: Duration = Duration::from_hours(6);

/// One subvolume of a copy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    /// Its folder in the copy.
    pub name: String,
    /// Where it is on the system.
    pub at: String,
}

impl Part {
    /// The parts of a complete copy.
    ///
    /// # Errors
    /// Its list is missing or unreadable.
    pub fn read(set: &Path) -> Result<Vec<Self>> {
        let file = set.join(MANIFEST);
        let failed = |e: String| Error::failure(format!("{}: {e}", file.display()));
        let text = std::fs::read_to_string(&file).map_err(|e| failed(e.to_string()))?;
        serde_json::from_str(&text).map_err(|e| failed(e.to_string()))
    }
}

/// The folders of copies below `dir`, oldest first; with `complete` only
/// those that have their list.
fn sets(dir: &Path, complete: bool) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.join(MANIFEST).is_file() == complete)
        .collect();
    found.sort();
    found
}

/// The complete copies below `dir`, oldest first.
#[must_use]
pub fn complete(dir: &Path) -> Vec<PathBuf> {
    sets(dir, true)
}

fn delete(runner: &dyn Runner, set: &Path) -> Result<()> {
    // The list first: what is left of a set is never taken for a whole one.
    let _ = std::fs::remove_file(set.join(MANIFEST));
    for entry in std::fs::read_dir(set).into_iter().flatten().flatten() {
        // An empty folder is what a restored system holds in place of a
        // snapshot of the old one.
        if std::fs::remove_dir(entry.path()).is_ok() {
            continue;
        }
        let at = entry.path().display().to_string();
        ask(runner, "btrfs", &["subvolume", "delete", &at])?;
    }
    std::fs::remove_dir(set).map_err(|e| Error::failure(format!("{}: {e}", set.display())))
}

/// Empties what the system archive leaves out as well, in the snapshot of
/// `/`. A link that leads out of the snapshot is left alone.
fn thin(snapshot: &Path) -> Result<()> {
    let failed = |e: std::io::Error| Error::failure(format!("{}: {e}", snapshot.display()));
    let root = snapshot.canonicalize().map_err(failed)?;
    for left_out in SYSTEM_EXCLUDES {
        let path = root.join(left_out);
        let Ok(real) = path.canonicalize() else {
            continue;
        };
        if real != path {
            continue;
        }
        if !real.is_dir() {
            std::fs::remove_file(&real).map_err(failed)?;
            continue;
        }
        for entry in std::fs::read_dir(&real).map_err(failed)? {
            let entry = entry.map_err(failed)?;
            if entry.file_type().map_err(failed)?.is_dir() {
                std::fs::remove_dir_all(entry.path()).map_err(failed)?;
            } else {
                std::fs::remove_file(entry.path()).map_err(failed)?;
            }
        }
    }
    Ok(())
}

fn send(runner: &dyn Runner, from: &Path, parent: Option<&Path>, to: &Path) -> Result<()> {
    let mut args = vec![
        "-c".to_owned(),
        r#"set -o pipefail; to=$1; shift; btrfs send -q "$@" | btrfs receive -q "$to""#.to_owned(),
        "axiom".to_owned(),
        to.display().to_string(),
    ];
    if let Some(parent) = parent {
        args.extend(["-p".to_owned(), parent.display().to_string()]);
    }
    args.push(from.display().to_string());
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = runner
        .run(&Command::new("bash", &args, LIMIT))
        .map_err(|e| Error::failure(format!("btrfs send could not be started: {e}")))?;
    if out.success() {
        Ok(())
    } else {
        Err(Error::failure(format!(
            "btrfs send failed: {}",
            crate::exec::tail_lines(&out.stderr, 3)
        )))
    }
}

/// The mount point of the data disk, if it can take the copy: a Btrfs that
/// is not the one of the system.
fn target(env: &Env<'_>, system: &str) -> Option<PathBuf> {
    let data = env.paths.data_mount()?;
    let shown = data.display().to_string();
    let text = ask(
        env.runner,
        "findmnt",
        &["-J", "-o", "FSTYPE,UUID", "-M", &shown],
    )
    .ok()?;
    let found = entries(&text, "filesystems").ok()?;
    let mount = found.first()?;
    (text_of(mount, "fstype") == "btrfs" && text_of(mount, "uuid") != system).then_some(data)
}

/// Snapshots every subvolume of the system and sends it into the copy
/// `stamp`.
fn fill(
    env: &Env<'_>,
    pieces: &[snapshot::Piece],
    system: Option<&Path>,
    source: &Path,
    destination: &Path,
    stamp: &str,
) -> Result<()> {
    let (here, there) = (source.join(stamp), destination.join(stamp));
    // The difference needs the same snapshot on both sides.
    let earlier = complete(source).pop().filter(|set| {
        set.file_name()
            .is_some_and(|name| destination.join(name).join(MANIFEST).is_file())
    });
    let before = match &earlier {
        Some(set) => Part::read(set)?,
        None => Vec::new(),
    };
    let mut parts: Vec<Part> = Vec::new();
    let mut seen: Vec<&Path> = Vec::new();
    for piece in pieces {
        if seen.contains(&piece.subvolume.as_path()) {
            continue;
        }
        seen.push(&piece.subvolume);
        let part = Part {
            name: if piece.at == Path::new("/") {
                "root".to_owned()
            } else {
                format!("s{}", parts.len())
            },
            at: piece.at.display().to_string(),
        };
        let at = here.join(&part.name);
        // V-463: `/` as the backup read it, so that the archive, the way
        // back and this copy are of one moment.
        let of = system
            .filter(|_| piece.at == Path::new("/"))
            .unwrap_or(&piece.subvolume);
        let (from, to) = (of.display().to_string(), at.display().to_string());
        ask(env.runner, "btrfs", &["subvolume", "snapshot", &from, &to])?;
        if piece.at == Path::new("/") {
            thin(&at)?;
        }
        ask(
            env.runner,
            "btrfs",
            &["property", "set", "-ts", &to, "ro", "true"],
        )?;
        let parent = earlier
            .as_ref()
            .zip(before.iter().find(|p| p.at == part.at))
            .map(|(set, p)| set.join(&p.name));
        let mut sent = send(env.runner, &at, parent.as_deref(), &there);
        if let (Err(error), Some(_)) = (&sent, &parent) {
            env.logger.warn(&format!(
                "{}: sending only the difference failed, sending all of it: {}",
                part.at,
                error.message()
            ));
            let partial = there.join(&part.name);
            if partial.exists() {
                let partial = partial.display().to_string();
                ask(env.runner, "btrfs", &["subvolume", "delete", &partial])?;
            }
            sent = send(env.runner, &at, None, &there);
        }
        sent?;
        parts.push(part);
    }
    let list = serde_json::to_string(&parts).map_err(|e| Error::failure(e.to_string()))?;
    for set in [&there, &here] {
        crate::fsutil::write_atomic(&set.join(MANIFEST), list.as_bytes(), 0o600)?;
    }
    Ok(())
}

/// Makes one copy; `None`: nothing to do on this machine.
fn copy(env: &Env<'_>, system: Option<&Path>) -> Result<Option<String>> {
    if env.paths.data_mount().is_none() {
        // No data disk any more: an old copy is nothing to warn about.
        let _ = std::fs::remove_file(env.paths.state_dir().join(MADE));
    }
    let Some(root) = crate::btrfs::root_layout(env.runner) else {
        return Ok(None);
    };
    let Some(data) = target(env, &root.uuid) else {
        env.logger
            .info("No second copy of the system: there is no data disk with a Btrfs of its own.");
        return Ok(None);
    };
    let pieces = snapshot::Layout::read(env.runner, env.paths.root())
        .and_then(|layout| layout.system())
        .map_err(Error::failure)?;
    let (source, destination) = (env.paths.root().join(SOURCE), data.join(FOLDER));
    // What an interrupted run left behind.
    for set in sets(&source, false)
        .iter()
        .chain(&sets(&destination, false))
    {
        delete(env.runner, set)?;
    }
    let stamp = jiff::Timestamp::from_second(env.now)
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
        .strftime("%Y%m%d_%H%M%S")
        .to_string();
    let (here, there) = (source.join(&stamp), destination.join(&stamp));
    keep_binary(env, &data);
    crate::fsutil::create_private_dir(&here)?;
    crate::fsutil::create_private_dir(&there)?;
    if let Err(error) = fill(env, &pieces, system, &source, &destination, &stamp) {
        // Half a copy would take room on the data disk until the next night.
        for set in [&there, &here] {
            if let Err(left) = delete(env.runner, set) {
                env.logger.warn(left.message());
            }
        }
        return Err(error);
    }
    for set in complete(&source).iter().filter(|set| **set != here) {
        delete(env.runner, set)?;
    }
    let copies = complete(&destination);
    for set in copies.iter().take(copies.len().saturating_sub(KEPT)) {
        delete(env.runner, set)?;
    }
    let made = format!("timestamp={}\n", env.now);
    if crate::fsutil::write_atomic(&env.paths.state_dir().join(MADE), made.as_bytes(), 0o600)
        .is_err()
    {
        env.logger
            .warn("Cannot record that the copy of the system was made.");
    }
    Ok(Some(there.display().to_string()))
}

/// When the last copy was made (V-438), in the state folder.
pub const MADE: &str = "system-copy";

/// The name of the program beside a backup.
pub const BINARY: &str = "axiom-binary";

/// V-429: the installed program beside a backup, so that a restore needs no
/// download and fits what it restores. A failure is a warning.
pub fn keep_binary(env: &Env<'_>, dir: &Path) {
    let Ok(program) = std::fs::read(env.paths.root().join("usr/local/bin/axiom")) else {
        return;
    };
    let file = dir.join(BINARY);
    if std::fs::read(&file).is_ok_and(|there| there == program) {
        return;
    }
    if let Err(error) = crate::fsutil::write_atomic(&file, &program, 0o755) {
        env.logger.warn(&format!(
            "Cannot keep a copy of AXIOM as {}: {error}.",
            file.display()
        ));
    }
}

/// The copy of this night. A failure is a warning: the backup itself stands.
pub fn run(env: &Env<'_>, system: Option<&Path>) {
    match copy(env, system) {
        Ok(None) => {}
        Ok(Some(set)) => env
            .logger
            .info(&format!("Second copy of the system written to {set}.")),
        Err(error) => {
            let text = format!(
                "The second copy of the system on the data disk failed: {}",
                crate::error::sentence(error.message())
            );
            env.logger.warn(&text);
            let (level, text) = crate::streak::level(
                env.paths,
                "system-copy",
                env.now,
                &text,
                Why::ActionNeeded("axiom status"),
            );
            env.notify
                .notify(level, "AXIOM copy of the system failed", &text, None);
        }
    }
}
