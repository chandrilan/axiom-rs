//! The nightly message and the offsite copy in one report (V-189).
//!
//! The Pi fetches the copy after the night, at its own pace (it asks every 15
//! minutes). A good night therefore keeps its message back for a while: if the
//! pull is done or running by then, its result becomes a line of the message.
//! A pull that takes longer than [`LONGEST_WAIT`] gets a message of its own,
//! and so does the copy after a night whose message could not wait (a failed
//! night, a restart).
//!
//! Three callers look after the kept message: the monitor (every 10 minutes),
//! the arriving result of the Pi, and the start of the next night, so it is
//! never lost with one of them.

use super::layout::{self, Input, Outcome};
use crate::error::{Error, Result};
use crate::fsutil::write_atomic;
use crate::lock::{Locks, Mode};
use crate::log::Logger;
use crate::notify::{Level, Notify};
use crate::offsite::PullResult;
use crate::paths::Paths;
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

/// Seconds a pull gets to start: the Pi asks every 15 minutes, plus a margin.
const GRACE: i64 = 20 * 60;
/// Seconds after which the message goes out whatever the pull does.
const LONGEST_WAIT: i64 = 3 * 3600;
/// A Pi that fetched nothing for this long is not waited for.
const PI_KNOWN: i64 = 7 * 86_400;
const LOCK: &str = "night-report";
const LOCK_WAIT: Duration = Duration::from_secs(30);

/// A nightly message, ready but for the state of the offsite copy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub subject: String,
    pub facts: String,
    /// Completed with a warning.
    pub warning: bool,
    pub summary: String,
    pub duration_text: String,
    pub stamp: String,
}

/// The state file: the end of the night, and its message while it waits.
/// Without a message only the result of the pull is still to be told.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Pending {
    since: i64,
    message: Option<Kept>,
}

/// What to do with the kept message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Wait,
    Send,
}

/// Whether the message still waits. `last_sign` is the last time the Pi was
/// heard of (a session ended, a result came).
fn decide(now: i64, since: i64, arrived: bool, running: bool, last_sign: i64) -> Step {
    if arrived || now - since >= LONGEST_WAIT || now < since {
        Step::Send
    } else if running || now - last_sign.max(since) < GRACE {
        Step::Wait
    } else {
        Step::Send
    }
}

/// Looks after the message of the night.
pub struct Reporter<'a> {
    pub paths: &'a Paths,
    pub locks: &'a Locks,
    pub notify: &'a dyn Notify,
    pub logger: &'a Logger,
    pub zone: &'a TimeZone,
    pub hostname: &'a str,
    pub now: i64,
}

