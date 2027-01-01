//! The state machine: failure counters, thresholds, reminders, recovery and
//! delivery of the messages; plus `status`, `hold` and `release`.

use super::causes::Causes;
use super::layout;
use super::{CheckResult, Settings};
use crate::error::{Error, Result};
use crate::fsutil;
use crate::log::Logger;
use crate::notify::{Channel, Level, Notify, Why};
use crate::paths::Paths;
use crate::timefmt::format_epoch;
use jiff::tz::TimeZone;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

/// Seconds between delivery attempts after a failed one.
const DELIVERY_RETRY: i64 = 3600;
/// Entries that no run reported on (maintenance, hidden by another failure)
/// are dropped after a week.
const FORGET_AFTER: i64 = 604_800;
/// Longest `hold`, in minutes.
const HOLD_MAX_MINUTES: u64 = 1440;
/// V-226: a check that fails again within this time after its recovery is
/// still the same problem and sends no second alert.
const FLAP_WINDOW: i64 = 6 * 3600;

/// Checks whose failure means that data is in danger: only these are
/// reminded of every day (V-227).
fn at_risk(key: &str, detail: &str) -> bool {
    const PREFIXES: [&str; 4] = ["mount:", "raid:", "disk:", "backup:"];
    const KEYS: [&str; 7] = [
        "run:missed",
        "offsite:pull",
        "pi:pull",
        "pi:smart",
        "pi:smart-read",
        "pi:smart-counters",
        "pi:btrfs",
    ];
    PREFIXES.iter().any(|p| key.starts_with(p))
        || KEYS.contains(&key)
        || (key.starts_with("health:") && detail.starts_with("critical:"))
        || (key.starts_with("borgcheck:") && detail.contains("failed"))
}

/// News rather than faults (V-229): a changed text is a new release and is
/// told once.
fn is_news(key: &str) -> bool {
    key.starts_with(VERSIONS_PREFIX) || key.starts_with("upstream:")
}

/// A newer version of a watched program: something to know, no problem
/// (V-320).
pub(super) fn is_new_version(key: &str) -> bool {
    key.starts_with(VERSIONS_PREFIX) && key.ends_with(":update")
}

/// The finding of a new version without the words of the release notes.
fn without_excerpt(detail: &str) -> &str {
    let notes = detail.find("): ").unwrap_or(detail.len());
    detail[notes..]
        .find(" - ")
        .map_or(detail, |at| &detail[..notes + at])
}

pub(crate) fn state_file(paths: &Paths, name: &str) -> PathBuf {
    paths.state_dir().join(name)
}

/// One tracked problem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub count: u64,
    pub first: i64,
    /// Time of the delivered alert; 0 = not yet alerted.
    pub alerted: i64,
    /// Time of the monitor's last message; 0 with `alerted` set: whoever
    /// failed has reported it, the monitor said nothing (V-228).
    pub last_alert: i64,
    pub last_seen: i64,
    pub detail: String,
    /// Since when the check passes again; 0 = it does not (V-226).
    pub recovered: i64,
}

impl Entry {
    /// Reported and not over.
    #[must_use]
    pub fn open(&self) -> bool {
        self.alerted > 0 && self.recovered == 0
    }
}

/// The keys an evaluation found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Evaluation {
    pub new: Vec<String>,
    pub remind: Vec<String>,
    pub recovered: Vec<String>,
}

/// The persisted problem table (`monitor-state.tsv`).
#[derive(Clone, Debug, Default)]
pub struct Store {
    entries: BTreeMap<String, Entry>,
}

impl Store {
    /// Loads the table; malformed lines are skipped (returned as a count).
    #[must_use]
    pub fn load(path: &Path) -> (Self, usize) {
        Self::try_load(path).unwrap_or_default()
    }

