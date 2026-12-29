//! The managed Compose services: record what runs, stop it, put it back and
//! check that it is back. The backup and the Docker updates share this.

use crate::error::{Error, Result};
use crate::exec::{Command, LogOptions, Output, run_or_stop};
use crate::fsutil;
use crate::job::Env;
use crate::notify::{Level, Why};
use crate::state::RunState;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs;
use std::time::Duration;

const PS_LIMIT: Duration = Duration::from_secs(30);
pub(crate) const COMPOSE_LIMIT: Duration = Duration::from_mins(10);

/// How long `docker compose down` waits per container before `SIGKILL`
/// (V-191). Without this the Compose default of 10 s applies to every
/// service that sets no `stop_grace_period`, and a database that needs longer
/// to write out is killed before the backup copies its files. `down` returns
/// as soon as the containers have stopped, so a long value costs nothing.
pub(crate) const STOP_TIMEOUT: &str = "300";
const RESTORE_WAIT_ATTEMPTS: u32 = 6;
const RESTORE_WAIT_DELAY: Duration = Duration::from_secs(10);

/// How far one Compose file got (V-143). Written to the plan file before
/// an action starts (`Stopping`, `Starting`) and after it was confirmed
/// (`Stopped`, `Started`), so a crash leaves the exact state behind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Step {
    /// Found as it was; nothing done yet.
    #[default]
    Found,
    Stopping,
    Stopped,
    Starting,
    /// Running again and verified (also: nothing ran, nothing to do).
    Started,
}

impl Step {
    const fn word(self) -> &'static str {
        match self {
            Self::Found => "found",
            Self::Stopping => "stopping",
            Self::Stopped => "stopped",
            Self::Starting => "starting",
            Self::Started => "started",
        }
    }

    fn parse(word: &str) -> Option<Self> {
        [
            Self::Found,
            Self::Stopping,
            Self::Stopped,
            Self::Starting,
            Self::Started,
        ]
        .into_iter()
        .find(|s| s.word() == word)
    }
}

/// The services that ran before the stop, per Compose file.
#[derive(Debug, Default)]
struct Plan {
    entries: Vec<(String, Vec<String>)>,
    /// Same order as `entries`.
    steps: Vec<Step>,
    stopped: bool,
    alerted: bool,
}

pub(crate) fn valid_service(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// The projects a run has taken down and not started again yet (V-354),
/// from the recorded plan.
#[must_use]
pub fn away(paths: &crate::paths::Paths) -> Vec<String> {
    crate::kv::read(&paths.backup_services_file())
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let (file, services, step) = (fields.next()?, fields.next()?, fields.next()?);
            let gone = matches!(
                Step::parse(step)?,
                Step::Stopping | Step::Stopped | Step::Starting
            );
            // Nothing ran there: nothing is away.
            (gone && !services.is_empty()).then(|| {
                std::path::Path::new(file)
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
            })?
        })
        .collect()
}

/// The event `svc`: `project` goes away (`stop`) or is back (`start`).
pub(crate) fn note_moved(env: &Env<'_>, now: i64, project: &str, what: &str) {
    // The maintenance page follows each service (V-415).
    let projects = [project.to_owned()];
    if what == "stop" {
        crate::maintenance::cover_stopping(env, now, crate::maintenance::By::Run, &projects);
    } else {
        crate::maintenance::uncover(env, &projects);
    }
    if let Some(history) = env.history {
        history.record(
            env.logger,
            now,
            "svc",
            None,
            &[("n", project.into()), ("st", what.into())],
        );
    }
}

/// The managed Compose services of one run.
pub struct Managed<'a> {
    env: &'a Env<'a>,
    state: &'a RunState,
    /// Managed Compose files in startup order.
    files: &'a [String],
    /// Seconds since the epoch, read again each time.
    clock: &'a dyn Fn() -> i64,
    sleep: &'a dyn Fn(Duration),
    plan: Plan,
    /// The backup needs the services away, not the proxy (V-415) and not
    /// the login (V-428).
    keep_proxy: bool,
}

impl<'a> Managed<'a> {
    #[must_use]
    pub fn new(
        env: &'a Env<'a>,
        state: &'a RunState,
        files: &'a [String],
        clock: &'a dyn Fn() -> i64,
        sleep: &'a dyn Fn(Duration),
    ) -> Self {
        Self {
            env,
            state,
            files,
            clock,
            sleep,
            plan: Plan::default(),
            keep_proxy: false,
        }
    }

