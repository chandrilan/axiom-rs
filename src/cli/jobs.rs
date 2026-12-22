//! Which failed commands the safety net of `run` alerts for (V-116, V-208):
//! one table instead of a second copy of the command words in a match.

/// Commands of one word that are jobs.
const BARE_JOBS: &[&str] = &["nightly"];

/// Commands that are jobs: the first word and the second words that make it
/// one (empty: every second word does).
const JOBS: &[(&str, &[&str])] = &[
    ("backup", &[]),
    ("disk-check", &["--boot"]),
    ("dyndns", &[]),
    ("health", &[]),
    ("previews", &[]),
    ("github-mirror", &[]),
    ("borg", &[]),
    ("timeshift", &[]),
    ("storage", &[]),
    ("signups", &[]),
    ("apt", &["run"]),
    ("aio", &["backup"]),
    ("reboot", &["run"]),
    ("monitor", &["run"]),
    ("tools", &["check"]),
    ("boot", &["recover"]),
    ("apps", &["update"]),
    ("updates", &["run", "pull"]),
];

/// Read-only or setup forms of a job that stay silent when they fail.
const QUIET: &[&[&str]] = &[
    &["dyndns", "status"],
    &["previews", "status"],
    &["github-mirror", "status"],
    &["borg", "status"],
    &["timeshift", "status"],
    &["timeshift", "setup"],
];

/// The first words of the table, for the check against the help.
#[cfg(test)]
pub(super) fn job_names() -> impl Iterator<Item = &'static str> {
    BARE_JOBS
        .iter()
        .copied()
        .chain(JOBS.iter().map(|(name, _)| *name))
}

/// Whether a failed command needs the alert of the safety net: it is a job
/// (not a question or a rehearsal), it ran unattended (a person at a
/// terminal sees the error, a nightly step is reported by the night) and
/// nobody sent an alert in the meantime.
pub(super) fn needs_alert(words: &[&str], unattended: bool, before: u32, now: u32) -> bool {
    if !unattended || now != before || words.contains(&"--dry-run") {
        return false;
    }
    let job = match words {
        [only] => BARE_JOBS.contains(only),
        [first, rest @ ..] => JOBS.iter().any(|(name, subs)| {
            name == first
                && (subs.is_empty() || rest.first().is_some_and(|word| subs.contains(word)))
        }),
        [] => false,
    };
    job && !QUIET.contains(&words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_job_of_the_table_is_a_command_of_the_help() {
        for name in job_names() {
            assert!(
                crate::cli::help::find(name).is_some(),
                "'{name}' is in the alert table but not in the help"
            );
        }
        for words in QUIET {
            assert!(
                words.iter().all(|w| !w.is_empty()) && words.len() == 2,
                "{words:?}"
            );
        }
    }
}
