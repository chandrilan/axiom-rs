//! V-265: `remote update --prune` takes over force pushes and deletions, so a
//! rewritten history would silently replace the mirrored one. Before an update
//! the branch and tag tips are written down; afterwards a tip that no branch,
//! tag or pull request holds any more stays as `refs/axiom/previous/...`.

use crate::exec::{Command, Runner};
use crate::fsutil;
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

/// The record of the tips; it stays if a run is cut off after the update, and
/// the next run judges it.
const RECORD: &str = "axiom-before";
const LIMIT: Duration = Duration::from_mins(10);

fn git(runner: &dyn Runner, repo: &str, args: &[&str]) -> Result<String, String> {
    let mut all = vec!["-C", repo];
    all.extend_from_slice(args);
    let output = runner
        .run(&Command::new("git", &all, LIMIT))
        .map_err(|e| e.message().to_owned())?;
    if output.success() {
        Ok(output.stdout)
    } else {
        Err(format!(
            "git {} exited with status {}",
            args.first().copied().unwrap_or_default(),
            output.status_number()
        ))
    }
}

fn tips(runner: &dyn Runner, repo: &str) -> Result<String, String> {
    let format = "--format=%(objectname) %(refname)";
    git(
        runner,
        repo,
        &["for-each-ref", format, "refs/heads", "refs/tags"],
    )
}

/// Before the update: records the tips and keeps `--prune` off our own refs.
pub(super) fn remember(runner: &dyn Runner, path: &Path) -> Result<(), String> {
    let repo = path.display().to_string();
    let record = path.join(RECORD);
    if !record.is_file() {
        let found = tips(runner, &repo)?;
        fsutil::write_atomic(&record, found.as_bytes(), 0o600).map_err(|e| e.to_string())?;
    }
    git(
        runner,
        &repo,
        &[
            "config",
            "--replace-all",
            "remote.origin.fetch",
            "^refs/axiom/*",
            r"^\^refs/axiom",
        ],
    )?;
    Ok(())
}

/// After the update: keeps what would be lost and returns those ref names.
pub(super) fn keep_lost(
    runner: &dyn Runner,
    path: &Path,
    stamp: &str,
) -> Result<Vec<String>, String> {
    let repo = path.display().to_string();
    let record = path.join(RECORD);
    let Ok(before) = std::fs::read_to_string(&record) else {
        return Ok(Vec::new());
    };
    let after = tips(runner, &repo)?;
    let now: HashMap<&str, &str> = after
        .lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(oid, name)| (name, oid))
        .collect();
    let mut lost = Vec::new();
    for (oid, name) in before.lines().filter_map(|l| l.split_once(' ')) {
        if now.get(name) == Some(&oid) {
            continue;
        }
        // A merged and deleted branch is still held; an error (a tag on a
        // tree) counts as not held.
        let held = git(
            runner,
            &repo,
            &[
                "for-each-ref",
                "--count=1",
                "--contains",
                oid,
                "refs/heads",
                "refs/tags",
                "refs/pull",
            ],
        );
        if held.is_ok_and(|found| !found.trim().is_empty()) {
            continue;
        }
        let short = name.strip_prefix("refs/").unwrap_or(name);
        let kept = format!("refs/axiom/previous/{stamp}/{short}");
        git(runner, &repo, &["update-ref", &kept, oid])?;
        lost.push(short.to_owned());
    }
    std::fs::remove_file(&record).map_err(|e| e.to_string())?;
    Ok(lost)
}
