//! Configuration: `config.toml` and `secrets.toml`, validated against the
//! schema (see `docs/proposals.md`, V-002).
//!
//! Keys keep their names (`HOSTNAME`, `MATRIX_TOKEN`, …). Integers are TOML
//! integers, `yesno` settings are TOML booleans, everything else is a string.
//! An optional setting may be absent or an empty string; both mean "unset".

mod schema;
mod validate;

pub use schema::{CONFIG_VERSION, Kind, SCHEMA, Setting, Type, find};

use crate::error::{Error, Result};
use crate::fsutil::{self, OwnerCheck};
use crate::paths::Paths;
use crate::redact::Redactor;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// A validated setting value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Text(String),
    Integer(u64),
    Bool(bool),
}

/// The loaded and validated configuration.
#[derive(Clone, Debug, Default)]
pub struct Config {
    values: BTreeMap<String, Value>,
    unknown: Vec<(Kind, String)>,
}

impl Config {
    /// Loads both files below the config directory of `paths`, validates
    /// them and registers all secrets with `redactor`.
    ///
    /// All problems are collected and reported together (names only, never
    /// values).
    ///
    /// # Errors
    /// Configuration error (exit 3) if a file is missing, has unsafe
    /// permissions, cannot be parsed, or any setting is invalid.
    pub fn load(paths: &Paths, owner: OwnerCheck, redactor: &Redactor) -> Result<Self> {
        let dir = paths.config_dir();
        if !dir.is_dir() {
            return Err(Error::config(format!(
                "{} does not exist; run 'axiom setup' first",
                dir.display()
            )));
        }
        fsutil::check_not_writable_by_others(&dir, owner)?;
        let local = read_table(&dir.join("config.toml"), owner)?;
        let secret = read_table(&dir.join("secrets.toml"), owner)?;
        let config = Self::from_tables(&local, &secret)?;
        for (key, value) in &config.values {
            if find(key).is_some_and(|s| s.kind == Kind::Secret)
                && let Value::Text(text) = value
            {
                redactor.register(text);
            }
        }
        Ok(config)
    }

    /// Validates already parsed tables (used by `load` and by tests).
    ///
    /// # Errors
    /// Configuration error listing every problem found.
    pub fn from_tables(local: &toml::Table, secret: &toml::Table) -> Result<Self> {
        let mut config = Self::default();
        let mut problems = Vec::new();
        for (kind, table) in [(Kind::Local, local), (Kind::Secret, secret)] {
            for key in table.keys() {
                match find(key) {
                    // The list tables of `config.toml` are not settings.
                    None if kind == Kind::Local && LIST_TABLES.contains(&key.as_str()) => {}
                    None => config.unknown.push((kind, key.clone())),
                    Some(setting) if setting.kind != kind => problems.push(format!(
                        "{key}: belongs in {}, not in {}",
                        file_name(setting.kind),
                        file_name(kind)
                    )),
                    Some(_) => {}
                }
            }
        }
        for setting in SCHEMA {
            let table = if setting.kind == Kind::Local {
                local
            } else {
                secret
            };
            match check_setting(setting, table.get(setting.key)) {
                Ok(Some(value)) => {
                    config.values.insert(setting.key.to_owned(), value);
                }
                Ok(None) => {}
                Err(reason) => problems.push(format!("{}: {reason}", setting.key)),
            }
        }
        for setting in SCHEMA.iter().filter(|s| s.kind == Kind::Secret) {
            // A secret under six characters is never hidden in logs (V-041).
            if let Some(Value::Text(text)) = config.values.get(setting.key)
                && text.chars().count() < crate::redact::MIN_SECRET_LEN
            {
                problems.push(format!(
                    "{}: a secret needs at least {} characters (shorter ones cannot be hidden in logs)",
                    setting.key,
                    crate::redact::MIN_SECRET_LEN
                ));
            }
        }
        if let Some(Value::Integer(version)) = config.values.get("CONFIG_VERSION")
            && i64::try_from(*version).ok() != Some(CONFIG_VERSION)
        {
            problems.push(format!("CONFIG_VERSION: expected {CONFIG_VERSION}"));
        }
        if problems.is_empty() {
            Ok(config)
        } else {
            Err(Error::config(format!(
                "Configuration is invalid ({} problem(s)):\n  {}",
                problems.len(),
                problems.join("\n  ")
            )))
        }
    }

