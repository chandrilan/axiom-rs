//! `schedule-state`: what the tick remembers about each job.
//!
//! `format=1`, then one line `JOB|SLOT|START|RESULT|PAUSED_UNTIL|PAUSED_SINCE|REASON` per job
//! (a pipe, not a tab, so an empty field cannot shift the next one).

use super::conf::SPECS;
use crate::error::Result;
use crate::fsutil;
use crate::paths::Paths;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

/// What is remembered about one job.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JobState {
    /// The last processed slot, `YYYY-MM-DDTHH:MM`.
    pub slot: Option<String>,
    /// Epoch of the last start.
    pub start: Option<i64>,
    /// What happened at the last slot (`started`, `missed`, …).
    pub result: String,
    /// Epoch until which the job is paused.
    pub paused: Option<i64>,
    /// Epoch at which the pause began (V-105).
    pub pause_since: Option<i64>,
    /// Why (free text, never contains `|` or a line break).
    pub pause_reason: String,
}

/// A pause without an end: it lasts until `schedule resume` (12 digits, as
/// the state file reads no more).
pub const PAUSE_FOREVER: i64 = 999_999_999_999;

impl JobState {
    fn is_empty(&self) -> bool {
        self.slot.is_none() && self.start.is_none() && self.paused.is_none()
    }
}

/// The state of all jobs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State(BTreeMap<String, JobState>);

fn is_slot_text(text: &str) -> bool {
    // `...#2` marks the second pass of a repeated hour.
    let text = crate::schedule::base_text(text);
    let b = text.as_bytes();
    b.len() == 16
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b'T',
            13 => *c == b':',
            _ => c.is_ascii_digit(),
        })
}

fn epoch(text: &str) -> Option<i64> {
    (!text.is_empty() && text.len() <= 12 && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

impl State {
    /// The state file of a normal run.
    #[must_use]
    pub fn file(paths: &Paths) -> PathBuf {
        paths.state_dir().join("schedule-state")
    }

    /// The state file of a dry run.
    #[must_use]
    pub fn dry_run_file(paths: &Paths) -> PathBuf {
        paths.state_dir().join("schedule-state.dry-run")
    }

    /// Reads a state file; a missing, linked or unreadable file is empty,
    /// lines that do not fit are skipped.
    #[must_use]
    pub fn read(file: &Path) -> Self {
        let mut state = Self::default();
        let regular = fs::symlink_metadata(file).is_ok_and(|m| m.file_type().is_file());
        let Some(text) = regular.then(|| fs::read_to_string(file).ok()).flatten() else {
            return state;
        };
        for line in text.lines() {
            let mut fields = line.splitn(7, '|');
            let job = fields.next().unwrap_or("");
            let slot = fields.next().unwrap_or("");
            if !crate::scripts::valid_name(job) || !(slot.is_empty() || is_slot_text(slot)) {
                continue;
            }
            let entry = state.0.entry(job.to_owned()).or_default();
            if !slot.is_empty() {
                entry.slot = Some(slot.to_owned());
            }
            entry.start = epoch(fields.next().unwrap_or(""));
            fields.next().unwrap_or("").clone_into(&mut entry.result);
            entry.paused = epoch(fields.next().unwrap_or(""));
            entry.pause_since = epoch(fields.next().unwrap_or(""));
            fields
                .next()
                .unwrap_or("")
                .clone_into(&mut entry.pause_reason);
        }
        state
    }

    /// Where a state the disk did not take is held, in memory (V-555).
    fn unsaved(paths: &Paths) -> PathBuf {
        paths.run_dir().join("schedule-state.unsaved")
    }

    /// Whether the disk lags behind what the tick has done.
    #[must_use]
    pub fn is_unsaved(paths: &Paths) -> bool {
        fs::symlink_metadata(Self::unsaved(paths)).is_ok_and(|m| m.file_type().is_file())
    }

    /// The state in force: the held one if the disk did not take it, else
    /// the file.
    #[must_use]
    pub fn load(paths: &Paths) -> Self {
        if Self::is_unsaved(paths) {
            Self::read(&Self::unsaved(paths))
        } else {
            Self::read(&Self::file(paths))
        }
    }

    /// Writes the file; a held state is obsolete then.
    ///
    /// # Errors
    /// Fails if the file cannot be written.
    pub fn save(&self, paths: &Paths) -> Result<()> {
        self.write(&Self::file(paths))?;
        let _ = fs::remove_file(Self::unsaved(paths));
        Ok(())
    }

    /// [`Self::save`] for the tick: what the disk does not take is held in
    /// the run directory, so that no job starts a second time for its slot.
    ///
    /// # Errors
    /// Fails if the file cannot be written.
    pub fn save_or_hold(&self, paths: &Paths) -> Result<()> {
        self.save(paths).inspect_err(|_| {
            let _ = self.write(&Self::unsaved(paths));
        })
    }

    /// The job's entry (empty if there is none).
    #[must_use]
    pub fn job(&self, name: &str) -> JobState {
        self.0.get(name).cloned().unwrap_or_default()
    }

    /// Replaces the job's entry.
    pub fn set(&mut self, name: &str, job: JobState) {
        self.0.insert(name.to_owned(), job);
    }

    /// Writes the file atomically with mode 0600.
    ///
    /// # Errors
    /// Fails if the file cannot be written.
    pub fn write(&self, file: &Path) -> Result<()> {
        let mut text = String::from("format=1\n");
        // The built-in jobs in the order of the tick, then the own jobs.
        let own = self
            .0
            .keys()
            .map(String::as_str)
            .filter(|name| super::conf::spec(name).is_none());
        for name in SPECS.iter().map(|s| s.name).chain(own) {
            let Some(job) = self.0.get(name).filter(|j| !j.is_empty()) else {
                continue;
            };
            let _ = writeln!(
                text,
                "{}|{}|{}|{}|{}|{}|{}",
                name,
                job.slot.as_deref().unwrap_or(""),
                job.start.map_or(String::new(), |n| n.to_string()),
                job.result,
                job.paused.map_or(String::new(), |n| n.to_string()),
                job.pause_since.map_or(String::new(), |n| n.to_string()),
                job.pause_reason,
            );
        }
        fsutil::write_atomic(file, text.as_bytes(), 0o600)
    }
}
