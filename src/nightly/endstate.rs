//! The end state of the night (V-203): one place asks fixed questions about
//! what is left behind, whatever the messages of the single steps said.
//!
//! A step that fails tells so; a step that ends well and leaves a marker, a
//! restoration record or no confirmed backup behind tells nothing. The
//! questions here read the state, not the messages:
//!
//! 1. Is a run marker (not a `done` one) or a record of stopped services left?
//! 2. Did the backup step end well, but no backup of this night is confirmed?
//! 3. Did the AIO backup step end well, but the AIO backup is older than a day?
//!
//! Postponed steps are counted and alerted by V-204; whether AIO and the
//! services run is the business of the monitor, which asks the daemon.
//!
//! The special rules this replaces: the note "an unfinished run marker is
//! left over" that only the failed-night message carried, and the habit of
//! treating "all steps exited with 0" as "the night is fine".

use super::StepResult;
use crate::paths::Paths;
use crate::recovery::boot::state_value;
use crate::state::{RunState, RunStatus};

/// How old the AIO backup may be when its step ended well (AIO makes its own
/// daily backup, so a step that found the day's backup does not write one).
const AIO_MAX_AGE: i64 = 26 * 3600;

/// One "no" to a question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub text: String,
}

fn timestamp(file: &std::path::Path) -> Option<i64> {
    let text = state_value(file, "timestamp")?;
    (text.len() <= 12 && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

fn step<'a>(results: &'a [StepResult], name: &str) -> Option<&'a StepResult> {
    results.iter().find(|r| r.name == name)
}

/// The answers "no" to the questions above. `started` is when the night
/// began; `reboot_pending` is set when the night ends with a planned reboot
/// (then stopped services are expected and not asked about).
#[must_use]
pub fn findings(
    paths: &Paths,
    now: i64,
    started: i64,
    results: &[StepResult],
    reboot_pending: bool,
) -> Vec<Finding> {
    let mut found = Vec::new();
    let mut add = |text: String| found.push(Finding { text });

    match RunState::new(paths.run_marker()).read() {
        Ok(None) => {}
        Ok(Some(marker)) if marker.status == RunStatus::Done => {}
        Ok(Some(marker)) => add(format!(
            "An unfinished run marker is left over (status {}, phase {}); as root, run 'axiom boot recover' ('axiom status' shows it) before the next nightly run.",
            marker.describe(),
            marker.phase
        )),
        Err(_) => add(
            "An unfinished run marker is left over (it cannot be read); as root, run 'axiom boot recover' ('axiom status' shows it) before the next nightly run."
                .to_owned(),
        ),
    }
    if !reboot_pending && std::fs::symlink_metadata(paths.backup_services_file()).is_ok() {
        add("A record of services stopped for the backup is left; they may still be down ('axiom status', 'axiom boot recover').".to_owned());
    }
    let ended_well =
        |name: &str| step(results, name).is_some_and(|r| r.status == 0 && r.postponed == 0);
    if ended_well("backup") && timestamp(&paths.backup_success_file()).is_none_or(|t| t < started) {
        add("The backup step ended well, but no backup of this night is confirmed.".to_owned());
    }
    if ended_well("aio-backup")
        && timestamp(&paths.aio_success_file()).is_none_or(|t| now - t > AIO_MAX_AGE)
    {
        add("The AIO backup step ended well, but the last confirmed AIO backup is older than a day.".to_owned());
    }
    found
}

#[cfg(test)]
mod tests;
