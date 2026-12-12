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
    let facts = crate::record::Facts::from_env(paths);
    let notifier = notifier(services, paths, &http, &facts)?;
    let history = History::open(&paths.history_db()).ok();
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

/// The production notifier. During a nightly run (facts file present) info
/// messages go into the facts as `message` lines instead of being sent.
fn notifier<'a>(
    services: &'a Services,
    paths: &Paths,
    http: &'a UreqHttp,
    facts: &crate::record::Facts,
) -> Result<Notifier<'a>> {
    let notifier = Notifier::new(
        NotifySettings::from_config(&services.config)?,
        http,
        &services.runner,
        &services.logger,
        paths.undelivered_dir(),
    );
    if !facts.active() {
        return Ok(notifier);
    }
    let facts = facts.clone();
    let redactor = services.logger.redactor().clone();
    Ok(notifier.with_nightly_sink(move |subject, text| {
        let line = if text.is_empty() {
            subject.to_owned()
        } else {
            format!("{subject}: {text}")
        };
        facts.add_redacted(&redactor, "message", &line);
    }))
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
    let facts = crate::record::Facts::from_env(paths);
    let notifier = notifier(services, paths, &http, &facts)?;
    let history = History::open(&paths.history_db()).ok();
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
                )
                .with_hostname(services.config.text("HOSTNAME").unwrap_or_default());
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

/// The logger of the tick: the log file only, never a word on stderr (cron
/// would mail it).
fn silent_logger(paths: &Paths, clock: &Clock, run_prefix: &str) -> Logger {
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
        RunId::from_string(format!(
            "{run_prefix}-{}",
            RunId::new(&now, std::process::id()).as_str()
        )),
        Redactor::new(),
        Verbosity {
            debug: false,
            info_on_stderr: false,
        },
        file,
        Box::new(std::io::sink()),
        Box::new(move || Timestamp::now().to_zoned_datetime(zone.clone())),
    )
}

/// `axiom tick [--dry-run]`: called by cron every minute. Exit 1 without a
/// word on failure; the status file and the log say why.
pub(super) fn tick(paths: &Paths, clock: &Clock, dry: bool) -> Result<()> {
    use crate::tick::{Mode, SystemSpawner, Tick};
    let logger = silent_logger(paths, clock, "tick");
    let locks = Locks::open(paths.lock_dir())?;
    let spawner = SystemSpawner::new(paths);
    let started = std::time::Instant::now();
    let elapsed = || u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    Tick {
        paths,
        logger: &logger,
        locks: &locks,
        spawner: &spawner,
        exe: std::env::current_exe().ok(),
        zone: clock.zone.clone(),
        now: clock.now,
    }
    .run(if dry { Mode::DryRun } else { Mode::Run }, &elapsed)
}

/// `axiom schedule ...`.
pub(super) fn schedule(
    paths: &Paths,
    owner: OwnerCheck,
    debug: bool,
    clock: &Clock,
    words: &[&str],
    out: &mut dyn Write,
) -> Result<()> {
    use crate::tick::{SystemSpawner, command::LOCK_WAIT, command::Schedule};
    let logger = logger(paths, Redactor::new(), debug, clock);
    let locks = Locks::open(paths.lock_dir())?;
    let spawner = SystemSpawner::new(paths);
    Schedule {
        paths,
        logger: &logger,
        locks: &locks,
        spawner: &spawner,
        exe: std::env::current_exe().ok(),
        zone: clock.zone.clone(),
        now: clock.now,
        owner,
        lock_wait: LOCK_WAIT,
    }
    .command(words, out)
}

