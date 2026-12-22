//! Error and warning lines in container logs (V-034).
//!
//! Off until `[monitor] log_containers` names containers. A check looks at
//! the last 24 hours, drops the lines that `log_ignore` knows and fails with
//! the count and the first line; the monitor's state machine then reports
//! once, reminds after a while and announces the recovery when the lines
//! have aged out. `axiom monitor log-sample` shows what a log really holds,
//! so the ignore list is built from facts before anything is reported.

use super::Ctx;
use crate::exec::{Command, Runner};
use crate::monitor::CheckResult;
use regex::Regex;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::OnceLock;
use std::time::Duration;

/// Containers the sample looks at when none are configured.
pub const DEFAULT_CONTAINERS: [&str; 3] =
    ["authelia", "matrix-auth-service", "matrix-lk-jwt-service"];
/// What the keys of this check begin with.
pub(crate) const LOG: &str = "log:";
const WINDOW: &str = "24h";
const MAX_LINES: &str = "5000";
/// V-287: what a service writes while it starts is no finding; others it
/// waits for may not be up yet (the nightly restart).
const START_SECONDS: i64 = 120;

fn level() -> &'static Regex {
    static LEVEL: OnceLock<Regex> = OnceLock::new();
    LEVEL.get_or_init(|| {
        Regex::new(r#"(?i:\blevel=(error|warn|warning|fatal)\b|"level"\s*:\s*"(error|warn|warning|fatal)")|\b(ERROR|WARN|WARNING|FATAL)\b"#)
            .expect("static pattern")
    })
}

/// Whether a log line is an error or a warning.
#[must_use]
pub fn is_problem(line: &str) -> bool {
    level().is_match(line)
}

