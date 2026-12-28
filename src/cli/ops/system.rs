//! Reboot.

use super::{
    Clock, PRODUCTION_PATH, Paths, Result, Services, Timestamp, Write, has_tool, locked_run,
    with_env,
};
use crate::dryrun::Command as DryCommand;

/// `axiom reboot evaluate`: what a reboot would be for and what blocks it.
pub(in crate::cli) fn reboot_evaluate(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    out: &mut dyn Write,
) -> Result<()> {
    crate::exec::require_tools(PRODUCTION_PATH, &["needrestart"])?;
    let state = crate::state::RunState::new(paths.run_marker());
    with_env(services, paths, clock, |env| {
        crate::reboot::evaluate(env, &state, has_tool("docker")).map(|found| found.print(out))
    })?
}

/// `axiom reboot run [--test]`.
pub(in crate::cli) fn reboot_run(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    test: bool,
    out: &mut dyn Write,
) -> Result<()> {
    use crate::lists::{self, List};
    use crate::reboot::Reboot;
    crate::exec::require_tools(
        PRODUCTION_PATH,
        DryCommand::RebootRun { test: false }.tools(),
    )?;
    locked_run(
        services,
        paths,
        "Another AXIOM maintenance run is active; the reboot was deferred.",
        |proof, locks, state| {
            let compose = lists::entries(paths, &services.logger, List::ManagedCompose, true)
                .map_err(|error| crate::job::RunFailure { error, safe: true })?;
            let summary = std::env::var("AXIOM_NIGHTLY_SUMMARY")
                .ok()
                .filter(|s| !s.is_empty());
            with_env(services, paths, clock, |env| {
                let now = || Timestamp::now().as_second();
                let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
                let mut reboot = Reboot::new(
                    env, state, locks, &compose, &now, &sleep, &has_tool, summary,
                )
                .with_hostname(services.config.text("HOSTNAME").unwrap_or_default());
                reboot.run(proof, test, out)
            })
            .map_err(|error| crate::job::RunFailure { error, safe: true })?
        },
    )
}

/// `axiom reboot now` and `axiom poweroff` (V-494).
pub(in crate::cli) fn power(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    power: crate::reboot::Power,
    out: &mut dyn Write,
) -> Result<()> {
    use crate::lists::{self, List};
    use crate::reboot::Reboot;
    crate::exec::require_tools(PRODUCTION_PATH, &["docker", "systemctl"])?;
    locked_run(
        services,
        paths,
        "Another AXIOM maintenance run is active; nothing was stopped. Try again when it has ended.",
        |proof, locks, state| {
            // V-257: between two steps of the night the maintenance lock is free.
            if locks.is_held("nightly") {
                crate::notify::note_known_failure();
                return Err(crate::job::RunFailure {
                    error: crate::error::Error::failure(
                        "The nightly run is active; nothing was stopped. Try again when it has ended.",
                    ),
                    safe: true,
                });
            }
            let compose = lists::entries(paths, &services.logger, List::ManagedCompose, true)
                .map_err(|error| crate::job::RunFailure { error, safe: true })?;
            with_env(services, paths, clock, |env| {
                let now = || Timestamp::now().as_second();
                let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
                let mut reboot =
                    Reboot::new(env, state, locks, &compose, &now, &sleep, &has_tool, None);
                reboot.run_by_hand(proof, power, out)
            })
            .map_err(|error| crate::job::RunFailure { error, safe: true })?
        },
    )
}
