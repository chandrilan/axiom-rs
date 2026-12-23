//! The files in `versions.d/` (V-093): one TOML file per software, one
//! `[[component]]` per part that is watched. The kinds of sources are a
//! closed list; a file that names anything else is a problem, not a guess.

use super::parse::Scheme;
use crate::paths::Paths;
use regex::Regex;
use std::fs;

/// Where the newest version comes from.
#[derive(Clone, Debug)]
pub enum Latest {
    /// The tag of the latest GitHub release (`owner/name`).
    GithubRelease { repo: String },
    /// An Atom feed; the newest entry title that is not a pre-release.
    Atom { url: String },
    /// The tag list of an image on Docker Hub (`library/postgres`); only
    /// tags that match the component's `pattern` (default: plain numbers).
    Registry { image: String },
    /// A page or file; group 1 of `pattern` is the version.
    Url { url: String },
    /// The output of a program.
    Command { program: String, args: Vec<String> },
}

/// Where the running version comes from.
#[derive(Clone, Debug)]
pub enum Running {
    /// The tag of a container's image, or one of its image labels.
    Container {
        container: String,
        label: Option<String>,
    },
    /// The digest of the container's image, compared with the digests that the
    /// tags of the newest versions had in the registry (V-322).
    Image { container: String, image: String },
    /// The newest line of the container's log that matches the component's
    /// `pattern` (group 1 is the version).
    Log { container: String },
    /// `VERSION_ID` of `/etc/os-release`.
    OsRelease,
    /// The tag of a service in a compose file.
    Compose { file: String, service: String },
    /// The output of a program.
    Command { program: String, args: Vec<String> },
}

/// One watched part of a software.
#[derive(Clone, Debug)]
pub struct Component {
    /// Short key (`file`, or `file-name`): names the cache and the finding.
    pub id: String,
    /// What the messages call it.
    pub title: String,
    pub scheme: Scheme,
    /// Reads the version out of a text (applied to both sides).
    pub pattern: Option<Regex>,
    /// Link to the release notes; `{latest}` is the newest version text.
    pub notes: Option<String>,
    pub latest: Latest,
    pub running: Running,
}

/// All components of a directory and what is wrong with its files.
#[derive(Debug, Default)]
pub struct Loaded {
    pub components: Vec<Component>,
    pub problems: Vec<String>,
}

fn text(table: &toml::Table, key: &str) -> Option<String> {
    table
        .get(key)
        .and_then(toml::Value::as_str)
        .map(str::to_owned)
        .filter(|v| !v.is_empty())
}

