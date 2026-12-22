//! `axiom apps update [--now]`: the weekly Nextcloud app updates.
//!
//! AIO updates the apps only with its own daily-backup schedule switched
//! on; AXIOM replaced that schedule, so this does what AIO's checkbox "update
//! the apps on Saturdays" would do: on the configured weekday, after a
//! confirmed AIO backup of the same day, `occ app:update --all` in the AIO
//! Nextcloud container, then what AIO's entrypoint does afterwards
//! (maintenance mode off, `occ upgrade`, `nextcloud-aio` enabled again).

use crate::aio::control::Control;
use crate::error::{Error, Result};
use crate::exec::{Command, LogOptions, Output, run_or_stop, stopped_reason};
use crate::job::Env;
use crate::lock::{Locks, Mode};
use crate::notify::{Level, Why};
use regex::Regex;
use std::fmt::Write as _;
use std::sync::OnceLock;
use std::time::Duration;

/// ISO weekday of the default (Saturday); 0 switches the step off.
pub const DEFAULT_WEEKDAY: u8 = 6;
const LIST_SECONDS: u64 = 300;
const UPDATE_SECONDS: u64 = 3600;
const UPGRADE_SECONDS: u64 = 1800;
pub(crate) const WAIT_ATTEMPTS: u32 = 20;
pub(crate) const WAIT_DELAY: Duration = Duration::from_secs(30);
const NAMES_SHOWN: usize = 8;
const CONTAINER: &str = "nextcloud-aio-nextcloud";

/// An app with an update: name and the new version.
type Pending = (String, String);

/// The weekday setting: `None` (not set) and out-of-range values give the
/// default (the latter with a warning from the caller).
#[must_use]
pub fn weekday(setting: Option<u64>) -> (u8, bool) {
    match setting {
        None => (DEFAULT_WEEKDAY, true),
        Some(n @ 0..=7) => (u8::try_from(n).unwrap_or(DEFAULT_WEEKDAY), true),
        Some(_) => (DEFAULT_WEEKDAY, false),
    }
}

/// What the update needs from the outside world.
pub struct Apps<'a> {
    pub env: &'a Env<'a>,
    pub locks: &'a Locks,
    pub sleep: &'a dyn Fn(Duration),
    /// Seconds since the epoch, read again each time.
    pub clock: &'a dyn Fn() -> i64,
    /// `NEXTCLOUD_APP_UPDATE_WEEKDAY`, if set.
    pub weekday_setting: Option<u64>,
    /// The checks that come after the weekday gate (private directories).
    pub preflight: &'a dyn Fn() -> Result<()>,
}

fn pending_pattern() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"^([A-Za-z0-9_.-]+) new version available: ([0-9][0-9A-Za-z.+~-]{0,40})$")
            .expect("a valid pattern")
    })
}

/// The apps of `occ app:update --all --showonly`; only lines of the known
/// form count.
#[must_use]
pub fn parse_pending(text: &str) -> Vec<Pending> {
    text.lines()
        .filter_map(|line| {
            pending_pattern()
                .captures(line)
                .map(|c| (c[1].to_owned(), c[2].to_owned()))
        })
        .collect()
}

/// The way occ says that nothing is pending (2026-12-20: "All apps are
/// up-to-date or no updates could be found").
fn is_up_to_date_line(line: &str) -> bool {
    let line = line.trim().to_ascii_lowercase();
    line.starts_with("all apps are up-to-date") || line.starts_with("all apps are up to date")
}

/// `a, b, c, +N more`: the first names of the list.
#[must_use]
pub fn names(items: &[Pending]) -> String {
    let mut text: Vec<&str> = items
        .iter()
        .take(NAMES_SHOWN)
        .map(|(n, _)| n.as_str())
        .collect();
    let mut out = text.join(", ");
    if items.len() > NAMES_SHOWN {
        let _ = write!(out, ", +{} more", items.len() - NAMES_SHOWN);
    }
    text.clear();
    out
}

/// The value of `key` in `occ status`; `None` if the field is missing
/// (a changed format must not read as "false").
fn status_has(text: &str, key: &str) -> Option<bool> {
    let pattern = format!(r"{key}:\s*(true|false)\b");
    let re = Regex::new(&pattern).ok()?;
    re.captures(text).map(|c| &c[1] == "true")
}

