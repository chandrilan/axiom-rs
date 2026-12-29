//! Log rotation: `axiom.log` and
//! `cron.log` from 2 MiB on, at most 30 gzip generations, generations older
//! than 30 days are removed (also without growth). Runs at the start of
//! every command except `tick`; a second process that finds the rotation
//! lock taken skips it.

use crate::paths::Paths;
use flate2::Compression;
use flate2::write::GzEncoder;
use std::fs::{self, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Size from which a log is rotated.
pub const MAX_BYTES: u64 = 2 * 1024 * 1024;
/// Generations that are kept (`.1.gz` to `.30.gz`).
pub const GENERATIONS: u32 = 30;
/// Age from which a generation is removed.
pub const MAX_AGE: Duration = Duration::from_hours(30 * 24);

/// What a rotation did (for tests and the debug log).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub rotated: Vec<String>,
    pub removed: Vec<String>,
}

fn generation(base: &Path, n: u32) -> PathBuf {
    let mut name = base.as_os_str().to_owned();
    name.push(format!(".{n}.gz"));
    PathBuf::from(name)
}

/// Where the copy grows until it is whole.
fn part(base: &Path) -> PathBuf {
    let mut name = base.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

/// Moves `.N.gz` up by one; the oldest falls out.
fn shift(base: &Path) {
    let _ = fs::remove_file(generation(base, GENERATIONS));
    for n in (1..GENERATIONS).rev() {
        let from = generation(base, n);
        if from.exists() {
            let _ = fs::rename(&from, generation(base, n + 1));
        }
    }
}

/// Both logs are copied and cut: processes that keep the file open (a
/// running nightly, cron's `>>`) go on writing into the same file. The cut
/// follows the last read at once (V-196): what is written during the slow
/// part (compressing, `fsync`) is taken along instead of being lost. A gap
/// of microseconds between the last read and the cut remains; cron writes
/// into `cron.log` from outside, so only a copy-and-cut reaches both logs.
fn rotate_one(path: &Path) -> io::Result<()> {
    let done = rotate_one_with(path, &|| {});
    if done.is_err() {
        let _ = fs::remove_file(part(path));
    }
    done
}

/// [`rotate_one`] with a hook after the first pass (the tests write there).
fn rotate_one_with(path: &Path, after_first_pass: &dyn Fn()) -> io::Result<()> {
    // Never through a symlink: the log directory is private, but a link
    // planted there must not make root write somewhere else.
    let nofollow = rustix::fs::OFlags::NOFOLLOW.bits().cast_signed();
    let mut source = OpenOptions::new()
        .read(true)
        .custom_flags(nofollow)
        .open(path)?;
    // Written beside the generations: they move up only once the copy is
    // whole, so a full disk never pushes them out one by one.
    let part = part(path);
    let target = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(nofollow)
        .open(&part)?;
    let mut encoder = GzEncoder::new(target, Compression::default());
    // The big part, made durable before anything is cut.
    io::copy(&mut source, &mut encoder)?;
    encoder.flush()?;
    encoder.get_ref().sync_data()?;
    after_first_pass();
    // The rest is small: read until nothing new arrives. Then the copy takes
    // its place among the generations, and after one more look the log is
    // cut at once.
    let mut placed = false;
    loop {
        let more = io::copy(&mut source, &mut encoder)?;
        if more > 0 {
            encoder.flush()?;
        } else if placed {
            break;
        } else {
            encoder.get_ref().sync_data()?;
            shift(path);
            fs::rename(&part, generation(path, 1))?;
            placed = true;
        }
    }
    OpenOptions::new()
        .write(true)
        .truncate(true)
        .custom_flags(nofollow)
        .open(path)?;
    encoder.finish()?.sync_all()
}

/// Rotates the logs of `paths` if the log directory is writable. Never
/// fails: logging problems must not stop a command.
#[must_use]
pub fn rotate(paths: &Paths, now: SystemTime) -> Outcome {
    let dir = paths.log_dir();
    let mut outcome = Outcome::default();
    let Ok(lock) = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(dir.join(".rotate.lock"))
    else {
        return outcome;
    };
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock | TryLockError::Error(_)) => return outcome,
    }
    for name in ["axiom.log", "cron.log"] {
        let path = dir.join(name);
        let big = fs::symlink_metadata(&path)
            .is_ok_and(|m| m.file_type().is_file() && m.len() >= MAX_BYTES);
        if big && rotate_one(&path).is_ok() {
            outcome.rotated.push(name.to_owned());
        }
        for n in 1..=GENERATIONS {
            let old = generation(&path, n);
            let aged = fs::metadata(&old)
                .and_then(|m| m.modified())
                .is_ok_and(|t| now.duration_since(t).is_ok_and(|age| age > MAX_AGE));
            if aged && fs::remove_file(&old).is_ok() {
                outcome.removed.push(
                    old.file_name()
                        .map_or_else(String::new, |f| f.to_string_lossy().into_owned()),
                );
            }
        }
    }
    let _ = (&lock).flush();
    outcome
}

#[cfg(test)]
mod tests;
