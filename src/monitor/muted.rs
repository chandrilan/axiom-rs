//! Findings the operator muted or dismissed (V-325, V-526). A muted one stays
//! listed without reminders, at most [`LONGEST`]; a dismissed one leaves the
//! list until it is over. Both are told again as soon as something new is
//! said: of a kernel message or a failed job every digit counts (V-512), else
//! a number that moves (percent, hours) says nothing new.

use super::state::{Evaluation, Store, state_file};
use crate::error::{Error, Result};
use crate::fsutil;
use crate::paths::Paths;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;

/// No finding stays quiet for longer.
pub const LONGEST: i64 = 7 * 86_400;
const FILE: &str = "monitor-muted.tsv";

/// The end of the silence of a dismissed finding: only news end it.
const DISMISSED: i64 = i64::MAX;

/// What a detail says: without what only counts, unless the count or the time
/// is the news.
#[must_use]
fn words(key: &str, detail: &str) -> String {
    if key.starts_with("health:kernel:") || key.starts_with("job:") {
        return detail.to_owned();
    }
    detail.chars().filter(|c| !c.is_ascii_digit()).collect()
}

/// `axiom monitor mute|unmute|dismiss KEY` (V-513).
///
/// # Errors
/// There is no such open finding, or the file cannot be written.
pub fn command(paths: &Paths, verb: &str, key: &str, now: i64) -> Result<String> {
    let done = match verb {
        "mute" => Muted::add(paths, key, now)?,
        "dismiss" => Muted::dismiss(paths, key)?,
        _ => {
            Muted::remove(paths, key)?;
            return Ok(format!("Reminders about {key} come again."));
        }
    };
    if !done {
        return Err(Error::failure(format!(
            "{key} is not an open finding; 'axiom monitor status' lists them."
        )));
    }
    Ok(match verb {
        "mute" => {
            format!("No more reminders about {key} until it says something new, at most 7 days.")
        }
        _ => format!("{key} is off the list until it says something new."),
    })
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

    #[must_use]
    pub fn dismissed(&self, key: &str) -> bool {
        self.0
            .get(key)
            .is_some_and(|(until, _)| *until == DISMISSED)
    }

    /// Mutes the open finding `key`; `false` if there is none.
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn add(paths: &Paths, key: &str, now: i64) -> Result<bool> {
        Self::quieten(paths, key, now + LONGEST)
    }

    /// Takes the open finding `key` off the list; `false` if there is none.
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn dismiss(paths: &Paths, key: &str) -> Result<bool> {
        Self::quieten(paths, key, DISMISSED)
    }

    fn quieten(paths: &Paths, key: &str, until: i64) -> Result<bool> {
        let (store, _) = Store::load(&state_file(paths, "monitor-state.tsv"));
        let Some(entry) = store.entries().get(key).filter(|e| e.open()) else {
            return Ok(false);
        };
        let mut muted = Self::load(paths);
        muted
            .0
            .insert(key.to_owned(), (until, words(key, &entry.detail)));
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
    /// is about to send. What says something new is sent as new. Recoveries
    /// are told as always; a dismissed finding is closed without a word, and
    /// told again should it come back.
    pub fn apply(paths: &Paths, store: &mut Store, evaluation: &mut Evaluation, now: i64) {
        let mut muted = Self::load(paths);
        if muted.0.is_empty() {
            return;
        }
        for key in evaluation
            .recovered
            .extract_if(.., |key| muted.dismissed(key))
        {
            store.close(&key, now);
        }
        let before = muted.0.len();
        let mut news = Vec::new();
        muted.0.retain(|key, (until, said)| {
            let Some(entry) = store.entries().get(key).filter(|e| e.recovered == 0) else {
                return false;
            };
            let changed = words(key, &entry.detail) != *said;
            if changed && entry.open() {
                news.push(key.clone());
            }
            *until > now && !changed
        });
        if muted.0.len() != before {
            // Kept or not: a finding that is no longer muted is told again.
            let _ = muted.save(paths);
        }
        let told = |key: &String| !muted.0.contains_key(key);
        evaluation.new.retain(told);
        evaluation.remind.retain(told);
        for key in news {
            if !evaluation.new.contains(&key) {
                evaluation.remind.retain(|k| *k != key);
                evaluation.new.push(key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::CheckResult;
    use crate::testing::Bench;

    /// One monitor run over these two findings, `at` seconds in.
    fn run(b: &Bench, at: i64, kernel: &str, disk: &str) -> Evaluation {
        let results = [("health:kernel:io-error", kernel), ("disk:/", disk)]
            .map(|(key, detail)| CheckResult::fail_now(key, detail));
        round(b, at, &results)
    }

    fn round(b: &Bench, at: i64, results: &[CheckResult]) -> Evaluation {
        let paths = &b.paths;
        let file = state_file(paths, "monitor-state.tsv");
        let (mut store, _) = Store::load(&file);
        let settings = crate::monitor::Settings::default();
        let mut found = store.evaluate(results, &settings, at, &str::to_owned);
        Muted::apply(paths, &mut store, &mut found, at);
        crate::monitor::state::Reporter {
            paths,
            notify: &b.notify,
            logger: &b.logger,
            hostname: "srv",
            zone: &jiff::tz::TimeZone::UTC,
            now: at,
        }
        .report(&mut store, &found);
        store.save(&file).unwrap();
        found
    }

    #[test]
    fn muted_and_dismissed_findings_are_told_again_only_with_news() {
        // Server 2026-12-28: a muted count of io-errors hid new ones (V-512).
        let b = Bench::new();
        std::fs::create_dir_all(b.paths.state_dir()).unwrap();
        let old = "critical: 75 kernel message(s) of the kind io-error since 2026-12-27 11:40";
        assert_eq!(run(&b, 100, old, "92 % used").new.len(), 2);
        assert!(Muted::add(&b.paths, "health:kernel:io-error", 100).unwrap());
        assert!(Muted::dismiss(&b.paths, "disk:/").unwrap());
        assert!(!Muted::dismiss(&b.paths, "disk:/none").unwrap());
        let quiet = run(&b, 200_000, old, "93 % used");
        assert_eq!(quiet, Evaluation::default());
        assert!(Muted::load(&b.paths).dismissed("disk:/"));
        let more = "critical: 76 kernel message(s) of the kind io-error since 2026-12-27 11:40";
        let news = run(&b, 200_600, more, "93 % used, growing fast");
        assert_eq!(news.new, ["disk:/", "health:kernel:io-error"]);
        assert_eq!(Muted::load(&b.paths).keys().count(), 0);
    }

    #[test]
    fn a_dismissed_finding_that_is_over_is_closed_and_told_when_it_comes_back() {
        // Server 2027-01-01: "run missed" stayed open 15 h after a good
        // night, and the next time it would have been silent.
        let b = Bench::new();
        std::fs::create_dir_all(b.paths.state_dir()).unwrap();
        let kernel = "critical: 75 kernel message(s)";
        run(&b, 100, kernel, "92 % used");
        assert!(Muted::dismiss(&b.paths, "disk:/").unwrap());
        let before = b.notify.sent().len();
        let over = round(&b, 700, &[CheckResult::ok("disk:/")]);
        assert_eq!(over, Evaluation::default());
        assert_eq!(b.notify.sent().len(), before);
        let (store, _) = Store::load(&state_file(&b.paths, "monitor-state.tsv"));
        assert!(!store.entries()["disk:/"].open());
        assert!(!Muted::load(&b.paths).dismissed("disk:/"));
        let again = round(&b, 200_000, &[CheckResult::fail_now("disk:/", "99 % used")]);
        assert_eq!(again.new, ["disk:/"]);
    }
}
