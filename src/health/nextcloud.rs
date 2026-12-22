//! V-264: files in the Nextcloud data directory that do not belong to
//! `www-data`. Whatever ran there as root shows much later and without a
//! cause ("Failed to remove item from trashbin", 2026-12-22). Reads only.

use super::{Run, Severity};
use crate::exec::Command;
use std::time::Duration;

const KEY: &str = "nextcloud:owner";
const CONTAINER: &str = "nextcloud-aio-nextcloud";
const DATA: &str = "/mnt/ncdata";
/// Weekly while all is well; every run while the finding is open.
const EVERY: i64 = 7 * 86_400 - 3600;
const SHOWN: usize = 3;

pub(super) fn run(run: &mut Run) {
    let marker = run.env.paths.state_dir().join("health-nextcloud-checked");
    let fresh = std::fs::read_to_string(&marker)
        .ok()
        .and_then(|t| t.trim().parse::<i64>().ok())
        .is_some_and(|at| (0..EVERY).contains(&(run.env.now - at)));
    if fresh && run.store.get(KEY).is_none() {
        return;
    }
    let lost = format!("{DATA}/lost+found");
    // `-prune` prints the topmost foreign entry only, so the list stays short.
    let args = [
        "exec", "-u", "root", CONTAINER, "find", DATA, "-path", &lost, "-prune", "-o", "!",
        "-user", "www-data", "-prune", "-print",
    ];
    let command = Command::new("docker", &args, Duration::from_mins(10));
    // No Docker, no AIO or a stopped container: not checkable, try again.
    let Ok(output) = run.env.runner.run(&command) else {
        return;
    };
    let found: Vec<&str> = output.stdout.lines().filter(|l| !l.is_empty()).collect();
    if !output.success() && found.is_empty() {
        return;
    }
    run.domain_ran("nextcloud");
    let _ = crate::fsutil::write_atomic(&marker, format!("{}\n", run.env.now).as_bytes(), 0o600);
    if found.is_empty() {
        return;
    }
    let mut shown = found[..found.len().min(SHOWN)].join(", ");
    if found.len() > SHOWN {
        shown.push_str(", ...");
    }
    // The command comes first: a long path list may be cut off.
    run.report(
        KEY,
        Severity::Warning,
        &format!(
            "{} entries in Nextcloud do not belong to www-data. Fix: sudo docker exec {CONTAINER} find {DATA} ! -user www-data -exec chown -h www-data:www-data {{}} +  Found: {shown}",
            found.len()
        ),
    );
}