fn words(table: &toml::Table, key: &str) -> Vec<String> {
    table
        .get(key)
        .and_then(toml::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn safe_id(text: &str) -> String {
    let id: String = text
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    id.trim_matches('-').to_owned()
}

fn latest(table: &toml::Table) -> Result<Latest, String> {
    let Some(source) = table.get("latest").and_then(toml::Value::as_table) else {
        return Err("'latest' is missing (a table with 'from')".into());
    };
    let need = |key: &str| text(source, key).ok_or(format!("latest: '{key}' is missing"));
    match text(source, "from").as_deref() {
        Some("github-release") => Ok(Latest::GithubRelease {
            repo: need("repo")?,
        }),
        Some("atom") => Ok(Latest::Atom { url: need("url")? }),
        Some("registry") => Ok(Latest::Registry {
            image: need("image")?,
        }),
        Some("url") => Ok(Latest::Url { url: need("url")? }),
        Some("command") => Ok(Latest::Command {
            program: need("program")?,
            args: words(source, "args"),
        }),
        Some(other) => Err(format!(
            "latest: unknown source '{other}' (github-release, atom, registry, url, command)"
        )),
        None => Err("latest: 'from' is missing".into()),
    }
}

fn running(table: &toml::Table) -> Result<Running, String> {
    let Some(source) = table.get("running").and_then(toml::Value::as_table) else {
        return Err("'running' is missing (a table with 'from')".into());
    };
    let need = |key: &str| text(source, key).ok_or(format!("running: '{key}' is missing"));
    match text(source, "from").as_deref() {
        Some("container") => Ok(Running::Container {
            container: need("container")?,
            label: text(source, "label"),
        }),
        Some("image") => Ok(Running::Image {
            container: need("container")?,
            image: need("image")?,
        }),
        Some("log") => Ok(Running::Log {
            container: need("container")?,
        }),
        Some("os-release") => Ok(Running::OsRelease),
        Some("compose") => Ok(Running::Compose {
            file: need("file")?,
            service: need("service")?,
        }),
        Some("command") => Ok(Running::Command {
            program: need("program")?,
            args: words(source, "args"),
        }),
        Some(other) => Err(format!(
            "running: unknown source '{other}' (container, image, log, os-release, compose, command)"
        )),
        None => Err("running: 'from' is missing".into()),
    }
}

fn component(
    file: &str,
    title: &str,
    table: &toml::Table,
    several: bool,
) -> Result<Component, String> {
    let name = text(table, "name");
    if several && name.is_none() {
        return Err("every component of a file with several needs a 'name'".into());
    }
    let scheme = match text(table, "notify") {
        Some(word) => Scheme::parse(&word).ok_or(format!(
            "notify: '{word}' is not major, minor, patch or any"
        ))?,
        None => Scheme::Major,
    };
    let pattern = match text(table, "pattern") {
        Some(p) => Some(Regex::new(&p).map_err(|e| format!("pattern: {e}"))?),
        None => None,
    };
    let (id, title) = match (&name, several) {
        (Some(n), true) => (format!("{file}-{}", safe_id(n)), format!("{title} {n}")),
        _ => (file.to_owned(), title.to_owned()),
    };
    let log = matches!(
        table
            .get("running")
            .and_then(|r| r.get("from"))
            .and_then(toml::Value::as_str),
        Some("log")
    );
    if log && pattern.is_none() {
        return Err("running from a log needs a 'pattern' (group 1 is the version)".into());
    }
    Ok(Component {
        id,
        title,
        scheme,
        pattern,
        notes: text(table, "notes"),
        latest: latest(table)?,
        running: running(table)?,
    })
}

/// Reads one file's text; `file` is its name without `.toml`.
fn read_file(file: &str, content: &str, out: &mut Loaded) {
    let table: toml::Table = match content.parse() {
        Ok(t) => t,
        Err(err) => {
            out.problems.push(format!("{file}.toml: {}", err.message()));
            return;
        }
    };
    let title = text(&table, "title").unwrap_or_else(|| file.to_owned());
    for key in table.keys() {
        if !matches!(key.as_str(), "title" | "component") {
            out.problems
                .push(format!("{file}.toml: unknown key '{key}'"));
        }
    }
    let Some(list) = table.get("component").and_then(toml::Value::as_array) else {
        out.problems
            .push(format!("{file}.toml: no [[component]] found"));
        return;
    };
    let several = list.len() > 1;
    for (n, item) in list.iter().enumerate() {
        let Some(item) = item.as_table() else {
            out.problems
                .push(format!("{file}.toml: component {} is no table", n + 1));
            continue;
        };
        match component(file, &title, item, several) {
            Ok(c) => {
                if out.components.iter().any(|o| o.id == c.id) {
                    out.problems
                        .push(format!("{file}.toml: the name '{}' is used twice", c.id));
                } else {
                    out.components.push(c);
                }
            }
            Err(message) => out
                .problems
                .push(format!("{file}.toml: component {}: {message}", n + 1)),
        }
    }
}

/// Reads every `*.toml` below `etc/axiom/versions.d`; a missing directory is
/// no problem (the module is off).
#[must_use]
pub fn load(paths: &Paths) -> Loaded {
    let mut out = Loaded::default();
    let Ok(entries) = fs::read_dir(paths.versions_dir()) else {
        return out;
    };
    let mut files: Vec<_> = entries
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "toml"))
        .collect();
    files.sort_by_key(fs::DirEntry::file_name);
    for entry in files {
        let name = entry.file_name().to_string_lossy().into_owned();
        let stem = safe_id(name.trim_end_matches(".toml"));
        match fs::read_to_string(entry.path()) {
            Ok(content) if !stem.is_empty() => read_file(&stem, &content, &mut out),
            Ok(_) => out.problems.push(format!("{name}: unusable file name")),
            Err(err) => out.problems.push(format!("{name}: {err}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load_text(text: &str) -> Loaded {
        let mut out = Loaded::default();
        read_file("immich", text, &mut out);
        out
    }

    const ONE: &str = r#"
title = "Immich"
[[component]]
notify = "major"
notes = "https://example.org/{latest}"
latest = { from = "github-release", repo = "immich-app/immich" }
running = { from = "container", container = "immich_server" }
"#;

    #[test]
    fn a_single_component_takes_the_name_of_the_file() {
        let loaded = load_text(ONE);
        assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
        let c = &loaded.components[0];
        assert_eq!((c.id.as_str(), c.title.as_str()), ("immich", "Immich"));
        assert_eq!(c.scheme, Scheme::Major);
    }

    #[test]
    fn several_components_need_names_and_get_their_own_ids() {
        let text = r#"
[[component]]
name = "Server"
latest = { from = "atom", url = "https://example.org/a.atom" }
running = { from = "compose", file = "/opt/docker/a.yml", service = "a" }
[[component]]
name = "Web UI"
notify = "minor"
latest = { from = "url", url = "https://example.org/v" }
running = { from = "command", program = "web", args = ["--version"] }
"#;
        let loaded = load_text(text);
        assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
        let ids: Vec<_> = loaded.components.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["immich-server", "immich-web-ui"]);
        let bare = text.replace("name = \"Server\"\n", "");
        assert!(!load_text(&bare).problems.is_empty());
    }

    #[test]
    fn mistakes_are_reported_and_the_rest_stays_in_use() {
        for (from, to, wanted) in [
            ("github-release", "magic", "unknown source 'magic'"),
            (
                "\"major\"",
                "\"sometimes\"",
                "not major, minor, patch or any",
            ),
            ("immich-app/immich", "", "'repo' is missing"),
        ] {
            let loaded = load_text(&ONE.replace(from, to));
            assert!(loaded.components.is_empty());
            assert!(loaded.problems[0].contains(wanted), "{:?}", loaded.problems);
        }
        assert!(load_text("[[component]\n").problems[0].starts_with("immich.toml:"));
        assert_eq!(load_text("extra = 1\n").problems.len(), 2);
    }
}
