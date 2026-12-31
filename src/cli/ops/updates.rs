//! Update runs: images, apps.

use super::{
    Clock, Locks, PRODUCTION_PATH, Paths, Result, Services, Timestamp, Write, check_private_dirs,
    has_tool, locked_run, with_env,
};
use crate::dryrun::Command as DryCommand;

/// The managed Compose files and the endpoint URLs of the updates.
pub(in crate::cli) fn update_lists(
    services: &Services,
    paths: &Paths,
) -> Result<crate::updates::Lists> {
    use crate::lists::{self, List};
    let healthchecks = lists::entries(paths, &services.logger, List::HealthcheckUrls, false)?;
    // Only the Docker updates need the Compose list; without it they find
    // nothing stopped and wait.
    let compose = lists::entries(paths, &services.logger, List::ManagedCompose, true)
        .unwrap_or_else(|error| {
            services.logger.warn(&format!(
                "The managed Compose list is not usable ({}); Docker/containerd updates will wait.",
                error.message()
            ));
            Vec::new()
        });
    let excluded = lists::update_exclusions_of(paths)?;
    Ok(crate::updates::Lists {
        compose,
        excluded,
        healthchecks,
    })
}

/// `axiom updates pull`: phase 1 of the container updates, before the
/// backup.
pub(in crate::cli) fn updates_pull(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
) -> Result<()> {
    crate::exec::require_tools(PRODUCTION_PATH, &["docker"])?;
    locked_run(
        services,
        paths,
        "Another AXIOM maintenance run is active; the container pull was skipped.",
        |_proof, _locks, _state| {
            let lists = update_lists(services, paths)
                .map_err(|error| crate::job::RunFailure { error, safe: true })?;
            with_env(services, paths, clock, |env| {
                crate::updates::containers::pull(
                    env,
                    &lists,
                    Timestamp::now().as_second(),
                    &|pause| std::thread::sleep(pause),
                )
            })
            .map_err(|error| crate::job::RunFailure { error, safe: true })?
            .map_err(|reason| crate::job::RunFailure {
                error: crate::error::Error::failure(reason),
                safe: true,
            })
        },
    )
}

/// `axiom updates run [--only|--skip <kinds>]`.
pub(in crate::cli) fn updates_run(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    kinds: crate::updates::Kinds,
) -> Result<()> {
    use crate::updates::Updates;
    crate::exec::require_tools(PRODUCTION_PATH, DryCommand::UpdatesRun { kinds }.tools())?;
    let hostname = services
        .config
        .text("HOSTNAME")
        .unwrap_or_default()
        .to_owned();
    // V-738: the storage node's own apt job waits like every job.
    if std::env::var("AXIOM_TICK_JOB").is_ok_and(|job| job == "storage-apt")
        && let Some(reason) =
            crate::defer::put_off(paths, &Locks::open(paths.lock_dir())?, "storage-apt")
    {
        services
            .logger
            .info(&format!("Updates are deferred: {reason}."));
        return Ok(());
    }
    let ran = locked_run(
        services,
        paths,
        "Another AXIOM maintenance run is active; updates were deferred.",
        |proof, locks, state| {
            let lists = update_lists(services, paths)
                .map_err(|error| crate::job::RunFailure { error, safe: true })?;
            with_env(services, paths, clock, |env| {
                let now = || Timestamp::now().as_second();
                let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
                let mut updates = Updates::new(
                    env, state, locks, &lists, &now, &sleep, &has_tool, &hostname,
                )
                .with_kinds(kinds)
                .with_own_aio(services.config.aio_own_backup());
                updates.run(proof)
            })
            .map_err(|error| crate::job::RunFailure { error, safe: true })?
        },
    );
    ran?;
    // V-213: the Nextcloud apps follow the system updates on their weekday
    // (and on the days after, until it worked). Their own checks and alerts
    // stay; a failure here is a warning, not a failed update night.
    if kinds.system
        && let Err(error) = apps_update(services, paths, clock, false)
    {
        services.logger.warn(&format!(
            "The Nextcloud app update did not finish: {}",
            error.message()
        ));
    }
    Ok(())
}

/// `axiom updates simulate` and `axiom updates history`.
pub(in crate::cli) fn updates_read_only(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    sub: &str,
    out: &mut dyn Write,
) -> Result<()> {
    if sub == "check" {
        crate::exec::require_tools(PRODUCTION_PATH, &["docker"])?;
        with_env(services, paths, clock, |env| {
            crate::updates::check(env, out)
        })?
    } else if sub == "rollback" {
        crate::exec::require_tools(PRODUCTION_PATH, &["docker"])?;
        with_env(services, paths, clock, |env| {
            crate::updates::show_rollback(env, out)
        })?
    } else {
        crate::exec::require_tools(PRODUCTION_PATH, &["apt-get"])?;
        with_env(services, paths, clock, |env| {
            crate::updates::simulate(env, out)
        })?
    }
}

/// `axiom apps update [--now]`.
pub(in crate::cli) fn apps_update(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    now_flag: bool,
) -> Result<()> {
    let locks = Locks::open(paths.lock_dir())?;
    let preflight = || {
        check_private_dirs(paths)?;
        crate::exec::require_tools(
            PRODUCTION_PATH,
            DryCommand::AppsUpdate { now: false }.tools(),
        )
    };
    with_env(services, paths, clock, |env| {
        let now = || Timestamp::now().as_second();
        let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
        crate::apps::Apps {
            env,
            locks: &locks,
            sleep: &sleep,
            clock: &now,
            weekday_setting: services.config.integer("NEXTCLOUD_APP_UPDATE_WEEKDAY"),
            preflight: &preflight,
        }
        .run(now_flag)
    })?
}
