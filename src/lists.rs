//! The versioned lists: backup targets, managed Compose files and
//! health-check URLs. They live in `config.toml` (V-026): `backup.targets`,
//! `healthcheck.urls` and `[[compose]]` tables with `file`. The old `*.list`
//! format is only read by `config migrate`. The flag `database = true` of
//! earlier versions is still read and ignored (V-094).

use crate::error::{Error, Result};
use crate::log::Logger;
use crate::paths::Paths;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

/// What the entries of a list are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Absolute paths that Borg saves.
    Backup,
    /// Absolute paths of Compose files (`.yml`/`.yaml`).
    Compose,
    /// `http(s)` URLs without credentials.
    Url,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Self::Backup => "backup",
            Self::Compose => "compose",
            Self::Url => "url",
        }
    }
}

/// The three lists with their file names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    BackupTargets,
    ManagedCompose,
    HealthcheckUrls,
}

impl List {
    /// All lists in the order `lists validate` checks them.
    pub const ALL: [Self; 3] = [
        Self::BackupTargets,
        Self::ManagedCompose,
        Self::HealthcheckUrls,
    ];

    /// File name inside the configuration directory.
    #[must_use]
    pub fn file_name(self) -> &'static str {
        match self {
            Self::BackupTargets => "backup-targets.list",
            Self::ManagedCompose => "managed-compose.list",
            Self::HealthcheckUrls => "healthcheck-urls.list",
        }
    }

    pub(crate) fn kind(self) -> Kind {
        match self {
            Self::BackupTargets => Kind::Backup,
            Self::ManagedCompose => Kind::Compose,
            Self::HealthcheckUrls => Kind::Url,
        }
    }
}

fn is_url(line: &str) -> bool {
    let Some(rest) = line
        .strip_prefix("https://")
        .or_else(|| line.strip_prefix("http://"))
    else {
        return false;
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    !authority.is_empty()
        && !authority.contains(char::is_whitespace)
        && !authority.contains('@')
        && !tail.contains(char::is_whitespace)
        && !tail.contains('@')
}

fn normalized(line: &str) -> bool {
    !line.ends_with('/')
        && !line.contains("//")
        && !format!("{line}/").contains("/./")
        && !format!("{line}/").contains("/../")
}

/// Checks one entry; `place` names it in the message (`file:line` or
/// `file: backup.targets[3]`).
fn check_entry(kind: Kind, line: &str, place: &str, root: &Path, check_paths: bool) -> Result<()> {
    let bad = |text: &str| Error::config(format!("{place}: {text}"));
    if kind == Kind::Url {
        if !is_url(line) {
            return Err(bad(
                "expected an http(s) URL without whitespace or credentials.",
            ));
        }
        return Ok(());
    }
    if !line.starts_with('/') || line.contains(char::is_whitespace) {
        return Err(bad("expected an absolute path without whitespace."));
    }
    if !normalized(line) {
        return Err(bad("path is not normalized."));
    }
    let real = root.join(line.trim_start_matches('/'));
    match kind {
        Kind::Url => {}
        Kind::Compose => {
            #[allow(clippy::case_sensitive_file_extension_comparisons)]
            let compose_name = line.ends_with(".yml") || line.ends_with(".yaml");
            if !compose_name {
                return Err(bad("Compose entries must end in .yml or .yaml."));
            }
            if check_paths && !real.is_file() {
                return Err(bad("Compose file does not exist or is not a regular file."));
            }
        }
        Kind::Backup => {
            if check_paths && fs::symlink_metadata(&real).is_err() && !real.exists() {
                return Err(bad("referenced path does not exist."));
            }
        }
    }
    Ok(())
}

/// Reads and checks one list in the old line format (`*.list`; kept for
/// `config migrate`). With `check_paths`, every path entry must exist below
/// `root` (Compose entries as regular files).
///
/// # Errors
/// Configuration error (exit 3) with the Bash wording of the first problem.
pub fn load(root: &Path, file: &Path, kind: Kind, check_paths: bool) -> Result<Vec<String>> {
    let shown = file.display();
    let bad = |text: String| Error::config(text);
    let regular = fs::symlink_metadata(file).is_ok_and(|m| m.file_type().is_file());
    if !regular {
        return Err(bad(format!("{shown} is missing or is not a regular file.")));
    }
    let text = fs::read_to_string(file)
        .map_err(|_| bad(format!("{shown} is missing or is not a regular file.")))?;
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        check_entry(kind, line, &format!("{shown}:{number}"), root, check_paths)?;
        if !seen.insert(line.to_owned()) {
            return Err(bad(format!("{shown}:{number}: duplicate entry.")));
        }
        entries.push(line.to_owned());
    }
    if entries.is_empty() {
        return Err(bad(format!("{shown} contains no entries.")));
    }
    Ok(entries)
}

