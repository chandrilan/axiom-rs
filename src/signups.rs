//! The sign-up page: `axiom signups notify`
//! reports the notices the sign-up stack drops into a queue directory, and
//! `axiom signups rebuild` rebuilds that stack once a week.
//!
//! The queue files come from a service that faces the internet through
//! another service: every field is untrusted text. It is read as JSON only,
//! stripped of control and invisible characters, cut to a safe length and
//! never executed.

use crate::defer;
use crate::error::Result;
use crate::exec::{Command, LogOptions, run_logged};
use crate::job::Env;
use crate::lock::{Locks, Mode};
use crate::notify::Level;
use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

/// Notices reported per run; more wait for the next minute.
const MAX_FILES: usize = 20;
/// A larger file is not a notice.
const MAX_BYTES: u64 = 16384;
const BUILD_LIMIT: Duration = Duration::from_mins(30);

/// What a notice reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An account was created (`angelegt`).
    Created,
    /// A sign-up was refused (`abgelehnt`).
    Refused,
    /// A general note of the page (`hinweis`).
    Note,
}

/// One cleaned notice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub kind: Kind,
    pub name: String,
    pub mail: String,
    pub code_label: String,
    pub code_id: String,
    pub uses_left: String,
    pub time: String,
    pub reason: String,
}

/// Unicode format characters (category Cf).
fn is_format(c: char) -> bool {
    matches!(c,
        '\u{00AD}' | '\u{0600}'..='\u{0605}' | '\u{061C}' | '\u{06DD}' | '\u{070F}'
        | '\u{0890}'..='\u{0891}' | '\u{08E2}' | '\u{180E}' | '\u{200B}'..='\u{200F}'
        | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206F}'
        | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{110BD}' | '\u{110CD}'
        | '\u{13430}'..='\u{1343F}' | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D173}'..='\u{1D17A}'
        | '\u{E0001}' | '\u{E0020}'..='\u{E007F}')
}

/// Control (Cc), format (Cf) and line or paragraph separator (Zl, Zp)
/// characters become spaces; then the text is cut to `limit` characters.
#[must_use]
pub fn clean(text: &str, limit: usize) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() || is_format(c) || matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .take(limit)
        .collect()
}

fn text_field(value: &serde_json::Value, key: &str, limit: usize) -> String {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .map(|s| clean(s, limit))
        .unwrap_or_default()
}

/// The remaining uses: only a number counts, rounded down.
fn uses_field(value: &serde_json::Value) -> String {
    let Some(number) = value.get("uses_left").and_then(serde_json::Value::as_f64) else {
        return String::new();
    };
    if !number.is_finite() {
        return String::new();
    }
    format!("{:.0}", number.floor())
}

