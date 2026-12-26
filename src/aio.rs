//! Nextcloud AIO: read-only state inspection and waiting for an idle state.
//!
//! AXIOM never starts or stops AIO containers itself; the executing parts
//! only use the documented `/daily-backup.sh` of the mastercontainer.
//! Every unclear answer counts as "not safe" (fail closed).

use crate::error::{Error, Result};
use crate::exec::{Command, Runner};
use crate::log::Logger;
use regex::Regex;
use std::fmt;
use std::time::Duration;

pub mod control;
pub mod kept;
#[cfg(test)]
pub(crate) mod tests;

const MASTER: &str = "nextcloud-aio-mastercontainer";
const CONFIG_JSON: &str = "/mnt/docker-aio-config/data/configuration.json";
const BACKUP_MARKER: &str = "/mnt/docker-aio-config/data/daily_backup_running";
/// The reason of [`State::Off`], and of a command that needs AIO.
pub const SWITCHED_OFF: &str = "Nextcloud AIO is switched off (AIO_ENABLED = false).";
const PROBE_LIMIT: Duration = Duration::from_secs(15);
const OCC_LIMIT: Duration = Duration::from_secs(30);

/// Seconds after which a long wait is mentioned, and the gap between notes.
const WAIT_NOTE_AFTER: Duration = Duration::from_secs(30);
const WAIT_NOTE_EVERY: Duration = Duration::from_mins(5);

/// The classified state of AIO.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Unavailable,
    Unknown,
    Restore,
    Unconfigured,
    Busy,
    Stopped,
    Unhealthy,
    Degraded,
    Idle,
    /// `AIO_ENABLED = false`: this machine has no AIO (V-298).
    Off,
}

impl State {
    /// The word shown to the operator and in messages.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unavailable => "unavailable",
            Self::Unknown => "unknown",
            Self::Restore => "restore",
            Self::Unconfigured => "unconfigured",
            Self::Busy => "busy",
            Self::Stopped => "stopped",
            Self::Unhealthy => "unhealthy",
            Self::Degraded => "degraded",
            Self::Idle => "idle",
            Self::Off => "off",
        }
    }

    /// Maintenance may proceed: idle, degraded in a non-core container, or
    /// no AIO on this machine.
    #[must_use]
    pub fn ready(self) -> bool {
        matches!(self, Self::Idle | Self::Degraded | Self::Off)
    }
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A state with the reason for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inspection {
    pub state: State,
    pub reason: String,
}

/// Answer of a yes/no probe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tri {
    Yes,
    No,
    Unknown,
}

/// Health of the Apache container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Health {
    Unknown,
    Other(String),
}

impl Health {
    fn is(&self, word: &str) -> bool {
        matches!(self, Self::Other(w) if w == word)
    }
}

/// Everything one inspection collected: one flag per probe.
#[derive(Clone, Debug)]
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct Facts {
    pub master_running: Tri,
    pub configured: bool,
    pub restore: bool,
    pub marker: bool,
    pub borg_running: bool,
    pub starting: bool,
    pub maintenance: bool,
    pub nextcloud_running: bool,
    pub apache: Health,
    pub service_unhealthy: bool,
    pub core_unhealthy: bool,
    pub complete: bool,
}

impl Default for Facts {
    fn default() -> Self {
        Self {
            master_running: Tri::Unknown,
            configured: false,
            restore: false,
            marker: false,
            borg_running: false,
            starting: false,
            maintenance: false,
            nextcloud_running: false,
            apache: Health::Unknown,
            service_unhealthy: false,
            core_unhealthy: false,
            complete: true,
        }
    }
}

fn verdict(state: State, reason: &str) -> Inspection {
    Inspection {
        state,
        reason: reason.to_owned(),
    }
}

