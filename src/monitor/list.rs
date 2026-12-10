//! `monitor.list`: extra HTTP checks, containers and services to watch.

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

/// The parsed list; `problem` holds the last problem found (valid entries
/// stay in use).
#[derive(Clone, Debug, Default)]
pub struct MonitorList {
    pub http: Vec<HttpEntry>,
    pub containers: Vec<String>,
    pub services: Vec<String>,
    pub ignore_containers: Option<Regex>,
    pub problem: Option<String>,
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
