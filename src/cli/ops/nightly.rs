//! Tick, schedule, status, boot recovery and the nightly run.

use super::{
    Clock, Error, Locks, OwnerCheck, PRODUCTION_PATH, Paths, Redactor, Result, Services, Timestamp,
    UreqHttp, Write, check_private_dirs, has_tool, health, logger, notifier, silent_logger,
    with_env,
};
use crate::dryrun::Command as DryCommand;

/// `axiom tick [--dry-run]`: called by cron every minute. Exit 1 without a
/// word on failure; the status file and the log say why.
pub(in crate::cli) fn tick(paths: &Paths, clock: &Clock, dry: bool) -> Result<()> {
    use crate::tick::{Mode, SystemSpawner, Tick};
    let logger = silent_logger(paths, clock, "tick");
    let locks = Locks::open(paths.lock_dir())?;
    if !dry {
        maintenance_page(paths, clock, &locks);
    }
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
        owner: OwnerCheck::Root,
    }
    .run(if dry { Mode::DryRun } else { Mode::Run }, &elapsed)
}

/// V-415: the maintenance page survives a restart of the proxy and does not
/// outlive its reason. Only while there is one; a failure waits for the next
/// minute.
fn maintenance_page(paths: &Paths, clock: &Clock, locks: &Locks) {
    if !paths.state_dir().join("maintenance-page").exists() {
        return;
    }
    let Ok(services) = super::services(paths, OwnerCheck::Root, false, clock) else {
        return;
    };
    let busy = locks.is_held("maintenance") || locks.is_held("nightly");
    let _ = with_env(&services, paths, clock, |env| {
        crate::maintenance::sync(env, busy);
    });
}

/// `axiom schedule ...`.
pub(in crate::cli) fn schedule(
    paths: &Paths,
    owner: OwnerCheck,
    debug: bool,
    clock: &Clock,
    words: &[&str],
    style: crate::ui::Style,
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
        style,
    }
    .command(words, out)
}

/// `axiom status`: the whole report is built first, so that a reader that
/// closes the pipe cannot cut it in the middle (exit 141, quietly).
pub(in crate::cli) fn status(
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
        style: crate::ui::Style::PLAIN,
    };
    let report = Status {
        paths,
        runner: services.runner.as_ref(),
        logger: &services.logger,
        now: clock.now,
        zone: clock.zone.clone(),
        has_docker: has_tool("docker"),
        aio: services.config.aio_enabled(),
        roles: services.config.roles(),
        mount: services
            .config
            .text("STORAGE_MOUNT")
            .unwrap_or(crate::pi::MOUNT),
        pull_overdue: services
            .config
            .text("OFFSITE_PULL_OVERDUE_SECONDS")
            .and_then(|v| v.parse().ok())
            .or(Some(259_200)),
    };
    let mut buffer = Vec::new();
    report.report(&schedule, &mut buffer);
    if out.write_all(&buffer).and_then(|()| out.flush()).is_err() {
        return Ok(141);
    }
    Ok(0)
}

/// What the night keeps and checks besides its steps: measurements, storage
/// forecast, monthly figures and the health checks (best effort).
fn archive(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    history: Option<&crate::history::History>,
    notifier: &crate::notify::Notifier<'_>,
) {
    let at = Timestamp::now().as_second();
    if let Some(history) = history {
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
            &crate::borgcheck::configured_repositories(&services.config),
            at,
        );
        let monday = Timestamp::from_second(at)
            .is_ok_and(|t| clock.zone.to_datetime(t).weekday() == jiff::civil::Weekday::Monday);
        crate::history::storage_forecast(history, paths, notifier, at, monday);
        let open: Vec<String> = health::open_findings(paths)
            .into_iter()
            .map(|(_, key, _)| key)
            .collect();
        crate::history::monthly(history, paths, notifier, at, &clock.zone, &open);
    }
    let env = health::Env {
        paths,
        runner: &services.runner,
        logger: &services.logger,
        history,
        now: at,
        zone: clock.zone.clone(),
    };
    let alerts = health::run(&env);
    services
        .logger
        .info(&format!("Health run finished: {alerts} alert(s)."));
}

/// `axiom boot recover`.
pub(in crate::cli) fn boot_recover(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
) -> Result<()> {
    use crate::lists::{self, List};
    use crate::recovery::Recovery;
    use crate::state::RunState;
    crate::exec::require_tools(PRODUCTION_PATH, DryCommand::BootRecover.tools())?;
    let locks = Locks::open(paths.lock_dir())?;
    check_private_dirs(paths)?;
    let compose = lists::entries(paths, &services.logger, List::ManagedCompose, false)?;
    let state = RunState::new(paths.run_marker());
    let nightly_step = std::env::var("AXIOM_NIGHTLY_STEP").is_ok_and(|v| v == "1");
    // V-715: a night that restarted leaves its archive for afterwards; its
    // marker carries the summary of the night and goes once all is verified.
    let marker = paths.planned_reboot_file();
    let of_night = std::fs::read_to_string(&marker)
        .is_ok_and(|m| m.lines().any(|l| l.starts_with("summary=")));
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
            scheduled: std::env::var("AXIOM_TICK_JOB").is_ok_and(|v| !v.is_empty()),
        }
        .run()
    })??;
    if of_night && !marker.exists() {
        let http = UreqHttp::new();
        let notifier = notifier(services, paths, &http, &crate::record::Facts::none())?;
        let history = super::open_history(&services.logger, &paths.history_db());
        archive(services, paths, clock, history.as_ref(), &notifier);
    }
    Ok(())
}

