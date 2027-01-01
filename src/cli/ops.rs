//! Shared helpers of the commands (production services, environment, locks);
//! the commands themselves live in one module per group.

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
use crate::notify::{Notifier, Settings as NotifySettings, UreqHttp};
use crate::paths::Paths;
use crate::redact::Redactor;
use jiff::Timestamp;
use std::io::{IsTerminal, Write};
use std::sync::Arc;

mod monitoring;
pub(super) use monitoring::*;
mod backup;
pub(super) use backup::*;
mod updates;
pub(super) use updates::*;
mod system;
pub(super) use system::*;
mod nightly;
pub(super) use nightly::*;
mod offsite;
pub(super) use offsite::*;
mod tools;
pub(super) use tools::*;
mod install;
pub(super) use install::*;
mod restart;
pub(super) use restart::*;
mod switch;
pub(super) use switch::*;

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
    .with_style(crate::ui::Style::stderr())
}

pub(super) fn services(
    paths: &Paths,
    owner: OwnerCheck,
    debug: bool,
    clock: &Clock,
) -> Result<Services> {
    let redactor = Redactor::new();
    let config = Config::load(paths, owner, &redactor)?;
    crate::output::redact_with(&redactor);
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

/// The production notifier. During a nightly run (facts file present) info
/// messages go into the facts as `message` lines instead of being sent.
pub(super) fn notifier<'a>(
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
    )
    .with_damping(paths.state_dir().join("alert-damping"), || {
        jiff::Timestamp::now().as_second()
    })
    .with_journal({
        let database = paths.history_db();
        move |level, subject, channel| crate::sent::record(&database, level, subject, channel)
    });
    if !facts.active() {
        return Ok(notifier);
    }
    let facts = facts.clone();
    let state = paths.clone();
    let notifier = notifier
        .with_alert_sink(move |subject, text| crate::nightly::alerts::add(&state, subject, text));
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
pub(super) fn with_env<R>(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    job: impl FnOnce(&crate::job::Env<'_>) -> R,
) -> Result<R> {
    let http = UreqHttp::new();
    let facts = crate::record::Facts::from_env(paths);
    let notifier = notifier(services, paths, &http, &facts)?;
    let history = open_history(&services.logger, &paths.history_db());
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
        aio: services.config.aio_enabled(),
    };
    Ok(job(&env))
}

/// Opens the optional event archive. Its failure must not stop maintenance,
/// but must be visible instead of silently disabling history.
pub(super) fn open_history(logger: &Logger, path: &std::path::Path) -> Option<History> {
    match History::open(path) {
        Ok(history) => Some(history),
        Err(error) => {
            logger.warn(&format!(
                "History archive {} is unavailable; maintenance continues without history: {}",
                path.display(),
                error.message()
            ));
            None
        }
    }
}

/// The state and log directories must exist and be private to root.
pub(super) fn check_private_dirs(paths: &Paths) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    for directory in [paths.state_dir(), paths.log_dir()] {
        let shown = directory.display();
        let meta = std::fs::symlink_metadata(&directory)
            .map_err(|_| Error::config(format!("{shown} is missing; run 'axiom setup' first.")))?;
        if meta.file_type().is_symlink() {
            return Err(Error::config(format!("{shown} must not be a symlink.")));
        }
        // Owned by whoever runs AXIOM (root in production): a directory of
        // another user could hold symlinks that root would then follow.
        if meta.uid() != rustix::process::geteuid().as_raw() {
            return Err(Error::config(format!(
                "{shown} must belong to the user running AXIOM."
            )));
        }
        if meta.mode() & 0o077 != 0 {
            return Err(Error::config(format!(
                "{shown} must not be accessible by group or others."
            )));
        }
    }
    Ok(())
}

/// Runs a job that holds the maintenance lock and may leave a run marker:
/// The leave to stop services by hand: the maintenance lock, and no night at
/// work (V-257: between two steps of the night the maintenance lock is free).
/// `done` ends the sentence "nothing was ...".
pub(super) fn stop_proof(locks: &Locks, done: &str) -> Result<crate::lock::MaintenanceLock> {
    let refused = |why: String| {
        crate::notify::note_known_failure();
        Error::failure(why)
    };
    let proof = locks.maintenance()?.ok_or_else(|| {
        refused(format!(
            "Another AXIOM maintenance run is active; nothing was {done}."
        ))
    })?;
    if locks.is_held("nightly") {
        return Err(refused(format!(
            "The nightly run is active; nothing was {done}. Try again when it has ended."
        )));
    }
    Ok(proof)
}