    /// Like [`Store::load`], but an existing file that cannot be read is an
    /// error: a run must not replace the alarm history it could not read.
    ///
    /// # Errors
    /// The file exists but cannot be read.
    pub fn try_load(path: &Path) -> std::io::Result<(Self, usize)> {
        let mut store = Self::default();
        let mut malformed = 0;
        let Ok(meta) = fs::symlink_metadata(path) else {
            return Ok((store, 0));
        };
        if !meta.file_type().is_file() {
            return Ok((store, 0));
        }
        let text = fs::read_to_string(path)?;
        for line in text.lines().filter(|l| !l.is_empty()) {
            let fields: Vec<&str> = line.splitn(8, '\t').collect();
            let numbers: Option<Vec<i64>> = fields
                .iter()
                .skip(1)
                .take(5)
                .map(|f| {
                    (!f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()))
                        .then(|| f.parse().ok())
                        .flatten()
                })
                .collect();
            match numbers {
                Some(n) if n.len() == 5 && !fields[0].is_empty() => {
                    store.entries.insert(
                        fields[0].to_owned(),
                        Entry {
                            count: u64::try_from(n[0]).unwrap_or(0),
                            first: n[1],
                            alerted: n[2],
                            last_alert: n[3],
                            last_seen: n[4],
                            detail: fields.get(6).copied().unwrap_or("").to_owned(),
                            recovered: fields.get(7).and_then(|f| f.parse().ok()).unwrap_or(0),
                        },
                    );
                }
                _ => malformed += 1,
            }
        }
        Ok((store, malformed))
    }

    /// Writes the table atomically.
    ///
    /// # Errors
    /// Failure if the file cannot be written.
    pub fn save(&self, path: &Path) -> Result<()> {
        let mut text = String::new();
        for (key, e) in &self.entries {
            let _ = write!(
                text,
                "{key}\t{}\t{}\t{}\t{}\t{}\t{}",
                e.count, e.first, e.alerted, e.last_alert, e.last_seen, e.detail
            );
            if e.recovered > 0 {
                let _ = write!(text, "\t{}", e.recovered);
            }
            text.push('\n');
        }
        fsutil::write_atomic(path, text.as_bytes(), 0o600)
            .map_err(|e| Error::failure(format!("Cannot write the monitor state file: {e}")))
    }

    /// The tracked entries.
    #[must_use]
    pub fn entries(&self) -> &BTreeMap<String, Entry> {
        &self.entries
    }

    /// The problem is over: it is remembered for [`FLAP_WINDOW`], so that a
    /// check that flaps does not alert every time (V-226).
    pub(super) fn close(&mut self, key: &str, now: i64) {
        if is_news(key) {
            self.entries.remove(key);
        } else if let Some(e) = self.entries.get_mut(key) {
            e.recovered = now;
            e.count = 0;
        }
    }

    /// The check no longer exists: its entry goes without a message (V-314).
    pub fn forget(&mut self, key: &str) {
        self.entries.remove(key);
    }

    /// Turns `results` into new, repeated and recovered problems.
    pub fn evaluate(
        &mut self,
        results: &[CheckResult],
        settings: &Settings,
        now: i64,
        redact: &dyn Fn(&str) -> String,
    ) -> Evaluation {
        let mut out = Evaluation::default();
        let mut seen = BTreeSet::new();
        // Open problems: (key, at risk, due).
        let mut open: Vec<(String, bool, bool)> = Vec::new();
        for result in results {
            if result.key.is_empty() || result.key.contains('\t') {
                continue;
            }
            seen.insert(result.key.clone());
            if result.ok {
                match self.entries.get_mut(&result.key) {
                    Some(e) if e.open() => out.recovered.push(result.key.clone()),
                    Some(e) if e.recovered > 0 && now - e.recovered < FLAP_WINDOW => e.count = 0,
                    _ => {
                        self.entries.remove(&result.key);
                    }
                }
                continue;
            }
            let detail = redact(&result.detail);
            if let Some(e) = self.entries.get(&result.key)
                && ((e.recovered > 0 && now - e.recovered >= FLAP_WINDOW)
                    || (is_news(&result.key) && e.detail != detail))
            {
                self.entries.remove(&result.key);
            }
            let entry = self.entries.entry(result.key.clone()).or_insert(Entry {
                count: 0,
                first: now,
                alerted: 0,
                last_alert: 0,
                last_seen: now,
                detail: String::new(),
                recovered: 0,
            });
            entry.count += 1;
            if entry.count == 1 {
                entry.first = now;
            }
            entry.last_seen = now;
            entry.detail = detail;
            let threshold = u64::from(result.threshold.unwrap_or(settings.threshold));
            if entry.count < threshold {
                continue;
            }
            entry.recovered = 0;
            if result.told || now - entry.first < result.quiet_for {
                if entry.alerted == 0 {
                    entry.alerted = now;
                }
                continue;
            }
            if entry.last_alert == 0 {
                out.new.push(result.key.clone());
                continue;
            }
            let risk = at_risk(&result.key, &entry.detail);
            let hours = if risk {
                settings.remind_hours
            } else {
                settings.rest_remind_hours
            };
            let due = hours > 0
                && !crate::timefmt::within(
                    entry.last_alert,
                    now,
                    i64::try_from(hours * 3600).unwrap_or(i64::MAX),
                );
            open.push((result.key.clone(), risk, due));
        }
        // V-227: one reminder for all of a class, not one clock per problem.
        for class in [true, false] {
            if open.iter().any(|(_, risk, due)| *risk == class && *due) {
                out.remind.extend(
                    open.iter()
                        .filter(|(_, risk, _)| *risk == class)
                        .map(|(key, _, _)| key.clone()),
                );
            }
        }
        self.entries
            .retain(|key, e| seen.contains(key) || now - e.last_seen <= FORGET_AFTER);
        out
    }
}

