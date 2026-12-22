//! The updates (`axiom updates pull|run|simulate|rollback`): apt, Docker and
//! containerd, Nextcloud AIO and the containers (pulled before the backup,
//! restarted after it, see `containers`). The whole plan of a run is
//! installed or nothing is; packages are never removed.

mod aio;
pub mod apt;
mod aptblock;
pub mod aptjob;
pub mod containers;
pub(crate) mod gate;
mod rollback;
mod run;
mod stages;
#[cfg(test)]
mod tests;
mod versions;

use crate::exec::{Command, LogOptions, Output, run_logged, run_or_stop, tail_lines};
use crate::job::Env;
use crate::lock::Locks;
use crate::notify::{Level, Why};
use crate::record::Evidence;
use crate::services::Managed;
use crate::state::RunState;
use apt::Change;
use jiff::Timestamp;
use serde_json::Value;
use std::io::Write;
use std::time::Duration;

pub use gate::wait_for_docker;
pub use rollback::show as show_rollback;

/// What the updates need besides the environment.
#[derive(Clone, Debug, Default)]
pub struct Lists {
    /// Managed Compose files in startup order.
    pub compose: Vec<String>,
    /// Managed Compose files the container updates leave alone
    /// (`updates.exclude`).
    pub excluded: Vec<String>,
    /// URLs that must answer after the updates.
    pub healthchecks: Vec<String>,
    /// Failed systemd units that do not stop the updates
    /// (`updates.ignore_units`, V-199).
    pub ignored_units: Vec<String>,
}

/// The kinds of update a run can do (`updates run --only|--skip`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kinds {
    /// apt and Docker/containerd packages, AIO, `CrowdSec`.
    pub system: bool,
    /// The restart of the containers with the pulled images.
    pub containers: bool,
}

impl Kinds {
    pub const ALL: Self = Self {
        system: true,
        containers: true,
    };

    /// Reads `--only a,b` or `--skip a`; the kinds are `system` and
    /// `containers`.
    ///
    /// # Errors
    /// The usage message.
    pub fn parse(args: &[&str]) -> Result<Self, String> {
        let usage = || "expected --only <kinds> or --skip <kinds>".to_owned();
        let [flag, list] = match args {
            [] => return Ok(Self::ALL),
            [flag, list] => [*flag, *list],
            _ => return Err(usage()),
        };
        let mut named = Self {
            system: false,
            containers: false,
        };
        for word in list.split(',') {
            match word {
                "system" => named.system = true,
                "containers" => named.containers = true,
                other => {
                    return Err(format!(
                        "unknown update kind '{other}' (system, containers)"
                    ));
                }
            }
        }
        match flag {
            "--only" => Ok(named),
            "--skip" if named.system && named.containers => {
                Err("nothing would be left to update".to_owned())
            }
            "--skip" => Ok(Self {
                system: !named.system,
                containers: !named.containers,
            }),
            _ => Err(usage()),
        }
    }
}

/// How far the AIO backup of this run got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AioBackup {
    NotRun,
    /// The AIO Borg repository was busy.
    Blocked,
    Confirmed,
    /// The backup is not confirmed, but AIO is healthy.
    Unconfirmed,
    /// The backup is not confirmed and AIO is not ready.
    Critical,
}

impl AioBackup {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotRun => "not-run",
            Self::Blocked => "blocked",
            Self::Confirmed => "confirmed",
            Self::Unconfirmed => "unconfirmed",
            Self::Critical => "critical",
        }
    }
}

/// Today's local backup, as the marker says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Freshness {
    pub today: bool,
    pub reason: String,
}

