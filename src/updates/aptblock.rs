//! The apt block both roles use (V-089): refresh, simulation, installation
//! and cleanup. The server wraps it in the nightly pipeline (AIO, Docker,
//! containers); the storage-node runs it alone (`axiom updates run`).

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

/// What [`Apt::install_security`] did.
pub(super) enum Security {
    /// The plan has no security package.
    NoneInPlan,
    /// Installed; the changes of the subset.
    Installed(Vec<apt::Change>),
    /// The subset would remove packages or touch Docker: nothing installed.
    Held(Vec<String>),
    /// The installation failed.
    Failed(String),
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
        crate::exec::or_stop(self.runner.run(&command))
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

    /// V-197: the security packages of a plan that waits for the operator
    /// because of removals. They are simulated on their own; only a subset
    /// without removals and without Docker packages is installed
    /// (`--no-remove`).
    pub(super) fn install_security(&self, plan: &Plan) -> Security {
        let names = plan.security_names();
        if names.is_empty() {
            return Security::NoneInPlan;
        }
        let mut sim: Vec<&str> = vec!["-s", "install"];
        sim.extend(names.iter().map(String::as_str));
        let output = self.capture(Duration::from_mins(10), &sim, false);
        let subset = if output.status_number() == 0 {
            apt::parse_simulation(&output.combined()).ok()
        } else {
            None
        };
        let Some(subset) = subset.filter(|s| s.removals.is_empty() && s.docker.is_empty()) else {
            return Security::Held(names);
        };
        let mut args = vec![
            "-y",
            "--no-remove",
            "-o",
            "Dpkg::Options::=--force-confdef",
            "-o",
            "Dpkg::Options::=--force-confold",
            "install",
        ];
        args.extend(names.iter().map(String::as_str));
        let output = self.capture(Duration::from_hours(2), &args, true);
        match output.status_number() {
            0 => Security::Installed(subset.changes),
            status => Security::Failed(format!(
                "The installation of the security packages ({}) failed with exit status {status}.",
                names.join(", ")
            )),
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
