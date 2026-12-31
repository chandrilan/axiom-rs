//! Health of the server: SMART, RAID, kernel log and the owners of the
//! Nextcloud data in ONE state model.
//!
//! Severity `notice < warning < critical`; a finding has a key
//! `<domain>:<thing>`. Only a new or escalated finding of severity warning
//! or critical is reported by the monitor (V-133); a notice only goes to the
//! archive. Every check is best effort: a failing check means "not checkable", never
//! "healthy", and never fails the night.

mod compress;
mod kernel;
mod nextcloud;
mod smart;
pub(crate) use smart::model_from_by_id;
mod state;

#[cfg(test)]
mod tests;

pub use state::Finding;

use crate::exec::Runner;
use crate::fsutil;
use crate::history::History;
use crate::log::Logger;
use crate::paths::Paths;
use jiff::tz::TimeZone;
use serde_json::Value;
use state::{Entry, FindingStore};
use std::collections::BTreeSet;
use std::io::Write;

/// How bad a finding is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Notice,
    Warning,
    Critical,
}

impl Severity {
    /// The name used in the state file and in messages.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Notice => "notice",
            Self::Warning => "warning",
            Self::Critical => "critical",
        }
    }

    fn rank(self) -> u8 {
        match self {
            Self::Notice => 1,
            Self::Warning => 2,
            Self::Critical => 3,
        }
    }
}

/// Rank of a severity name from the state file; unknown names count as 0.
fn rank_of(name: &str) -> u8 {
    match name {
        "notice" => 1,
        "warning" => 2,
        "critical" => 3,
        _ => 0,
    }
}

/// Everything a health run needs from the outside world.
pub struct Env<'a> {
    pub paths: &'a Paths,
    pub runner: &'a dyn Runner,
    pub logger: &'a Logger,
    /// The archive; `None` if it could not be opened (best effort).
    pub history: Option<&'a History>,
    /// Seconds since the epoch.
    pub now: i64,
    /// Zone for dates in messages (local time in production).
    pub zone: TimeZone,
}

/// The state of one run: findings, which were seen, which domains ran.
pub(crate) struct Run<'a> {
    env: &'a Env<'a>,
    store: FindingStore,
    seen: BTreeSet<String>,
    domains_ran: BTreeSet<String>,
    alerts: u32,
    /// `axiom health accept`: today's SMART counters become the baseline.
    accepting: bool,
}

impl<'a> Run<'a> {
    fn new(env: &'a Env<'a>, accepting: bool) -> Self {
        Self {
            env,
            store: FindingStore::load(&env.paths.health_state()),
            seen: BTreeSet::new(),
            domains_ran: BTreeSet::new(),
            alerts: 0,
            accepting,
        }
    }

    fn event(&self, kind: &str, fields: &[(&str, Value)]) {
        if let Some(history) = self.env.history {
            history.record(self.env.logger, self.env.now, kind, None, fields);
        }
    }

    fn domain_ran(&mut self, domain: &str) {
        self.domains_ran.insert(domain.to_owned());
    }

    /// One finding of this run: deduplication, escalation, archive, alert.
    pub(crate) fn report(&mut self, key: &str, severity: Severity, detail: &str) {
        if stopping() {
            return;
        }
        let now = self.env.now;
        self.seen.insert(key.to_owned());
        let detail: String = detail
            .chars()
            .map(|c| if c == '\t' || c == '\n' { ' ' } else { c })
            .take(300)
            .collect();
        let rank = severity.rank();
        let mut severity_name = severity.as_str().to_owned();
        let existing = self.store.get(key).cloned();
        let (first, count, event) = match &existing {
            Some(old) => {
                let old_rank = rank_of(&old.severity);
                if old_rank > rank {
                    // A finding keeps its worst severity until it is over.
                    old.severity.clone_into(&mut severity_name);
                }
                (old.first, old.count + 1, (rank > old_rank).then_some("esc"))
            }
            None => (now, 1, Some("new")),
        };
        self.store.insert(
            key,
            Entry {
                severity: severity_name.clone(),
                first,
                last: now,
                count,
                detail: detail.clone(),
            },
        );
        let Some(event) = event else { return };
        self.event(
            "hlth",
            &[
                ("f", Value::from(key)),
                ("s", Value::from(severity_name.as_str())),
                ("st", Value::from(event)),
            ],
        );
        // The message is the monitor's (V-133): it reads the open findings
        // (`health:<key>`) and gives them threshold, reminder and recovery
        // like every other check.
        if rank >= 2 {
            self.alerts += 1;
        }
    }

