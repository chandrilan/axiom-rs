//! Findings the operator muted in the cockpit (V-325): no reminder for one
//! until it is over or says something else, at most [`LONGEST`]. A number
//! that moves (percent, hours) says nothing else.

use super::state::{Evaluation, Store, state_file};
use crate::error::Result;
use crate::fsutil;
use crate::paths::Paths;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;

/// No finding stays quiet for longer.
pub const LONGEST: i64 = 7 * 86_400;
const FILE: &str = "monitor-muted.tsv";

/// The words of a detail, without what only counts.
#[must_use]
fn words(detail: &str) -> String {
    detail.chars().filter(|c| !c.is_ascii_digit()).collect()
}

/// Key → end of the silence and the words that were muted.
#[derive(Debug, Default)]
pub struct Muted(BTreeMap<String, (i64, String)>);

impl Muted {
    #[must_use]
    pub fn load(paths: &Paths) -> Self {
        let text = fs::read_to_string(state_file(paths, FILE)).unwrap_or_default();
        Self(
            text.lines()
                .filter_map(|line| {
                    let mut fields = line.splitn(3, '\t');
                    let key = fields.next()?.to_owned();
                    let until = fields.next()?.parse().ok()?;
                    Some((key, (until, fields.next()?.to_owned())))
                })
                .collect(),
        )
    }

    fn save(&self, paths: &Paths) -> Result<()> {
        let file = state_file(paths, FILE);
        if self.0.is_empty() {
            return match fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            };
        }
        let mut text = String::new();
        for (key, (until, said)) in &self.0 {
            let _ = writeln!(text, "{key}\t{until}\t{said}");
        }
        fsutil::write_atomic(&file, text.as_bytes(), 0o600)
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// Mutes the open finding `key`; `false` if there is none.
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn add(paths: &Paths, key: &str, now: i64) -> Result<bool> {
        let (store, _) = Store::load(&state_file(paths, "monitor-state.tsv"));
        let Some(entry) = store.entries().get(key).filter(|e| e.open()) else {
            return Ok(false);
        };
        let mut muted = Self::load(paths);
        muted
            .0
            .insert(key.to_owned(), (now + LONGEST, words(&entry.detail)));
        muted.save(paths)?;
        Ok(true)
    }

    /// Ends the silence for `key`.
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn remove(paths: &Paths, key: &str) -> Result<()> {
        let mut muted = Self::load(paths);
        muted.0.remove(key);
        muted.save(paths)
    }

    /// Drops what is over or changed, and takes the muted out of what a run
    /// is about to send. Recoveries are told as always.
    pub fn apply(paths: &Paths, store: &Store, evaluation: &mut Evaluation, now: i64) {
        let mut muted = Self::load(paths);
        if muted.0.is_empty() {
            return;
        }
        let before = muted.0.len();
        muted.0.retain(|key, (until, said)| {
            *until > now
                && store
                    .entries()
                    .get(key)
                    .is_some_and(|e| e.recovered == 0 && words(&e.detail) == *said)
        });
        if muted.0.len() != before {
            // Kept or not: a finding that is no longer muted is told again.
            let _ = muted.save(paths);
        }
        let told = |key: &String| !muted.0.contains_key(key);
        evaluation.new.retain(told);
        evaluation.remind.retain(told);
    }
}