/// The findings of the version watcher.
const VERSIONS_PREFIX: &str = "versions:";

/// Splits an evaluation into the version findings and everything else.
fn split_versions(eval: &Evaluation) -> (Evaluation, Evaluation) {
    let part = |keep: bool| {
        let pick = |keys: &[String]| -> Vec<String> {
            keys.iter()
                .filter(|k| k.starts_with(VERSIONS_PREFIX) == keep)
                .cloned()
                .collect()
        };
        Evaluation {
            new: pick(&eval.new),
            remind: pick(&eval.remind),
            recovered: pick(&eval.recovered),
        }
    };
    (part(true), part(false))
}

/// Why the problems of `eval` are an alert.
fn reason(store: &Store, eval: &Evaluation) -> Why {
    let risk = eval.new.iter().chain(&eval.remind).any(|key| {
        let detail = store.entries.get(key).map_or("", |e| e.detail.as_str());
        at_risk(key, detail)
    });
    if risk {
        Why::DataAtRisk
    } else {
        Why::ServiceDown
    }
}

/// What reporting needs.
pub struct Reporter<'a> {
    pub paths: &'a Paths,
    pub notify: &'a dyn Notify,
    pub logger: &'a Logger,
    pub hostname: &'a str,
    pub zone: &'a TimeZone,
    pub now: i64,
}

fn join_keys(keys: &[String]) -> String {
    keys.iter()
        .map(|k| k.replace(':', " "))
        .collect::<Vec<_>>()
        .join(", ")
        .chars()
        .take(120)
        .collect()
}

fn subject_of(keys: &[String], versions: bool) -> String {
    let keys = join_keys(keys);
    if versions {
        format!("Versions: {}", keys.replace("versions ", ""))
    } else {
        format!("Monitoring: {keys}")
    }
}

/// V-323: versions that cannot be compared, because nothing would say so.
fn unreadable_versions(paths: &Paths, zone: &TimeZone, now: i64) -> String {
    let unread = crate::versions::unread(paths, now);
    if unread.is_empty() {
        return String::new();
    }
    let mut out = format!("unreadable-versions: {}\n", unread.len());
    for (title, since) in unread {
        let _ = writeln!(
            out,
            "  {title}: the running version cannot be read since {}; updates are not reported",
            format_epoch(since, zone, "%F")
        );
    }
    out
}

/// How long a consequence keeps quiet after its cause is over: what needed it
/// may start again only now (V-347).
const SETTLE: i64 = 900;

