//! The monitor: read-only checks of the whole server, with a small state
//! machine that turns check results into alerts.
//!
//! A check yields a [`CheckResult`] per key (`<domain>:<thing>`). The state
//! (`monitor-state.tsv`) counts consecutive failures; a problem is reported
//! once it reached its threshold, reminded after a while and announced as
//! recovered when it ends. None of the checks changes the system.

pub mod alive;
pub mod awaited;
pub mod badconfig;
pub(crate) mod causes;
pub mod checks;
pub mod digest;
pub mod expect;
mod layout;
mod list;
pub mod muted;
mod run;
mod settings;
pub(crate) mod state;
pub mod stopped;
mod undelivered;

pub use list::{HttpEntry, MonitorList, UpstreamWatch};
pub use run::{AioState, DryRun, Outcome, Prepared, Quiet, dry_run, prepare, quiet_reason, run};
pub use settings::{OutOfRange, Settings};
pub use state::{
    Entry, Evaluation, Reporter, Store, hold, hold_for_switch, on_hold, open_summary, record_alive,
    release, release_switch, status,
};

/// Result of one check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckResult {
    /// `<domain>:<thing>`, whitespace replaced by `_`.
    pub key: String,
    /// True if the check found nothing wrong.
    pub ok: bool,
    /// What is wrong (single line, at most 300 characters); empty if ok.
    pub detail: String,
    /// Consecutive failures needed before an alert; `None` = the setting.
    pub threshold: Option<u32>,
    /// The failure is "this has never happened yet" (no backup recorded, no
    /// check result): normal on a fresh installation until the first run
    /// (V-101).
    pub never_ran: bool,
    /// Whoever failed has sent the alert already (V-228): the problem is
    /// tracked and shown, but the monitor sends nothing.
    pub told: bool,
    /// Seconds the failure may last before it is an alert (V-233); until
    /// then it is only shown.
    pub quiet_for: i64,
}

impl CheckResult {
    /// A passing result.
    #[must_use]
    pub fn ok(key: &str) -> Self {
        Self::new(key, true, "", None)
    }

    /// A failing result with the default threshold.
    #[must_use]
    pub fn fail(key: &str, detail: &str) -> Self {
        Self::new(key, false, detail, None)
    }

    /// A failing result that alerts after `runs` consecutive failures.
    #[must_use]
    pub fn fail_after(key: &str, detail: &str, runs: u32) -> Self {
        Self::new(key, false, detail, Some(runs))
    }

    /// A failing result that alerts at once.
    #[must_use]
    pub fn fail_now(key: &str, detail: &str) -> Self {
        Self::new(key, false, detail, Some(1))
    }

    /// A failure that only says "has not run yet"; the first days after the
    /// installation it counts as passing ([`checks::apply_fresh_grace`]).
    #[must_use]
    pub fn not_yet(key: &str, detail: &str) -> Self {
        Self {
            never_ran: true,
            ..Self::new(key, false, detail, Some(1))
        }
    }

    /// Marks a failure as already reported elsewhere if `told` (V-228).
    #[must_use]
    pub fn told_if(self, told: bool) -> Self {
        Self { told, ..self }
    }

    /// Says nothing for the first `seconds` of the failure (V-233).
    #[must_use]
    pub fn quiet_for(self, seconds: i64) -> Self {
        Self {
            quiet_for: seconds,
            ..self
        }
    }

    fn new(key: &str, ok: bool, detail: &str, threshold: Option<u32>) -> Self {
        let key: String = key
            .chars()
            .map(|c| if c.is_whitespace() { '_' } else { c })
            .collect();
        let detail: String = detail
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(300)
            .collect();
        Self {
            key,
            ok,
            detail,
            threshold,
            never_ran: false,
            told: false,
            quiet_for: 0,
        }
    }
}

#[cfg(test)]
mod tests;
