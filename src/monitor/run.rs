//! One monitor run: quiet periods, checks, evaluation, report.

use super::checks::{self, Ctx, RunKind};
use super::state::{Reporter, record_alive, state_file};
use super::{Evaluation, Store};
use crate::error::Result;
use crate::fsutil;
use crate::lock::{Locks, Mode};
use crate::log::Logger;
use crate::notify::Notify;
use std::fs;
use std::sync::Arc;
use std::time::Duration;

/// Seconds after boot without any check.
const BOOT_GRACE: i64 = 600;
/// AIO "busy"/"restore" silences the monitor for at most 8 h.
const AIO_QUIET_MAX: i64 = 28_800;

/// What the AIO inspection found (the inspection itself is not part of the
/// monitor; the run asks for it only when it needs it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AioState {
    Busy,
    Restore,
    /// The inspection failed or was ambiguous.
    Unknown,
    /// Idle, unhealthy, degraded or not installed.
    Other,
}

/// Why the monitor does not run every check now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Quiet {
    /// The operator's hold or the boot: nothing is checked.
    All(String),
    /// Maintenance (a run, AIO busy, the minutes after it) stops services on
    /// purpose; only the checks that do not depend on them run (V-189).
    Maintenance(String),
}

impl Quiet {
    /// The reason in words.
    #[must_use]
    pub fn reason(&self) -> &str {
        match self {
            Self::All(reason) | Self::Maintenance(reason) => reason,
        }
    }
}

/// How a run ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Another monitor run holds the lock.
    Skipped,
    /// The monitor stayed quiet on purpose (reason given).
    Quiet(String),
    /// Maintenance is under way: the checks that do not depend on the
    /// stopped services ran (reason given).
    Focused(String, Evaluation),
    /// The checks ran.
    Checked(Evaluation),
}

fn touch_maintenance(ctx: &Ctx, logger: &Logger) {
    let path = state_file(&ctx.paths, "monitor-maintenance-seen");
    if fs::File::create(&path).is_err() {
        logger.warn("Cannot record the maintenance time.");
    }
}

/// `Some(reason)` if the monitor must not run every check now.
#[must_use]
pub fn quiet_reason(ctx: &Ctx, aio: &dyn Fn() -> AioState, logger: &Logger) -> Option<Quiet> {
    let hold = state_file(&ctx.paths, "monitor-hold");
    if let Some(until) = crate::kv::epoch(&hold, "until") {
        if until > ctx.now {
            return Some(Quiet::All(format!(
                "on hold until {}",
                crate::timefmt::format_epoch(until, &ctx.zone, "%F %T")
            )));
        }
        let _ = fs::remove_file(&hold);
    }
    let uptime = fs::read_to_string(ctx.paths.proc_dir().join("uptime"))
        .ok()
        .and_then(|t| t.split_whitespace().next().map(str::to_owned))
        .and_then(|u| u.split('.').next().and_then(|s| s.parse::<i64>().ok()));
    if uptime.is_some_and(|u| u < BOOT_GRACE) {
        return Some(Quiet::All("grace period after boot".to_owned()));
    }
    let marker = checks::inspect_run_marker(ctx);
    // A run beyond the long-run limit no longer silences the monitor, so that
    // `run:duration` can report it.
    // V-165: unless borg is still reading (a one-off large change of the data):
    // the services of the group being saved are stopped on purpose meanwhile.
    let too_long = marker.started > 0
        && ctx.now - marker.started > ctx.options.long_run_limit
        && !(ctx.now - marker.started <= checks::HARD_RUN_LIMIT && checks::borg_is_reading(ctx));
    if marker.kind == RunKind::Active && !too_long {
        touch_maintenance(ctx, logger);
        return Some(Quiet::Maintenance(format!(
            "a maintenance run is active ({})",
            marker.detail
        )));
    }
    let aio_file = state_file(&ctx.paths, "monitor-aio-quiet-since");
    // Inspected only now: hold, boot grace and an active run silence first.
    let aio = aio();
    match aio {
        AioState::Busy | AioState::Restore => {
            let name = if aio == AioState::Busy {
                "busy"
            } else {
                "restore"
            };
            let since = crate::kv::epoch(&aio_file, "since")
                .filter(|s| *s <= ctx.now)
                .unwrap_or_else(|| {
                    if fsutil::write_atomic(
                        &aio_file,
                        format!("since={}\n", ctx.now).as_bytes(),
                        0o600,
                    )
                    .is_err()
                    {
                        logger.warn("Cannot record the start of the AIO busy period.");
                    }
                    ctx.now
                });
            if ctx.now - since <= AIO_QUIET_MAX {
                touch_maintenance(ctx, logger);
                return Some(Quiet::Maintenance(format!("Nextcloud AIO reports {name}")));
            }
            logger.warn(&format!(
                "AIO has reported {name} for more than {} hours; the monitor checks again.",
                AIO_QUIET_MAX / 3600
            ));
        }
        AioState::Unknown => {}
        AioState::Other => {
            let _ = fs::remove_file(&aio_file);
        }
    }
    let seen = state_file(&ctx.paths, "monitor-maintenance-seen");
    let grace = i64::try_from(ctx.settings.maint_grace_minutes * 60).unwrap_or(0);
    let modified = checks::file_epoch(&seen).unwrap_or(0);
    (seen.is_file() && ctx.now - modified < grace)
        .then(|| Quiet::Maintenance("grace period after maintenance".to_owned()))
}