/// The failures that may explain others: open, or over only just now.
fn open_roots(store: &Store, now: i64) -> Vec<String> {
    store
        .entries
        .iter()
        .filter(|(_, e)| {
            e.alerted > 0 && (e.recovered == 0 || (0..SETTLE).contains(&(now - e.recovered)))
        })
        .map(|(k, _)| k.clone())
        .collect()
}

impl Reporter<'_> {
    fn deliver(&self, level: Level, subject: &str, body: &str, html: Option<&str>) -> bool {
        let file = state_file(self.paths, "monitor-delivery-failed");
        if let Some(last) = crate::kv::epoch(&file, "failed_at")
            && crate::timefmt::within(last, self.now, DELIVERY_RETRY)
        {
            self.logger
                .debug("The previous delivery failed recently; the next attempt waits.");
            return false;
        }
        let kept = || fs::read_dir(self.paths.undelivered_dir()).map_or(0, Iterator::count);
        let before = kept();
        let channel = self.notify.notify(level, subject, body, html);
        if channel == Channel::None {
            if fsutil::write_atomic(&file, format!("failed_at={}\n", self.now).as_bytes(), 0o600)
                .is_err()
            {
                self.logger.warn("Cannot record the failed delivery.");
            }
            // A message that waits in `undelivered/` is sent from there; a
            // second copy made here later would arrive twice. One that could
            // not be kept either is repeated here.
            return kept() > before;
        }
        let _ = fs::remove_file(&file);
        true
    }

    /// The message of the version watcher: new, reminded and known ones.
    fn versions_body(&self, store: &Store, lists: &[Vec<String>; 3], tail: &str) -> String {
        let at = |t: i64, p: &str| format_epoch(t, self.zone, p);
        let entries = store.entries();
        let mut body = format!(
            "Host: {}\nTime: {}\n",
            self.hostname,
            at(self.now, "%Y-%m-%d %H:%M:%S %Z")
        );
        let headings = ["Versions:", "Still open (reminder):", "Reported before:"];
        for (n, (heading, keys)) in headings.iter().zip(lists).enumerate() {
            if keys.is_empty() {
                continue;
            }
            let _ = writeln!(body, "\n{heading}");
            for key in keys {
                let e = &entries[key];
                let _ = write!(body, "  - {}: {}", key.replace(':', " "), e.detail);
                if n == 0 {
                    let _ = write!(body, " (since {})", at(e.first, "%d.%m. %H:%M"));
                }
                body.push('\n');
            }
        }
        if !tail.is_empty() {
            let _ = writeln!(body, "\n{tail}");
        }
        body
    }

    /// The message about new and open problems: plain text and, for the
    /// server's own problems, HTML (V-477). Versions stay a plain list.
    fn alert_body(
        &self,
        store: &Store,
        eval: &Evaluation,
        versions: bool,
    ) -> (String, Option<String>) {
        let at = |t: i64, p: &str| format_epoch(t, self.zone, p);
        let entries = store.entries();
        // One cause, one entry: the consequences stand below it.
        let all: Vec<String> = eval.new.iter().chain(&eval.remind).cloned().collect();
        let causes = Causes::of(self.paths);
        let (_, follow) = causes.split(&all, &[]);
        let is_follow_up = |key: &String| follow.contains(&key);
        let new: Vec<&String> = eval.new.iter().filter(|k| !is_follow_up(k)).collect();
        let remind: Vec<&String> = eval.remind.iter().filter(|k| !is_follow_up(k)).collect();
        let item = |key: &String, when: String| {
            let own: Vec<String> = follow
                .iter()
                .filter(|k| causes.explains(key, k))
                .map(|k| (*k).clone())
                .collect();
            let also = if own.is_empty() {
                String::new()
            } else {
                format!("Also because of it: {}", join_keys(&own))
            };
            layout::Item {
                key: key.clone(),
                detail: entries[key].detail.clone(),
                when,
                also,
            }
        };
        // V-242: without a nightly report nobody else names what was held back.
        let roles = crate::roles::Roles::read(self.paths);
        let mut tail = String::new();
        if !remind.is_empty()
            && roles.has(crate::roles::Role::Storage)
            && !roles.has(crate::roles::Role::Service)
        {
            let held = crate::notify::take_suppressed(self.paths);
            if !held.is_empty() {
                tail = format!("Alerts not repeated: {held}");
            }
        }
        let others = entries.iter().filter(|(k, e)| {
            e.open()
                && !eval.new.contains(k)
                && !eval.remind.contains(k)
                // A problem that recovers in this very run is no open one
                // (2026-12-20: a reminder named Immich, which was up).
                && !eval.recovered.contains(k)
                && k.starts_with(VERSIONS_PREFIX) == versions
                && !entries
                    .iter()
                    .any(|(root, e)| e.open() && causes.explains(root, k))
        });
        let others: Vec<(&String, &Entry)> = others.collect();
        if versions {
            let part = |keys: &[&String]| keys.iter().map(|k| (*k).clone()).collect();
            let others: Vec<&String> = others.iter().map(|(k, _)| *k).collect();
            let lists = [part(&new), part(&remind), part(&others)];
            return (self.versions_body(store, &lists, &tail), None);
        }
        let sections = [
            layout::Section {
                heading: "⚠️ New",
                items: new
                    .iter()
                    .map(|k| {
                        item(
                            k,
                            format!("since {}", at(entries[*k].first, "%d.%m. %H:%M")),
                        )
                    })
                    .collect(),
                brief: false,
            },
            layout::Section {
                heading: "⏳ Still open (reminder)",
                items: remind
                    .iter()
                    .map(|k| {
                        let age = crate::timefmt::duration(self.now - entries[*k].first);
                        item(k, format!("open for {age}"))
                    })
                    .collect(),
                brief: false,
            },
            layout::Section {
                heading: "Also open",
                items: others.iter().map(|(k, _)| item(k, String::new())).collect(),
                brief: true,
            },
        ];
        let (text, html) = layout::render(self.hostname, &sections, &tail);
        (text, Some(html))
    }

    /// Reports new problems and recoveries; the state changes only for what
    /// was delivered. The findings of the version watcher go out on their
    /// own, to their own room.
    pub fn report(&self, store: &mut Store, eval: &Evaluation) {
        let mut eval = eval.clone();
        // V-320: an installed update needs no all-clear.
        for key in eval.recovered.extract_if(.., |key| is_new_version(key)) {
            store.close(&key, self.now);
        }
        let (versions, rest): (Evaluation, Evaluation) = split_versions(&eval);
        self.report_part(store, &rest, false);
        self.report_part(store, &versions, true);
    }

    fn report_part(&self, store: &mut Store, eval: &Evaluation, versions: bool) {
        let (alert_level, recovery_level) = if versions {
            (Level::Versions, Level::Versions)
        } else {
            (Level::Alert(reason(store, eval)), Level::Info)
        };
        // V-163: a consequence of a cause that is already reported and still
        // open says nothing new; it counts as reported and gets no message.
        // It has none of its own yet (`last_alert` stays 0), so that it
        // speaks up if it still fails when its cause is over (V-347).
        let causes = Causes::of(self.paths);
        let mut eval = eval.clone();
        let quiet: Vec<String> = {
            let all: Vec<String> = eval.new.iter().chain(&eval.remind).cloned().collect();
            let (_, now) = causes.split(&all, &[]);
            let (_, follow) = causes.split(&all, &open_roots(store, self.now));
            follow
                .into_iter()
                .filter(|k| !now.contains(k))
                .cloned()
                .collect()
        };
        for key in &quiet {
            if let Some(e) = store.entries.get_mut(key) {
                e.alerted = if e.alerted == 0 { self.now } else { e.alerted };
                e.last_alert = if e.last_alert == 0 { 0 } else { self.now };
            }
        }
        eval.new.retain(|k| !quiet.contains(k));
        eval.remind.retain(|k| !quiet.contains(k));
        let eval = &eval;
        if !eval.new.is_empty() || !eval.remind.is_empty() {
            let keys: Vec<String> = eval.new.iter().chain(&eval.remind).cloned().collect();
            let (main, _) = causes.split(&keys, &[]);
            let main: Vec<String> = main.into_iter().cloned().collect();
            let subject = subject_of(&main, versions);
            let (body, html) = self.alert_body(store, eval, versions);
            if self.deliver(alert_level, &subject, &body, html.as_deref()) {
                for key in &eval.new {
                    if let Some(e) = store.entries.get_mut(key) {
                        e.alerted = self.now;
                        e.last_alert = if main.contains(key) { self.now } else { 0 };
                    }
                }
                for key in &eval.remind {
                    if let Some(e) = store.entries.get_mut(key) {
                        e.last_alert = self.now;
                    }
                }
            } else {
                self.logger.warn(
                    "The monitor alert could not be delivered; it is repeated in a later run.",
                );
            }
        }
        // V-209: a recovery after less than a day goes into the next nightly
        // report as one line; only a long problem gets a message of its own.
        let mut eval = eval.clone();
        if !versions {
            let quiet: Vec<String> = eval
                .recovered
                .iter()
                .filter(|key| {
                    let first = store.entries.get(*key).map_or(self.now, |e| e.first);
                    self.now - first < super::digest::OWN_MESSAGE_AFTER
                        && super::digest::add(
                            self.paths,
                            key,
                            &crate::timefmt::duration(self.now - first),
                        )
                })
                .cloned()
                .collect();
            for key in &quiet {
                store.close(key, self.now);
            }
            eval.recovered.retain(|k| !quiet.contains(k));
        }
        if !eval.recovered.is_empty() {
            let subject = format!("Monitoring: recovered - {}", join_keys(&eval.recovered));
            let lines: Vec<(String, String)> = eval
                .recovered
                .iter()
                .map(|key| {
                    let first = store.entries.get(key).map_or(self.now, |e| e.first);
                    (
                        layout::title(key),
                        format!(
                            "problem lasted {}",
                            crate::timefmt::duration(self.now - first)
                        ),
                    )
                })
                .collect();
            let (body, html) = layout::solved(self.hostname, &lines);
            if self.deliver(recovery_level, &subject, &body, Some(&html)) {
                for key in &eval.recovered {
                    store.close(key, self.now);
                }
            } else {
                self.logger.warn(
                    "The recovery message could not be delivered; it is repeated in a later run.",
                );
            }
        }
    }
}

