//! `axiom monitor expect-load DURATION [--reason TEXT]` (V-107): the operator
//! marks a phase of high load that is wanted (a photo import for weeks). It
//! ends by itself. During it `res:load` alarms only above twice the usual
//! limit; every other check stays as it is, and `monitor hold` is not
//! involved.

use super::state::{read_epoch, read_value, state_file};
use crate::error::{Error, Result};
use crate::fsutil;
use crate::paths::Paths;
use crate::timefmt::format_epoch;
use jiff::tz::TimeZone;
use std::fmt::Write as _;

/// The longest phase.
const MAX_DAYS: i64 = 90;
const FILE: &str = "expected-load";

/// A marked phase of expected load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expected {
    pub until: i64,
    pub since: i64,
    pub reason: String,
}

/// The phase that holds now, if any.
#[must_use]
pub fn active(paths: &Paths, now: i64) -> Option<Expected> {
    let file = state_file(paths, FILE);
    let until = read_epoch(&file, "until").filter(|until| *until > now)?;
    Some(Expected {
        until,
        since: read_epoch(&file, "since").unwrap_or(now),
        reason: read_value(&file, "reason").unwrap_or_default(),
    })
}

/// `30m`, `12h`, `14d`, `3w` as seconds.
fn seconds(text: &str) -> Option<i64> {
    let lower = text.to_lowercase();
    let (digits, unit) = crate::plain::split_last(&lower);
    if digits.is_empty() || digits.len() > 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let unit = match unit {
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        "w" => 7 * 86_400,
        _ => return None,
    };
    digits
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .map(|n| n * unit)
}

/// Starts or prolongs the phase.
///
/// # Errors
/// A usage error for a bad duration, a failure if the file cannot be written.
pub fn set(
    paths: &Paths,
    zone: &TimeZone,
    now: i64,
    duration: &str,
    reason: &str,
) -> Result<String> {
    let seconds = seconds(duration)
        .filter(|s| *s <= MAX_DAYS * 86_400)
        .ok_or_else(|| {
            Error::usage(format!(
                "Usage: axiom monitor expect-load DURATION [--reason TEXT] | off; DURATION like 12h, 14d, 3w (at most {MAX_DAYS}d)."
            ))
        })?;
    let reason: String = reason
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(120)
        .collect();
    let since = active(paths, now).map_or(now, |e| e.since);
    let until = now + seconds;
    fsutil::create_private_dir(&paths.state_dir())?;
    fsutil::write_atomic(
        &state_file(paths, FILE),
        format!("until={until}\nsince={since}\nreason={}\n", reason.trim()).as_bytes(),
        0o600,
    )
    .map_err(|_| Error::failure("Cannot write the file of the expected load."))?;
    Ok(format!(
        "Load up to twice the usual limit is expected until {}; everything else is watched as before.",
        format_epoch(until, zone, "%F %T")
    ))
}

/// Ends the phase.
///
/// # Errors
/// A failure if the file exists but cannot be removed.
pub fn clear(paths: &Paths) -> Result<String> {
    match std::fs::remove_file(state_file(paths, FILE)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {
            return Err(Error::failure(
                "Cannot remove the file of the expected load.",
            ));
        }
    }
    Ok("The expected load phase has ended.".to_owned())
}

/// The line of `monitor status`.
#[must_use]
pub fn status_line(paths: &Paths, zone: &TimeZone, now: i64) -> String {
    match active(paths, now) {
        Some(e) => {
            let mut text = format!(
                "expected-load: until {} (since {})",
                format_epoch(e.until, zone, "%F %T"),
                format_epoch(e.since, zone, "%F %T")
            );
            if !e.reason.is_empty() {
                let _ = write!(text, " ({})", e.reason);
            }
            text.push('\n');
            text
        }
        None => "expected-load: none\n".to_owned(),
    }
}