/// The file that holds the lists (V-026).
#[must_use]
pub fn config_file(paths: &Paths) -> std::path::PathBuf {
    paths.config_dir().join("config.toml")
}

/// Reads `config.toml` as a TOML table (a regular file, no symbolic link).
///
/// # Errors
/// Configuration error (exit 3) if the file is missing, not a regular file
/// or not valid TOML.
pub fn read_config(paths: &Paths) -> Result<toml::Table> {
    let file = config_file(paths);
    let regular = fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file());
    let text = if regular {
        fs::read_to_string(&file).ok()
    } else {
        None
    };
    let text = text.ok_or_else(|| {
        Error::config(format!(
            "{} is missing or is not a regular file.",
            file.display()
        ))
    })?;
    text.parse::<toml::Table>()
        .map_err(|e| Error::config(format!("{}: {}", file.display(), e.message())))
}

fn strings(table: &toml::Table, section: &str, key: &str, shown: &str) -> Result<Vec<String>> {
    let Some(value) = table
        .get(section)
        .and_then(|v| v.as_table())
        .and_then(|t| t.get(key))
    else {
        return Ok(Vec::new());
    };
    let array = value.as_array().ok_or_else(|| {
        Error::config(format!(
            "{shown}: {section}.{key} must be an array of strings."
        ))
    })?;
    array
        .iter()
        .enumerate()
        .map(|(i, v)| {
            v.as_str().map(str::to_owned).ok_or_else(|| {
                Error::config(format!(
                    "{shown}: {section}.{key}[{}] must be a string.",
                    i + 1
                ))
            })
        })
        .collect()
}

/// The `file` of every `[[compose]]` entry. `database` is an obsolete key
/// (V-094): it is accepted, its value must still be true or false, and it
/// does nothing; [`obsolete_database_flags`] counts it for a warning.
fn compose_entries(table: &toml::Table, shown: &str) -> Result<Vec<String>> {
    let Some(value) = table.get("compose") else {
        return Ok(Vec::new());
    };
    let array = value.as_array().ok_or_else(|| {
        Error::config(format!(
            "{shown}: compose must be a list of [[compose]] tables."
        ))
    })?;
    let mut out = Vec::new();
    for (i, item) in array.iter().enumerate() {
        let place = format!("{shown}: compose[{}]", i + 1);
        let item = item
            .as_table()
            .ok_or_else(|| Error::config(format!("{place}: must be a table.")))?;
        if let Some(key) = item
            .keys()
            .find(|k| !matches!(k.as_str(), "file" | "database"))
        {
            return Err(Error::config(format!("{place}: unknown key {key}.")));
        }
        let file = item
            .get("file")
            .and_then(toml::Value::as_str)
            .ok_or_else(|| Error::config(format!("{place}: file must be a string.")))?;
        if let Some(flag) = item.get("database") {
            flag.as_bool().ok_or_else(|| {
                Error::config(format!("{place}: database must be true or false."))
            })?;
        }
        out.push(file.to_owned());
    }
    Ok(out)
}

/// One `[[service]]` entry (V-134): what the backup stops and saves as one
/// unit. Dependencies (`needs`) are stopped and saved together with it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServiceDef {
    pub name: String,
    /// The managed Compose file of the service; none for a service that is
    /// only paths (or a system service).
    pub compose: Option<String>,
    /// Backup paths that belong to the service.
    pub paths: Vec<String>,
    /// Names of the services that must be stopped and saved together.
    pub needs: Vec<String>,
}

fn service_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn text_array(item: &toml::Table, key: &str, place: &str) -> Result<Vec<String>> {
    let Some(value) = item.get(key) else {
        return Ok(Vec::new());
    };
    let bad = || Error::config(format!("{place}: {key} must be an array of strings."));
    value
        .as_array()
        .ok_or_else(bad)?
        .iter()
        .map(|v| v.as_str().map(str::to_owned).ok_or_else(bad))
        .collect()
}

