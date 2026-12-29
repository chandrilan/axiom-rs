//! The system snapshots on a root of Btrfs (V-397):
//! one read-only snapshot of `@` per night, before the updates, and a way back
//! to one of them.
//!
//! The snapshots lie in [`FOLDER`] at the top of the file system, beside `@`,
//! so that they stay where they are when `@` is replaced. Going back turns
//! only the system back, never the data: what lies in [`KEPT`] and in the
//! backup targets is carried over as it is now, and subvolumes below `@`,
//! which no snapshot holds, move to the new `@`.

use crate::btrfs::Root;
use crate::error::{Error, Result};
use crate::exec::Command;
use crate::job::Env;
use crate::lock::MaintenanceLock;
use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(test)]
mod tests;

/// The record of the last snapshot, in the state folder.
pub const MARKER: &str = "last-successful-snapshot";
/// The user's own list of paths that a way back keeps, in the config folder.
pub const KEEP_LIST: &str = "rollback-keep.list";
/// The folder of the snapshots, at the top of the file system.
pub const FOLDER: &str = "@axiom-snapshots";
/// The copy of `@` as it was, after a way back.
const REPLACED: &str = "replaced-";
/// The line of the record that says the backup took the snapshot.
const FROM_BACKUP: &str = "source=backup\n";
/// So long the replaced system stays.
const REPLACED_DAYS: i64 = 7;
/// Below `/`: data and state that a way back never turns back.
const KEPT: [&str; 10] = [
    "home",
    "opt/docker",
    "root",
    "srv/axiom-offsite-export",
    "var/lib/axiom",
    "var/lib/containerd",
    "var/lib/crowdsec/data",
    "var/lib/docker",
    "var/lib/smartmontools",
    "var/log",
];
/// What a way back is for: a backup target or a line of the exclude list
/// below these does not stop it.
const SYSTEM: [&str; 7] = ["bin", "boot", "etc", "lib", "lib64", "sbin", "usr"];
const QUICK: Duration = Duration::from_mins(5);
const LONG: Duration = Duration::from_hours(2);

fn run(env: &Env<'_>, program: &str, args: &[&str], limit: Duration) -> Result<String> {
    let command = Command::new(program, args, limit);
    let out = env.runner.run(&command)?;
    if out.success() {
        Ok(out.stdout)
    } else {
        Err(Error::failure(format!(
            "{} failed: {}",
            command.display(),
            out.stderr.trim()
        )))
    }
}

fn text(path: &Path) -> String {
    path.display().to_string()
}

/// The top of the file system, mounted while this lives.
struct Top<'a, 'e> {
    env: &'a Env<'e>,
    dir: PathBuf,
}

impl<'a, 'e> Top<'a, 'e> {
    fn mount(env: &'a Env<'e>, root: &Root) -> Result<Self> {
        let dir = env.paths.run_dir().join("top");
        crate::fsutil::create_private_dir(&dir)?;
        let what = format!("UUID={}", root.uuid);
        run(
            env,
            "mount",
            &["-o", "subvolid=5", &what, &text(&dir)],
            QUICK,
        )?;
        Ok(Self { env, dir })
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
}

impl Drop for Top<'_, '_> {
    fn drop(&mut self) {
        if let Err(error) = run(self.env, "umount", &[&text(&self.dir)], QUICK) {
            self.env.logger.warn(error.message());
        }
    }
}

/// Whether `name` is a snapshot of this module: `YYYY-MM-DD_HH-MM-SS`.
fn is_stamp(name: &str) -> bool {
    name.len() == 19
        && name.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 | 13 | 16 => b == b'-',
            10 => b == b'_',
            _ => b.is_ascii_digit(),
        })
}

fn stamp(env: &Env<'_>, at: i64) -> String {
    jiff::Timestamp::from_second(at)
        .unwrap_or_default()
        .to_zoned_datetime(env.zone.clone())
        .strftime("%Y-%m-%d_%H-%M-%S")
        .to_string()
}

