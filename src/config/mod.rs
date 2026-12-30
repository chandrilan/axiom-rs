//! Configuration: `config.toml` and `secrets.toml`, validated against the
//! schema (see `docs/proposals.md`, V-002).
//!
//! Keys keep their names (`HOSTNAME`, `MATRIX_TOKEN`, …). Integers are TOML
//! integers, `yesno` settings are TOML booleans, everything else is a string.
//! An optional setting may be absent or an empty string; both mean "unset".

pub mod parse;
mod schema;
mod validate;

pub use schema::{
    CONFIG_VERSION, Kind, RANGES, SCHEMA, Scope, Setting, Type, find, missing_channel, range,
};
pub use validate::check_text;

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
    /// The role names of `ROLES`, or the paths of a list setting.
    List(Vec<String>),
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
        // The roles come first: they decide which settings are required.
        let roles = roles_of(local.get("ROLES"));
        for setting in SCHEMA {
            let table = if setting.kind == Kind::Local {
                local
            } else {
                secret
            };
            match check_setting(setting, table.get(setting.key), roles.as_ref().ok()) {
                Ok(Some(value)) => {
                    config.values.insert(setting.key.to_owned(), value);
                }
                Ok(None) => {}
                Err(reason) => problems.push(format!("{}: {reason}", setting.key)),
            }
        }
        problems.extend(missing_channel(|key| {
            let raw = local.get(key).or_else(|| secret.get(key));
            raw.is_some_and(|raw| raw.as_str() != Some(""))
        }));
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

    /// An integer setting inside its range (V-260), if set.
    ///
    /// # Errors
    /// Configuration error (exit 3) naming the range.
    pub fn ranged(&self, key: &str) -> Result<Option<u64>> {
        let (low, high) = range(key);
        match self.integer(key) {
            Some(value) if !(low..=high).contains(&value) => Err(Error::config(format!(
                "{key} must be between {low} and {high}."
            ))),
            found => Ok(found),
        }
    }

    /// Every number outside its range, as `config validate` and `check` say
    /// it. Loading does not fail over them: the monitor must keep running
    /// with its defaults.
    #[must_use]
    pub fn out_of_range(&self) -> Vec<String> {
        RANGES
            .iter()
            .filter_map(|(key, _, _)| self.ranged(key).err())
            .map(|error| error.message().to_owned())
            .collect()
    }

    /// Settings whose address sends a token or a message in clear text to
    /// another machine.
    #[must_use]
    pub fn plain_urls(&self) -> Vec<&'static str> {
        ["MATRIX_URL", "NTFY_URL", "HEARTBEAT_URL"]
            .into_iter()
            .filter(|key| {
                let Some(rest) = self.text(key).and_then(|v| v.strip_prefix("http://")) else {
                    return false;
                };
                !["localhost", "127.", "[::1]"]
                    .iter()
                    .any(|own| rest.starts_with(own))
            })
            .collect()
    }

    /// A yes/no setting, if set.
    #[must_use]
    pub fn flag(&self, key: &str) -> Option<bool> {
        match self.values.get(key) {
            Some(Value::Bool(b)) => Some(*b),
            _ => None,
        }
    }

    /// The entries of a list of paths; empty if unset.
    #[must_use]
    pub fn paths(&self, key: &str) -> &[String] {
        match self.values.get(key) {
            Some(Value::List(entries)) => entries,
            _ => &[],
        }
    }

    /// `AIO_ENABLED` (V-298): whether this machine runs Nextcloud AIO; yes
    /// unless switched off.
    #[must_use]
    pub fn aio_enabled(&self) -> bool {
        self.flag("AIO_ENABLED") != Some(false)
    }

    /// `AIO_OWN_BACKUP` (V-411): AXIOM backs up AIO itself instead of
    /// AIO's daily backup; off unless switched on.
    #[must_use]
    pub fn aio_own_backup(&self) -> bool {
        self.aio_enabled() && self.flag("AIO_OWN_BACKUP") == Some(true)
    }

    /// The roles of this machine (empty if `ROLES` is missing, which only a
    /// test configuration can be: a real one is rejected by `load`).
    #[must_use]
    pub fn roles(&self) -> crate::roles::Roles {
        match self.values.get("ROLES") {
            Some(Value::List(names)) => crate::roles::Roles::of(
                &names
                    .iter()
                    .filter_map(|name| crate::roles::Role::parse(name))
                    .collect::<Vec<_>>(),
            ),
            _ => crate::roles::Roles::default(),
        }
    }

    /// Keys that are not in the schema (ignored, but worth a warning).
    #[must_use]
    pub fn unknown_keys(&self) -> &[(Kind, String)] {
        &self.unknown
    }
}