/// The `[[service]]` entries (may be none: then everything is one unit as
/// before). Checks names, that Compose files are managed, that paths are
/// backup targets (or below one) and used once, and that `needs` names
/// exist.
///
/// # Errors
/// Configuration error (exit 3) naming the first problem.
#[allow(clippy::too_many_lines)]
pub fn service_defs(table: &toml::Table, shown: &str, root: &Path) -> Result<Vec<ServiceDef>> {
    let Some(value) = table.get("service") else {
        return Ok(Vec::new());
    };
    let array = value.as_array().ok_or_else(|| {
        Error::config(format!(
            "{shown}: service must be a list of [[service]] tables."
        ))
    })?;
    let managed = from_table(table, shown, root, List::ManagedCompose, false).unwrap_or_default();
    let targets = strings(table, "backup", "targets", shown)?;
    let mut out: Vec<ServiceDef> = Vec::new();
    for (i, item) in array.iter().enumerate() {
        let place = format!("{shown}: service[{}]", i + 1);
        let item = item
            .as_table()
            .ok_or_else(|| Error::config(format!("{place}: must be a table.")))?;
        if let Some(key) = item
            .keys()
            .find(|k| !matches!(k.as_str(), "name" | "compose" | "paths" | "needs"))
        {
            return Err(Error::config(format!("{place}: unknown key {key}.")));
        }
        let name = item
            .get("name")
            .and_then(toml::Value::as_str)
            .filter(|n| service_name_ok(n))
            .ok_or_else(|| {
                Error::config(format!(
                    "{place}: name must be 1-40 letters, digits, '.', '_' or '-'."
                ))
            })?;
        if out.iter().any(|d| d.name == name) {
            return Err(Error::config(format!("{place}: duplicate name {name}.")));
        }
        let compose = match item.get("compose") {
            None => None,
            Some(v) => {
                let file = v
                    .as_str()
                    .ok_or_else(|| Error::config(format!("{place}: compose must be a string.")))?;
                if !managed.iter().any(|m| m == file) {
                    return Err(Error::config(format!(
                        "{place}: compose {file} is not in the managed Compose list."
                    )));
                }
                if let Some(other) = out.iter().find(|d| d.compose.as_deref() == Some(file)) {
                    return Err(Error::config(format!(
                        "{place}: compose {file} already belongs to service {}.",
                        other.name
                    )));
                }
                Some(file.to_owned())
            }
        };
        let paths = text_array(item, "paths", &place)?;
        for path in &paths {
            check_entry(Kind::Backup, path, &place, root, false)?;
            let covered = targets
                .iter()
                .any(|t| path == t || path.starts_with(&format!("{t}/")));
            if !covered {
                return Err(Error::config(format!(
                    "{place}: path {path} is not below a backup target."
                )));
            }
            if let Some(other) = out.iter().find(|d| d.paths.iter().any(|p| p == path)) {
                return Err(Error::config(format!(
                    "{place}: path {path} already belongs to service {}.",
                    other.name
                )));
            }
        }
        if paths.is_empty() {
            return Err(Error::config(format!(
                "{place}: paths is empty; list the data that is saved while the service stands."
            )));
        }
        out.push(ServiceDef {
            name: name.to_owned(),
            compose,
            paths,
            needs: text_array(item, "needs", &place)?,
        });
    }
    for (i, def) in out.iter().enumerate() {
        for need in &def.needs {
            if need == &def.name || !out.iter().any(|d| &d.name == need) {
                return Err(Error::config(format!(
                    "{shown}: service[{}]: needs {need}: no such other service.",
                    i + 1
                )));
            }
        }
    }
    for file in &managed {
        if !out.iter().any(|d| d.compose.as_ref() == Some(file)) {
            return Err(Error::config(format!(
                "{shown}: managed Compose file {file} belongs to no [[service]]; add it to one."
            )));
        }
    }
    Ok(out)
}

/// [`service_defs`] of the installed `config.toml`.
///
/// # Errors
/// See [`service_defs`]; also a missing or unreadable `config.toml`.
pub fn service_defs_of(paths: &Paths) -> Result<Vec<ServiceDef>> {
    let table = read_config(paths)?;
    service_defs(
        &table,
        &config_file(paths).display().to_string(),
        paths.root(),
    )
}

