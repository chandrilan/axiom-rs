//! Controlling Nextcloud AIO: stop and start the service containers and run
//! the daily backup of the mastercontainer, with the verification that the
//! backup really finished.
//!
//! Everything here changes AIO, so every call needs proof of the two locks
//! that keep other AXIOM jobs away: the maintenance lock and the exclusive
//! lock of the `aio-borg` repository.

use super::{Inspection, State, Wait, Waited, inspect};
use crate::backup::DISK_MAX_PERCENT;
use crate::error::{Error, Result};
use crate::exec::{Command, LogOptions, Output, Runner, run_or_stop, tail_lines};
use crate::job::Env;
use crate::lock::{Lock, MaintenanceLock};
use crate::record::Evidence;
use crate::services::Managed;
use crate::storage;
use regex::Regex;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const MASTER: &str = "nextcloud-aio-mastercontainer";
const BORG: &str = "nextcloud-aio-borgbackup";
const WATCHTOWER: &str = "nextcloud-aio-watchtower";
const WATCHTOWER_LINE: &str =
    "Something seems to be wrong: Watchtower should be started at this step.";
const UPDATE_LINE: &str = "Starting mastercontainer update...";
const BACKUP_RUNNING: &str = "/mnt/docker-aio-config/data/daily_backup_running";
const BACKUP_TIME: &str = "/mnt/docker-aio-config/data/daily_backup_time";
/// After a start, a backup or an update Docker may call a container
/// `unhealthy` for many minutes (new Nextcloud image, `occ upgrade`):
/// 120 x 30 s, one hour at most (V-135).
pub(crate) const PATIENT_ATTEMPTS: u32 = 120;
pub(crate) const PATIENT_DELAY: Duration = Duration::from_secs(30);
const SHORT: Duration = Duration::from_secs(15);
/// The daily backup may run this long.
pub const BACKUP_LIMIT: Duration = Duration::from_hours(6);
const CONTROL_LIMIT: Duration = Duration::from_mins(15);
const ATTEMPTS: u32 = 3;
/// How often a stopped AIO is looked at (10 s apart) before AXIOM starts it
/// after a backup-only script call.
const STOPPED_LOOKS: u32 = 3;
/// How long AIO may need to start the backup it resumes after the
/// mastercontainer update: a lock file that is "not running" before it was
/// ever seen running does not yet mean "finished" (V-068).
const RESUME_GRACE: i64 = 300;
/// How often the stopped state is looked at after the stop script.
const STOP_WAIT_ATTEMPTS: u32 = 60;
/// 12 x 10 s: two minutes for the mastercontainer after a Docker restart.
const MASTER_WAIT_ATTEMPTS: u32 = 12;
/// 30 x 10 s: five minutes for AIO to leave "busy" while its containers
/// start after a Docker restart.
pub const BUSY_WAIT_ATTEMPTS: u32 = 30;
/// The pause between two inspections after a restart.
pub const WAIT_DELAY: Duration = Duration::from_secs(10);
const WAIT_NOTE_AFTER: i64 = 30;
const WAIT_NOTE_EVERY: i64 = 300;

fn error_pattern() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(
            r"(?im)Something seems to be wrong|could not|unable to|not successful|(^|\s)(error|exception|fatal|failed)(:|\s|$)",
        )
        .expect("a valid pattern")
    })
}

fn borg_error_pattern() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(
            r"(?im)Backup failed|Failed to prune|Failed to compact|Could not|Something is wrong|(^|\s)(error|exception|fatal|failed)(:|\s|$)",
        )
        .expect("a valid pattern")
    })
}

fn borg_file_line() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"^[AMUdbchsfxC?-] +/").expect("a valid pattern"))
}

/// Whether the log of the AIO Borg container reports a problem. The file
/// lines of `--list` (`A /path`, `M /path`, ...) name files of the user and
/// say nothing about the run: a file called "failed upload.txt" is no failure
/// (V-192). The status `E` (a file that could not be read) stays.
#[must_use]
pub fn borg_log_has_error(log: &str) -> bool {
    let judged: Vec<&str> = log
        .lines()
        .filter(|l| !borg_file_line().is_match(l))
        .collect();
    borg_error_pattern().is_match(&judged.join("\n"))
}

/// Whether an output of the AIO script reports a problem.
#[must_use]
pub fn output_has_error(text: &str) -> bool {
    error_pattern().is_match(text)
}

fn container_id(text: &str) -> Option<&str> {
    let id = text.trim_end_matches('\n');
    (id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).then_some(id)
}

/// The proof that the maintenance lock and the exclusive `aio-borg`
/// repository lock are held.
#[derive(Clone, Copy)]
pub struct Held<'l> {
    maintenance: &'l MaintenanceLock,
    _repository: &'l Lock,
}

impl<'l> Held<'l> {
    /// The maintenance lock behind the proof.
    #[must_use]
    pub fn maintenance(&self) -> &'l MaintenanceLock {
        self.maintenance
    }

    /// # Errors
    /// Fails if `repository` is not the lock of the `aio-borg` repository.
    pub fn new(maintenance: &'l MaintenanceLock, repository: &'l Lock) -> Result<Self> {
        if repository.name() != "repository-aio-borg" {
            return Err(Error::failure(
                "The exclusive aio-borg repository lock is not held.",
            ));
        }
        Ok(Self {
            maintenance,
            _repository: repository,
        })
    }
}

/// Progress notes of a long wait: after 30 s, then every 5 minutes.
struct Note {
    start: i64,
    last: Option<i64>,
}

