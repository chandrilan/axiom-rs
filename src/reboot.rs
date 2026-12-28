//! The planned reboot (`axiom reboot evaluate|run [--test]`): the reasons
//! and the critical errors are evaluated, AIO and the managed services are
//! brought into a state that survives a reboot, the planned-reboot marker is
//! written, and only then the server restarts. The boot recovery starts
//! everything again.

use crate::aio::State;
use crate::aio::control::{Control, Held};
use crate::error::{Error, Result};
use crate::exec::{Command, LogOptions, run_logged, run_or_stop};
use crate::fsutil;
use crate::job::{Env, RunFailure};
use crate::lock::{Lock, Locks, MaintenanceLock, Mode};
use crate::notify::{Level, Why};
use crate::record::Evidence;
use crate::services::Managed;
use crate::state::{RunState, RunStatus};
use crate::updates::apt;
use std::io::Write;
use std::time::Duration;

/// A marker value is one redacted line of at most this many characters.
const MARKER_VALUE_LIMIT: usize = 500;

/// What `reboot evaluate` finds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Evaluation {
    pub reasons: Vec<String>,
    /// Critical errors that keep the server from rebooting.
    pub blockers: Vec<String>,
}

impl Evaluation {
    /// A reboot is needed.
    #[must_use]
    pub fn required(&self) -> bool {
        !self.reasons.is_empty()
    }

    #[must_use]
    pub fn blocked(&self) -> bool {
        !self.blockers.is_empty()
    }

    /// The text of `axiom reboot evaluate`.
    pub fn print(&self, out: &mut dyn Write) {
        let _ = writeln!(
            out,
            "Reboot required: {}",
            if self.required() { "yes" } else { "no" }
        );
        for reason in &self.reasons {
            let _ = writeln!(out, "Reboot reason: {reason}");
        }
        if self.blocked() {
            let _ = writeln!(out, "Reboot blocked: yes");
            for blocker in &self.blockers {
                let _ = writeln!(out, "Reboot blocker: {blocker}");
            }
        } else {
            let _ = writeln!(out, "Reboot blocked: no");
        }
    }
}

/// Read only: the reasons from needrestart and the critical errors.
/// An uncertain AIO assessment alone does not block the reboot.
///
/// # Errors
/// needrestart gave no usable answer.
pub fn evaluate(env: &Env<'_>, state: &RunState, has_docker: bool) -> Result<Evaluation> {
    let command = Command::new("needrestart", &["-b", "-r", "l"], Duration::from_mins(5));
    let output = run_or_stop(env.runner, env.logger, &command, LogOptions::default());
    if !output.success() {
        return Err(Error::failure(
            "needrestart could not evaluate the reboot state.",
        ));
    }
    let restart = apt::parse_needrestart(&output.combined()).map_err(|reason| {
        Error::failure(format!(
            "needrestart could not evaluate the reboot state: {reason}"
        ))
    })?;
    if restart.microcode_unknown {
        env.logger.warn(
            "needrestart says nothing about the CPU microcode (usual on a virtual machine); no restart for microcode is planned.",
        );
    }
    let mut found = Evaluation::default();
    if restart.kernel {
        found.reasons.push("kernel".to_owned());
    }
    if restart.microcode {
        found.reasons.push("cpu-microcode".to_owned());
    }
    if !restart.services.is_empty() {
        found
            .reasons
            .push(format!("services: {}", restart.services.join(" ")));
    }

    // Unfinished maintenance, services that were not restored, or AIO
    // maintenance still in progress.
    let marker = state.path();
    if std::fs::symlink_metadata(marker).is_ok_and(|m| m.file_type().is_file()) {
        let found_marker = state.read().ok().flatten();
        if found_marker.as_ref().map(|m| m.status) != Some(RunStatus::Done) {
            found.blockers.push(format!(
                "unfinished maintenance run (status: {})",
                found_marker
                    .as_ref()
                    .map_or("unknown", crate::state::Marker::describe)
            ));
        }
    }
    if std::fs::symlink_metadata(env.paths.backup_services_file()).is_ok() {
        found
            .blockers
            .push("managed services were not restored (service state file exists)".to_owned());
    }
    if has_docker {
        let aio = env.inspect_aio();
        match aio.state {
            State::Idle | State::Off => {}
            State::Stopped | State::Unavailable => found.blockers.push(format!(
                "AIO services are not running (state: {})",
                aio.state
            )),
            State::Busy | State::Restore | State::Unhealthy => found.blockers.push(format!(
                "AIO maintenance is in progress or it is still starting (state: {})",
                aio.state
            )),
            State::Degraded => env.logger.warn(&format!(
                "AIO is degraded ({}); the services run, so the reboot is not blocked.",
                aio.reason
            )),
            other => env.logger.warn(&format!(
                "AIO state is {other}; an uncertain AIO assessment does not block the reboot."
            )),
        }
    } else {
        found
            .blockers
            .push("docker is not installed; the managed services cannot be verified".to_owned());
    }
    Ok(found)
}

