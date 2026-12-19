//! The monitor lists (V-026): extra HTTP checks, containers and services to
//! watch, from the `[monitor]` tables of `config.toml`. The old `monitor.list`
//! line format is only read by `config migrate` ([`MonitorList::load`]).

use regex::Regex;
use std::fs;
use std::path::Path;

/// One `http|NAME|URL|CODES|PATTERN` entry.
#[derive(Clone, Debug)]
pub struct HttpEntry {
    pub name: String,
    pub url: String,
    /// Accepted status codes.
    pub codes: Vec<String>,
    /// Content that must appear in the body.
    pub pattern: Option<Regex>,
}

/// Where a watched version is read from (V-048).
#[derive(Clone, Debug)]
pub enum VersionSource {
    /// A label of the container's image.
    Label { container: String, label: String },
    /// Group 1 of a pattern over the container's recent log.
    Log { container: String, pattern: Regex },
    /// The output of a program, whole or group 1 of the pattern.
    Command {
        program: String,
        args: Vec<String>,
        pattern: Option<Regex>,
    },
}

/// One `[[monitor.version]]` entry.
#[derive(Clone, Debug)]
pub struct VersionWatch {
    pub name: String,
    /// `true`: report major jumps only; `false`: minor and major.
    pub major_only: bool,
    pub source: VersionSource,
}

/// One `[[monitor.upstream]]` entry (V-093): a project whose release file
/// is compared with ours.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpstreamWatch {
    pub name: String,
    /// `owner/name` on GitHub.
    pub repo: String,
    /// The release file, e.g. `docker-compose.yml`.
    pub asset: String,
    /// Our compose file and the service whose `image:` is compared.
    pub compose: String,
    pub service: String,
}

/// The parsed list; `problem` holds the last problem found (valid entries
/// stay in use).
#[derive(Clone, Debug, Default)]
pub struct MonitorList {
    pub http: Vec<HttpEntry>,
    pub containers: Vec<String>,
    pub services: Vec<String>,
    pub ignore_containers: Option<Regex>,
    /// Containers whose log is searched for errors and warnings (V-034).
    /// Empty: the log check is off.
    pub log_containers: Vec<String>,
    /// Log lines (after the fingerprint is taken) that are known and quiet.
    pub log_ignore: Vec<Regex>,
    /// Version sources added to the built-in ones (V-048).
    pub versions: Vec<VersionWatch>,
    /// Upstream release files to compare (V-093).
    pub upstream: Vec<UpstreamWatch>,
    /// `[[monitor.check]]`: switches and limits per check (V-119).
    pub rules: Vec<super::rules::CheckRule>,
    pub problem: Option<String>,
}

/// Reads one `[[monitor.version]]` table.
fn read_version(item: &toml::Value) -> Result<VersionWatch, &'static str> {
    let table = item.as_table().ok_or("invalid entry")?;
    if table.keys().any(|k| {
        !matches!(
            k.as_str(),
            "name" | "reach" | "container" | "label" | "log_pattern" | "command" | "pattern"
        )
    }) {
        return Err("unknown key");
    }
    let text = |key: &str| table.get(key).and_then(toml::Value::as_str);
    let name = text("name")
        .filter(|n| name_ok(n, true, "_.-", 40))
        .ok_or("name is missing or invalid")?
        .to_owned();
    let major_only = match text("reach") {
        Some("major") => true,
        Some("minor") => false,
        _ => return Err("reach must be \"major\" or \"minor\""),
    };
    let container = || {
        text("container")
            .filter(|c| name_ok(c, true, "_.-", 255))
            .map(str::to_owned)
            .ok_or("container is missing or invalid")
    };
    let pattern = |key: &str| {
        text(key)
            .map(|p| Regex::new(p).map_err(|_| "invalid regular expression"))
            .transpose()
    };
    let sources = ["label", "log_pattern", "command"]
        .iter()
        .filter(|k| table.contains_key(**k))
        .count();
    if sources != 1 {
        return Err("exactly one of label, log_pattern or command is needed");
    }
    let source = if let Some(label) = text("label") {
        if label.is_empty() {
            return Err("label is empty");
        }
        VersionSource::Label {
            container: container()?,
            label: label.to_owned(),
        }
    } else if table.contains_key("log_pattern") {
        let found = pattern("log_pattern")?.ok_or("invalid log_pattern")?;
        if found.captures_len() < 2 {
            return Err("log_pattern needs a group for the version");
        }
        VersionSource::Log {
            container: container()?,
            pattern: found,
        }
    } else {
        let words: Vec<String> = table
            .get("command")
            .and_then(toml::Value::as_array)
            .ok_or("command must be an array of strings")?
            .iter()
            .map(|v| v.as_str().map(str::to_owned))
            .collect::<Option<_>>()
            .ok_or("command must be an array of strings")?;
        let (program, args) = words.split_first().ok_or("command is empty")?;
        if !program.starts_with('/') {
            return Err("the program of command must be an absolute path");
        }
        VersionSource::Command {
            program: program.clone(),
            args: args.to_vec(),
            pattern: pattern("pattern")?,
        }
    };
    Ok(VersionWatch {
        name,
        major_only,
        source,
    })
}

