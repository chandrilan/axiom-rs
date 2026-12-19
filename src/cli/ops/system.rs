//! Reboot, `DynDNS` and previews.

use super::{
    Clock, Locks, PRODUCTION_PATH, Paths, Result, Services, Timestamp, Write, check_private_dirs,
    has_tool, locked_run, with_env,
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

/// `axiom dyndns update [--force]`.
pub(in crate::cli) fn dyndns_update(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    force: bool,
) -> Result<bool> {
    crate::exec::require_tools(PRODUCTION_PATH, &["curl"])?;
    check_private_dirs(paths)?;
    let settings = crate::dyndns::Settings::from_config(&services.config);
    let locks = Locks::open(paths.lock_dir())?;
    with_env(services, paths, clock, |env| {
        let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
        crate::dyndns::Dyndns::new(env, &settings, &locks, &sleep, has_tool("docker")).update(force)
    })?
}

/// `axiom dyndns status`.
pub(in crate::cli) fn dyndns_status(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    out: &mut dyn Write,
) {
    let settings = crate::dyndns::Settings::from_config(&services.config);
    crate::dyndns::status(paths, clock.now, Some(&settings), out);
}

/// `axiom previews run`.
pub(in crate::cli) fn previews_run(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
) -> Result<bool> {
    let locks = Locks::open(paths.lock_dir())?;
    check_private_dirs(paths)?;
    let tick = crate::previews::Tick {
        job: std::env::var("AXIOM_TICK_JOB")
            .ok()
            .filter(|j| !j.is_empty()),
        new_slot: std::env::var("AXIOM_TICK_NEW_SLOT").is_ok_and(|v| v == "1"),
    };
    with_env(services, paths, clock, |env| {
        let now = || Timestamp::now().as_second();
        crate::previews::Previews::new(env, &locks, has_tool("docker"), tick, &now).run()
    })?
}

/// `axiom github-mirror run`.
pub(in crate::cli) fn github_mirror_run(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
) -> Result<bool> {
    check_private_dirs(paths)?;
    // The mirror directory is a backup target (V-152): while a maintenance
    // run (nightly backup, updates) holds the lock, the mirror waits for the
    // next hour instead of changing files under `borg create`.
    let locks = Locks::open(paths.lock_dir())?;
    let Some(_maintenance) = locks.maintenance()? else {
        eprintln!("GitHub mirror skipped: a maintenance run is active; it runs again next hour.");
        return Ok(true);
    };
    let settings = crate::github_mirror::Settings::from_config(&services.config);
    let token = std::fs::read_to_string(&settings.token_file)
        .ok()
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty());
    let fetch = crate::selfupdate::GithubFetch::new(token);
    with_env(services, paths, clock, |env| {
        crate::github_mirror::Mirror::new(env, &settings, &fetch).run()
    })?
}