/// The names in the folder: the snapshots, oldest first, and the replaced
/// systems.
fn names(folder: &Path) -> (Vec<String>, Vec<String>) {
    let (mut snapshots, mut replaced) = (Vec::new(), Vec::new());
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_stamp(&name) {
            snapshots.push(name);
        } else if name.strip_prefix(REPLACED).is_some_and(is_stamp) {
            replaced.push(name);
        }
    }
    snapshots.sort();
    replaced.sort();
    (snapshots, replaced)
}

fn delete(env: &Env<'_>, subvolume: &Path) {
    let args = ["subvolume", "delete", &text(subvolume)];
    if let Err(error) = run(env, "btrfs", &args, QUICK) {
        env.logger.warn(error.message());
    }
}

/// Takes the snapshot of the night and removes the oldest ones.
///
/// # Errors
/// The snapshot does not exist afterwards; nothing was removed then.
pub fn snapshot(
    env: &Env<'_>,
    root: &Root,
    _lock: &MaintenanceLock,
    nights: u64,
) -> Result<String> {
    let top = Top::mount(env, root)?;
    add(env, &top, &top.at("@"), "", nights)
}

/// V-460: keeps the snapshot of `/` that the backup reads (`of`) as the way
/// back of this night, so that no second one is taken. `None` if today has a
/// snapshot already: backups by hand shall not push out the older ones.
///
/// # Errors
/// The top of the file system cannot be mounted, or `btrfs` failed.
pub fn keep(
    env: &Env<'_>,
    root: &Root,
    of: &Path,
    _lock: &MaintenanceLock,
    nights: u64,
) -> Result<Option<String>> {
    let top = Top::mount(env, root)?;
    let today = stamp(env, env.now)[..10].to_owned();
    let (snapshots, _) = names(&top.at(FOLDER));
    if snapshots.iter().any(|name| name.starts_with(&today)) {
        return Ok(None);
    }
    add(env, &top, of, FROM_BACKUP, nights).map(Some)
}

/// Whether the backup left the way back of the night that began at `since`.
#[must_use]
pub fn kept_by_backup(paths: &crate::paths::Paths, since: i64) -> bool {
    let file = paths.state_dir().join(MARKER);
    let text = fs::read_to_string(file).unwrap_or_default();
    let field = |key: &str| text.lines().find_map(|line| line.strip_prefix(key));
    text.contains(FROM_BACKUP)
        && field("finished_at=")
            .and_then(|at| at.parse::<i64>().ok())
            .is_some_and(|at| at >= since)
}

/// A read-only snapshot of `of` in the folder, the record, and the old ones go.
fn add(env: &Env<'_>, top: &Top<'_, '_>, of: &Path, origin: &str, nights: u64) -> Result<String> {
    let folder = top.at(FOLDER);
    fs::create_dir_all(&folder)?;
    let name = stamp(env, env.now);
    let target = folder.join(&name);
    run(
        env,
        "btrfs",
        &["subvolume", "snapshot", "-r", &text(of), &text(&target)],
        QUICK,
    )?;
    if !target.is_dir() {
        return Err(Error::failure(format!(
            "btrfs reported success, but the snapshot {name} does not exist."
        )));
    }
    env.facts.add(env.logger, "system_snapshot", &name);
    env.logger.info(&format!("System snapshot {name} created."));
    let marker = format!("name={name}\nfinished_at={}\n{origin}", env.now);
    let file = env.paths.state_dir().join(MARKER);
    if let Err(error) = crate::fsutil::write_atomic(&file, marker.as_bytes(), 0o600) {
        env.logger.warn(error.message());
    }
    let (snapshots, replaced) = names(&folder);
    // The new one never goes: after a clock that was set back it sorts as the
    // oldest.
    let others: Vec<&String> = snapshots.iter().filter(|s| **s != name).collect();
    let keep = usize::try_from(nights).unwrap_or(3).saturating_sub(1);
    for old in &others[..others.len().saturating_sub(keep)] {
        delete(env, &folder.join(old));
    }
    let limit = format!("{REPLACED}{}", stamp(env, env.now - REPLACED_DAYS * 86_400));
    for old in replaced.iter().filter(|r| **r < limit) {
        delete(env, &folder.join(old));
    }
    Ok(name)
}