    /// The proxy keeps running and serves the maintenance page instead of
    /// being stopped with the others (V-415).
    pub fn keep_proxy(&mut self) {
        self.keep_proxy = true;
    }

    /// Takes the proxy out of the list where it stays to serve the
    /// maintenance page; the page itself comes per project (`note_moved`).
    fn announce(&mut self, mut todo: Vec<String>) -> Vec<String> {
        let Some(proxy) = crate::maintenance::proxy_project(self.env) else {
            return todo;
        };
        // V-428: for the backup the login stays too, so that the cockpit
        // can be opened meanwhile.
        let mut stay = vec![proxy];
        if self.keep_proxy {
            stay.extend(crate::maintenance::login_projects(self.env));
        }
        let kept = |file: &str| stay.contains(&project_name(file));
        let others = todo.iter().any(|f| !kept(f));
        if self.keep_proxy && (!others || crate::maintenance::possible(self.env)) {
            todo.retain(|file| {
                if !kept(file) {
                    return true;
                }
                // It was never away: the start only looks whether it runs.
                if let Some(at) = self.plan.entries.iter().position(|(f, _)| f == file) {
                    self.plan.steps.resize(self.plan.entries.len(), Step::Found);
                    self.plan.steps[at] = Step::Started;
                }
                false
            });
        }
        todo
    }

    /// V-276: after all starts, whether the services also stay up.
    pub fn report_not_staying_up(&self) {
        crate::updates::containers::report_not_staying_up(self.env, self.files, self.sleep);
    }

