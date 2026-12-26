//! Monitor, health check and `timeshift` runs.

use super::{
    Arc, Clock, Error, Locks, Notifier, NotifySettings, PRODUCTION_PATH, Paths, Result, Services,
    UreqHttp, Write, health, monitor, with_env,
};

/// `axiom monitor run [--dry-run]`.
pub(in crate::cli) fn monitor_run(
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
    let mut notifier = Notifier::new(
        NotifySettings::from_config(&services.config)?,
        &http,
        &services.runner,
        &services.logger,
        paths.undelivered_dir(),
    );
    if let Some(link) = crate::web::link::into(paths) {
        notifier = notifier.with_link(link);
    }
    if let Err(error) =
        monitor::badconfig::keep(paths, &NotifySettings::from_config(&services.config)?)
    {
        services.logger.warn(&format!(
            "Cannot keep the message channel: {}",
            error.message()
        ));
    }
    let hostname = services.config.text("HOSTNAME").unwrap_or_default();
    monitor::badconfig::over(paths, clock.now, hostname, &notifier);
    let locks = Locks::open(paths.lock_dir())?;
    // V-189: first, so that no failing check keeps the nightly message back.
    crate::nightly::report::Reporter {
        paths,
        locks: &locks,
        notify: &notifier,
        logger: &services.logger,
        zone: &clock.zone,
        hostname: services.config.text("HOSTNAME").unwrap_or_default(),
        now: clock.now,
    }
    .step(false);
    // Without Docker there is nothing to inspect, and nothing changes.
    let aio = || {
        if services.config.aio_enabled()
            && crate::exec::require_tools(PRODUCTION_PATH, &["docker"]).is_err()
        {
            return monitor::AioState::Unknown;
        }
        crate::aio::inspect_if(
            services.config.aio_enabled(),
            services.runner.as_ref(),
            &services.logger,
        )
        .state
        .for_monitor()
    };
    let result = monitor::run(&prepared.ctx, &locks, &notifier, &services.logger, &aio);
    monitor::alive::call(
        services.config.text("HEARTBEAT_URL").unwrap_or_default(),
        result.as_ref().ok(),
        &http,
        &services.logger,
    );
    result.map(|_| ())
}

/// V-317: the monitor cannot read the configuration. If that lasts, it says
/// so through the last valid channel.
pub(in crate::cli) fn invalid_config(paths: &Paths, clock: &Clock, debug: bool, error: &Error) {
    if !monitor::badconfig::due(paths, clock.now) {
        return;
    }
    let redactor = crate::redact::Redactor::new();
    let kept = monitor::badconfig::kept(paths);
    if let Some(settings) = &kept {
        redactor.register(&settings.matrix_token);
        redactor.register(&settings.ntfy_token);
    }
    let logger = super::logger(paths, redactor, debug, clock);
    let Some(settings) = kept else {
        logger.warn("The configuration is invalid and no earlier message channel is known.");
        return;
    };
    let hostname = settings.hostname.clone();
    let runner: Arc<dyn crate::exec::Runner> =
        Arc::new(crate::exec::SystemRunner::with_path(PRODUCTION_PATH));
    let http = UreqHttp::new();
    let notifier = Notifier::new(settings, &http, &runner, &logger, paths.undelivered_dir());
    monitor::badconfig::tell(paths, clock.now, &hostname, error.message(), &notifier);
}

/// `axiom aio status`: prints the state and the reason; the answer says
/// whether AIO is ready for maintenance.
pub(in crate::cli) fn aio_status(services: &Services, out: &mut dyn Write) -> Result<bool> {
    let enabled = services.config.aio_enabled();
    if enabled {
        crate::exec::require_tools(PRODUCTION_PATH, &crate::aio::INSPECT_TOOLS)?;
    }
    let found = crate::aio::inspect_if(enabled, services.runner.as_ref(), &services.logger);
    let _ = writeln!(out, "AIO state: {}", found.state);
    let _ = writeln!(out, "{}", found.reason);
    Ok(found.state.ready())
}

/// `axiom web enroll` (V-328): the secret of the codes.
pub(in crate::cli) fn web_enroll(
    services: &Services,
    paths: &Paths,
    anew: bool,
    out: &mut dyn Write,
) -> Result<()> {
    let settings = crate::web::settings_of(paths)?;
    crate::web::gate::enroll(paths, services.runner.as_ref(), &settings, anew, out)
}

/// `axiom web feed` (V-343, V-354): reads no secret; starts `docker logs`
/// only while somebody looks at the logs of a container (V-384).
pub(in crate::cli) fn web_feed(paths: &Paths, clock: &Clock) -> Result<()> {
    let logger = super::logger(paths, crate::redact::Redactor::new(), false, clock);
    let runner = crate::exec::SystemRunner::with_path(PRODUCTION_PATH);
    crate::web::feed::run(paths, &runner, &logger, &clock.zone)
}