/// What AIO control needs from the outside world.
pub struct Control<'a> {
    pub env: &'a Env<'a>,
    /// Sleeps; replaced in tests.
    pub sleep: &'a dyn Fn(Duration),
    /// Seconds since the epoch, read again each time.
    pub clock: &'a dyn Fn() -> i64,
    /// How often the lock file of a resumed backup is looked at.
    pub poll: Duration,
    /// How long that lock file may stay uninspectable.
    pub unknown_limit: Duration,
    hostname: String,
    started: Instant,
}

impl<'a> Control<'a> {
    #[must_use]
    pub fn new(
        env: &'a Env<'a>,
        hostname: &str,
        sleep: &'a dyn Fn(Duration),
        clock: &'a dyn Fn() -> i64,
    ) -> Self {
        Self {
            hostname: hostname.to_owned(),
            env,
            sleep,
            clock,
            poll: Duration::from_secs(30),
            unknown_limit: Duration::from_mins(10),
            started: Instant::now(),
        }
    }

    fn note(&self) -> Note {
        Note {
            start: (self.clock)(),
            last: None,
        }
    }

    fn say(&self, note: &mut Note, text: &str) {
        let now = (self.clock)();
        let waited = now - note.start;
        if waited >= WAIT_NOTE_AFTER && note.last.is_none_or(|l| now - l >= WAIT_NOTE_EVERY) {
            note.last = Some(now);
            self.env
                .logger
                .info(&format!("{text} (waiting for {waited}s)"));
        }
    }

    fn docker(&self, limit: Duration, args: &[&str]) -> Output {
        let command = Command::new("docker", args, limit);
        run_or_stop(
            self.env.runner,
            self.env.logger,
            &command,
            LogOptions::default(),
        )
    }

    /// One inspection of AIO.
    #[must_use]
    pub fn inspect(&self) -> Inspection {
        inspect(self.env.runner, self.env.logger)
    }

    /// Waits for an idle AIO (see [`Wait::until_idle`]).
    #[must_use]
    pub fn wait_until_idle(&self, attempts: u32, delay: Duration, stopped_allowed: u32) -> Waited {
        self.wait_until_settled(attempts, delay, stopped_allowed, false)
    }

    /// Waits for an idle AIO after something started or restarted it;
    /// `unhealthy` counts as still starting (V-135, see [`Wait::until_settled`]).
    #[must_use]
    pub fn wait_until_settled(
        &self,
        attempts: u32,
        delay: Duration,
        stopped_allowed: u32,
        patient: bool,
    ) -> Waited {
        let elapsed = || self.started.elapsed();
        let wait = Wait {
            runner: self.env.runner,
            logger: self.env.logger,
            sleep: self.sleep,
            elapsed: &elapsed,
        };
        wait.until_settled(attempts, delay, stopped_allowed, patient)
            .unwrap_or_else(|_| Waited {
                ready: false,
                last: self.inspect(),
            })
    }

    /// Only the mastercontainer runs among the AIO containers.
    #[must_use]
    pub fn services_stopped(&self) -> bool {
        let out = self.docker(SHORT, &["ps", "--format", "{{.Names}}"]);
        if !out.success() {
            self.env
                .logger
                .warn("Could not inspect running AIO containers.");
            return false;
        }
        let mut master = false;
        for name in out.combined().lines().filter(|l| !l.is_empty()) {
            if name == MASTER {
                master = true;
            } else if name.starts_with("nextcloud-aio-") {
                self.env
                    .logger
                    .warn(&format!("AIO service container {name} is still running."));
                return false;
            }
        }
        if !master {
            self.env
                .logger
                .warn("The AIO mastercontainer is not confirmed running.");
        }
        master
    }

    /// The control script of the mastercontainer with one switch.
    fn control_script(&self, mode: &str) -> Output {
        self.env
            .logger
            .info(&format!("Requesting the AIO control script ({mode})."));
        self.docker(
            CONTROL_LIMIT,
            &[
                "exec",
                "--env",
                &format!("{mode}=1"),
                MASTER,
                "/daily-backup.sh",
            ],
        )
    }

    /// `STOP_CONTAINERS`, accepted only from an idle AIO and successful only
    /// when every service container is stopped. `Err` carries the reason.
    ///
    /// # Errors
    /// The reason why the stop was not confirmed.
    pub fn stop(&self, _held: Held<'_>) -> std::result::Result<String, String> {
        let state = self.inspect();
        if state.state == State::Stopped {
            return if self.services_stopped() {
                Ok("AIO service containers were already stopped; only the mastercontainer remains running.".to_owned())
            } else {
                Err(
                    "AIO reports stopped, but at least one service container is still running."
                        .to_owned(),
                )
            };
        }
        if !self.wait_until_idle(60, Duration::from_secs(30), 0).ready {
            return Err("AIO did not reach idle before the stop request.".to_owned());
        }
        let out = self.control_script("STOP_CONTAINERS");
        if output_has_error(&out.combined()) {
            return Err("The AIO stop script output contains an error indication.".to_owned());
        }
        // The script may return before AIO reports the stopped state.
        let mut after = self.inspect();
        for _ in 0..STOP_WAIT_ATTEMPTS {
            if after.state == State::Stopped {
                break;
            }
            (self.sleep)(self.poll);
            after = self.inspect();
        }
        if after.state != State::Stopped {
            return Err(format!(
                "AIO did not reach the stopped state (state: {}; command status: {}).",
                after.state,
                out.status_number()
            ));
        }
        if !self.services_stopped() {
            return Err(
                "At least one AIO service container is still running or could not be inspected."
                    .to_owned(),
            );
        }
        Ok(
            "All AIO service containers are stopped; only the mastercontainer remains running."
                .to_owned(),
        )
    }

