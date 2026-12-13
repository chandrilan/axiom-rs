//! `axiom config migrate` (V-002, V-026): turns the old files of
//! `/etc/axiom` (`config.conf`, `secrets.conf`, the four `*.list` files and
//! `monitor.list`) into `config.toml` and `secrets.toml`. All or nothing:
//! the new files are built and validated first, then written, and only then
//! are the old files moved to `pre-toml/` (the backup).

use crate::config::{Config, Kind, SCHEMA, Type};
use crate::error::{Error, Result};
use crate::fsutil;
use crate::lists::{self, List};
use crate::log::Logger;
use crate::monitor::MonitorList;
use crate::paths::Paths;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

/// Name of the backup directory below the configuration directory.
pub const BACKUP_DIR: &str = "pre-toml";

/// Reads the old `KEY=VALUE` syntax.
///
/// # Errors
/// The first syntax problem, with its line number.
pub fn parse_conf(text: &str) -> std::result::Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    for (index, line) in text.split('\n').enumerate() {
        let number = index + 1;
        if index + 1 == text.split('\n').count() && line.is_empty() {
            break;
        }
        if line.contains('\r') {
            return Err(format!("line {number}: carriage return"));
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("line {number}: missing '='"));
        };
        let mut chars = key.chars();
        let valid_key = chars.next().is_some_and(|c| c.is_ascii_uppercase())
            && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
        if !valid_key {
            return Err(format!("line {number}: invalid key"));
        }
        let value = if let Some(inner) = value.strip_prefix('"') {
            inner
                .strip_suffix('"')
                .ok_or_else(|| format!("line {number}: unbalanced quotes"))?
        } else if value.contains('"') {
            return Err(format!("line {number}: unbalanced quotes"));
        } else if value != value.trim() {
            return Err(format!("line {number}: leading or trailing space"));
        } else {
            value
        };
        if map.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err(format!("line {number}: duplicate key {key}"));
        }
    }
    Ok(map)
}

fn array_lines(items: &[String]) -> String {
    let mut text = String::new();
    for item in items {
        let _ = writeln!(text, "    {},", quoted(item));
    }
    text
}

fn quoted(text: &str) -> String {
    toml::Value::String(text.to_owned()).to_string()
}

/// One setting as a TOML line according to its type; `None` if the old
/// value does not fit the type.
fn setting_line(key: &str, ty: Type, raw: &str) -> Option<String> {
    if ty == Type::Roles {
        // The Bash version only knew the server; a Pi is set up by hand.
        return Some(format!("{key} = [\"service-node\"]"));
    }
    if raw.is_empty() {
        return Some(format!("{key} = \"\""));
    }
    match ty {
        Type::Integer => raw
            .bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| raw.parse::<u64>().ok())
            .flatten()
            .map(|n| format!("{key} = {n}")),
        Type::YesNo => match raw {
            "yes" => Some(format!("{key} = true")),
            "no" => Some(format!("{key} = false")),
            _ => None,
        },
        _ => Some(format!("{key} = {}", quoted(raw))),
    }
}

/// The settings of one kind in schema order. Returns the text and the keys
/// whose values could not be converted.
fn render_settings(kind: Kind, values: &BTreeMap<String, String>) -> (String, Vec<String>) {
    let mut text = String::new();
    let mut bad = Vec::new();
    for setting in SCHEMA.iter().filter(|s| s.kind == kind) {
        let raw = values.get(setting.key).map_or("", String::as_str);
        match setting_line(setting.key, setting.ty, raw) {
            Some(line) => {
                let _ = writeln!(text, "{line}");
            }
            None => bad.push(setting.key.to_owned()),
        }
    }
    (text, bad)
}

/// `[backup]`, `[healthcheck]` and the `[[compose]]` tables.
#[must_use]
pub fn render_lists(
    backup: &[String],
    managed: &[String],
    database: &[String],
    urls: &[String],
) -> String {
    let array = |items: &[String]| array_lines(items);
    let mut text = format!("[backup]\ntargets = [\n{}]\n\n", array(backup));
    let _ = write!(text, "[healthcheck]\nurls = [\n{}]\n", array(urls));
    for file in managed {
        let _ = write!(text, "\n[[compose]]\nfile = {}\n", quoted(file));
        if database.contains(file) {
            text.push_str("database = true\n");
        }
    }
    text
}

/// The `[monitor]` tables of a parsed old monitor list.
#[must_use]
pub fn render_monitor(list: &MonitorList) -> String {
    let array = |items: &[String]| array_lines(items);
    let mut text = String::from("[monitor]\n");
    if !list.containers.is_empty() {
        let _ = writeln!(text, "containers = [\n{}]", array(&list.containers));
    }
    if !list.services.is_empty() {
        let _ = writeln!(text, "services = [\n{}]", array(&list.services));
    }
    if let Some(pattern) = &list.ignore_containers {
        let _ = writeln!(text, "ignore_container = {}", quoted(pattern.as_str()));
    }
    for entry in &list.http {
        let _ = write!(
            text,
            "\n[[monitor.http]]\nname = {}\nurl = {}\ncodes = [{}]\n",
            quoted(&entry.name),
            quoted(&entry.url),
            entry.codes.join(", ")
        );
        if let Some(pattern) = &entry.pattern {
            let _ = writeln!(text, "pattern = {}", quoted(pattern.as_str()));
        }
    }
    text
}

fn read_legacy(path: &Path) -> Result<String> {
    let regular = fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file());
    if !regular {
        return Err(Error::config(format!(
            "{} is missing or is not a regular file.",
            path.display()
        )));
    }
    fs::read_to_string(path)
        .map_err(|e| Error::config(format!("cannot read {}: {e}", path.display())))
}

