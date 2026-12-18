//! Watching versions (V-093): the files in `/etc/axiom/versions.d` say, for
//! each software, where its newest version and its running version come
//! from and when a difference is worth a message. Once a day every newest
//! version is fetched into a cache; the monitor derives its findings from
//! the cache and the running versions on every run, so nothing is lost
//! when a run fails.

pub mod parse;
pub mod source;
pub mod spec;

use crate::exec::Runner;
use crate::paths::Paths;
use parse::Version;
use spec::Component;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;

const DAY: i64 = 86_400;
/// A failed fetch is silent; this long without a success is not.
pub const SILENT_LIMIT: i64 = 21 * DAY;

/// The state of one watched component.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// A newer version that the scheme reports.
    Update,
    /// Nothing to report.
    Current,
    /// The running or the newest version could not be determined.
    Unknown,
}

/// One line of the table and the base of the findings.
#[derive(Clone, Debug)]
pub struct Row {
    pub id: String,
    pub title: String,
    pub notify: &'static str,
    pub running: Option<Version>,
    pub latest: Option<Version>,
    pub notes: Option<String>,
    /// No successful fetch for three weeks.
    pub silent: bool,
}

impl Row {
    #[must_use]
    pub fn status(&self, component: &Component) -> Status {
        match (&self.running, &self.latest) {
            (Some(running), Some(latest)) => {
                if component.scheme.reports(running, latest) {
                    Status::Update
                } else {
                    Status::Current
                }
            }
            _ => Status::Unknown,
        }
    }
}

fn cache_path(paths: &Paths) -> std::path::PathBuf {
    paths.state_dir().join("versions-cache")
}

fn read_cache(paths: &Paths) -> BTreeMap<String, String> {
    let Ok(meta) = fs::symlink_metadata(cache_path(paths)) else {
        return BTreeMap::new();
    };
    if !meta.file_type().is_file() {
        return BTreeMap::new();
    }
    fs::read_to_string(cache_path(paths))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

fn epoch(cache: &BTreeMap<String, String>, key: &str) -> Option<i64> {
    cache.get(key)?.parse().ok()
}

/// True once the newest versions are a day old (or were never fetched).
#[must_use]
pub fn due(paths: &Paths, now: i64) -> bool {
    epoch(&read_cache(paths), "checked_at").is_none_or(|t| now - t >= DAY || t > now)
}

/// Fetches the newest version of every component into the cache. A failed
/// fetch keeps the old value. A new newest version is recorded as an event.
pub fn refresh(
    runner: &dyn Runner,
    paths: &Paths,
    components: &[Component],
    now: i64,
    history: Option<&crate::history::History>,
) {
    let old = read_cache(paths);
    let fetched: Vec<Option<Version>> = std::thread::scope(|scope| {
        let handles: Vec<_> = components
            .iter()
            .map(|c| scope.spawn(move || source::latest(runner, c)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().ok().flatten())
            .collect()
    });
    let mut text = format!("checked_at={now}\n");
    for (component, found) in components.iter().zip(&fetched) {
        let id = &component.id;
        let since = epoch(&old, &format!("since.{id}")).unwrap_or(now);
        let _ = writeln!(text, "since.{id}={since}");
        match found {
            Some(version) => {
                let _ = writeln!(text, "ok.{id}={now}\nlatest.{id}={}", version.text);
                let before = old.get(&format!("latest.{id}"));
                if before.is_some_and(|b| *b != version.text)
                    && let Some(history) = history
                {
                    use serde_json::Value;
                    let _ = history.try_record(
                        now,
                        "version_found",
                        None,
                        &[
                            ("component", Value::from(id.as_str())),
                            ("latest", Value::from(version.text.as_str())),
                            ("previous", Value::from(before.map_or("", String::as_str))),
                        ],
                    );
                }
            }
            None => {
                for key in ["ok", "latest"] {
                    if let Some(value) = old.get(&format!("{key}.{id}")) {
                        let _ = writeln!(text, "{key}.{id}={value}");
                    }
                }
            }
        }
    }
    let _ = crate::fsutil::write_atomic(&cache_path(paths), text.as_bytes(), 0o600);
}

/// The table: cached newest versions and freshly read running versions.
#[must_use]
pub fn rows(
    runner: &dyn Runner,
    paths: &Paths,
    components: &[Component],
    now: i64,
) -> Vec<(Row, Status)> {
    let cache = read_cache(paths);
    components
        .iter()
        .map(|c| {
            let latest = cache
                .get(&format!("latest.{}", c.id))
                .and_then(|t| parse::parse(t, None));
            let last_ok = epoch(&cache, &format!("ok.{}", c.id))
                .or_else(|| epoch(&cache, &format!("since.{}", c.id)));
            let row = Row {
                id: c.id.clone(),
                title: c.title.clone(),
                notify: c.scheme.name(),
                running: source::running(runner, paths, c),
                notes: c
                    .notes
                    .as_ref()
                    .zip(latest.as_ref())
                    .map(|(n, l)| n.replace("{latest}", &l.text)),
                silent: last_ok.is_some_and(|t| now - t > SILENT_LIMIT),
                latest,
            };
            let status = row.status(c);
            (row, status)
        })
        .collect()
}

fn shown(version: Option<&Version>) -> String {
    version.map_or_else(|| "?".to_owned(), Version::dotted)
}

/// `axiom versions`: one line per component.
#[must_use]
pub fn table(rows: &[(Row, Status)]) -> String {
    let width = rows
        .iter()
        .map(|(r, _)| r.title.len())
        .max()
        .unwrap_or(4)
        .max(4);
    let mut out = format!(
        "{:<width$}  {:<12}  {:<12}  {:<6}  STATE\n",
        "NAME", "RUNNING", "LATEST", "NOTIFY"
    );
    for (row, status) in rows {
        let state = match (status, row.silent) {
            (_, true) => "no newest version for 3 weeks",
            (Status::Update, _) => "update",
            (Status::Current, _) => "ok",
            (Status::Unknown, _) if row.running.is_none() => "running version unknown",
            (Status::Unknown, _) => "newest version not fetched yet",
        };
        let _ = writeln!(
            out,
            "{:<width$}  {:<12}  {:<12}  {:<6}  {state}",
            row.title,
            shown(row.running.as_ref()),
            shown(row.latest.as_ref()),
            row.notify,
        );
    }
    out
}