    /// A configuration with exactly these values and no validation (tests
    /// of code that only reads a few settings).
    #[cfg(test)]
    pub(crate) fn with_values(pairs: Vec<(&str, Value)>) -> Self {
        Self {
            values: pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
            unknown: Vec::new(),
        }
    }

    /// A text setting, if set.
    #[must_use]
    pub fn text(&self, key: &str) -> Option<&str> {
        match self.values.get(key) {
            Some(Value::Text(text)) => Some(text),
            _ => None,
        }
    }

    /// An integer setting, if set.
    #[must_use]
    pub fn integer(&self, key: &str) -> Option<u64> {
        match self.values.get(key) {
            Some(Value::Integer(n)) => Some(*n),
            _ => None,
        }
    }

    /// A yes/no setting, if set.
    #[must_use]
    pub fn flag(&self, key: &str) -> Option<bool> {
        match self.values.get(key) {
            Some(Value::Bool(b)) => Some(*b),
            _ => None,
        }
    }

    /// Keys that are not in the schema (ignored, but worth a warning).
    #[must_use]
    pub fn unknown_keys(&self) -> &[(Kind, String)] {
        &self.unknown
    }
}

/// The tables of `config.toml` that hold the lists (`lists`, `monitor`).
const LIST_TABLES: [&str; 4] = ["backup", "healthcheck", "compose", "monitor"];

fn file_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Local => "config.toml",
        Kind::Secret => "secrets.toml",
    }
}

fn check_setting(
    setting: &Setting,
    raw: Option<&toml::Value>,
) -> std::result::Result<Option<Value>, String> {
    let empty = match raw {
        None => true,
        Some(toml::Value::String(text)) => text.is_empty(),
        Some(_) => false,
    };
    if empty {
        return if setting.required {
            Err("is required but empty".to_owned())
        } else {
            Ok(None)
        };
    }
    let raw = raw.expect("non-empty implies present");
    match (setting.ty, raw) {
        (Type::Integer, toml::Value::Integer(n)) => u64::try_from(*n)
            .map(|n| Some(Value::Integer(n)))
            .map_err(|_| "must not be negative".to_owned()),
        (Type::YesNo, toml::Value::Boolean(b)) => Ok(Some(Value::Bool(*b))),
        (Type::Integer, _) => Err("must be an integer".to_owned()),
        (Type::YesNo, _) => Err("must be true or false".to_owned()),
        (ty, toml::Value::String(text)) => validate::check_text(ty, text)
            .map(|()| Some(Value::Text(text.clone())))
            .map_err(str::to_owned),
        (_, _) => Err("must be a string".to_owned()),
    }
}

fn read_table(path: &Path, owner: OwnerCheck) -> Result<toml::Table> {
    if !path.exists() {
        return Err(Error::config(format!(
            "{} is missing; run 'axiom setup' or 'axiom config sync'",
            path.display()
        )));
    }
    fsutil::check_private(path, owner)?;
    let meta = fs::symlink_metadata(path)?;
    if !meta.file_type().is_file() {
        return Err(Error::config(format!(
            "{} must be a regular file",
            path.display()
        )));
    }
    let text = fs::read_to_string(path)
        .map_err(|err| Error::config(format!("cannot read {}: {err}", path.display())))?;
    text.parse::<toml::Table>()
        .map_err(|err| Error::config(format!("{}: {}", path.display(), err.message())))
}

#[cfg(test)]
mod tests;
