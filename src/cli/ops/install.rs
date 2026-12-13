//! Setup, config sync and migrate, installation check.

use super::{
    Clock, Error, OwnerCheck, PRODUCTION_PATH, Paths, Result, Services, SystemRunner, Write,
    bootstrap,
};

/// `axiom setup`.
pub(in crate::cli) fn setup(
    paths: &Paths,
    owner: OwnerCheck,
    debug: bool,
    clock: &Clock,
    enable_timers: bool,
) -> Result<()> {
    crate::cli::require_root(owner)?;
    let (logger, locks) = bootstrap(paths, debug, clock)?;
    crate::setup::setup(paths, &logger, &locks, owner)?;
    if enable_timers {
        crate::exec::require_tools(PRODUCTION_PATH, &["systemctl"])?;
        let runner = SystemRunner::with_path(PRODUCTION_PATH);
        crate::units::enable(&runner, &logger, crate::roles::Roles::read(paths))?;
    }
    Ok(())
}

/// `axiom config sync`.
pub(in crate::cli) fn config_sync(
    paths: &Paths,
    owner: OwnerCheck,
    debug: bool,
    clock: &Clock,
) -> Result<()> {
    crate::cli::require_root(owner)?;
    let (logger, locks) = bootstrap(paths, debug, clock)?;
    crate::setup::config_sync(paths, &logger, &locks, owner)
}

/// `axiom config migrate`.
pub(in crate::cli) fn config_migrate(
    paths: &Paths,
    owner: OwnerCheck,
    debug: bool,
    clock: &Clock,
) -> Result<()> {
    crate::cli::require_root(owner)?;
    let (logger, locks) = bootstrap(paths, debug, clock)?;
    let Some(_maintenance) = locks.maintenance()? else {
        return Err(Error::failure(
            "Another maintenance run is active; try again later.",
        ));
    };
    crate::migrate::run(paths, &logger)
}

/// `axiom check`: prints every problem; failure if there is an error.
pub(in crate::cli) fn check(services: &Services, paths: &Paths, out: &mut dyn Write) -> Result<()> {
    let missing = |tool: &str| crate::exec::require_tools(PRODUCTION_PATH, &[tool]).is_err();
    let report = crate::setup::check(paths, &services.config, &missing);
    for warning in &report.warnings {
        services.logger.warn(warning);
    }
    if crate::exec::require_tools(PRODUCTION_PATH, &["systemctl"]).is_ok() {
        let runner = SystemRunner::with_path(PRODUCTION_PATH);
        for warning in crate::units::switch_warnings(paths, &runner, services.config.roles()) {
            services.logger.warn(&warning);
        }
    }
    for error in &report.errors {
        services.logger.error(error);
    }
    if report.errors.is_empty() {
        writeln!(out, "All checks passed.")
            .map_err(|e| Error::failure(format!("Cannot write the output: {e}.")))?;
        Ok(())
    } else {
        Err(Error::config(format!(
            "{} check(s) failed.",
            report.errors.len()
        )))
    }
}

/// `axiom monitor log-sample`: the grouped error and warning lines of the
/// watched logs (see `monitor::checks::logs`).
pub(in crate::cli) fn log_sample(paths: &Paths, since: &str) -> String {
    use crate::monitor::checks::logs;
    let list = crate::monitor::MonitorList::from_config(&crate::lists::config_file(paths));
    let containers: Vec<String> = if list.log_containers.is_empty() {
        logs::DEFAULT_CONTAINERS.map(str::to_owned).to_vec()
    } else {
        list.log_containers
    };
    let runner = SystemRunner::with_path(PRODUCTION_PATH);
    logs::sample(&runner, &containers, since)
}