/// Reads the text of `last-successful-backup`. A time in the future never
/// counts; "today" is what Docker and containerd updates require.
#[must_use]
pub fn freshness(marker: Option<&str>, now: i64, zone: &jiff::tz::TimeZone) -> Freshness {
    let none = |reason: &str| Freshness {
        today: false,
        reason: reason.to_owned(),
    };
    let Some(text) = marker else {
        return none("No confirmed successful backup is recorded.");
    };
    let stamp = text
        .lines()
        .find_map(|l| l.strip_prefix("timestamp="))
        .filter(|v| (1..=12).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<i64>().ok());
    let Some(stamp) = stamp else {
        return none("The backup success marker has no readable time.");
    };
    if stamp > now {
        return none("The backup success marker timestamp is in the future.");
    }
    let day = |seconds: i64| {
        Timestamp::from_second(seconds)
            .ok()
            .map(|t| t.to_zoned_datetime(zone.clone()).date())
    };
    Freshness {
        today: day(stamp).is_some() && day(stamp) == day(now),
        reason: "A confirmed successful backup is recorded.".to_owned(),
    }
}

/// Everything one run of the updates owns.
pub struct Updates<'a> {
    env: &'a Env<'a>,
    state: &'a RunState,
    locks: &'a Locks,
    lists: &'a Lists,
    /// Seconds since the epoch, read again each time.
    clock: &'a dyn Fn() -> i64,
    sleep: &'a dyn Fn(Duration),
    /// Whether a program is installed (`command -v`).
    has_tool: &'a dyn Fn(&str) -> bool,
    managed: Managed<'a>,
    rollback: rollback::Rollback<'a>,
    /// Problems of cleanups; they turn the final info into an alert.
    warnings: Vec<String>,
    aio_status: AioBackup,
    aio_reason: String,
    /// The last AIO state seen, for evidence files.
    aio_seen: String,
    changes: Vec<Change>,
    containers_updated: u32,
    kinds: Kinds,
    /// The policy allowed removals that the plan itself replaces.
    removals_allowed: bool,
    crowdsec_reason: String,
    /// This run holds the marker on disk.
    marker: bool,
    hostname: String,
    /// AIO was stopped by this run and not yet confirmed started again.
    aio_stopped: bool,
    /// The outcome of the package transaction, as the reports tell it.
    apply_reason: String,
    /// The AIO repository lock during a Docker transaction; it is held
    /// until the recovery is done.
    docker_lock: Option<crate::lock::Lock>,
}

