//! `axiom tools check` and `axiom versions tools`: the quarterly review of the
//! external core tools and the check of the SMART daemon.
//!
//! AXIOM only records and reports; it never upgrades anything.

use crate::error::{Error, Result};
use crate::exec::{Command, LogOptions, run_logged};
use crate::fsutil::write_atomic;
use crate::job::Env;
use crate::notify::{Level, Why};
use crate::timefmt::format_epoch;
use jiff::tz::TimeZone;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

/// The tools, in the order of the report.
pub const NAMES: [&str; 10] = [
    "borg",
    "docker",
    "docker-compose",
    "needrestart",
    "cscli",
    "rsync",
    "rrsync",
    "btrfs",
    "smartctl",
    "smartd",
];
/// Without these AXIOM cannot do its job.
pub const REQUIRED: [&str; 5] = ["borg", "docker", "docker-compose", "needrestart", "rsync"];
const CHANGES_KEEP: usize = 200;
const VERSION_LIMIT: Duration = Duration::from_secs(20);

/// What a check needs from the outside world.
pub struct Tools<'a> {
    pub env: &'a Env<'a>,
    /// Whether a program is on the `PATH`.
    pub has_tool: &'a dyn Fn(&str) -> bool,
}

fn version_command(name: &str) -> Option<(&'static str, &'static [&'static str])> {
    Some(match name {
        "borg" => ("borg", &["--version"]),
        "docker" => ("docker", &["--version"]),
        "docker-compose" => ("docker", &["compose", "version"]),
        "needrestart" => ("needrestart", &["--version"]),
        "cscli" => ("cscli", &["version"]),
        "rsync" => ("rsync", &["--version"]),
        "btrfs" => ("btrfs", &["--version"]),
        "smartctl" => ("smartctl", &["--version"]),
        "smartd" => ("smartd", &["--version"]),
        _ => return None,
    })
}

/// The first non-blank line, unprintable characters as blanks, at most 120
/// characters, trimmed on the right.
#[must_use]
pub fn first_line(text: &str) -> Option<String> {
    let line = text.lines().find(|l| !l.trim().is_empty())?;
    let printable: String = line
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(120)
        .collect();
    Some(printable.trim_end().to_owned())
}

/// A value is unusable if the tool is missing or its version unreadable.
#[must_use]
pub fn unusable(value: &str) -> bool {
    value == "missing" || value.starts_with("unreadable")
}

/// What differs between two snapshots, one line per tool.
#[must_use]
pub fn changes(
    names: &[&str],
    previous: &BTreeMap<String, String>,
    current: &BTreeMap<String, String>,
) -> String {
    let mut text = String::new();
    for name in names {
        let now = current.get(*name).map_or("", String::as_str);
        let before = previous.get(*name).map_or("", String::as_str);
        if now == before {
            continue;
        }
        if now == "missing" {
            let _ = writeln!(text, "{name} disappeared (was: {before})");
        } else if before == "missing" || before.is_empty() {
            let _ = writeln!(text, "{name} appeared: {now}");
        } else {
            let _ = writeln!(text, "{name} changed: {before} -> {now}");
        }
    }
    text
}

impl Tools<'_> {
    fn version(&self, name: &str) -> String {
        let env = self.env;
        if name == "rrsync" {
            if !(self.has_tool)("rrsync") {
                return "missing".to_owned();
            }
            if (self.has_tool)("dpkg-query") {
                let command = Command::new(
                    "dpkg-query",
                    &["-W", "-f=${Version}", "rsync"],
                    Duration::from_secs(20),
                );
                if let Ok(out) = env.runner.run(&command)
                    && out.success()
                    && !out.stdout.trim().is_empty()
                {
                    return format!("rrsync (rsync package {})", out.stdout.trim());
                }
            }
            return "rrsync present".to_owned();
        }
        let Some((program, args)) = version_command(name) else {
            return "unreadable (the version command failed)".to_owned();
        };
        if !(self.has_tool)(program) {
            return "missing".to_owned();
        }
        let command = Command::new(program, args, VERSION_LIMIT);
        let Ok(out) = run_logged(env.runner, env.logger, &command, LogOptions::default()) else {
            return "unreadable (the version command failed)".to_owned();
        };
        if !out.success() {
            return "unreadable (the version command failed)".to_owned();
        }
        match first_line(&out.combined()) {
            Some(line) => env.logger.redactor().apply(&line),
            None => "unreadable (no output)".to_owned(),
        }
    }

    /// `active`, `inactive` or `unknown` (no `systemctl`). Debian names the
    /// unit `smartmontools` (alias `smartd`).
    fn smartd(&self) -> &'static str {
        if !(self.has_tool)("systemctl") {
            return "unknown";
        }
        for unit in ["smartmontools", "smartd"] {
            let command = Command::new("systemctl", &["is-active", unit], Duration::from_secs(15));
            let options = LogOptions {
                expected: &[3, 4],
                quiet_ok: false,
            };
            if let Ok(out) = run_logged(self.env.runner, self.env.logger, &command, options)
                && out.success()
                && out.stdout.trim() == "active"
            {
                return "active";
            }
        }
        "inactive"
    }

    fn snapshot_file(&self) -> std::path::PathBuf {
        self.env.paths.state_dir().join("tool-versions")
    }

    fn load_previous(&self) -> Option<BTreeMap<String, String>> {
        let file = self.snapshot_file();
        if !std::fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file()) {
            return None;
        }
        let text = std::fs::read_to_string(&file).ok()?;
        Some(
            text.lines()
                .filter_map(|l| l.strip_prefix("tool."))
                .filter_map(|l| l.split_once('='))
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
        )
    }

    fn log_changes(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        let file = self.env.paths.state_dir().join("tool-changes.log");
        let old = std::fs::read_to_string(&file).unwrap_or_default();
        let mut lines: Vec<&str> = old.lines().collect();
        lines.extend(text.lines());
        let keep = lines.len().saturating_sub(CHANGES_KEEP);
        let mut body = lines[keep..].join("\n");
        body.push('\n');
        if write_atomic(&file, body.as_bytes(), 0o600).is_err() {
            self.env.logger.warn("Cannot update the tool change log.");
        }
    }

    /// `tools check`.
    ///
    /// # Errors
    /// The snapshot cannot be written, or a tool is not usable (the alert was
    /// sent).
    pub fn check(&self) -> Result<()> {
        let env = self.env;
        let previous = self.load_previous();
        let mut current = BTreeMap::new();
        let mut listing = String::new();
        for name in NAMES {
            let value = self.version(name);
            let _ = writeln!(listing, "{name}: {value}");
            current.insert(name.to_owned(), value);
        }
        let smartd = self.smartd();
        let _ = writeln!(listing, "smartd service: {smartd}");
        let empty = BTreeMap::new();
        let before = previous.as_ref().unwrap_or(&empty);
        let changes = if previous.is_some() {
            changes(&NAMES, before, &current)
        } else {
            String::new()
        };
        let mut problems = String::new();
        for name in NAMES {
            let now = &current[name];
            let was = before.get(name).map_or("", String::as_str);
            if unusable(now) {
                if REQUIRED.contains(&name) {
                    let _ = writeln!(problems, "required tool {name} is not usable ({now})");
                } else if !was.is_empty() && !unusable(was) {
                    let _ = writeln!(
                        problems,
                        "tool {name} was usable before and is not now ({now})"
                    );
                }
            }
        }
        if smartd == "inactive" {
            problems
                .push_str("the smartd service is not active; disk warnings would not be sent\n");
        }
        let mut snapshot = format!("format=1\nchecked_at={}\nsmartd={smartd}\n", env.now);
        for name in NAMES {
            let _ = writeln!(snapshot, "tool.{name}={}", current[name]);
        }
        write_atomic(&self.snapshot_file(), snapshot.as_bytes(), 0o600)
            .map_err(|_| Error::failure("Cannot write the tool snapshot."))?;
        let stamp = format_epoch(env.now, &TimeZone::UTC, "%Y-%m-%d");
        if previous.is_none() {
            self.log_changes(&format!("{stamp} initial snapshot recorded"));
            env.notify
                .notify(Level::Info, "AXIOM tool versions recorded", &listing, None);
        } else if !changes.is_empty() {
            let logged =
                changes
                    .lines()
                    .filter(|l| !l.is_empty())
                    .fold(String::new(), |mut acc, l| {
                        let _ = writeln!(acc, "{stamp} {l}");
                        acc
                    });
            self.log_changes(logged.trim_end_matches('\n'));
            env.notify.notify(
                Level::Info,
                "AXIOM tool versions changed - read the release notes",
                &format!("{changes}\nNothing was upgraded by AXIOM."),
                None,
            );
        } else {
            env.logger.info("No tool version changed.");
        }
        if !problems.is_empty() {
            let mut evidence = crate::record::Evidence::begin(
                "The tool check found problems",
                env.logger.run_id().as_str(),
            );
            evidence.add_text("problems", &problems);
            let raised = env.recorder().raise(
                "tools",
                "The tool check found problems",
                Some(evidence),
                None,
            );
            env.notify.notify(
                Level::Alert(Why::ActionNeeded("axiom versions tools")),
                "AXIOM tool check found a problem",
                &format!("{problems}{}", raised.note()),
                None,
            );
            return Err(Error::failure("The tool check found problems."));
        }
        env.logger.info("Tool check finished.");
        Ok(())
    }
}

/// The lines of `tools status`: the recorded snapshot.
#[must_use]
pub fn status(state_dir: &Path, now: i64) -> String {
    let file = state_dir.join("tool-versions");
    let regular = std::fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file());
    let text = if regular {
        std::fs::read_to_string(&file).unwrap_or_default()
    } else {
        String::new()
    };
    let checked = text
        .lines()
        .find_map(|l| l.strip_prefix("checked_at="))
        .filter(|v| (1..=12).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<i64>().ok());
    let Some(checked) = checked else {
        return "tools: no review recorded yet\n".to_owned();
    };
    let mut out = format!("tools: reviewed {} days ago\n", (now - checked) / 86_400);
    for line in text.lines() {
        if let Some(state) = line.strip_prefix("smartd=") {
            let _ = writeln!(out, "  smartd service: {state}");
        } else if let Some(rest) = line.strip_prefix("tool.")
            && let Some((name, version)) = rest.split_once('=')
        {
            let _ = writeln!(out, "  {name}: {version}");
        }
    }
    out
}

#[cfg(test)]
mod tests;
