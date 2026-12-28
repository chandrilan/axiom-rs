//! Boot recovery: after a reboot, or after a
//! run that left services stopped, verify Docker, the data mounts, AIO and
//! the managed services, start what is missing and record the boot.
//!
//! The only mutating steps are starting services; nothing is mounted
//! automatically and AIO is only started from a confirmed stopped state.

pub mod boot;
pub mod status;

use crate::aio::State as AioState;
use crate::aio::control::Control;
use crate::error::{Error, Result};
use crate::exec::{Attempt, Command, LogOptions, Output, retry, run_or_stop};
use crate::job::Env;
use crate::lock::{Locks, MaintenanceLock};
use crate::notify::{Level, Why};
use crate::record::Evidence;
use crate::services::Managed;
use crate::state::RunState;
use boot::{Boot, Kind};
use serde_json::json;
use std::cell::Cell;
use std::fmt::Write as _;
use std::fs;
use std::time::Duration;

pub(crate) const DOCKER_ATTEMPTS: u32 = 30;
pub(crate) const DOCKER_DELAY: Duration = Duration::from_secs(10);
pub(crate) const VERIFY_ATTEMPTS: u32 = 12;
pub(crate) const VERIFY_DELAY: Duration = Duration::from_mins(1);

/// The services to start: Compose file and, if recorded, the service names.
type Plan = Vec<(String, Option<Vec<String>>)>;
pub(crate) const MAX_ATTEMPTS: u32 = 3;

/// What the attempt counter of this boot allows.
enum Budget {
    Allowed,
    Exhausted,
    /// The counter cannot be read or written: the reason.
    Damaged(String),
}
const AIO_SETTLE_ATTEMPTS: u32 = 10;
const AIO_SETTLE_DELAY: Duration = Duration::from_secs(30);
const STORAGE_PROBE: Duration = Duration::from_secs(30);
/// A wait is mentioned after this long, then every five minutes.
const NOTE_AFTER: i64 = 30;
const NOTE_EVERY: i64 = 300;

/// Where the services to verify come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Recorded,
    Fallback,
}

/// Everything boot recovery needs.
pub struct Recovery<'a> {
    pub env: &'a Env<'a>,
    pub state: &'a RunState,
    pub locks: &'a Locks,
    /// Managed Compose files in startup order.
    pub compose: &'a [String],
    /// Seconds since the epoch, read again each time.
    pub clock: &'a dyn Fn() -> i64,
    pub sleep: &'a dyn Fn(Duration),
    pub has_tool: &'a dyn Fn(&str) -> bool,
    /// Run as a step of the nightly run (`AXIOM_NIGHTLY_STEP=1`).
    pub nightly_step: bool,
    /// Started by the schedule (`recovery-check`), not by a person.
    pub scheduled: bool,
}

/// Progress notes of a long wait.
struct Waiting {
    start: i64,
    last: Cell<Option<i64>>,
}