/// The line without what changes from one occurrence to the next: the
/// timestamps, numbers and long hex ids. Equal fingerprints are the same
/// problem.
///
/// # Panics
/// Never: the patterns are fixed and valid.
#[must_use]
pub fn fingerprint(line: &str) -> String {
    static NOISE: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    let rules = NOISE.get_or_init(|| {
        [
            (r#"\btime="[^"]*""#, ""),
            (
                r"\b\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:?\d{2})?",
                "",
            ),
            (r"\b[0-9a-fA-F]{12,}\b", "H"),
            (r"\b\d+\b", "N"),
            (r"\s+", " "),
        ]
        .into_iter()
        .map(|(pattern, with)| (Regex::new(pattern).expect("static pattern"), with))
        .collect()
    });
    let mut text = line.to_owned();
    for (rule, with) in rules {
        text = rule.replace_all(&text, *with).into_owned();
    }
    text.trim().to_owned()
}

/// The problem lines of `log` that no ignore pattern knows: fingerprint,
/// count and the first full line.
#[must_use]
pub fn findings(log: &str, ignore: &[Regex]) -> Vec<(String, usize, String)> {
    let mut found: BTreeMap<String, (usize, String)> = BTreeMap::new();
    for line in log.lines().filter(|l| is_problem(l)) {
        let print = fingerprint(line);
        if ignore
            .iter()
            .any(|re| re.is_match(&print) || re.is_match(line))
        {
            continue;
        }
        found.entry(print).or_insert((0, line.to_owned())).0 += 1;
    }
    let mut list: Vec<_> = found
        .into_iter()
        .map(|(print, (count, first))| (print, count, first))
        .collect();
    list.sort_by_key(|(_, count, _)| std::cmp::Reverse(*count));
    list
}

/// `docker logs --since` knows hours, minutes and seconds, but no days.
fn docker_since(since: &str) -> String {
    since
        .strip_suffix('d')
        .and_then(|days| days.parse::<u64>().ok())
        .map_or_else(|| since.to_owned(), |days| format!("{}h", days * 24))
}

/// The log, or what Docker said instead.
fn log_of(runner: &dyn Runner, name: &str, since: &str, limit: Duration) -> Result<String, String> {
    let since = docker_since(since);
    let command = Command::new(
        "docker",
        &["logs", "--since", &since, "--tail", MAX_LINES, name],
        limit,
    );
    let out = runner.run(&command).map_err(|e| e.message().to_owned())?;
    if !out.success() {
        let said = out.stderr.lines().next().unwrap_or("no error text");
        return Err(said.to_owned());
    }
    // Docker writes the container's stderr to stderr.
    Ok(format!("{}\n{}", out.stdout, out.stderr))
}

/// The log without the lines of the first two minutes after the container's
/// last start. If Docker does not tell them, the log stays as it is.
fn without_start(runner: &dyn Runner, name: &str, log: &str) -> String {
    let limit = Duration::from_secs(30);
    let ask = |args: &[&str]| {
        runner
            .run(&Command::new("docker", args, limit))
            .ok()
            .filter(crate::exec::Output::success)
    };
    let started = ask(&["inspect", "--format", "{{.State.StartedAt}}", name])
        .and_then(|out| out.stdout.trim().parse::<jiff::Timestamp>().ok());
    let Some(started) = started else {
        return log.to_owned();
    };
    let Ok(end) = jiff::Timestamp::from_second(started.as_second() + START_SECONDS) else {
        return log.to_owned();
    };
    let (from, until) = (started.to_string(), end.to_string());
    let Some(first) = ask(&["logs", "--since", &from, "--until", &until, name]) else {
        return log.to_owned();
    };
    let start: std::collections::BTreeSet<&str> =
        first.stdout.lines().chain(first.stderr.lines()).collect();
    log.lines()
        .filter(|line| !start.contains(line))
        .collect::<Vec<_>>()
        .join("\n")
}

/// One result per configured container.
pub(crate) fn logs(ctx: &Ctx) -> Vec<CheckResult> {
    ctx.list
        .log_containers
        .iter()
        .map(|name| {
            let key = format!("{LOG}{name}");
            let Ok(log) = log_of(ctx.runner.as_ref(), name, WINDOW, Duration::from_mins(1))
            else {
                // Not readable is not "no errors": a missing container, a
                // timeout or a Docker problem shows up as a finding.
                return CheckResult::fail(
                    &key,
                    "the container log cannot be read (container missing, Docker problem or timeout)",
                );
            };
            let mut found = findings(&log, &ctx.list.log_ignore);
            if !found.is_empty() {
                let later = without_start(ctx.runner.as_ref(), name, &log);
                found = findings(&later, &ctx.list.log_ignore);
            }
            let total: usize = found.iter().map(|(_, count, _)| count).sum();
            match found.first() {
                None => CheckResult::ok(&key),
                Some((_, _, first)) => CheckResult::fail_now(
                    &key,
                    &format!(
                        "{total} error/warning line(s) in {} kind(s) within {WINDOW}; first: {first}",
                        found.len()
                    ),
                ),
            }
        })
        .collect()
}

/// `axiom monitor log-sample [SINCE]`: what the logs hold, grouped, so the
/// ignore list can be written from facts. Reads only.
#[must_use]
pub fn sample(runner: &dyn Runner, containers: &[String], since: &str) -> String {
    let mut text = String::new();
    for name in containers {
        let _ = writeln!(text, "== {name} (since {since})");
        let log = match log_of(runner, name, since, Duration::from_mins(5)) {
            Ok(log) => log,
            Err(said) => {
                let _ = writeln!(text, "   cannot read the log: {said}\n");
                continue;
            }
        };
        let found = findings(&log, &[]);
        if found.is_empty() {
            let _ = writeln!(text, "   no error or warning lines\n");
            continue;
        }
        for (print, count, _) in found.iter().take(40) {
            let _ = writeln!(text, "{count:>6}x  {print}");
        }
        text.push('\n');
    }
    text.push_str(
        "Lines that are known and harmless go into [monitor] log_ignore (regular expressions over this text).\n",
    );
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUTHELIA: &str = "time=\"2026-12-12T03:00:01+01:00\" level=info msg=\"ok\"\n\
        time=\"2026-12-12T03:00:02+01:00\" level=error msg=\"Error occurred during request 123\" path=/api\n\
        time=\"2026-12-12T04:00:02+01:00\" level=error msg=\"Error occurred during request 456\" path=/api\n\
        time=\"2026-12-12T04:10:00+01:00\" level=warning msg=\"slow\"\n";

    #[test]
    fn levels_of_different_loggers_are_recognised() {
        assert!(is_problem("time=\"x\" level=error msg=\"boom\""));
        assert!(is_problem("2026-12-12T03:00:00Z  WARN mas::x: something"));
        assert!(is_problem("{\"level\":\"warning\",\"msg\":\"x\"}"));
        assert!(!is_problem("time=\"x\" level=info msg=\"no errors here\""));
        assert!(!is_problem(
            "level=info msg=\"Warning: cache cold\" error=none"
        ));
    }

    #[test]
    fn the_same_problem_has_the_same_fingerprint() {
        let found = findings(AUTHELIA, &[]);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].1, 2);
        assert!(found[0].0.contains("request N"));
    }

    #[test]
    fn an_ignore_pattern_silences_a_known_problem() {
        let ignore = vec![Regex::new("slow").unwrap()];
        let found = findings(AUTHELIA, &ignore);
        assert_eq!(found.len(), 1);
        assert!(found[0].0.contains("Error occurred during request"));
    }

    #[test]
    fn the_sample_groups_and_names_the_ignore_list() {
        let runner = crate::exec::RoutedRunner::new();
        runner.route(
            "docker logs --since 168h --tail 5000 authelia",
            crate::exec::Output::exited(0, AUTHELIA, ""),
        );
        let text = sample(&runner, &["authelia".to_owned(), "gone".to_owned()], "7d");
        assert!(text.contains("== authelia (since 7d)"));
        assert!(text.contains("     2x  "));
        assert!(text.contains("== gone (since 7d)\n   cannot read the log: "));
        assert!(text.contains("log_ignore"));
    }

    /// Server 2026-12-22: `log-sample 7d`, the default, read nothing, because
    /// Docker refuses days; the double of the tests had accepted them.
    #[test]
    fn days_reach_docker_as_hours_and_its_refusal_is_shown() {
        assert_eq!(docker_since("7d"), "168h");
        assert_eq!(docker_since("24h"), "24h");
        let runner = crate::exec::RoutedRunner::new();
        runner.route(
            "docker logs --since 168h --tail 5000 authelia",
            crate::exec::Output::exited(
                1,
                "",
                "invalid value for \"since\": failed to parse value as time or duration: \"7d\"\n",
            ),
        );
        let text = sample(&runner, &["authelia".to_owned()], "7d");
        assert!(
            text.contains("cannot read the log: invalid value for"),
            "{text}"
        );
    }

    /// Server 2026-12-22: Matrix Auth asked for Authelia while both were
    /// starting after the backup.
    #[test]
    fn lines_of_the_start_are_no_finding() {
        let warmup = "2026-12-22T02:11:34.566323+00:00 ERROR mas_handlers::upstream_oauth2::cache:193 metadata-cache-warmup-5 - Failed to fetch provider metadata";
        let runner = crate::exec::RoutedRunner::new();
        runner.route(
            "docker inspect --format {{.State.StartedAt}} matrix-auth-service",
            crate::exec::Output::exited(0, "2026-12-22T02:11:30.5Z\n", ""),
        );
        runner.route(
            "docker logs --since 2026-12-22T02:11:30.5Z --until 2026-12-22T02:13:30Z matrix-auth-service",
            crate::exec::Output::exited(0, &format!("{warmup}\n"), ""),
        );
        let log = format!("{warmup}\nERROR later\n");
        assert_eq!(
            without_start(&runner, "matrix-auth-service", &log),
            "ERROR later"
        );
        assert_eq!(without_start(&runner, "unknown", &log), log);
    }

    #[test]
    fn the_configuration_turns_the_check_on_and_validates_the_patterns() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(
            &file,
            "[monitor]\nlog_containers = [\"authelia\"]\nlog_ignore = [\"slow\", \"request N\"]\n",
        )
        .unwrap();
        let list = crate::monitor::MonitorList::from_config(&file);
        assert_eq!(list.problem, None);
        assert_eq!(list.log_containers, ["authelia"]);
        assert_eq!(list.log_ignore.len(), 2);
        std::fs::write(&file, "[monitor]\nlog_ignore = [\"(\"]\n").unwrap();
        let list = crate::monitor::MonitorList::from_config(&file);
        assert_eq!(
            list.problem.as_deref(),
            Some("monitor.log_ignore[1]: invalid regular expression")
        );
    }
}