/// The problems that arose since `since` and are open, for the nightly report
/// (V-227), as
/// `container x (since 20.12.), ...`; empty if there are none. What the night
/// itself settles or reports (`run:`, `backup:`, `job:nightly`) is left out:
/// the monitor has not looked at it since. So are the findings of the version
/// watcher (V-318): they have their own room. And what the operator muted or
/// dismissed is not said again.
#[must_use]
pub fn open_summary(paths: &Paths, zone: &TimeZone, since: i64) -> String {
    const SHOWN: usize = 12;
    let (store, _) = Store::load(&state_file(paths, "monitor-state.tsv"));
    let muted = super::muted::Muted::load(paths);
    let items: Vec<String> = store
        .entries
        .iter()
        .filter(|(k, e)| {
            e.open()
                // V-766: what was there at the last report is no news.
                && e.first > since
                && !k.starts_with("run:")
                && !k.starts_with("backup:")
                && !k.starts_with(VERSIONS_PREFIX)
                && k.as_str() != "job:nightly"
                && muted.keys().all(|m| m != k.as_str())
        })
        .map(|(k, e)| {
            format!(
                "{} (since {})",
                k.replace(':', " "),
                format_epoch(e.first, zone, "%d.%m.")
            )
        })
        .collect();
    let mut text = items[..items.len().min(SHOWN)].join(", ");
    if items.len() > SHOWN {
        let _ = write!(text, " and {} more", items.len() - SHOWN);
    }
    text
}

