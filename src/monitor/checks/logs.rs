//! Errors in container logs (V-034, V-288).
//!
//! Off until `[monitor] log_containers` names containers. A check looks at
//! the last 24 hours, drops warnings and the lines that `log_ignore` knows.
//! It fails at once for `FATAL`, `CRITICAL` or `PANIC` and for an error that
//! came [`REPEATS`] times. A single error is no finding and appears in no
//! message (V-319). `axiom monitor log-sample` shows what a log holds.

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
/// V-288: from this many equal errors in the window on, it is a finding.
const REPEATS: usize = 5;
fn level() -> &'static Regex {
    static LEVEL: OnceLock<Regex> = OnceLock::new();
    LEVEL.get_or_init(|| {
        Regex::new(r#"(?i:\blevel=(error|fatal|critical|panic)\b|"level"\s*:\s*"(error|fatal|critical|panic)")|\b(ERROR|FATAL|CRITICAL|PANIC)\b"#)
            .expect("static pattern")
    })
}

/// Whether a log line is an error; warnings are not (V-288).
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
            // Addresses and query strings differ from request to request.
            (r"\b0x[0-9a-fA-F]+\b", "H"),
            (r#"\?[^ '"]+"#, "?Q"),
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

/// Whether a line is so bad that one is enough.
fn is_fatal(line: &str) -> bool {
    static FATAL: OnceLock<Regex> = OnceLock::new();
    FATAL
        .get_or_init(|| {
            Regex::new(r#"(?i:\blevel=(fatal|critical|panic)\b|"level"\s*:\s*"(fatal|critical|panic)")|\b(FATAL|CRITICAL|PANIC)\b"#)
                .expect("static pattern")
        })
        .is_match(line)
}

/// One result per configured container.
pub(crate) fn logs(ctx: &Ctx) -> Vec<CheckResult> {
    ctx
        .list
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
            let serious: Vec<_> = findings(&log, &ctx.list.log_ignore)
                .into_iter()
                .filter(|(_, count, first)| *count >= REPEATS || is_fatal(first))
                .collect();
            let total: usize = serious.iter().map(|(_, count, _)| count).sum();
            match serious.first() {
                None => CheckResult::ok(&key),
                Some((_, _, first)) => CheckResult::fail_now(
                    &key,
                    &format!(
                        "{total} error line(s) in {} kind(s) within {WINDOW}; first: {first}",
                        serious.len()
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
            let _ = writeln!(text, "   no error lines\n");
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
        assert!(is_problem("2026-12-12T03:00:00Z  ERROR mas::x: something"));
        assert!(is_problem("{\"level\":\"critical\",\"msg\":\"x\"}"));
        assert!(!is_problem("2026-12-12T03:00:00Z  WARN mas::x: something"));
        assert!(!is_problem("time=\"x\" level=info msg=\"no errors here\""));
        assert!(!is_problem(
            "level=info msg=\"Warning: cache cold\" error=none"
        ));
    }

    #[test]
    fn the_same_problem_has_the_same_fingerprint() {
        let found = findings(AUTHELIA, &[]);
        assert_eq!(found.len(), 1, "the warning does not count");
        assert_eq!(found[0].1, 2);
        assert!(found[0].0.contains("request N"));
    }

    #[test]
    fn an_ignore_pattern_silences_a_known_problem() {
        let ignore = vec![Regex::new("during request").unwrap()];
        assert!(findings(AUTHELIA, &ignore).is_empty());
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

    /// Server 2026-12-22: the same failed request counted as new every time.
    #[test]
    fn requests_of_the_same_kind_count_together() {
        let line = |address: &str, since: &str| {
            format!(
                "2026-12-22 16:45:51,289 - synapse.http.server - 148 - ERROR - GET-4309 - Failed handle request via 'SyncRestServlet': <XForwardedForRequest at {address} method='GET' uri='/_matrix/client/v3/sync?since={since}'>"
            )
        };
        assert_eq!(
            fingerprint(&line("0x7f17fedb7b10", "s13799_87257")),
            fingerprint(&line("0x7f17f3752fd0", "s13800_87260"))
        );
    }

    #[test]
    fn one_line_is_enough_only_when_it_is_fatal() {
        assert!(is_fatal("2026 FATAL: role does not exist"));
        assert!(!is_fatal("level=error msg=x"));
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
