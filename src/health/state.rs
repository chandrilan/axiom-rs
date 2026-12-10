//! The state file `health-state.tsv`:
//! `key⇥severity⇥first⇥last⇥count⇥detail`, sorted, replaced atomically.

use regex::Regex;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::LazyLock;

static KEY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z]+:[A-Za-z0-9._:-]+$").expect("valid pattern"));

/// One stored finding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub severity: String,
    pub first: i64,
    pub last: i64,
    pub count: u64,
    pub detail: String,
}

/// A finding as shown to the operator (fields as written in the file).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub key: String,
    pub severity: String,
    pub first: String,
    pub last: String,
    pub count: String,
    pub detail: String,
}

/// Regular, non-symlink file contents, if readable.
fn read_regular(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// The findings for display, in file order (empty if there is no file).
pub(super) fn read_findings(path: &Path) -> Vec<Finding> {
    let Some(text) = read_regular(path) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            let mut fields = line.splitn(6, '\t');
            let key = fields.next().filter(|key| !key.is_empty())?;
            let mut next = || fields.next().unwrap_or("").to_owned();
            Some(Finding {
                key: key.to_owned(),
                severity: next(),
                first: next(),
                last: next(),
                count: next(),
                detail: next(),
            })
        })
        .collect()
}

/// The findings of a run, keyed and sorted.
pub(super) struct FindingStore(BTreeMap<String, Entry>);

impl FindingStore {
    /// Loads the state; lines with an invalid key are dropped.
    pub fn load(path: &Path) -> Self {
        let mut map = BTreeMap::new();
        if let Some(text) = read_regular(path) {
            for line in text.lines() {
                let (key, rest) = line.split_once('\t').unwrap_or((line, ""));
                if !KEY.is_match(key) {
                    continue;
                }
                let mut fields = rest.splitn(5, '\t');
                let severity = fields.next().unwrap_or("").to_owned();
                let first = fields.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                let last = fields.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                let count = fields.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                let detail = fields.next().unwrap_or("").to_owned();
                map.insert(
                    key.to_owned(),
                    Entry {
                        severity,
                        first,
                        last,
                        count,
                        detail,
                    },
                );
            }
        }
        Self(map)
    }

    pub fn get(&self, key: &str) -> Option<&Entry> {
        self.0.get(key)
    }

    pub fn insert(&mut self, key: &str, entry: Entry) {
        self.0.insert(key.to_owned(), entry);
    }

    pub fn remove(&mut self, key: &str) {
        self.0.remove(key);
    }

    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.0.keys()
    }

    /// Writes the state; a failure is ignored (best effort).
    pub fn save(&self, path: &Path) {
        let mut data = String::new();
        for (key, e) in &self.0 {
            let _ = writeln!(
                data,
                "{key}\t{}\t{}\t{}\t{}\t{}",
                e.severity, e.first, e.last, e.count, e.detail
            );
        }
        super::write_private(path, &data);
    }
}