    /// Findings of a domain that ran but did not report again are over.
    fn close_findings(&mut self) {
        let keys: Vec<String> = self.store.keys().cloned().collect();
        for key in keys {
            let domain = domain_of(&key);
            if self.domains_ran.contains(&domain) && !self.seen.contains(&key) {
                self.event(
                    "hlth",
                    &[
                        ("f", Value::from(key.as_str())),
                        ("s", Value::from("ok")),
                        ("st", Value::from("clear")),
                    ],
                );
                self.store.remove(&key);
            }
        }
    }

    fn finish(self) -> u32 {
        // A run that is being stopped knows nothing about the server.
        if stopping() {
            return self.alerts;
        }
        self.store.save(&self.env.paths.health_state());
        self.alerts
    }
}

/// Whether a stop request is pending: programs are refused then, and what
/// could not be asked is no finding (V-715).
fn stopping() -> bool {
    crate::signals::pending().is_some() && !crate::signals::cleaning_up()
}

/// The domain a key belongs to; SMART findings belong to one disk.
fn domain_of(key: &str) -> String {
    let (domain, rest) = key.split_once(':').unwrap_or((key, ""));
    if domain == "smart" {
        let disk = rest.split(':').next().unwrap_or("");
        format!("smart:{disk}")
    } else {
        domain.to_owned()
    }
}

/// All checks in one run. Returns the number of alerts sent; never fails.
#[must_use]
pub fn run(env: &Env) -> u32 {
    let mut run = Run::new(env, false);
    smart::run(&mut run);
    kernel::run(&mut run);
    nextcloud::run(&mut run);
    compress::run(&mut run);
    run.close_findings();
    run.finish()
}

/// `axiom health accept`: today's SMART counters are the accepted values.
///
/// # Errors
/// Fails if the output cannot be written.
pub fn accept(env: &Env, out: &mut dyn Write) -> std::io::Result<()> {
    let _ = std::fs::remove_file(env.paths.smart_baseline());
    let mut run = Run::new(env, true);
    smart::run(&mut run);
    run.close_findings();
    run.finish();
    writeln!(
        out,
        "The SMART counters of today are the accepted values now."
    )
}

/// The open findings as (severity, key, detail).
#[must_use]
pub fn open_findings(paths: &Paths) -> Vec<(String, String, String)> {
    state::read_findings(&paths.health_state())
        .into_iter()
        .map(|f| (f.severity, f.key, f.detail))
        .collect()
}

/// The log lines behind findings, by the key of the finding (V-545).
#[must_use]
pub fn finding_lines(paths: &Paths) -> std::collections::BTreeMap<String, Vec<String>> {
    std::fs::read(paths.state_dir().join(kernel::LINES_FILE))
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default()
}

/// `axiom health [status]`: the open findings (read only).
///
/// # Errors
/// Fails if the output cannot be written.
pub fn show(paths: &Paths, zone: &TimeZone, out: &mut dyn Write) -> std::io::Result<()> {
    let findings = state::read_findings(&paths.health_state());
    for finding in &findings {
        let since = finding.first.parse::<i64>().map_or_else(
            |_| finding.first.clone(),
            |epoch| crate::timefmt::format_epoch(epoch, zone, "%F"),
        );
        writeln!(
            out,
            "{:<9} {} (since {since}, seen {} times)\n          {}",
            finding.severity, finding.key, finding.count, finding.detail
        )?;
    }
    if findings.is_empty() {
        writeln!(
            out,
            "No open finding. (Checks run once a night; \"axiom health run\" runs them now.)"
        )?;
    }
    Ok(())
}

/// Writes `text` to `path` atomically with mode 0600; failures are ignored
/// (the callers are best effort).
pub(crate) fn write_private(path: &std::path::Path, text: &str) {
    let _ = fsutil::write_atomic(path, text.as_bytes(), 0o600);
}