/// `axiom web update` (V-324): page and data of the web cockpit.
pub(in crate::cli) fn web_update(services: &Services, paths: &Paths, clock: &Clock) -> Result<()> {
    // V-325: what was asked in the cockpit, with the rights it does not have.
    if crate::web::wish::pending(paths) && crate::web::enabled(paths) {
        with_env(services, paths, clock, crate::web::wish::apply)?;
    }
    web(
        services,
        paths,
        clock,
        "web",
        "Page and data are written.",
        crate::web::update,
    )
}

/// `axiom web space` (V-341): who uses the space.
pub(in crate::cli) fn web_space(services: &Services, paths: &Paths, clock: &Clock) -> Result<()> {
    web(
        services,
        paths,
        clock,
        "web-space",
        "The space is measured.",
        |env| {
            // Reads whole disks: only when nobody else wants them.
            let me = std::process::id().to_string();
            let limit = std::time::Duration::from_secs(10);
            let idle = crate::exec::Command::new("ionice", &["-c", "3", "-p", &me], limit);
            let _ = env.runner.run(&idle);
            crate::web::measure_space(env)
        },
    )
}

/// One job of the cockpit. Off, or while the same one runs, it does nothing.
/// Somebody at a terminal is told which of these it was (V-361); the job of
/// the schedule stays silent.
fn web(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    lock: &str,
    done: &str,
    work: impl FnOnce(&crate::web::Env<'_>) -> Result<()>,
) -> Result<()> {
    let settings = crate::web::settings_of(paths)?;
    let say = |text: &str| {
        if std::io::IsTerminal::is_terminal(&std::io::stdout()) {
            println!("{text}");
        }
    };
    if !settings.enabled {
        say("Nothing done: the web cockpit is off ([web] enabled in config.toml).");
        return Ok(());
    }
    let locks = Locks::open(paths.lock_dir())?;
    let Some(_lock) = locks.acquire(
        lock,
        crate::lock::Mode::Exclusive,
        std::time::Duration::ZERO,
    )?
    else {
        say("Nothing done: the same job is running at the moment.");
        return Ok(());
    };
    // Never in the way of a job that matters.
    let _ = rustix::process::nice(10);
    let history = super::open_history(&services.logger, &paths.history_db());
    work(&crate::web::Env {
        paths,
        runner: services.runner.as_ref(),
        logger: &services.logger,
        history: history.as_ref(),
        settings: &settings,
        hostname: services.config.text("HOSTNAME").unwrap_or_default(),
        now: clock.now,
        zone: &clock.zone,
        fetch: &crate::web::fetch,
    })?;
    say(done);
    Ok(())
}

/// `axiom health run` and `axiom health accept`.
pub(in crate::cli) fn health_run(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    accept: bool,
    out: &mut dyn Write,
) -> Result<()> {
    let database = paths.history_db();
    let history = super::open_history(&services.logger, &database);
    let env = health::Env {
        paths,
        runner: &services.runner,
        logger: &services.logger,
        history: history.as_ref(),
        now: clock.now,
        zone: clock.zone.clone(),
    };
    if accept {
        health::accept(&env, out).map_err(|e| Error::failure(e.to_string()))?;
        // One command for both machines (V-133): the Btrfs counters (V-378)
        // and, on a Pi, the SMART readings of its backup disk.
        crate::monitor::checks::accept_disk_values(paths);
        let _ = writeln!(
            out,
            "The error counters of Btrfs are accepted as they are now."
        );
        if services.config.roles().has(crate::roles::Role::Storage) {
            let _ = writeln!(
                out,
                "The SMART readings of the backup disk are the accepted values now."
            );
        }
        Ok(())
    } else {
        let alerts = health::run(&env);
        services
            .logger
            .info(&format!("Health run finished: {alerts} alert(s)."));
        Ok(())
    }
}

/// `axiom updates run` on the Pi (V-089): the apt block of the server's updates
/// on its own, for a machine without AIO and containers.
/// `axiom versions [--refresh]` (V-093): what runs, what is newest.
pub(in crate::cli) fn versions_command(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    refresh: bool,
    out: &mut dyn Write,
) {
    let loaded = crate::versions::spec::load(paths);
    for problem in &loaded.problems {
        let _ = writeln!(out, "Problem: {problem}");
    }
    if loaded.components.is_empty() {
        let _ = writeln!(
            out,
            "No software is watched: {} has no usable file ('axiom config sync' installs examples).",
            paths.versions_dir().display()
        );
        return;
    }
    let runner = services.runner.as_ref();
    if refresh || crate::versions::due(paths, clock.now) {
        let history = super::open_history(&services.logger, &paths.history_db());
        crate::versions::refresh(
            runner,
            paths,
            &loaded.components,
            clock.now,
            history.as_ref(),
        );
    }
    let rows = crate::versions::rows(runner, paths, &loaded.components, clock.now);
    let _ = write!(out, "{}", crate::versions::table(&rows));
}

pub(in crate::cli) fn apt_command(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    dry: bool,
    out: &mut dyn Write,
) -> Result<()> {
    crate::exec::require_tools(PRODUCTION_PATH, &["apt-get"])?;
    with_env(services, paths, clock, |env| {
        let locks = Locks::open(paths.lock_dir())?;
        let held = locks.maintenance()?.ok_or_else(|| {
            Error::busy("Another AXIOM maintenance run is active; the apt run was not started.")
        })?;
        crate::updates::aptjob::run(env, &held, dry, &|pause| std::thread::sleep(pause), out)
    })?
}

/// `axiom snapshot list|create|rollback NAME [--yes]`: the way back of the
/// system (V-397). Without Btrfs on `/` there is only Timeshift.
pub(in crate::cli) fn snapshot_command(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    words: &[&str],
    out: &mut dyn Write,
) -> Result<()> {
    let Some(root) = crate::btrfs::root_layout(services.runner.as_ref()) else {
        return Err(Error::failure(
            "/ is not the Btrfs subvolume @; here Timeshift is the way back ('axiom timeshift status').",
        ));
    };
    with_env(services, paths, clock, |env| {
        let locks = Locks::open(paths.lock_dir())?;
        let lock = || {
            locks.maintenance()?.ok_or_else(|| {
                Error::busy("Another AXIOM maintenance run is active; nothing was done.")
            })
        };
        match words {
            [] | ["list"] => crate::systemsnap::list(env, &root, out),
            ["create"] => crate::systemsnap::snapshot(env, &root, &lock()?).map(drop),
            ["rollback", name, rest @ ..] => crate::systemsnap::rollback(
                env,
                &root,
                name,
                rest == ["--yes"],
                &mut std::io::stdin().lock(),
                out,
                &lock()?,
            ),
            _ => Err(Error::usage(
                "Usage: axiom snapshot list|create|rollback NAME",
            )),
        }
    })?
}

/// `axiom timeshift snapshot|status|setup [--dry-run|--restore FILE]|remove-incomplete NAME`.
pub(in crate::cli) fn timeshift_command(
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
        RemoveIncomplete(String),
    }
    let usage =
        || Error::usage("Usage: axiom timeshift snapshot|status|setup [--dry-run|--restore FILE]");
    let action = match words {
        ["snapshot"] => Action::Snapshot,
        ["status"] => Action::Status,
        ["setup"] => Action::Setup(SetupMode::Apply),
        ["setup", "--dry-run"] => Action::Setup(SetupMode::DryRun),
        ["setup", "--restore", file] => Action::Setup(SetupMode::Restore(file.into())),
        ["remove-incomplete", name] => Action::RemoveIncomplete((*name).to_owned()),
        _ => return Err(usage()),
    };
    let tools: &[&str] = match action {
        Action::Snapshot => &["timeshift", "jq", "timeout", "find"],
        Action::Setup(_) => &["jq", "diff", "timeshift"],
        Action::Status | Action::RemoveIncomplete(_) => &[],
    };
    // With Btrfs on `/` AXIOM takes the snapshots itself (V-397).
    let btrfs = crate::btrfs::root_layout(services.runner.as_ref());
    if btrfs.is_none() {
        crate::exec::require_tools(PRODUCTION_PATH, tools)?;
    }
    with_env(services, paths, clock, |env| {
        let settings = timeshift::Settings::from_config(&services.config, paths);
        let locks = Locks::open(paths.lock_dir())?;
        let lock = |what: &str| -> Result<crate::lock::MaintenanceLock> {
            locks.maintenance()?.ok_or_else(|| {
                Error::failure(format!(
                    "Another AXIOM maintenance run is active; {what} was not started."
                ))
            })
        };
        if let Some(root) = &btrfs {
            return match action {
                Action::Snapshot => {
                    let held = lock("the system snapshot")?;
                    crate::systemsnap::snapshot(env, root, &held).map(drop)
                }
                Action::Status => crate::systemsnap::list(env, root, out),
                Action::Setup(_) | Action::RemoveIncomplete(_) => Err(Error::failure(
                    "/ is on Btrfs: AXIOM takes the system snapshots itself and Timeshift is not used ('axiom snapshot list').",
                )),
            };
        }
        match action {
            Action::Snapshot => {
                let held = lock("the Timeshift snapshot")?;
                timeshift::snapshot(env, &settings, &held)
            }
            Action::RemoveIncomplete(name) => {
                let held = lock("the removal")?;
                timeshift::remove_incomplete(env, &settings, &name, &held, out)
            }
            Action::Status => {
                let installed = crate::exec::require_tools(PRODUCTION_PATH, &["timeshift"]).is_ok();
                timeshift::status(env, &settings, installed, out)
            }
            Action::Setup(SetupMode::DryRun) => {
                timeshift::setup(env, &settings, &SetupMode::DryRun, None, out)
            }
            Action::Setup(mode) => {
                let held = lock("Timeshift setup")?;
                timeshift::setup(env, &settings, &mode, Some(&held), out)
            }
        }
    })?
}