/// An open problem as the status lists it.
fn problem_line(
    key: &str,
    e: &Entry,
    indent: &str,
    muted: &super::muted::Muted,
    zone: &TimeZone,
) -> String {
    let quiet = if muted.dismissed(key) {
        " (dismissed)"
    } else if muted.keys().any(|k| k == key) {
        " (muted)"
    } else {
        ""
    };
    format!(
        "{indent}{}{quiet} since {}: {}",
        key.replace(':', " "),
        format_epoch(e.first, zone, "%F %H:%M"),
        e.detail
    )
}

/// The text of `axiom monitor status` (read-only).
#[must_use]
pub fn status(paths: &Paths, zone: &TimeZone, now: i64) -> String {
    let mut out = String::new();
    let (store, _) = Store::load(&state_file(paths, "monitor-state.tsv"));
    match crate::kv::epoch(&state_file(paths, "monitor-last-run"), "last_run") {
        Some(t) => {
            let _ = writeln!(out, "monitor-last-run: {}s ago", now - t);
        }
        None => out.push_str("monitor-last-run: never\n"),
    }
    match crate::kv::epoch(&state_file(paths, "monitor-hold"), "until") {
        Some(t) if t > now => {
            let _ = writeln!(
                out,
                "monitor-hold: until {}",
                format_epoch(t, zone, "%F %T")
            );
        }
        _ => out.push_str("monitor-hold: none\n"),
    }
    out.push_str(&super::expect::status_line(paths, zone, now));
    let (news, open): (Vec<_>, Vec<_>) = store
        .entries
        .iter()
        .filter(|(_, e)| e.open())
        .partition(|(key, _)| is_new_version(key));
    let pending = store.entries.values().filter(|e| e.alerted == 0).count();
    let watched = store.entries.values().filter(|e| e.recovered > 0).count();
    if open.is_empty() {
        out.push_str("monitor-open-problems: none\n");
    } else {
        let _ = writeln!(out, "monitor-open-problems: {}", open.len());
        let muted = super::muted::Muted::load(paths);
        let line =
            |key: &String, e: &Entry, indent: &str| problem_line(key, e, indent, &muted, zone);
        // V-163: what only follows from an open cause stands below it.
        let running = fs::symlink_metadata(paths.run_marker()).is_ok();
        let keys: Vec<String> = open.iter().map(|(k, _)| (*k).clone()).collect();
        let causes = Causes::of(paths);
        let (_, follow) = causes.split(&keys, &[]);
        let mut lines: Vec<String> = Vec::new();
        for (key, e) in &open {
            if follow.contains(key) {
                continue;
            }
            let mut text = line(key, e, "  ");
            let mut below: Vec<String> = open
                .iter()
                .filter(|(k, _)| causes.explains(key, k))
                .map(|(k, e)| line(k, e, "    "))
                .collect();
            below.sort();
            if !below.is_empty() {
                text.push_str(if running {
                    "\n    (consequences; a run is in progress and may resolve them)"
                } else {
                    "\n    (consequences of the same cause)"
                });
                for l in below {
                    text.push('\n');
                    text.push_str(&l);
                }
            }
            lines.push(text);
        }
        lines.sort();
        for line in lines {
            let _ = writeln!(out, "{line}");
        }
    }
    out.push_str(&super::awaited::status_line(paths));
    if !news.is_empty() {
        let _ = writeln!(out, "new-versions: {}", news.len());
        for (_, e) in news {
            let _ = writeln!(out, "  {}", without_excerpt(&e.detail));
        }
    }
    out.push_str(&unreadable_versions(paths, zone, now));
    if watched > 0 {
        let _ = writeln!(out, "monitor-recovered-lately: {watched}");
    }
    if pending > 0 {
        let _ = writeln!(out, "monitor-failing-below-threshold: {pending}");
    }
    if let Some(t) = crate::kv::epoch(&state_file(paths, "monitor-delivery-failed"), "failed_at") {
        let _ = writeln!(
            out,
            "monitor-delivery: failed at {}; repeating later",
            format_epoch(t, zone, "%F %T")
        );
    }
    let undelivered = fs::read_dir(paths.undelivered_dir()).map_or(0, |dir| {
        dir.filter_map(std::result::Result::ok)
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .count()
    });
    let _ = writeln!(out, "undelivered-messages: {undelivered}");
    out
}