/// How many `[[compose]]` entries still carry the obsolete `database` key.
#[must_use]
pub fn obsolete_database_flags(table: &toml::Table) -> usize {
    table
        .get("compose")
        .and_then(toml::Value::as_array)
        .map_or(0, |items| {
            items
                .iter()
                .filter(|item| item.as_table().is_some_and(|t| t.contains_key("database")))
                .count()
        })
}

/// The text without the obsolete lines `database = true|false` (V-094), or
/// `None` if there are none or removing them would change anything else.
#[must_use]
pub fn without_database_flags(text: &str) -> Option<String> {
    let is_flag = |line: &str| {
        let code = line.split('#').next().unwrap_or("").trim();
        code.strip_prefix("database")
            .map(str::trim_start)
            .and_then(|rest| rest.strip_prefix('='))
            .is_some_and(|value| matches!(value.trim(), "true" | "false"))
    };
    let kept: Vec<&str> = text.lines().filter(|line| !is_flag(line)).collect();
    if kept.len() == text.lines().count() {
        return None;
    }
    let mut out = kept.join("\n");
    out.push('\n');
    let before = text.parse::<toml::Table>().ok()?;
    let after = out.parse::<toml::Table>().ok()?;
    // Only the key `database` in `[[compose]]` may be gone.
    let mut expected = before;
    if let Some(items) = expected
        .get_mut("compose")
        .and_then(toml::Value::as_array_mut)
    {
        for item in items {
            if let Some(table) = item.as_table_mut() {
                table.remove("database");
            }
        }
    }
    (expected == after).then_some(out)
}

/// The entries of one list from the parsed `config.toml` (`shown` names the
/// file in messages).
///
/// # Errors
/// Configuration error (exit 3) naming the first problem.
pub fn from_table(
    table: &toml::Table,
    shown: &str,
    root: &Path,
    list: List,
    check_paths: bool,
) -> Result<Vec<String>> {
    let kind = list.kind();
    let (name, found): (&str, Vec<String>) = match list {
        List::BackupTargets => (
            "backup.targets",
            strings(table, "backup", "targets", shown)?,
        ),
        List::HealthcheckUrls => (
            "healthcheck.urls",
            strings(table, "healthcheck", "urls", shown)?,
        ),
        List::ManagedCompose => {
            let all = compose_entries(table, shown)?;
            for (i, file) in all.iter().enumerate() {
                check_entry(
                    kind,
                    file,
                    &format!("{shown}: compose[{}]", i + 1),
                    root,
                    check_paths,
                )?;
            }
            let mut seen = HashSet::new();
            for (i, file) in all.iter().enumerate() {
                if !seen.insert(file.as_str()) {
                    return Err(Error::config(format!(
                        "{shown}: compose[{}]: duplicate entry.",
                        i + 1
                    )));
                }
            }
            ("compose", all)
        }
    };
    if list != List::ManagedCompose {
        let mut seen = HashSet::new();
        for (i, entry) in found.iter().enumerate() {
            check_entry(
                kind,
                entry,
                &format!("{shown}: {name}[{}]", i + 1),
                root,
                check_paths,
            )?;
            if !seen.insert(entry.as_str()) {
                return Err(Error::config(format!(
                    "{shown}: {name}[{}]: duplicate entry.",
                    i + 1
                )));
            }
        }
    }
    if found.is_empty() {
        return Err(Error::config(format!(
            "{shown}: {name} contains no entries."
        )));
    }
    Ok(found)
}

/// The Compose files the container updates leave alone (`updates.exclude`).
/// The list may be empty; every entry must be a managed Compose file.
///
/// # Errors
/// Configuration error (exit 3) for a malformed entry or one that is not in
/// the managed list.
pub fn update_exclusions(table: &toml::Table, shown: &str, root: &Path) -> Result<Vec<String>> {
    let found = strings(table, "updates", "exclude", shown)?;
    let managed = from_table(table, shown, root, List::ManagedCompose, false).unwrap_or_default();
    let mut seen = HashSet::new();
    for (i, entry) in found.iter().enumerate() {
        let place = format!("{shown}: updates.exclude[{}]", i + 1);
        check_entry(Kind::Compose, entry, &place, root, false)?;
        if !seen.insert(entry.as_str()) {
            return Err(Error::config(format!("{place}: duplicate entry.")));
        }
        if !managed.contains(entry) {
            return Err(Error::config(format!(
                "{place}: not in the managed Compose list; only managed projects can be excluded."
            )));
        }
    }
    Ok(found)
}

