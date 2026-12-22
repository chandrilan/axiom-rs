//! `axiom apt run` (V-089): the apt block on its own, for a machine that
//! has no AIO and no containers (the storage-node). The same plan, the same
//! policy and the same messages as the server's run; never a restart.

use super::apt::{self, Mode};
use super::aptblock::{Apt, Security};
use crate::error::{Error, Result};
use crate::job::Env;
use crate::lock::MaintenanceLock;
use crate::notify::{Level, Why};
use std::io::Write;

/// Plans, decides and (without `dry`) installs.
///
/// # Errors
/// The refresh, the simulation or the installation failed; an alert went out.
#[allow(clippy::too_many_lines)]
pub fn run(
    env: &Env<'_>,
    _proof: &MaintenanceLock,
    dry: bool,
    sleep: &dyn Fn(std::time::Duration),
    out: &mut dyn Write,
) -> Result<()> {
    let block = Apt {
        runner: env.runner,
        sleep,
    };
    let planned = block.refresh_and_plan();
    let plan = match (&planned.refresh_valid, planned.plan) {
        (true, Ok(plan)) => plan,
        (valid, plan) => {
            let reason = match (valid, plan) {
                (true, Err(why)) => why,
                _ => planned.refresh_reason,
            };
            if !dry {
                // V-235: the mirror or the line is back tomorrow.
                let (level, text) = crate::streak::level(
                    env.paths,
                    "apt-refresh",
                    env.now,
                    &format!("{reason} No package installation was attempted."),
                    Why::ActionNeeded("apt-get update"),
                );
                if !level.is_alert() {
                    crate::notify::note_known_failure();
                }
                env.notify
                    .notify(level, "AXIOM apt refresh failed", &text, None);
            }
            return Err(Error::failure(format!(
                "apt refresh or simulation failed: {reason}"
            )));
        }
    };
    let policy = apt::evaluate(true, Some(&plan));
    let list = |names: Vec<String>| {
        if names.is_empty() {
            "none".to_owned()
        } else {
            names.join(", ")
        }
    };
    let names: Vec<String> = plan.changes.iter().map(|c| c.name.clone()).collect();
    let changes = list(names.clone());
    if dry {
        let _ = writeln!(out, "Changes: {}", crate::ui::name_list(&names, 12));
        let _ = writeln!(out, "Removals: {}", list(plan.removals.clone()));
        let _ = writeln!(out, "Decision: {:?}. {}", policy.mode, policy.reason);
        return Ok(());
    }
    match policy.mode {
        Mode::None => {
            env.logger.info("No apt package updates are available.");
            Ok(())
        }
        Mode::Deferred => {
            // V-197: security packages that need no removal go in on their own.
            if !plan.removals.is_empty() {
                match block.install_security(&plan) {
                    Security::NoneInPlan => {}
                    Security::Held(names) => {
                        env.notify.notify(
                            Level::Alert(Why::ActionNeeded("apt list --upgradable")),
                            "AXIOM security updates held back",
                            &format!(
                                "The security update(s) {} cannot be installed without removing packages; they wait for the operator. {}",
                                names.join(", "),
                                policy.reason
                            ),
                            None,
                        );
                    }
                    Security::Failed(reason) => {
                        env.notify.notify(
                            Level::Alert(Why::ActionNeeded("dpkg --audit")),
                            "AXIOM apt transaction failed",
                            &crate::error::sentence(&reason),
                            None,
                        );
                        return Err(Error::failure(format!("apt transaction failed: {reason}")));
                    }
                    Security::Installed(changes) => {
                        let names: Vec<String> = changes.iter().map(|c| c.name.clone()).collect();
                        env.notify.notify(
                            Level::Info,
                            "AXIOM security updates installed",
                            &format!(
                                "{} security package(s) updated: {}. The rest of the plan waits for the operator. {}",
                                names.len(),
                                names.join(", "),
                                policy.reason
                            ),
                            None,
                        );
                    }
                }
            }
            env.logger.warn(&policy.reason);
            let (level, text) = crate::streak::level(
                env.paths,
                "apt-deferred",
                env.now,
                &policy.reason,
                Why::ActionNeeded("axiom apt"),
            );
            env.notify
                .notify(level, "AXIOM apt updates deferred", &text, None);
            Ok(())
        }
        Mode::Apply if policy.docker => {
            let reason = "The plan contains Docker/containerd packages; they need the procedure of the server, so nothing is installed here.";
            let (level, text) = crate::streak::level(
                env.paths,
                "apt-deferred",
                env.now,
                reason,
                Why::ActionNeeded("axiom apt"),
            );
            env.notify
                .notify(level, "AXIOM apt updates deferred", &text, None);
            Ok(())
        }
        Mode::Apply => {
            if let Err(reason) = block.apply(policy.removals) {
                env.notify.notify(
                    Level::Alert(Why::ActionNeeded("dpkg --audit")),
                    "AXIOM apt transaction failed",
                    &crate::error::sentence(&reason),
                    None,
                );
                return Err(Error::failure(format!("apt transaction failed: {reason}")));
            }
            let mut problems = Vec::new();
            for (name, output) in ["autoremove", "clean"].into_iter().zip(block.cleanup()) {
                if !output.success() {
                    problems.push(format!(
                        "apt-get {name} failed with exit status {}.",
                        output.status_number()
                    ));
                }
            }
            let due = env.paths.root().join("run/reboot-required").exists();
            let mut body = format!(
                "{} package(s) updated: {changes}. {}",
                plan.changes.len(),
                policy.reason
            );
            if due {
                body.push_str(" A restart is due; this machine never restarts by itself.");
            }
            if problems.is_empty() {
                env.notify
                    .notify(Level::Info, "AXIOM apt updates completed", &body, None);
            } else {
                let (level, text) = crate::streak::level(
                    env.paths,
                    "apt-warnings",
                    env.now,
                    &format!("{body} Warnings: {}", problems.join(" ")),
                    Why::ActionNeeded("dpkg --audit"),
                );
                env.notify.notify(
                    level,
                    "AXIOM apt updates completed with warnings",
                    &text,
                    None,
                );
            }
            Ok(())
        }
    }
}