/// Reads one queue file. `None`: the file is not a notice (empty or too
/// large, not a JSON object, or an unknown kind).
#[must_use]
pub fn parse(bytes: &[u8]) -> Option<Notice> {
    let size = u64::try_from(bytes.len()).ok()?;
    if size == 0 || size > MAX_BYTES {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let kind = match value.as_object()?.get("kind")?.as_str()? {
        "angelegt" => Kind::Created,
        "abgelehnt" => Kind::Refused,
        "hinweis" => Kind::Note,
        _ => return None,
    };
    Some(Notice {
        kind,
        name: text_field(&value, "name", 40),
        mail: text_field(&value, "mail", 80),
        code_label: text_field(&value, "code_label", 60),
        code_id: text_field(&value, "code_id", 16),
        uses_left: uses_field(&value),
        time: text_field(&value, "time", 40),
        reason: text_field(&value, "reason", 200),
    })
}

/// A queue file name written by the stack: 32 hex digits and `.json`.
fn valid_name(name: &str) -> bool {
    name.strip_suffix(".json").is_some_and(|stem| {
        stem.len() == 32 && stem.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

fn report(env: &Env<'_>, notice: &Notice) {
    match notice.kind {
        Kind::Created => {
            let body = format!(
                "User name: {}\nE-mail: {}\nInvitation code: {} ({}), {} uses left\nTime: {}",
                notice.name,
                notice.mail,
                notice.code_label,
                notice.code_id,
                notice.uses_left,
                notice.time
            );
            env.notify.notify_both(
                &format!("New account on the sign-up page: {}", notice.name),
                &body,
            );
        }
        Kind::Refused => {
            let mut body = format!("Reason: {}", notice.reason);
            if !notice.name.is_empty() || !notice.mail.is_empty() {
                let _ = write!(
                    body,
                    "\nUser name: {}\nE-mail: {}",
                    notice.name, notice.mail
                );
            }
            if !notice.code_id.is_empty() {
                let _ = write!(
                    body,
                    "\nInvitation code: {} ({})",
                    notice.code_label, notice.code_id
                );
            }
            env.notify
                .notify(Level::Info, "Sign-up refused", &body, None);
        }
        Kind::Note => {
            env.notify
                .notify(Level::Info, "Sign-up page notice", &notice.reason, None);
        }
    }
}

/// The queue files to look at: regular files named `*.json` directly in the
/// directory (no links, no folders) with a valid name, sorted, at most
/// [`MAX_FILES`]; foreign files never use up the slots.
fn candidates(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(std::result::Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| valid_name(n))
        .collect();
    names.sort();
    names.truncate(MAX_FILES);
    names
}

fn read_limited(path: &Path) -> Option<Vec<u8>> {
    let file = fs::File::open(path).ok()?;
    let mut data = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut data).ok()?;
    Some(data)
}

/// `axiom signups notify`: reports every queued notice and removes the file.
/// Nothing happens without a configured directory.
///
/// # Errors
/// The lock file cannot be used.
pub fn notify(env: &Env<'_>, locks: &Locks, directory: Option<&str>) -> Result<()> {
    let logger = env.logger;
    let Some(directory) = directory.filter(|d| !d.is_empty()) else {
        logger.debug("SIGNUPS_NOTIFY_DIR is not set; no sign-up notices to report.");
        return Ok(());
    };
    let dir = Path::new(directory);
    if !fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_dir()) {
        logger.warn(&format!(
            "SIGNUPS_NOTIFY_DIR {directory} is not a directory."
        ));
        return Ok(());
    }
    let Some(_lock) = locks.acquire("signups", Mode::Exclusive, Duration::ZERO)? else {
        logger.debug("Another sign-up report is running.");
        return Ok(());
    };
    let mut count = 0;
    for name in candidates(dir) {
        if !valid_name(&name) {
            continue;
        }
        let path = dir.join(&name);
        match read_limited(&path).as_deref().and_then(parse) {
            Some(notice) => {
                report(env, &notice);
                count += 1;
            }
            None => logger.warn(&format!(
                "Sign-up queue file {name} is not a valid notice; it is removed."
            )),
        }
        if fs::remove_file(&path).is_err() {
            logger.warn(&format!("Cannot remove {name} from the sign-up queue."));
        }
    }
    if count > 0 {
        logger.info(&format!("Reported {count} sign-up notice(s)."));
    }
    Ok(())
}

/// How the tick started a rebuild.
#[derive(Clone, Debug, Default)]
pub struct Tick {
    /// `AXIOM_TICK_JOB`.
    pub job: Option<String>,
    /// `AXIOM_TICK_NEW_SLOT` is 1.
    pub new_slot: bool,
}

/// `axiom signups rebuild`: builds the stack from scratch (fresh base
/// images, newest toolchain, tests and `govulncheck` as gates) and starts
/// it. A failing gate means no new image and an alert; the running
/// containers stay. It never runs next to a maintenance run: a run that
/// has to wait asks the tick to start it again.
///
/// `Ok(false)`: the rebuild failed.
///
/// # Errors
/// The lock file cannot be used.
pub fn rebuild(
    env: &Env<'_>,
    locks: &Locks,
    compose_file: Option<&str>,
    tick: &Tick,
    clock: &dyn Fn() -> i64,
) -> Result<bool> {
    const JOB: &str = "signups-rebuild";
    let logger = env.logger;
    let Some(compose) = compose_file.filter(|f| !f.is_empty()) else {
        logger.debug("SIGNUPS_COMPOSE_FILE is not set; nothing to rebuild.");
        return Ok(true);
    };
    if !fs::symlink_metadata(compose).is_ok_and(|m| m.file_type().is_file()) {
        logger.warn(&format!(
            "SIGNUPS_COMPOSE_FILE {compose} is not a regular file."
        ));
        return Ok(true);
    }
    let Some(_lock) = locks.acquire("signups", Mode::Exclusive, Duration::ZERO)? else {
        logger.debug("A sign-up job is running; the rebuild will not start.");
        return Ok(true);
    };
    // The maintenance lock is held for the whole build (V-065): a nightly run
    // that starts meanwhile skips instead of running a second compose job.
    let mut maintenance = None;
    let mut wait = defer::maintenance_wait_reason(env.paths, locks);
    if wait.is_none() {
        maintenance = locks.maintenance()?;
        if maintenance.is_none() {
            wait = Some("a maintenance run is active".to_owned());
        }
    }
    if let Some(reason) = wait {
        if defer::mark(env.paths, JOB, tick.job.as_deref(), tick.new_slot, clock()) {
            logger.info(&format!(
                "The sign-up rebuild is deferred: {reason}. The tick tries again every minute."
            ));
        } else {
            logger.debug(&format!("The sign-up rebuild is still deferred: {reason}."));
        }
        return Ok(true);
    }
    let _maintenance = maintenance;
    defer::clear(env.paths, JOB);
    logger.info("Rebuilding the sign-up stack.");
    let mut status = 0;
    let mut last = crate::exec::Output::exited(0, "", "");
    for args in [
        &["compose", "-f", compose, "build", "--pull", "--no-cache"][..],
        &["compose", "-f", compose, "up", "-d", "--remove-orphans"],
    ] {
        let output = run_logged(
            env.runner,
            logger,
            &Command::new("docker", args, BUILD_LIMIT),
            LogOptions::default(),
        )
        .unwrap_or_else(|error| crate::exec::Output::exited(127, "", error.message()));
        if !output.success() {
            status = output.status_number();
            last = output;
            break;
        }
    }
    if status != 0 {
        let reason = format!(
            "docker compose build or up for the sign-up stack failed (exit status {status})"
        );
        let mut evidence = crate::record::Evidence::begin(&reason, logger.run_id().as_str());
        evidence.add_text(
            "docker compose output",
            &crate::exec::tail_lines(&last.combined(), 200),
        );
        let raised = env
            .recorder()
            .raise("signups", &reason, Some(evidence), None);
        env.notify.notify(
            Level::Alert,
            "AXIOM sign-up rebuild failed",
            &format!(
                "{reason}. The running containers were not replaced if the build failed; check the log.{}",
                raised.note()
            ),
            None,
        );
        logger.error(&format!(
            "The sign-up rebuild failed (exit status {status})."
        ));
        return Ok(false);
    }
    logger.info("The sign-up stack was rebuilt and restarted.");
    Ok(true)
}

#[cfg(test)]
mod tests;
