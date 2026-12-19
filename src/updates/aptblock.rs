//! The apt block both roles use (V-089): refresh, simulation, installation
//! and cleanup. The server wraps it in the nightly pipeline (AIO, Docker,
//! containers); the storage-node runs it alone (`axiom apt run`).

use super::apt::{self, Plan};
use crate::exec::{Command, NETWORK_PAUSES, Output, Runner, retry_network};
use regex::Regex;
use std::time::Duration;

/// The outcome of the index refresh and the simulation.
pub(super) struct Planned {
    pub refresh_valid: bool,
    /// The reason text of the refresh (also used when the simulation fails).
    pub refresh_reason: String,
    pub plan: Result<Plan, String>,
}

/// The calls of `apt-get`; their output may hold repository URLs or
/// credentials and is never logged.
pub(super) struct Apt<'a> {
    pub runner: &'a dyn Runner,
    /// Pauses between the attempts of the index refresh (V-115).
    pub sleep: &'a dyn Fn(Duration),
}

impl Apt<'_> {
    fn capture(&self, limit: Duration, args: &[&str], noninteractive: bool) -> Output {
        let mut command = Command::new("apt-get", args, limit);
        if noninteractive {
            command = command
                .env("DEBIAN_FRONTEND", "noninteractive")
                .env("NEEDRESTART_MODE", "l");
        }
        self.runner
            .run(&command)
            .unwrap_or_else(|error| Output::exited(127, "", error.message()))
    }

    /// Refreshes the indexes, then simulates. A failed refresh invalidates
    /// the plan and is never taken for an empty update set.
    pub(super) fn refresh_and_plan(&self) -> Planned {
        // A dropped connection to a mirror is the common failure here; a
        // refused or broken source is not retried (V-115).
        let refresh = retry_network(
            &NETWORK_PAUSES,
            self.sleep,
            |_, _| {},
            || self.capture(Duration::from_mins(30), &["update"], false),
        );
        let status = refresh.status_number();
        let failed_text = Regex::new(r"(?im)^(Err:|E:)|Failed to fetch|Some index files failed")
            .expect("static pattern")
            .is_match(&refresh.combined());
        let reason = if status != 0 {
            Some(format!("apt-get update failed with exit status {status}."))
        } else if failed_text {
            Some("apt-get update reported failed or incomplete repository indexes.".to_owned())
        } else {
            None
        };
        if let Some(reason) = reason {
            return Planned {
                refresh_valid: false,
                refresh_reason: reason,
                plan: Err(
                    "No plan is valid because apt-get update failed or was incomplete.".to_owned(),
                ),
            };
        }
        Planned {
            refresh_valid: true,
            refresh_reason: "apt package indexes were refreshed successfully during this run."
                .to_owned(),
            plan: self.simulate(),
        }
    }

    fn simulate(&self) -> Result<Plan, String> {
        let output = self.capture(Duration::from_mins(10), &["-s", "dist-upgrade"], false);
        let status = output.status_number();
        if status != 0 {
            return Err(format!(
                "apt-get simulation failed with exit status {status}."
            ));
        }
        apt::parse_simulation(&output.combined())
    }

    /// Installs the whole plan: `dist-upgrade`, without removals unless the
    /// policy allowed the replacements of the plan.
    pub(super) fn apply(&self, allow_removals: bool) -> Result<(), String> {
        let mut args = vec!["-y"];
        if !allow_removals {
            args.push("--no-remove");
        }
        args.extend([
            "-o",
            "Dpkg::Options::=--force-confdef",
            "-o",
            "Dpkg::Options::=--force-confold",
            "dist-upgrade",
        ]);
        let output = self.capture(Duration::from_hours(2), &args, true);
        let status = output.status_number();
        if status == 0 {
            Ok(())
        } else {
            Err(format!(
                "The apt dist-upgrade{} failed with exit status {status}.",
                if allow_removals { "" } else { " (--no-remove)" }
            ))
        }
    }

    /// `autoremove` and `clean`: the outputs, in this order.
    pub(super) fn cleanup(&self) -> [Output; 2] {
        [
            self.capture(Duration::from_hours(1), &["-y", "autoremove"], true),
            self.capture(Duration::from_mins(10), &["clean"], false),
        ]
    }
}