/// `axiom status`: the whole report is built first, so that a reader that
/// closes the pipe cannot cut it in the middle (exit 141, quietly).
pub(super) fn status(
    services: &Services,
    paths: &Paths,
    owner: OwnerCheck,
    clock: &Clock,
    out: &mut dyn Write,
) -> Result<u8> {
    use crate::recovery::status::Status;
    use crate::tick::{SystemSpawner, command::LOCK_WAIT, command::Schedule};
    let locks = Locks::open(paths.lock_dir())?;
    let spawner = SystemSpawner::new(paths);
    let schedule = Schedule {
        paths,
        logger: &services.logger,
        locks: &locks,
        spawner: &spawner,
        exe: None,
        zone: clock.zone.clone(),
        now: clock.now,
        owner,
        lock_wait: LOCK_WAIT,
    };
    let settings = crate::dyndns::Settings::from_config(&services.config);
    let report = Status {
        paths,
        runner: services.runner.as_ref(),
        logger: &services.logger,
        now: clock.now,
        zone: clock.zone.clone(),
        has_docker: has_tool("docker"),
        dyndns: Some(&settings),
    };
    let mut buffer = Vec::new();
    report.report(&schedule, &mut buffer);
    if out.write_all(&buffer).and_then(|()| out.flush()).is_err() {
        return Ok(141);
    }
    Ok(0)
}

/// `axiom boot recover`.
pub(super) fn boot_recover(services: &Services, paths: &Paths, clock: &Clock) -> Result<()> {
    use crate::lists::{self, List};
    use crate::recovery::Recovery;
    use crate::state::RunState;
    crate::exec::require_tools(PRODUCTION_PATH, &["docker", "mountpoint", "timeout"])?;
    let locks = Locks::open(paths.lock_dir())?;
    check_private_dirs(paths)?;
    let compose = lists::entries(paths, &services.logger, List::ManagedCompose, false)?;
    let state = RunState::new(paths.run_marker());
    let nightly_step = std::env::var("AXIOM_NIGHTLY_STEP").is_ok_and(|v| v == "1");
    with_env(services, paths, clock, |env| {
        let now = || Timestamp::now().as_second();
        let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
        Recovery {
            env,
            state: &state,
            locks: &locks,
            compose: &compose,
            clock: &now,
            sleep: &sleep,
            has_tool: &has_tool,
            nightly_step,
        }
        .run()
    })?
}

/// `axiom nightly`: the whole night; `Ok(false)` is a failed night whose
/// messages are sent (exit 1 without another word).
pub(super) fn nightly_run(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    debug: bool,
) -> Result<bool> {
    use crate::nightly::{Nightly, SystemSteps, state::Status};
    check_private_dirs(paths)?;
    let http = UreqHttp::new();
    // The night itself sends its messages; only the steps collect.
    let notifier = notifier(services, paths, &http, &crate::record::Facts::none())?;
    let history = History::open(&paths.history_db()).ok();
    let locks = Locks::open(paths.lock_dir())?;
    let hostname = services
        .config
        .text("HOSTNAME")
        .unwrap_or_default()
        .to_owned();
    let timeshift = crate::timeshift::Settings::from_config(&services.config, paths)
        .enabled(paths, has_tool("timeshift"));
    let steps = SystemSteps { debug };
    let now = || Timestamp::now().as_second();
    let after = || {
        let at = now();
        if let Some(history) = &history {
            crate::nightly::measure::record(
                services.runner.as_ref(),
                history,
                &services.logger,
                paths,
                at,
            );
            crate::nightly::measure::record_repositories(
                services.runner.as_ref(),
                history,
                &services.logger,
                &crate::borgcheck::configured_repositories(&services.config, paths),
                at,
            );
            let monday = Timestamp::from_second(at)
                .is_ok_and(|t| clock.zone.to_datetime(t).weekday() == jiff::civil::Weekday::Monday);
            crate::history::storage_forecast(history, &notifier, at, monday);
        }
        let env = health::Env {
            paths,
            runner: &services.runner,
            notify: &notifier,
            logger: &services.logger,
            history: history.as_ref(),
            now: at,
            zone: clock.zone.clone(),
        };
        let alerts = health::run(&env);
        services
            .logger
            .info(&format!("Health run finished: {alerts} alert(s)."));
    };
    let status = Nightly {
        paths,
        logger: &services.logger,
        notify: &notifier,
        history: history.as_ref(),
        steps: &steps,
        locks: &locks,
        hostname: &hostname,
        timeshift,
        zone: clock.zone.clone(),
        clock: &now,
        after: &after,
    }
    .run()?;
    Ok(status != Status::Failed)
}

