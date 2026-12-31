//! The access logs of Caddy (V-326): read from where the last run stopped,
//! also over a rotation, and classified: who came, what was the answer,
//! which project gave it.
//!
//! What follows a `?` is dropped before anything is stored, and long or
//! secret-looking parts of a path become `…`: both can hold access tokens.

use super::place::{Place, Places};
use super::store::{Request, Store};
use super::{Env, Settings, stacks::Found};
use crate::error::Result;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The live log of one name; rotated ones carry a time instead.
const SUFFIX: &str = "-access.log";
/// The most one run reads of one log; the next run goes on.
const CHUNK: u64 = 32 * 1024 * 1024;

/// What a run read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub logs: usize,
    pub lines: usize,
    /// Lines in another format: shown on the page, never silent.
    pub unread: usize,
    /// Logs no project was found for.
    pub unknown: Vec<String>,
    /// Log → project.
    pub stacks: std::collections::BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Line {
    ts: f64,
    duration: f64,
    size: u64,
    /// The bytes of the request that were read (V-672).
    #[serde(default)]
    bytes_read: u64,
    status: u16,
    request: Head,
    #[serde(default)]
    resp_headers: HashMap<String, Vec<String>>,
    /// Set if Caddy itself asked for the login.
    #[serde(default)]
    user_id: String,
}

#[derive(Deserialize)]
struct Head {
    #[serde(default)]
    client_ip: String,
    #[serde(default)]
    remote_ip: String,
    method: String,
    uri: String,
    #[serde(default)]
    host: String,
    #[serde(default)]
    headers: HashMap<String, Vec<String>>,
}

/// What nobody but a scanner asks for.
const PROBES: [&str; 17] = [
    "/.env",
    "/.git",
    "/.aws",
    "/.ssh",
    "/wp-login.php",
    "/xmlrpc.php",
    "/phpmyadmin",
    "/pma",
    "/cgi-bin",
    "/boaform",
    "/vendor/phpunit",
    "/actuator",
    "/solr",
    "/hnap1",
    "/owa/",
    "/server-status",
    "/setup.php",
];

const BOTS: [&str; 5] = ["bot", "crawler", "spider", "slurp", "preview"];
const APPS: [&str; 10] = [
    "immich",
    "nextcloud",
    "mirall",
    "element",
    "synapse",
    "bitwarden",
    "dart",
    "okhttp",
    "davx5",
    "cfnetwork",
];

/// How requests are judged.
pub struct Rules<'a> {
    pub settings: &'a Settings,
    pub places: &'a Places,
}

/// The program that asked, without version: the page shows it so that
/// "other programs" says something.
fn program(agent: &str) -> String {
    const BROWSERS: [(&str, &str); 5] = [
        ("Firefox/", "Firefox"),
        ("Edg", "Edge"),
        ("OPR/", "Opera"),
        ("Chrome/", "Chrome"),
        ("Safari/", "Safari"),
    ];
    if agent.starts_with("Mozilla/")
        && let Some((_, name)) = BROWSERS.iter().find(|(part, _)| agent.contains(part))
    {
        return (*name).to_owned();
    }
    let name = agent.split(['/', '(']).next().unwrap_or("");
    if name == "Mozilla" {
        return String::new();
    }
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric() || " ._-".contains(*c))
        .take(24)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Shortens a path to what it was about.
fn short(uri: &str) -> String {
    let path = uri.split(['?', '#']).next().unwrap_or("");
    let mut out = String::new();
    let mut hide = false;
    for (index, part) in path.split('/').filter(|p| !p.is_empty()).enumerate() {
        out.push('/');
        if index == 3 {
            out.push('…');
            break;
        }
        let mixed = part.bytes().any(|b| b.is_ascii_digit())
            && part.bytes().any(|b| b.is_ascii_alphabetic());
        let secret = hide
            || part.len() > 24
            || part.contains(['%', '@', '!', ':', '='])
            || (part.len() >= 10 && mixed);
        out.push_str(if secret { "…" } else { part });
        hide = matches!(
            part,
            "s" | "share" | "invite" | "token" | "reset" | "verify" | "user" | "users" | "u"
        );
    }
    if out.is_empty() {
        out.push('/');
    }
    out.chars().filter(|c| !c.is_control()).collect()
}