    /// `START_CONTAINERS`, used only from a confirmed stopped state; success
    /// means Nextcloud runs, Apache is healthy and maintenance has ended.
    /// Starting needs the maintenance lock only, not the AIO Borg repository:
    /// a repository check must not keep Nextcloud down (V-180).
    ///
    /// # Errors
    /// The reason why the start was not confirmed.
    pub fn start(&self, _proof: &MaintenanceLock) -> std::result::Result<String, String> {
        let state = self.inspect();
        if state.state != State::Stopped {
            return Err(format!(
                "AIO is not in a confirmed stopped state (state: {}); start was not requested.",
                state.state
            ));
        }
        if !self.services_stopped() {
            return Err(
                "AIO service containers were not all stopped before the start request.".to_owned(),
            );
        }
        let out = self.control_script("START_CONTAINERS");
        if output_has_error(&out.combined()) {
            return Err("The AIO start script output contains an error indication.".to_owned());
        }
        if !self
            .wait_until_settled(PATIENT_ATTEMPTS, PATIENT_DELAY, 6, true)
            .ready
        {
            return Err(format!(
                "AIO did not reach a healthy idle state after start (command status: {}).",
                out.status_number()
            ));
        }
        Ok("AIO Nextcloud is running, Apache is healthy, and maintenance has ended.".to_owned())
    }

    /// Docker and containerd packages and a reboot need everything stopped:
    /// AIO and every managed Compose project. Returns the last AIO
    /// inspection with the verdict.
    pub fn verify_quiescence(
        &self,
        managed: &Managed<'_>,
    ) -> (Inspection, std::result::Result<(), String>) {
        let state = self.inspect();
        if state.state != State::Stopped {
            let reason = format!(
                "AIO service state is {}, not confirmed stopped.",
                state.state
            );
            return (state, Err(reason));
        }
        if !self.services_stopped() {
            return (
                state,
                Err("At least one AIO service container is still running or could not be inspected."
                    .to_owned()),
            );
        }
        if !managed.all_stopped() {
            return (
                state,
                Err("At least one managed Compose service is still running or could not be inspected."
                    .to_owned()),
            );
        }
        (state, Ok(()))
    }

    /// Starts AIO again after it was stopped, from a verified state only.
    /// Right after a Docker restart the mastercontainer may not be up yet
    /// ("unavailable"); AIO also reports "busy" or "unknown" for a while
    /// after its containers start; each wait has its own bound. Returns
    /// whether AIO runs, with the last inspection.
    #[must_use]
    pub fn restore_aio(&self, held: Option<Held<'_>>) -> (bool, Inspection) {
        let _cleanup = crate::signals::CleanupGuard::begin();
        let mut state = self.inspect();
        let (mut master_wait, mut busy_wait) = (0, 0);
        loop {
            if state.state == State::Unavailable && master_wait < MASTER_WAIT_ATTEMPTS {
                master_wait += 1;
            } else if matches!(state.state, State::Busy | State::Unknown)
                && busy_wait < BUSY_WAIT_ATTEMPTS
            {
                busy_wait += 1;
            } else {
                break;
            }
            (self.sleep)(WAIT_DELAY);
            state = self.inspect();
        }
        let ok = match state.state {
            State::Idle | State::Degraded => true,
            State::Stopped => {
                let started = match held {
                    Some(held) => self.start(held.maintenance()),
                    None => Err("AIO start requires the AXIOM maintenance lock and exclusive aio-borg repository lock.".to_owned()),
                };
                match started {
                    Ok(_) => true,
                    Err(reason) => {
                        self.env.notify.notify(
                            crate::notify::Level::Alert,
                            "Nextcloud AIO restart not confirmed",
                            &reason,
                            None,
                        );
                        false
                    }
                }
            }
            other => {
                let (level, text) = crate::streak::level(
                    self.env.paths,
                    "aio-restart-deferred",
                    self.env.now,
                    &format!(
                        "AIO is in state {other} ({}); AXIOM will not issue a start request from an unverified state.",
                        state.reason
                    ),
                );
                self.env
                    .notify
                    .notify(level, "Nextcloud AIO restart deferred", &text, None);
                false
            }
        };
        (ok, state)
    }

    /// Puts the managed Compose services and AIO back after a stop. Runs on
    /// the normal path and from the cleanup after an interrupted run;
    /// `aio_stopped` is cleared once AIO runs again. Returns whether
    /// everything is restored.
    pub fn restore_all(
        &self,
        managed: &mut Managed<'_>,
        aio_stopped: &mut bool,
        held: Option<Held<'_>>,
    ) -> bool {
        let _cleanup = crate::signals::CleanupGuard::begin();
        if (managed.stopped() || *aio_stopped)
            && !crate::updates::wait_for_docker(self.env, self.sleep)
        {
            self.env.notify.notify(
                crate::notify::Level::Alert,
                "AXIOM Docker recovery deferred",
                "The Docker daemon did not become responsive; managed services and AIO were not started blindly.",
                None,
            );
            return false;
        }
        let mut failed = false;
        if managed.stopped() && !managed.restore(false) {
            failed = true;
        }
        if *aio_stopped {
            if self.restore_aio(held).0 {
                *aio_stopped = false;
            } else {
                failed = true;
            }
        }
        !failed
    }

    fn master_id(&self) -> Option<String> {
        let out = self.docker(SHORT, &["inspect", "--format", "{{.Id}}", MASTER]);
        if !out.success() {
            return None;
        }
        container_id(&out.combined()).map(str::to_owned)
    }