/// `axiom nightly`: the whole night; `Ok(false)` is a failed night whose
/// messages are sent (exit 1 without another word).
pub(in crate::cli) fn nightly_run(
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
    let state = paths.clone();
    let step_notifier = super::notifier(services, paths, &http, &crate::record::Facts::none())?
        .with_alert_sink(move |subject, text| crate::nightly::alerts::add(&state, subject, text));
    let history = super::open_history(&services.logger, &paths.history_db());
    let locks = Locks::open(paths.lock_dir())?;
    let hostname = services
        .config
        .text("HOSTNAME")
        .unwrap_or_default()
        .to_owned();
    let snapshots = crate::btrfs::root_layout(services.runner.as_ref()).is_some();
    let steps = SystemSteps { debug };
    let now = || Timestamp::now().as_second();
    let after = || archive(services, paths, clock, history.as_ref(), &notifier);
    let mut skip = crate::nightly::skipped_steps(services.config.text("NIGHTLY_SKIP"));
    // V-411: the backup step holds AIO's backup then.
    if services.config.aio_own_backup() {
        skip.push("aio-backup".to_owned());
    }
    let status = Nightly {
        paths,
        logger: &services.logger,
        notify: &notifier,
        step_notify: &step_notifier,
        history: history.as_ref(),
        steps: &steps,
        locks: &locks,
        hostname: &hostname,
        snapshots,
        aio: services.config.aio_enabled(),
        skip: &skip,
        maintenance_wait: latest_start_wait(&services.config, clock),
        restart_until: std::env::var("AXIOM_TICK_JOB")
            .is_ok_and(|job| job == "nightly")
            .then(|| {
                services
                    .config
                    .text("NIGHTLY_LATEST_RESTART")
                    .filter(|v| !v.is_empty())
                    .unwrap_or("06:00")
                    .to_owned()
            }),
        zone: clock.zone.clone(),
        clock: &now,
        after: &after,
    }
    .run()?;
    Ok(status != Status::Failed)
}

/// `axiom notify nightly-sample`.
pub(in crate::cli) fn nightly_sample(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
) -> Result<()> {
    use crate::notify::Level;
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
    let expected = notifier.first_channel();
    if channel == expected {
        services.logger.info(&format!(
            "Sample nightly message delivered via {}.",
            expected.title()
        ));
        Ok(())
    } else {
        Err(Error::failure(format!(
            "The sample nightly message was not delivered via {} (channel: {}).",
            expected.title(),
            channel.as_str()
        )))
    }
}

/// How long the night waits for a maintenance run: until `NIGHTLY_LATEST_RESTART`
/// (default 05:00); after that time it does not start (V-133).
fn latest_start_wait(config: &crate::config::Config, clock: &Clock) -> std::time::Duration {
    let text = config
        .text("NIGHTLY_LATEST_RESTART")
        .filter(|v| !v.is_empty())
        .unwrap_or("06:00");
    // V-740: the backup starts however late; a night that starts late still
    // waits two hours.
    wait_until(clock.now, &clock.zone, text).max(std::time::Duration::from_hours(2))
}

/// Seconds from `now` until today's `text` (`HH:MM`); zero once it has
/// passed; an unreadable text counts as 05:00.
fn wait_until(now: i64, zone: &jiff::tz::TimeZone, text: &str) -> std::time::Duration {
    crate::timefmt::clock_today(now, zone, text)
        .or_else(|| crate::timefmt::clock_today(now, zone, "05:00"))
        .map_or(std::time::Duration::ZERO, |at| {
            std::time::Duration::from_secs(u64::try_from(at - now).unwrap_or(0))
        })
}

#[cfg(test)]
mod latest_start_tests {
    use super::wait_until;
    use jiff::tz::TimeZone;
    use std::time::Duration;

    #[test]
    fn the_night_waits_until_the_latest_start_and_not_beyond() {
        let berlin = TimeZone::get("Europe/Berlin").unwrap();
        // 2026-12-10 03:04:01 local.
        let now = 1_796_868_241;
        assert_eq!(
            wait_until(now, &berlin, "05:00"),
            Duration::from_secs(55 * 60 + 59 + 60 * 60)
        );
        assert_eq!(wait_until(now, &berlin, "03:00"), Duration::ZERO);
        // Nonsense falls back to 05:00.
        assert_eq!(
            wait_until(now, &berlin, "later"),
            wait_until(now, &berlin, "05:00")
        );
    }
}
