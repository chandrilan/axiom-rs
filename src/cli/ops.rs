//! The commands that run checks for real: production services (log file,
//! notifier) and the runs of the monitor and of the health check.

use super::Clock;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::exec::{PRODUCTION_PATH, Runner, SystemRunner};
use crate::fsutil::{self, OwnerCheck};
use crate::health;
use crate::history::History;
use crate::lock::Locks;
use crate::log::{Logger, RunId, Verbosity};
use crate::monitor;
use crate::notify::{Notifier, Notify, Settings as NotifySettings, UreqHttp};
use crate::paths::Paths;
use crate::redact::Redactor;
use jiff::Timestamp;
use std::io::{IsTerminal, Write};
use std::sync::Arc;

/// Everything a real run needs.
pub(super) struct Services {
    pub config: Config,
    pub logger: Logger,
    pub runner: Arc<dyn Runner>,
}

/// Production logger: the log file (if writable) and stderr.
pub(super) fn logger(paths: &Paths, redactor: Redactor, debug: bool, clock: &Clock) -> Logger {
    let zone = clock.zone.clone();
    let now = Timestamp::from_second(clock.now)
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .to_zoned_datetime(zone.clone());
    let file = fsutil::create_private_dir(&paths.log_dir())
        .ok()
        .and_then(|()| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(paths.log_file())
                .ok()
        })
        .map(|f| Box::new(f) as Box<dyn Write + Send>);
    Logger::new(
        RunId::new(&now, std::process::id()),
        redactor,
        Verbosity {
            debug,
            info_on_stderr: std::io::stderr().is_terminal(),
        },
        file,
        Box::new(std::io::stderr()),
        Box::new(move || Timestamp::now().to_zoned_datetime(zone.clone())),
    )
}

pub(super) fn services(
    paths: &Paths,
    owner: OwnerCheck,
    debug: bool,
    clock: &Clock,
) -> Result<Services> {
    let redactor = Redactor::new();
    let config = Config::load(paths, owner, &redactor)?;
    let logger = logger(paths, redactor, debug, clock);
    for (_, key) in config.unknown_keys() {
        logger.warn(&format!(
            "Unknown setting {key} is ignored; remove the line if it is obsolete."
        ));
    }
    Ok(Services {
        config,
        logger,
        runner: Arc::new(SystemRunner::with_path(PRODUCTION_PATH)),
    })
}

/// `axiom monitor run [--dry-run]`.
pub(super) fn monitor_run(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    dry: bool,
    out: &mut dyn Write,
) -> Result<()> {
    let started_by_tick = std::env::var("AXIOM_MONITOR_STARTED_BY").is_ok_and(|v| v == "tick");
    let prepared = monitor::prepare(
        paths,
        &services.config,
        Arc::clone(&services.runner),
        &clock.zone,
        clock.now,
        started_by_tick && !dry,
    );
    for warning in &prepared.warnings {
        services.logger.warn(warning);
    }
    if dry {
        for line in monitor::dry_run(&prepared).lines {
            let _ = writeln!(out, "{line}");
        }
        return Ok(());
    }
    let http = UreqHttp::new();
    let notifier = Notifier::new(
        NotifySettings::from_config(&services.config)?,
        &http,
        &services.runner,
        &services.logger,
        paths.undelivered_dir(),
    );
    let locks = Locks::open(paths.lock_dir())?;
    // Without Docker there is nothing to inspect, and nothing changes.
    let aio = || {
        if crate::exec::require_tools(PRODUCTION_PATH, &["docker"]).is_err() {
            return monitor::AioState::Unknown;
        }
        crate::aio::inspect(services.runner.as_ref(), &services.logger)
            .state
            .for_monitor()
    };
    monitor::run(&prepared.ctx, &locks, &notifier, &services.logger, &aio).map(|_| ())
}