    /// The replacement mastercontainer runs with the expected id and
    /// answers `docker exec`.
    fn master_answers(&self, expected: &str) -> bool {
        let out = self.docker(
            SHORT,
            &["inspect", "--format", "{{.State.Running}} {{.Id}}", MASTER],
        );
        if !out.success() {
            return false;
        }
        let text = out.combined();
        let mut fields = text.split_whitespace();
        fields.next() == Some("true")
            && fields.next() == Some(expected)
            && self.docker(SHORT, &["exec", MASTER, "true"]).success()
    }

    /// Waits for the mastercontainer with `expected` to answer; a running
    /// Borg container does not matter.
    fn wait_for_master_api(&self, expected: &str, attempts: u32, delay: Duration) -> bool {
        let mut note = self.note();
        for attempt in 1..=attempts {
            if self.master_answers(expected) {
                return true;
            }
            if attempt < attempts {
                self.say(
                    &mut note,
                    &format!("Waiting for the AIO mastercontainer to answer (check {attempt} of {attempts})"),
                );
                (self.sleep)(delay);
            }
        }
        false
    }

    /// As [`Self::wait_for_master_api`], but the Borg container must have
    /// stopped: a retry is unsafe while the earlier attempt still runs.
    fn wait_for_master_ready(&self, expected: &str, attempts: u32, delay: Duration) -> bool {
        let mut note = self.note();
        for attempt in 1..=attempts {
            if self.master_answers(expected) {
                let ps = self.docker(SHORT, &["ps", "--format", "{{.Names}}"]);
                if ps.success() && !ps.combined().lines().any(|n| n == BORG) {
                    return true;
                }
            }
            if attempt < attempts {
                self.say(
                    &mut note,
                    &format!("Waiting for the AIO mastercontainer to become ready (check {attempt} of {attempts})"),
                );
                (self.sleep)(delay);
            }
        }
        false
    }

    /// Waits for a changed, running mastercontainer with a working Docker
    /// exec API. With `require_no_borg` false the Borg container may run:
    /// AIO may already be resuming the interrupted backup itself.
    fn wait_for_master_replacement(
        &self,
        previous: &str,
        attempts: u32,
        delay: Duration,
        require_no_borg: bool,
    ) -> bool {
        let mut note = self.note();
        for attempt in 1..=attempts {
            if let Some(id) = self.master_id()
                && id != previous
            {
                return if require_no_borg {
                    self.wait_for_master_ready(&id, 60, Duration::from_secs(10))
                } else {
                    self.wait_for_master_api(&id, 60, Duration::from_secs(10))
                };
            }
            if attempt < attempts {
                self.say(
                    &mut note,
                    &format!("Waiting for the AIO mastercontainer to be replaced (check {attempt} of {attempts})"),
                );
                (self.sleep)(delay);
            }
        }
        false
    }

    /// Is `path` a file in the mastercontainer? `None` if that cannot be
    /// told: `test -f` cannot answer this, its status 1 is also what a
    /// stopped container or an unreachable daemon gives.
    fn master_file(&self, path: &str) -> Option<bool> {
        let out = self.docker(
            SHORT,
            &[
                "exec",
                MASTER,
                "sh",
                "-c",
                r#"if [ -f "$1" ]; then echo present; else echo absent; fi"#,
                "aio-file-test",
                path,
            ],
        );
        if !out.success() {
            return None;
        }
        match out.combined().trim_end_matches('\n') {
            "present" => Some(true),
            "absent" => Some(false),
            _ => None,
        }
    }

    /// Is AIO's own daily-backup schedule on? Only then does AIO resume an
    /// interrupted backup after a mastercontainer update by itself.
    fn own_schedule(&self) -> Option<bool> {
        self.master_file(BACKUP_TIME)
    }

    /// AIO resumes the interrupted backup itself: waits until its lock file
    /// is gone, then verifies the Borg result of this run.
    fn wait_for_continuation(
        &self,
        started: i64,
        limit: Duration,
    ) -> std::result::Result<(), String> {
        let mut last = (self.clock)();
        // Time that has passed, summed from steps: a wall clock that jumps
        // back counts as one poll interval, never as negative time.
        let mut elapsed: i64 = 0;
        let poll = i64::try_from(self.poll.as_secs()).unwrap_or(i64::MAX);
        let mut unknown_since: Option<i64> = None;
        let mut seen_running = false;
        let mut note = self.note();
        loop {
            let now = (self.clock)();
            if now >= last {
                elapsed += now - last;
            } else if elapsed > 0 {
                elapsed += poll;
            }
            last = now;
            if let Some(running) = self.master_file(BACKUP_RUNNING) {
                unknown_since = None;
                seen_running |= running;
                if !running && (seen_running || elapsed >= RESUME_GRACE) {
                    break;
                }
            } else {
                let since = *unknown_since.get_or_insert(elapsed);
                if u64::try_from(elapsed - since).unwrap_or(0) >= self.unknown_limit.as_secs() {
                    return Err(format!(
                        "The AIO lock file could not be inspected for {}s while AIO resumed the daily backup.",
                        self.unknown_limit.as_secs()
                    ));
                }
            }
            if u64::try_from(elapsed).unwrap_or(0) >= limit.as_secs() {
                return Err(format!(
                    "AIO's own continuation of the daily backup did not finish within {}s.",
                    limit.as_secs()
                ));
            }
            self.say(
                &mut note,
                "Waiting for AIO to finish the daily backup it resumed after its mastercontainer update",
            );
            (self.sleep)(self.poll);
        }
        self.verify_borg_result(started)
    }

