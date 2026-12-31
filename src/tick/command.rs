//! `axiom schedule`: show and change the schedules of the tick. Every change
//! is checked before it is written, logged with its old and new value and
//! made under `tick.lock`, so the tick never reads a half-written file.

use super::conf::{Config, Job, SPECS};
use super::once::{Once, Pending};
use super::state::{JobState, PAUSE_FOREVER, State};
use super::status::Status;
use super::{Judge, Spawner, Tick};
use crate::error::{Error, Result};
use crate::fsutil::{self, OwnerCheck};
use crate::lock::{Locks, Mode};
use crate::log::Logger;
use crate::paths::Paths;
use crate::schedule::{self, Catchup, Decision, EXAMPLES, Expr};
use crate::ui::Style;
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a change waits for the tick.
pub const LOCK_WAIT: Duration = Duration::from_secs(10);
/// Width of the line above the scripts of a folder.
const TITLE_WIDTH: usize = 90;
/// What the jobs that protect the server would lose.
fn guarded(job: &str) -> Option<&'static str> {
    match job {
        "nightly" => Some("no backup, no system snapshot, no updates and no reboot"),
        "recovery-check" => {
            Some("no check every 10 minutes that restarts what an interrupted run left stopped")
        }
        _ => None,
    }
}

/// Everything the command needs.
pub struct Schedule<'a> {
    pub paths: &'a Paths,
    pub logger: &'a Logger,
    pub locks: &'a Locks,
    pub spawner: &'a dyn Spawner,
    pub exe: Option<PathBuf>,
    pub zone: TimeZone,
    pub now: i64,
    pub owner: OwnerCheck,
    /// How long a change waits for the tick (ten seconds in production).
    pub lock_wait: Duration,
    /// How the overview looks (own scripts are dimmed on a terminal).
    pub style: Style,
}

fn text(out: &mut dyn Write, line: &str) {
    let _ = writeln!(out, "{line}");
}

