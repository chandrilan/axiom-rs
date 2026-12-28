//! Advisory locks (`flock`) that coordinate AXIOM processes.
//!
//! Lock files are created once and never deleted: deleting a held file would
//! break coordination with processes that open it later. Locks are released
//! by dropping the guard or when the process ends.

use crate::error::{Error, Result};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// How long a process that needs a repository waits for the offsite session
/// to give way.
const YIELD_WAIT: Duration = Duration::from_mins(2);
/// How long a maintenance lock may be waited for before the run is skipped.
pub const PROBE_WAIT: Duration = Duration::from_secs(1);

/// Shared (readers) or exclusive (writers).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Shared,
    Exclusive,
}

/// A held lock; released on drop.
#[derive(Debug)]
pub struct Lock {
    file: File,
    name: String,
    /// An exclusive lock wrote its start time into the file; it is wiped
    /// again on release.
    stamped: bool,
    /// For repository locks: the bookkeeping entry removed on drop.
    repository: Option<(Arc<Mutex<BTreeSet<String>>>, String)>,
}

impl Drop for Lock {
    fn drop(&mut self) {
        if self.stamped {
            let _ = self.file.set_len(0);
        }
        if let Some((held, id)) = self.repository.take()
            && let Ok(mut held) = held.lock()
        {
            held.remove(&id);
        }
    }
}

impl Lock {
    /// A duplicate of the locked descriptor that a child process inherits
    /// over `exec`. The lock belongs to the open file, so it stays held
    /// until the parent's guard and every copy are gone.
    ///
    /// # Errors
    /// Fails if the descriptor cannot be duplicated.
    pub fn inheritable(&self) -> Result<std::os::fd::OwnedFd> {
        rustix::io::dup(&self.file)
            .map_err(|err| Error::failure(format!("cannot duplicate lock {}: {err}", self.name)))
    }

    /// The name the lock was taken under.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// The command this process runs, for the lock files it takes (V-501).
static JOB: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Names the command of this process; the first call counts.
pub fn name_job(command: &str) {
    let _ = JOB.set(command.replace('\n', " "));
}

/// Writes `started=<epoch>`, the process and its command into a freshly
/// locked file (V-118, V-501).
fn stamp(mut file: &File) -> bool {
    use std::io::Write as _;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    file.set_len(0).is_ok()
        && file
            .write_all(
                format!(
                    "started={now}\npid={}\njob={}\n",
                    std::process::id(),
                    JOB.get().map_or("", String::as_str)
                )
                .as_bytes(),
            )
            .is_ok()
}

/// The lock held by the single run that may change the system.
#[derive(Debug)]
pub struct MaintenanceLock(Lock);

impl MaintenanceLock {
    /// The underlying lock.
    #[must_use]
    pub fn lock(&self) -> &Lock {
        &self.0
    }
}

/// The directory holding all lock files (`/run/axiom/locks`).
#[derive(Debug)]
pub struct Locks {
    dir: PathBuf,
    held_repositories: Arc<Mutex<BTreeSet<String>>>,
}

impl Locks {
    /// Creates the lock directory (mode 0700) if needed.
    ///
    /// # Errors
    /// Fails if the directory cannot be created.
    pub fn open(dir: PathBuf) -> Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(|err| Error::failure(format!("cannot create {}: {err}", dir.display())))?;
        Ok(Self {
            dir,
            held_repositories: Arc::default(),
        })
    }