/// [`update_exclusions`] of the installed `config.toml`.
///
/// # Errors
/// See [`update_exclusions`]; also a missing or unreadable `config.toml`.
pub fn update_exclusions_of(paths: &Paths) -> Result<Vec<String>> {
    let table = read_config(paths)?;
    update_exclusions(
        &table,
        &config_file(paths).display().to_string(),
        paths.root(),
    )
}

/// The entries of one list, with the success message of Bash.
///
/// # Errors
/// See [`load`].
pub fn entries(
    paths: &Paths,
    logger: &Logger,
    list: List,
    check_paths: bool,
) -> Result<Vec<String>> {
    let found = entries_quiet(paths, list, check_paths)?;
    let count = found.len();
    let word = list.kind().word();
    logger.info(&if list.kind() == Kind::Url {
        format!("{word} list is syntactically valid ({count} entries).")
    } else if check_paths {
        format!("{word} list is valid and all {count} entries exist.")
    } else {
        format!("{word} list is syntactically valid ({count} entries; existence not checked).")
    });
    Ok(found)
}

/// Like [`entries`], without the success message (dry runs).
///
/// # Errors
/// See [`load`].
pub fn entries_quiet(paths: &Paths, list: List, check_paths: bool) -> Result<Vec<String>> {
    let table = read_config(paths)?;
    from_table(
        &table,
        &config_file(paths).display().to_string(),
        paths.root(),
        list,
        check_paths,
    )
}