/// `axiom aio status`: prints the state and the reason; the answer says
/// whether AIO is ready for maintenance.
pub(super) fn aio_status(services: &Services, out: &mut dyn Write) -> Result<bool> {
    crate::exec::require_tools(PRODUCTION_PATH, &crate::aio::INSPECT_TOOLS)?;
    let found = crate::aio::inspect(services.runner.as_ref(), &services.logger);
    let _ = writeln!(out, "AIO state: {}", found.state);
    let _ = writeln!(out, "{}", found.reason);
    Ok(found.state.ready())
}

/// `axiom health run` and `axiom health accept`.
pub(super) fn health_run(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    accept: bool,
    out: &mut dyn Write,
) -> Result<()> {
    let http = UreqHttp::new();
    let notifier = Notifier::new(
        NotifySettings::from_config(&services.config)?,
        &http,
        &services.runner,
        &services.logger,
        paths.undelivered_dir(),
    );
    let notify: &dyn Notify = &notifier;
    let database = paths.history_db();
    let history = History::open(&database).ok();
    let env = health::Env {
        paths,
        runner: &services.runner,
        notify,
        logger: &services.logger,
        history: history.as_ref(),
        now: clock.now,
        zone: clock.zone.clone(),
    };
    if accept {
        health::accept(&env, out).map_err(|e| Error::failure(e.to_string()))
    } else {
        let alerts = health::run(&env);
        services
            .logger
            .info(&format!("Health run finished: {alerts} alert(s)."));
        Ok(())
    }
}

/// `axiom timeshift snapshot|status|setup [--dry-run|--restore FILE]`.
pub(super) fn timeshift_command(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    words: &[&str],
    out: &mut dyn Write,
) -> Result<()> {
    use crate::timeshift::{self, SetupMode};
    enum Action {
        Snapshot,
        Status,
        Setup(SetupMode),
    }
    let usage =
        || Error::usage("Usage: axiom timeshift snapshot|status|setup [--dry-run|--restore FILE]");
    let action = match words {
        ["snapshot"] => Action::Snapshot,
        ["status"] => Action::Status,
        ["setup"] => Action::Setup(SetupMode::Apply),
        ["setup", "--dry-run"] => Action::Setup(SetupMode::DryRun),
        ["setup", "--restore", file] => Action::Setup(SetupMode::Restore(file.into())),
        _ => return Err(usage()),
    };
    let tools: &[&str] = match action {
        Action::Snapshot => &["timeshift", "jq", "timeout", "find"],
        Action::Setup(_) => &["jq", "diff", "timeshift"],
        Action::Status => &[],
    };
    crate::exec::require_tools(PRODUCTION_PATH, tools)?;
    let http = UreqHttp::new();
    let notifier = Notifier::new(
        NotifySettings::from_config(&services.config)?,
        &http,
        &services.runner,
        &services.logger,
        paths.undelivered_dir(),
    );
    let history = History::open(&paths.history_db()).ok();
    let facts = crate::record::Facts::from_env(paths);
    let env = crate::job::Env {
        paths,
        runner: services.runner.as_ref(),
        logger: &services.logger,
        notify: &notifier,
        history: history.as_ref(),
        facts: &facts,
        now: clock.now,
        zone: clock.zone.clone(),
        nightly_run_id: std::env::var("AXIOM_NIGHTLY_RUN_ID").ok(),
    };
    let settings = timeshift::Settings::from_config(&services.config, paths);
    let locks = Locks::open(paths.lock_dir())?;
    let lock = |what: &str| -> Result<crate::lock::MaintenanceLock> {
        locks.maintenance()?.ok_or_else(|| {
            Error::failure(format!(
                "Another AXIOM maintenance run is active; {what} was not started."
            ))
        })
    };
    match action {
        Action::Snapshot => {
            let held = lock("the Timeshift snapshot")?;
            timeshift::snapshot(&env, &settings, &held)
        }
        Action::Status => {
            let installed = crate::exec::require_tools(PRODUCTION_PATH, &["timeshift"]).is_ok();
            timeshift::status(&env, &settings, installed, out)
        }
        Action::Setup(SetupMode::DryRun) => {
            timeshift::setup(&env, &settings, &SetupMode::DryRun, None, out)
        }
        Action::Setup(mode) => {
            let held = lock("Timeshift setup")?;
            timeshift::setup(&env, &settings, &mode, Some(&held), out)
        }
    }
}