impl<'a> Updates<'a> {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        env: &'a Env<'a>,
        state: &'a RunState,
        locks: &'a Locks,
        lists: &'a Lists,
        clock: &'a dyn Fn() -> i64,
        sleep: &'a dyn Fn(Duration),
        has_tool: &'a dyn Fn(&str) -> bool,
        hostname: &str,
    ) -> Self {
        Self {
            env,
            state,
            locks,
            lists,
            clock,
            sleep,
            has_tool,
            managed: Managed::new(env, state, &lists.compose, sleep),
            rollback: rollback::Rollback::new(env),
            warnings: Vec::new(),
            aio_status: AioBackup::NotRun,
            aio_reason: "AIO backup has not been attempted.".to_owned(),
            aio_seen: "unknown".to_owned(),
            changes: Vec::new(),
            containers_updated: 0,
            kinds: Kinds::ALL,
            removals_allowed: false,
            crowdsec_reason: "CrowdSec hub maintenance has not been attempted.".to_owned(),
            marker: false,
            hostname: hostname.to_owned(),
            aio_stopped: false,
            apply_reason: "The update was not authorized by the policy.".to_owned(),
            docker_lock: None,
        }
    }

    /// Limits the run to some kinds of update.
    #[must_use]
    pub fn with_kinds(mut self, kinds: Kinds) -> Self {
        self.kinds = kinds;
        self
    }

    fn run_id(&self) -> &str {
        self.env.logger.run_id().as_str()
    }

    fn phase(&self, phase: &str) {
        if let Err(error) = self.state.set_phase(self.run_id(), phase) {
            self.env.logger.warn(&format!(
                "Cannot record the phase {phase}: {}",
                error.message()
            ));
        }
    }

    fn history(&self, kind: &str, fields: &[(&str, Value)]) {
        if let Some(history) = self.env.history {
            history.record(self.env.logger, self.env.now, kind, None, fields);
        }
    }

    fn command(&self, limit: Duration, program: &str, args: &[&str]) -> Output {
        let command = Command::new(program, args, limit);
        run_or_stop(
            self.env.runner,
            self.env.logger,
            &command,
            LogOptions::default(),
        )
    }

    fn gate_context(&self) -> gate::Context<'_> {
        gate::Context {
            state: self.state,
            run_active: self.marker,
            services_stopped: self.managed.stopped(),
            ignored_units: &self.lists.ignored_units,
        }
    }

    fn check_health(&self) -> gate::Health {
        gate::check(self.env, &self.gate_context())
    }

    fn settled(&self) -> gate::Health {
        gate::settled(self.env, &self.gate_context(), self.sleep)
    }

    fn marker_text(&self) -> Option<String> {
        let file = self.env.paths.backup_success_file();
        let regular = std::fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file());
        if regular {
            std::fs::read_to_string(&file).ok()
        } else {
            None
        }
    }

    fn freshness(&self) -> Freshness {
        freshness(
            self.marker_text().as_deref(),
            (self.clock)(),
            &self.env.zone,
        )
    }

    fn backup_today(&self) -> bool {
        self.freshness().today
    }

    fn aio_confirmed(&self) -> bool {
        self.aio_status == AioBackup::Confirmed
    }

    fn add_warning(&mut self, text: &str) {
        self.env.logger.warn(text);
        self.warnings.push(text.to_owned());
    }

    /// An update incident with an evidence file: the state of the package
    /// system and the end of the apt log are what is needed afterwards.
    fn incident(&self, reason: &str) {
        let env = self.env;
        let recorder = env.recorder();
        let mut evidence = Evidence::begin(reason, self.run_id());
        let phase = self.state.read().ok().flatten().map(|m| m.phase);
        evidence.add_system_state(env.runner, phase.as_deref(), &[]);
        evidence.add_text("AIO state", &self.aio_seen);
        evidence.add_command(
            env.runner,
            "dpkg --audit",
            Duration::from_secs(30),
            &["dpkg", "--audit"],
        );
        let log = env.paths.root().join("var/log/apt/term.log");
        let regular = std::fs::symlink_metadata(&log).is_ok_and(|m| m.file_type().is_file());
        match std::fs::read_to_string(&log) {
            Ok(text) if regular => {
                evidence.add_text("apt terminal log (last 100 lines)", &tail_lines(&text, 100));
            }
            _ => evidence.add_text("apt terminal log", "(not readable)"),
        }
        let file = recorder.keep_evidence("updates", evidence);
        let details = file.map(|f| format!("evidence: {}", f.display()));
        recorder.note_incident("updates", reason, details.as_deref());
    }

    /// Reports a failed stage: incident and alert; the run marker stays for
    /// the recovery.
    ///
    /// `settled` is what the caller found out about the world (V-205): with
    /// `true` nothing is left to recover, the marker ends as
    /// `failed-recovered` and the later steps of the night run.
    fn abort(
        &self,
        title: &str,
        detail: &str,
        message: &str,
        settled: bool,
        why: Why,
    ) -> crate::job::RunFailure {
        self.incident(&format!("{title}: {detail}"));
        let marker = if settled {
            "Nothing is left to recover."
        } else {
            "The run marker is retained for recovery."
        };
        self.env.notify.notify(
            Level::Alert(why),
            title,
            &format!("{detail} {marker}"),
            None,
        );
        crate::job::RunFailure {
            error: crate::error::Error::failure(message),
            safe: settled,
        }
    }

    /// Whether the world needs no recovery: AIO runs and the system is
    /// healthy (read now, not assumed).
    pub(super) fn world_is_settled(&self) -> bool {
        self.control().is_running() && self.check_health().healthy
    }
}