/// Runs the migration.
#[allow(clippy::too_many_lines)]
///
/// # Errors
/// Configuration error (exit 3) if `config.toml` exists already, an old file
/// is missing or invalid, or the result does not validate; a failure to
/// write is an ordinary failure.
pub fn run(paths: &Paths, logger: &Logger) -> Result<()> {
    let dir = paths.config_dir();
    // Files that `setup` created from the empty template do not count.
    let fresh = |name: &str, kind: Kind| {
        std::fs::read_to_string(dir.join(name))
            .is_ok_and(|text| crate::setup::synced(kind, None).is_ok_and(|(t, _)| t == text))
    };
    let taken = |name: &str, kind: Kind| dir.join(name).exists() && !fresh(name, kind);
    if taken("config.toml", Kind::Local) || taken("secrets.toml", Kind::Secret) {
        return Err(Error::config(format!(
            "{} already has config.toml or secrets.toml; nothing to migrate.",
            dir.display()
        )));
    }
    let parse = |name: &str| -> Result<BTreeMap<String, String>> {
        let path = dir.join(name);
        parse_conf(&read_legacy(&path)?)
            .map_err(|why| Error::config(format!("{}: {why}", path.display())))
    };
    let local = parse("config.conf")?;
    let secret = parse("secrets.conf")?;
    let mut migrated = vec!["config.conf".to_owned(), "secrets.conf".to_owned()];

    let (mut config_text, bad_local) = render_settings(Kind::Local, &local);
    let (secret_text, bad_secret) = render_settings(Kind::Secret, &secret);
    let bad: Vec<String> = bad_local.into_iter().chain(bad_secret).collect();
    if !bad.is_empty() {
        return Err(Error::config(format!(
            "These settings do not fit their type: {} (names only; fix the old file and run again).",
            bad.join(", ")
        )));
    }
    for (kind, values) in [(Kind::Local, &local), (Kind::Secret, &secret)] {
        for key in values.keys().filter(|k| {
            SCHEMA
                .iter()
                .find(|s| s.key == k.as_str())
                .is_none_or(|s| s.kind != kind)
        }) {
            logger.warn(&format!(
                "{key} is not a setting of this file and is not migrated."
            ));
        }
    }

    let mut list_of = |list: List| -> Result<Vec<String>> {
        let name = list.file_name();
        migrated.push(name.to_owned());
        lists::load(paths.root(), &dir.join(name), list.kind(), false)
    };
    let backup = list_of(List::BackupTargets)?;
    let managed = list_of(List::ManagedCompose)?;
    let database = list_of(List::DatabaseCompose)?;
    let urls = list_of(List::HealthcheckUrls)?;
    if let Some(missing) = database.iter().find(|d| !managed.contains(d)) {
        return Err(Error::config(format!(
            "database-compose.list names {missing}, which managed-compose.list does not."
        )));
    }
    config_text.push('\n');
    config_text.push_str(&render_lists(&backup, &managed, &database, &urls));

    let monitor_path = dir.join("monitor.list");
    if monitor_path.exists() {
        migrated.push("monitor.list".to_owned());
        let monitor = MonitorList::load(&monitor_path);
        if let Some(problem) = &monitor.problem {
            logger.warn(&format!(
                "monitor.list: {problem}; the entries that were valid are migrated."
            ));
        }
        config_text.push('\n');
        config_text.push_str(&render_monitor(&monitor));
    }

    let header = "# AXIOM configuration (migrated from config.conf and the lists).\n";
    let config_text = format!("{header}{config_text}");
    let secret_text = format!("# AXIOM secrets (migrated from secrets.conf).\n{secret_text}");

    // Everything must validate before a file is written.
    let local_table: toml::Table = config_text.parse().map_err(|e: toml::de::Error| {
        Error::failure(format!("generated config.toml is invalid: {}", e.message()))
    })?;
    let secret_table: toml::Table = secret_text.parse().map_err(|e: toml::de::Error| {
        Error::failure(format!(
            "generated secrets.toml is invalid: {}",
            e.message()
        ))
    })?;
    Config::from_tables(&local_table, &secret_table).map_err(|e| {
        Error::config(format!(
            "The migrated configuration would not validate; nothing was changed. {}",
            e.message()
        ))
    })?;
    for list in List::ALL {
        lists::from_table(&local_table, "config.toml", paths.root(), list, false)?;
    }

    fsutil::write_atomic(&dir.join("config.toml"), config_text.as_bytes(), 0o600)?;
    fsutil::write_atomic(&dir.join("secrets.toml"), secret_text.as_bytes(), 0o600)?;
    let backup_dir = dir.join(BACKUP_DIR);
    fsutil::create_private_dir(&backup_dir)?;
    for (index, name) in migrated.iter().enumerate() {
        let from = dir.join(name);
        if let Err(e) = fs::rename(&from, backup_dir.join(name)) {
            // Back to the state before: a half-migrated directory would
            // make every later run refuse because the new files exist.
            for moved in &migrated[..index] {
                let _ = fs::rename(backup_dir.join(moved), dir.join(moved));
            }
            let _ = fs::remove_file(dir.join("config.toml"));
            let _ = fs::remove_file(dir.join("secrets.toml"));
            return Err(Error::failure(format!(
                "cannot move {} to {}: {e}; nothing was changed.",
                from.display(),
                BACKUP_DIR
            )));
        }
    }
    logger.info(&format!(
        "Configuration migrated to config.toml and secrets.toml; the old files are in {}.",
        backup_dir.display()
    ));
    Ok(())
}

#[cfg(test)]
mod tests;