/// Runs `job` with the production [`crate::job::Env`]: notifier, history
/// archive and nightly facts as they are on this machine.
fn with_env<R>(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    job: impl FnOnce(&crate::job::Env<'_>) -> R,
) -> Result<R> {
    let http = UreqHttp::new();
    let notifier = Notifier::new(
        NotifySettings::from_config(&services.config)?,
        &http,
        &services.runner,
        &services.logger,
        paths.undelivered_dir(),
    );
    let history = History::open(&paths.history_db()).ok();
    let facts = crate::record::Facts::from_env(paths);
    let env = crate::job::Env {
        paths,
        runner: services.runner.as_ref(),
        logger: &services.logger,
        notify: &notifier,
        history: history.as_ref(),
        facts: &facts,
        now: clock.now,
        zone: clock.zone.clone(),
        nightly_run_id: std::env::var("AXIOM_NIGHTLY_RUN_ID").ok(),
    };
    Ok(job(&env))
}

/// The state and log directories must exist and be private to root.
fn check_private_dirs(paths: &Paths) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    for directory in [paths.state_dir(), paths.log_dir()] {
        let shown = directory.display();
        let meta = std::fs::symlink_metadata(&directory)
            .map_err(|_| Error::config(format!("{shown} is missing; run 'axiom setup' first.")))?;
        if meta.file_type().is_symlink() {
            return Err(Error::config(format!("{shown} must not be a symlink.")));
        }
        if meta.mode() & 0o077 != 0 {
            return Err(Error::config(format!(
                "{shown} must not be accessible by group or others."
            )));
        }
    }
    Ok(())
}

/// `axiom backup run`.
pub(super) fn backup_run(services: &Services, paths: &Paths, clock: &Clock) -> Result<()> {
    use crate::backup::{Backup, Lists, Settings};
    use crate::lists::{self, List};
    use crate::state::RunState;
    crate::exec::require_tools(
        PRODUCTION_PATH,
        &["borg", "docker", "mountpoint", "df", "hostname", "sync"],
    )?;
    let locks = Locks::open(paths.lock_dir())?;
    let proof = locks.maintenance()?.ok_or_else(|| {
        Error::failure("Another AXIOM maintenance run is active; backup was not started.")
    })?;
    check_private_dirs(paths)?;
    lists::validate(paths, &services.logger, true, true)?;
    let settings = Settings::from_config(&services.config)?;
    let load = |list| lists::entries(paths, &services.logger, list, false);
    let lists = Lists {
        targets: load(List::BackupTargets)?,
        compose: load(List::ManagedCompose)?,
        database: load(List::DatabaseCompose)?,
    };
    let state = RunState::new(paths.run_marker());
    let nightly = std::env::var("AXIOM_NIGHTLY_STEP").is_ok_and(|v| v == "1");
    let outcome = with_env(services, paths, clock, |env| {
        let now = || Timestamp::now().as_second();
        let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
        let mut backup = Backup::new(env, &settings, &lists, &state, &now, &sleep, nightly);
        backup.run(&proof, &locks)
    })?;
    match outcome {
        Ok(()) => Ok(()),
        Err(failure) => {
            let run_id = services.logger.run_id().as_str().to_owned();
            if let Err(error) = state.conclude(&run_id, Backup::ending(&failure)) {
                services.logger.warn(&format!(
                    "Cannot conclude the run marker: {}",
                    error.message()
                ));
            }
            Err(failure.error)
        }
    }
}