fn source(rules: &Rules<'_>, ip: &str, path: &str, agent: &str, probe: bool) -> &'static str {
    let agent = agent.to_lowercase();
    if rules.settings.devices.contains_key(ip) {
        return "device";
    }
    match rules.places.of(ip) {
        Place::Server => "server",
        Place::Home => "home",
        Place::Outside if probe => "scanner",
        Place::Outside
            if path.starts_with("/_matrix/federation") || path.starts_with("/_matrix/key") =>
        {
            "matrix"
        }
        Place::Outside if BOTS.iter().any(|b| agent.contains(b)) => "bot",
        Place::Outside if APPS.iter().any(|a| agent.contains(a)) => "app",
        Place::Outside if agent.starts_with("mozilla/") => "browser",
        Place::Outside => "other",
    }
}

fn verdict(line: &Line, probe: bool) -> &'static str {
    let to_login = || {
        line.resp_headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("location"))
            .flat_map(|(_, v)| v)
            .any(|v| v.contains("?rd=") || v.contains("&rd="))
    };
    match line.status {
        // The browser or app went away before the answer (a closed long poll).
        0 | 499 => "aborted",
        500.. => "failed",
        302 | 303 if to_login() => "login",
        401 | 403 | 429 => "refused",
        400.. if probe => "refused",
        400.. => "missing",
        _ => "ok",
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // checked first
fn millis(seconds: f64) -> Option<u32> {
    let ms = seconds * 1000.0;
    (0.0..4_000_000_000.0).contains(&ms).then_some(ms as u32)
}

/// The service the requests to the cockpit itself are counted under, whatever
/// log they stand in, so that the page can leave them out (V-468).
pub const COCKPIT: &str = "cockpit";

/// A host name without its port.
fn bare(host: &str) -> &str {
    host.rsplit_once(':')
        .filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit()))
        .map_or(host, |(name, _)| name)
}

/// What only the live view shows, because nothing there is kept.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Live {
    /// Method and the whole path, without the query.
    pub line: String,
    /// Who was logged in, as far as the answer says it.
    pub user: String,
}

/// The most characters of a path the live view shows.
const WHOLE: usize = 600;

/// The path as asked for; only what opens a link by itself becomes `…`.
fn whole(uri: &str) -> String {
    let path = uri.split(['?', '#']).next().unwrap_or("");
    let mut out = String::new();
    // `link`: the next part opens a share. `rest`: all that follows does.
    let (mut link, mut rest) = (false, false);
    for part in path.split('/').filter(|p| !p.is_empty()) {
        out.push('/');
        // Share links, password resets and long random names.
        let random = part.len() >= 15
            && !part.contains(['.', '%'])
            && part.bytes().any(|b| b.is_ascii_digit())
            && part.bytes().any(|b| b.is_ascii_uppercase())
            && part.bytes().any(|b| b.is_ascii_lowercase());
        out.push_str(if link || rest || random { "…" } else { part });
        link = part == "s" || (part == "files" && out.contains("/public.php/dav/"));
        rest |= matches!(part, "reset" | "verify" | "invite" | "token");
    }
    if out.is_empty() {
        out.push('/');
    }
    out.chars()
        .filter(|c| !c.is_control())
        .take(WHOLE)
        .collect()
}

/// Nextcloud names the user in every answer; where it does not, a `WebDAV`
/// path that was let through does.
fn user(line: &Line) -> String {
    let said = line
        .resp_headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("x-user-id"))
        .and_then(|(_, v)| v.first())
        .map(String::as_str);
    let asked = || {
        if line.status >= 400 {
            return None;
        }
        let path = line.request.uri.split('?').next().unwrap_or("");
        let (_, dav) = path.split_once("/remote.php/dav/")?;
        let mut parts = dav.split('/');
        match parts.next()? {
            "files" | "uploads" | "versions" | "trashbin" | "calendars" => parts.next(),
            "addressbooks" => (parts.next()? == "users").then(|| parts.next())?,
            _ => None,
        }
    };
    said.or(Some(line.user_id.as_str()).filter(|u| !u.is_empty()))
        .or_else(asked)
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect()
}

/// One line of an access log.
#[must_use]
pub fn parse(text: &[u8], stack: &str, rules: &Rules<'_>) -> Option<Request> {
    parse_live(text, stack, rules).map(|(request, _)| request)
}

/// The same, with what the live view shows besides.
#[must_use]
pub fn parse_live(text: &[u8], stack: &str, rules: &Rules<'_>) -> Option<(Request, Live)> {
    let line: Line = serde_json::from_slice(text).ok()?;
    #[allow(clippy::cast_possible_truncation)] // a time in seconds
    let time = (1.0e9..1.0e11)
        .contains(&line.ts)
        .then_some(line.ts as i64)?;
    let ip = if line.request.client_ip.is_empty() {
        &line.request.remote_ip
    } else {
        &line.request.client_ip
    };
    let path = line.request.uri.split('?').next().unwrap_or("");
    let lower = path.to_lowercase();
    // WordPress has these pages itself.
    let probe = line.status >= 400 && PROBES.iter().any(|p| lower.contains(p));
    let agent = line
        .request
        .headers
        .get("User-Agent")
        .and_then(|v| v.first())
        .map_or("", String::as_str);
    let waits =
        matches!(line.status, 0 | 101 | 499) || path.ends_with("/sync") || path.ends_with("/ws");
    let method: String = line
        .request
        .method
        .chars()
        .filter(char::is_ascii_alphabetic)
        .take(10)
        .collect();
    let seen = Live {
        line: format!("{method} {}", whole(&line.request.uri)),
        user: user(&line),
    };
    let request = Request {
        time,
        stack: match &rules.settings.host {
            Some(own) if bare(own).eq_ignore_ascii_case(bare(&line.request.host)) => COCKPIT,
            _ => stack,
        }
        .to_owned(),
        source: source(rules, ip, path, agent, probe).to_owned(),
        who: rules.settings.devices.get(ip).cloned().unwrap_or_default(),
        ip: ip.clone(),
        program: program(agent),
        verdict: verdict(&line, probe).to_owned(),
        line: format!("{method} {}", short(&line.request.uri)),
        status: line.status,
        ms: if waits { None } else { millis(line.duration) },
        bytes: line.size,
        up: line.bytes_read,
    };
    Some((request, seen))
}

