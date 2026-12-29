//! `axiom diagnose [--print]`: a redacted
//! report that may be passed on. It only reads. Every section is redacted
//! **before** it is shortened, so that a cut can never leave half a secret
//! behind. Raw state, logs and incident files stay on the host.

use crate::config::Config;
use crate::config::{Kind, SCHEMA, Type};
use crate::error::{Error, Result};
use crate::exec::{Command, Runner};
use crate::fsutil;
use crate::log::Logger;
use crate::paths::Paths;
use crate::redact::Redactor;
use regex::Regex;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

/// Limit of the whole export in characters.
pub const MAX_CHARS: usize = 40960;
/// The newest exports that are kept.
pub const KEEP: usize = 5;
const TOOL_LIMIT: Duration = Duration::from_secs(20);
const TOOL_KILL_AFTER: Duration = Duration::from_secs(5);
const INCIDENT_FILES: usize = 3;
const INCIDENT_BYTES: usize = 1500;
const LOG_LINES: usize = 40;

/// One part of the report.
#[derive(Clone, Debug)]
pub struct Section {
    pub title: &'static str,
    /// Limit in characters.
    pub limit: usize,
    pub text: String,
}

/// The directory of the exports.
#[must_use]
pub fn directory(paths: &Paths) -> PathBuf {
    paths.state_dir().join("diagnostics")
}

fn rule(pattern: &str, with: &'static str) -> (Regex, &'static str) {
    (Regex::new(pattern).expect("valid redaction pattern"), with)
}

const HOST: &str = "[HOST]";

/// Last labels that make a dotted name a file, a unit or the like.
const FILE_ENDINGS: &[&str] = &[
    "bak", "bin", "cfg", "conf", "crt", "css", "db", "env", "err", "gz", "html", "img", "ini",
    "js", "json", "key", "list", "lock", "log", "md", "mount", "old", "out", "part", "path", "pem",
    "py", "rs", "scope", "service", "sh", "slice", "so", "sock", "socket", "tar", "target",
    "timer", "tmp", "toml", "tsv", "txt", "xml", "yaml", "yml", "zst",
];

/// The pattern rules, in the order they apply.
static RULES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    vec![
        rule(r"://[^/@\s]+:[^@\s]*@", "://[REDACTED]@"),
        // JSON field: "password": "a b", also numbers and other bare values
        rule(
            r#"(?i)("[A-Za-z0-9_]*(?:PASSWORD|PASSPHRASE|TOKEN|SECRET|CREDENTIAL|APIKEY|API_KEY)[A-Za-z0-9_]*"\s*:\s*)(?:"(?:[^"\\]|\\.)*"|[^\s,}\]]+)"#,
            r#"${1}"[REDACTED]""#,
        ),
        // KEY="a b c" and KEY='a b c'
        rule(
            r#"(?i)([A-Za-z0-9_]*(?:PASSWORD|PASSPHRASE|TOKEN|SECRET|CREDENTIAL|APIKEY|API_KEY)[A-Za-z0-9_]*)\s*[=:]\s*(?:"[^"]*"|'[^']*')"#,
            "${1}=[REDACTED]",
        ),
        // KEY=value with several words: the rest of the line is the value
        rule(
            r"(?i)([A-Za-z0-9_]*(?:PASSWORD|PASSPHRASE|TOKEN|SECRET|CREDENTIAL|APIKEY|API_KEY)[A-Za-z0-9_]*)\s*[=:]\s*(?:\[REDACTED\]|[^\n]+)",
            "${1}=[REDACTED]",
        ),
        rule(r"![A-Za-z0-9._=-]+:[A-Za-z0-9.-]+", "[MATRIX-ROOM]"),
        rule(r"%21[A-Za-z0-9._=-]+%3[Aa][A-Za-z0-9.%-]+", "[MATRIX-ROOM]"),
        rule(r"@[A-Za-z0-9._=-]+:[A-Za-z0-9.-]+", "[MATRIX-USER]"),
        rule(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}", "[EMAIL]"),
        rule(r"(?:[0-9A-Fa-f]{2}:){5}[0-9A-Fa-f]{2}", "[MAC]"),
        rule(
            r"[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}",
            "[UUID]",
        ),
        rule(r"(?:[0-9A-Fa-f]{1,4}:){7}[0-9A-Fa-f]{1,4}", "[IPv6]"),
        rule(r"[0-9A-Fa-f:]*::[0-9A-Fa-f:]*", "[IPv6]"),
        rule(r"\b(?:[0-9]{1,3}\.){3}[0-9]{1,3}\b", "[IPv4]"),
        // Any dotted name may be a host; file names are let through below.
        rule(r"\b(?:[A-Za-z0-9_-]+\.)+[A-Za-z]{2,}\b", HOST),
        rule(r"[A-Za-z0-9_+=]{32,}", "[TOKEN]"),
    ]
});