impl Schedule<'_> {
    fn local(&self) -> DateTime {
        self.zone
            .to_datetime(Timestamp::from_second(self.now).unwrap_or(Timestamp::UNIX_EPOCH))
    }

    fn stamp(&self, epoch: i64) -> String {
        self.zone
            .to_datetime(Timestamp::from_second(epoch).unwrap_or(Timestamp::UNIX_EPOCH))
            .strftime("%Y-%m-%d %H:%M")
            .to_string()
    }

    /// The slot the tick would see now, the second pass of a repeated hour
    /// included.
    fn current_slot(&self, expr: &Expr) -> Option<schedule::Slot> {
        let now = Timestamp::from_second(self.now).ok()?;
        schedule::current_slot(expr, &self.zone, now).ok().flatten()
    }

    /// `in 3 h 12 min`, `tomorrow 03:00` or `2026-12-01 (Tue) 07:00`.
    fn when(&self, target: DateTime) -> String {
        let now = self.local();
        let days = i64::from((target.date() - now.date()).get_days());
        let minutes = |t: DateTime| i64::from(t.hour()) * 60 + i64::from(t.minute());
        let diff = days * 1440 + minutes(target) - minutes(now);
        match days {
            0 if diff >= 60 => format!("in {} h {} min", diff / 60, diff % 60),
            0 => format!("in {diff} min"),
            1 => format!("tomorrow {:02}:{:02}", target.hour(), target.minute()),
            _ => format!(
                "{:04}-{:02}-{:02} ({}) {:02}:{:02}",
                target.year(),
                target.month(),
                target.day(),
                ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
                    [usize::from(target.weekday().to_monday_zero_offset().cast_unsigned())],
                target.hour(),
                target.minute()
            ),
        }
    }

    fn next_text(&self, job: &Job) -> String {
        schedule::next_slot(&job.expr, self.local())
            .map_or_else(|| "never (off)".to_owned(), |t| self.when(t))
    }

    fn last_text(&self, state: &JobState) -> String {
        let mut out = state.slot.clone().unwrap_or_else(|| "none".to_owned());
        if !state.result.is_empty() {
            out.push(' ');
            out.push_str(&state.result);
        }
        if let Some(start) = state.start {
            let _ = write!(out, ", started {}", self.stamp(start));
        }
        out
    }

    fn pause_text(&self, state: &JobState) -> Option<String> {
        state.paused.filter(|p| *p > self.now).map(|p| {
            let mut text = if p >= PAUSE_FOREVER {
                "paused until 'schedule resume'".to_owned()
            } else {
                format!("paused until {}", self.stamp(p))
            };
            if let Some(since) = state.pause_since {
                let _ = write!(text, ", since {}", self.stamp(since));
            }
            if !state.pause_reason.is_empty() {
                let _ = write!(text, " ({})", state.pause_reason);
            }
            text
        })
    }

    fn require_root(&self) -> Result<()> {
        if self.owner == OwnerCheck::Root && !rustix::process::geteuid().is_root() {
            return Err(Error::usage("This operation must be run as root."));
        }
        Ok(())
    }

    fn config_for_show(&self) -> Config {
        let config = Config::load(self.paths);
        if let Some(error) = &config.error {
            self.logger.warn(&format!(
                "{} is invalid ({error}); the tick uses the default schedules.",
                Config::file(self.paths).display()
            ));
        }
        config
    }

    /// The tick lock, waiting up to ten seconds.
    fn lock(&self) -> Result<crate::lock::Lock> {
        self.locks
            .acquire("tick", Mode::Exclusive, self.lock_wait)?
            .ok_or_else(|| Error::failure("The tick is busy; try again in a minute."))
    }

    /// The configuration for a change; a broken file is never overwritten
    /// with defaults behind the operator's back.
    fn config_for_change(&self) -> Result<Config> {
        let config = Config::load(self.paths);
        match &config.error {
            Some(error) => Err(Error::config(format!(
                "{} is invalid ({error}). Fix it by hand ('axiom schedule check' shows the problem) or remove it to return to the defaults.",
                Config::file(self.paths).display()
            ))),
            None => Ok(config),
        }
    }

    fn write_config(&self, config: &Config) -> Result<()> {
        let file = Config::file(self.paths);
        let dir = self.paths.config_dir();
        if fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(Error::config(format!(
                "{} must not be a symlink.",
                dir.display()
            )));
        }
        if !dir.is_dir() {
            fs::create_dir_all(&dir)
                .and_then(|()| fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)))
                .map_err(|e| Error::failure(format!("Cannot create {}: {e}", dir.display())))?;
        }
        fsutil::write_atomic(&file, config.render().as_bytes(), 0o600)
            .map_err(|_| Error::failure(format!("Cannot write {}.", file.display())))
    }

    fn write_state(&self, state: &State) -> Result<()> {
        let file = State::file(self.paths);
        fsutil::create_private_dir(&self.paths.state_dir())?;
        state
            .save(self.paths)
            .map_err(|_| Error::failure(format!("Cannot write {}.", file.display())))
    }

    /// The job, or the usage error with the job list.
    fn job_named<'c>(config: &'c Config, name: &str) -> Result<&'c Job> {
        config.find(name).ok_or_else(|| {
            Error::usage(format!(
                "Unknown job '{name}'. Jobs: {}. Example: axiom schedule nightly 02:30",
                config.job_list()
            ))
        })
    }

    /// Dispatches the words after `axiom schedule`. `--force` is taken out
    /// before.
    ///
    /// # Errors
    /// Usage, configuration or failure errors with the messages of the
    /// Bash version.
    pub fn command(&self, words: &[&str], out: &mut dyn Write) -> Result<()> {
        let force = words.contains(&"--force");
        let words: Vec<&str> = words.iter().copied().filter(|w| *w != "--force").collect();
        self.require_root()?;
        match words.as_slice() {
            // `show` is what `schedule show --json` hands on (the CLI adds the JSON).
            [] | ["show"] => self.overview(out),
            ["help" | "--help"] | ["help" | "--help", ..] => {
                let _ = write!(out, "{}", help());
                Ok(())
            }
            ["check", ..] => self.check(out),
            ["pause", rest @ ..] => self.pause(rest),
            ["resume", rest @ ..] => self.resume(rest),
            ["run", rest @ ..] => self.run_now(rest.first().copied().unwrap_or("")),
            ["reset", rest @ ..] => self.reset(rest),
            [job] => self.show(job, out),
            [job, word] if word.eq_ignore_ascii_case("default") && self.is_gone(job) => {
                self.forget(job, out)
            }
            [job, catchup, value] if catchup.eq_ignore_ascii_case("catchup") => {
                self.set_catchup(job, value)
            }
            [job, catchup] if catchup.eq_ignore_ascii_case("catchup") => self.set_catchup(job, ""),
            [job, word, time] if word.eq_ignore_ascii_case("once") => self.once(job, time, out),
            [job, expression @ ..] => self.set(job, &expression.join(" "), force, out),
        }
    }

    #[allow(clippy::unnecessary_wraps)]
    fn overview(&self, out: &mut dyn Write) -> Result<()> {
        let config = self.config_for_show();
        let state = State::load(self.paths);
        text(
            out,
            &format!(
                "{:<15} {:<30} {:<26} {}",
                "JOB", "SCHEDULE", "NEXT", "LAST SLOT"
            ),
        );
        for job in config.jobs.iter().filter(|job| job.script.is_none()) {
            // A job no role of this machine runs, still at its default
            // (off), only adds noise.
            if !job.relevant && job.expr_text == job.default_expr {
                continue;
            }
            text(out, &self.row(job, &state));
        }
        self.scripts(&config, &state, out);
        Self::rules(&config, out);
        match Status::read(self.paths) {
            Some(status) => text(
                out,
                &format!(
                    "tick: last run {}s ago, state {}, mode {}",
                    (self.now - status.last_tick.unwrap_or(0)).max(0),
                    status.state,
                    status.mode
                ),
            ),
            None => text(
                out,
                "tick: no run recorded since the boot (is axiom-tick.timer enabled? 'systemctl status axiom-tick.timer')",
            ),
        }
        Ok(())
    }

    /// V-738: which job waits for maintenance. Every other fact is the same
    /// for all: what is put off or cut off by a restart is started again.
    fn rules(config: &Config, out: &mut dyn Write) {
        use crate::tick::conf::Beside;
        text(out, "");
        for (kind, label) in [
            (Beside::Runs, "beside maintenance"),
            (Beside::Waits, "wait for maintenance"),
            (Beside::Excludes, "keep maintenance out"),
            (Beside::Own, "own rule (docs)"),
        ] {
            let names: Vec<&str> = config
                .jobs
                .iter()
                .filter(|job| {
                    (job.relevant || job.expr_text != job.default_expr) && job.beside == kind
                })
                .map(|job| job.name.as_str())
                .collect();
            if !names.is_empty() {
                text(out, &format!("{label}: {}", names.join(", ")));
            }
        }
    }

    fn row(&self, job: &Job, state: &State) -> String {
        let entry = state.job(&job.name);
        let moved = Once::read(self.paths).job(&job.name).at;
        let next = self.pause_text(&entry).unwrap_or_else(|| {
            moved.map_or_else(
                || self.next_text(job),
                |at| format!("once {}", self.stamp(at)),
            )
        });
        format!(
            "{:<15} {:<30} {:<26} {}",
            job.name,
            job.expr_text,
            next,
            self.last_text(&entry)
        )
    }

    /// The own scripts, set apart from the jobs of AXIOM (V-304).
    fn scripts(&self, config: &Config, state: &State, out: &mut dyn Write) {
        let own: Vec<&Job> = config.jobs.iter().filter(|j| j.script.is_some()).collect();
        if own.is_empty()
            && config.problems.is_empty()
            && config.missing.is_empty()
            && config.job_error.is_none()
        {
            return;
        }
        // One block per folder, so that several folders stay readable.
        for folder in &config.folders {
            let here = |job: &&&Job| job.script.as_deref().and_then(Path::parent) == Some(folder);
            let mut jobs = own.iter().filter(here).peekable();
            if jobs.peek().is_none() {
                continue;
            }
            text(out, "");
            let title = format!("── Scripts · {} ", folder.display());
            let title = format!("{title:─<TITLE_WIDTH$}");
            text(out, &self.style.dim(&title));
            for job in jobs {
                text(out, &self.style.dim(&self.row(job, state)));
                if let Some(script) = &job.script
                    && let Err(error) = crate::scripts::check_script(script, self.owner)
                {
                    text(out, &format!("  cannot start: {}", error.message()));
                }
            }
        }
        text(out, "");
        for line in Self::script_problems(config) {
            text(out, &format!("SCRIPT PROBLEM: {line}"));
        }
    }

    /// What is wrong with the own scripts, one line each.
    fn script_problems(config: &Config) -> Vec<String> {
        let gone = config.missing.iter().map(|name| gone_text(name));
        config
            .job_error
            .iter()
            .cloned()
            .chain(config.problems.iter().map(|p| p.text.clone()))
            .chain(gone)
            .collect()
    }

    /// No job has this name, but `schedule.conf` or a past run knows it.
    fn is_gone(&self, name: &str) -> bool {
        let config = Config::load(self.paths);
        config.find(name).is_none()
            && (config.unknown.iter().any(|(n, _)| n == name)
                || crate::scripts::ever_run(self.paths).contains(name))
    }

    /// `NAME default` for a script that is gone: nothing of it is kept.
    fn forget(&self, name: &str, out: &mut dyn Write) -> Result<()> {
        let _lock = self.lock()?;
        let mut config = self.config_for_change()?;
        // Read before anything is written (V-562).
        let mut state = State::try_load(self.paths)?;
        if config.unknown.iter().any(|(n, _)| n == name) {
            config.unknown.retain(|(n, _)| n != name);
            self.write_config(&config)?;
        }
        state.set(name, JobState::default());
        self.write_state(&state)?;
        crate::scripts::forget(self.paths, name, self.now)?;
        self.logger.info(&format!(
            "The schedule and the record of {name} are removed."
        ));
        text(out, &format!("{name}: forgotten"));
        Ok(())
    }

    fn show(&self, name: &str, out: &mut dyn Write) -> Result<()> {
        let config = Config::load(self.paths);
        let job = Self::job_named(&config, name)?;
        let config = self.config_for_show();
        let job = config.job(&job.name);
        let entry = State::load(self.paths).job(name);
        text(
            out,
            &format!(
                "job:        {} (runs \"axiom {}\")\nschedule:   {}\ncatchup:    {}\ndefault:    {} (catchup {})",
                name,
                job.command.join(" "),
                job.expr_text,
                job.catchup_text,
                job.default_expr,
                job.default_catchup
            ),
        );
        if let Some(script) = &job.script {
            text(out, &format!("script:     {}", script.display()));
            if let Err(error) = crate::scripts::check_script(script, self.owner) {
                text(
                    out,
                    &format!("            cannot start: {}", error.message()),
                );
            }
            text(
                out,
                &format!(
                    "last run:   {}",
                    crate::scripts::last_run(self.paths, name, self.now)
                ),
            );
        }
        text(out, &format!("last slot:  {}", self.last_text(&entry)));
        if let Some(pause) = self.pause_text(&entry) {
            text(out, &format!("pause:      {pause}"));
        }
        if let Some(once) = self.once_text(&Once::read(self.paths).job(name)) {
            text(out, &format!("once:       {once}"));
        }
        let mut at = self.local();
        for i in 1..=5 {
            let Some(next) = schedule::next_slot(&job.expr, at) else {
                text(out, "next runs:  none (off)");
                break;
            };
            at = next;
            let when = self.when(next);
            if i == 1 {
                text(out, &format!("next runs:  {when}"));
            } else {
                text(out, &format!("            {when}"));
            }
        }
        Ok(())
    }

    fn set(&self, name: &str, expression: &str, force: bool, out: &mut dyn Write) -> Result<()> {
        let config = Config::load(self.paths);
        let job = Self::job_named(&config, name)?;
        let expression = if expression.eq_ignore_ascii_case("default") {
            job.default_expr.clone()
        } else {
            expression.to_lowercase()
        };
        let parsed = schedule::parse(&expression).map_err(|e| {
            let e = e
                .split_once(". Allowed: ")
                .map_or(e.clone(), |(what, _)| format!("{what}. Forms: {EXAMPLES}"));
            Error::usage(e)
        })?;
        if parsed == Expr::Off
            && !force
            && let Some(loss) = guarded(name)
        {
            return Err(Error::usage(format!(
                "Taking {name} off the schedule means {loss}. Add --force if that is really wanted."
            )));
        }
        let _lock = self.lock()?;
        let mut config = self.config_for_change()?;
        // V-562: no new schedule without the state that belongs to it.
        let mut state = State::try_load(self.paths)?;
        let job = config
            .jobs
            .iter_mut()
            .find(|j| j.name == name)
            .expect("known job");
        let old = std::mem::replace(&mut job.expr_text, expression.clone());
        let old_expr = std::mem::replace(&mut job.expr, parsed);
        let job = job.clone();
        self.write_config(&config)?;
        if let Some(slot) = self.current_slot(&job.expr) {
            let mut entry = state.job(name);
            entry.slot = Some(slot.text);
            "rescheduled".clone_into(&mut entry.result);
            state.set(name, entry);
            if let Err(error) = self.write_state(&state) {
                // The new schedule must not be active with the old state
                // (it could start an unexpected run at once): put it back.
                if let Some(job) = config.jobs.iter_mut().find(|j| j.name == name) {
                    job.expr_text.clone_from(&old);
                    job.expr = old_expr;
                }
                let _ = self.write_config(&config);
                return Err(error);
            }
        }
        self.forget_once(&[name.to_owned()])?;
        self.logger.info(&format!(
            "Schedule of {name} changed from '{old}' to '{expression}'."
        ));
        if job.expr == Expr::Off
            && let Some(loss) = guarded(name)
        {
            self.logger.warn(&format!("{name} is off: {loss}."));
        }
        text(
            out,
            &format!("{name}: {expression}; next run {}", self.next_text(&job)),
        );
        for note in job.expr.warnings() {
            self.logger.warn(&format!("{name}: {note}"));
            text(out, &format!("Note: {note}"));
        }
        Ok(())
    }

    /// `JOB once HH:MM|off` (V-420).
    fn once(&self, name: &str, time: &str, out: &mut dyn Write) -> Result<()> {
        let usage = || {
            Error::usage(format!(
                "Usage: axiom schedule {name} once HH:MM|off (the next time the clock shows HH:MM)."
            ))
        };
        let config = Config::load(self.paths);
        Self::job_named(&config, name)?;
        let config = self.config_for_show();
        let job = config.job(name);
        let cancel = time.eq_ignore_ascii_case("off");
        let at = if cancel {
            None
        } else {
            if time.len() != 5 || time.as_bytes()[2] != b':' {
                return Err(usage());
            }
            if job.expr.is_every() {
                return Err(Error::usage(format!(
                    "{name} runs every few minutes; 'axiom schedule run {name}' starts it now."
                )));
            }
            let daily = schedule::parse(time).map_err(|_| usage())?;
            let local = schedule::next_slot(&daily, self.local()).ok_or_else(usage)?;
            Some(schedule::Slot::from_local(&self.zone, local).map_err(Error::failure)?)
        };
        let _lock = self.lock()?;
        let mut once = Once::try_read(&Once::file(self.paths))?;
        let entry = State::load(self.paths).job(name);
        let pending = match at {
            None => Pending::default(),
            Some(at) => {
                if self.pause_text(&entry).is_some() {
                    return Err(Error::usage(format!(
                        "{name} is paused; 'axiom schedule resume {name}' first."
                    )));
                }
                let next = schedule::next_slot(&job.expr, self.local())
                    .and_then(|local| schedule::Slot::from_local(&self.zone, local).ok());
                if next.as_ref().is_some_and(|next| next.epoch == at.epoch) {
                    return Err(Error::usage(format!("{name} runs at that time anyway.")));
                }
                Pending {
                    at: Some(at.epoch),
                    skip: next.map(|next| next.text),
                }
            }
        };
        once.set(name, pending.clone());
        fsutil::create_private_dir(&self.paths.state_dir())?;
        once.write(self.paths)?;
        let line = self.once_text(&pending).map_or_else(
            || format!("{name}: no moved run; next run {}", self.next_text(job)),
            |text| format!("{name}: {text}"),
        );
        self.logger.info(&format!("{line}."));
        text(out, &line);
        Ok(())
    }

    fn once_text(&self, pending: &Pending) -> Option<String> {
        let skip = pending.skip.as_ref().map(|slot| slot.replace('T', " "));
        match (pending.at, skip) {
            (Some(at), Some(skip)) => Some(format!(
                "runs once at {}, instead of {skip}",
                self.stamp(at)
            )),
            (Some(at), None) => Some(format!("runs once at {}", self.stamp(at))),
            (None, Some(skip)) => Some(format!("the run of {skip} was moved and gives way")),
            (None, None) => None,
        }
    }

    /// A new schedule or record ends a moved run.
    fn forget_once(&self, names: &[String]) -> Result<()> {
        // The change itself is made; only the moved runs stay (V-563).
        let mut once = match Once::try_read(&Once::file(self.paths)) {
            Ok(once) => once,
            Err(error) => {
                self.logger.warn(&format!(
                    "A moved run is not taken back: {}.",
                    error.message()
                ));
                return Ok(());
            }
        };
        let mut changed = false;
        for name in names {
            changed |= once.set(name, Pending::default());
        }
        if changed {
            once.write(self.paths)?;
        }
        Ok(())
    }

    fn set_catchup(&self, name: &str, value: &str) -> Result<()> {
        let config = Config::load(self.paths);
        let job = Self::job_named(&config, name)?;
        let default = job.default_catchup.clone();
        let value = value.to_lowercase();
        let value = if value == "default" { default } else { value };
        let window = Catchup::parse(&value).map_err(|_| {
            Error::usage(format!(
                "Usage: axiom schedule {name} catchup 0|<N>h|<N>d|any|default (for example 2h)."
            ))
        })?;
        let _lock = self.lock()?;
        let mut config = self.config_for_change()?;
        let job = config
            .jobs
            .iter_mut()
            .find(|j| j.name == name)
            .expect("known job");
        let old = std::mem::replace(&mut job.catchup_text, value.clone());
        job.catchup = window;
        self.write_config(&config)?;
        self.logger.info(&format!(
            "Catch-up window of {name} changed from '{old}' to '{value}'."
        ));
        Ok(())
    }

    /// The jobs a `pause`, `resume` or `reset` names.
    fn targets(&self, target: &str) -> Result<Vec<String>> {
        let config = Config::load(self.paths);
        if target == "all" {
            return Ok(config.jobs.iter().map(|j| j.name.clone()).collect());
        }
        Self::job_named(&config, target).map(|j| vec![j.name.clone()])
    }

    /// `pause JOB|all [--for DURATION] [--reason TEXT]`; without a duration
    /// until `resume` (V-105). The older `pause JOB DURATION` still works.
    fn pause(&self, args: &[&str]) -> Result<()> {
        let usage = || {
            Error::usage(
                "Usage: axiom schedule pause <job|all> [--for DURATION] [--reason TEXT]; DURATION like 30m, 2h, 3d; without --for the pause lasts until 'axiom schedule resume'.",
            )
        };
        let (mut target, mut duration, mut reason) = (None, None, String::new());
        let mut words = args.iter().copied();
        while let Some(word) = words.next() {
            match word {
                "--for" => duration = Some(words.next().ok_or_else(usage)?),
                "--reason" => {
                    let text: String = words
                        .next()
                        .ok_or_else(usage)?
                        .chars()
                        .map(|c| if c == '|' || c.is_control() { ' ' } else { c })
                        .take(80)
                        .collect();
                    text.trim().clone_into(&mut reason);
                }
                _ if word.starts_with("--") => return Err(usage()),
                _ if target.is_none() => target = Some(word),
                _ if duration.is_none() => duration = Some(word),
                _ => return Err(usage()),
            }
        }
        let target = target.ok_or_else(usage)?;
        let jobs = self.targets(target)?;
        let until = match duration {
            None => PAUSE_FOREVER,
            Some(text) => self.now + parse_duration(text).ok_or_else(usage)?,
        };
        let _lock = self.lock()?;
        let mut state = State::try_load(self.paths)?;
        for job in &jobs {
            let mut entry = state.job(job);
            entry.paused = Some(until);
            entry.pause_since = Some(self.now);
            entry.pause_reason.clone_from(&reason);
            state.set(job, entry);
        }
        self.write_state(&state)?;
        self.logger.info(&if until >= PAUSE_FOREVER {
            format!("Paused {target} until 'axiom schedule resume'; nothing is made up afterwards.")
        } else {
            format!(
                "Paused {target} until {}; nothing is made up afterwards.",
                self.stamp(until)
            )
        });
        Ok(())
    }

    fn resume(&self, args: &[&str]) -> Result<()> {
        let target = args.first().copied().unwrap_or("");
        let jobs = self.targets(target)?;
        let _lock = self.lock()?;
        let mut state = State::try_load(self.paths)?;
        for job in &jobs {
            let mut entry = state.job(job);
            // The end stays recorded: the monitor awaits the next regular run from then on.
            if entry.paused.is_some_and(|until| until > self.now) {
                entry.paused = Some(self.now);
            }
            entry.pause_reason.clear();
            state.set(job, entry);
        }
        self.write_state(&state)?;
        self.logger.info(&format!("Pause of {target} ended."));
        Ok(())
    }

    fn reset(&self, args: &[&str]) -> Result<()> {
        let target = args.first().copied().unwrap_or("");
        let jobs = self.targets(target)?;
        let _lock = self.lock()?;
        let mut state = State::try_load(self.paths)?;
        for job in &jobs {
            state.set(job, JobState::default());
        }
        self.write_state(&state)?;
        self.forget_once(&jobs)?;
        self.logger.info(&format!(
            "Schedule record of {target} reset; the next tick starts counting from its next slot (pauses ended too)."
        ));
        Ok(())
    }

    fn run_now(&self, name: &str) -> Result<()> {
        let probe = Config::load(self.paths);
        Self::job_named(&probe, name)?;
        let _lock = self.lock()?;
        if self.locks.is_held(&format!("job-{name}")) {
            return Err(Error::failure(format!(
                "{name} is running already; see 'axiom status' and {}.",
                self.paths.log_file().display()
            )));
        }
        let config = Config::load(self.paths);
        if let Some(error) = &config.error {
            self.logger.warn(&format!(
                "{} is invalid ({error}); the default schedules are used.",
                Config::file(self.paths).display()
            ));
        }
        let tick = Tick {
            paths: self.paths,
            logger: self.logger,
            locks: self.locks,
            spawner: self.spawner,
            exe: self.exe.clone(),
            zone: self.zone.clone(),
            now: self.now,
            owner: self.owner,
        };
        let job = config.job(name);
        if !tick.start_by_hand(job) {
            return Err(Error::failure(format!("Could not start {name}.")));
        }
        // The job runs already: what follows only records it (V-562).
        let recorded = State::try_load(self.paths).and_then(|mut state| {
            self.record_by_hand(&mut state, job);
            self.write_state(&state)
        });
        if recorded.is_err() {
            self.logger.warn(&format!(
                "Cannot record the start in {}.",
                State::file(self.paths).display()
            ));
        }
        self.logger.info(&format!(
            "Started {name} by hand; its output goes to {}.",
            self.paths.log_file().display()
        ));
        Ok(())
    }

    fn record_by_hand(&self, state: &mut State, job: &Job) {
        let mut entry = state.job(&job.name);
        entry.start = Some(self.now);
        "started-by-hand".clone_into(&mut entry.result);
        // A job without a record keeps a slot: otherwise the tick would
        // treat it as unknown.
        if entry.slot.is_none() {
            entry.slot = self.current_slot(&job.expr).map(|slot| slot.text);
        }
        state.set(&job.name, entry);
    }

    /// Checks the file and shows what the tick would do now. Changes
    /// nothing.
    fn check(&self, out: &mut dyn Write) -> Result<()> {
        let file = Config::file(self.paths);
        if fs::symlink_metadata(&file).is_ok() {
            fsutil::check_private(&file, self.owner)?;
        }
        let config = Config::load(self.paths);
        if let Some(error) = &config.error {
            self.logger.error(&format!("{}: {error}", file.display()));
        }
        let state = State::load(self.paths);
        let judge = Judge {
            locks: self.locks,
            zone: &self.zone,
            now: self.now,
        };
        for job in &config.jobs {
            if !job.relevant && job.expr_text == job.default_expr {
                continue;
            }
            let entry = state.job(&job.name);
            let verdict = judge.verdict(job, &entry);
            let slot = verdict.slot.as_ref().map_or("", |s| s.text.as_str());
            let reply = match &verdict.decision {
                Decision::None if verdict.slot.is_none() => "off".to_owned(),
                Decision::None => format!(
                    "nothing due (last slot {})",
                    entry.slot.as_deref().unwrap_or(slot)
                ),
                Decision::First => {
                    format!("first sight: counts from slot {slot}, starts nothing now")
                }
                Decision::ClockReset => format!(
                    "its record (slot {}) lies more than a day ahead: the tick starts counting anew",
                    entry.slot.as_deref().unwrap_or("")
                ),
                Decision::ClockBackwards => format!(
                    "the clock is behind its last start: nothing starts until it has caught up ('axiom schedule reset {}' starts anew)",
                    job.name
                ),
                Decision::Paused => format!("slot {slot} is paused"),
                Decision::Missed { late, .. } => {
                    format!("slot {slot} would be recorded as missed ({late}s late)")
                }
                Decision::Busy => {
                    format!("slot {slot} would be skipped: the job is still running")
                }
                Decision::Due => format!("would start now (slot {slot})"),
            };
            text(out, &format!("{:<15} {reply}", job.name));
        }
        for line in Self::script_problems(&config) {
            text(out, &line);
        }
        if config.error.is_some() {
            return Err(Error::config(
                "The schedule file is invalid; the tick uses the default schedules until it is fixed.",
            ));
        }
        self.logger.info("The schedule file is valid.");
        Ok(())
    }

    /// The tick's lines in `axiom status`; nothing before the tick was ever
    /// switched on.
    ///
    /// # Errors
    /// Never; the signature matches the other status parts.
    pub fn status(&self, out: &mut dyn Write) -> Result<()> {
        if fs::symlink_metadata(Status::file(self.paths)).is_err()
            && fs::symlink_metadata(State::file(self.paths)).is_err()
        {
            return Ok(());
        }
        let status = Status::read(self.paths).unwrap_or_default();
        if let Some(last) = status.last_tick {
            let ago = (self.now - last).max(0);
            let word = if status.state.is_empty() {
                "unknown"
            } else {
                &status.state
            };
            text(out, &format!("tick: {word}, last tick {ago}s ago"));
        } else {
            text(out, "tick: no tick recorded since the boot");
        }
        let state = State::load(self.paths);
        for job in &Config::load(self.paths).jobs {
            let entry = state.job(&job.name);
            if matches!(
                entry.result.as_str(),
                "missed" | "start-failed" | "clock-reset"
            ) {
                text(out, &format!("  {}: last slot {}", job.name, entry.result));
            }
            // An ended pause is no pause: "paused until <yesterday>" made
            // the status look as if the nightly were still stopped
            // (2026-12-20).
            if let Some(when) = self.pause_text(&entry) {
                text(out, &format!("  {}: {when}", job.name));
            }
            if let Some(once) = self.once_text(&Once::read(self.paths).job(&job.name)) {
                text(out, &format!("  {}: {once}", job.name));
            }
        }
        Ok(())
    }

    /// `axiom check` fails on an invalid schedule file.
    ///
    /// # Errors
    /// A configuration error for an unsafe or invalid file.
    pub fn check_settings(&self) -> Result<()> {
        let file = Config::file(self.paths);
        if fs::symlink_metadata(&file).is_err() {
            return Ok(());
        }
        fsutil::check_private(&file, self.owner)?;
        match Config::load(self.paths).error {
            Some(error) => Err(Error::config(format!(
                "{} is invalid: {error}; the tick uses the default schedules until it is fixed ('axiom schedule check').",
                file.display()
            ))),
            None => Ok(()),
        }
    }
}