    /// Loads the plan file an earlier run left behind (boot recovery) and
    /// takes it as stopped. `false` if the file is missing or unreadable
    /// (broken lines, unknown step, invalid or repeated names).
    ///
    /// The managed files may have changed since the plan was written (V-154):
    /// a file that is no longer managed is left alone and named in the log
    /// (AXIOM does not start what the operator took out of its care), a file
    /// that was added since was not stopped by that run and stays out of the
    /// plan. Only the plan of the files that are still managed is restored,
    /// instead of starting every managed service.
    pub fn load_recorded(&mut self) -> bool {
        let file = self.env.paths.backup_services_file();
        if !fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file()) {
            return false;
        }
        let Ok(text) = fs::read_to_string(&file) else {
            return false;
        };
        let mut found: Vec<(String, Vec<String>, Step)> = Vec::new();
        for line in text.lines() {
            let Some((name, rest)) = line.split_once('\t') else {
                return false;
            };
            // The third column (V-143) is missing in plans of older runs.
            let (services, step) = match rest.split_once('\t') {
                Some((services, word)) => match Step::parse(word) {
                    Some(step) => (services, step),
                    None => return false,
                },
                None => (rest, Step::Found),
            };
            if name.is_empty() || services.contains('\t') || found.iter().any(|(f, _, _)| f == name)
            {
                return false;
            }
            let names: Vec<String> = services
                .split(' ')
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            if !names.iter().all(|s| valid_service(s)) {
                return false;
            }
            found.push((name.to_owned(), names, step));
        }
        for (name, _, _) in found.iter().filter(|(n, _, _)| !self.files.contains(n)) {
            self.env.logger.warn(&format!(
                "Recorded plan: {name} is no longer a managed Compose file; AXIOM does not start it, check it by hand."
            ));
        }
        for name in self
            .files
            .iter()
            .filter(|f| !found.iter().any(|(n, _, _)| n == *f))
        {
            self.env.logger.info(&format!(
                "Recorded plan: {name} was added after the plan was written and was not stopped by that run."
            ));
        }
        let ordered: Vec<(String, Vec<String>, Step)> = self
            .files
            .iter()
            .filter_map(|f| found.iter().find(|(n, _, _)| n == f).cloned())
            .collect();
        self.plan.entries = ordered
            .iter()
            .map(|(f, s, _)| (f.clone(), s.clone()))
            .collect();
        self.plan.steps = ordered.iter().map(|(_, _, st)| *st).collect();
        self.plan.stopped = true;
        for (file, _, step) in &ordered {
            if *step != Step::Started {
                self.env
                    .logger
                    .info(&format!("Recorded plan: {file} is {}.", step.word()));
            }
        }
        true
    }

    /// The recorded plan: per Compose file the services that ran.
    #[must_use]
    pub fn recorded(&self) -> &[(String, Vec<String>)] {
        &self.plan.entries
    }

    /// Whether services were stopped and not yet restored.
    #[must_use]
    pub fn stopped(&self) -> bool {
        self.plan.stopped
    }

    /// The services stay stopped on purpose (a reboot follows): the exit
    /// hook must not start them, the recorded plan carries them to the
    /// next boot.
    pub fn leave_stopped(&mut self) {
        self.plan.stopped = false;
    }

    /// Takes the services up again as stopped (the reboot request failed),
    /// so the exit hook restores them from the recorded plan.
    pub fn mark_stopped(&mut self) {
        self.plan.stopped = true;
    }

    fn phase(&self, phase: &str) {
        crate::history::phase(self.env, (self.clock)(), phase);
        let run_id = self.env.logger.run_id().as_str();
        if let Err(error) = self.state.set_phase(run_id, phase) {
            self.env.logger.warn(&format!(
                "Cannot record the phase {phase}: {}",
                error.message()
            ));
        }
    }

    fn compose(&self, limit: Duration, args: &[&str]) -> Output {
        let command = Command::new("docker", args, limit);
        run_or_stop(
            self.env.runner,
            self.env.logger,
            &command,
            LogOptions::default(),
        )
    }

    /// The services Compose reports as running, restarting or paused (stdout
    /// only: warnings go to stderr), or the exit status of the failed call.
    /// A service in a restart loop or paused is part of the plan too: `down`
    /// removes it and it must come back (V-061); a stopped one stays out.
    pub(crate) fn running_services(&self, file: &str) -> std::result::Result<Vec<String>, i32> {
        let out = self.compose(
            PS_LIMIT,
            &[
                "compose",
                "-f",
                file,
                "ps",
                "--services",
                "--status",
                "running",
                "--status",
                "restarting",
                "--status",
                "paused",
            ],
        );
        if out.success() {
            Ok(out
                .stdout
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect())
        } else {
            Err(out.code().unwrap_or(99))
        }
    }

    /// The names the Compose file does not define (V-417). Without a usable
    /// answer none is: a doubt drops no service.
    fn undefined(&self, file: &str, names: &[String]) -> Vec<String> {
        if names.is_empty() {
            return Vec::new();
        }
        // All profiles: a service of a profile runs but is otherwise not listed.
        let out = self.compose(
            PS_LIMIT,
            &[
                "compose",
                "-f",
                file,
                "--profile",
                "*",
                "config",
                "--services",
            ],
        );
        let defined: HashSet<&str> = out.stdout.lines().map(str::trim).collect();
        if !out.success() || defined.iter().all(|s| s.is_empty()) {
            return Vec::new();
        }
        names
            .iter()
            .filter(|name| !defined.contains(name.as_str()))
            .cloned()
            .collect()
    }

    fn give_up(&self, file: &str, unknown: &[String]) {
        if unknown.is_empty() {
            return;
        }
        let text = format!(
            "{file} does not define the service(s) {}: they are not recorded and will not be started. Check that everything of this project runs.",
            unknown.join(" ")
        );
        self.env.logger.error(&text);
        self.env.notify.notify(
            Level::Alert(Why::ServiceDown),
            "AXIOM dropped an unknown service",
            &text,
            None,
        );
    }

    /// V-417: what a recorded plan names but no file defines would block
    /// every recovery, and with it every backup.
    ///
    /// # Errors
    /// The shortened plan could not be written.
    pub fn drop_undefined(&mut self) -> Result<()> {
        let mut changed = false;
        for i in 0..self.plan.entries.len() {
            let (file, names) = self.plan.entries[i].clone();
            let unknown = self.undefined(&file, &names);
            if unknown.is_empty() {
                continue;
            }
            self.give_up(&file, &unknown);
            self.plan.entries[i].1.retain(|s| !unknown.contains(s));
            changed = true;
        }
        if changed {
            self.record_plan()?;
        }
        Ok(())
    }

    fn record_plan(&self) -> Result<()> {
        let mut text = String::new();
        for (i, (file, services)) in self.plan.entries.iter().enumerate() {
            let step = self.plan.steps.get(i).copied().unwrap_or_default();
            let _ = writeln!(text, "{file}\t{}\t{}", services.join(" "), step.word());
        }
        fsutil::write_atomic(
            &self.env.paths.backup_services_file(),
            text.as_bytes(),
            0o600,
        )
        .map_err(|e| {
            Error::failure(format!(
                "Cannot persist backup service state: {}",
                e.message()
            ))
        })
    }

    /// Moves one file to a step and writes the plan; `false` if the plan
    /// could not be written (the caller must not go on with the action).
    fn step(&mut self, file: &str, step: Step) -> bool {
        match (self.step_of(file), step) {
            (_, Step::Stopping) => self.moved(file, "stop"),
            (Step::Started, _) => {}
            (_, Step::Started) => self.moved(file, "start"),
            _ => {}
        }
        if let Some(at) = self.plan.entries.iter().position(|(f, _)| f == file) {
            if self.plan.steps.len() <= at {
                self.plan.steps.resize(self.plan.entries.len(), Step::Found);
            }
            self.plan.steps[at] = step;
        }
        match self.record_plan() {
            Ok(()) => true,
            Err(error) => {
                self.env.logger.warn(&format!(
                    "Cannot record the step of {file}: {}",
                    error.message()
                ));
                false
            }
        }
    }

    /// Tells the history when a project went away and when it was back
    /// (V-345). Two events instead of one with a duration: a restart of the
    /// machine may lie between them.
    fn moved(&self, file: &str, what: &str) {
        note_moved(self.env, (self.clock)(), &project_name(file), what);
    }

    fn step_of(&self, file: &str) -> Step {
        self.plan
            .entries
            .iter()
            .position(|(f, _)| f == file)
            .and_then(|at| self.plan.steps.get(at).copied())
            .unwrap_or_default()
    }

    /// Records what runs now. An existing plan belongs to a run whose
    /// services were never restored; it is not overwritten.
    fn capture(&mut self) -> Result<()> {
        let plan_file = self.env.paths.backup_services_file();
        if fs::symlink_metadata(&plan_file).is_ok() {
            return Err(Error::failure(format!(
                "Managed services have an unrestored service plan ({}); nothing was stopped. As root, run 'axiom boot recover': it starts what that run left stopped.",
                plan_file.display()
            )));
        }
        self.plan.entries.clear();
        self.plan.steps.clear();
        for file in self.files {
            let ps = |this: &Self| {
                this.running_services(file).map_err(|status| {
                    Error::failure(format!(
                        "Cannot determine running services for {file} (exit status {status})."
                    ))
                })
            };
            let mut services = ps(self)?;
            // V-417: a name the file does not define may be half an answer:
            // ask once more before it is given up.
            if !self.undefined(file, &services).is_empty() {
                services = ps(self)?;
                let unknown = self.undefined(file, &services);
                self.give_up(file, &unknown);
                services.retain(|s| !unknown.contains(s));
            }
            if !services.iter().all(|s| valid_service(s)) {
                return Err(Error::failure(format!(
                    "Compose returned an invalid service name for {file}."
                )));
            }
            // Nothing ran: nothing to stop and nothing to start again.
            self.plan.steps.push(if services.is_empty() {
                Step::Started
            } else {
                Step::Found
            });
            self.plan.entries.push((file.clone(), services));
        }
        self.record_plan()
    }

    /// Records what runs and takes the services as stopped from now on: the
    /// exit hook and boot recovery start them from the plan, whatever
    /// [`Self::stop_files`] got to do (V-134).
    ///
    /// # Errors
    /// The plan could not be recorded or an old plan exists; nothing was
    /// stopped then.
    pub fn begin(&mut self) -> Result<()> {
        self.capture()?;
        self.plan.stopped = true;
        Ok(())
    }

    /// V-546: stops AIO (through `aio`) and the projects with running
    /// services side by side, the groups of [`groups_of`] beside each other.
    /// Both run to their end; `false` means that a project did not stop (the
    /// caller restores, whatever `aio` said). Once this returns anything but
    /// an error, [`Self::stopped`] is true.
    ///
    /// # Errors
    /// The plan could not be recorded or an old plan exists; nothing was
    /// stopped then, and `aio` was not called.
    pub fn stop_beside<T>(&mut self, aio: impl FnOnce() -> T) -> Result<(bool, T)> {
        self.begin()?;
        let groups = groups_of(self.env, self.files);
        let lanes = self.begin_stop(&groups);
        let (done, aio) = beside(lanes.as_deref().map(|lanes| (self.env, lanes)), aio);
        Ok((done.is_some_and(|done| self.end_stop(&done)), aio))
    }

    /// V-507: what [`down_all`] is to stop, noted as being stopped. Groups
    /// stop side by side, the files of one group in reverse start order.
    /// `None`: it could not be recorded.
    pub fn begin_stop(&mut self, groups: &[Vec<String>]) -> Option<Vec<Vec<String>>> {
        let todo: Vec<String> = self
            .plan
            .entries
            .iter()
            .rev()
            .filter(|(f, s)| !s.is_empty() && groups.iter().any(|g| g.contains(f)))
            .map(|(f, _)| f.clone())
            .collect();
        let todo = self.announce(todo);
        let mut lanes = Vec::new();
        for group in groups {
            let lane: Vec<String> = todo.iter().filter(|f| group.contains(f)).cloned().collect();
            if lane.is_empty() {
                continue;
            }
            self.phase("stopping-services");
            for file in &lane {
                if !self.step(file, Step::Stopping) {
                    return None;
                }
            }
            lanes.push(lane);
        }
        Some(lanes)
    }

    /// V-507: notes what [`down_all`] did; `false` if anything did not stop.
    pub fn end_stop(&mut self, done: &[(String, bool)]) -> bool {
        let mut stopped = Vec::new();
        let mut all = true;
        for (file, ok) in done {
            if !ok {
                self.env
                    .logger
                    .warn(&format!("Stopping managed services failed for {file}."));
                all = false;
            } else if self.step(file, Step::Stopped) {
                stopped.push(project_name(file));
            } else {
                all = false;
            }
        }
        if !stopped.is_empty() {
            self.env.logger.info(&format!(
                "Stopped {} Compose project(s): {}.",
                stopped.len(),
                stopped.join(", ")
            ));
        }
        all
    }

    /// V-507: brings the groups up side by side. [`Self::start_files`]
    /// verifies them afterwards and retries what is missing.
    pub fn raise(&mut self, groups: &[Vec<String>]) {
        let mut lanes: Vec<Vec<(String, Vec<String>)>> = Vec::new();
        for group in groups {
            let lane: Vec<(String, Vec<String>)> = self
                .plan
                .entries
                .iter()
                .filter(|(f, s)| {
                    !s.is_empty() && group.contains(f) && self.step_of(f) != Step::Started
                })
                .cloned()
                .collect();
            if !lane.is_empty() {
                lanes.push(lane);
            }
        }
        for (file, _) in lanes.iter().flatten() {
            let _ = self.step(file, Step::Starting);
        }
        let env = self.env;
        for some in lanes.chunks(UP_AT_ONCE) {
            std::thread::scope(|scope| {
                for lane in some {
                    scope.spawn(move || {
                        for (file, names) in lane {
                            let mut up = vec!["compose", "-f", file.as_str(), "up", "-d"];
                            up.extend(names.iter().map(String::as_str));
                            // What does not come up is found by the check.
                            let _ = docker(env, COMPOSE_LIMIT, &up);
                        }
                    });
                }
            });
        }
    }

    /// Starts and verifies the services of these files only; the plan file
    /// stays until the final [`Self::restore`].
    pub fn start_files(&mut self, files: &[String]) -> bool {
        let entries: Vec<(String, Vec<String>)> = self
            .plan
            .entries
            .iter()
            .filter(|(f, _)| files.contains(f))
            .cloned()
            .collect();
        self.start_entries(&entries)
    }

    /// Starts what ran before, checks it and retries what is missing. The
    /// plan file stays after a failure (and with `keep_plan`, which boot
    /// recovery uses until its whole verification is done).
    pub fn restore(&mut self, keep_plan: bool) -> bool {
        if !self.plan.stopped {
            return true;
        }
        let entries = self.plan.entries.clone();
        if !self.start_entries(&entries) {
            return false;
        }
        let logger = self.env.logger;
        if !keep_plan && fs::remove_file(self.env.paths.backup_services_file()).is_err() {
            logger.error("Could not remove the completed backup service-state file.");
            return false;
        }
        self.plan.stopped = false;
        logger.info("All previously running managed services were restored and verified.");
        true
    }

    fn start_entries(&mut self, entries: &[(String, Vec<String>)]) -> bool {
        let _cleanup = crate::signals::CleanupGuard::begin();
        let logger = self.env.logger;
        let mut failed = false;
        let mut started = Vec::new();
        for (file, names) in entries.iter().filter(|(_, s)| !s.is_empty()) {
            started.push(project_name(file));
            // What is verified as started needs no new `up`, only a check.
            if self.step_of(file) != Step::Started {
                let _ = self.step(file, Step::Starting);
                let mut up = vec!["compose", "-f", file.as_str(), "up", "-d"];
                up.extend(names.iter().map(String::as_str));
                if !self.compose(COMPOSE_LIMIT, &up).success() {
                    logger.warn(&format!(
                        "Compose reported a start error for {file}; checking and retrying missing services individually."
                    ));
                }
            }
            let Ok(found) = self.running_services(file) else {
                logger.error(&format!("Could not verify restored services in {file}."));
                failed = true;
                continue;
            };
            let mut running: HashSet<String> = found.into_iter().collect();
            for service in names {
                if running.contains(service) {
                    continue;
                }
                logger.warn(&format!(
                    "Previously running service {service} is not running yet; retrying it individually."
                ));
                let started = self
                    .compose(COMPOSE_LIMIT, &["compose", "-f", file, "up", "-d", service])
                    .success();
                if started && let Ok(found) = self.running_services(file) {
                    running = found.into_iter().collect();
                }
            }
            // One bounded wait for the whole set, not one per service.
            for attempt in 1..=RESTORE_WAIT_ATTEMPTS {
                let missing: Vec<&str> = names
                    .iter()
                    .filter(|s| !running.contains(*s))
                    .map(String::as_str)
                    .collect();
                if missing.is_empty() {
                    break;
                }
                logger.info(&format!(
                    "Waiting for service(s) {} to run (attempt {attempt} of {RESTORE_WAIT_ATTEMPTS}).",
                    missing.join(" ")
                ));
                (self.sleep)(RESTORE_WAIT_DELAY);
                if let Ok(found) = self.running_services(file) {
                    running = found.into_iter().collect();
                }
            }
            let mut file_failed = false;
            for service in names {
                if !running.contains(service) {
                    logger.error(&format!(
                        "Previously running service {service} is not running after restoration."
                    ));
                    file_failed = true;
                }
            }
            if file_failed {
                failed = true;
            } else {
                let _ = self.step(file, Step::Started);
            }
        }
        if !started.is_empty() {
            logger.info(&format!(
                "Started {} Compose project(s): {}{}.",
                started.len(),
                started.join(", "),
                if failed { " (not all verified)" } else { "" }
            ));
        }
        // Started or not: nobody works on them any more.
        crate::maintenance::uncover(self.env, &started);
        if failed {
            self.env.notify.set_matrix_stopped(true);
            if !self.plan.alerted {
                // Only a delivered alert counts (V-116): else the next try
                // says it again.
                let channel = self.env.notify.notify(
                    Level::Alert(Why::ServiceDown),
                    "AXIOM could not restore managed services",
                    "At least one previously running Compose service could not be restarted or verified. Check the local run marker and restore service availability.",
                    None,
                );
                self.plan.alerted = channel != crate::notify::Channel::None;
            }
            // V-194: the flag only spared the alert the Matrix retries; it
            // stays no longer than that, or every later message of this
            // process would skip a Matrix that is back.
            self.env.notify.set_matrix_stopped(false);
            return false;
        }
        true
    }

    /// Read-only: no managed service runs (the Docker updates need this
    /// before they install). Every doubt counts as "still running".
    #[must_use]
    pub fn all_stopped(&self) -> bool {
        if self.files.is_empty() {
            self.env.logger.warn(
                "No managed Compose projects are available for Docker quiescence verification.",
            );
            return false;
        }
        for file in self.files {
            match self.running_services(file) {
                Err(_) => {
                    self.env
                        .logger
                        .warn(&format!("Could not verify running services for {file}."));
                    return false;
                }
                Ok(running) => {
                    if let Some(service) = running.first() {
                        self.env.logger.warn(&format!(
                            "Managed service {service} in {file} is still running."
                        ));
                        return false;
                    }
                }
            }
        }
        true
    }
}