impl Apps<'_> {
    fn occ(&self, seconds: u64, args: &[&str]) -> Output {
        let mut all = vec!["exec", "-u", "www-data", CONTAINER, "php", "occ"];
        all.extend_from_slice(args);
        let command = Command::new("docker", &all, Duration::from_secs(seconds));
        run_or_stop(
            self.env.runner,
            self.env.logger,
            &command,
            LogOptions::default(),
        )
    }

    fn list_pending(&self) -> std::result::Result<Vec<Pending>, String> {
        let out = self.occ(LIST_SECONDS, &["app:update", "--all", "--showonly"]);
        if out.success() {
            let pending = parse_pending(&out.stdout);
            // Text without a single known line is a changed format (or an
            // error message), never "no updates".
            if pending.is_empty()
                && out
                    .stdout
                    .lines()
                    .any(|l| !l.trim().is_empty() && !is_up_to_date_line(l))
            {
                let shown: String = out.stdout.trim().chars().take(200).collect();
                return Err(format!(
                    "The list of pending Nextcloud app updates has an unknown format (occ app:update --showonly): {shown}"
                ));
            }
            Ok(pending)
        } else {
            Err("occ could not list the pending Nextcloud app updates.".to_owned())
        }
    }

    /// The marker of the last verified AIO backup is from today.
    fn backup_confirmed_today(&self) -> std::result::Result<(), String> {
        let file = self.env.paths.aio_success_file();
        let regular = std::fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file());
        let text = if regular {
            std::fs::read_to_string(&file).ok()
        } else {
            None
        };
        let Some(text) = text else {
            return Err("No confirmed AIO backup is recorded.".to_owned());
        };
        let stamp = text
            .lines()
            .find_map(|l| l.strip_prefix("timestamp="))
            .filter(|v| (1..=12).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|v| v.parse::<i64>().ok());
        let Some(stamp) = stamp else {
            return Err("The AIO backup marker has no readable time.".to_owned());
        };
        let day = |seconds: i64| {
            jiff::Timestamp::from_second(seconds)
                .ok()
                .map(|t| self.env.zone.to_datetime(t).date())
        };
        let (Some(then), Some(today)) = (day(stamp), day((self.clock)())) else {
            return Err("The time of the AIO backup marker could not be read.".to_owned());
        };
        if then == today {
            Ok(())
        } else {
            Err(format!(
                "The last confirmed AIO backup is from {then}, not from today."
            ))
        }
    }

    /// 0 = yes, 1 = no, 2 = occ failed.
    fn status_has(&self, key: &str) -> std::result::Result<bool, ()> {
        let out = self.occ(60, &["status"]);
        if !out.success() {
            return Err(());
        }
        status_has(&out.combined(), key).ok_or(())
    }

    /// The steps of AIO's entrypoint after `occ app:update --all`.
    fn finish_upgrade(&self) -> std::result::Result<(), String> {
        let logger = self.env.logger;
        match self.status_has("maintenance") {
            Ok(true) => {
                logger.info(
                    "Nextcloud is in maintenance mode after the app update; switching it off.",
                );
                if !self.occ(60, &["maintenance:mode", "--off"]).success() {
                    return Err(
                        "Maintenance mode could not be switched off after the app update."
                            .to_owned(),
                    );
                }
            }
            Ok(false) => {}
            Err(()) => {
                return Err("The Nextcloud status could not be read after the app update (maintenance check).".to_owned());
            }
        }
        match self.status_has("needsDbUpgrade") {
            Ok(true) => {
                logger.info("An app update needs a database upgrade; running occ upgrade.");
                if !self.occ(UPGRADE_SECONDS, &["upgrade"]).success() {
                    return Err("occ upgrade failed after the app update.".to_owned());
                }
                if !self
                    .occ(120, &["app:enable", "nextcloud-aio", "--force"])
                    .success()
                {
                    return Err(
                        "The nextcloud-aio app could not be enabled again after occ upgrade."
                            .to_owned(),
                    );
                }
            }
            Ok(false) => {}
            Err(()) => {
                return Err(
                    "The Nextcloud status could not be read after the app update (upgrade check)."
                        .to_owned(),
                );
            }
        }
        Ok(())
    }

    fn today(&self) -> Option<jiff::civil::Date> {
        jiff::Timestamp::from_second((self.clock)())
            .ok()
            .map(|t| self.env.zone.to_datetime(t).date())
    }

    /// V-213: due on the weekday, and on every later day until an update has
    /// ended well since that weekday (a missing record counts as "never").
    fn due(&self, weekday: u8) -> bool {
        let Some(today) = self.today() else {
            return false;
        };
        let file = self.env.paths.apps_success_file();
        let last = std::fs::read_to_string(file)
            .ok()
            .and_then(|text| text.trim().parse::<jiff::civil::Date>().ok());
        is_due(today, weekday, last)
    }

    /// Notes the day of an update that ended well.
    fn record_success(&self) {
        let Some(today) = self.today() else {
            return;
        };
        let file = self.env.paths.apps_success_file();
        if let Err(e) = crate::fsutil::write_atomic(&file, format!("{today}\n").as_bytes(), 0o600) {
            self.env.logger.warn(&format!(
                "The day of the app update could not be recorded ({e}); the update may run again tomorrow."
            ));
        }
    }

    /// An alert leaves an incident with the facts behind it (V-116); the
    /// message names the files.
    fn notify(&self, level: Level, subject: &str, text: &str) {
        if level.is_alert() {
            let mut evidence =
                crate::record::Evidence::begin(subject, self.env.logger.run_id().as_str());
            evidence.add_text("message", text);
            let raised = self
                .env
                .recorder()
                .raise("apps", subject, Some(evidence), None);
            self.env
                .notify
                .notify(level, subject, &format!("{text}{}", raised.note()), None);
        } else {
            self.env.notify.notify(level, subject, text, None);
        }
    }

    fn wait_idle(&self) -> crate::aio::Waited {
        Control::new(self.env, "", self.sleep, self.clock).wait_until_idle(
            WAIT_ATTEMPTS,
            WAIT_DELAY,
            0,
        )
    }

    /// `apps update [--now]`.
    ///
    /// # Errors
    /// The failure after the alert was sent; a deferral is `Ok`.
    #[allow(clippy::too_many_lines)]
    pub fn run(&self, now_flag: bool) -> Result<()> {
        let logger = self.env.logger;
        let (weekday, valid) = weekday(self.weekday_setting);
        if !valid {
            logger.warn(&format!(
                "NEXTCLOUD_APP_UPDATE_WEEKDAY={} is outside 0..7; the default {DEFAULT_WEEKDAY} (Saturday) is used.",
                self.weekday_setting.unwrap_or(0)
            ));
        }
        if !now_flag {
            if weekday == 0 {
                logger.info(
                    "Nextcloud app updates are switched off (NEXTCLOUD_APP_UPDATE_WEEKDAY=0).",
                );
                return Ok(());
            }
            if !self.due(weekday) {
                logger.info(&format!(
                    "No Nextcloud app update today; it is due on weekday {weekday} (1 = Monday), and again on the following days if it did not work."
                ));
                return Ok(());
            }
        }
        let Some(_maintenance) = self.locks.maintenance()? else {
            return Err(Error::failure(
                "Another AXIOM maintenance run is active; the Nextcloud app update was deferred.",
            ));
        };
        (self.preflight)()?;
        let Some(_repository) = self.locks.repository("aio-borg", Mode::Exclusive)? else {
            self.notify(
                Level::Info,
                "AXIOM app updates deferred",
                "The AIO Borg repository is busy; the Nextcloud app update waits for the next run.",
            );
            return Ok(());
        };
        if let Err(reason) = self.backup_confirmed_today() {
            // V-157: a deferral resolves itself; an alert only when it repeats.
            let (level, text) = crate::streak::level(
                self.env.paths,
                "apps-deferred",
                self.env.now,
                &format!(
                    "{reason} The Nextcloud apps were not updated; run 'axiom aio backup' first or wait for the next run."
                ),
                Why::ActionNeeded("axiom aio backup"),
            );
            self.notify(level, "AXIOM app updates deferred", &text);
            return Ok(());
        }
        let waited = self.wait_idle();
        if !waited.ready {
            let (level, text) = crate::streak::level(
                self.env.paths,
                "apps-deferred",
                self.env.now,
                &format!(
                    "AIO is not healthy and idle (state: {}; {}). The Nextcloud apps were not updated.",
                    waited.last.state, waited.last.reason
                ),
                Why::ActionNeeded("axiom aio status"),
            );
            self.notify(level, "AXIOM app updates deferred", &text);
            return Ok(());
        }

        // V-186: not deferred this time; the weekly count starts again.
        crate::streak::clear(self.env.paths, "apps-deferred");
        let before = match self.list_pending() {
            Ok(list) => list,
            Err(reason) => {
                self.notify(
                    Level::Alert(Why::ActionNeeded("axiom apps")),
                    "AXIOM app update failed",
                    &format!("{reason} Nothing was changed."),
                );
                return Err(Error::failure(reason));
            }
        };
        if before.is_empty() {
            logger.info("All Nextcloud apps are up to date.");
            self.record_success();
            return Ok(());
        }
        logger.info(&format!(
            "Updating {} Nextcloud app(s): {}.",
            before.len(),
            names(&before)
        ));

        let started = (self.clock)();
        let update = self.occ(UPDATE_SECONDS, &["app:update", "--all"]);
        let status = update.status_number();
        let mut stopped = String::new();
        if status != 0 {
            let elapsed = u64::try_from((self.clock)() - started).unwrap_or(0);
            stopped = if status == 124 || status == 137 {
                format!(
                    "occ app:update {}.",
                    stopped_reason(Duration::from_secs(UPDATE_SECONDS), &update)
                        .unwrap_or_else(|| format!(
                            "did not finish within {UPDATE_SECONDS}s and was stopped after {elapsed}s"
                        ))
                )
            } else {
                format!("occ app:update failed with exit status {status}.")
            };
        }
        // Whatever occ did, leave Nextcloud usable first (AIO's entrypoint
        // does the same).
        if let Err(reason) = self.finish_upgrade() {
            self.notify(
                Level::Alert(Why::ServiceDown),
                "AXIOM Nextcloud app update failed",
                &format!("{reason} The apps may be half updated; check 'axiom aio status' and the Nextcloud log."),
            );
            return Err(Error::failure(reason));
        }

        // What is no longer listed was updated. occ ends with status 1 as
        // soon as one app fails, so the list afterwards says what happened.
        let after = match self.list_pending() {
            Ok(list) => list,
            Err(reason) => {
                let lead = if stopped.is_empty() {
                    String::new()
                } else {
                    format!("{stopped} ")
                };
                self.notify(
                    Level::Alert(Why::ActionNeeded("axiom apps")),
                    "AXIOM Nextcloud app update not confirmed",
                    &format!("{lead}The result could not be verified: {reason}"),
                );
                return Err(Error::failure(format!(
                    "The Nextcloud app update could not be verified: {reason}"
                )));
            }
        };
        let (remaining, updated): (Vec<Pending>, Vec<Pending>) = before
            .into_iter()
            .partition(|(name, _)| after.iter().any(|(other, _)| other == name));
        for (name, version) in &updated {
            self.env
                .facts
                .add(logger, "app_update", &format!("{name}|{version}"));
        }
        let remaining_text = if remaining.is_empty() {
            String::new()
        } else {
            names(&remaining)
        };
        let mut updated_text = String::new();
        if !updated.is_empty() {
            updated_text = names(&updated);
            self.notify(
                Level::Info,
                "AXIOM Nextcloud apps updated",
                &format!("{} app(s): {updated_text}", updated.len()),
            );
            logger.info(&format!("Nextcloud apps updated: {updated_text}."));
        }
        if status != 0 {
            let mut text = stopped.clone();
            if !remaining_text.is_empty() {
                let _ = write!(text, " Still pending: {remaining_text}.");
            }
            if !updated_text.is_empty() {
                let _ = write!(text, " Updated: {updated_text}.");
            }
            text.push_str(" Nextcloud is not in maintenance mode and needs no upgrade.");
            self.notify(
                Level::Alert(Why::ActionNeeded("axiom apps")),
                "AXIOM Nextcloud app update failed",
                &text,
            );
            return Err(Error::failure(stopped));
        }
        if remaining.is_empty() {
            crate::streak::clear(self.env.paths, "apps-partly");
        } else {
            // V-235: the next weekly run tries them again.
            let (level, text) = crate::streak::level(
                self.env.paths,
                "apps-partly",
                self.env.now,
                &format!(
                    "{} app update(s) did not install: {remaining_text}. The others were updated.",
                    remaining.len()
                ),
                Why::ActionNeeded("axiom apps"),
            );
            self.notify(level, "AXIOM Nextcloud apps partly updated", &text);
        }
        let waited = self.wait_idle();
        if !waited.ready {
            self.notify(
                Level::Alert(Why::ServiceDown),
                "AXIOM Nextcloud apps updated, AIO not idle",
                &format!(
                    "AIO is not healthy and idle after the app update (state: {}; {}).",
                    waited.last.state, waited.last.reason
                ),
            );
            return Err(Error::failure(format!(
                "AIO is not healthy and idle after the app update (state: {}).",
                waited.last.state
            )));
        }
        if remaining.is_empty() {
            self.record_success();
        }
        Ok(())
    }
}

/// Whether the weekly update is due (V-213): the most recent day of the
/// weekday (today or earlier) has not yet been followed by a success.
#[must_use]
pub fn is_due(today: jiff::civil::Date, weekday: u8, last: Option<jiff::civil::Date>) -> bool {
    let today_number = i64::from(today.weekday().to_monday_one_offset());
    let back = (today_number - i64::from(weekday)).rem_euclid(7);
    let due_day = today
        .checked_sub(jiff::Span::new().days(back))
        .unwrap_or(today);
    last.is_none_or(|last| last < due_day)
}

#[cfg(test)]
mod tests;
