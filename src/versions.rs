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
use parse::{Scheme, Version};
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
    /// The first words of the release notes page of the newest version.
    pub excerpt: Option<String>,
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

/// How much of the release notes the message shows.
const EXCERPT_CHARS: usize = 400;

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
    crate::kv::pairs(&fs::read_to_string(cache_path(paths)).unwrap_or_default())
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

fn epoch(cache: &BTreeMap<String, String>, key: &str) -> Option<i64> {
    cache.get(key)?.parse().ok()
}

/// Whether this version of AXIOM filled the cache. What an older one read may
/// be wrong in a way that is repaired by now (V-321).
fn own(cache: &BTreeMap<String, String>) -> bool {
    cache.get("axiom").is_some_and(|v| v == crate::version())
}

/// The cache line that says which version an image digest is (V-322).
fn digest_key(id: &str, digest: &str) -> String {
    format!("digest.{id}.{digest}")
}

/// True once the newest versions are a day old, were never fetched or were
/// read by another version of AXIOM.
#[must_use]
pub fn due(paths: &Paths, now: i64) -> bool {
    let cache = read_cache(paths);
    !own(&cache) || epoch(&cache, "checked_at").is_none_or(|t| now - t >= DAY || t > now)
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
    let fetched: Vec<Option<(Version, Option<String>)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = components
            .iter()
            .map(|c| {
                scope.spawn(move || {
                    let version = source::latest(runner, c)?;
                    let digest = match &c.running {
                        spec::Running::Image { image, .. } => {
                            source::digest(runner, image, &version)
                        }
                        _ => None,
                    };
                    Some((version, digest))
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().ok().flatten())
            .collect()
    });
    let same_reader = own(&old);
    let mut text = format!("checked_at={now}\naxiom={}\n", crate::version());
    for (component, found) in components.iter().zip(&fetched) {
        let id = &component.id;
        let since = epoch(&old, &format!("since.{id}")).unwrap_or(now);
        let _ = writeln!(text, "since.{id}={since}");
        // Every digest seen so far stays: an older version may still run.
        let new_key = found
            .as_ref()
            .and_then(|(_, digest)| digest.as_ref())
            .map(|digest| digest_key(id, digest));
        for (key, version) in &old {
            if key.starts_with(&digest_key(id, "")) && new_key.as_ref() != Some(key) {
                let _ = writeln!(text, "{key}={version}");
            }
        }
        match found {
            Some((version, _)) => {
                if let Some(key) = &new_key {
                    let _ = writeln!(text, "{key}={}", version.text);
                }
                let _ = writeln!(text, "ok.{id}={now}\nlatest.{id}={}", version.text);
                let before = old.get(&format!("latest.{id}"));
                // The release notes are read once per new version.
                let excerpt = match (
                    &component.notes,
                    same_reader && before.is_some_and(|b| *b == version.text),
                ) {
                    (Some(_), true) => old.get(&format!("excerpt.{id}")).cloned(),
                    (Some(notes), false) => source::excerpt(
                        runner,
                        &notes.replace("{latest}", &version.text),
                        EXCERPT_CHARS,
                    ),
                    (None, _) => None,
                };
                if let Some(excerpt) = excerpt {
                    let _ = writeln!(text, "excerpt.{id}={excerpt}");
                }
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
                for key in ["ok", "latest", "excerpt"] {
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
                excerpt: cache.get(&format!("excerpt.{}", c.id)).cloned(),
                silent: last_ok.is_some_and(|t| now - t > SILENT_LIMIT),
                latest,
            };
            let status = row.status(c);
            (row, status)
        })
        .collect()
}

fn installed_path(paths: &Paths) -> std::path::PathBuf {
    paths.state_dir().join("versions-installed")
}

/// This long without a readable running version is worth a note.
const UNREAD_LIMIT: i64 = 3 * DAY;

/// Remembers since when a running version cannot be read (V-323).
pub fn record_unread(paths: &Paths, rows: &[(Row, Status)], now: i64) {
    let known: BTreeMap<String, String> =
        crate::kv::pairs(&crate::kv::read(&installed_path(paths)).unwrap_or_default())
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
    let mut state = known.clone();
    state.retain(|key, _| !key.starts_with("unread."));
    for (row, _) in rows.iter().filter(|(row, _)| row.running.is_none()) {
        let key = format!("unread.{}", row.id);
        let since = known.get(&key).cloned().unwrap_or_else(|| now.to_string());
        state.insert(key, since);
    }
    if state != known {
        write_state(paths, &state);
    }
}

/// The titles of the components whose running version could not be read for
/// three days, each with the time since when.
#[must_use]
pub fn unread(paths: &Paths, now: i64) -> Vec<(String, i64)> {
    let state = crate::kv::read(&installed_path(paths)).unwrap_or_default();
    spec::load(paths)
        .components
        .into_iter()
        .filter_map(|c| {
            let since = crate::kv::number(&state, &format!("unread.{}", c.id))?;
            (now - since >= UNREAD_LIMIT).then_some((c.title, since))
        })
        .collect()
}

/// Once a day: the installed version of every component goes into the
/// history (event `inst`: `component`, `v`, and `ov` after a change), also
/// when nothing changed. A reading that fails never replaces the last known
/// value; it is an event of its own (`inst_miss`), so a gap can be seen.
/// This is the running side of the table above, not a second source logic.
pub fn record_installed(
    paths: &Paths,
    rows: &[(Row, Status)],
    now: i64,
    history: Option<&crate::history::History>,
) {
    use serde_json::Value;
    let Some(history) = history else {
        return;
    };
    let mut state = fs::read_to_string(installed_path(paths))
        .map(|text| {
            crate::kv::pairs(&text)
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect::<BTreeMap<_, _>>()
        })
        .unwrap_or_default();
    let day = (now / DAY).to_string();
    if state.get("day") == Some(&day) {
        return;
    }
    for (row, _) in rows {
        let key = format!("v.{}", row.id);
        let component = Value::from(row.id.as_str());
        if let Some(running) = &row.running {
            let mut fields = vec![
                ("component", component),
                ("v", Value::from(running.text.as_str())),
            ];
            if let Some(before) = state.get(&key).filter(|b| **b != running.text) {
                fields.push(("ov", Value::from(before.as_str())));
            }
            let _ = history.try_record(now, "inst", None, &fields);
            state.insert(key, running.text.clone());
        } else {
            let _ = history.try_record(now, "inst_miss", None, &[("component", component)]);
        }
    }
    state.insert("day".to_owned(), day);
    write_state(paths, &state);
}

/// One jump of a running version since the night before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Jump {
    pub id: String,
    pub title: String,
    pub old: String,
    pub new: String,
    pub major: bool,
}

/// The jumps since the last night (V-262): what runs now against what ran
/// then (`night.<id>` in the installed versions). A component watched for
/// major versions jumps only on those, any other also on a minor one. A
/// version that cannot be read keeps the old record.
pub fn night_jumps(runner: &dyn Runner, paths: &Paths, components: &[Component]) -> Vec<Jump> {
    let known: BTreeMap<String, String> =
        crate::kv::pairs(&crate::kv::read(&installed_path(paths)).unwrap_or_default())
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
    let mut state = known.clone();
    let mut jumps = Vec::new();
    for component in components {
        let Some(running) = source::running(runner, paths, component) else {
            continue;
        };
        let key = format!("night.{}", component.id);
        let reach = match component.scheme {
            Scheme::Major => Scheme::Major,
            _ => Scheme::Minor,
        };
        if let Some(old) = known.get(&key).and_then(|t| parse::parse(t, None))
            && reach.reports(&old, &running)
        {
            jumps.push(Jump {
                id: component.id.clone(),
                title: component.title.clone(),
                old: old.text.clone(),
                new: running.text.clone(),
                major: Scheme::Major.reports(&old, &running),
            });
        }
        state.insert(key, running.text);
    }
    if state != known {
        write_state(paths, &state);
    }
    jumps
}

fn write_state(paths: &Paths, state: &BTreeMap<String, String>) {
    let mut text = String::new();
    for (k, v) in state {
        let _ = writeln!(text, "{k}={v}");
    }
    let _ = crate::fsutil::write_atomic(&installed_path(paths), text.as_bytes(), 0o600);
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

/// The example files that ship with AXIOM (name, text).
const EXAMPLES: [(&str, &str); 10] = [
    (
        "authelia.toml",
        include_str!("versions/examples/authelia.toml"),
    ),
    ("lk-jwt.toml", include_str!("versions/examples/lk-jwt.toml")),
    ("mas.toml", include_str!("versions/examples/mas.toml")),
    ("debian.toml", include_str!("versions/examples/debian.toml")),
    (
        "element-web.toml",
        include_str!("versions/examples/element-web.toml"),
    ),
    (
        "headscale.toml",
        include_str!("versions/examples/headscale.toml"),
    ),
    ("immich.toml", include_str!("versions/examples/immich.toml")),
    (
        "livekit.toml",
        include_str!("versions/examples/livekit.toml"),
    ),
    (
        "postgres.toml",
        include_str!("versions/examples/postgres.toml"),
    ),
    (
        "synapse.toml",
        include_str!("versions/examples/synapse.toml"),
    ),
];

/// Examples as they were shipped before. A file that still reads like this
/// was never touched by the operator and gets the new text.
const FORMER: [(&str, &str); 1] = [(
    "lk-jwt.toml",
    include_str!("versions/examples/lk-jwt.before.toml"),
)];

/// What `install_examples` did, as log lines.
///
/// Missing example files are written; a file that exists and differs is
/// kept as it is (the operator's version wins), and said so.
///
/// # Errors
/// Fails if the directory or a file cannot be written.
pub fn install_examples(paths: &Paths) -> crate::error::Result<Vec<String>> {
    let dir = paths.versions_dir();
    let mut lines = Vec::new();
    for (name, text) in EXAMPLES {
        let file = dir.join(name);
        match fs::read_to_string(&file) {
            Ok(existing) if existing == text => {}
            Ok(existing) if FORMER.contains(&(name, existing.as_str())) => {
                crate::fsutil::write_atomic(&file, text.as_bytes(), 0o644)?;
                lines.push(format!("{}: updated to the new example.", file.display()));
            }
            Ok(_) => lines.push(format!(
                "{}: differs from the example, kept.",
                file.display()
            )),
            Err(_) if file.exists() => {
                lines.push(format!("{}: not readable, kept.", file.display()));
            }
            Err(_) => {
                fs::create_dir_all(&dir)?;
                crate::fsutil::write_atomic(&file, text.as_bytes(), 0o644)?;
                lines.push(format!("{}: created from the example.", file.display()));
            }
        }
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn the_shipped_examples_are_valid_files() {
        let b = Bench::new();
        let lines = install_examples(&b.paths).unwrap();
        assert_eq!(lines.len(), 10);
        let loaded = spec::load(&b.paths);
        assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
        assert_eq!(loaded.components.len(), 10);
    }

    #[test]
    fn a_changed_file_is_kept_and_nothing_is_overwritten() {
        let b = Bench::new();
        install_examples(&b.paths).unwrap();
        let mine = b.paths.versions_dir().join("immich.toml");
        fs::write(&mine, "# mine\n").unwrap();
        let lines = install_examples(&b.paths).unwrap();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("differs from the example, kept"));
        assert_eq!(fs::read_to_string(&mine).unwrap(), "# mine\n");
        // A removed example is not an error: it comes back.
        fs::remove_file(&mine).unwrap();
        assert!(install_examples(&b.paths).unwrap()[0].contains("created"));
    }

    #[test]
    fn what_another_version_of_axiom_read_is_fetched_again() {
        // Server 2026-12-23: "Element Web: 2 is out" (the tag of a module) and
        // the menu of a page stayed after the update that had repaired both.
        let b = Bench::new();
        let write = |axiom: &str| {
            b.write(
                "var/lib/axiom/versions-cache",
                &format!("checked_at=1000\n{axiom}latest.x=2\n"),
            );
        };
        write("");
        assert!(due(&b.paths, 1060));
        write("axiom=0.0.1\n");
        assert!(due(&b.paths, 1060));
        write(&format!("axiom={}\n", crate::version()));
        assert!(!due(&b.paths, 1060));
        assert!(due(&b.paths, 1000 + DAY));
    }

    #[test]
    fn an_untouched_former_example_is_updated() {
        let b = Bench::new();
        b.write("etc/axiom/versions.d/lk-jwt.toml", FORMER[0].1);
        let lines = install_examples(&b.paths).unwrap();
        assert!(
            lines
                .iter()
                .any(|l| l.contains("updated to the new example"))
        );
        let text = fs::read_to_string(b.paths.versions_dir().join("lk-jwt.toml")).unwrap();
        assert!(text.contains("from = \"image\""), "{text}");
        assert!(install_examples(&b.paths).unwrap().is_empty());
    }

    #[test]
    fn a_running_version_that_stays_unreadable_is_noted_after_three_days() {
        let b = Bench::new();
        install_examples(&b.paths).unwrap();
        let start = 1_797_000_000;
        let miss = [row("lk-jwt", None), row("mas", Some("1.31.1"))];
        record_unread(&b.paths, &miss, start);
        record_unread(&b.paths, &miss, start + 2 * DAY);
        assert!(unread(&b.paths, start + 2 * DAY).is_empty());
        let since = vec![("lk-jwt".to_owned(), start)];
        assert_eq!(unread(&b.paths, start + 3 * DAY), since);
        let zone = jiff::tz::TimeZone::UTC;
        let status = crate::monitor::status(&b.paths, &zone, start + 3 * DAY);
        assert!(status.contains("monitor-open-problems: none\n"), "{status}");
        assert!(
            status.contains(
                "unreadable-versions: 1\n  lk-jwt: the running version cannot be read since 20"
            ),
            "{status}"
        );
        // Readable again: the note is gone at once.
        record_unread(&b.paths, &[row("lk-jwt", Some("0.11.0"))], start + 3 * DAY);
        assert!(unread(&b.paths, start + 9 * DAY).is_empty());
    }

    fn row(id: &str, running: Option<&str>) -> (Row, Status) {
        (
            Row {
                id: id.to_owned(),
                title: id.to_owned(),
                notify: "minor",
                running: running.and_then(|t| parse::parse(t, None)),
                latest: None,
                notes: None,
                excerpt: None,
                silent: false,
            },
            Status::Unknown,
        )
    }

    fn kinds(history: &crate::history::History) -> Vec<(String, String)> {
        history
            .events(&crate::history::Query {
                kind: None,
                since: None,
                until: None,
            })
            .unwrap()
            .into_iter()
            .map(|e| {
                (
                    e.kind,
                    e.data
                        .iter()
                        .map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or("")))
                        .collect::<Vec<_>>()
                        .join(" "),
                )
            })
            .collect()
    }

    #[test]
    fn the_installed_versions_are_recorded_once_a_day_with_the_change_and_the_gaps() {
        let b = Bench::new();
        let history = crate::history::History::open(&b.paths.history_db()).unwrap();
        let day = 1_797_000_000 / DAY * DAY;
        record_installed(
            &b.paths,
            &[row("nc", Some("31.0.5")), row("db", None)],
            day,
            Some(&history),
        );
        // The same day again: nothing is recorded twice.
        record_installed(
            &b.paths,
            &[row("nc", Some("31.0.5"))],
            day + 600,
            Some(&history),
        );
        // The next day: unchanged is recorded too, a failed reading keeps the last value.
        record_installed(
            &b.paths,
            &[row("nc", Some("31.0.5")), row("db", None)],
            day + DAY,
            Some(&history),
        );
        // Then a change shows both versions.
        record_installed(
            &b.paths,
            &[row("nc", Some("31.0.6"))],
            day + 2 * DAY,
            Some(&history),
        );
        let found = kinds(&history);
        assert_eq!(
            found
                .iter()
                .map(|(k, d)| format!("{k}:{d}"))
                .collect::<Vec<_>>(),
            [
                "inst:component=nc v=31.0.5",
                "inst_miss:component=db",
                "inst:component=nc v=31.0.5",
                "inst_miss:component=db",
                "inst:component=nc v=31.0.6 ov=31.0.5",
            ]
        );
    }
}