/// So many groups come up at the same time (V-507): more would only fight
/// for the disk.
const UP_AT_ONCE: usize = 4;

fn docker(env: &Env<'_>, limit: Duration, args: &[&str]) -> Output {
    let command = Command::new("docker", args, limit);
    run_or_stop(env.runner, env.logger, &command, LogOptions::default())
}

/// V-507: stops the lanes of [`Managed::begin_stop`] side by side and says
/// per file whether it worked; a lane ends at its first failure.
#[must_use]
pub fn down_all(env: &Env<'_>, lanes: &[Vec<String>]) -> Vec<(String, bool)> {
    side_by_side(lanes, |lane| {
        let mut done = Vec::new();
        for file in lane {
            let args = ["compose", "-f", file, "down", "--timeout", STOP_TIMEOUT];
            let ok = docker(env, COMPOSE_LIMIT, &args).success();
            done.push((file.clone(), ok));
            if !ok {
                break;
            }
        }
        done
    })
}

/// Works on the lanes side by side and says per file whether it worked.
pub fn side_by_side(
    lanes: &[Vec<String>],
    work: impl Fn(&[String]) -> Vec<(String, bool)> + Sync,
) -> Vec<(String, bool)> {
    let work = &work;
    std::thread::scope(|scope| {
        let running: Vec<_> = lanes
            .iter()
            .map(|lane| scope.spawn(move || work(lane)))
            .collect();
        running
            .into_iter()
            .flat_map(|lane| lane.join().unwrap_or_default())
            .collect()
    })
}