/// concludes the marker if the job failed.
pub(super) fn locked_run<T>(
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
    let Some(proof) = locks.maintenance()? else {
        // Deferred because another maintenance run is active: it resolves
        // itself, so no "failed without an alert" (V-159).
        crate::notify::note_known_failure();
        return Err(Error::failure(deferred));
    };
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

pub(super) fn has_tool(name: &str) -> bool {
    crate::exec::require_tools(PRODUCTION_PATH, &[name]).is_ok()
}

/// The logger of the tick: the log file only, never a word on stderr (cron
/// would mail it).
pub(super) fn silent_logger(paths: &Paths, clock: &Clock, run_prefix: &str) -> Logger {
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

/// Logger and lock directory for the commands that run before the
/// configuration exists (`setup`, `config sync`, `config migrate`).
pub(super) fn bootstrap(paths: &Paths, debug: bool, clock: &Clock) -> Result<(Logger, Locks)> {
    let logger = logger(paths, Redactor::new(), debug, clock);
    Ok((logger, Locks::open(paths.lock_dir())?))
}

/// The safety net of `cli::run` (V-116): a command ended with `code` and
/// sent no alert; this one says so. Without a usable configuration nothing
/// can be sent, then the line stays in the log. The answer says whether
/// somebody received it (V-242).
pub(super) fn unreported_failure(
    paths: &Paths,
    owner: OwnerCheck,
    clock: &Clock,
    command: &str,
    code: u8,
    reason: Option<&str>,
) -> bool {
    let reason = reason.unwrap_or("no error text");
    let Ok(services) = services(paths, owner, false, clock) else {
        return false;
    };
    let text = format!("`axiom {command}` ended with status {code} and sent no alert: {reason}");
    services.logger.error(&text);
    let (level, text) = grade_unreported(paths, clock.now, command, &text);
    let http = UreqHttp::new();
    let Ok(notifier) = notifier(&services, paths, &http, &crate::record::Facts::none()) else {
        return false;
    };
    notifier.notify(level, "AXIOM: a job failed without an alert", &text, None)
        != crate::notify::Channel::None
}

/// V-773: this command ended with a failure; if the cockpit started it, the
/// page and a message say so. `told`: a message went out already.
pub(super) fn cockpit_failure(
    paths: &Paths,
    owner: OwnerCheck,
    clock: &Clock,
    code: u8,
    seen: &[u8],
    told: bool,
) {
    if code == 0 || owner != OwnerCheck::Root {
        return;
    }
    let Some(wish) = crate::web::wish::asked() else {
        return;
    };
    let reason = super::error_text(&String::from_utf8_lossy(seen))
        .or_else(crate::log::last_error)
        .unwrap_or_else(|| format!("it ended with status {code}"));
    let Ok(services) = services(paths, owner, false, clock) else {
        return;
    };
    let http = UreqHttp::new();
    let notifier = (!told)
        .then(|| notifier(&services, paths, &http, &crate::record::Facts::none()).ok())
        .flatten();
    crate::web::wish::failed(
        &wish,
        &reason,
        Timestamp::now().as_second(),
        &services.logger,
        open_history(&services.logger, &paths.history_db()).as_ref(),
        notifier.as_ref().map(|n| n as &dyn crate::notify::Notify),
    );
}

/// What helps with a failure nobody explained.
const UNREPORTED: crate::notify::Why = crate::notify::Why::ActionNeeded("axiom status");

/// Jobs whose silent failure is always an alert (V-166).
const CRITICAL_JOBS: [&str; 6] = ["nightly", "backup", "aio", "snapshot", "updates", "reboot"];

/// A silent failure of a critical job alerts at once; one of the others is
/// an info the first day and an alert from the second day in a row (V-166).
fn grade_unreported(
    paths: &Paths,
    now: i64,
    command: &str,
    text: &str,
) -> (crate::notify::Level, String) {
    let job = command.split_whitespace().next().unwrap_or("");
    if CRITICAL_JOBS.contains(&job) {
        return (crate::notify::Level::Alert(UNREPORTED), text.to_owned());
    }
    crate::streak::level_after(
        paths,
        &format!("silent-failure-{job}"),
        now,
        text,
        2,
        UNREPORTED,
    )
}

#[cfg(test)]
mod grade_tests {
    use super::*;
    use crate::notify::Level;

    #[test]
    fn a_critical_job_alerts_at_once_and_the_others_on_the_second_day() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(dir.path());
        let day = 86_400;
        let t = 20_000 * day + 3 * 3600;
        assert_eq!(
            grade_unreported(&paths, t, "backup run", "x").0,
            Level::Alert(UNREPORTED)
        );
        assert_eq!(grade_unreported(&paths, t, "probe", "x").0, Level::Info);
        assert_eq!(
            grade_unreported(&paths, t + day, "probe", "x").0,
            Level::Alert(UNREPORTED)
        );
    }
}
