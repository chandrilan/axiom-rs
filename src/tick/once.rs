//! `schedule JOB once TIME` (V-420): one run at another time. The next
//! regular slot gives way to it; after both the job is on its schedule again.
//!
//! `format=1`, then one line `JOB|AT|SKIP`: the epoch of the run (empty when
//! done) and the slot that gives way (empty when passed). A file of its own:
//! an older AXIOM after a roll-back ignores it.

use crate::error::{Error, Result};
use crate::fsutil;
use crate::paths::Paths;
use crate::schedule::base_text;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

/// What is pending for one job.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pending {
    pub at: Option<i64>,
    pub skip: Option<String>,
}

/// The pending runs of all jobs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Once(BTreeMap<String, Pending>);

impl Once {
    #[must_use]
    pub fn file(paths: &Paths) -> PathBuf {
        paths.state_dir().join("schedule-once")
    }

    /// For who only looks: a file that cannot be read is empty.
    #[must_use]
    pub fn read(paths: &Paths) -> Self {
        Self::try_read(&Self::file(paths)).unwrap_or_default()
    }

    /// A missing or linked file is empty, lines that do not fit are skipped.
    ///
    /// # Errors
    /// V-563: a file that is there and cannot be read. Writing over it would
    /// drop the pending runs of the other jobs.
    pub fn try_read(file: &Path) -> Result<Self> {
        let failed =
            |err: std::io::Error| Error::failure(format!("cannot read {}: {err}", file.display()));
        match fs::symlink_metadata(file) {
            Ok(meta) if meta.file_type().is_file() => {}
            Ok(_) => return Ok(Self::default()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => return Err(failed(err)),
        }
        let bytes = fs::read(file).map_err(failed)?;
        let mut once = Self::default();
        for line in String::from_utf8_lossy(&bytes).lines() {
            let mut fields = line.split('|');
            let job = fields.next().unwrap_or("");
            let pending = Pending {
                at: fields.next().and_then(|at| at.parse().ok()),
                skip: fields.next().filter(|s| !s.is_empty()).map(str::to_owned),
            };
            if crate::scripts::valid_name(job) {
                once.set(job, pending);
            }
        }
        Ok(once)
    }

    #[must_use]
    pub fn job(&self, name: &str) -> Pending {
        self.0.get(name).cloned().unwrap_or_default()
    }

    /// Replaces the job's entry; an empty one is removed. `true` if that
    /// changed something.
    pub fn set(&mut self, name: &str, pending: Pending) -> bool {
        if pending == self.job(name) {
            return false;
        }
        if pending == Pending::default() {
            self.0.remove(name);
        } else {
            self.0.insert(name.to_owned(), pending);
        }
        true
    }

    /// A regular slot of the job has come: does it give way? A slot after the
    /// one that was to give way ends the matter as well.
    pub fn takes(&mut self, name: &str, slot: &str) -> bool {
        let mut pending = self.job(name);
        let Some(skip) = pending.skip.as_deref() else {
            return false;
        };
        if base_text(slot) < base_text(skip) {
            return false;
        }
        let gives_way = base_text(slot) == base_text(skip);
        pending.skip = None;
        self.set(name, pending);
        gives_way
    }

    /// # Errors
    /// Fails if the file cannot be written.
    pub fn write(&self, paths: &Paths) -> Result<()> {
        let mut text = String::from("format=1\n");
        for (job, p) in &self.0 {
            let at = p.at.map_or(String::new(), |n| n.to_string());
            let _ = writeln!(text, "{job}|{at}|{}", p.skip.as_deref().unwrap_or(""));
        }
        fsutil::write_atomic(&Self::file(paths), text.as_bytes(), 0o600)
    }
}