/// The paths below `/` that a way back carries over, none inside another.
fn kept(extra: &[String]) -> Vec<String> {
    let mut all: Vec<String> = KEPT.iter().map(|p| (*p).to_owned()).collect();
    for entry in extra {
        let path = entry
            .trim()
            .trim_end_matches("/**")
            .trim_end_matches("/*")
            .trim_matches('/');
        let first = path.split('/').next().unwrap_or_default();
        let plain = entry.trim().starts_with('/')
            && !path.contains(['*', '?', '['])
            && !path.split('/').any(|part| part == ".." || part == ".");
        if plain
            && !path.is_empty()
            && !SYSTEM.contains(&first)
            && path != "var"
            && path != "var/lib"
        {
            all.push(path.to_owned());
        }
    }
    all.sort_by(|a, b| Path::new(a).cmp(Path::new(b)));
    let mut out: Vec<String> = Vec::new();
    for path in all {
        if !out.iter().any(|p| Path::new(&path).starts_with(p)) {
            out.push(path);
        }
    }
    out
}

/// What the exclude list and the backup targets add to [`KEPT`].
fn configured(env: &Env<'_>) -> Result<Vec<String>> {
    let list = env.paths.config_dir().join(KEEP_LIST);
    let mut extra: Vec<String> = fs::read_to_string(list)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    extra.extend(crate::lists::entries_quiet(
        env.paths,
        crate::lists::List::BackupTargets,
        false,
    )?);
    Ok(kept(&extra))
}

/// The subvolumes below `subvolume` (relative to it), without those inside
/// another one of them.
fn nested(env: &Env<'_>, top: &Top<'_, '_>, subvolume: &str) -> Result<Vec<String>> {
    let out = run(env, "btrfs", &["subvolume", "list", &text(&top.dir)], QUICK)?;
    let prefix = format!("{subvolume}/");
    let mut found: Vec<&str> = out
        .lines()
        .filter_map(|line| line.split_once(" path ")?.1.strip_prefix(&prefix))
        .collect();
    found.sort_by(|a, b| Path::new(a).cmp(Path::new(b)));
    let mut outer: Vec<String> = Vec::new();
    for path in found {
        if !outer.iter().any(|o| Path::new(path).starts_with(o)) {
            outer.push(path.to_owned());
        }
    }
    Ok(outer)
}

/// A read-only subvolume cannot be moved (the kernel says `EROFS`): it is
/// writable for the moment of the move.
fn rename_subvolume(env: &Env<'_>, from: &Path, to: &Path) -> Result<()> {
    let property = |action: &str, path: &Path, value: &str| {
        let path = text(path);
        let mut args = vec!["property", action, "-ts", path.as_str(), "ro"];
        if !value.is_empty() {
            args.push(value);
        }
        run(env, "btrfs", &args, QUICK)
    };
    let read_only = property("get", from, "")?.trim() == "ro=true";
    if read_only {
        property("set", from, "false")?;
    }
    let moved = fs::rename(from, to);
    if read_only {
        property("set", if moved.is_ok() { to } else { from }, "true")?;
    }
    Ok(moved?)
}

/// Moves the subvolumes below `from` to the same place below `to`. A snapshot
/// shows an empty folder there; anything else in the way is set aside.
fn move_nested(env: &Env<'_>, top: &Top<'_, '_>, from: &str, to: &str) -> Result<()> {
    for path in nested(env, top, from)? {
        let target = top.at(to).join(&path);
        if fs::symlink_metadata(&target).is_ok() && fs::remove_dir(&target).is_err() {
            let mut aside = target.clone().into_os_string();
            aside.push(".axiom-old");
            fs::rename(&target, aside)?;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        rename_subvolume(env, &top.at(from).join(&path), &target)
            .map_err(|e| Error::failure(format!("The subvolume {path} could not be moved: {e}")))?;
    }
    Ok(())
}

fn remove(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(_) => Ok(()),
    }
}