/// Reads one `[[monitor.upstream]]` table.
fn read_upstream(item: &toml::Value) -> Result<UpstreamWatch, &'static str> {
    let table = item.as_table().ok_or("invalid entry")?;
    if table.keys().any(|k| {
        !matches!(
            k.as_str(),
            "name" | "repo" | "asset" | "compose" | "service"
        )
    }) {
        return Err("unknown key");
    }
    let text = |key: &str| table.get(key).and_then(toml::Value::as_str);
    let name = text("name")
        .filter(|n| name_ok(n, true, "_.-", 40))
        .ok_or("name is missing or invalid")?;
    let repo = text("repo")
        .filter(|r| {
            r.split_once('/').is_some_and(|(owner, project)| {
                name_ok(owner, true, "_.-", 39) && name_ok(project, true, "_.-", 100)
            })
        })
        .ok_or("repo must look like owner/name")?;
    let asset = text("asset")
        .filter(|a| name_ok(a, true, "_.-", 100))
        .ok_or("asset is missing or invalid")?;
    let compose = text("compose")
        .filter(|c| c.starts_with('/') && !c.contains(".."))
        .ok_or("compose must be an absolute path")?;
    let service = text("service")
        .filter(|s| name_ok(s, true, "_.-", 100))
        .ok_or("service is missing or invalid")?;
    Ok(UpstreamWatch {
        name: name.to_owned(),
        repo: repo.to_owned(),
        asset: asset.to_owned(),
        compose: compose.to_owned(),
        service: service.to_owned(),
    })
}

fn name_ok(name: &str, first_alnum: bool, extra: &str, max: usize) -> bool {
    !name.is_empty()
        && name.len() <= max
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
        && (!first_alnum || name.starts_with(|c: char| c.is_ascii_alphanumeric()))
}

