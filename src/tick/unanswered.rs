//! Starts no job has answered (V-548). The tick notes a start in the run
//! directory, the started program takes the note away. A note that stays
//! means the job never ran, whatever `setsid` or `systemd-run` reported.

use crate::paths::Paths;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

/// The variable that names the job a program was started for.
pub const JOB_VAR: &str = "AXIOM_TICK_JOB";

fn file(paths: &Paths, job: &str) -> Option<PathBuf> {
    crate::scripts::valid_name(job).then(|| paths.run_dir().join(format!("unanswered-{job}")))
}

/// Notes a start, unless an older one still waits: the oldest tells how
/// long nothing has run. `true`: the note was made now.
pub(super) fn expect(paths: &Paths, job: &str, now: i64) -> bool {
    let Some(file) = file(paths, job) else {
        return false;
    };
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(file)
        .and_then(|mut note| writeln!(note, "{now}"))
        .is_ok()
}

/// The job runs (or was never started): the note goes.
pub fn answered(paths: &Paths, job: &str) {
    if let Some(file) = file(paths, job) {
        let _ = fs::remove_file(file);
    }
}

/// Since when a start of the job waits for its answer.
#[must_use]
pub fn since(paths: &Paths, job: &str) -> Option<i64> {
    crate::kv::digits(crate::kv::read(&file(paths, job)?)?.lines().next()?)
}