    /// V-176: the AIO script without `AUTOMATIC_UPDATES` ends the backup with
    /// the containers stopped (2026-12-20: Nextcloud stayed down for hours
    /// and nothing started it again). AIO gets a short moment to start them
    /// itself; then AXIOM starts them without updates, as AIO's own control
    /// script does.
    fn start_if_left_stopped(&self, held: Held<'_>) -> std::result::Result<(), String> {
        for look in 1..=STOPPED_LOOKS {
            if self.inspect().state != State::Stopped {
                return Ok(());
            }
            if look < STOPPED_LOOKS {
                (self.sleep)(WAIT_DELAY);
            }
        }
        self.env
            .logger
            .warn("The AIO script left AIO stopped after the backup; starting it without updates.");
        self.start(held.maintenance()).map(|_| ()).map_err(|reason| {
            format!(
                "The AIO backup is confirmed by Borg, but AIO is stopped and could not be started again: {reason}"
            )
        })
    }

    /// V-184: whether AIO runs normally, for the verdict of the run marker
    /// after a failed backup (a running AIO leaves nothing to recover; every
    /// doubt counts as not running).
    #[must_use]
    pub fn is_running(&self) -> bool {
        matches!(self.inspect().state, State::Idle | State::Degraded)
    }

    /// V-176: a backup that failed or stayed unconfirmed must not leave AIO
    /// stopped (2026-12-20: Nextcloud was down for hours after the failed
    /// step). `None` when AIO is not stopped; otherwise the sentence for the
    /// alert, whether the start worked or not.
    #[must_use]
    pub fn start_after_failed_backup(&self, held: Held<'_>) -> Option<String> {
        if self.inspect().state != State::Stopped {
            return None;
        }
        self.env
            .logger
            .warn("AIO is stopped after the failed backup; starting it without updates.");
        Some(match self.start(held.maintenance()) {
            Ok(_) => "AIO was started again without updates.".to_owned(),
            Err(reason) => format!(
                "AIO is stopped and could not be started again ({}).",
                reason.trim_end_matches('.')
            ),
        })
    }

    /// A failure after the wait for an announced update: the evidence is kept
    /// now (V-167).
    fn late(&self, output: &str, started: i64, reason: &str) -> String {
        let note = self.keep_evidence(output, reason, started);
        format!("{reason}{note}")
    }