impl MonitorList {
    /// Loads the list; a missing or unsafe file is a `problem`.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        let mut list = Self::default();
        match fs::symlink_metadata(path) {
            Err(_) => {
                list.problem = Some(format!("{} is missing", path.display()));
                return list;
            }
            Ok(meta) if !meta.file_type().is_file() => {
                list.problem = Some(format!("{} is not a regular file", path.display()));
                return list;
            }
            Ok(_) => {}
        }
        let Ok(text) = fs::read_to_string(path) else {
            list.problem = Some(format!("{} is not a regular file", path.display()));
            return list;
        };
        list.parse(&text);
        list
    }

    /// Reads the `[monitor]` tables of `config.toml`: `containers`,
    /// `services`, `ignore_container` and `[[monitor.http]]` (`name`, `url`,
    /// optional `codes` (integers) and `pattern`). A missing `[monitor]`
    /// table is an empty list; a missing file is a `problem`.
    #[must_use]
    pub fn from_config(path: &Path) -> Self {
        let mut list = Self::default();
        let regular = fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file());
        let Some(text) = regular.then(|| fs::read_to_string(path).ok()).flatten() else {
            list.problem = Some(format!(
                "{} is missing or is not a regular file",
                path.display()
            ));
            return list;
        };
        match text.parse::<toml::Table>() {
            Ok(table) => list.read_table(&table),
            Err(error) => list.problem = Some(format!("not valid TOML: {}", error.message())),
        }
        list
    }

    fn read_table(&mut self, table: &toml::Table) {
        let Some(monitor) = table.get("monitor") else {
            return;
        };
        let Some(monitor) = monitor.as_table() else {
            self.problem = Some("monitor must be a table".to_owned());
            return;
        };
        let mut problem = |text: String| self.problem = Some(text);
        let names: Vec<(&str, bool, &str, usize, &'static str)> = vec![
            ("containers", true, "_.-", 255, "invalid container entry"),
            ("services", false, "_.@:-", 255, "invalid service entry"),
        ];
        let mut found: Vec<(usize, Vec<String>)> = Vec::new();
        for (index, (key, first_alnum, extra, max, message)) in names.iter().enumerate() {
            let mut values = Vec::new();
            match monitor.get(*key) {
                None => {}
                Some(toml::Value::Array(items)) => {
                    for (n, item) in items.iter().enumerate() {
                        match item
                            .as_str()
                            .filter(|v| name_ok(v, *first_alnum, extra, *max))
                        {
                            Some(v) => values.push(v.to_owned()),
                            None => problem(format!("monitor.{key}[{}]: {message}", n + 1)),
                        }
                    }
                }
                Some(_) => problem(format!("monitor.{key} must be an array of strings")),
            }
            found.push((index, values));
        }
        for (index, values) in found {
            if index == 0 {
                self.containers = values;
            } else {
                self.services = values;
            }
        }
        match monitor.get("ignore_container") {
            None => {}
            Some(toml::Value::String(pattern)) if !pattern.is_empty() => {
                match Regex::new(pattern) {
                    Ok(re) => self.ignore_containers = Some(re),
                    Err(_) => {
                        self.problem =
                            Some("monitor.ignore_container: invalid regular expression".to_owned());
                    }
                }
            }
            Some(_) => {
                self.problem =
                    Some("monitor.ignore_container: invalid ignore-container entry".to_owned());
            }
        }
        self.read_log_settings(monitor);
        self.read_versions(monitor);
        self.read_upstream(monitor);
        self.read_rules(monitor);
        match monitor.get("http") {
            None => {}
            Some(toml::Value::Array(items)) => {
                for (n, item) in items.iter().enumerate() {
                    if let Some(message) = self.add_http_table(item) {
                        self.problem = Some(format!("monitor.http[{}]: {message}", n + 1));
                    }
                }
            }
            Some(_) => {
                self.problem =
                    Some("monitor.http must be a list of [[monitor.http]] tables".to_owned());
            }
        }
        if let Some(key) = monitor.keys().find(|k| {
            !matches!(
                k.as_str(),
                "containers"
                    | "services"
                    | "ignore_container"
                    | "http"
                    | "log_containers"
                    | "log_ignore"
                    | "version"
                    | "upstream"
                    | "check"
            )
        }) {
            self.problem = Some(format!("monitor.{key}: unknown key"));
        }
    }

    fn read_rules(&mut self, monitor: &toml::Table) {
        let Some(value) = monitor.get("check") else {
            return;
        };
        let Some(items) = value.as_array() else {
            self.problem =
                Some("monitor.check must be a list of [[monitor.check]] tables".to_owned());
            return;
        };
        for (n, item) in items.iter().enumerate() {
            match super::rules::read_rule(item) {
                Ok(rule) if self.rules.iter().any(|r| r.check == rule.check) => {
                    self.problem = Some(format!(
                        "monitor.check[{}]: {} is listed twice",
                        n + 1,
                        rule.check
                    ));
                }
                Ok(rule) => self.rules.push(rule),
                Err(message) => self.problem = Some(format!("monitor.check[{}]: {message}", n + 1)),
            }
        }
    }

    fn read_upstream(&mut self, monitor: &toml::Table) {
        let Some(value) = monitor.get("upstream") else {
            return;
        };
        let Some(items) = value.as_array() else {
            self.problem =
                Some("monitor.upstream must be a list of [[monitor.upstream]] tables".to_owned());
            return;
        };
        for (n, item) in items.iter().enumerate() {
            match read_upstream(item) {
                Ok(watch) => self.upstream.push(watch),
                Err(message) => {
                    self.problem = Some(format!("monitor.upstream[{}]: {message}", n + 1));
                }
            }
        }
    }

    fn read_versions(&mut self, monitor: &toml::Table) {
        if let Some(value) = monitor.get("version") {
            match value.as_array() {
                Some(items) => {
                    for (n, item) in items.iter().enumerate() {
                        match read_version(item) {
                            Ok(watch) => self.versions.push(watch),
                            Err(message) => {
                                self.problem =
                                    Some(format!("monitor.version[{}]: {message}", n + 1));
                            }
                        }
                    }
                }
                None => {
                    self.problem = Some(
                        "monitor.version must be a list of [[monitor.version]] tables".to_owned(),
                    );
                }
            }
        }
    }

    fn read_log_settings(&mut self, monitor: &toml::Table) {
        let strings = |key: &str| -> Result<Vec<String>, String> {
            match monitor.get(key) {
                None => Ok(Vec::new()),
                Some(toml::Value::Array(items)) => items
                    .iter()
                    .enumerate()
                    .map(|(n, item)| {
                        item.as_str()
                            .filter(|v| !v.is_empty())
                            .map(str::to_owned)
                            .ok_or_else(|| format!("monitor.{key}[{}]: invalid entry", n + 1))
                    })
                    .collect(),
                Some(_) => Err(format!("monitor.{key} must be an array of strings")),
            }
        };
        match strings("log_containers") {
            Ok(names) => {
                for (n, name) in names.iter().enumerate() {
                    if name_ok(name, true, "_.-", 255) {
                        self.log_containers.push(name.clone());
                    } else {
                        self.problem = Some(format!(
                            "monitor.log_containers[{}]: invalid container entry",
                            n + 1
                        ));
                    }
                }
            }
            Err(message) => self.problem = Some(message),
        }
        match strings("log_ignore") {
            Ok(patterns) => {
                for (n, pattern) in patterns.iter().enumerate() {
                    match Regex::new(pattern) {
                        Ok(re) => self.log_ignore.push(re),
                        Err(_) => {
                            self.problem = Some(format!(
                                "monitor.log_ignore[{}]: invalid regular expression",
                                n + 1
                            ));
                        }
                    }
                }
            }
            Err(message) => self.problem = Some(message),
        }
    }

    fn add_http_table(&mut self, item: &toml::Value) -> Option<&'static str> {
        let Some(table) = item.as_table() else {
            return Some("invalid http entry");
        };
        let text = |key: &str| table.get(key).and_then(toml::Value::as_str).unwrap_or("");
        let codes = match table.get("codes") {
            None => String::new(),
            Some(toml::Value::Array(codes)) => {
                let mut parts = Vec::new();
                for code in codes {
                    let Some(number) = code.as_integer() else {
                        return Some("invalid http entry");
                    };
                    parts.push(number.to_string());
                }
                parts.join(" ")
            }
            Some(_) => return Some("invalid http entry"),
        };
        if table
            .keys()
            .any(|k| !matches!(k.as_str(), "name" | "url" | "codes" | "pattern"))
        {
            return Some("invalid http entry");
        }
        self.add_http(text("name"), text("url"), &codes, text("pattern"))
    }

    fn parse(&mut self, text: &str) {
        for (index, line) in text.lines().enumerate() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let number = index + 1;
            let mut parts = line.splitn(5, '|');
            let kind = parts.next().unwrap_or("");
            let name = parts.next().unwrap_or("");
            let url = parts.next().unwrap_or("");
            let codes = parts.next().unwrap_or("");
            let pattern = parts.next().unwrap_or("");
            let problem = match kind {
                "http" => self.add_http(name, url, codes, pattern),
                "container" if name_ok(name, true, "_.-", 255) && url.is_empty() => {
                    self.containers.push(name.to_owned());
                    None
                }
                "container" => Some("invalid container entry"),
                "service" if name_ok(name, false, "_.@:-", 255) && url.is_empty() => {
                    self.services.push(name.to_owned());
                    None
                }
                "service" => Some("invalid service entry"),
                "ignore-container" if !name.is_empty() && url.is_empty() => {
                    match Regex::new(name) {
                        Ok(re) => {
                            self.ignore_containers = Some(re);
                            None
                        }
                        Err(_) => Some("invalid regular expression"),
                    }
                }
                "ignore-container" => Some("invalid ignore-container entry"),
                _ => Some("unknown entry type"),
            };
            if let Some(problem) = problem {
                self.problem = Some(format!("line {number}: {problem}"));
            }
        }
    }

    fn add_http(
        &mut self,
        name: &str,
        url: &str,
        codes: &str,
        pattern: &str,
    ) -> Option<&'static str> {
        let codes = if codes.is_empty() { "200" } else { codes };
        let codes_ok = codes
            .split(' ')
            .all(|c| c.len() == 3 && c.chars().all(|d| d.is_ascii_digit()));
        let url_ok = (url.starts_with("http://") || url.starts_with("https://"))
            && !url.contains(char::is_whitespace)
            && url
                .split_once("://")
                .is_some_and(|(_, rest)| !rest.is_empty());
        if !name_ok(name, false, "._-", 48) || !url_ok || !codes_ok {
            return Some("invalid http entry");
        }
        let pattern = if pattern.is_empty() {
            None
        } else {
            match Regex::new(pattern) {
                Ok(re) => Some(re),
                Err(_) => return Some("invalid regular expression"),
            }
        };
        self.http.push(HttpEntry {
            name: name.to_owned(),
            url: url.to_owned(),
            codes: codes.split(' ').map(str::to_owned).collect(),
            pattern,
        });
        None
    }
}