/// `axiom updates check` (V-033): the preconditions of an update run, one
/// line each, without any effect. Fails (exit 1) if one of them fails; the
/// backup of today is only a note because the nightly run takes it before
/// the updates.
///
/// # Errors
/// A failure if a precondition fails or the output cannot be written.
pub fn check(env: &Env<'_>, out: &mut dyn Write) -> crate::error::Result<()> {
    let mut failed = 0;
    let mut line = |status: &str, name: &str, detail: &str| {
        let mark = match status {
            "ok" => crate::ui::Mark::Ok,
            "fail" => crate::ui::Mark::Fail,
            _ => crate::ui::Mark::Note,
        };
        let _ = writeln!(out, "{}", crate::ui::mark_line(mark, name, detail));
        if mark == crate::ui::Mark::Fail {
            failed += 1;
        }
    };
    let docker = Command::new("docker", &["info"], Duration::from_mins(1));
    let reachable = run_logged(env.runner, env.logger, &docker, LogOptions::default())
        .is_ok_and(|o| o.success());
    if reachable {
        line("ok", "docker", "the daemon answers");
    } else {
        line("fail", "docker", "the daemon does not answer");
    }
    if reachable {
        let compose = Command::new("docker", &["compose", "version"], Duration::from_secs(30));
        if run_logged(env.runner, env.logger, &compose, LogOptions::default())
            .is_ok_and(|o| o.success())
        {
            line("ok", "compose", "docker compose is available");
        } else {
            line("fail", "compose", "docker compose does not answer");
        }
        let gone = rollback::missing_old_images(env);
        if gone.is_empty() {
            line("ok", "rollback", "every recorded old image is kept");
        } else {
            line(
                "fail",
                "rollback",
                &format!("the old image is gone for: {}", gone.join(", ")),
            );
        }
    } else {
        line("fail", "compose", "not checked (Docker is not reachable)");
    }
    let marker = {
        let file = env.paths.backup_success_file();
        let regular = std::fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file());
        if regular {
            std::fs::read_to_string(&file).ok()
        } else {
            None
        }
    };
    let fresh = freshness(marker.as_deref(), env.now, &env.zone);
    if fresh.today {
        line("ok", "backup", "a successful backup from today is recorded");
    } else {
        line(
            "note",
            "backup",
            &format!(
                "{} (the nightly run takes it before the updates)",
                fresh.reason
            ),
        );
    }
    if failed == 0 {
        Ok(())
    } else {
        Err(crate::error::Error::failure(format!(
            "{failed} precondition(s) of the updates are not met."
        )))
    }
}

/// `axiom updates simulate`: what apt would do, without installing and
/// without a decision.
///
/// # Errors
/// The simulation failed or could not be parsed.
pub fn simulate(env: &Env<'_>, out: &mut dyn Write) -> crate::error::Result<()> {
    let command = Command::new("apt-get", &["-s", "dist-upgrade"], Duration::from_mins(10));
    let output = run_or_stop(env.runner, env.logger, &command, LogOptions::default());
    let status = output.code().unwrap_or(99);
    if status != 0 {
        return Err(crate::error::Error::failure(format!(
            "apt update simulation failed: apt-get simulation failed with exit status {status}."
        )));
    }
    let plan = apt::parse_simulation(&output.combined()).map_err(|reason| {
        crate::error::Error::failure(format!("apt update simulation failed: {reason}"))
    })?;
    let marker = {
        let file = env.paths.backup_success_file();
        let regular = std::fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file());
        if regular {
            std::fs::read_to_string(&file).ok()
        } else {
            None
        }
    };
    let fresh = freshness(marker.as_deref(), env.now, &env.zone);
    let yes = |value: bool| if value { "yes" } else { "no" };
    let list = |items: &[String]| {
        if items.is_empty() {
            "none".to_owned()
        } else {
            items.join(" ")
        }
    };
    let _ = writeln!(out, "APT simulation: {}", plan.reason());
    let _ = writeln!(
        out,
        "APT index refresh: apt package indexes have not been refreshed during this run."
    );
    let _ = writeln!(out, "Package changes: {}", yes(plan.any));
    let _ = writeln!(
        out,
        "Confirmed backup today (needed only for Docker/containerd): {}",
        yes(fresh.today)
    );
    let _ = writeln!(out, "Backup freshness: {}", fresh.reason);
    let _ = writeln!(
        out,
        "Policy decision: not evaluated (verified critical-error and Docker/AIO quiescence states are not supplied by this diagnostic command)."
    );
    let _ = writeln!(out, "Docker/containerd: {}", list(&plan.docker));
    let _ = writeln!(out, "Removals: {}", list(&plan.removals));
    let _ = writeln!(
        out,
        "Note: This classifies the current apt cache; it does not authorize installation."
    );
    Ok(())
}