    /// What the Borg container said last, for the alert (V-168): up to three
    /// lines of its log without any line that names a path.
    fn borg_hint(&self, started: i64) -> String {
        let Some(log) = self.borg_log(started) else {
            return String::new();
        };
        let mut lines: Vec<&str> = log
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.contains('/'))
            .collect();
        let skip = lines.len().saturating_sub(3);
        lines.drain(..skip);
        if lines.is_empty() {
            String::new()
        } else {
            format!(" The Borg container said: {}", lines.join(" "))
        }
    }

    /// The whole Borg log since `started` (an error far from the end must not
    /// be cut off); not logged, it may hold backup paths.
    fn borg_log(&self, started: i64) -> Option<String> {
        let since = started.to_string();
        let command = Command::new(
            "docker",
            &["logs", "--since", &since, "--tail", "all", BORG],
            Duration::from_secs(30),
        );
        let out = self.env.runner.run(&command).ok()?;
        out.success().then(|| out.combined())
    }

    /// The finish time of a stopped container as epoch seconds.
    fn finished(&self, name: &str) -> Option<(bool, i32, i64)> {
        let out = self.docker(
            SHORT,
            &[
                "inspect",
                "--format",
                "{{.State.Running}} {{.State.ExitCode}} {{.State.FinishedAt}}",
                name,
            ],
        );
        if !out.success() {
            return None;
        }
        let text = out.combined();
        let mut fields = text.split_whitespace();
        let running = fields.next()? == "true";
        let code = fields.next()?.parse().ok()?;
        let at = fields.next()?;
        let stamp = at.parse::<jiff::Timestamp>().ok()?.as_second();
        Some((running, code, stamp))
    }

    fn watchtower_finished_cleanly(&self, started: i64) -> bool {
        self.finished(WATCHTOWER)
            .is_some_and(|(running, code, at)| !running && code == 0 && at >= started)
    }

    /// The part of the verification that needs no script output: AIO idle
    /// again, the Borg container stopped with status 0 after `started`,
    /// its log reports success without errors, AIO still idle.
    ///
    /// # Errors
    /// The reason why the backup is not confirmed.
    pub fn verify_borg_result(&self, started: i64) -> std::result::Result<(), String> {
        self.verify_borg_result_with(started, None)
    }

    /// [`Self::verify_borg_result`]; with `start_after`, a stopped AIO is
    /// started again once Borg has confirmed the backup (V-176).
    ///
    /// # Errors
    /// The reason why the backup is not confirmed.
    pub fn verify_borg_result_with(
        &self,
        started: i64,
        start_after: Option<Held<'_>>,
    ) -> std::result::Result<(), String> {
        // The script reports completion a moment before the Borg container
        // has finished stopping.
        let mut seen = None;
        for attempt in 1..=12 {
            let out = self.docker(
                SHORT,
                &[
                    "inspect",
                    "--format",
                    "{{.State.Running}} {{.State.ExitCode}} {{.State.FinishedAt}}",
                    BORG,
                ],
            );
            if !out.success() {
                return Err("The stopped AIO Borg container result is unavailable.".to_owned());
            }
            let text = out.combined();
            let mut fields = text.split_whitespace();
            let running = fields.next().unwrap_or("").to_owned();
            let code = fields.next().unwrap_or("").to_owned();
            let at = fields.next().unwrap_or("").to_owned();
            let again = running == "true";
            seen = Some((running, code, at));
            if !again {
                break;
            }
            if attempt < 12 {
                self.env.logger.debug(&format!(
                    "The AIO Borg container is still stopping (check {attempt} of 12)"
                ));
                (self.sleep)(Duration::from_secs(5));
            }
        }
        let (running, code, at) = seen.unwrap_or_default();
        if running != "false" || code != "0" || at.is_empty() {
            let show = |v: &str| {
                if v.is_empty() {
                    "?".to_owned()
                } else {
                    v.to_owned()
                }
            };
            let hint = if code == "0" {
                String::new()
            } else {
                self.borg_hint(started)
            };
            return Err(format!(
                "The AIO Borg container did not report a successful stopped state (running={}, exit status={}, finished={}).{hint}",
                show(&running),
                show(&code),
                show(&at)
            ));
        }
        let finished = at
            .parse::<jiff::Timestamp>()
            .map_err(|_| "The AIO Borg container finish timestamp could not be parsed.".to_owned())?
            .as_second();
        let now = (self.clock)();
        if !(finished >= started && finished <= now + 300) {
            return Err("The AIO Borg container did not finish during this backup run.".to_owned());
        }
        let Some(log) = self.borg_log(started) else {
            return Err("The AIO Borg container log is unavailable.".to_owned());
        };
        if !log.contains("Backup finished successfully on") {
            return Err("The Borg backup script success message is missing.".to_owned());
        }
        if borg_log_has_error(&log) {
            return Err("The Borg backup log contains an error indication.".to_owned());
        }
        // Borg and its log confirm the backup; that is recorded now (V-145).
        // How AIO fares afterwards is a finding of its own: right after the
        // backup AIO starts its containers again and may be busy or
        // `unhealthy` for a long time.
        self.record_or_warn();
        if let Some(held) = start_after {
            self.start_if_left_stopped(held)?;
        }
        let waited = self.wait_until_settled(PATIENT_ATTEMPTS, PATIENT_DELAY, 0, true);
        if !waited.last.state.ready() {
            return Err(format!(
                "The AIO backup is confirmed by Borg, but AIO did not return to a confirmed idle state (state: {}).",
                waited.last.state
            ));
        }
        let after = self.inspect();
        if !after.state.ready() {
            return Err(format!(
                "AIO did not remain idle through backup verification (state: {}).",
                after.state
            ));
        }
        Ok(())
    }

    /// Whether the output of the daily-backup script and the state of the
    /// Borg container prove a successful backup that began at `started`.
    ///
    /// # Errors
    /// The reason why success could not be established.
    pub fn verify_backup_result(
        &self,
        output: &str,
        started: i64,
    ) -> std::result::Result<String, String> {
        self.verify_backup_result_with(output, started, None)
    }

    /// [`Self::verify_backup_result`]; with `start_after`, AXIOM starts AIO
    /// itself when the script left it stopped (V-176).
    ///
    /// # Errors
    /// The reason why success could not be established.
    pub fn verify_backup_result_with(
        &self,
        output: &str,
        started: i64,
        start_after: Option<Held<'_>>,
    ) -> std::result::Result<String, String> {
        if !output.contains("Daily backup script has finished") {
            return Err("The AIO script completion message is missing.".to_owned());
        }
        let judged: String = if output.lines().any(|l| l == WATCHTOWER_LINE)
            && self.watchtower_finished_cleanly(started)
        {
            self.env.logger.debug(
                "Ignoring the AIO Watchtower hint: Watchtower ended cleanly during this run.",
            );
            output
                .lines()
                .filter(|l| *l != WATCHTOWER_LINE)
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            output.to_owned()
        };
        if output_has_error(&judged) {
            return Err("The AIO script output contains an error indication.".to_owned());
        }
        self.verify_borg_result_with(started, start_after)?;
        Ok("The AIO script completed, Borg exited successfully during this run, and AIO returned to idle with healthy Apache.".to_owned())
    }

    /// Sizes and duration of the archives AIO wrote after `started`, read
    /// from the `--stats` output in the log of its Borg container.
    #[must_use]
    pub fn archive_stats(&self, started: i64) -> Option<ArchiveStats> {
        ArchiveStats::parse(&self.borg_log(started)?)
    }

    /// Keeps the facts of a failed or unconfirmed backup: the script output
    /// is otherwise lost, and without it the cause cannot be read later.
    fn keep_evidence(&self, output: &str, reason: &str, started: i64) -> String {
        let mut evidence = Evidence::begin(reason, self.env.logger.run_id().as_str());
        evidence.add_text("started_epoch", &started.to_string());
        evidence.add_text("AIO script output", &tail_lines(output, 300));
        for name in [MASTER, WATCHTOWER, BORG] {
            let out = self.docker(
                SHORT,
                &[
                    "inspect",
                    "--format",
                    "{{.State.Status}} exit={{.State.ExitCode}} started={{.State.StartedAt}} finished={{.State.FinishedAt}}",
                    name,
                ],
            );
            let text = if out.success() {
                out.combined()
            } else {
                "not inspectable".to_owned()
            };
            evidence.add_text(&format!("container {name}"), text.trim_end_matches('\n'));
        }
        let ps = self.docker(SHORT, &["ps", "-a", "--format", "{{.Names}} {{.Status}}"]);
        if ps.success() {
            evidence.add_text("docker ps -a", ps.combined().trim_end_matches('\n'));
        }
        if let Some(log) = self.borg_log(started) {
            evidence.add_text("Borg container log", &tail_lines(&log, 100));
        }
        // Evidence, incident (which names the evidence) and the way to both
        // in the message (V-116).
        self.env
            .recorder()
            .raise("aio-backup", reason, Some(evidence), None)
            .note()
    }

    /// Writes the freshness marker of a verified AIO backup, in the format
    /// of the manual backup's marker; the offsite gate reads it.
    fn record_success(&self) -> Result<()> {
        let file = self.env.paths.aio_success_file();
        let text = format!(
            "format=1\ntimestamp={}\nhostname={}\nrun_id={}\n",
            (self.clock)(),
            self.hostname,
            self.env.logger.run_id().as_str()
        );
        crate::fsutil::write_atomic(&file, text.as_bytes(), 0o600)?;
        if let Some(history) = self.env.history {
            history.record(
                self.env.logger,
                self.env.now,
                "aio",
                None,
                &[("st", serde_json::Value::from("ok"))],
            );
        }
        Ok(())
    }

    fn record_or_warn(&self) {
        if self.record_success().is_err() {
            self.env.logger.warn(
                "The AIO backup is verified, but its freshness marker could not be written; the offsite pull will refuse it.",
            );
        }
    }

    /// Runs the documented daily-backup interface of the mastercontainer.
    /// It may replace itself during `AUTOMATIC_UPDATES`; a retry follows only
    /// after an explicit update message, a changed container id and a ready
    /// replacement.
    ///
    /// # Errors
    /// The reason why no confirmed backup exists.
    #[allow(clippy::too_many_lines)]
    #[allow(clippy::needless_pass_by_value)]
    pub fn daily_backup(&self, held: Held<'_>) -> std::result::Result<String, String> {
        // V-170: AIO's script updates the containers even after a failed
        // backup. So the first call only backs up (no `AUTOMATIC_UPDATES`);
        // the updating call follows only after that backup is confirmed. The
        // second backup is small: Borg finds the data unchanged.
        self.backup_phase(false, held)?;
        // The updating call runs every night: no update may be missed (V-181 was
        // reverted, operator 2026-12-20).
        self.backup_phase(true, held).map_err(|reason| {
            format!(
                "The AIO backup is confirmed, but the following call that updates the containers failed: {reason}"
            )
        })
    }

    /// One run of the AIO script, with or without its container updates.
    #[allow(clippy::too_many_lines)]
    fn backup_phase(&self, updates: bool, held: Held<'_>) -> std::result::Result<String, String> {
        let logger = self.env.logger;
        if let Some((_, reason)) = storage::disk_full(
            self.env.runner,
            &self.env.paths.backup_mount(),
            DISK_MAX_PERCENT,
        ) {
            return Err(format!("The AIO backup was not started: {reason}."));
        }
        if !self.wait_until_idle(60, Duration::from_secs(30), 0).ready {
            return Err("AIO did not reach idle before the daily backup.".to_owned());
        }
        for attempt in 1..=ATTEMPTS {
            let Some(before) = self.master_id() else {
                return Err(format!(
                    "The AIO mastercontainer ID could not be read before backup attempt {attempt}."
                ));
            };
            let started = (self.clock)();
            let mut args = vec!["exec", "--env", "DAILY_BACKUP=1"];
            if updates {
                args.extend(["--env", "AUTOMATIC_UPDATES=1"]);
            }
            args.extend([
                "--env",
                "SEND_SUCCESS_NOTIFICATIONS=0",
                MASTER,
                "/daily-backup.sh",
            ]);
            let command = Command::new("docker", &args, BACKUP_LIMIT);
            // V-171: what the containers do is the sign of life of this call.
            let runner = self.env.runner;
            let extra = move || progress_signature(runner);
            let spec = crate::progress::Spec {
                name: if updates { "aio-update" } else { "aio-backup" },
                interval: crate::progress::INTERVAL,
                stall_after: crate::progress::STALL_AFTER,
                extra: &extra,
            };
            let out = crate::progress::watch(self.env, &spec, || {
                run_or_stop(self.env.runner, logger, &command, LogOptions::default())
            });
            let status = out.status_number();
            let text = out.combined();
            let elapsed = (self.clock)() - started;
            let limit = i64::try_from(BACKUP_LIMIT.as_secs()).unwrap_or(i64::MAX);
            let announced = text.contains(UPDATE_LINE);
            // AIO replaces its own mastercontainer during AUTOMATIC_UPDATES;
            // the exec into the old container then ends with 137 long before
            // the limit. That is the announced self-update, not a kill.
            if status == 137 && elapsed < limit && attempt < ATTEMPTS && announced {
                logger.info(&format!(
                    "The AIO daily-backup call ended with status 137 after {elapsed}s, after AIO announced a mastercontainer update."
                ));
            } else if status == 124 || status == 137 {
                let reason = crate::exec::stopped_reason(BACKUP_LIMIT, &out)
                    .unwrap_or_else(|| "was stopped".to_owned());
                let state = self.inspect();
                let note =
                    self.keep_evidence(&text, &format!("the daily-backup call {reason}"), started);
                return Err(format!(
                    "The AIO daily-backup call {reason}; the actual AIO state is {}. The running in-container script was not assumed cancelled and will not be retried.{note}",
                    state.state
                ));
            }

            // V-176: the script without `AUTOMATIC_UPDATES` leaves AIO stopped.
            let start_after = (!updates).then_some(held);
            let verify_reason = match self.verify_backup_result_with(&text, started, start_after) {
                Ok(reason) => {
                    self.record_or_warn();
                    return Ok(reason);
                }
                Err(reason) => reason,
            };
            // V-167: an interrupted call after an announced update is the
            // expected way; the evidence is kept only if the wait fails.
            let resumes = status != 0 && announced && attempt < ATTEMPTS;
            let note = if resumes {
                String::new()
            } else {
                self.keep_evidence(
                    &text,
                    &format!("{verify_reason} (daily-backup command status: {status})"),
                    started,
                )
            };
            // AIO prints the update line on every automatic-update run,
            // whether or not a new mastercontainer exists; only an
            // interrupted call shows that it is being replaced.
            if !resumes {
                return Err(format!(
                    "{verify_reason} (daily-backup command status: {status}).{note}"
                ));
            }
            logger.info("The AIO script announced a mastercontainer update and was interrupted; waiting up to 10 minutes for the replacement.");
            if !self.wait_for_master_replacement(&before, 60, Duration::from_secs(10), false) {
                return Err(self.late(&text, started, &format!(
                    "{verify_reason}; the announced AIO mastercontainer self-update did not produce a replacement that answers; no backup retry was started."
                )));
            }
            // Who finishes the interrupted run: with AIO's own schedule on,
            // AIO resumes it at once by itself and a second call would run
            // alongside it. Without the schedule nobody resumes it.
            match self.own_schedule() {
                Some(true) => {
                    logger.info("AIO's own daily-backup schedule is on, so AIO resumes the interrupted backup itself; waiting for it instead of starting the script again.");
                    return match self.wait_for_continuation(started, BACKUP_LIMIT) {
                        Ok(()) => {
                            self.record_or_warn();
                            Ok("AIO resumed the daily backup itself after its mastercontainer update; Borg exited successfully during this run, and AIO returned to idle with healthy Apache.".to_owned())
                        }
                        Err(reason) => Err(self.late(
                            &text,
                            started,
                            &format!("After the AIO mastercontainer self-update: {reason}"),
                        )),
                    };
                }
                Some(false) => {
                    let Some(replacement) = self.master_id() else {
                        return Err(self.late(&text, started, &format!(
                            "{verify_reason}; after the AIO mastercontainer self-update the mastercontainer ID could not be read; no backup retry was started."
                        )));
                    };
                    if !self.wait_for_master_ready(&replacement, 60, Duration::from_secs(10)) {
                        return Err(self.late(&text, started, &format!(
                            "{verify_reason}; after the AIO mastercontainer self-update the Borg container did not stop; no backup retry was started."
                        )));
                    }
                    logger.info(&format!(
                        "AIO's own daily-backup schedule is off; running the AIO script a second time, as AIO asks after a mastercontainer update (attempt {} of {ATTEMPTS}).",
                        attempt + 1
                    ));
                }
                None => {
                    return Err(self.late(&text, started, &format!(
                        "{verify_reason}; after the AIO mastercontainer self-update it could not be determined whether AIO resumes the backup itself; no backup retry was started."
                    )));
                }
            }
        }
        Err("AIO daily backup has not been run.".to_owned())
    }
}