/// When the monitor ran for the first time (recorded once).
fn first_run(ctx: &Ctx, logger: &Logger) -> i64 {
    let file = state_file(&ctx.paths, "monitor-first-run");
    if let Some(since) = crate::kv::epoch(&file, "since") {
        return since.min(ctx.now);
    }
    if fsutil::write_atomic(&file, format!("since={}\n", ctx.now).as_bytes(), 0o600).is_err() {
        logger.warn("Cannot record the first monitor run.");
    }
    ctx.now
}

/// A full monitor run: lock, heartbeat, quiet check, checks, report, state.
///
/// # Errors
/// Failure if the lock directory or the state file cannot be written.
pub fn run(
    ctx: &Arc<Ctx>,
    locks: &Locks,
    notify: &dyn Notify,
    logger: &Logger,
    aio: &dyn Fn() -> AioState,
) -> Result<Outcome> {
    let Some(_lock) = locks.acquire("monitor", Mode::Exclusive, Duration::ZERO)? else {
        logger.info("Another monitor run is active; this one is skipped.");
        return Ok(Outcome::Skipped);
    };
    fsutil::create_private_dir(&ctx.paths.run_dir())?;
    if fsutil::write_atomic(
        &ctx.paths.run_dir().join("monitor-heartbeat"),
        format!("started={}\n", ctx.now).as_bytes(),
        0o600,
    )
    .is_err()
    {
        logger.warn("Cannot write the monitor heartbeat.");
    }
    let quiet = quiet_reason(ctx, aio, logger);
    if let Some(reason) = quiet.as_ref().map(Quiet::reason) {
        logger.info(&format!("The monitor stays quiet: {reason}."));
        // Maintenance stops AIO on purpose: a clock of "AIO is down" from
        // before it must not count afterwards (V-179).
        let _ = fs::remove_file(state_file(&ctx.paths, "aio-core-down"));
    }
    if let Some(Quiet::All(reason)) = quiet {
        // A deliberate pause is not a failure.
        record_alive(&ctx.paths, logger, ctx.now);
        return Ok(Outcome::Quiet(reason));
    }
    // V-189: during maintenance only what the stopped services do not
    // explain is checked: space, RAID, SMART, systemd, the message chain.
    let focused = matches!(quiet, Some(Quiet::Maintenance(_)));
    super::awaited::note(&ctx.paths, logger, ctx.now);
    let mut results = if focused {
        checks::collect_independent(ctx)
    } else {
        checks::collect(ctx)
    };
    results.extend(checks::standing(ctx, focused));
    let first_run = first_run(ctx, logger);
    let graced = checks::apply_fresh_grace(&mut results, first_run, ctx.now);
    if graced > 0 {
        logger.info(&format!(
            "{graced} check(s) report that something has not run yet; the first days after the installation they pass."
        ));
    }
    let store_path = state_file(&ctx.paths, "monitor-state.tsv");
    let (mut store, malformed) = Store::try_load(&store_path).map_err(|e| {
        crate::error::Error::failure(format!(
            "The monitor state file {} cannot be read ({e}); it is left as it is.",
            store_path.display()
        ))
    })?;
    for _ in 0..malformed {
        logger.warn("The monitor state contains a malformed line; it is ignored.");
    }
    checks::close_ended(&mut results, store.entries().keys().cloned());
    // During maintenance most checks do not run: their keys are not gone.
    if !focused {
        for key in checks::vanished(&results, store.entries().keys().cloned()) {
            logger.info(&format!(
                "The check {key} no longer exists; its open problem is closed."
            ));
            store.forget(&key);
        }
    }
    let redactor = logger.redactor();
    let mut evaluation = store.evaluate(&results, &ctx.settings, ctx.now, &|t| redactor.apply(t));
    super::muted::Muted::apply(&ctx.paths, &mut store, &mut evaluation, ctx.now);
    Reporter {
        paths: &ctx.paths,
        notify,
        logger,
        hostname: &ctx.options.hostname,
        zone: &ctx.zone,
        now: ctx.now,
    }
    .report(&mut store, &evaluation);
    store.save(&store_path)?;
    record_alive(&ctx.paths, logger, ctx.now);
    // What no channel accepted earlier goes out again now that one works;
    // last, because it may take a while and the state must be safe (V-239).
    if super::undelivered::resend(&ctx.paths, notify, logger) == 0 {
        // The channels are up again: a new message need not wait.
        let _ = std::fs::remove_file(ctx.paths.state_dir().join("monitor-delivery-failed"));
    }
    super::undelivered::catch_up(&ctx.paths, notify, logger);
    logger.debug(&format!(
        "Monitor run finished: {} new, {} repeated, {} recovered.",
        evaluation.new.len(),
        evaluation.remind.len(),
        evaluation.recovered.len()
    ));
    Ok(match quiet {
        Some(quiet) => Outcome::Focused(quiet.reason().to_owned(), evaluation),
        None => Outcome::Checked(evaluation),
    })
}