/// Puts what is in `@` now at the same paths of `new`: what is data stays as
/// it is, also where it was removed since the snapshot.
fn carry(env: &Env<'_>, top: &Top<'_, '_>, new: &str, paths: &[String]) -> Result<()> {
    let subvolumes = nested(env, top, "@")?;
    for path in paths {
        // A subvolume moves as a whole, with what lies in it.
        if subvolumes.iter().any(|s| Path::new(path).starts_with(s)) {
            continue;
        }
        let (from, to) = (top.at("@").join(path), top.at(new).join(path));
        remove(&to)?;
        if fs::symlink_metadata(&from).is_err() {
            continue;
        }
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        // `-x`: a subvolume inside is left as an empty folder.
        run(
            env,
            "cp",
            &[
                "-a",
                "-x",
                "--reflink=always",
                "--",
                &text(&from),
                &text(&to),
            ],
            LONG,
        )?;
    }
    Ok(())
}

/// What keeps a way back from being possible or complete.
fn refusals(env: &Env<'_>) -> Result<Vec<String>> {
    let options = run(
        env,
        "findmnt",
        &["-n", "--fstab", "-o", "OPTIONS", "-M", "/"],
        QUICK,
    )?;
    let mut found = Vec::new();
    let options: Vec<&str> = options.trim().split(',').collect();
    if options.iter().any(|o| o.starts_with("subvolid=")) {
        found.push("/etc/fstab names / by \"subvolid\": use \"subvol=@\" only.".to_owned());
    }
    if !options
        .iter()
        .any(|o| matches!(*o, "subvol=@" | "subvol=/@"))
    {
        found.push("/etc/fstab does not mount / with \"subvol=@\".".to_owned());
    }
    // A subvolume below `@` that is mounted by itself cannot be moved.
    let mounts = run(
        env,
        "findmnt",
        &["-r", "-n", "-t", "btrfs", "-o", "FSROOT"],
        QUICK,
    )?;
    for root in mounts.lines().filter(|l| l.starts_with("/@/")) {
        found.push(format!(
            "The subvolume {root} is mounted by itself; unmount it first."
        ));
    }
    Ok(found)
}

/// `axiom snapshot rollback NAME`: `/` is that snapshot again after the next
/// restart. Nothing is deleted: the system as it is stays beside the
/// snapshots for a week.
///
/// # Errors
/// Refused before anything is changed, or a step failed; then `@` is as it
/// was.
pub fn rollback(
    env: &Env<'_>,
    root: &Root,
    name: &str,
    yes: bool,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    _lock: &MaintenanceLock,
) -> Result<()> {
    let cannot = |e: std::io::Error| Error::failure(format!("cannot write output: {e}"));
    let refused = refusals(env)?;
    if !refused.is_empty() {
        return Err(Error::failure(refused.join(" ")));
    }
    let paths = configured(env)?;
    let top = Top::mount(env, root)?;
    let folder = top.at(FOLDER);
    let known = names(&folder);
    let wanted = name.strip_prefix(REPLACED).unwrap_or(name);
    if !is_stamp(wanted) || !(known.0.iter().chain(&known.1)).any(|n| n == name) {
        return Err(Error::usage(format!(
            "There is no snapshot {name}; 'axiom snapshot list' names them."
        )));
    }
    let mut question = format!(
        "The system becomes the one of {name} after a restart. Docker is stopped now.\n\
         Kept as they are now: the subvolumes below /, and\n"
    );
    for path in &paths {
        let _ = writeln!(question, "  /{path}");
    }
    let separate = Command::new("mountpoint", &["-q", "--", "/boot"], QUICK);
    if env.runner.run(&separate).is_ok_and(|o| o.success()) {
        question.push_str("/boot is a partition of its own: the kernel stays the newer one.\n");
    }
    out.write_all(question.as_bytes()).map_err(cannot)?;
    if !yes {
        write!(out, "Type {name} to go on: ").map_err(cannot)?;
        out.flush().map_err(cannot)?;
        let mut answer = String::new();
        input.read_line(&mut answer).map_err(cannot)?;
        if answer.trim() != name {
            return Err(Error::failure("Not confirmed; nothing was changed."));
        }
    }
    // Data must not change while it is carried over. A unit that does not
    // exist fails this, so it is checked instead.
    for unit in ["docker.socket", "docker.service", "containerd.service"] {
        let _ = run(env, "systemctl", &["stop", unit], QUICK);
    }
    let replaced = match swap(env, &top, name, &paths) {
        Ok(replaced) => replaced,
        Err(error) => {
            // The system stays as it is: nothing may stay stopped.
            for unit in ["containerd.service", "docker.service", "docker.socket"] {
                let _ = run(env, "systemctl", &["start", unit], QUICK);
            }
            return Err(error);
        }
    };
    env.logger.info(&format!(
        "The system goes back to the snapshot {name} with the next restart; the replaced one: {}.",
        replaced.file_name().unwrap_or_default().to_string_lossy()
    ));
    writeln!(out, "Done. Restart now: sudo systemctl reboot").map_err(cannot)?;
    Ok(())
}