impl Reporter<'_> {
    fn file(&self) -> PathBuf {
        self.paths.state_dir().join("night-report")
    }

    fn read(&self) -> Option<Pending> {
        serde_json::from_slice(&std::fs::read(self.file()).ok()?).ok()
    }

    fn write(&self, pending: &Pending) -> Result<()> {
        let body = serde_json::to_vec(pending).map_err(|e| Error::failure(e.to_string()))?;
        write_atomic(&self.file(), &body, 0o600)
    }

    fn running(&self) -> bool {
        self.locks.is_held("offsite-session")
    }

    /// What the pull after `since` did, if it told.
    fn result(&self, since: i64) -> Option<PullResult> {
        PullResult::read(self.paths).filter(|r| r.at >= since)
    }

    /// Whether a Pi fetches copies from this server.
    fn pi_known(&self) -> bool {
        crate::offsite::last_served(self.paths).is_some_and(|at| self.now - at <= PI_KNOWN)
    }

    /// The end of a night: `message` waits for the offsite copy, or, without
    /// one, only the result of the pull is still to be told. `false`: nothing
    /// was kept, the caller sends its message itself.
    #[must_use]
    pub fn keep(&self, message: Option<Kept>) -> bool {
        if !self.pi_known() {
            return false;
        }
        let Ok(Some(_lock)) = self.locks.acquire(LOCK, Mode::Exclusive, LOCK_WAIT) else {
            return false;
        };
        let waits = message.is_some();
        let kept = self
            .write(&Pending {
                since: self.now,
                message,
            })
            .is_ok();
        if kept && waits {
            self.logger.info(&format!(
                "The nightly message waits for the offsite copy (at least {} minutes, at most {} hours).",
                GRACE / 60,
                LONGEST_WAIT / 3600
            ));
        }
        kept
    }

    /// Sends the kept message if its time has come, or with `force`
    /// whatever the pull does; tells a result that came after the message.
    pub fn step(&self, force: bool) {
        if !self.file().exists() {
            return;
        }
        // Someone else looks after it right now.
        let Ok(Some(_lock)) = self.locks.acquire(LOCK, Mode::Exclusive, LOCK_WAIT) else {
            return;
        };
        let Some(pending) = self.read() else {
            self.logger
                .warn("The kept nightly message is unreadable and was dropped.");
            let _ = std::fs::remove_file(self.file());
            return;
        };
        let since = pending.since;
        let result = self.result(since);
        let arrived = result.as_ref().is_some_and(PullResult::arrived);
        let Some(message) = pending.message else {
            if let Some(result) = result.filter(PullResult::arrived) {
                self.send_copy(&result);
                let _ = std::fs::remove_file(self.file());
            }
            return;
        };
        let last_sign = result
            .as_ref()
            .map_or(0, |r| r.at)
            .max(crate::offsite::session_ended(self.paths).unwrap_or(0));
        if !force && decide(self.now, since, arrived, self.running(), last_sign) == Step::Wait {
            return;
        }
        self.send_night(&message, since);
        // Sent first, noted then: rather twice than never.
        let told = arrived
            || self
                .write(&Pending {
                    since,
                    message: None,
                })
                .is_err();
        if told {
            let _ = std::fs::remove_file(self.file());
        }
    }

    pub(super) fn send_night(&self, kept: &Kept, since: i64) {
        let facts = match offsite_state(self.paths, self.locks, since, self.now) {
            Some(state) => format!("{}offsite_state\t{state}\n", kept.facts),
            None => kept.facts.clone(),
        };
        let built = layout::compose(&Input {
            facts: &facts,
            outcome: if kept.warning {
                Outcome::Warning
            } else {
                Outcome::Ok
            },
            summary: &kept.summary,
            duration_text: &kept.duration_text,
            failed_steps: 0,
            note: None,
            hostname: self.hostname,
            stamp: &kept.stamp,
        });
        let (text, html) = match built {
            Ok(message) if !message.text.is_empty() => (message.text, Some(message.html)),
            _ => (kept.summary.clone(), None),
        };
        self.notify
            .notify_direct(Level::Info, &kept.subject, &text, html.as_deref());
    }

    /// The copy came after the nightly message.
    fn send_copy(&self, result: &PullResult) {
        let stamp = crate::timefmt::format_epoch(result.at, self.zone, "%Y-%m-%d %H:%M");
        let message = layout::copy_message(
            &pulled_line(result),
            result.status == "stale",
            self.hostname,
            &stamp,
        );
        self.notify.notify_direct(
            Level::Info,
            "AXIOM offsite copy completed",
            &message.text,
            Some(&message.html),
        );
    }
}

/// `2.70 GB new · 38 min 12 s · 17 snapshots · disk 40% used`, as far as known.
fn pulled_line(result: &PullResult) -> String {
    let mut parts = Vec::new();
    if let Some(bytes) = result.bytes {
        parts.push(format!("{} new", crate::backup::borg_size(bytes)));
    }
    if let Some(seconds) = result.seconds {
        parts.push(crate::timefmt::duration(seconds));
    }
    if let Some(kept) = result.kept {
        parts.push(format!(
            "{kept} snapshot{}",
            if kept == 1 { "" } else { "s" }
        ));
    }
    if let Some(disk) = result.disk {
        parts.push(format!("disk {disk}% used"));
    }
    if parts.is_empty() {
        "done".to_owned()
    } else {
        parts.join(" · ")
    }
}