    /// Takes the named lock, waiting at most `wait`. `None` means it is busy.
    ///
    /// # Errors
    /// Fails if the name is invalid or the lock file cannot be opened.
    pub fn acquire(&self, name: &str, mode: Mode, wait: Duration) -> Result<Option<Lock>> {
        check_name(name)?;
        let path = self.dir.join(format!("{name}.lock"));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)
            .map_err(|err| Error::failure(format!("cannot open {}: {err}", path.display())))?;
        let deadline = Instant::now() + wait;
        loop {
            let attempt = match mode {
                Mode::Shared => file.try_lock_shared(),
                Mode::Exclusive => file.try_lock(),
            };
            match attempt {
                Ok(()) => {
                    let stamped = mode == Mode::Exclusive && stamp(&file);
                    return Ok(Some(Lock {
                        file,
                        name: name.to_owned(),
                        stamped,
                        repository: None,
                    }));
                }
                Err(TryLockError::WouldBlock) => {
                    if Instant::now() >= deadline {
                        return Ok(None);
                    }
                    thread::sleep(Duration::from_millis(20));
                }
                Err(TryLockError::Error(err)) => {
                    return Err(Error::failure(format!(
                        "cannot lock {}: {err}",
                        path.display()
                    )));
                }
            }
        }
    }

    /// Takes the maintenance lock (exclusive, waits at most [`PROBE_WAIT`]).
    /// `None` means another maintenance run is active; the caller skips its
    /// run instead of queueing.
    ///
    /// # Errors
    /// Fails if the lock file cannot be opened.
    pub fn maintenance(&self) -> Result<Option<MaintenanceLock>> {
        Ok(self
            .acquire("maintenance", Mode::Exclusive, PROBE_WAIT)?
            .map(MaintenanceLock))
    }

    /// When the holder of the named exclusive lock started (epoch), if it
    /// wrote that down.
    #[must_use]
    pub fn started(&self, name: &str) -> Option<i64> {
        if check_name(name).is_err() {
            return None;
        }
        fs::read_to_string(self.dir.join(format!("{name}.lock")))
            .ok()?
            .lines()
            .find_map(|l| l.strip_prefix("started="))?
            .parse()
            .ok()
    }

    /// What the holder of the named exclusive lock noted under `key`.
    #[must_use]
    pub fn noted(&self, name: &str, key: &str) -> Option<String> {
        check_name(name).ok()?;
        let text = fs::read_to_string(self.dir.join(format!("{name}.lock"))).ok()?;
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    }

    /// Whether another process holds the named lock right now (a shared
    /// probe on a read-only descriptor, released at once). A lock file that
    /// does not exist or cannot be opened counts as "not held".
    #[must_use]
    pub fn is_held(&self, name: &str) -> bool {
        if check_name(name).is_err() {
            return false;
        }
        let Ok(file) = File::open(self.dir.join(format!("{name}.lock"))) else {
            return false;
        };
        matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock))
    }

    /// The directory where a need for a repository is announced; the
    /// offsite session watches it.
    #[must_use]
    pub fn demand_dir(&self) -> PathBuf {
        self.dir.join("repo-demand")
    }

    /// Announces the need for the repository and waits until the offsite
    /// session has let go of it (at most [`YIELD_WAIT`]).
    fn wait_for_session(&self, id: &str) -> Result<Option<Lock>> {
        let dir = self.demand_dir();
        let _ = fs::create_dir_all(&dir);
        let note = dir.join(format!("{}-{id}", std::process::id()));
        let _ = fs::write(&note, "");
        let deadline = Instant::now() + YIELD_WAIT;
        let lock = loop {
            let lock = self.acquire(&format!("repository-{id}"), Mode::Exclusive, Duration::ZERO);
            if !matches!(lock, Ok(None)) || Instant::now() >= deadline {
                break lock;
            }
            thread::sleep(Duration::from_millis(500));
        };
        let _ = fs::remove_file(&note);
        lock
    }

    /// Takes a Borg repository lock without waiting (`repository-<id>`).
    ///
    /// A process must take several repository locks in lexical order of
    /// their ids and never the same one twice; violations are bugs and
    /// reported as errors.
    ///
    /// # Errors
    /// Fails on an invalid id, a double lock or a wrong order.
    pub fn repository(&self, id: &str, mode: Mode) -> Result<Option<Lock>> {
        check_name(id)?;
        let mut held = self
            .held_repositories
            .lock()
            .map_err(|_| Error::failure("repository lock bookkeeping is poisoned"))?;
        if held.contains(id) {
            return Err(Error::failure(format!(
                "repository lock {id} is already held by this process"
            )));
        }
        if held
            .iter()
            .next_back()
            .is_some_and(|last| last.as_str() > id)
        {
            return Err(Error::failure(format!(
                "repository locks must be taken in lexical order ({id} after {})",
                held.iter().next_back().map_or("", String::as_str)
            )));
        }
        let mut lock = self.acquire(&format!("repository-{id}"), mode, Duration::ZERO)?;
        if lock.is_none() && mode == Mode::Exclusive && self.is_held("offsite-session") {
            // A running offsite session gives way: the demand is announced,
            // the session pauses and lets go (V-120).
            lock = self.wait_for_session(id)?;
        }
        Ok(lock.map(|mut lock| {
            held.insert(id.to_owned());
            lock.repository = Some((Arc::clone(&self.held_repositories), id.to_owned()));
            lock
        }))
    }
}