/// What the AIO Borg script reports about one run (V-127, V-128).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArchiveStats {
    pub original: u64,
    pub new: u64,
    pub seconds: u64,
    pub archives: u32,
}

impl ArchiveStats {
    /// Sums every "This archive:" line; the duration is the one of the
    /// final success line. `None` without statistics or with unknown ones.
    fn parse(log: &str) -> Option<Self> {
        let mut stats = Self::default();
        for line in log.lines() {
            if let Some(rest) = line.trim().strip_prefix("This archive:") {
                let words: Vec<&str> = rest.split_whitespace().collect();
                let [value, unit, _, _, new, new_unit] = words[..] else {
                    return None;
                };
                stats.original = stats.original.saturating_add(bytes(value, unit)?);
                stats.new = stats.new.saturating_add(bytes(new, new_unit)?);
                stats.archives += 1;
            } else if line.contains("Backup finished successfully on") {
                stats.seconds = readable_seconds(line)?;
            }
        }
        (stats.archives > 0).then_some(stats)
    }
}

/// A size as Borg prints it (decimal units).
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn bytes(value: &str, unit: &str) -> Option<u64> {
    let power = ["B", "kB", "MB", "GB", "TB", "PB"]
        .iter()
        .position(|u| *u == unit)?;
    let value: f64 = value.parse().ok()?;
    let factor = 1000_f64.powi(i32::try_from(power).ok()?);
    (value >= 0.0).then(|| (value * factor).round() as u64)
}