/// Everything the settings and files contribute to a run.
pub struct Prepared {
    pub ctx: Arc<Ctx>,
    /// Warnings about out-of-range settings.
    pub warnings: Vec<String>,
}

/// Reads settings, list and archive and builds the check context.
#[must_use]
pub fn prepare(
    paths: &crate::paths::Paths,
    config: &crate::config::Config,
    runner: Arc<dyn crate::exec::Runner>,
    zone: &jiff::tz::TimeZone,
    now: i64,
    started_by_tick: bool,
) -> Prepared {
    let (mut settings, bad) = super::Settings::from_config(config);
    let mut warnings: Vec<String> = bad.iter().map(super::Settings::warning).collect();
    let list = super::MonitorList::from_config(&crate::lists::config_file(paths));
    let mut options = super::checks::Options::from_config(config);
    if !options.has_services() {
        settings.rest_remind_hours = 7 * 24;
    }
    let database = paths.history_db();
    match std::fs::symlink_metadata(&database) {
        Ok(meta) if meta.file_type().is_file() => match crate::history::History::open(&database) {
            Ok(history) => {
                options.long_run_limit = crate::history::runtime_limit(
                    &history,
                    now,
                    i64::try_from(settings.runtime_factor).unwrap_or(3),
                    i64::try_from(settings.runtime_margin_minutes).unwrap_or(120),
                    options.long_run_limit,
                );
            }
            Err(error) => warnings.push(format!(
                "History archive {} is unavailable for the monitor runtime estimate: {}",
                database.display(),
                error.message()
            )),
        },
        Ok(_) => warnings.push(format!(
            "History archive {} is not a regular file; the monitor uses its configured runtime limit.",
            database.display()
        )),
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => warnings.push(format!(
            "History archive {} cannot be inspected; the monitor uses its configured runtime limit: {error}",
            database.display()
        )),
        Err(_) => {}
    }
    Prepared {
        ctx: Arc::new(Ctx {
            paths: paths.clone(),
            runner,
            settings,
            list,
            options,
            zone: zone.clone(),
            now,
            started_by_tick,
            deadline: checks::JOB_DEADLINE,
            asked: std::sync::Mutex::default(),
        }),
        warnings,
    }
}

/// The result of a dry run: the listing and the warnings about settings.
#[derive(Debug)]
pub struct DryRun {
    pub lines: Vec<String>,
    pub warnings: Vec<String>,
}

/// Runs every check and lists the results; changes nothing.
#[must_use]
pub fn dry_run(prepared: &Prepared) -> DryRun {
    DryRun {
        lines: checks::dry_run_lines(&checks::collect(&prepared.ctx)),
        warnings: prepared.warnings.clone(),
    }
}
