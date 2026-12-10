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
