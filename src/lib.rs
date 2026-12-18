//! AXIOM 2 library: all behaviour lives here, the binary is a thin CLI.
//!
//! Phase B (foundation, see `docs/plan.md`); nothing in here is productive yet.

// Newer clippy versions want `assert_eq!` for an emptiness check in tests; the
// plain form reads better and the lint does not exist in the pinned toolchain.
#![cfg_attr(test, allow(unknown_lints, clippy::assert_is_empty))]

pub mod aio;
pub mod apps;
pub mod backup;
pub mod banner;
pub mod borgcheck;
pub mod cli;
pub mod config;
pub mod defer;
pub mod diagnose;
pub mod dockerps;
pub mod dryrun;
pub mod dyndns;
pub mod egg;
pub mod error;
pub mod exec;
pub mod failedunits;
pub mod fsutil;
pub mod github_mirror;
pub mod health;
pub mod history;
pub mod job;
pub mod jobresult;
pub mod lists;
pub mod lock;
pub mod log;
pub mod logrotate;
pub mod migrate;
pub mod monitor;
pub mod nightly;
pub mod notify;
pub mod offsite;
pub mod paths;
pub mod pi;
pub mod plain;
pub mod previews;
pub mod reboot;
pub mod record;
pub mod recovery;
pub mod redact;
pub mod registry;
pub mod restore;
pub mod roles;
pub mod schedule;
pub mod selfupdate;
pub mod services;
pub mod setup;
pub mod signals;
pub mod signups;
pub mod smartctl;
pub mod state;
pub mod stateformat;
pub mod stateview;
pub mod storage;
pub mod tick;
pub mod timefmt;
pub mod timeshift;
pub mod tools;
pub mod ui;
pub mod units;
pub mod updates;
pub mod upgrade_notes;
pub mod versions;

#[cfg(test)]
mod testing;

/// Returns the crate version, shown by `axiom --version`.
#[must_use]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::version;

    #[test]
    fn version_is_semver_shaped() {
        let parts: Vec<&str> = version().split('.').collect();
        assert_eq!(parts.len(), 3);
        assert!(parts.iter().all(|p| p.parse::<u32>().is_ok()));
    }
}
