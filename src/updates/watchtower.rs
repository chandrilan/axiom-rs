//! One-shot Watchtower: the server's Compose file is checked strictly before
//! it runs, the log is parsed (exactly one summary) and reported.

use super::Updates;
use crate::exec::{Command, LogOptions, Output, run_logged};
use crate::lock::Mode;
use crate::notify::Level;
use regex::Regex;
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::sync::OnceLock;
use std::time::Duration;

const COMPOSE_FILE: &str = "/opt/docker/watchtower/compose.yml";

/// What the Watchtower log says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Log {
    pub scanned: u32,
    pub updated: u32,
    pub failed: u32,
    pub removed: u32,
    pub errors: Vec<String>,
    /// `(container, image, new id)`.
    pub containers: Vec<(String, String, String)>,
}

fn count(line: &str, pattern: &str) -> Option<u32> {
    // The summary names the counts in any case ("scanned=3", "Scanned=3").
    let regex = Regex::new(pattern).ok()?;
    regex.captures(line)?.get(1)?.as_str().parse().ok()
}

/// Parses the log. A missing or doubled summary is never a successful
/// no-op.
///
/// # Errors
/// The reason the log cannot be used.
pub fn parse_log(text: &str) -> Result<Log, String> {
    static CONTAINER: OnceLock<Regex> = OnceLock::new();
    let container = CONTAINER.get_or_init(|| {
        Regex::new(r#"Started\s+new\s+container"?\s+container=(\S+)\s+image=(\S+)\s+new_id=(\S+)"#)
            .expect("static pattern")
    });
    let mut log = Log::default();
    let mut summaries = 0;
    for line in text.lines() {
        if line.contains("Update session completed") || line.contains("Session done") {
            summaries += 1;
            let missing =
                |what: &str| format!("Watchtower summary is missing a valid {what} count.");
            log.scanned = count(line, "[Ss]canned=([0-9]+)").ok_or_else(|| missing("scanned"))?;
            log.updated = count(line, "[Uu]pdated=([0-9]+)").ok_or_else(|| missing("updated"))?;
            log.failed = count(line, "[Ff]ailed=([0-9]+)").ok_or_else(|| missing("failed"))?;
        }
        if line.contains("Removing image") {
            log.removed += 1;
        }
        if line.contains("level=error") {
            log.errors.push(line.to_owned());
        }
        if let Some(c) = container.captures(line) {
            log.containers
                .push((c[1].to_owned(), c[2].to_owned(), c[3].to_owned()));
        }
    }
    if summaries != 1 {
        return Err(format!(
            "Watchtower log must contain exactly one completed update summary (found {summaries})."
        ));
    }
    Ok(log)
}

/// The environment as a map, from either of the two Compose forms.
fn environment(value: Option<&Value>) -> Vec<(String, String)> {
    match value {
        Some(Value::Object(map)) => map
            .iter()
            .map(|(k, v)| {
                let text = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
                (k.clone(), text)
            })
            .collect(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .filter_map(|entry| {
                let (key, value) = entry.split_once('=')?;
                (!key.is_empty()).then(|| (key.to_owned(), value.to_owned()))
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Service fields that must not appear in the resolved configuration: they
/// change privileges, namespaces, devices, mounts, networks or the command.
const SECURITY_RELEVANT_KEYS: &[&str] = &[
    "privileged",
    "cap_add",
    "pid",
    "ipc",
    "uts",
    "userns_mode",
    "devices",
    "device_cgroup_rules",
    "command",
    "entrypoint",
    "ports",
    "expose",
    "volumes_from",
    "tmpfs",
    "extra_hosts",
    "env_file",
    "user",
    "group_add",
    "sysctls",
    "cgroup_parent",
    "working_dir",
    "build",
];

/// Whether the resolved Compose configuration is the reviewed run-once
/// scope: exactly one service `watchtower`, cleanup, stopped containers
/// included, itself excluded, no labels, only the Docker socket.
#[must_use]
pub fn compose_matches(json: &str) -> bool {
    let Ok(config) = serde_json::from_str::<Value>(json) else {
        return false;
    };
    let Some(services) = config.get("services").and_then(Value::as_object) else {
        return false;
    };
    if services.len() != 1 {
        return false;
    }
    let Some(service) = services.get("watchtower") else {
        return false;
    };
    let text = |key: &str| service.get(key).and_then(Value::as_str);
    let env = environment(service.get("environment"));
    let keys: BTreeSet<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
    let expected: BTreeSet<&str> = [
        "WATCHTOWER_CLEANUP",
        "WATCHTOWER_DISABLE_CONTAINERS",
        "WATCHTOWER_INCLUDE_STOPPED",
        "WATCHTOWER_NO_STARTUP_MESSAGE",
        "WATCHTOWER_RUN_ONCE",
    ]
    .into_iter()
    .collect();
    let value = |key: &str| {
        env.iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    let volumes = service.get("volumes").and_then(Value::as_array);
    let socket = volumes.is_some_and(|v| {
        v.len() == 1
            && v.iter().any(|volume| {
                volume.get("source").and_then(Value::as_str) == Some("/var/run/docker.sock")
                    && volume.get("target").and_then(Value::as_str) == Some("/var/run/docker.sock")
            })
    });
    let no_labels = match service.get("labels") {
        None | Some(Value::Null) => true,
        Some(Value::Object(map)) => map.is_empty(),
        Some(Value::Array(items)) => items.is_empty(),
        Some(_) => false,
    };
    // Fields that widen what the container may do; the reviewed file sets none.
    // The two values the reviewed file really sets (`docker compose config`
    // writes them out) only narrow things: the default bridge network and
    // `no-new-privileges`.
    let narrowing =
        |key: &str, allowed: &Value| service.get(key).is_none_or(|v| v.is_null() || v == allowed);
    let widens = SECURITY_RELEVANT_KEYS
        .iter()
        .any(|key| service.get(*key).is_some_and(|v| !v.is_null()))
        || !narrowing("network_mode", &Value::from("bridge"))
        || !narrowing(
            "security_opt",
            &serde_json::json!(["no-new-privileges:true"]),
        );
    !widens
        && text("image") == Some("nickfedor/watchtower:latest")
        && text("container_name") == Some("watchtower")
        && text("restart") == Some("no")
        && socket
        && no_labels
        && keys == expected
        && value("WATCHTOWER_RUN_ONCE") == Some("true")
        && value("WATCHTOWER_NO_STARTUP_MESSAGE") == Some("true")
        // "false": Watchtower leaves the old image, so the rollback tag
        // survives (V-031); loose images are pruned afterwards.
        && matches!(value("WATCHTOWER_CLEANUP"), Some("true" | "false"))
        && value("WATCHTOWER_INCLUDE_STOPPED") == Some("true")
        && value("WATCHTOWER_DISABLE_CONTAINERS") == Some("watchtower")
}

/// The report text and its level.
#[must_use]
pub fn report_text(log: &Log) -> (Level, String) {
    let mut body = format!(
        "Scanned: {}\nUpdated by Watchtower: {}\nFailed: {}\nRemoved images: {}",
        log.scanned, log.updated, log.failed, log.removed
    );
    for (name, image, id) in &log.containers {
        body.extend(["\nContainer: ", name, " — ", image, " → ", &short(id)]);
    }
    if !log.errors.is_empty() {
        body.push_str("\nErrors:");
        for line in &log.errors {
            body.push('\n');
            body.push_str(line);
        }
    }
    let level = if log.failed > 0 || !log.errors.is_empty() {
        Level::Alert
    } else {
        Level::Info
    };
    (level, body)
}

fn short(id: &str) -> String {
    id.chars().take(12).collect()
}

/// The reviewed Watchtower Compose file as Docker resolves it; the reason
/// if it is missing, unsafe or deviates from the policy.
///
/// # Errors
/// The reason, as the alert text of an update run.
pub fn check_compose(env: &crate::job::Env<'_>) -> Result<(), String> {
    let path = env.paths.root().join(COMPOSE_FILE.trim_start_matches('/'));
    let regular = fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file());
    if !regular {
        return Err(
            "The Watchtower Compose file is missing, unsafe or not a regular file.".to_owned(),
        );
    }
    let command = Command::new(
        "docker",
        &["compose", "-f", COMPOSE_FILE, "config", "--format", "json"],
        Duration::from_mins(1),
    );
    let out = run_logged(env.runner, env.logger, &command, LogOptions::default())
        .unwrap_or_else(|error| Output::exited(127, "", error.message()));
    if !out.success() {
        return Err("Docker Compose could not resolve the Watchtower configuration.".to_owned());
    }
    if !compose_matches(&out.stdout) {
        return Err("The resolved Watchtower Compose file does not match the reviewed run-once, cleanup, stopped-container and self-exclusion policy.".to_owned());
    }
    Ok(())
}

impl Updates<'_> {
    fn docker(&self, limit: Duration, args: &[&str]) -> Output {
        let command = Command::new("docker", args, limit);
        run_logged(
            self.env.runner,
            self.env.logger,
            &command,
            LogOptions::default(),
        )
        .unwrap_or_else(|error| Output::exited(127, "", error.message()))
    }

    /// Stops a Watchtower container whose end is unknown and reads its state
    /// again; the sentence says what is certain.
    pub(super) fn stop_watchtower(&self) -> String {
        let _ = self.docker(Duration::from_mins(2), &["stop", "watchtower"]);
        let again = self.docker(
            Duration::from_secs(30),
            &["inspect", "--format", "{{.State.Status}}", "watchtower"],
        );
        if again.success() && again.stdout.trim() == "exited" {
            "The container was stopped.".to_owned()
        } else {
            "The container could NOT be confirmed as stopped; check `docker ps` for watchtower."
                .to_owned()
        }
    }

    fn validate_watchtower(&self) -> Result<(), String> {
        check_compose(self.env)
    }

    /// Parses, reports and records the Watchtower log; `false` if the
    /// report is incomplete or Watchtower reported failures.
    fn send_watchtower_report(&mut self, text: &str) -> Result<(), String> {
        let log = match parse_log(text) {
            Ok(log) => log,
            Err(reason) => {
                self.env.notify.notify(
                    Level::Alert,
                    "AXIOM Watchtower report incomplete",
                    &reason,
                    None,
                );
                return Err(reason);
            }
        };
        self.watchtower_updated = log.updated;
        let (level, body) = report_text(&log);
        let facts = self.env.facts;
        let logger = self.env.logger;
        facts.add(
            logger,
            "watchtower_counts",
            &format!(
                "{}|{}|{}|{}",
                log.scanned, log.updated, log.failed, log.removed
            ),
        );
        self.history(
            "wt",
            &[
                ("scanned", log.scanned.into()),
                ("upd", log.updated.into()),
                ("fail", log.failed.into()),
                ("removed", log.removed.into()),
            ],
        );
        let run = self.env.comment_run_id();
        for (name, image, id) in &log.containers {
            facts.add(
                logger,
                "watchtower_update",
                &format!("{name}|{image}|{}", short(id)),
            );
            self.history(
                "wtc",
                &[
                    ("run", run.clone().into()),
                    ("n", name.clone().into()),
                    ("img", image.clone().into()),
                    ("v", short(id).into()),
                ],
            );
        }
        self.env
            .notify
            .notify(level, "AXIOM Watchtower update report", &body, None);
        if level == Level::Alert {
            return Err("Watchtower reported failures or error log entries.".to_owned());
        }
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn run_watchtower_locked(&mut self) -> Result<(), String> {
        self.validate_watchtower()?;
        self.phase("watchtower-pull");
        if !self
            .docker(
                Duration::from_mins(30),
                &["compose", "-f", COMPOSE_FILE, "pull", "-q", "watchtower"],
            )
            .success()
        {
            return Err("Could not pull the reviewed Watchtower image.".to_owned());
        }
        self.phase("watchtower-start");
        if !self
            .docker(
                Duration::from_mins(2),
                &[
                    "compose",
                    "-f",
                    COMPOSE_FILE,
                    "up",
                    "-d",
                    "--force-recreate",
                    "--no-deps",
                    "watchtower",
                ],
            )
            .success()
        {
            return Err("Could not start the one-shot Watchtower container.".to_owned());
        }
        // `docker wait` may time out while the daemon runs the container on:
        // the real state is always read again, a timeout is never completion.
        self.phase("watchtower-wait");
        let waited = self.docker(Duration::from_mins(30), &["wait", "watchtower"]);
        let inspected = self.docker(
            Duration::from_secs(30),
            &[
                "inspect",
                "--format",
                "{{.State.Status}} {{.State.ExitCode}}",
                "watchtower",
            ],
        );
        if !inspected.success() {
            // Unknown state: it must not run on while the locks are released.
            let stopped = self.stop_watchtower();
            return Err(format!(
                "Could not inspect the Watchtower container after its wait. {stopped}"
            ));
        }
        let mut words = inspected.stdout.split_whitespace();
        let (state, exit) = (words.next(), words.next());
        if state != Some("exited") || exit != Some("0") {
            let shown = |v: Option<&str>| v.unwrap_or("unknown").to_owned();
            let stopped = if state == Some("exited") {
                String::new()
            } else {
                format!(" {}", self.stop_watchtower())
            };
            return Err(if waited.success() {
                format!(
                    "Watchtower exited unsuccessfully (state: {}, exit: {}).{stopped}",
                    shown(state),
                    shown(exit)
                )
            } else {
                format!(
                    "Watchtower did not complete successfully before its wait timeout (state: {}, exit: {}).{stopped}",
                    shown(state),
                    shown(exit)
                )
            });
        }
        self.phase("watchtower-report");
        let logs = self.docker(Duration::from_mins(1), &["logs", "watchtower"]);
        if !logs.success() {
            return Err("Watchtower completed, but its result log could not be read.".to_owned());
        }
        self.phase("watchtower-cleanup");
        let cleanup = self.docker(
            Duration::from_mins(2),
            &[
                "compose",
                "-f",
                COMPOSE_FILE,
                "rm",
                "-f",
                "-s",
                "watchtower",
            ],
        );
        let report = self.send_watchtower_report(&logs.combined());
        if report.is_err() || !cleanup.success() {
            return Err(
                "Watchtower completed, but its report or one-shot container cleanup failed."
                    .to_owned(),
            );
        }
        let health = self.settled();
        if !health.healthy {
            return Err(format!(
                "System/application health degraded after Watchtower: {}",
                health.reason
            ));
        }
        Ok(())
    }

    /// Watchtower can update AIO containers as part of its global scope, so
    /// the AIO Borg repository stays locked for the whole run. Without a
    /// confirmed AIO backup and today's local backup nothing runs (and that
    /// is no failure).
    ///
    /// # Errors
    /// The reason the run failed.
    pub(super) fn run_watchtower(&mut self) -> Result<(), String> {
        const DEFERRED: &str = "Watchtower updates require a confirmed AIO daily backup and a confirmed manual Borg backup from today.";
        if !self.aio_confirmed() || !self.backup_today() {
            self.env.notify.notify(
                Level::Alert,
                "AXIOM Watchtower updates deferred",
                DEFERRED,
                None,
            );
            return Ok(());
        }
        let lock = self.locks.repository("aio-borg", Mode::Exclusive);
        let Ok(Some(_held)) = lock else {
            self.env.notify.notify(
                Level::Alert,
                "AXIOM Watchtower updates deferred",
                "The AIO Borg repository is busy; Watchtower updates were deferred.",
                None,
            );
            return Ok(());
        };
        self.run_watchtower_locked()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"{"services":{"watchtower":{"image":"nickfedor/watchtower:latest","container_name":"watchtower","restart":"no","volumes":[{"type":"bind","source":"/var/run/docker.sock","target":"/var/run/docker.sock"}],"environment":{"WATCHTOWER_CLEANUP":"true","WATCHTOWER_DISABLE_CONTAINERS":"watchtower","WATCHTOWER_INCLUDE_STOPPED":"true","WATCHTOWER_NO_STARTUP_MESSAGE":"true","WATCHTOWER_RUN_ONCE":"true"}}}}"#;

    #[test]
    fn the_real_resolved_compose_file_of_the_server_passes() {
        let real =
            crate::testing::json_fixture("srv", "docker-compose-config-format-json-watchtower.txt");
        assert!(compose_matches(&real));
        assert!(!compose_matches(
            &real.replace("nickfedor/watchtower", "other/watchtower")
        ));
    }

    #[test]
    fn the_reviewed_compose_file_passes_and_every_deviation_fails() {
        assert!(compose_matches(GOOD));
        for (from, to) in [
            ("nickfedor/watchtower:latest", "containrrr/watchtower"),
            ("\"restart\":\"no\"", "\"restart\":\"always\""),
            (
                "\"WATCHTOWER_RUN_ONCE\":\"true\"",
                "\"WATCHTOWER_RUN_ONCE\":\"false\"",
            ),
            ("\"WATCHTOWER_CLEANUP\":\"true\",", ""),
            (
                "\"WATCHTOWER_CLEANUP\":\"true\"",
                "\"WATCHTOWER_CLEANUP\":\"maybe\"",
            ),
            (
                "\"container_name\":\"watchtower\"",
                "\"container_name\":\"wt\"",
            ),
            (
                "\"WATCHTOWER_RUN_ONCE\":\"true\"",
                "\"WATCHTOWER_RUN_ONCE\":\"true\",\"WATCHTOWER_SCOPE\":\"x\"",
            ),
            (
                "\"environment\"",
                "\"labels\":{\"a\":\"b\"},\"environment\"",
            ),
            ("\"environment\"", "\"privileged\":true,\"environment\""),
            ("\"environment\"", "\"cap_add\":[\"ALL\"],\"environment\""),
            ("\"environment\"", "\"pid\":\"host\",\"environment\""),
            (
                "\"environment\"",
                "\"network_mode\":\"host\",\"environment\"",
            ),
            ("\"environment\"", "\"command\":[\"sh\"],\"environment\""),
        ] {
            assert!(!compose_matches(&GOOD.replace(from, to)), "{from} -> {to}");
        }
        assert!(!compose_matches("not json"));
        assert!(!compose_matches(r#"{"services":{}}"#));
    }

    #[test]
    fn cleanup_may_be_switched_off_so_the_rollback_tag_survives() {
        assert!(compose_matches(&GOOD.replace(
            "\"WATCHTOWER_CLEANUP\":\"true\"",
            "\"WATCHTOWER_CLEANUP\":\"false\""
        )));
    }

    #[test]
    fn the_environment_may_be_a_list_too() {
        let listed = GOOD.replace(
            r#"{"WATCHTOWER_CLEANUP":"true","WATCHTOWER_DISABLE_CONTAINERS":"watchtower","WATCHTOWER_INCLUDE_STOPPED":"true","WATCHTOWER_NO_STARTUP_MESSAGE":"true","WATCHTOWER_RUN_ONCE":"true"}"#,
            r#"["WATCHTOWER_CLEANUP=true","WATCHTOWER_DISABLE_CONTAINERS=watchtower","WATCHTOWER_INCLUDE_STOPPED=true","WATCHTOWER_NO_STARTUP_MESSAGE=true","WATCHTOWER_RUN_ONCE=true"]"#,
        );
        assert!(compose_matches(&listed));
    }

    const LOG: &str = "time=\"x\" level=info msg=\"Started new container\" container=cinny image=ajbura/cinny:latest new_id=0123456789abcdef0123\ntime=\"x\" level=info msg=\"Removing image\" image=old\ntime=\"x\" level=info msg=\"Session done\" Failed=0 Scanned=14 Updated=1\n";

    #[test]
    fn the_log_gives_counts_containers_and_errors() {
        let log = parse_log(LOG).unwrap();
        assert_eq!(
            (log.scanned, log.updated, log.failed, log.removed),
            (14, 1, 0, 1)
        );
        assert_eq!(
            log.containers,
            [(
                "cinny".to_owned(),
                "ajbura/cinny:latest".to_owned(),
                "0123456789abcdef0123".to_owned()
            )]
        );
        let (level, body) = report_text(&log);
        assert_eq!(level, Level::Info);
        assert_eq!(
            body,
            "Scanned: 14\nUpdated by Watchtower: 1\nFailed: 0\nRemoved images: 1\nContainer: cinny — ajbura/cinny:latest → 0123456789ab"
        );
    }

    #[test]
    fn errors_and_failures_make_the_report_an_alert() {
        let text = format!("{LOG}time=\"x\" level=error msg=\"boom\"\n");
        let (level, body) = report_text(&parse_log(&text).unwrap());
        assert_eq!(level, Level::Alert);
        assert!(body.ends_with("\nErrors:\ntime=\"x\" level=error msg=\"boom\""));
    }

    #[test]
    fn a_log_without_exactly_one_summary_is_incomplete() {
        assert_eq!(
            parse_log("nothing\n").unwrap_err(),
            "Watchtower log must contain exactly one completed update summary (found 0)."
        );
        let twice = "Session done Failed=0 Scanned=1 Updated=0\nSession done Failed=0 Scanned=1 Updated=0\n";
        assert!(parse_log(twice).unwrap_err().contains("(found 2)"));
        assert_eq!(
            parse_log("Session done Scanned=1 Updated=0\n").unwrap_err(),
            "Watchtower summary is missing a valid failed count."
        );
    }
}