/// Silences alerts for `minutes` (default 60); returns the confirmation.
///
/// # Errors
/// Usage error for a bad number of minutes, failure if the file cannot be written.
pub fn hold(paths: &Paths, zone: &TimeZone, now: i64, minutes: Option<&str>) -> Result<String> {
    let usage = || {
        Error::usage(format!(
            "Usage: axiom monitor hold [MINUTES]; MINUTES must be between 1 and {HOLD_MAX_MINUTES}."
        ))
    };
    let minutes: u64 = match minutes {
        None => 60,
        Some(text) => crate::plain::positive(text, 5).ok_or_else(usage)?,
    };
    if !(1..=HOLD_MAX_MINUTES).contains(&minutes) {
        return Err(usage());
    }
    fsutil::create_private_dir(&paths.state_dir())?;
    let until = now + i64::try_from(minutes * 60).unwrap_or(0);
    fsutil::write_atomic(
        &state_file(paths, "monitor-hold"),
        format!("until={until}\n").as_bytes(),
        0o600,
    )
    .map_err(|_| Error::failure("Cannot write the hold file."))?;
    Ok(format!(
        "Monitor alerts are on hold until {}.",
        format_epoch(until, zone, "%F %T")
    ))
}

/// The line that marks a hold set by `axiom stop` (V-257).
const BY_SWITCH: &str = "by=stop\n";