/// Removes what must not leave the host: the registered secrets, the known
/// configuration values (literally), then the patterns.
#[must_use]
pub fn redact(text: &str, secrets: &Redactor, known: &[String]) -> String {
    let mut text = secrets.apply(text);
    for value in known {
        text = text.replace(value.as_str(), "[REDACTED]");
    }
    for (pattern, with) in RULES.iter() {
        text = if *with == HOST {
            pattern
                .replace_all(&text, |found: &regex::Captures<'_>| {
                    let ending = found[0].rsplit('.').next().unwrap_or_default();
                    if FILE_ENDINGS.contains(&ending.to_ascii_lowercase().as_str()) {
                        found[0].to_owned()
                    } else {
                        HOST.to_owned()
                    }
                })
                .into_owned()
        } else {
            pattern.replace_all(&text, *with).into_owned()
        };
    }
    text
}

/// The configured values that identify people or infrastructure (host
/// names, e-mail addresses, Matrix rooms, UUIDs, URLs and their host, user
/// names, the `USER_*` strings) plus `extra` (the machine's own host
/// names). Only values of three or more characters count.
#[must_use]
pub fn known_values(config: &Config, extra: &[String]) -> Vec<String> {
    let mut known = Vec::new();
    for setting in SCHEMA {
        let Some(value) = config.text(setting.key).filter(|v| v.chars().count() >= 3) else {
            continue;
        };
        match setting.ty {
            Type::Hostname | Type::Email | Type::MatrixRoom | Type::Username => {
                known.push(value.to_owned());
            }
            Type::Url => {
                known.push(value.to_owned());
                let rest = value.split_once("://").map_or(value, |(_, rest)| rest);
                let host = rest.split(['/', ':']).next().unwrap_or("");
                if host.chars().count() >= 3 {
                    known.push(host.to_owned());
                }
            }
            Type::String if setting.key.starts_with("USER_") => known.push(value.to_owned()),
            _ => {}
        }
    }
    known.extend(extra.iter().filter(|v| v.chars().count() >= 5).cloned());
    known
}

const fn type_word(ty: Type) -> &'static str {
    match ty {
        Type::Hostname => "hostname",
        Type::Email => "email",
        Type::Path => "path",
        Type::Mount | Type::MountOrOff => "mount",
        Type::MatrixRoom => "matrix-room",
        Type::Url => "url",
        Type::Username => "username",
        Type::Integer => "integer",
        Type::YesNo => "yesno",
        Type::String => "string",
        Type::Secret => "secret",
        Type::Roles => "roles",
        Type::Paths => "paths",
    }
}

/// Which settings are set; values are never shown, except plain numbers.
#[must_use]
pub fn config_section(config: &Config) -> String {
    let mut text = String::new();
    for setting in SCHEMA {
        let set = match setting.ty {
            Type::Integer => config.integer(setting.key).is_some(),
            Type::YesNo => config.flag(setting.key).is_some(),
            Type::Roles => !config.roles().is_empty(),
            Type::Paths => !config.paths(setting.key).is_empty(),
            _ => config.text(setting.key).is_some_and(|v| !v.is_empty()),
        };
        let kind = if setting.kind == Kind::Secret {
            "secret"
        } else {
            "local"
        };
        let required = if setting.service_only() && setting.required {
            "required for service-node"
        } else if setting.required {
            "required"
        } else {
            "optional"
        };
        let _ = match (set, setting.ty) {
            (false, _) => writeln!(text, "unset  {} ({kind}, {required})", setting.key),
            (true, Type::Integer) => writeln!(
                text,
                "set    {} = {}",
                setting.key,
                config.integer(setting.key).unwrap_or(0)
            ),
            (true, Type::Roles) => writeln!(text, "set    {} = {}", setting.key, config.roles()),
            (true, ty) => writeln!(text, "set    {} ({})", setting.key, type_word(ty)),
        };
    }
    text
}

/// What a read-only tool says, like `diagnose_run`: output and error
/// output together, a note if it did not end cleanly.
#[must_use]
pub fn tool(runner: &dyn Runner, program: &str, args: &[&str]) -> String {
    let mut command = Command::new(program, args, TOOL_LIMIT);
    command.kill_after = TOOL_KILL_AFTER;
    match runner.run(&command) {
        Ok(output) if output.success() => output.combined(),
        Ok(output) => format!(
            "{}\n[{program} exited with status {}]",
            output.combined().trim_end_matches('\n'),
            output.status_number()
        ),
        Err(_) => format!("[{program} exited with status 127]"),
    }
}