/// The snapshot `name` takes the place of `@`, with what is kept carried
/// over; the path of the replaced system.
fn swap(env: &Env<'_>, top: &Top<'_, '_>, name: &str, paths: &[String]) -> Result<PathBuf> {
    let folder = top.at(FOLDER);
    let active = Command::new(
        "systemctl",
        &["is-active", "--quiet", "docker.service"],
        QUICK,
    );
    if env.runner.run(&active)?.success() {
        return Err(Error::failure(
            "Docker could not be stopped; nothing was changed.",
        ));
    }
    // An earlier try that was cut off: its subvolumes go back first.
    let new = "@axiom-new";
    if top.at(new).exists() {
        move_nested(env, top, new, "@")?;
        run(
            env,
            "btrfs",
            &["subvolume", "delete", &text(&top.at(new))],
            QUICK,
        )?;
    }
    run(
        env,
        "btrfs",
        &[
            "subvolume",
            "snapshot",
            &text(&folder.join(name)),
            &text(&top.at(new)),
        ],
        QUICK,
    )?;
    let prepared = carry(env, top, new, paths).and_then(|()| move_nested(env, top, "@", new));
    let replaced = folder.join(format!("{REPLACED}{}", stamp(env, env.now)));
    let swapped = prepared.and_then(|()| {
        fs::rename(top.at("@"), &replaced)?;
        fs::rename(top.at(new), top.at("@")).map_err(|e| {
            let back = fs::rename(&replaced, top.at("@"));
            Error::failure(format!(
                "The new system could not take the place of @ ({e}){}.",
                if back.is_ok() {
                    ""
                } else {
                    "; @ is missing now: rename it back before a restart"
                }
            ))
        })
    });
    if let Err(error) = swapped {
        if let Err(undo) = move_nested(env, top, new, "@") {
            env.logger.error(undo.message());
        }
        return Err(error);
    }
    Ok(replaced)
}

/// `axiom snapshot list`.
///
/// # Errors
/// The file system cannot be mounted, or the output cannot be written.
pub fn list(env: &Env<'_>, root: &Root, nights: u64, out: &mut dyn Write) -> Result<()> {
    let top = Top::mount(env, root)?;
    let (snapshots, replaced) = names(&top.at(FOLDER));
    let mut report = String::new();
    let _ = writeln!(report, "snapshots: {} (kept: {nights})", snapshots.len());
    for name in snapshots.iter().chain(&replaced) {
        let _ = writeln!(report, "  {name}");
    }
    out.write_all(report.as_bytes())
        .map_err(|e| Error::failure(format!("cannot write output: {e}")))
}