/// One redacted line of limited length, for the marker.
fn sanitize(env: &Env<'_>, text: &str) -> String {
    env.logger
        .redactor()
        .apply(text)
        .chars()
        .map(|c| {
            if matches!(c, '\n' | '\r' | '\t') {
                ' '
            } else {
                c
            }
        })
        .take(MARKER_VALUE_LIMIT)
        .collect()
}

#[must_use]
pub fn valid_boot_id(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    parts.len() == 5
        && parts
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(p, n)| p.len() == n && p.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// The current boot id, `None` if it cannot be read.
#[must_use]
pub fn read_boot_id(env: &Env<'_>) -> Option<String> {
    boot_id(env.paths)
}

/// The current boot id of the system below `paths`, `None` if it cannot be
/// read or is not in UUID form.
#[must_use]
pub fn boot_id(paths: &crate::paths::Paths) -> Option<String> {
    let text = std::fs::read_to_string(paths.proc_dir().join("sys/kernel/random/boot_id")).ok()?;
    let id = text.lines().next()?.to_owned();
    valid_boot_id(&id).then_some(id)
}

/// What the operator asks for by hand (V-494).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Power {
    Restart,
    Off,
}

impl Power {
    const fn command(self) -> &'static str {
        match self {
            Self::Restart => "reboot",
            Self::Off => "poweroff",
        }
    }

    const fn reason(self) -> &'static str {
        match self {
            Self::Restart => "restart by hand",
            Self::Off => "power off by hand",
        }
    }
}

/// Why this run restarts the machine.
#[derive(Clone, Copy)]
enum Request {
    /// The night and `reboot run`: only if something calls for it.
    Needed { test: bool },
    /// The operator said so; nothing is evaluated.
    Hand(Power),
}

/// Everything one reboot run owns.
pub struct Reboot<'a> {
    env: &'a Env<'a>,
    state: &'a RunState,
    locks: &'a Locks,
    /// Seconds since the epoch, read again each time.
    clock: &'a dyn Fn() -> i64,
    sleep: &'a dyn Fn(Duration),
    has_tool: &'a dyn Fn(&str) -> bool,
    managed: Managed<'a>,
    aio_stopped: bool,
    repository: Option<Lock>,
    /// The nightly summary, if the run is a step of the nightly run.
    summary: Option<String>,
    /// The host name for the layout of the announcement inside a nightly run.
    hostname: Option<String>,
    /// Restart or power off.
    power: Power,
}