/// How long a stop by hand keeps the monitor quiet, in seconds.
const SWITCH_HOLD: i64 = 3600;

/// The hold of `axiom stop`: one hour, but a longer hold stays as it is.
///
/// # Errors
/// The file cannot be written.
pub fn hold_for_switch(paths: &Paths, zone: &TimeZone, now: i64) -> Result<String> {
    let file = state_file(paths, "monitor-hold");
    let until = now + SWITCH_HOLD;
    if let Some(longer) = crate::kv::epoch(&file, "until").filter(|found| *found > until) {
        return Ok(format!(
            "Monitor alerts stay on hold until {}.",
            format_epoch(longer, zone, "%F %T")
        ));
    }
    fsutil::create_private_dir(&paths.state_dir())?;
    fsutil::write_atomic(
        &file,
        format!("until={until}\n{BY_SWITCH}").as_bytes(),
        0o600,
    )
    .map_err(|_| Error::failure("Cannot write the hold file."))?;
    Ok(format!(
        "Monitor alerts are on hold until {}.",
        format_epoch(until, zone, "%F %T")
    ))
}

/// Whether the monitor is silent by hand at the moment.
#[must_use]
pub fn on_hold(paths: &Paths, now: i64) -> bool {
    crate::kv::epoch(&state_file(paths, "monitor-hold"), "until").is_some_and(|until| until > now)
}

/// `axiom start` removes the hold of `axiom stop` and no other; returns what
/// to say about it.
#[must_use]
pub fn release_switch(paths: &Paths) -> Option<String> {
    let file = state_file(paths, "monitor-hold");
    let text = fs::read_to_string(&file).ok()?;
    if text.ends_with(BY_SWITCH) {
        release(paths).err().map(|e| e.message().to_owned())
    } else {
        Some(
            "The monitor hold was not set by 'axiom stop' and stays ('axiom monitor release')."
                .to_owned(),
        )
    }
}

/// Removes the hold.
///
/// # Errors
/// Failure if the file exists but cannot be removed.
pub fn release(paths: &Paths) -> Result<String> {
    match fs::remove_file(state_file(paths, "monitor-hold")) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(Error::failure("Cannot remove the hold file.")),
    }
    Ok("The monitor hold was removed.".to_owned())
}

/// Records that the monitor is alive (also when it stays quiet on purpose).
pub fn record_alive(paths: &Paths, logger: &Logger, now: i64) {
    if fsutil::write_atomic(
        &state_file(paths, "monitor-last-run"),
        format!("last_run={now}\n").as_bytes(),
        0o600,
    )
    .is_err()
    {
        logger.warn("Cannot record the time of this monitor run.");
    }
}