fn trimmed(text: &str) -> &str {
    text.trim_end_matches('\n')
}

/// Facts of the machine for the overview.
#[must_use]
pub fn overview_section(runner: &dyn Runner, paths: &Paths, now: i64, version: &str) -> String {
    let os = fs::read_to_string(paths.root().join("etc/os-release"))
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|l| l.strip_prefix("PRETTY_NAME="))
                .map(|v| v.trim_matches(['"', '\'']).to_owned())
        })
        .unwrap_or_else(|| "unknown".to_owned());
    let created = jiff::Timestamp::from_second(now)
        .map(|t| t.strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_default();
    let kernel = trimmed(&tool(runner, "uname", &["-r"])).to_owned();
    let mut text = format!(
        "axiom: {version}\ncreated: {created}\nos: {os}\nkernel: {kernel}\nuptime: {}\n",
        trimmed(&tool(runner, "uptime", &["-p"]))
    );
    if let Some(id) = crate::reboot::boot_id(paths) {
        let _ = writeln!(text, "boot-id: {}", id.chars().take(8).collect::<String>());
    }
    text
}

fn incident_files(paths: &Paths) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(paths.state_dir()) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(std::result::Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with("incident-") && name.as_bytes().ends_with(b".txt")
        })
        .map(|e| e.path())
        .collect();
    files.sort();
    files
}

/// The number of incident files and the start of the newest three, redacted
/// by `redact` before they are shortened.
#[must_use]
pub fn incidents_section(paths: &Paths, redact: &dyn Fn(&str) -> String) -> String {
    let files = incident_files(paths);
    let mut text = format!("{} incident file(s) in total\n", files.len());
    for file in files.iter().rev().take(INCIDENT_FILES) {
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned());
        let _ = writeln!(text, "--- {}", name.unwrap_or_default());
        let bytes = fs::read(file).unwrap_or_default();
        // Redact the whole file first, then cut: a secret that straddles the
        // cut would otherwise stay half visible (V-066).
        let redacted = redact(&String::from_utf8_lossy(&bytes));
        text.extend(redacted.chars().take(INCIDENT_BYTES));
        text.push('\n');
    }
    text
}

/// Load, memory, disks, block devices, RAID and failed units.
#[must_use]
pub fn system_section(runner: &dyn Runner, paths: &Paths) -> String {
    let mut text = String::new();
    let mut part = |title: &str, body: &str| {
        let _ = writeln!(text, "--- {title}\n{}", trimmed(body));
    };
    let read = |relative: &str| {
        fs::read_to_string(paths.proc_dir().join(relative))
            .unwrap_or_else(|_| "[cat exited with status 1]".to_owned())
    };
    part("load", &read("loadavg"));
    part("memory (MiB)", &tool(runner, "free", &["-m"]));
    let skip = [
        "-x", "tmpfs", "-x", "devtmpfs", "-x", "squashfs", "-x", "overlay",
    ];
    part(
        "disk space",
        &tool(runner, "df", &[&["-hT"][..], &skip].concat()),
    );
    part(
        "inodes",
        &tool(runner, "df", &[&["-i"][..], &skip].concat()),
    );
    part(
        "block devices",
        &tool(runner, "lsblk", &["-o", "NAME,SIZE,FSTYPE,MOUNTPOINT"]),
    );
    part(
        "failed systemd units",
        &tool(
            runner,
            "systemctl",
            &["--failed", "--no-legend", "--no-pager"],
        ),
    );
    text
}

/// The kernel messages of the last `minutes` minutes that can explain a
/// crash (segfault, memory, disk, USB); a note if there are none or the log
/// cannot be read (offsite evidence, V-113).
pub(crate) fn kernel_excerpt_since(env: &crate::job::Env<'_>, minutes: u64) -> String {
    let since = format!("-{minutes}min");
    let command = Command::new(
        "journalctl",
        &["-k", "--no-pager", "--since", &since],
        Duration::from_secs(30),
    );
    let Ok(out) = env.runner.run(&command) else {
        return "the kernel log could not be read".to_owned();
    };
    let wanted = [
        "segfault",
        "general protection",
        "oom",
        "out of memory",
        "killed process",
        "i/o error",
        "blk_update_request",
        "uas",
        "usb",
        "reset",
        "btrfs",
        "ext4",
    ];
    let lines: Vec<&str> = out
        .stdout
        .lines()
        .filter(|line| {
            let lower = line.to_ascii_lowercase();
            wanted.iter().any(|word| lower.contains(word))
        })
        .collect();
    if lines.is_empty() {
        return format!("no matching kernel messages in the last {minutes} minutes");
    }
    let skip = lines.len().saturating_sub(40);
    lines[skip..].join("\n")
}