/// What the operator reads about a script that is gone.
#[must_use]
pub fn gone_text(name: &str) -> String {
    format!(
        "the script {name} is gone from the script folders; if that is meant: 'sudo axiom schedule {name} default'"
    )
}

/// `30m`, `2h`, `3d` as seconds.
fn parse_duration(text: &str) -> Option<i64> {
    let text = text.to_lowercase();
    if text.is_empty() {
        return None;
    }
    let (digits, unit) = crate::plain::split_last(&text);
    if digits.is_empty()
        || digits.len() > 5
        || digits.starts_with('0')
        || !digits.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let unit = match unit {
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        _ => return None,
    };
    Some(digits.parse::<i64>().ok()? * unit)
}

/// The text of `axiom schedule help`.
#[must_use]
pub fn help() -> String {
    let jobs = SPECS.map(|s| s.name).join(", ");
    format!(
        "\
axiom schedule                         all jobs: schedule, next run, last slot and result; tick state
axiom schedule JOB                     one job with its next five runs and its default
axiom schedule JOB EXPRESSION          change the schedule, e.g. axiom schedule nightly 02:30
axiom schedule JOB default             back to the default; forgets a script that is gone
axiom schedule JOB once HH:MM|off      move only the next run to the next HH:MM, or take that back
axiom schedule JOB off [--force]       no runs by schedule (nightly and recovery-check need --force)
axiom schedule JOB catchup DURATION    catch-up window: 0, 2h, 1d, any or default
axiom schedule pause JOB|all [--for DURATION] [--reason TEXT]  no runs and no alarm for what is missed, until resume (or for 30m, 2h, 3d)
axiom schedule resume JOB|all          end a pause
axiom schedule run JOB                 start now, the same way as the tick
axiom schedule reset JOB|all           forget the record (after a wrong clock): count anew from the next slot
axiom schedule check                   check the file and show what the tick would do now

Expressions (upper or lower case; several times separated by ';', e.g. 06:00; 18:00):
  03:00                    every day
  sun 06:00                on these weekdays: mon tue wed thu fri sat sun, weekdays, weekends (mon,thu 22:15)
  day 1,15 07:00 jan,jul   on these days of the month (1 to 28), optionally only in these months
  every 10m at :05         every N minutes (1m to 720m) or hours (every 6h at :30), counted from midnight
  off                      no runs by schedule
Jobs: {jobs}, and your own scripts: every *.sh and *.py in the folders of [scripts] in config.toml (default /opt/scripts).
A line in the script sets its default: # axiom: time=mon 05:00 timeout=2h when-idle (also exclusive, alert-after=3, catchup=3h).
File names in .axiomignore in the folder are not listed.
"
    )
}

#[cfg(test)]
mod tests;