/// Classifies collected facts; the first matching rule wins.
pub(crate) fn classify(f: &Facts) -> Inspection {
    let busy = f.marker || f.borg_running || f.starting || f.maintenance || f.apache.is("starting");
    let base = if f.master_running == Tri::No {
        verdict(
            State::Unavailable,
            "The AIO mastercontainer is not running.",
        )
    } else if f.master_running != Tri::Yes || !f.complete {
        verdict(
            State::Unknown,
            "One or more AIO state checks failed; treating AIO as unavailable for maintenance.",
        )
    } else if f.restore {
        verdict(State::Restore, "An AIO Borg restore is active.")
    } else if !f.configured {
        verdict(
            State::Unconfigured,
            "AIO initial setup has not been completed.",
        )
    } else if busy {
        verdict(
            State::Busy,
            "AIO backup, startup, health transition, or maintenance activity is in progress.",
        )
    } else if !f.nextcloud_running {
        verdict(
            State::Stopped,
            "AIO is configured, but its Nextcloud service container is not running.",
        )
    } else if f.apache.is("unhealthy") {
        verdict(
            State::Unhealthy,
            "The AIO Apache service reports an unhealthy state.",
        )
    } else if !f.apache.is("healthy") {
        verdict(
            State::Unknown,
            "The AIO Apache service health state could not be confirmed.",
        )
    } else {
        verdict(
            State::Idle,
            "AIO is configured, Nextcloud is running, Apache is healthy, and no maintenance signal was detected.",
        )
    };
    if base.state != State::Idle {
        base
    } else if f.core_unhealthy {
        verdict(
            State::Unhealthy,
            "The AIO Nextcloud or Apache container reports an unhealthy state.",
        )
    } else if f.service_unhealthy {
        verdict(
            State::Degraded,
            "An AIO service container other than Nextcloud and Apache reports an unhealthy state; the core containers are healthy.",
        )
    } else {
        base
    }
}

/// A service container other than the AIO core (mastercontainer, Nextcloud,
/// Apache). It may be unhealthy or restarting without affecting the
/// service, so it only degrades AIO and never blocks maintenance.
pub(crate) fn is_noncore_service(name: &str) -> bool {
    name.starts_with("nextcloud-aio-")
        && !matches!(
            name,
            "nextcloud-aio-mastercontainer" | "nextcloud-aio-nextcloud" | "nextcloud-aio-apache"
        )
}

/// The result of one probe command.
enum Probe {
    /// Exit 0 (with the output).
    Ok(String),
    /// Exit status 1: the expected "no" of `test` and `grep`.
    No,
    /// Any other result, a timeout, or a program that cannot start.
    Failed,
}

fn probe(runner: &dyn Runner, limit: Duration, args: &[&str], no_is_expected: bool) -> Probe {
    match runner.run(&Command::new("docker", args, limit)) {
        Ok(out) if out.success() => Probe::Ok(out.stdout),
        Ok(out) if no_is_expected && out.code() == Some(1) => Probe::No,
        _ => Probe::Failed,
    }
}

/// V-142: the days the retention policy of the AIO mastercontainer keeps
/// every archive, from its environment (`BORG_RETENTION_POLICY`; without it
/// AIO keeps 7 days, then weekly and monthly ones). `None`: no
/// `--keep-within` at all.
#[must_use]
pub fn keep_within_days(container_env: &str) -> Option<u32> {
    let policy = container_env
        .lines()
        .find_map(|l| l.strip_prefix("BORG_RETENTION_POLICY="))
        .unwrap_or("--keep-within=7d");
    policy.split_whitespace().find_map(|word| {
        let value = word.strip_prefix("--keep-within=")?;
        let (number, unit) = value.split_at(value.len().checked_sub(1)?);
        let number: u32 = number.parse().ok()?;
        match unit {
            "H" => Some(number / 24),
            "d" => Some(number),
            "w" => number.checked_mul(7),
            "m" => number.checked_mul(31),
            "y" => number.checked_mul(366),
            _ => None,
        }
    })
}

/// V-142: AIO only adds archives and neither prunes nor compacts
/// (`BORG_APPEND_ONLY=true` of the mastercontainer): AXIOM alone decides what
/// is kept.
#[must_use]
pub fn append_only(container_env: &str) -> bool {
    container_env
        .lines()
        .find_map(|l| l.strip_prefix("BORG_APPEND_ONLY="))
        .is_some_and(|v| v.trim() == "true")
}

/// V-142 for `axiom check`: a warning if AIO's own pruning keeps less than
/// AXIOM's rule (`need_days`), so that it would delete archives before
/// AXIOM may. Nothing if the mastercontainer cannot be inspected.
#[must_use]
pub fn retention_warning(runner: &dyn Runner, need_days: u32) -> Option<String> {
    let Probe::Ok(env) = probe(
        runner,
        PROBE_LIMIT,
        &[
            "inspect",
            "--format",
            "{{range .Config.Env}}{{println .}}{{end}}",
            MASTER,
        ],
        false,
    ) else {
        return None;
    };
    if append_only(&env) {
        return None;
    }
    let kept = keep_within_days(&env).unwrap_or(0);
    (kept < need_days).then(|| {
        format!(
            "The AIO mastercontainer keeps all archives only for {kept} days (BORG_RETENTION_POLICY), AXIOM's rule needs {need_days}: AIO would delete archives before AXIOM may. Set BORG_APPEND_ONLY=true on the mastercontainer: AIO then only adds archives and AXIOM alone prunes (docs/operations.md, 'Retention of the backups')."
        )
    })
}