impl Recovery<'_> {
    fn run_id(&self) -> &str {
        self.env.logger.run_id().as_str()
    }

    fn run_file(&self, name: &str) -> std::path::PathBuf {
        self.env.paths.run_dir().join(name)
    }

    fn command(&self, limit: Duration, args: &[&str]) -> Output {
        let command = Command::new("docker", args, limit);
        run_or_stop(
            self.env.runner,
            self.env.logger,
            &command,
            LogOptions::default(),
        )
    }

    fn waiting(&self) -> Waiting {
        Waiting {
            start: (self.clock)(),
            last: Cell::new(None),
        }
    }

    fn wait_note(&self, wait: &Waiting, text: &str) {
        let now = (self.clock)();
        let elapsed = now - wait.start;
        if elapsed < NOTE_AFTER || wait.last.get().is_some_and(|l| now - l < NOTE_EVERY) {
            return;
        }
        wait.last.set(Some(now));
        self.env
            .logger
            .info(&format!("{text} (waiting for {elapsed}s)"));
    }

    fn phase(&self, phase: &str) {
        if let Err(error) = self.state.set_phase(self.run_id(), phase) {
            self.env.logger.warn(&format!(
                "Cannot record the phase {phase}: {}",
                error.message()
            ));
        }
    }

    fn finish_marker(&self) {
        if let Err(error) = self.state.finish(self.run_id()) {
            self.env.logger.warn(&format!(
                "Cannot remove the run marker: {}",
                error.message()
            ));
        }
    }

    // ---- once-per-boot alerts, attempt budget ------------------------

    /// Sends an alert at most once per key until the budget is reset.
    fn alert_once(&self, key: &str, level: Level, subject: &str, text: &str) {
        let flag = self.run_file(&format!("alerted-{key}"));
        if flag.exists() {
            return;
        }
        // The flag is set after the delivery: a message nobody received is
        // sent again by the next run (V-116).
        let channel = self.env.notify.notify(level, subject, text, None);
        if channel != crate::notify::Channel::None {
            let _ = fs::write(&flag, "");
        }
    }

    /// Counts one more attempt. A missing counter file is the normal start at
    /// zero; one that cannot be read or is not a number is never taken for
    /// zero (V-110): that would hand out the budget of this boot again.
    fn attempt_budget(&self) -> Budget {
        let file = self.run_file("recovery-attempts-boot-recovery");
        let before: u32 = match fs::read_to_string(&file) {
            Ok(text) => {
                let line = text.lines().next().unwrap_or("");
                if line.is_empty() || line.len() > 4 || !line.bytes().all(|b| b.is_ascii_digit()) {
                    return Budget::Damaged(format!("it holds \"{}\"", line.escape_debug()));
                }
                match line.parse() {
                    Ok(n) => n,
                    Err(_) => return Budget::Damaged("it holds no number".to_owned()),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            Err(e) => return Budget::Damaged(format!("it cannot be read: {e}")),
        };
        let count = before + 1;
        if let Err(e) = crate::fsutil::write_atomic(&file, format!("{count}\n").as_bytes(), 0o600) {
            return Budget::Damaged(format!("it cannot be written: {e}"));
        }
        if count <= MAX_ATTEMPTS {
            Budget::Allowed
        } else {
            Budget::Exhausted
        }
    }

    /// A verified recovery closes the incident: budget and once-per-incident
    /// alerts start again (alerts about the boot itself stay once per boot).
    fn reset_budget(&self) -> bool {
        let mut ok = true;
        for name in [
            "recovery-attempts-boot-recovery",
            "alerted-attempts",
            "alerted-recovery-incomplete",
            "alerted-recovery-incomplete-info",
            "alerted-docker",
            "alerted-mounts",
        ] {
            let file = self.run_file(name);
            if file.exists() || fs::symlink_metadata(&file).is_ok() {
                ok &= fs::remove_file(&file).is_ok();
            }
        }
        ok
    }

    // ---- evidence ----------------------------------------------------

    /// Keeps an evidence file (never fails the caller). Called after the
    /// alert, so a slow command cannot delay the message.
    fn keep_evidence(&self, boot: &Boot, reason: &str, details: Option<&str>) {
        let mut evidence = Evidence::begin(reason, self.run_id());
        if let Some(details) = details.filter(|d| !d.is_empty()) {
            evidence.add_text("details", details);
        }
        evidence.add_text(
            "boot",
            &format!(
                "kind={} boot_id={} previous_boot_id={}",
                boot.kind.as_str(),
                boot.id,
                boot.previous_id
            ),
        );
        let phase = self.state.read().ok().flatten().map(|m| m.phase);
        let runner = self.env.runner;
        evidence.add_system_state(runner, phase.as_deref(), &[]);
        let short = Duration::from_secs(15);
        evidence.add_command(
            runner,
            "systemd state",
            short,
            &["systemctl", "is-system-running"],
        );
        evidence.add_command(
            runner,
            "failed units",
            short,
            &["systemctl", "--failed", "--no-legend", "--plain"],
        );
        evidence.add_command(
            runner,
            "Docker service",
            short,
            &["systemctl", "status", "docker", "--no-pager", "--lines=30"],
        );
        evidence.add_command(
            runner,
            "block devices",
            short,
            &["lsblk", "-o", "NAME,SIZE,FSTYPE,MOUNTPOINT"],
        );
        let long = Duration::from_secs(20);
        evidence.add_command(
            runner,
            "journal of this boot (errors, last 100)",
            long,
            &[
                "journalctl",
                "-b",
                "0",
                "-p",
                "err",
                "-n",
                "100",
                "--no-pager",
            ],
        );
        if boot.kind == Kind::UnplannedReboot {
            evidence.add_command(
                runner,
                "journal of the previous boot (warnings, last 150)",
                long,
                &[
                    "journalctl",
                    "-b",
                    "-1",
                    "-p",
                    "warning",
                    "-n",
                    "150",
                    "--no-pager",
                ],
            );
        }
        let _ = self.env.recorder().keep_evidence("boot", evidence);
    }

    /// Read-only diagnostics for missing mounts (never fails).
    fn mount_diagnostics(&self) -> String {
        let mut details = String::new();
        if (self.has_tool)("lsblk") {
            let command = Command::new(
                "lsblk",
                &["-o", "NAME,SIZE,FSTYPE,MOUNTPOINT"],
                STORAGE_PROBE,
            );
            let mut output = match self.env.runner.run(&command) {
                Ok(out) if out.success() => out.combined(),
                Ok(out) => format!(
                    "{}\n(the block-device list failed or did not answer within {}s)",
                    out.combined(),
                    STORAGE_PROBE.as_secs()
                ),
                Err(error) => format!(
                    "{}\n(the block-device list failed or did not answer within {}s)",
                    error.message(),
                    STORAGE_PROBE.as_secs()
                ),
            };
            output = output.trim_end_matches('\n').to_owned();
            let _ = write!(details, "--- lsblk\n{output}\n");
        }
        details
    }

    // ---- boot --------------------------------------------------------

    /// A planned-reboot marker of this boot that is older than the grace
    /// period means the reboot did not happen.
    fn discard_stale_planned_reboot(&self, boot: &Boot) -> Result<()> {
        let paths = self.env.paths;
        let file = paths.planned_reboot_file();
        if !fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file()) {
            return Ok(());
        }
        if crate::kv::value(&file, "boot_id").as_deref() != Some(boot.id.as_str()) {
            return Ok(());
        }
        let Some(created) = crate::kv::value(&file, "created_at")
            .filter(|c| !c.is_empty() && c.len() <= 12 && c.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|c| c.parse::<i64>().ok())
        else {
            return Ok(());
        };
        if self.env.now - created < boot::REBOOT_GRACE {
            return Ok(());
        }
        let summary = crate::kv::value(&file, "summary").unwrap_or_default();
        let details = format!(
            "Summary of the run before the reboot: {}",
            if summary.is_empty() {
                "none recorded"
            } else {
                &summary
            }
        );
        self.env.recorder().note_incident(
            "reboot",
            "A planned reboot was prepared but the server did not restart.",
            Some(&details),
        );
        self.alert_once(
            "reboot-not-happened",
            Level::Alert(Why::ActionNeeded("axiom reboot evaluate")),
            "AXIOM planned reboot did not happen",
            &format!("A reboot was prepared, but the server is still in the same boot. Services stopped for it are restored by boot recovery. {details}."),
        );
        self.keep_evidence(
            boot,
            "A planned reboot was prepared but the server did not restart.",
            Some(&details),
        );
        fs::remove_file(&file).map_err(|e| Error::failure(e.to_string()))
    }

    /// Whether this run has to recover anything; `false` after logging why
    /// not (and after the first boot record was written).
    fn decide(&self, boot: &mut Boot) -> Result<bool> {
        let paths = self.env.paths;
        let logger = self.env.logger;
        let evidence = paths.run_marker().exists() || paths.backup_services_file().exists();
        match boot.kind {
            Kind::FirstRecord => {
                if evidence {
                    boot.kind = Kind::RecoveryPending;
                    logger.info("No previous boot record, but unfinished maintenance evidence exists; recovery continues.");
                } else {
                    boot::record(paths, &boot.id, self.env.now)
                        .map_err(|_| Error::failure("Cannot persist the boot state file."))?;
                    logger
                        .info("First boot record created; there is no previous state to recover.");
                    return Ok(false);
                }
            }
            Kind::SameBoot => {
                if evidence {
                    boot.kind = Kind::RecoveryPending;
                    logger.info("The same boot still has unfinished maintenance evidence; recovery continues.");
                } else {
                    logger.info(
                        "No reboot and no unfinished maintenance evidence; nothing to recover.",
                    );
                    return Ok(false);
                }
            }
            _ => {}
        }
        Ok(true)
    }

    /// Keeps the old run marker as evidence, starts a new one and reports an
    /// unplanned reboot.
    fn begin_run(&self, proof: &MaintenanceLock, boot: &Boot) -> Result<()> {
        let paths = self.env.paths;
        let marker = paths.run_marker();
        let fail = |text: &str| {
            self.env.logger.error(text);
            Error::failure("Could not preserve the unfinished run marker for recovery.")
        };
        // V-185: the night reported itself only if the marker cleared here was
        // that of a failed run; an older one proves nothing.
        let reported = self.run_file("night-reported");
        let _ = fs::remove_file(&reported);
        if let Ok(meta) = fs::symlink_metadata(&marker) {
            if !meta.file_type().is_file() {
                return Err(fail("The active-run marker is not a regular file."));
            }
            if marker_reported_itself(&marker) {
                let _ = fs::write(&reported, "");
            }
            // V-207: no archive file; what the marker said goes to the log and
            // the history, then the marker is cleared.
            let said = fs::read_to_string(&marker)
                .ok()
                .and_then(|text| toml::from_str::<crate::state::Marker>(&text).ok())
                .map_or_else(
                    || "an unreadable marker".to_owned(),
                    |m| {
                        format!(
                            "run {} ({}), phase {}, exit status {}",
                            m.run_id,
                            m.describe(),
                            m.phase,
                            m.exit_status
                                .map_or_else(|| "none".to_owned(), |s| s.to_string())
                        )
                    },
                );
            fs::remove_file(&marker)
                .map_err(|_| fail("Cannot clear the unfinished run marker."))?;
            // Transition (V-207): the archive of the older format has no use.
            let _ = fs::remove_file(boot::legacy_interrupted_archive(paths));
            self.env.logger.warn(&format!(
                "The unfinished run marker was cleared for recovery: {said}."
            ));
            if let Some(history) = self.env.history {
                history.record(
                    self.env.logger,
                    self.env.now,
                    "marker",
                    None,
                    &[("said", json!(said))],
                );
            }
        }
        if let Some(text) = self.state.begin(
            proof,
            self.run_id(),
            &boot.id,
            std::process::id(),
            self.env.now,
        )? {
            self.env.logger.warn(&text);
        }
        self.phase("boot-inspect");
        if boot.kind == Kind::UnplannedReboot {
            let reason = format!(
                "Unplanned reboot detected (previous boot id: {}).",
                boot.previous_id
            );
            self.env.recorder().note_incident("boot", &reason, None);
            self.alert_once(
                "unplanned-reboot",
                Level::Alert(Why::ServiceDown),
                "AXIOM detected an unplanned reboot",
                &format!(
                    "The server restarted without a planned reboot marker. Boot recovery verifies Docker, the data mounts{} the managed services.",
                    self.env.and_aio()
                ),
            );
            self.keep_evidence(boot, &reason, None);
        }
        Ok(())
    }

    fn require_docker(&self, boot: &Boot) -> Result<()> {
        self.phase("boot-wait-docker");
        let wait = self.waiting();
        let working = retry(
            DOCKER_ATTEMPTS,
            DOCKER_DELAY,
            |pause| (self.sleep)(pause),
            |n| {
                let out = self.command(Duration::from_secs(30), &["info"]);
                if out.success() {
                    Attempt::Done(true)
                } else {
                    self.wait_note(
                        &wait,
                        &format!(
                            "Still retrying run_command (attempt {n} of {DOCKER_ATTEMPTS} failed, status {})",
                            out.status_number()
                        ),
                    );
                    Attempt::Retry(false)
                }
            },
        );
        if working {
            return Ok(());
        }
        let reason = "Docker did not become functional after the boot.";
        self.env.recorder().note_incident("boot", reason, None);
        self.alert_once(
            "docker",
            Level::Alert(Why::ServiceDown),
            "AXIOM boot recovery failed: Docker is not functional",
            "Docker did not respond in time after the boot. No data-dependent services were started. Inspect the incident files and Docker on the server.",
        );
        self.keep_evidence(boot, reason, None);
        // V-244: nothing was verified, so the marker stays as the evidence
        // for the next check (see `run`, V-177).
        Err(Error::failure(
            "Boot recovery stopped: Docker is not functional.",
        ))
    }

    /// The data filesystems must be mounted. Never mounts anything.
    fn check_mounts(&self) -> bool {
        let mut missing = false;
        for mount in self.env.paths.required_mounts() {
            let shown = mount.display().to_string();
            let command = Command::new("mountpoint", &["-q", "--", &shown], STORAGE_PROBE);
            let mounted = self.env.runner.run(&command).is_ok_and(|out| out.success());
            if !mounted {
                self.env.logger.error(&format!(
                    "A required filesystem is not mounted or does not respond: {shown}."
                ));
                missing = true;
            }
        }
        !missing
    }

    fn require_mounts(&self, boot: &Boot) -> Result<()> {
        self.phase("boot-check-mounts");
        if self.check_mounts() {
            return Ok(());
        }
        let details = self.mount_diagnostics();
        let reason =
            "A required filesystem is not mounted; no data-dependent services were started.";
        self.env
            .recorder()
            .note_incident("boot", reason, Some(&details));
        self.alert_once(
            "mounts",
            Level::Alert(Why::ServiceDown),
            "AXIOM boot recovery failed: required mount is missing",
            "A required filesystem is not mounted. No data-dependent services were started. See the incident files on the server.",
        );
        self.keep_evidence(boot, reason, Some(&details));
        // V-244: nothing was verified, so the marker stays as the evidence
        // for the next check (see `run`, V-177).
        Err(Error::failure(
            "Boot recovery stopped: a required filesystem is not mounted.",
        ))
    }

    // ---- services ----------------------------------------------------

    fn start_all_managed(&self) -> bool {
        let mut ok = true;
        for file in self.compose {
            self.phase("boot-start-services");
            if !self
                .command(Duration::from_mins(5), &["compose", "-f", file, "up", "-d"])
                .success()
            {
                self.env
                    .logger
                    .error(&format!("Starting all services of {file} failed."));
                ok = false;
            }
        }
        ok
    }

    fn start_aio(&self, proof: &MaintenanceLock) -> bool {
        let logger = self.env.logger;
        // V-180: starting the containers does not touch the Borg repository,
        // so a running repository check does not hold it back.
        let control = Control::new(self.env, "", self.sleep, self.clock);
        match control.start(proof) {
            Ok(_) => true,
            Err(reason) => {
                logger.warn(&format!(
                    "AIO start was not confirmed during boot recovery: {reason}"
                ));
                false
            }
        }
    }

    fn mastercontainer_running(&self) -> bool {
        let out = self.command(
            Duration::from_secs(15),
            &[
                "inspect",
                "--format",
                "{{.State.Running}}",
                "nextcloud-aio-mastercontainer",
            ],
        );
        out.success() && out.stdout.trim_end_matches('\n') == "true"
    }

    /// Brings AIO into a verified running state, never issuing a control
    /// request from an unverified state.
    fn ensure_aio_running(&self, proof: &MaintenanceLock) -> bool {
        if !self.env.aio {
            return true;
        }
        let logger = self.env.logger;
        let wait = self.waiting();
        let inspect = || self.env.inspect_aio();
        let mut found = inspect();
        if found.state == AioState::Unavailable {
            logger.warn("Waiting for the AIO mastercontainer to start.");
            let up = retry(
                30,
                Duration::from_secs(10),
                |pause| (self.sleep)(pause),
                |n| {
                    if self.mastercontainer_running() {
                        Attempt::Done(true)
                    } else {
                        self.wait_note(
                            &wait,
                            &format!(
                                "Still retrying recovery_mastercontainer_running (attempt {n} of 30 failed, status 1)"
                            ),
                        );
                        Attempt::Retry(false)
                    }
                },
            );
            if !up {
                logger.warn("The AIO mastercontainer did not become available.");
                return false;
            }
            found = inspect();
        }
        for attempt in 1..=AIO_SETTLE_ATTEMPTS {
            if !matches!(found.state, AioState::Busy | AioState::Unknown) {
                break;
            }
            self.wait_note(
                &wait,
                &format!(
                    "AIO is still {} after the boot ({}); check {attempt} of {AIO_SETTLE_ATTEMPTS}",
                    found.state, found.reason
                ),
            );
            (self.sleep)(AIO_SETTLE_DELAY);
            found = inspect();
        }
        match found.state {
            AioState::Idle | AioState::Off => true,
            AioState::Degraded => {
                logger.warn(&format!(
                    "AIO is running in a degraded state: {}",
                    found.reason
                ));
                true
            }
            AioState::Stopped => self.start_aio(proof),
            AioState::Busy | AioState::Unknown => {
                logger.warn(&format!(
                    "AIO did not reach a settled state during boot recovery (state: {}; {}).",
                    found.state, found.reason
                ));
                false
            }
            AioState::Unavailable => {
                logger.warn("The AIO mastercontainer stopped again during boot recovery.");
                false
            }
            other => {
                logger.warn(&format!(
                    "AIO is {other}; boot recovery will not start it ({}).",
                    found.reason
                ));
                false
            }
        }
    }

    fn verify_services(
        &self,
        managed: &Managed<'_>,
        plan: &[(String, Option<Vec<String>>)],
    ) -> bool {
        let logger = self.env.logger;
        for (file, wanted) in plan {
            if wanted.as_ref().is_some_and(Vec::is_empty) {
                continue;
            }
            let Ok(running) = managed.running_services(file) else {
                logger.warn(&format!("Could not verify running services for {file}."));
                return false;
            };
            let names: Vec<String> = if let Some(names) = wanted {
                names.clone()
            } else {
                let out = self.command(
                    Duration::from_secs(30),
                    &["compose", "-f", file, "config", "--services"],
                );
                if !out.success() {
                    logger.warn(&format!("Could not list the defined services of {file}."));
                    return false;
                }
                let names: Vec<String> = out
                    .stdout
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_owned)
                    .collect();
                if names.is_empty() {
                    logger.warn(&format!(
                        "{file} defines no services; the fallback start cannot be verified."
                    ));
                    return false;
                }
                names
            };
            for service in names {
                // V-504: without a recorded state a one-shot service is
                // expected too; having done its work, it is fine.
                if !running.contains(&service)
                    && (wanted.is_some() || !self.ran_to_its_end(file, &service))
                {
                    logger.warn(&format!(
                        "Service {service} in {file} is not running after recovery."
                    ));
                    return false;
                }
            }
        }
        true
    }

    /// Whether `service` is a one-shot that ended well: its container exited
    /// with status 0 and Compose is not told to restart it. Every doubt is no.
    fn ran_to_its_end(&self, file: &str, service: &str) -> bool {
        let limit = Duration::from_secs(30);
        let json = |args: &[&str]| {
            let out = self.command(limit, args);
            out.success().then_some(out.stdout)
        };
        let Some(ps) = json(&[
            "compose", "-f", file, "ps", "-a", "--format", "json", service,
        ]) else {
            return false;
        };
        // One object per line, or one list (older Compose).
        let containers: Vec<serde_json::Value> = serde_json::from_str(ps.trim())
            .ok()
            .and_then(|v: serde_json::Value| v.as_array().cloned())
            .unwrap_or_else(|| {
                ps.lines()
                    .filter_map(|l| serde_json::from_str(l).ok())
                    .collect()
            });
        let ended = !containers.is_empty()
            && containers
                .iter()
                .all(|c| c["State"] == "exited" && c["ExitCode"] == 0);
        ended
            && json(&["compose", "-f", file, "config", "--format", "json"])
                .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                .is_some_and(|config| {
                    let restart = &config["services"][service]["restart"];
                    config["services"][service].is_object()
                        && (restart.is_null() || restart == "no")
                })
    }

    /// Mounts, AIO health and the started services.
    fn verify_post_boot(
        &self,
        managed: &Managed<'_>,
        plan: &[(String, Option<Vec<String>>)],
    ) -> bool {
        if !self.check_mounts() {
            return false;
        }
        let found = self.env.inspect_aio();
        match found.state {
            AioState::Idle | AioState::Off => {}
            AioState::Degraded => self.env.logger.warn(&format!(
                "AIO state after boot recovery: degraded ({}).",
                found.reason
            )),
            other => {
                self.env.logger.warn(&format!(
                    "AIO state after boot recovery: {other} ({}).",
                    found.reason
                ));
                return false;
            }
        }
        self.verify_services(managed, plan)
    }

    // ---- ending ------------------------------------------------------

    /// After a verified restart from the nightly run, the night is complete.
    fn settle_nightly(&self) -> bool {
        crate::nightly::state::settle_reboot_pending(self.env.paths, self.env.now).is_ok()
    }

    fn confirm_planned_reboot(&self) -> bool {
        let file = self.env.paths.planned_reboot_file();
        let why = crate::kv::value(&file, "reason");
        let reason = why
            .as_ref()
            .map_or(String::new(), |r| format!(" (reason: {r})"));
        let summary = crate::kv::value(&file, "summary").map_or(String::new(), |s| {
            format!(" Summary of the run before the reboot: {s}")
        });
        let from_nightly = !summary.is_empty();
        if fs::remove_file(&file).is_err() {
            self.env
                .logger
                .error("Could not remove the planned-reboot marker.");
            return false;
        }
        if let Some(history) = self.env.history {
            history.record(
                self.env.logger,
                self.env.now,
                "rbt",
                Some(self.run_id()),
                &[
                    ("why", json!(why.as_deref().unwrap_or("unknown"))),
                    ("st", json!("ok")),
                ],
            );
        }
        let text = format!(
            "The server restarted as planned{reason}. Docker, mounts{} managed services were verified.{summary}",
            self.env.and_aio()
        );
        if from_nightly {
            if !self.settle_nightly() {
                self.env
                    .logger
                    .warn("Could not update the nightly result after the verified restart.");
            }
            // One message per night: the restart announcement carried the
            // report; a verified restart is only logged.
            self.env.logger.info(&text);
            return true;
        }
        self.env
            .notify
            .notify(Level::Info, "AXIOM planned reboot completed", &text, None);
        true
    }

    /// After a verified recovery: drop the recorded plan, record the boot,
    /// confirm a planned reboot.
    fn commit(&self, boot: &Boot, source: Source) -> bool {
        let mut ok = true;
        let plan_file = self.env.paths.backup_services_file();
        // An unusable plan (fallback source) is as obsolete as a used one
        // once every managed service is verified; left behind it would start
        // the fallback again and block the next maintenance run.
        let obsolete = source == Source::Recorded
            || (source == Source::Fallback && fs::symlink_metadata(&plan_file).is_ok());
        if obsolete && fs::remove_file(&plan_file).is_err() {
            self.env
                .logger
                .error("Could not remove the verified service-state file.");
            ok = false;
        } else if obsolete && source == Source::Fallback {
            self.env
                .logger
                .warn("The unusable service-state file was removed after the verified fallback.");
        }
        if boot::record(self.env.paths, &boot.id, self.env.now).is_err() {
            ok = false;
        }
        if boot.kind == Kind::PlannedReboot && ok && !self.confirm_planned_reboot() {
            ok = false;
        }
        ok
    }

    /// Whether the marker archived by this recovery belonged to a run that
    /// ended with a failure and reported it itself (V-185: bound to this
    /// recovery, not to whatever `last-interrupted-run` holds).
    fn night_already_reported(&self) -> bool {
        self.run_file("night-reported").exists()
    }

    fn fail_incomplete(&self, boot: &Boot) -> Error {
        let reason = "Boot recovery finished with an unverified system state.";
        self.env.recorder().note_incident("boot", reason, None);
        // V-183: a night that failed on its own has told the operator already
        // (report and alert); the recovery that follows says the same in the
        // silent info room. The monitor still raises what stays down.
        // V-185: one flag per level; the delivered info must not swallow the
        // alert of a later attempt for the same incident.
        let (level, key) = if self.night_already_reported() {
            (Level::Info, "recovery-incomplete-info")
        } else {
            (Level::Alert(Why::ServiceDown), "recovery-incomplete")
        };
        self.alert_once(
            key,
            level,
            "AXIOM boot recovery is incomplete",
            if self.env.aio {
                "Boot recovery could not verify every service, mount or AIO state. The evidence is preserved in the state and incident files; check the server."
            } else {
                "Boot recovery could not verify every service or mount. The evidence is preserved in the state and incident files; check the server."
            },
        );
        self.keep_evidence(boot, reason, None);
        Error::failure(reason)
    }

    /// `axiom boot recover`.
    ///
    /// # Errors
    /// Exit 1 when the recovery stopped or could not be verified (the alert
    /// was sent), exit 3 without a readable boot id.
    #[allow(clippy::too_many_lines)]
    pub fn run(&self) -> Result<()> {
        let logger = self.env.logger;
        // The check every 10 minutes leaves a running nightly alone; the
        // nightly runs its own recovery step when it needs one.
        if !self.nightly_step && self.locks.is_held("nightly") {
            logger.info("A nightly run is active; the recovery check is left to it.");
            return Ok(());
        }
        if !self.nightly_step {
            // V-234: a night that broke off never sent its report.
            crate::nightly::alerts::flush(self.env.paths, self.env.notify, logger);
        }
        let Some(proof) = self.locks.maintenance()? else {
            // Another run works on the services; the next check looks again
            // (V-124).
            if self.scheduled && !self.nightly_step {
                logger.info(
                    "A maintenance run is active; the recovery check is left to the next run.",
                );
                return Ok(());
            }
            return Err(Error::failure(
                "Another AXIOM maintenance run is active; boot recovery was not started.",
            ));
        };
        let mut boot = boot::classify(self.env)
            .map_err(|_| Error::config("Boot recovery could not determine the current boot id."))?;
        if boot.kind == Kind::SameBoot {
            self.discard_stale_planned_reboot(&boot)
                .map_err(|_| Error::failure("Cannot clear the stale planned-reboot marker."))?;
        }
        if !self.decide(&mut boot)? {
            return Ok(());
        }
        // A hand-started recovery is a new request of the operator: it gets a
        // fresh budget (V-177); only the scheduled check and the nightly step
        // are limited per boot.
        // A damaged counter is still never taken for zero (V-110).
        if !self.scheduled && !self.nightly_step {
            let file = self.run_file("recovery-attempts-boot-recovery");
            let valid = fs::read_to_string(&file).is_ok_and(|text| {
                let line = text.lines().next().unwrap_or("");
                !line.is_empty() && line.len() <= 4 && line.bytes().all(|b| b.is_ascii_digit())
            });
            if valid {
                let _ = fs::remove_file(&file);
            }
        }
        match self.attempt_budget() {
            Budget::Allowed => {}
            Budget::Exhausted => {
                self.alert_once(
                    "attempts",
                    Level::Alert(Why::ActionNeeded("axiom boot recover")),
                    "AXIOM boot recovery attempts exhausted",
                    &format!("Boot recovery was attempted {MAX_ATTEMPTS} times during this boot without verified success. No further automatic attempts are made; manual inspection is required."),
                );
                return Err(Error::failure(
                    "Boot recovery attempts are exhausted for this boot; manual inspection is required.",
                ));
            }
            Budget::Damaged(why) => {
                self.alert_once(
                    "attempts",
                    Level::Alert(Why::ActionNeeded("axiom boot recover")),
                    "AXIOM boot recovery counter damaged",
                    &format!("The attempt counter of boot recovery is unusable ({why}). The budget of this boot cannot be known, so no further automatic attempts are made; manual inspection is required."),
                );
                return Err(Error::failure(format!(
                    "The boot recovery attempt counter is unusable ({why}); no further automatic attempts, manual inspection is required."
                )));
            }
        }
        self.begin_run(&proof, &boot)?;
        self.require_docker(&boot)?;
        self.require_mounts(&boot)?;

        self.phase("boot-recovery");
        let mut managed = Managed::new(self.env, self.state, self.compose, self.clock, self.sleep);
        let recorded = managed.load_recorded();
        if recorded {
            managed.drop_undefined()?;
        }
        let (source, plan): (Source, Plan) = if recorded {
            logger.info(
                "Recorded service state found; only previously running services will be started.",
            );
            let plan = managed
                .recorded()
                .iter()
                .map(|(f, s)| (f.clone(), Some(s.clone())))
                .collect();
            (Source::Recorded, plan)
        } else {
            if self.env.paths.backup_services_file().exists() {
                logger.warn("The recorded service state is unreadable; falling back to starting all managed services.");
            }
            logger.info("No recorded service state found; all managed services will be started.");
            (
                Source::Fallback,
                self.compose.iter().map(|f| (f.clone(), None)).collect(),
            )
        };

        let mut healthy = match source {
            // The plan file stays until the verification succeeded.
            Source::Recorded => managed.restore(true),
            Source::Fallback => self.start_all_managed(),
        };
        healthy &= self.ensure_aio_running(&proof);

        self.phase("boot-verify");
        let wait = self.waiting();
        let verified = retry(
            VERIFY_ATTEMPTS,
            VERIFY_DELAY,
            |pause| (self.sleep)(pause),
            |n| {
                if self.verify_post_boot(&managed, &plan) {
                    Attempt::Done(true)
                } else {
                    self.wait_note(
                        &wait,
                        &format!(
                            "Still retrying recovery_verify_post_boot (attempt {n} of {VERIFY_ATTEMPTS} failed, status 1)"
                        ),
                    );
                    Attempt::Retry(false)
                }
            },
        );

        if healthy && verified {
            managed.report_not_staying_up();
            let committed = self.commit(&boot, source);
            self.finish_marker();
            if committed {
                // After a planned reboot the confirmation is the report.
                if boot.kind != Kind::PlannedReboot {
                    self.env.notify.notify(
                        Level::Info,
                        "AXIOM boot recovery completed",
                        &format!(
                            "Docker, the data mounts{} the managed services are verified after the boot.",
                            self.env.and_aio()
                        ),
                        None,
                    );
                }
                if !self.reset_budget() {
                    logger.warn("Could not reset the recovery attempt budget.");
                }
                logger.info("Boot recovery completed and verified.");
                return Ok(());
            }
        } else {
            // V-177: an unverified recovery keeps its run marker. It is the
            // only evidence when no service plan exists (the nightly had
            // already restored its services and removed the plan, and AIO
            // was left stopped, 2026-12-20): without it the next check says
            // "nothing to recover" and nobody tries again. The marker also
            // keeps maintenance blocked while the system is not verified.
            logger.warn(
                "Boot recovery is not verified; the run marker stays so that the next check tries again.",
            );
        }
        Err(self.fail_incomplete(&boot))
    }
}

impl Kind {
    /// The word in evidence files.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FirstRecord => "first-record",
            Self::SameBoot => "same-boot",
            Self::RecoveryPending => "recovery-pending",
            Self::PlannedReboot => "planned-reboot",
            Self::UnplannedReboot => "unplanned-reboot",
        }
    }
}

#[cfg(test)]
mod tests;

/// Whether the marker at `file` is of a run that failed and reported itself.
fn marker_reported_itself(file: &std::path::Path) -> bool {
    fs::read_to_string(file)
        .ok()
        .and_then(|text| toml::from_str::<crate::state::Marker>(&text).ok())
        .is_some_and(|m| m.reported_itself())
}
