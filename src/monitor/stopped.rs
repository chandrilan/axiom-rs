//! Stacks the operator stopped on purpose with `axiom stop NAME` (V-325):
//! the monitor does not report them as down. A start, a restart or a start of
//! all services takes them back.

use crate::error::Result;
use crate::paths::Paths;
use std::collections::BTreeSet;

const FILE: &str = "stacks-stopped";

#[must_use]
pub fn list(paths: &Paths) -> BTreeSet<String> {
    std::fs::read_to_string(paths.state_dir().join(FILE))
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Notes `name` as stopped or not; without a name none is stopped any more.
///
/// # Errors
/// The note cannot be written.
pub fn set(paths: &Paths, name: Option<&str>, stopped: bool) -> Result<()> {
    let mut all = list(paths);
    let changed = match name {
        Some(name) if stopped => all.insert(name.to_owned()),
        Some(name) => all.remove(name),
        None => {
            let had = !all.is_empty();
            all.clear();
            had
        }
    };
    if !changed {
        return Ok(());
    }
    let text = all.into_iter().collect::<Vec<_>>().join("\n") + "\n";
    crate::fsutil::write_atomic(&paths.state_dir().join(FILE), text.as_bytes(), 0o600)
        .map_err(|e| crate::error::Error::failure(format!("Cannot note the stopped stack: {e}.")))
}