fn exec_master(runner: &dyn Runner, program_args: &[&str]) -> Probe {
    let mut args = vec!["exec", MASTER];
    args.extend_from_slice(program_args);
    probe(runner, PROBE_LIMIT, &args, true)
}

fn yes_no(probe: &Probe) -> Option<bool> {
    match probe {
        Probe::Ok(_) => Some(true),
        Probe::No => Some(false),
        Probe::Failed => None,
    }
}

fn collect_master(runner: &dyn Runner, f: &mut Facts) {
    if !f.complete {
        return;
    }
    f.master_running = match probe(
        runner,
        PROBE_LIMIT,
        &["inspect", "--format", "{{.State.Running}}", MASTER],
        false,
    ) {
        Probe::Ok(out) if out.trim_end_matches('\n') == "true" => Tri::Yes,
        Probe::Ok(_) => Tri::No,
        _ => Tri::Unknown,
    };
    if f.master_running != Tri::Yes {
        return;
    }
    match yes_no(&exec_master(runner, &["test", "-f", CONFIG_JSON])) {
        Some(true) => {
            let started = r#""wasStartButtonClicked"[[:space:]]*:[[:space:]]*(1|true)"#;
            match yes_no(&exec_master(runner, &["grep", "-Eq", started, CONFIG_JSON])) {
                Some(answer) => f.configured = answer,
                None => f.complete = false,
            }
        }
        Some(false) => f.configured = false,
        None => f.complete = false,
    }
    if !f.complete {
        return;
    }
    match yes_no(&exec_master(runner, &["test", "-f", BACKUP_MARKER])) {
        Some(answer) => f.marker = answer,
        None => f.complete = false,
    }
}

fn collect_containers(runner: &dyn Runner, logger: &Logger, f: &mut Facts) {
    if f.master_running != Tri::Yes || !f.complete {
        return;
    }
    let all = probe(
        runner,
        PROBE_LIMIT,
        &["ps", "-a", "--format", "json"],
        false,
    );
    let Probe::Ok(listing) = all else {
        f.complete = false;
        return;
    };
    let Ok(containers) = crate::dockerps::parse(&listing) else {
        // An unknown format is never read as "nothing is running".
        f.complete = false;
        return;
    };
    for container in containers {
        let running = container.state == "running";
        f.borg_running |= container.name == "nextcloud-aio-borgbackup" && running;
        f.nextcloud_running |= container.name == "nextcloud-aio-nextcloud" && running;
    }
    // A non-core container that keeps restarting passes through "starting"
    // again and again; that is not AIO startup activity.
    let Probe::Ok(restarting) = probe(
        runner,
        PROBE_LIMIT,
        &[
            "ps",
            "--filter",
            "status=restarting",
            "--format",
            "{{.Names}}",
        ],
        false,
    ) else {
        f.complete = false;
        return;
    };
    let restarting: Vec<&str> = restarting.split_whitespace().collect();
    let Probe::Ok(starting) = probe(
        runner,
        PROBE_LIMIT,
        &[
            "ps",
            "--filter",
            "health=starting",
            "--format",
            "{{.Names}}",
        ],
        false,
    ) else {
        f.complete = false;
        return;
    };
    for name in starting.lines() {
        if !name.starts_with("nextcloud-aio-") {
            continue;
        }
        if is_noncore_service(name) && restarting.contains(&name) {
            logger.debug(&format!(
                "Ignoring restarting AIO service container {name} for the startup check."
            ));
            continue;
        }
        f.starting = true;
    }
}

