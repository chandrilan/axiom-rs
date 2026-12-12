//! Software RAID: `/proc/mdstat`. A member missing (underscore in the status
//! string) or an inactive array is critical; a running sync is a notice.

use super::{Run, Severity};
use regex::Regex;
use std::sync::LazyLock;

static ARRAY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(md[0-9]+) : ").expect("valid pattern"));
static INACTIVE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(md[0-9]+) : inactive").expect("valid pattern"));
static MEMBERS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[[0-9]+/[0-9]+\] \[([U_]+)\]").expect("valid pattern"));
static SYNC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(resync|recovery) *= *([0-9.]+)%").expect("valid pattern"));

pub(super) fn run(run: &mut Run) {
    // A missing file means no RAID support: nothing to judge. Any other
    // failure to read it is a finding of its own, never silence.
    let mdstat = match std::fs::read_to_string(run.env.paths.mdstat()) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            run.domain_ran("raid");
            run.report(
                "raid:mdstat",
                Severity::Warning,
                &format!("/proc/mdstat cannot be read ({error}); the RAID state is unknown."),
            );
            return;
        }
    };
    // Empty: nothing is judged and nothing is closed.
    if mdstat.trim_end_matches('\n').is_empty() {
        return;
    }
    run.domain_ran("raid");
    let mut array = String::new();
    for line in mdstat.lines() {
        if let Some(found) = ARRAY.captures(line) {
            found[1].clone_into(&mut array);
        }
        if INACTIVE.is_match(line) {
            run.report(
                &format!("raid:{array}"),
                Severity::Critical,
                &format!("The RAID {array} is inactive (it is not running)."),
            );
        }
        if !array.is_empty()
            && let Some(found) = MEMBERS.captures(line)
            && found[1].contains('_')
        {
            run.report(
                &format!("raid:{array}"),
                Severity::Critical,
                &format!(
                    "The RAID {array} is degraded ({}); a member is missing.",
                    &found[1]
                ),
            );
        }
        if !array.is_empty()
            && let Some(found) = SYNC.captures(line)
        {
            // V-007: "recovering", not the Bash typo "recoverying".
            let action = match &found[1] {
                "recovery" => "recovering".to_owned(),
                other => format!("{other}ing"),
            };
            run.report(
                &format!("raid:{array}-sync"),
                Severity::Notice,
                &format!("The RAID {array} is {action} ({} %).", &found[2]),
            );
        }
    }
}