/// Runs a job that holds the maintenance lock and may leave a run marker:
/// concludes the marker if the job failed.
fn locked_run<T>(
    services: &Services,
    paths: &Paths,
    deferred: &str,
    job: impl FnOnce(
        &crate::lock::MaintenanceLock,
        &Locks,
        &crate::state::RunState,
    ) -> std::result::Result<T, crate::job::RunFailure>,
) -> Result<T> {
    use crate::state::RunState;
    let locks = Locks::open(paths.lock_dir())?;
    let proof = locks
        .maintenance()?
        .ok_or_else(|| Error::failure(deferred))?;
    check_private_dirs(paths)?;
    let state = RunState::new(paths.run_marker());
    match job(&proof, &locks, &state) {
        Ok(value) => Ok(value),
        Err(failure) => {
            let run_id = services.logger.run_id().as_str().to_owned();
            if let Err(error) = state.conclude(&run_id, failure.ending()) {
                services.logger.warn(&format!(
                    "Cannot conclude the run marker: {}",
                    error.message()
                ));
            }
            Err(failure.error)
        }
    }
}

fn has_tool(name: &str) -> bool {
    crate::exec::require_tools(PRODUCTION_PATH, &[name]).is_ok()
}

/// The managed Compose files and the endpoint URLs of the updates.
fn update_lists(services: &Services, paths: &Paths) -> Result<crate::updates::Lists> {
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
    Ok(crate::updates::Lists {
        compose,
        healthchecks,
    })
}

/// `axiom updates run`.
pub(super) fn updates_run(services: &Services, paths: &Paths, clock: &Clock) -> Result<()> {
    use crate::updates::Updates;
    crate::exec::require_tools(PRODUCTION_PATH, &["apt-get", "systemctl", "docker", "curl"])?;
    let hostname = services
        .config
        .text("HOSTNAME")
        .unwrap_or_default()
        .to_owned();
    locked_run(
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
                );
                updates.run(proof)
            })
            .map_err(|error| crate::job::RunFailure { error, safe: true })?
        },
    )
}

/// `axiom aio backup`.
pub(super) fn aio_backup(services: &Services, paths: &Paths, clock: &Clock) -> Result<()> {
    use crate::updates::Updates;
    crate::exec::require_tools(PRODUCTION_PATH, &["docker"])?;
    let hostname = services
        .config
        .text("HOSTNAME")
        .unwrap_or_default()
        .to_owned();
    locked_run(
        services,
        paths,
        "Another AXIOM maintenance run is active; AIO backup was deferred.",
        |proof, locks, state| {
            let lists = crate::updates::Lists::default();
            with_env(services, paths, clock, |env| {
                let now = || Timestamp::now().as_second();
                let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
                let mut updates = Updates::new(
                    env, state, locks, &lists, &now, &sleep, &has_tool, &hostname,
                );
                updates.aio_backup_run(proof)
            })
            .map_err(|error| crate::job::RunFailure { error, safe: true })?
        },
    )
}

/// `axiom updates simulate` and `axiom updates rollback`.
pub(super) fn updates_read_only(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    rollback: bool,
    out: &mut dyn Write,
) -> Result<()> {
    if rollback {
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

/// `axiom reboot evaluate`: what a reboot would be for and what blocks it.
pub(super) fn reboot_evaluate(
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
pub(super) fn reboot_run(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    test: bool,
    out: &mut dyn Write,
) -> Result<()> {
    use crate::lists::{self, List};
    use crate::reboot::Reboot;
    crate::exec::require_tools(PRODUCTION_PATH, &["docker", "needrestart", "systemctl"])?;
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
                );
                reboot.run(proof, test, out)
            })
            .map_err(|error| crate::job::RunFailure { error, safe: true })?
        },
    )
}

/// `axiom dyndns update [--force]`.
pub(super) fn dyndns_update(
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
pub(super) fn dyndns_status(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    out: &mut dyn Write,
) {
    let settings = crate::dyndns::Settings::from_config(&services.config);
    crate::dyndns::status(paths, clock.now, Some(&settings), out);
}

/// `axiom previews run`.
pub(super) fn previews_run(services: &Services, paths: &Paths, clock: &Clock) -> Result<bool> {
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