fn collect_health(runner: &dyn Runner, f: &mut Facts) {
    if f.borg_running && f.complete {
        let restore = r#""backup-mode"[[:space:]]*:[[:space:]]*"restore""#;
        match yes_no(&exec_master(runner, &["grep", "-Eq", restore, CONFIG_JSON])) {
            Some(answer) => f.restore = answer,
            None => f.complete = false,
        }
    }
    if f.nextcloud_running && f.complete {
        match probe(
            runner,
            PROBE_LIMIT,
            &[
                "inspect",
                "--format",
                "{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}",
                "nextcloud-aio-apache",
            ],
            false,
        ) {
            Probe::Ok(out) => f.apache = Health::Other(out.trim_end_matches('\n').to_owned()),
            _ => f.complete = false,
        }
    }
    if f.complete {
        match probe(
            runner,
            PROBE_LIMIT,
            &[
                "ps",
                "--filter",
                "health=unhealthy",
                "--format",
                "{{.Names}}",
            ],
            false,
        ) {
            Probe::Ok(out) => {
                f.service_unhealthy = out.lines().any(|l| l.starts_with("nextcloud-aio-"));
                f.core_unhealthy = out
                    .lines()
                    .any(|l| l == "nextcloud-aio-nextcloud" || l == "nextcloud-aio-apache");
            }
            _ => f.complete = false,
        }
    }
    if f.nextcloud_running && f.complete {
        match probe(
            runner,
            OCC_LIMIT,
            &[
                "exec",
                "-u",
                "www-data",
                "nextcloud-aio-nextcloud",
                "php",
                "occ",
                "status",
            ],
            false,
        ) {
            Probe::Ok(out) => {
                let signal =
                    Regex::new(r"maintenance:[[:space:]]*true|needsDbUpgrade:[[:space:]]*true")
                        .expect("static pattern");
                f.maintenance = signal.is_match(&out);
            }
            _ => f.complete = false,
        }
    }
}

/// Inspects AIO (read only). Any failed or ambiguous probe blocks `idle`.
#[must_use]
pub fn inspect(runner: &dyn Runner, logger: &Logger) -> Inspection {
    let mut facts = Facts::default();
    if !matches!(probe(runner, PROBE_LIMIT, &["info"], false), Probe::Ok(_)) {
        facts.complete = false;
    }
    collect_master(runner, &mut facts);
    collect_containers(runner, logger, &mut facts);
    collect_health(runner, &mut facts);
    let result = classify(&facts);
    logger.debug(&format!("AIO state: {} ({})", result.state, result.reason));
    result
}

/// As [`inspect`], but without a single call where AIO is switched off.
#[must_use]
pub fn inspect_if(enabled: bool, runner: &dyn Runner, logger: &Logger) -> Inspection {
    if enabled {
        inspect(runner, logger)
    } else {
        verdict(State::Off, SWITCHED_OFF)
    }
}

/// For `axiom check`: the switch and the machine contradict each other.
/// Nothing if Docker gives no answer.
#[must_use]
pub fn switch_warning(runner: &dyn Runner, enabled: bool) -> Option<String> {
    let Probe::Ok(names) = probe(
        runner,
        PROBE_LIMIT,
        &["ps", "-a", "--format", "{{.Names}}"],
        false,
    ) else {
        return None;
    };
    match (enabled, names.lines().any(|name| name == MASTER)) {
        (true, false) => Some(format!(
            "There is no container {MASTER}, but AXIOM expects Nextcloud AIO. Without AIO on this server set AIO_ENABLED = false; otherwise the updates, the reboot and the offsite copy wait for it."
        )),
        (false, true) => Some(format!(
            "AIO_ENABLED is false, but the container {MASTER} exists: AXIOM neither backs up, stops nor watches Nextcloud AIO. Remove the container or set AIO_ENABLED = true."
        )),
        _ => None,
    }
}

impl State {
    /// How the monitor treats this state.
    #[must_use]
    pub fn for_monitor(self) -> crate::monitor::AioState {
        use crate::monitor::AioState;
        match self {
            Self::Busy => AioState::Busy,
            Self::Restore => AioState::Restore,
            Self::Unknown => AioState::Unknown,
            _ => AioState::Other,
        }
    }
}

/// The tools an inspection needs.
pub const INSPECT_TOOLS: [&str; 3] = ["docker", "grep", "timeout"];

/// What waiting for an idle state needs from the outside world.
pub struct Wait<'a> {
    pub runner: &'a dyn Runner,
    pub logger: &'a Logger,
    /// Sleeps; replaced in tests.
    pub sleep: &'a dyn Fn(Duration),
    /// Monotonic seconds since an arbitrary start; replaced in tests.
    pub elapsed: &'a dyn Fn() -> Duration,
}

/// Outcome of [`Wait::until_idle`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waited {
    pub ready: bool,
    pub last: Inspection,
}