impl<'a> Reboot<'a> {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        env: &'a Env<'a>,
        state: &'a RunState,
        locks: &'a Locks,
        compose: &'a [String],
        clock: &'a dyn Fn() -> i64,
        sleep: &'a dyn Fn(Duration),
        has_tool: &'a dyn Fn(&str) -> bool,
        summary: Option<String>,
    ) -> Self {
        Self {
            env,
            state,
            locks,
            clock,
            sleep,
            has_tool,
            managed: Managed::new(env, state, compose, clock, sleep),
            aio_stopped: false,
            repository: None,
            summary,
            hostname: None,
            power: Power::Restart,
        }
    }

    /// Sets the host name; inside a nightly run the announcement then carries
    /// the night's report in the layout of the nightly message.
    #[must_use]
    pub fn with_hostname(mut self, hostname: &str) -> Self {
        self.hostname = Some(hostname.to_owned());
        self
    }

    fn run_id(&self) -> &str {
        self.env.logger.run_id().as_str()
    }

    fn control(&self) -> Control<'a> {
        Control::new(self.env, "", self.sleep, self.clock)
    }

    fn phase(&self, phase: &str) {
        if let Err(error) = self.state.set_phase(self.run_id(), phase) {
            self.env.logger.warn(&format!(
                "Cannot record the phase {phase}: {}",
                error.message()
            ));
        }
    }

    /// An incident with an evidence file; never fails the caller.
    fn incident(&self, reason: &str, aio: &str) {
        let recorder = self.env.recorder();
        let mut evidence = Evidence::begin(reason, self.run_id());
        let phase = self.state.read().ok().flatten().map(|m| m.phase);
        evidence.add_system_state(self.env.runner, phase.as_deref(), &[]);
        evidence.add_text("AIO state", aio);
        evidence.add_command(
            self.env.runner,
            "systemd state",
            Duration::from_secs(15),
            &["systemctl", "is-system-running"],
        );
        let file = recorder.keep_evidence("reboot", evidence);
        let details = file.map(|f| format!("evidence: {}", f.display()));
        recorder.note_incident("reboot", reason, details.as_deref());
    }

    /// Aborts a prepared reboot: incident and alert; the services and AIO
    /// are restored by the caller.
    fn abort(&self, detail: &str) -> RunFailure {
        self.incident(
            &format!("Planned reboot aborted: {detail}"),
            "stopped for the reboot",
        );
        self.env.notify.notify(
            Level::Alert(Why::ActionNeeded("axiom reboot evaluate")),
            "AXIOM planned reboot aborted",
            &format!(
                "{detail} {} managed services are restored; no reboot took place.",
                if self.env.aio { "AIO and the" } else { "The" }
            ),
            None,
        );
        RunFailure {
            error: Error::failure(format!("Planned reboot aborted: {detail}")),
            safe: false,
        }
    }

    /// A marker from this very boot that is still present means an earlier
    /// planned reboot never happened. It is removed so it cannot
    /// misclassify a later, unplanned reboot.
    fn discard_stale_marker(&self, boot_id: &str) -> Result<()> {
        let file = self.env.paths.planned_reboot_file();
        if std::fs::symlink_metadata(&file).is_err() {
            return Ok(());
        }
        let same_boot = std::fs::read_to_string(&file).is_ok_and(|text| {
            text.lines()
                .find_map(|l| l.strip_prefix("boot_id="))
                .is_some_and(|id| id == boot_id)
        });
        if same_boot {
            self.incident(
                "A previously planned reboot did not take place; its marker was replaced.",
                "unknown",
            );
            self.env.notify.notify(
                Level::Info,
                "AXIOM previous planned reboot did not happen",
                "A planned reboot was prepared earlier, but the server did not restart. A new reboot is being prepared.",
                None,
            );
        } else {
            self.env
                .logger
                .warn("An old planned-reboot marker from another boot was replaced.");
        }
        std::fs::remove_file(&file)
            .map_err(|_| Error::failure("Cannot remove the stale planned-reboot marker."))
    }

    /// The marker the next boot's recovery reads; the boot id tells a reboot
    /// that happened from one that never did.
    fn write_marker(&self, boot_id: &str, reason: &str) -> Result<()> {
        let mut text = format!(
            "format=1\nreason={reason}\ncreated_at={}\nboot_id={boot_id}\nrun_id={}\n",
            (self.clock)(),
            self.run_id()
        );
        if let Some(summary) = self.summary.as_deref().filter(|s| !s.is_empty()) {
            text.push_str("summary=");
            text.push_str(summary);
            text.push('\n');
        }
        fsutil::write_atomic(
            &self.env.paths.planned_reboot_file(),
            text.as_bytes(),
            0o600,
        )
    }

    /// The message before the restart: the Matrix server runs on this host,
    /// so a message after the stop could only go out by e-mail.
    fn announce(&self) {
        let (now, subject) = if self.power == Power::Off {
            ("Powering off now", "AXIOM is powering off the server")
        } else {
            ("Restarting now", "AXIOM is restarting the server")
        };
        let note = format!(
            "{now}; {}the services start again after boot.",
            self.env.aio_and()
        );
        if self.env.facts.active() {
            // The facts file lies below /run and is gone after the restart, so
            // the announcement goes out at once and carries the night's report.
            let stamp =
                crate::timefmt::format_epoch((self.clock)(), &self.env.zone, "%Y-%m-%d %H:%M");
            let (text, html) = crate::nightly::restart_announcement(
                &self.env.facts.read(),
                self.summary.as_deref(),
                &note,
                self.hostname.as_deref().unwrap_or(""),
                &stamp,
            );
            self.env
                .notify
                .notify_direct(Level::Info, subject, &text, html.as_deref());
            return;
        }
        let mut text = note;
        if let Some(summary) = self.summary.as_deref().filter(|s| !s.is_empty()) {
            text.push_str("\n\n");
            text.push_str(summary);
        }
        self.env.notify.notify(Level::Info, subject, &text, None);
    }

    /// `axiom reboot run [--test]`.
    ///
    /// The caller holds the maintenance lock. If anything was stopped and no
    /// reboot was requested, it is restored before this returns.
    ///
    /// # Errors
    /// The reason the reboot is blocked, aborted or failed, after incident
    /// and message were written.
    pub fn run(
        &mut self,
        proof: &MaintenanceLock,
        test: bool,
        out: &mut dyn Write,
    ) -> std::result::Result<(), RunFailure> {
        self.run_request(proof, Request::Needed { test }, out)
    }

    /// `axiom reboot now` and `axiom poweroff` (V-494): the same way down
    /// as a planned reboot, so that the next boot knows it was wanted.
    ///
    /// # Errors
    /// As [`Self::run`].
    pub fn run_by_hand(
        &mut self,
        proof: &MaintenanceLock,
        power: Power,
        out: &mut dyn Write,
    ) -> std::result::Result<(), RunFailure> {
        self.power = power;
        self.run_request(proof, Request::Hand(power), out)
    }

    fn run_request(
        &mut self,
        proof: &MaintenanceLock,
        request: Request,
        out: &mut dyn Write,
    ) -> std::result::Result<(), RunFailure> {
        let outcome = self.run_inner(proof, request, out);
        let mut restored = true;
        if self.managed.stopped() || self.aio_stopped {
            self.env.logger.warn(
                "Attempting to restore managed services and AIO before leaving the reboot run.",
            );
            let held = self
                .repository
                .as_ref()
                .and_then(|lock| Held::new(proof, lock).ok());
            let control = self.control();
            restored = control.restore_all(&mut self.managed, &mut self.aio_stopped, held);
        }
        self.repository = None;
        // V-205: whether the failed run left something to recover is read
        // from the world after the restoration, not set by the stage that
        // failed: the aborts above say "restored" and have said `safe: false`.
        outcome.map_err(|failure| {
            if failure.safe {
                failure
            } else {
                let safe = restored && self.control().is_running();
                RunFailure { safe, ..failure }
            }
        })
    }

    /// The reasons for a reboot that is needed; `None` if none is.
    ///
    /// # Errors
    /// It is blocked.
    fn reasons(
        &mut self,
        test: bool,
        out: &mut dyn Write,
    ) -> std::result::Result<Option<String>, RunFailure> {
        let early = |error: Error| RunFailure { error, safe: true };
        let logger = self.env.logger;
        let mut found = evaluate(self.env, self.state, (self.has_tool)("docker")).map_err(early)?;
        found.print(out);
        if !found.required() && test {
            // Operator test of the whole reboot and recovery path: the
            // critical-error blockers still apply, only the reason is
            // supplied.
            logger.warn("No reboot is required; --test forces the planned reboot path.");
            found.reasons = vec!["manual test".to_owned()];
        }
        if !found.required() {
            logger.info("No reboot is required.");
            return Ok(None);
        }
        let reasons = found.reasons.join("; ");
        if found.blocked() {
            let blockers = found.blockers.join("; ");
            self.incident(
                &format!("A reboot is required ({reasons}) but blocked: {blockers}"),
                "unknown",
            );
            self.env.notify.notify(
                Level::Alert(Why::ActionNeeded("axiom reboot evaluate")),
                "AXIOM reboot blocked",
                &format!(
                    "A reboot is required ({reasons}), but critical errors prevent it: {blockers}"
                ),
                None,
            );
            return Err(early(Error::failure(format!(
                "The reboot is blocked by critical errors: {blockers}"
            ))));
        }
        Ok(Some(reasons))
    }

    #[allow(clippy::too_many_lines)]
    fn run_inner(
        &mut self,
        proof: &MaintenanceLock,
        request: Request,
        out: &mut dyn Write,
    ) -> std::result::Result<(), RunFailure> {
        let early = |error: Error| RunFailure { error, safe: true };
        let logger = self.env.logger;
        let Some(boot_id) = read_boot_id(self.env) else {
            return Err(early(Error::config(
                "Cannot read the current boot id; no reboot is prepared.",
            )));
        };
        let reasons = match request {
            Request::Hand(power) => power.reason().to_owned(),
            Request::Needed { test } => match self.reasons(test, out)? {
                Some(reasons) => reasons,
                None => return Ok(()),
            },
        };
        let reasons = sanitize(self.env, &reasons);
        self.summary = self.summary.take().map(|s| sanitize(self.env, &s));

        match self.locks.repository("aio-borg", Mode::Exclusive) {
            Ok(Some(lock)) => self.repository = Some(lock),
            Ok(None) if matches!(request, Request::Hand(_)) => {
                return Err(early(Error::failure(
                    "The AIO Borg repository is busy (a backup or check runs); nothing was stopped.",
                )));
            }
            Ok(None) => {
                // V-157: a busy repository resolves itself; an alert only when it repeats.
                let (urgency, note) = crate::streak::level(
                    self.env.paths,
                    "reboot-deferred",
                    self.env.now,
                    &format!(
                        "The AIO Borg repository is busy; the required reboot ({reasons}) was not prepared and is retried at the next run."
                    ),
                    Why::ActionNeeded("axiom reboot evaluate"),
                );
                self.env
                    .notify
                    .notify(urgency, "AXIOM reboot deferred", &note, None);
                logger.info("Reboot deferred because the AIO Borg repository is busy.");
                return Ok(());
            }
            Err(error) => return Err(early(error)),
        }

        self.discard_stale_marker(&boot_id).map_err(early)?;
        // Announce before anything is stopped; an abort below is alerted
        // separately.
        self.announce();
        let boot =
            std::fs::read_to_string(self.env.paths.proc_dir().join("sys/kernel/random/boot_id"))
                .map_or_else(|_| "unknown".to_owned(), |t| t.trim().to_owned());
        let warning = self
            .state
            .begin(
                proof,
                self.run_id(),
                &boot,
                std::process::id(),
                self.env.now,
            )
            .map_err(early)?;
        if let Some(text) = warning {
            logger.warn(&text);
        }
        self.phase("reboot-aio-stop");
        // Set before the stop so a partially failed stop is restored by the
        // exit hook.
        self.aio_stopped = self.env.aio;
        let control = self.control();
        let held = match self.repository.as_ref().map(|lock| Held::new(proof, lock)) {
            Some(Ok(held)) => control.ready_to_stop().map(|()| held),
            _ => Err("AIO stop requires the AXIOM maintenance lock and exclusive aio-borg repository lock.".to_owned()),
        };
        let held = match held {
            Ok(held) => held,
            Err(reason) => {
                return Err(self.abort(&format!("AIO could not be stopped safely: {reason}")));
            }
        };
        // V-546: AIO and the services stop side by side; both end first.
        let (services, stopped) = match self.managed.stop_beside(|| control.stop(held)) {
            Ok(done) => done,
            Err(error) => {
                return Err(self.abort(&format!(
                    "A managed service could not be stopped safely: {}",
                    error.message()
                )));
            }
        };
        if let Err(reason) = stopped {
            return Err(self.abort(&format!("AIO could not be stopped safely: {reason}")));
        }
        if !services {
            return Err(self.abort("A managed service could not be stopped safely."));
        }
        self.phase("reboot-quiescence-check");
        if let (_, Err(reason)) = self.control().verify_quiescence(&self.managed) {
            return Err(self.abort(&format!("The stopped state was not confirmed: {reason}")));
        }
        self.phase("reboot-marker");
        if self.write_marker(&boot_id, &reasons).is_err() {
            return Err(self.abort("The planned-reboot marker could not be written."));
        }
        // The run is complete; the marker and the recorded service state
        // carry the reboot to the next boot, where recovery restarts
        // everything.
        if let Err(error) = self.state.finish(self.run_id()) {
            logger.warn(&format!(
                "Cannot remove the run marker: {}",
                error.message()
            ));
        }

        // From the reboot request on, the shutdown can end this process at
        // any moment. The services stay stopped on purpose, so the exit
        // hook must not start them in the middle of the shutdown.
        self.managed.leave_stopped();
        self.aio_stopped = false;
        let verb = self.power.command();
        let command = Command::new("systemctl", &[verb], Duration::from_mins(2));
        let mut status = run_logged(self.env.runner, logger, &command, LogOptions::default())
            .map_or(127, |o| o.status_number());
        if status != 0 && self.shutdown_in_progress() {
            logger.info(&format!(
                "systemctl {verb} ended with status {status}, but the shutdown is under way."
            ));
            status = 0;
        }
        if status != 0 {
            // No reboot: the exit hook restores AIO and the managed
            // services from the recorded state.
            self.managed.mark_stopped();
            self.aio_stopped = self.env.aio;
            // A marker that stays is removed by the next recovery check once
            // it is older than the grace period; the alert says so.
            let marker_left = std::fs::remove_file(self.env.paths.planned_reboot_file()).is_err();
            if marker_left {
                logger.warn(
                    "Could not remove the planned-reboot marker after a failed reboot request.",
                );
            }
            self.incident(
                &format!("The {verb} request failed with exit status {status}."),
                "stopped for the reboot",
            );
            self.env.notify.notify(
                Level::Alert(Why::ActionNeeded("axiom reboot evaluate")),
                "AXIOM reboot request failed",
                &format!(
                    "systemctl {verb} exited with status {status}. {} managed services are being restored.{}",
                    if self.env.aio { "AIO and the" } else { "The" },
                    if marker_left {
                        " The planned-reboot marker could not be removed; the next recovery check removes it."
                    } else {
                        ""
                    }
                ),
                None,
            );
            return Err(RunFailure {
                error: Error::failure(format!(
                    "The {verb} request failed with exit status {status}."
                )),
                safe: false,
            });
        }
        logger.info(&format!("Requested: {verb} ({reasons})."));
        Ok(())
    }

    /// systemd is shutting down: a reboot request that was ended by the
    /// shutdown it started reports a failure, but it did its job.
    fn shutdown_in_progress(&self) -> bool {
        let command = Command::new("systemctl", &["is-system-running"], Duration::from_secs(15));
        run_logged(
            self.env.runner,
            self.env.logger,
            &command,
            LogOptions::default(),
        )
        .is_ok_and(|o| o.combined().lines().any(|l| l == "stopping"))
    }
}

#[cfg(test)]
mod tests;