/// `axiom lists validate`: all four lists. `check_targets` controls the
/// existence check of the backup targets alone (boot recovery passes
/// `false`).
///
/// # Errors
/// The first list that fails.
pub fn validate(
    paths: &Paths,
    logger: &Logger,
    check_paths: bool,
    check_targets: bool,
) -> Result<()> {
    for list in List::ALL {
        let check = if list == List::BackupTargets {
            check_targets
        } else {
            check_paths
        };
        entries(paths, logger, list, check)?;
    }
    let defs = service_defs_of(paths)?;
    if !defs.is_empty() {
        logger.info(&format!("service list is valid ({} services).", defs.len()));
    }
    let versions = crate::versions::spec::load(paths);
    if let Some(problem) = versions.problems.first() {
        return Err(Error::config(format!(
            "{}: {problem}",
            paths.versions_dir().display()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Bench, chatty_logger};

    fn write_list(b: &Bench, name: &str, text: &str) {
        b.write(&format!("etc/axiom/{name}"), text);
    }

    fn load_with(b: &Bench, text: &str, kind: Kind, check: bool) -> Result<Vec<String>> {
        write_list(b, "x.list", text);
        load(
            b.paths.root(),
            &b.paths.config_dir().join("x.list"),
            kind,
            check,
        )
    }

    #[test]
    fn comments_and_blank_lines_are_skipped_and_entries_kept_in_order() {
        let b = Bench::new();
        let found = load_with(&b, "# c\n\n/b\n/a\n", Kind::Backup, false).unwrap();
        assert_eq!(found, ["/b", "/a"]);
    }

    #[test]
    fn every_syntax_problem_names_file_and_line() {
        let b = Bench::new();
        let file = b.paths.config_dir().join("x.list");
        let cases = [
            (
                "relative\n",
                "expected an absolute path without whitespace.",
            ),
            ("/a b\n", "expected an absolute path without whitespace."),
            ("/a/\n", "path is not normalized."),
            ("/a//b\n", "path is not normalized."),
            ("/a/./b\n", "path is not normalized."),
            ("/a/..\n", "path is not normalized."),
            ("/a\n/a\n", "duplicate entry."),
        ];
        for (text, message) in cases {
            let line = if text.matches('\n').count() == 2 {
                2
            } else {
                1
            };
            let err = load_with(&b, text, Kind::Backup, false).unwrap_err();
            assert_eq!(
                err.message(),
                format!("{}:{line}: {message}", file.display())
            );
            assert_eq!(err.exit_code(), 3);
        }
        let err = load_with(&b, "# only\n", Kind::Backup, false).unwrap_err();
        assert_eq!(
            err.message(),
            format!("{} contains no entries.", file.display())
        );
        let err = load_with(&b, "/a/b.txt\n", Kind::Compose, false).unwrap_err();
        assert!(
            err.message()
                .ends_with("Compose entries must end in .yml or .yaml.")
        );
    }

    #[test]
    fn existence_is_checked_only_on_request() {
        let b = Bench::new();
        assert!(load_with(&b, "/opt/x/compose.yml\n", Kind::Compose, false).is_ok());
        let err = load_with(&b, "/opt/x/compose.yml\n", Kind::Compose, true).unwrap_err();
        assert!(
            err.message()
                .ends_with("Compose file does not exist or is not a regular file.")
        );
        b.write("opt/x/compose.yml", "");
        assert!(load_with(&b, "/opt/x/compose.yml\n", Kind::Compose, true).is_ok());
        let err = load_with(&b, "/srv/data\n", Kind::Backup, true).unwrap_err();
        assert!(err.message().ends_with("referenced path does not exist."));
        std::fs::create_dir_all(b.paths.root().join("srv/data")).unwrap();
        assert!(load_with(&b, "/srv/data\n", Kind::Backup, true).is_ok());
    }

    #[test]
    fn urls_need_http_a_host_and_no_credentials() {
        let b = Bench::new();
        for ok in ["http://a/b", "https://a.b:8448/x?y=1#z", "https://h"] {
            assert!(
                load_with(&b, &format!("{ok}\n"), Kind::Url, true).is_ok(),
                "{ok}"
            );
        }
        for bad in [
            "ftp://a",
            "https://",
            "https://u@h/",
            "https://h/a b",
            "https://h/?x@y",
            "h/x",
        ] {
            let err = load_with(&b, &format!("{bad}\n"), Kind::Url, false).unwrap_err();
            assert!(
                err.message()
                    .ends_with("expected an http(s) URL without whitespace or credentials."),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_missing_file_or_a_symlink_is_refused() {
        let b = Bench::new();
        let file = b.paths.config_dir().join("x.list");
        let err = load(b.paths.root(), &file, Kind::Backup, false).unwrap_err();
        assert_eq!(
            err.message(),
            format!("{} is missing or is not a regular file.", file.display())
        );
        write_list(&b, "real.list", "/a\n");
        std::os::unix::fs::symlink(b.paths.config_dir().join("real.list"), &file).unwrap();
        assert!(load(b.paths.root(), &file, Kind::Backup, false).is_err());
    }

    const TOML_LISTS: &str = "[backup]\ntargets = [\"/srv\"]\n\n[healthcheck]\nurls = [\"https://h/x\"]\n\n[[compose]]\nfile = \"/opt/a/compose.yml\"\ndatabase = true\n\n[[compose]]\nfile = \"/opt/b/compose.yml\"\n";

    #[test]
    fn validate_reports_each_list_the_way_bash_does() {
        let b = Bench::new();
        b.write("etc/axiom/config.toml", TOML_LISTS);
        let (logger, buffer) = chatty_logger();
        validate(&b.paths, &logger, false, false).unwrap();
        let log = buffer.text();
        assert!(
            log.contains("backup list is syntactically valid (1 entries; existence not checked)."),
            "{log}"
        );
        assert!(
            log.contains("compose list is syntactically valid (2 entries; existence not checked).")
        );
        assert!(log.contains("url list is syntactically valid (1 entries)."));
        // existence of backup targets is separate from the rest
        b.write("opt/a/compose.yml", "");
        b.write("opt/b/compose.yml", "");
        assert!(validate(&b.paths, &b.logger, true, false).is_ok());
        assert!(validate(&b.paths, &b.logger, true, true).is_err());
    }

    #[test]
    fn the_obsolete_database_flag_is_read_and_ignored() {
        let b = Bench::new();
        b.write("etc/axiom/config.toml", TOML_LISTS);
        assert_eq!(
            entries_quiet(&b.paths, List::ManagedCompose, false).unwrap(),
            ["/opt/a/compose.yml", "/opt/b/compose.yml"]
        );
        let table: toml::Table = TOML_LISTS.parse().unwrap();
        assert_eq!(obsolete_database_flags(&table), 1);
    }

    #[test]
    fn the_obsolete_flag_lines_are_removed_and_nothing_else() {
        let text = "[[compose]]\nfile = \"/a/c.yml\"\ndatabase = true   # old\n\n[[compose]]\nfile = \"/b/c.yml\"\ndatabase=false\n";
        let clean = without_database_flags(text).unwrap();
        assert_eq!(
            clean,
            "[[compose]]\nfile = \"/a/c.yml\"\n\n[[compose]]\nfile = \"/b/c.yml\"\n"
        );
        assert_eq!(
            without_database_flags(&clean),
            None,
            "nothing left to remove"
        );
        assert_eq!(
            without_database_flags("database = true\n"),
            None,
            "a top-level key is not the flag"
        );
    }

    #[test]
    fn every_toml_problem_names_the_file_and_the_entry() {
        let b = Bench::new();
        let file = config_file(&b.paths);
        for (text, list, message) in [
            (
                "",
                List::BackupTargets,
                "backup.targets contains no entries.",
            ),
            (
                "[backup]\ntargets = [\"rel\"]",
                List::BackupTargets,
                "backup.targets[1]: expected an absolute path without whitespace.",
            ),
            (
                "[backup]\ntargets = [\"/a\", \"/a\"]",
                List::BackupTargets,
                "backup.targets[2]: duplicate entry.",
            ),
            (
                "[backup]\ntargets = [1]",
                List::BackupTargets,
                "backup.targets[1] must be a string.",
            ),
            (
                "[backup]\ntargets = \"x\"",
                List::BackupTargets,
                "backup.targets must be an array of strings.",
            ),
            (
                "[healthcheck]\nurls = [\"ftp://x\"]",
                List::HealthcheckUrls,
                "healthcheck.urls[1]: expected an http(s) URL without whitespace or credentials.",
            ),
            (
                "[[compose]]\nfile = \"/a/b.txt\"",
                List::ManagedCompose,
                "compose[1]: Compose entries must end in .yml or .yaml.",
            ),
            (
                "[[compose]]\nfile = \"/a/b.yml\"\nx = 1",
                List::ManagedCompose,
                "compose[1]: unknown key x.",
            ),
            (
                "[[compose]]\nfile = \"/a/b.yml\"\ndatabase = \"yes\"",
                List::ManagedCompose,
                "compose[1]: database must be true or false.",
            ),
            (
                "[[compose]]\nfile = \"/a/b.yml\"\n[[compose]]\nfile = \"/a/b.yml\"",
                List::ManagedCompose,
                "compose[2]: duplicate entry.",
            ),
        ] {
            b.write("etc/axiom/config.toml", text);
            let error = entries_quiet(&b.paths, list, false).unwrap_err();
            assert_eq!(
                error.message(),
                format!("{}: {message}", file.display()),
                "{text}"
            );
        }
    }

    #[test]
    fn a_missing_or_broken_config_file_is_refused() {
        let b = Bench::new();
        assert!(
            entries_quiet(&b.paths, List::BackupTargets, false)
                .unwrap_err()
                .message()
                .contains("is missing or is not a regular file.")
        );
        b.write("etc/axiom/config.toml", "= broken");
        assert!(entries_quiet(&b.paths, List::BackupTargets, false).is_err());
    }

    #[test]
    fn the_exclusions_must_be_managed_projects() {
        let table: toml::Table = r#"
[[compose]]
file = "/a/compose.yml"
[[compose]]
file = "/b/compose.yml"
[updates]
exclude = ["/b/compose.yml"]
"#
        .parse()
        .unwrap();
        let root = std::path::Path::new("/");
        assert_eq!(
            update_exclusions(&table, "config.toml", root).unwrap(),
            ["/b/compose.yml"]
        );
        let stranger: toml::Table = r#"
[[compose]]
file = "/a/compose.yml"
[updates]
exclude = ["/c/compose.yml"]
"#
        .parse()
        .unwrap();
        let error = update_exclusions(&stranger, "config.toml", root).unwrap_err();
        assert!(error.message().contains("not in the managed Compose list"));
        let none: toml::Table = "[[compose]]\nfile = \"/a/compose.yml\"\n".parse().unwrap();
        assert!(
            update_exclusions(&none, "config.toml", root)
                .unwrap()
                .is_empty()
        );
    }
}