impl Wait<'_> {
    /// Waits for a confirmed idle state.
    ///
    /// `restore`, `unavailable`, `unconfigured` and `unhealthy` end the wait
    /// at once; `busy` and `unknown` are retried; `stopped` is tolerated for
    /// the first `stopped_allowed` inspections only (right after a start the
    /// Nextcloud container may not run yet). Returns whether maintenance may
    /// continue, with the last inspection.
    ///
    /// # Errors
    /// A usage error for out-of-range arguments.
    pub fn until_idle(
        &self,
        attempts: u32,
        delay: Duration,
        stopped_allowed: u32,
    ) -> Result<Waited> {
        self.until_settled(attempts, delay, stopped_allowed, false)
    }

    /// Like [`Self::until_idle`]; with `patient` a container that Docker
    /// calls `unhealthy` is waited for like a busy one (V-135): right after
    /// a start or a new Nextcloud image that is the normal way to `healthy`.
    /// The attempts bound the wait; a container that stopped ends it at
    /// once through `stopped`.
    ///
    /// # Errors
    /// A usage error for out-of-range arguments.
    pub fn until_settled(
        &self,
        attempts: u32,
        delay: Duration,
        stopped_allowed: u32,
        patient: bool,
    ) -> Result<Waited> {
        if !(1..=120).contains(&attempts) {
            self.logger
                .warn("AIO wait attempts must be between 1 and 120.");
            return Err(Error::usage("AIO wait attempts must be between 1 and 120."));
        }
        if delay > Duration::from_mins(5) {
            self.logger
                .warn("AIO wait delay must be between 0 and 300 seconds.");
            return Err(Error::usage(
                "AIO wait delay must be between 0 and 300 seconds.",
            ));
        }
        let started = (self.elapsed)();
        let mut last_note: Option<Duration> = None;
        let mut stopped_seen = 0;
        let mut unhealthy_since: Option<Duration> = None;
        let mut last = verdict(State::Unknown, "AIO state has not been inspected.");
        for attempt in 1..=attempts {
            last = inspect(self.runner, self.logger);
            match last.state {
                // `inspect` never answers `Off`; nothing to wait for either way.
                State::Off => return Ok(Waited { ready: true, last }),
                State::Idle => {
                    self.logger
                        .debug(&format!("AIO became idle after {attempt} inspection(s)."));
                    if let Some(since) = unhealthy_since {
                        self.logger.info(&format!(
                            "AIO was unhealthy for {} s while starting and is healthy now.",
                            (self.elapsed)().saturating_sub(since).as_secs()
                        ));
                    }
                    return Ok(Waited { ready: true, last });
                }
                State::Degraded => {
                    self.logger.warn(&format!(
                        "AIO is degraded ({}); the core containers are healthy, so maintenance continues.",
                        last.reason
                    ));
                    return Ok(Waited { ready: true, last });
                }
                State::Busy | State::Unknown => {}
                State::Unhealthy if patient => {
                    unhealthy_since.get_or_insert_with(|| (self.elapsed)());
                }
                State::Stopped => {
                    stopped_seen += 1;
                    if stopped_seen > stopped_allowed {
                        self.refuse(&last);
                        return Ok(Waited { ready: false, last });
                    }
                }
                State::Restore | State::Unavailable | State::Unconfigured | State::Unhealthy => {
                    self.refuse(&last);
                    return Ok(Waited { ready: false, last });
                }
            }
            if attempt < attempts && !delay.is_zero() {
                let waited = (self.elapsed)().saturating_sub(started);
                let due = waited >= WAIT_NOTE_AFTER
                    && last_note.is_none_or(|t| waited.saturating_sub(t) >= WAIT_NOTE_EVERY);
                if due {
                    last_note = Some(waited);
                    self.logger.info(&format!(
                        "AIO is still {} ({}); inspection {attempt} of {attempts} (waiting for {}s)",
                        last.state,
                        last.reason,
                        waited.as_secs()
                    ));
                }
                (self.sleep)(delay);
            }
        }
        self.logger.warn(&format!(
            "AIO did not reach a confirmed idle state within {attempts} attempts."
        ));
        Ok(Waited { ready: false, last })
    }

    fn refuse(&self, inspection: &Inspection) {
        self.logger.warn(&format!(
            "AIO is {}; refusing to continue maintenance.",
            inspection.state
        ));
    }
}