/// "02 hours 03 minutes 04 seconds" of the script's success line.
fn readable_seconds(line: &str) -> Option<u64> {
    let inner = line.split_once('(')?.1.split_once(')')?.0;
    let words: Vec<&str> = inner.split_whitespace().collect();
    let [hours, "hours", minutes, "minutes", seconds, "seconds"] = words[..] else {
        return None;
    };
    Some(
        hours.parse::<u64>().ok()? * 3600
            + minutes.parse::<u64>().ok()? * 60
            + seconds.parse::<u64>().ok()?,
    )
}

/// The running containers and the last line of the mastercontainer's log
/// (V-171); changes while AIO works and stays put when it hangs.
fn progress_signature(runner: &dyn Runner) -> String {
    let short = Duration::from_secs(20);
    let names = runner
        .run(&Command::new(
            "docker",
            &["ps", "--format", "{{.Names}} {{.Status}}"],
            short,
        ))
        .map(|out| {
            let mut lines: Vec<&str> = out.stdout.lines().collect();
            lines.sort_unstable();
            lines.join(";")
        })
        .unwrap_or_default();
    let log = runner
        .run(&Command::new(
            "docker",
            &["logs", "--tail", "1", MASTER],
            short,
        ))
        .map(|out| format!("{}{}", out.stdout, out.stderr))
        .unwrap_or_default();
    format!("{names}#{}", log.trim())
}

#[cfg(test)]
mod tests;