/// The fact `offsite_state` for the message of the night that ended at
/// `since`: `pulled|LINE` or `stale|LINE` (the copy of this night is there),
/// `running|AGE` (of the last copy), or what [`crate::offsite::night_state`]
/// says.
#[must_use]
pub fn offsite_state(paths: &Paths, locks: &Locks, since: i64, now: i64) -> Option<String> {
    if let Some(result) = PullResult::read(paths).filter(|r| r.at >= since && r.arrived()) {
        let state = if result.status == "stale" {
            "stale"
        } else {
            "pulled"
        };
        return Some(format!("{state}|{}", pulled_line(&result)));
    }
    if locks.is_held("offsite-session")
        && let Some(served) = crate::offsite::last_served(paths)
    {
        return Some(format!("running|{}", (now - served).max(0)));
    }
    crate::offsite::night_state(paths, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    const END: i64 = 1_797_000_000;

    struct Rig {
        bench: Bench,
        locks: Locks,
    }

    fn rig() -> Rig {
        let bench = Bench::new();
        crate::fsutil::create_private_dir(&bench.paths.state_dir()).unwrap();
        let locks = Locks::open(bench.paths.lock_dir()).unwrap();
        let rig = Rig { bench, locks };
        rig.bench.write(
            "var/lib/axiom/last-offsite-pull",
            &format!("format=1\nserved_at={}\n", END - 79_200),
        );
        rig
    }

    impl Rig {
        fn at<R>(&self, now: i64, job: impl FnOnce(&Reporter<'_>) -> R) -> R {
            job(&Reporter {
                paths: &self.bench.paths,
                locks: &self.locks,
                notify: &self.bench.notify,
                logger: &self.bench.logger,
                zone: &TimeZone::UTC,
                hostname: "srv",
                now,
            })
        }

        fn result(&self, at: i64, text: &str) {
            let body: String = text.replace(' ', "\n");
            self.bench.write(
                "var/lib/axiom/last-pi-result",
                &format!("format=1\nat={at}\n{body}\n"),
            );
        }

        fn session(&self, at: i64, status: &str) {
            self.bench.write(
                "var/lib/axiom/last-offsite-session",
                &format!("format=1\nfinished_at={at}\nstatus={status}\nseconds=1\nnote=\n"),
            );
        }

        fn sent(&self) -> Vec<(Level, String, String)> {
            self.bench.notify.sent()
        }
    }

    fn message() -> Kept {
        Kept {
            subject: "AXIOM nightly run completed".to_owned(),
            facts: String::new(),
            warning: false,
            summary: "Nightly run took 5 s. backup: ok, 5 s".to_owned(),
            duration_text: "took 5 s".to_owned(),
            stamp: "2026-12-11 14:40".to_owned(),
        }
    }

    #[test]
    fn the_message_waits_for_a_pull_but_never_for_long() {
        let quiet = |now| decide(now, END, false, false, 0);
        assert_eq!(quiet(END + GRACE - 1), Step::Wait);
        assert_eq!(quiet(END + GRACE), Step::Send);
        assert_eq!(decide(END + 1, END, true, false, 0), Step::Send);
        let running = |now| decide(now, END, false, true, 0);
        assert_eq!(running(END + LONGEST_WAIT - 1), Step::Wait);
        assert_eq!(running(END + LONGEST_WAIT), Step::Send);
        // A pull that broke off is tried again 15 minutes later.
        let broke = END + 3600;
        assert_eq!(decide(broke + 60, END, false, false, broke), Step::Wait);
        assert_eq!(decide(broke + GRACE, END, false, false, broke), Step::Send);
        // A clock that went back keeps nothing for ever.
        assert_eq!(quiet(END - 1), Step::Send);
    }

    #[test]
    fn a_pull_in_time_is_a_line_of_the_nightly_message() {
        let rig = rig();
        assert!(rig.at(END, |r| r.keep(Some(message()))));
        rig.at(END + 600, |r| r.step(false));
        assert!(rig.sent().is_empty());
        rig.result(
            END + 3000,
            "status=ok seconds=2292 bytes=2700000000 kept=17 disk=40",
        );
        rig.at(END + 3000, |r| r.step(false));
        let sent = rig.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, Level::Info);
        assert!(
            sent[0]
                .2
                .contains("Offsite: 2.70 GB new · 38 min 12 s · 17 snapshots · disk 40% used"),
            "{}",
            sent[0].2
        );
        // Told once.
        rig.at(END + 3600, |r| r.step(false));
        assert_eq!(rig.sent().len(), 1);
        assert!(!rig.bench.paths.state_dir().join("night-report").exists());
    }

    #[test]
    fn a_pull_that_takes_too_long_gets_its_own_message() {
        let rig = rig();
        assert!(rig.at(END, |r| r.keep(Some(message()))));
        let other = Locks::open(rig.bench.paths.lock_dir()).unwrap();
        let session = other
            .acquire("offsite-session", Mode::Exclusive, Duration::ZERO)
            .unwrap();
        rig.at(END + 7200, |r| r.step(false));
        assert!(rig.sent().is_empty(), "still running");
        rig.at(END + LONGEST_WAIT, |r| r.step(false));
        let sent = rig.sent();
        assert_eq!(sent.len(), 1);
        assert!(
            sent[0]
                .2
                .contains("Offsite: still running, last copy 25 h ago"),
            "{}",
            sent[0].2
        );
        drop(session);
        rig.at(END + 14_000, |r| r.step(false));
        assert_eq!(rig.sent().len(), 1, "nothing to tell yet");
        rig.result(END + 15_000, "status=ok seconds=14000 kept=1");
        rig.at(END + 15_000, |r| r.step(false));
        rig.at(END + 15_600, |r| r.step(false));
        let sent = rig.sent();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].1, "AXIOM offsite copy completed");
        assert_eq!(
            sent[1].2,
            "3 h 53 min · 1 snapshot\n\nsrv · 2026-12-11 18:50"
        );
    }

    #[test]
    fn a_broken_pull_is_waited_for_again_and_no_failure_of_the_night() {
        let rig = rig();
        assert!(rig.at(END, |r| r.keep(Some(message()))));
        rig.session(END + 1000, "failed");
        rig.result(END + 1000, "status=failed");
        rig.at(END + 1800, |r| r.step(false));
        assert!(rig.sent().is_empty());
        rig.at(END + 1000 + GRACE, |r| r.step(false));
        let sent = rig.sent();
        assert_eq!(sent[0].0, Level::Info);
        assert!(
            sent[0]
                .2
                .contains("Copies: Offsite: the last try broke off, last copy 22 h ago"),
            "{}",
            sent[0].2
        );
    }

    #[test]
    fn a_night_that_did_not_wait_still_gets_the_result_told() {
        let rig = rig();
        assert!(rig.at(END, |r| r.keep(None)));
        rig.at(END + 40_000, |r| r.step(false));
        assert!(rig.sent().is_empty());
        rig.result(END + 41_000, "status=stale seconds=60");
        rig.at(END + 41_000, |r| r.step(false));
        let sent = rig.sent();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].2.contains("older than allowed"), "{}", sent[0].2);
    }

    #[test]
    fn without_a_pi_nothing_waits_and_the_next_night_forces_the_message_out() {
        let rig = rig();
        assert!(!rig.at(END + PI_KNOWN, |r| r.keep(Some(message()))));
        assert!(rig.at(END, |r| r.keep(Some(message()))));
        rig.at(END + 60, |r| r.step(true));
        assert_eq!(rig.sent().len(), 1);
    }

    #[test]
    fn an_unreadable_file_is_dropped() {
        let rig = rig();
        rig.bench.write("var/lib/axiom/night-report", "{");
        rig.at(END, |r| r.step(false));
        assert!(rig.sent().is_empty());
        assert!(!rig.bench.paths.state_dir().join("night-report").exists());
    }
}