/// Docker server version and the containers.
#[must_use]
pub fn docker_section(runner: &dyn Runner, has_docker: bool) -> String {
    if !has_docker {
        return "docker is not installed\n".to_owned();
    }
    let version = tool(
        runner,
        "docker",
        &["version", "--format", "{{.Server.Version}}"],
    );
    let containers = tool(
        runner,
        "docker",
        &["ps", "-a", "--format", "{{.Names}} {{.State}} {{.Status}}"],
    );
    format!(
        "server version: {}\n--- containers (name, state, status)\n{}\n",
        trimmed(&version),
        trimmed(&containers)
    )
}

fn last_lines<'a>(lines: impl Iterator<Item = &'a str>, count: usize) -> Vec<&'a str> {
    let all: Vec<&str> = lines.collect();
    all[all.len().saturating_sub(count)..].to_vec()
}

/// The newest warnings and errors and the newest lines of the log.
#[must_use]
pub fn log_section(paths: &Paths) -> String {
    let file = paths.log_file();
    if !fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file()) {
        return "no log file\n".to_owned();
    }
    let text = fs::read(&file)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let mut out = String::from("--- newest warnings and errors\n");
    let flagged = text
        .lines()
        .filter(|l| l.contains(" WARN ") || l.contains(" ERROR "));
    for line in last_lines(flagged, LOG_LINES) {
        let _ = writeln!(out, "{line}");
    }
    out.push_str("--- newest log lines\n");
    for line in last_lines(text.lines(), LOG_LINES) {
        let _ = writeln!(out, "{line}");
    }
    out
}

/// Cuts `text` to `limit` characters, with a note that says so.
fn cut(text: &str, limit: usize, note: &str) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let kept: String = text.chars().take(limit).collect();
    format!("{kept}\n[... cut: {note}]")
}

/// Puts the sections together: each is redacted first, then shortened;
/// the whole is shortened last.
#[must_use]
pub fn assemble(sections: &[Section], secrets: &Redactor, known: &[String]) -> String {
    let mut contents = String::new();
    let mut body = String::new();
    for section in sections {
        let redacted = redact(trimmed(&section.text), secrets, known);
        let text = cut(
            &redacted,
            section.limit,
            &format!("this section is limited to {} bytes", section.limit),
        );
        let _ = write!(
            body,
            "\n=== {} ===\n{}\n",
            section.title,
            if text.is_empty() {
                "(nothing to show)"
            } else {
                &text
            }
        );
        let _ = writeln!(contents, "  - {}", section.title);
    }
    let header = format!(
        "AXIOM diagnostic export (redacted)\nSections:\n{contents}\n\
Redacted: configured secrets, passwords and tokens, e-mail addresses, IPv4/IPv6 and MAC addresses,\n\
host names, user names, Matrix rooms and users, UUIDs, long token-like strings.\n\
Left out: configuration values, credential files, environment values, full tool output.\n\
Raw state, logs and incident files stay protected on the host.\n"
    );
    cut(
        &format!("{header}{body}"),
        MAX_CHARS,
        "the export is limited to 40 KB",
    )
}

/// Writes the export (0600, atomically) and removes all but the newest
/// [`KEEP`]. Returns the path and the size.
///
/// # Errors
/// If the directory or the file cannot be written.
pub fn store(paths: &Paths, logger: &Logger, now: i64, body: &str) -> Result<(PathBuf, usize)> {
    let dir = directory(paths);
    fsutil::create_private_dir(&dir)?;
    let stamp = jiff::Timestamp::from_second(now)
        .map(|t| t.strftime("%Y%m%dT%H%M%SZ").to_string())
        .map_err(|e| Error::failure(format!("Cannot format the time: {e}.")))?;
    let file = dir.join(format!("diagnose-{stamp}-{}.txt", std::process::id()));
    let mut data = body.to_owned();
    data.push('\n');
    fsutil::write_atomic(&file, data.as_bytes(), 0o600).map_err(|e| {
        Error::failure(format!(
            "Cannot store the diagnostic export: {}.",
            e.message()
        ))
    })?;
    prune(&dir, logger);
    Ok((file, data.len()))
}

fn prune(dir: &Path, logger: &Logger) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .filter_map(std::result::Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with("diagnose-") && name.as_bytes().ends_with(b".txt")
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    files.sort_by(|a, b| b.cmp(a));
    for (_, old) in files.into_iter().skip(KEEP) {
        if fs::remove_file(&old).is_err() {
            logger.warn(&format!("Cannot remove the old export {}.", old.display()));
        }
    }
}

#[cfg(test)]
mod tests;
