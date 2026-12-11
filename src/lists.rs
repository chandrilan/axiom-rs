//! The versioned lists: backup targets, managed Compose files, database
//! Compose files and health-check URLs (`/etc/axiom/*.list`, provisional).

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

/// The four lists with their file names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    BackupTargets,
    ManagedCompose,
    DatabaseCompose,
    HealthcheckUrls,
}

impl List {
    /// All lists in the order `lists validate` checks them.
    pub const ALL: [Self; 4] = [
        Self::BackupTargets,
        Self::ManagedCompose,
        Self::DatabaseCompose,
        Self::HealthcheckUrls,
    ];

    /// File name inside the configuration directory.
    #[must_use]
    pub fn file_name(self) -> &'static str {
        match self {
            Self::BackupTargets => "backup-targets.list",
            Self::ManagedCompose => "managed-compose.list",
            Self::DatabaseCompose => "database-compose.list",
            Self::HealthcheckUrls => "healthcheck-urls.list",
        }
    }

    fn kind(self) -> Kind {
        match self {
            Self::BackupTargets => Kind::Backup,
            Self::ManagedCompose | Self::DatabaseCompose => Kind::Compose,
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

/// Reads and checks one list. With `check_paths`, every path entry must
/// exist below `root` (Compose entries as regular files).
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
        if kind == Kind::Url {
            if !is_url(line) {
                return Err(bad(format!(
                    "{shown}:{number}: expected an http(s) URL without whitespace or credentials."
                )));
            }
        } else {
            if !line.starts_with('/') || line.contains(char::is_whitespace) {
                return Err(bad(format!(
                    "{shown}:{number}: expected an absolute path without whitespace."
                )));
            }
            if !normalized(line) {
                return Err(bad(format!("{shown}:{number}: path is not normalized.")));
            }
        }
        if !seen.insert(line.to_owned()) {
            return Err(bad(format!("{shown}:{number}: duplicate entry.")));
        }
        entries.push(line.to_owned());
        let real = root.join(line.trim_start_matches('/'));
        match kind {
            Kind::Url => {}
            Kind::Compose => {
                #[allow(clippy::case_sensitive_file_extension_comparisons)]
                let compose_name = line.ends_with(".yml") || line.ends_with(".yaml");
                if !compose_name {
                    return Err(bad(format!(
                        "{shown}:{number}: Compose entries must end in .yml or .yaml."
                    )));
                }
                if check_paths && !real.is_file() {
                    return Err(bad(format!(
                        "{shown}:{number}: Compose file does not exist or is not a regular file."
                    )));
                }
            }
            Kind::Backup => {
                if check_paths && fs::symlink_metadata(&real).is_err() && !real.exists() {
                    return Err(bad(format!(
                        "{shown}:{number}: referenced path does not exist."
                    )));
                }
            }
        }
    }
    if entries.is_empty() {
        return Err(bad(format!("{shown} contains no entries.")));
    }
    Ok(entries)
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
    let file = paths.config_dir().join(list.file_name());
    let found = load(paths.root(), &file, list.kind(), check_paths)?;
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
    let file = paths.config_dir().join(list.file_name());
    load(paths.root(), &file, list.kind(), check_paths)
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

    #[test]
    fn validate_reports_each_list_the_way_bash_does() {
        let b = Bench::new();
        write_list(&b, "backup-targets.list", "/srv\n");
        write_list(&b, "managed-compose.list", "/opt/a/compose.yml\n");
        write_list(&b, "database-compose.list", "/opt/a/compose.yml\n");
        write_list(&b, "healthcheck-urls.list", "https://h/x\n");
        let (logger, buffer) = chatty_logger();
        validate(&b.paths, &logger, false, false).unwrap();
        let log = buffer.text();
        assert!(
            log.contains("backup list is syntactically valid (1 entries; existence not checked)."),
            "{log}"
        );
        assert!(
            log.contains("compose list is syntactically valid (1 entries; existence not checked).")
        );
        assert!(log.contains("url list is syntactically valid (1 entries)."));
        // existence of backup targets is separate from the rest
        b.write("opt/a/compose.yml", "");
        assert!(validate(&b.paths, &b.logger, true, false).is_ok());
        assert!(validate(&b.paths, &b.logger, true, true).is_err());
    }
}
