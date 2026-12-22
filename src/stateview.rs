//! `axiom status --state [--json]` and the `--json` view of text reports (V-016,
//! V-019). The state itself stays in readable files; this only shows it.

use crate::paths::Paths;
use serde_json::{Map, Value, json};
use std::fmt::Write as _;
use std::path::Path;

const MAX_FILE: u64 = 65_536;

/// The state files, sorted by name, with their text.
#[must_use]
pub fn files(paths: &Paths) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for dir in [paths.state_dir(), paths.run_dir()] {
        collect(&dir, &mut found);
    }
    found.sort();
    found
}

fn collect(dir: &Path, found: &mut Vec<(String, String)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_file() || meta.len() > MAX_FILE {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&path) {
            found.push((path.display().to_string(), text));
        }
    }
}

/// `key=value` lines as an object; any other line goes to `text`.
fn parse(text: &str) -> Value {
    let mut map = Map::new();
    let mut rest = Vec::new();
    for line in text.lines().filter(|l| !l.is_empty()) {
        match line.split_once('=') {
            Some((k, v)) if !k.is_empty() && !k.contains(' ') => {
                map.insert(k.to_owned(), json!(v));
            }
            _ => rest.push(line),
        }
    }
    if !rest.is_empty() {
        map.insert("text".to_owned(), json!(rest.join("\n")));
    }
    Value::Object(map)
}

/// The whole state as text or JSON.
#[must_use]
pub fn show(paths: &Paths, as_json: bool) -> String {
    let all = files(paths);
    if as_json {
        let map: Map<String, Value> = all.iter().map(|(n, t)| (n.clone(), parse(t))).collect();
        return format!(
            "{}\n",
            serde_json::to_string_pretty(&Value::Object(map)).unwrap_or_default()
        );
    }
    let mut out = String::new();
    for (name, text) in &all {
        let _ = writeln!(out, "== {name}\n{}", text.trim_end());
    }
    if out.is_empty() {
        out.push_str("No state files yet.\n");
    }
    out
}

/// Turns a `key: value` report into JSON: one entry per key (repeated keys
/// become a list); lines without a colon go to `other`.
#[must_use]
pub fn report_json(text: &str) -> String {
    let mut map = Map::new();
    let mut other = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Some((key, value)) = line.split_once(": ") else {
            other.push(json!(line));
            continue;
        };
        match map.get_mut(key) {
            None => {
                map.insert(key.to_owned(), json!(value));
            }
            Some(Value::Array(list)) => list.push(json!(value)),
            Some(old) => *old = json!([old.clone(), value]),
        }
    }
    if !other.is_empty() {
        map.insert("other".to_owned(), Value::Array(other));
    }
    format!(
        "{}\n",
        serde_json::to_string_pretty(&Value::Object(map)).unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_become_objects_with_repeated_keys_as_lists() {
        let json = report_json("AXIOM status\nboot-id: abc\nborg-check a: ok\nborg-check a: bad\n");
        let value: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["boot-id"], "abc");
        assert_eq!(value["borg-check a"], json!(["ok", "bad"]));
        assert_eq!(value["other"], json!(["AXIOM status"]));
    }

    #[test]
    fn state_files_are_shown_as_text_and_as_json() {
        let bench = crate::testing::Bench::new();
        std::fs::create_dir_all(bench.paths.state_dir()).unwrap();
        bench.write("var/lib/axiom/last-nightly", "format=1\nstatus=ok\n");
        let text = show(&bench.paths, false);
        assert!(text.contains("last-nightly\nformat=1\nstatus=ok"), "{text}");
        let value: Value = serde_json::from_str(&show(&bench.paths, true)).unwrap();
        let (_, entry) = value
            .as_object()
            .unwrap()
            .iter()
            .find(|(k, _)| k.ends_with("last-nightly"))
            .unwrap();
        assert_eq!(entry["status"], "ok");
    }
}