/// Stops the lanes while `other` (the stop of AIO) runs; both to their end.
/// `None` for the lanes: there were none to stop or one died.
pub fn beside<T>(
    stop: Option<(&Env<'_>, &[Vec<String>])>,
    other: impl FnOnce() -> T,
) -> (Option<Vec<(String, bool)>>, T) {
    std::thread::scope(|scope| {
        let down = stop.map(|(env, lanes)| scope.spawn(move || down_all(env, lanes)));
        let other = other();
        (down.and_then(|down| down.join().ok()), other)
    })
}

/// V-546: the Compose files that may stop beside each other, as in the backup
/// (V-507): services joined by `needs` in one group, its files in startup
/// order. Without `[[service]]`, or if they cannot be read, one group with all
/// files, which stops one after the other.
#[must_use]
pub fn groups_of(env: &Env<'_>, files: &[String]) -> Vec<Vec<String>> {
    let lists = crate::backup::Lists {
        targets: Vec::new(),
        compose: files.to_vec(),
        services: crate::lists::service_defs_of(env.paths).unwrap_or_default(),
    };
    let mut groups: Vec<Vec<String>> = lists
        .groups()
        .into_iter()
        .map(|g| g.compose)
        .filter(|g| !g.is_empty())
        .collect();
    let left: Vec<String> = files
        .iter()
        .filter(|file| !groups.iter().any(|g| g.contains(file)))
        .cloned()
        .collect();
    if !left.is_empty() {
        groups.push(left);
    }
    groups
}

/// The name of a Compose project for the log: the folder of its file.
pub(crate) fn project_name(file: &str) -> String {
    std::path::Path::new(file)
        .parent()
        .and_then(|dir| dir.file_name())
        .and_then(|name| name.to_str())
        .unwrap_or(file)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn services_without_needs_between_them_stop_beside_each_other() {
        let b = crate::testing::Bench::new();
        for folder in ["a", "b", "c"] {
            b.write(&format!("opt/{folder}/compose.yml"), "services: {}\n");
            b.write(&format!("srv/{folder}/x"), "x");
        }
        let service = |name: &str, folder: &str, needs: &str| {
            format!(
                "[[service]]\nname = \"{name}\"\ncompose = \"/opt/{folder}/compose.yml\"\npaths = [\"/srv/{folder}\"]\n{needs}"
            )
        };
        b.write(
            "etc/axiom/config.toml",
            &[
                service("db", "a", ""),
                service("web", "b", "needs = [\"db\"]\n"),
                service("solo", "c", ""),
            ]
            .concat(),
        );
        let files: Vec<String> = ["a", "b", "c", "other"]
            .iter()
            .map(|f| format!("/opt/{f}/compose.yml"))
            .collect();
        let facts = crate::record::Facts::none();
        let env = Env {
            paths: &b.paths,
            runner: &b.runner,
            logger: &b.logger,
            notify: &b.notify,
            history: None,
            facts: &facts,
            now: 0,
            zone: jiff::tz::TimeZone::UTC,
            nightly_run_id: None,
            aio: false,
        };
        assert_eq!(
            groups_of(&env, &files),
            [&files[0..2], &files[2..3], &files[3..4]]
        );
    }
}