/// The tables of `config.toml` that hold the lists (`scripts`, `backup`, `compose`,
/// `service`, `healthcheck`, `monitor`, `updates`, `web`).
const LIST_TABLES: [&str; 8] = [
    "scripts",
    "backup",
    "healthcheck",
    "compose",
    "service",
    "monitor",
    "updates",
    "web",
];

fn file_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Local => "config.toml",
        Kind::Secret => "secrets.toml",
    }
}

/// The roles written in `ROLES`, or the reason they are unusable.
fn roles_of(raw: Option<&toml::Value>) -> std::result::Result<crate::roles::Roles, String> {
    let Some(toml::Value::Array(items)) = raw else {
        return Err("must be a list of roles, for example [\"service-node\"]".to_owned());
    };
    let mut found = Vec::new();
    for item in items {
        let role = item
            .as_str()
            .and_then(crate::roles::Role::parse)
            .ok_or_else(|| {
                let known: Vec<_> = crate::roles::Role::ALL.map(crate::roles::Role::name).into();
                format!("unknown role; allowed: {}", known.join(", "))
            })?;
        if found.contains(&role) {
            return Err(format!("{} is listed twice", role.name()));
        }
        found.push(role);
    }
    if found.is_empty() {
        return Err(
            "is required but empty: name at least one role (service-node, storage-node)".to_owned(),
        );
    }
    Ok(crate::roles::Roles::of(&found))
}

/// A list of paths; unset, `""` and `[]` mean none.
fn paths_of(raw: Option<&toml::Value>) -> std::result::Result<Option<Value>, String> {
    let items = match raw {
        None => return Ok(None),
        Some(toml::Value::String(text)) if text.is_empty() => return Ok(None),
        Some(toml::Value::Array(items)) => items,
        Some(_) => return Err("must be a list of paths, for example [\"/srv/photos\"]".to_owned()),
    };
    let mut found: Vec<String> = Vec::new();
    for item in items {
        let path = item
            .as_str()
            .filter(|p| validate::check_text(Type::Mount, p).is_ok())
            .ok_or("every entry must be an absolute path without spaces, not \"/\"")?;
        if found.iter().any(|f| f == path) {
            return Err("a path is listed twice".to_owned());
        }
        found.push(path.to_owned());
    }
    Ok(Some(Value::List(found)))
}

fn check_setting(
    setting: &Setting,
    raw: Option<&toml::Value>,
    roles: Option<&crate::roles::Roles>,
) -> std::result::Result<Option<Value>, String> {
    if setting.ty == Type::Roles {
        return roles_of(raw).map(|_| {
            let names = raw
                .and_then(toml::Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            Some(Value::List(names))
        });
    }
    if setting.ty == Type::Paths {
        return paths_of(raw);
    }
    let empty = match raw {
        None => true,
        Some(toml::Value::String(text)) => text.is_empty(),
        Some(_) => false,
    };
    if empty {
        // Without usable roles every required setting counts as required:
        // the roles problem is reported anyway.
        let needed = roles.map_or(setting.required, |roles| setting.needed_for(*roles));
        return if needed {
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
        // V-661: in quotes the meaning is just as clear.
        (Type::YesNo, toml::Value::String(text)) if text == "true" || text == "false" => {
            Ok(Some(Value::Bool(text == "true")))
        }
        (Type::Integer, toml::Value::String(text))
            if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) =>
        {
            text.parse()
                .map(|n| Some(Value::Integer(n)))
                .map_err(|_| "must be an integer".to_owned())
        }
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
    parse::table(&text).map_err(|err| Error::config(format!("{}: {err}", path.display())))
}

#[cfg(test)]
mod tests;