/// The project a log belongs to: the configuration first, then a project or
/// a container with that name, then the closest one.
#[must_use]
pub fn stack_of(log: &str, settings: &Settings, found: &Found) -> Option<String> {
    if let Some(name) = settings.logs.get(log) {
        return Some(name.clone());
    }
    if found.stacks.contains_key(log) {
        return Some(log.to_owned());
    }
    if let Some(stack) = found.stack_of(log) {
        return Some(stack.to_owned());
    }
    let begins = |a: &str, b: &str| a.strip_prefix(b).is_some_and(|rest| rest.starts_with('-'));
    found
        .stacks
        .iter()
        .find(|(id, stack)| {
            begins(log, id)
                || begins(id, log)
                || stack
                    .containers
                    .iter()
                    .any(|c| c.name.ends_with(&format!("-{log}")))
        })
        .map(|(id, _)| id.clone())
}

/// Whole lines from `at` on; returns them and where they end.
pub(super) fn read_from(file: &Path, at: u64) -> std::io::Result<(Vec<u8>, u64)> {
    let mut open = File::open(file)?;
    open.seek(SeekFrom::Start(at))?;
    let mut data = Vec::new();
    open.take(CHUNK).read_to_end(&mut data)?;
    let end = data.iter().rposition(|b| *b == b'\n').map_or(0, |p| p + 1);
    data.truncate(end);
    Ok((data, at + end as u64))
}

/// The regular files of a folder with their inode.
pub(super) fn files(folder: &Path) -> Vec<(PathBuf, u64, u64)> {
    let mut found: Vec<_> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
        .filter_map(|entry| {
            let meta = fs::symlink_metadata(entry.path()).ok()?;
            meta.file_type()
                .is_file()
                .then(|| (entry.path(), meta.ino(), meta.len()))
        })
        .collect();
    found.sort();
    found
}

/// The live access logs: file, name of the log, inode, size.
pub(super) fn logs(env: &Env<'_>) -> Vec<(PathBuf, String, u64, u64)> {
    env.settings
        .caddy_logs
        .iter()
        .flat_map(|folder| {
            files(
                &env.paths
                    .root()
                    .join(folder.strip_prefix("/").unwrap_or(folder)),
            )
        })
        .filter_map(|(file, inode, size)| {
            let log = file.file_name()?.to_str()?.strip_suffix(SUFFIX)?.to_owned();
            Some((file, log, inode, size))
        })
        .collect()
}

/// Reads everything new.
///
/// # Errors
/// The database cannot be written.
pub fn follow(env: &Env<'_>, store: &Store, found: &Found, places: &Places) -> Result<Outcome> {
    let mut outcome = Outcome::default();
    let rules = Rules {
        settings: env.settings,
        places,
    };
    for folder in &env.settings.caddy_logs {
        let folder = env
            .paths
            .root()
            .join(folder.strip_prefix("/").unwrap_or(folder));
        let all = files(&folder);
        for (file, inode, size) in &all {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            let Some(log) = name.strip_suffix(SUFFIX) else {
                continue;
            };
            outcome.logs += 1;
            let stack = stack_of(log, env.settings, found).unwrap_or_else(|| {
                outcome.unknown.push(log.to_owned());
                log.to_owned()
            });
            outcome.stacks.insert(log.to_owned(), stack.clone());
            let key = file.display().to_string();
            // The rest of the file that was rotated away comes first.
            let mut parts: Vec<(&Path, u64, u64)> = Vec::new();
            match store.position(&key) {
                Some((old, at)) if old == *inode && at <= *size => parts.push((file, *inode, at)),
                Some((old, at)) if old != *inode => {
                    if let Some((rotated, _, len)) = all.iter().find(|(_, i, _)| *i == old)
                        && at < *len
                        && rotated.extension().is_some_and(|e| e == "log")
                    {
                        parts.push((rotated, old, at));
                    }
                    parts.push((file, *inode, 0));
                }
                _ => parts.push((file, *inode, 0)),
            }
            for (part, inode, at) in parts {
                let Ok((data, end)) = read_from(part, at) else {
                    continue;
                };
                let mut requests = Vec::new();
                for line in data.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
                    match parse(line, &stack, &rules) {
                        Some(request) => requests.push(request),
                        None => outcome.unread += 1,
                    }
                }
                outcome.lines += requests.len();
                store.add(&requests, &key, inode, end)?;
            }
        }
    }
    Ok(outcome)
}