/// `axiom notify nightly-sample`.
pub(super) fn nightly_sample(services: &Services, paths: &Paths, clock: &Clock) -> Result<()> {
    use crate::notify::{Channel, Level};
    let hostname = services
        .config
        .text("HOSTNAME")
        .unwrap_or_default()
        .to_owned();
    let stamp = crate::timefmt::format_epoch(clock.now, &clock.zone, "%Y-%m-%d %H:%M");
    let message =
        crate::nightly::sample(&hostname, &stamp).map_err(|error| Error::failure(error.0))?;
    let http = UreqHttp::new();
    let notifier = notifier(services, paths, &http, &crate::record::Facts::none())?;
    let channel = notifier.notify(
        Level::Info,
        "AXIOM nightly message (sample)",
        &message.text,
        Some(&message.html),
    );
    if channel == Channel::Matrix {
        services
            .logger
            .info("Sample nightly message delivered via Matrix.");
        Ok(())
    } else {
        Err(Error::failure(format!(
            "The sample nightly message was not delivered via Matrix (channel: {}).",
            channel.as_str()
        )))
    }
}

/// `axiom apps update [--now]`.
pub(super) fn apps_update(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    now_flag: bool,
) -> Result<()> {
    let locks = Locks::open(paths.lock_dir())?;
    let preflight = || {
        check_private_dirs(paths)?;
        crate::exec::require_tools(PRODUCTION_PATH, &["docker", "timeout"])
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

/// `axiom tools check`.
pub(super) fn tools_check(services: &Services, paths: &Paths, clock: &Clock) -> Result<()> {
    fsutil::create_private_dir(&paths.state_dir())?;
    with_env(services, paths, clock, |env| {
        crate::tools::Tools {
            env,
            has_tool: &has_tool,
        }
        .check()
    })?
}

/// `axiom borg check [--full|--quick]`.
pub(super) fn borg_check(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    depth: Option<crate::borgcheck::Depth>,
) -> Result<()> {
    check_private_dirs(paths)?;
    crate::exec::require_tools(PRODUCTION_PATH, &["borg", "mountpoint", "timeout"])?;
    let settings = crate::borgcheck::Settings::from_config(&services.config, paths)?;
    fsutil::create_private_dir(&paths.run_dir())?;
    let locks = Locks::open(paths.lock_dir())?;
    with_env(services, paths, clock, |env| {
        let now = || Timestamp::now().as_second();
        let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
        crate::borgcheck::BorgCheck::new(env, &settings, &locks, &sleep, &now).run_all(depth)
    })?
}

/// `axiom offsite serve` (the forced command of `backup-puller`) and
/// `axiom offsite check`.
pub(super) fn offsite(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    owner: OwnerCheck,
    serve: bool,
    out: &mut dyn Write,
) -> Result<()> {
    let mut tools = vec!["mountpoint", "timeout"];
    if serve {
        tools.extend(["mount", "umount", "rrsync"]);
    }
    crate::exec::require_tools(PRODUCTION_PATH, &tools)?;
    check_private_dirs(paths)?;
    let settings = crate::offsite::Settings::from_config(&services.config)?;
    let hostname = services
        .config
        .text("HOSTNAME")
        .unwrap_or_default()
        .to_owned();
    let locks = Locks::open(paths.lock_dir())?;
    with_env(services, paths, clock, |env| {
        let now = || Timestamp::now().as_second();
        let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
        let offsite = crate::offsite::Offsite {
            env,
            locks: &locks,
            settings,
            hostname: &hostname,
            owner,
            sleep: &sleep,
            clock: &now,
        };
        if serve {
            offsite.serve(
                std::env::var("SUDO_USER").ok().as_deref(),
                std::env::var("SSH_ORIGINAL_COMMAND").ok().as_deref(),
                &crate::offsite::monitor_last_run(paths),
            )
        } else {
            offsite.check(has_tool("rrsync"), out)
        }
    })?
}

/// `axiom offsite-pi pull|scrub|disk-check` on the Raspberry Pi; returns the
/// exit status of the script.
pub(super) fn offsite_pi(
    paths: &Paths,
    clock: &Clock,
    owner: OwnerCheck,
    command: &str,
    rest: &[&str],
    err: &mut dyn Write,
) -> i32 {
    let who = match command {
        "pull" => "pull",
        "scrub" => "scrub",
        _ => "disk-check",
    };
    let env = match crate::pi::read_env(
        &paths.root().join("etc/offsite-backup.env"),
        who,
        owner == OwnerCheck::Root,
    ) {
        Ok(env) => env,
        Err(hint) => {
            let _ = writeln!(err, "{hint}");
            return 2;
        }
    };
    let url = env.get("SHOUTRRR_URL").cloned().unwrap_or_default();
    if url.is_empty() {
        let _ = writeln!(
            err,
            "offsite-{who}: SHOUTRRR_URL is not set in /etc/offsite-backup.env."
        );
        return 2;
    }
    let runner = crate::exec::SystemRunner::default();
    let send = crate::pi::shoutrrr_sender(&runner, &url);
    let say = |line: &str| eprintln_line(line);
    let now = || Timestamp::now().as_second();
    let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
    let pi = crate::pi::Pi {
        root: paths.root().to_path_buf(),
        runner: &runner,
        zone: clock.zone.clone(),
        clock: &now,
        sleep: &sleep,
        send: &send,
        say: &say,
    };
    match command {
        "pull" => pi.pull(),
        "scrub" => pi.scrub(rest),
        _ => pi.disk_check(rest == ["--boot"]),
    }
}

fn eprintln_line(line: &str) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// `--dry-run` of the changing commands (V-015): reads the machine, changes
/// nothing. `Ok(true)`: the real run would start.
pub(super) fn dry_run(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    command: crate::dryrun::Command,
    out: &mut dyn Write,
) -> Result<bool> {
    use crate::dryrun::{Command, Facts};
    use crate::lists::{self, List};
    use crate::monitor::checks::inspect_run_marker_at;
    let load = |list, check_paths| {
        Some(lists::entries_quiet(paths, list, check_paths).map_err(|e| e.message().to_owned()))
    };
    let locks = Locks::open(paths.lock_dir())?;
    let mut facts = Facts::quiet();
    facts.missing_tools = command
        .tools()
        .iter()
        .filter(|tool| !has_tool(tool))
        .map(|tool| (*tool).to_owned())
        .collect();
    facts.private_dirs = check_private_dirs(paths).map_err(|e| e.message().to_owned());
    // Lock probes: taken and released at once.
    facts.maintenance_free = locks.maintenance()?.is_some();
    facts.aio_borg_free = Some(
        locks
            .repository("aio-borg", crate::lock::Mode::Exclusive)?
            .is_some(),
    );
    facts.nightly_active = locks.is_held("nightly");
    let marker = inspect_run_marker_at(paths);
    facts.marker = (marker.kind, marker.detail);
    match command {
        Command::Backup => {
            facts.targets = load(List::BackupTargets, true);
            facts.compose = load(List::ManagedCompose, true);
            facts.database = load(List::DatabaseCompose, false);
            facts.settings = crate::backup::Settings::from_config(&services.config)
                .map(|_| ())
                .map_err(|e| e.message().to_owned());
        }
        Command::UpdatesRun => {
            facts.compose = load(List::ManagedCompose, true);
            facts.healthchecks = load(List::HealthcheckUrls, false);
        }
        Command::RebootRun { .. } => facts.compose = load(List::ManagedCompose, true),
        Command::BootRecover => facts.compose = load(List::ManagedCompose, false),
        Command::AppsUpdate { .. } => {
            let (set, _) =
                crate::apps::weekday(services.config.integer("NEXTCLOUD_APP_UPDATE_WEEKDAY"));
            let today = clock
                .zone
                .to_datetime(jiff::Timestamp::from_second(clock.now).unwrap_or_default())
                .weekday()
                .to_monday_one_offset();
            facts.weekday = Some((set, u8::try_from(today).unwrap_or(0)));
        }
        Command::AioBackup => {}
        Command::Nightly => {
            facts.targets = load(List::BackupTargets, true);
            facts.compose = load(List::ManagedCompose, true);
            facts.database = load(List::DatabaseCompose, false);
            facts.healthchecks = load(List::HealthcheckUrls, false);
            facts.settings = crate::backup::Settings::from_config(&services.config)
                .map(|_| ())
                .map_err(|e| e.message().to_owned());
            facts.timeshift = Some(
                crate::timeshift::Settings::from_config(&services.config, paths)
                    .enabled(paths, has_tool("timeshift")),
            );
            let (set, _) =
                crate::apps::weekday(services.config.integer("NEXTCLOUD_APP_UPDATE_WEEKDAY"));
            let today = clock
                .zone
                .to_datetime(jiff::Timestamp::from_second(clock.now).unwrap_or_default())
                .weekday()
                .to_monday_one_offset();
            facts.weekday = Some((set, u8::try_from(today).unwrap_or(0)));
        }
    }
    Ok(crate::dryrun::build(command, &facts).print(out))
}

/// `axiom self-update [--check|--build|--rollback]` (V-018, V-030). The
/// configuration is optional: a fresh machine installs the binary first.
pub(super) fn self_update(
    paths: &Paths,
    owner: OwnerCheck,
    debug: bool,
    clock: &Clock,
    mode: crate::selfupdate::Mode,
    out: &mut dyn Write,
) -> Result<()> {
    use crate::selfupdate::{GithubFetch, Mode, SelfUpdate, Version};
    let redactor = Redactor::new();
    let config = Config::load(paths, owner, &redactor).ok();
    let logger = logger(paths, redactor, debug, clock);
    let locks = Locks::open(paths.lock_dir())?;
    let _held = if mode == Mode::Check {
        None
    } else {
        if locks.is_held("nightly") {
            return Err(Error::failure(
                "A nightly run is active; the binary is not replaced during the night.",
            ));
        }
        Some(locks.maintenance()?.ok_or_else(|| {
            Error::failure("Another AXIOM maintenance run is active; the binary was not replaced.")
        })?)
    };
    let text = |key: &str| {
        config
            .as_ref()
            .and_then(|c| c.text(key))
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    let fetch = GithubFetch::new(text("GITHUB_TOKEN"));
    let runner = SystemRunner::with_path(PRODUCTION_PATH);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    SelfUpdate {
        paths,
        runner: &runner,
        logger: &logger,
        fetch: &fetch,
        current: Version::parse(crate::version())
            .ok_or_else(|| Error::failure("The own version is not a release version."))?,
        exe: std::env::current_exe()
            .map_err(|e| Error::failure(format!("Cannot find the running file: {e}.")))?,
        arch: std::env::consts::ARCH.to_owned(),
        build_user: text("SELF_UPDATE_BUILD_USER"),
        source_repo: text("SELF_UPDATE_REPO").map(std::path::PathBuf::from),
        unique: format!("{}-{nanos}", std::process::id()),
    }
    .run(mode, out)
}

/// `axiom signups notify` and `axiom signups rebuild`. Both are jobs of the
/// tick, off until the operator sets a schedule.
pub(super) fn signups(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    rebuild: bool,
) -> Result<bool> {
    let locks = Locks::open(paths.lock_dir())?;
    let setting = |key: &str| services.config.text(key).map(str::to_owned);
    if rebuild {
        crate::exec::require_tools(PRODUCTION_PATH, &["docker"])?;
        let tick = crate::signups::Tick {
            job: std::env::var("AXIOM_TICK_JOB")
                .ok()
                .filter(|j| !j.is_empty()),
            new_slot: std::env::var("AXIOM_TICK_NEW_SLOT").is_ok_and(|v| v == "1"),
        };
        let compose = setting("SIGNUPS_COMPOSE_FILE");
        with_env(services, paths, clock, |env| {
            let now = || Timestamp::now().as_second();
            crate::signups::rebuild(env, &locks, compose.as_deref(), &tick, &now)
        })?
    } else {
        let directory = setting("SIGNUPS_NOTIFY_DIR");
        with_env(services, paths, clock, |env| {
            crate::signups::notify(env, &locks, directory.as_deref())
        })??;
        Ok(true)
    }
}

/// `axiom diagnose [--print]`: the redacted export (see `crate::diagnose`).
pub(super) fn diagnose(
    services: &Services,
    paths: &Paths,
    owner: OwnerCheck,
    clock: &Clock,
    print: bool,
    out: &mut dyn Write,
) -> Result<()> {
    use crate::diagnose::{self as dg, Section};
    let runner = services.runner.as_ref();
    let text_of = |run: &mut dyn FnMut(&mut Vec<u8>)| {
        let mut buffer = Vec::new();
        run(&mut buffer);
        String::from_utf8_lossy(&buffer).into_owned()
    };
    let status = text_of(&mut |buffer| {
        let _ = status(services, paths, owner, clock, buffer);
        buffer.extend_from_slice(crate::tools::status(&paths.state_dir(), clock.now).as_bytes());
    });
    let schedule_text = text_of(&mut |buffer| {
        let _ = schedule(paths, owner, false, clock, &[], buffer);
    });
    let timeshift_text = text_of(&mut |buffer| {
        let _ = timeshift_command(services, paths, clock, &["status"], buffer);
    });
    let has_docker = has_tool("docker");
    let sections = vec![
        Section {
            title: "Overview",
            limit: 2000,
            text: dg::overview_section(runner, paths, clock.now, env!("CARGO_PKG_VERSION")),
        },
        Section {
            title: "Configuration keys",
            limit: 3500,
            text: dg::config_section(&services.config),
        },
        Section {
            title: "Status",
            limit: 9000,
            text: status,
        },
        Section {
            title: "Schedule and Timeshift",
            limit: 3000,
            text: format!("{schedule_text}\n{timeshift_text}"),
        },
        Section {
            title: "Incidents",
            limit: 5000,
            text: dg::incidents_section(paths),
        },
        Section {
            title: "System",
            limit: 5500,
            text: dg::system_section(runner, paths),
        },
        Section {
            title: "Docker",
            limit: 3500,
            text: dg::docker_section(runner, has_docker),
        },
        Section {
            title: "Log excerpt",
            limit: 9000,
            text: dg::log_section(paths),
        },
    ];
    let own_names: Vec<String> = [&["hostname"][..], &["hostname", "-f"]]
        .into_iter()
        .filter_map(|args| {
            let output = runner
                .run(&crate::exec::Command::new(
                    "hostname",
                    &args[1..],
                    std::time::Duration::from_secs(5),
                ))
                .ok()?;
            output
                .success()
                .then(|| output.combined().trim().to_owned())
        })
        .collect();
    let known = dg::known_values(&services.config, &own_names);
    let body = dg::assemble(&sections, services.logger.redactor(), &known);
    if print {
        writeln!(out, "{body}")
            .map_err(|e| Error::failure(format!("Cannot write the output: {e}.")))?;
        return Ok(());
    }
    let (file, size) = dg::store(paths, &services.logger, clock.now, &body)?;
    writeln!(
        out,
        "Diagnostic export written: {} ({size} bytes)",
        file.display()
    )
    .map_err(|e| Error::failure(format!("Cannot write the output: {e}.")))?;
    Ok(())
}

/// `axiom notify test [info|alert] [TEXT]`: a test message through the
/// real channels. Only Matrix counts as success.
pub(super) fn notify_test(
    services: &Services,
    paths: &Paths,
    level: crate::notify::Level,
    text: &str,
) -> Result<()> {
    use crate::notify::Channel;
    crate::exec::require_tools(PRODUCTION_PATH, &["curl", "jq", "mail", "timeout"])?;
    let http = UreqHttp::new();
    let notifier = notifier(services, paths, &http, &crate::record::Facts::none())?;
    let channel = notifier.notify(level, "AXIOM test message", text, None);
    match channel {
        Channel::Matrix | Channel::Both => {
            services.logger.info("Test message delivered via Matrix.");
            Ok(())
        }
        Channel::Mail => Err(Error::failure(
            "Matrix delivery failed; the test message was sent by e-mail instead.",
        )),
        Channel::Nightly | Channel::None => {
            Err(Error::failure("The test message could not be delivered."))
        }
    }
}

/// `axiom lists validate [--syntax-only]`.
pub(super) fn lists_validate(
    services: &Services,
    paths: &Paths,
    owner: OwnerCheck,
    syntax_only: bool,
) -> Result<()> {
    if !syntax_only {
        super::require_root(owner)?;
    }
    crate::lists::validate(paths, &services.logger, !syntax_only, !syntax_only)
}

/// Logger and lock directory for the commands that run before the
/// configuration exists (`setup`, `config sync`, `config migrate`).
fn bootstrap(paths: &Paths, debug: bool, clock: &Clock) -> Result<(Logger, Locks)> {
    let logger = logger(paths, Redactor::new(), debug, clock);
    Ok((logger, Locks::open(paths.lock_dir())?))
}

/// `axiom setup`.
pub(super) fn setup(
    paths: &Paths,
    owner: OwnerCheck,
    debug: bool,
    clock: &Clock,
    enable_timers: bool,
) -> Result<()> {
    super::require_root(owner)?;
    let (logger, locks) = bootstrap(paths, debug, clock)?;
    crate::setup::setup(paths, &logger, &locks, owner)?;
    if enable_timers {
        crate::exec::require_tools(PRODUCTION_PATH, &["systemctl"])?;
        let runner = SystemRunner::with_path(PRODUCTION_PATH);
        crate::units::enable(&runner, &logger)?;
    }
    Ok(())
}

/// `axiom config sync`.
pub(super) fn config_sync(
    paths: &Paths,
    owner: OwnerCheck,
    debug: bool,
    clock: &Clock,
) -> Result<()> {
    super::require_root(owner)?;
    let (logger, locks) = bootstrap(paths, debug, clock)?;
    crate::setup::config_sync(paths, &logger, &locks, owner)
}

/// `axiom config migrate`.
pub(super) fn config_migrate(
    paths: &Paths,
    owner: OwnerCheck,
    debug: bool,
    clock: &Clock,
) -> Result<()> {
    super::require_root(owner)?;
    let (logger, locks) = bootstrap(paths, debug, clock)?;
    let Some(_maintenance) = locks.maintenance()? else {
        return Err(Error::failure(
            "Another maintenance run is active; try again later.",
        ));
    };
    crate::migrate::run(paths, &logger)
}

/// `axiom check`: prints every problem; failure if there is an error.
pub(super) fn check(services: &Services, paths: &Paths, out: &mut dyn Write) -> Result<()> {
    let missing = |tool: &str| crate::exec::require_tools(PRODUCTION_PATH, &[tool]).is_err();
    let report = crate::setup::check(paths, &services.config, &missing);
    for warning in &report.warnings {
        services.logger.warn(warning);
    }
    if crate::exec::require_tools(PRODUCTION_PATH, &["systemctl"]).is_ok() {
        let runner = SystemRunner::with_path(PRODUCTION_PATH);
        for warning in crate::units::switch_warnings(paths, &runner) {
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
pub(super) fn log_sample(paths: &Paths, since: &str) -> String {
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