/// Valid lock and repository names: `^[a-z][a-z0-9-]{0,47}$`.
fn check_name(name: &str) -> Result<()> {
    let mut chars = name.chars();
    let valid = name.len() <= 48
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if valid {
        Ok(())
    } else {
        Err(Error::failure(format!("invalid lock name '{name}'")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    fn locks() -> (tempfile::TempDir, Locks) {
        let dir = tempfile::tempdir().unwrap();
        let locks = Locks::open(dir.path().join("locks")).unwrap();
        (dir, locks)
    }

    #[test]
    fn a_writer_announces_its_need_and_gets_the_repository_when_the_session_lets_go() {
        let (_dir, locks) = locks();
        let _session = locks
            .acquire("offsite-session", Mode::Exclusive, Duration::ZERO)
            .unwrap()
            .unwrap();
        let reader = locks.repository("aio-borg", Mode::Shared).unwrap().unwrap();
        let demands = locks.demand_dir();
        let other = Locks::open(locks.dir.clone()).unwrap();
        let waiting = thread::spawn(move || other.repository("aio-borg", Mode::Exclusive));
        // The session sees the announcement and lets go.
        let begin = Instant::now();
        while !std::fs::read_dir(&demands).is_ok_and(|mut d| d.next().is_some()) {
            assert!(begin.elapsed() < Duration::from_secs(10), "no announcement");
            thread::sleep(Duration::from_millis(50));
        }
        drop(reader);
        assert!(waiting.join().unwrap().unwrap().is_some());
        assert!(std::fs::read_dir(&demands).unwrap().next().is_none());
    }

    #[test]
    fn the_maintenance_lock_is_exclusive_and_skips_instead_of_queueing() {
        let (_dir, locks) = locks();
        let first = locks.maintenance().unwrap().expect("free");
        let started = Instant::now();
        assert!(
            locks.maintenance().unwrap().is_none(),
            "second run must skip"
        );
        assert!(started.elapsed() < Duration::from_secs(3));
        drop(first);
        assert!(locks.maintenance().unwrap().is_some(), "free after release");
    }

    #[test]
    fn shared_locks_coexist_but_block_exclusive_ones() {
        let (_dir, locks) = locks();
        let a = locks
            .acquire("monitor", Mode::Shared, Duration::ZERO)
            .unwrap();
        let b = locks
            .acquire("monitor", Mode::Shared, Duration::ZERO)
            .unwrap();
        assert!(a.is_some() && b.is_some());
        assert!(
            locks
                .acquire("monitor", Mode::Exclusive, Duration::ZERO)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn lockfiles_stay_after_release_with_private_mode() {
        let (dir, locks) = locks();
        drop(
            locks
                .acquire("tick", Mode::Exclusive, Duration::ZERO)
                .unwrap(),
        );
        let file = dir.path().join("locks/tick.lock");
        assert!(file.exists());
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
    }

    #[test]
    fn a_waiting_acquire_gets_the_lock_once_it_is_released() {
        let (_dir, locks) = locks();
        let held = locks
            .acquire("previews", Mode::Exclusive, Duration::ZERO)
            .unwrap()
            .unwrap();
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(200));
                drop(held);
            });
            let got = locks
                .acquire("previews", Mode::Exclusive, Duration::from_secs(5))
                .unwrap();
            assert!(got.is_some());
        });
    }

    #[test]
    fn repository_locks_must_be_taken_in_lexical_order() {
        let (_dir, locks) = locks();
        let _aio = locks
            .repository("aio-borg", Mode::Exclusive)
            .unwrap()
            .unwrap();
        let _manual = locks
            .repository("manual-borg", Mode::Exclusive)
            .unwrap()
            .unwrap();
        let err = locks.repository("aaa", Mode::Shared).unwrap_err();
        assert!(err.to_string().contains("lexical order"));
    }

    #[test]
    fn the_same_repository_cannot_be_locked_twice_by_one_process() {
        let (_dir, locks) = locks();
        let _first = locks
            .repository("manual-borg", Mode::Shared)
            .unwrap()
            .unwrap();
        let err = locks.repository("manual-borg", Mode::Shared).unwrap_err();
        assert!(err.to_string().contains("already held"));
    }

    #[test]
    fn dropping_a_repository_lock_allows_taking_it_again() {
        let (_dir, locks) = locks();
        drop(
            locks
                .repository("manual-borg", Mode::Exclusive)
                .unwrap()
                .unwrap(),
        );
        assert!(
            locks
                .repository("manual-borg", Mode::Exclusive)
                .unwrap()
                .is_some()
        );
        // and an earlier id is allowed again once the later one is gone
        let (_d2, l2) = self::locks();
        drop(l2.repository("manual-borg", Mode::Shared).unwrap().unwrap());
        assert!(l2.repository("aio-borg", Mode::Shared).unwrap().is_some());
    }

    #[test]
    fn a_busy_repository_is_reported_as_none_without_waiting() {
        let (_dir, locks) = locks();
        let other = Locks::open(locks.dir.clone()).unwrap();
        let _held = other
            .repository("aio-borg", Mode::Exclusive)
            .unwrap()
            .unwrap();
        let started = Instant::now();
        assert!(
            locks
                .repository("aio-borg", Mode::Shared)
                .unwrap()
                .is_none()
        );
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn invalid_names_are_rejected() {
        let (_dir, locks) = locks();
        for bad in ["", "Upper", "1abc", "a/b", "a_b", &"a".repeat(49)] {
            assert!(
                locks.acquire(bad, Mode::Shared, Duration::ZERO).is_err(),
                "{bad}"
            );
        }
    }
}
