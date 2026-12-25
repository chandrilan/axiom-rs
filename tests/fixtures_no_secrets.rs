//! Recorded outputs of real machines must not carry secrets (incident
//! 2026-12-22: a `docker inspect` recording held the live Authelia and SMTP
//! secrets). Every `NAME=value` whose name says "secret" must be redacted.
//! Names that a program cut off with `…` slip through a search for the whole
//! name, so each beginning must be a known, harmless one (V-380).

use std::fs;
use std::path::Path;

const WORDS: [&str; 6] = ["SECRET", "PASSWORD", "PASSPHRASE", "TOKEN", "HMAC", "_KEY"];

/// What may stand before `…` in a recording. Only add what names no person,
/// place, domain or project of the real machine; otherwise change the recording.
const CUT_OFF: [&str; 30] = [
    "--c",
    "--htt",
    "--s",
    "/docker-entrypoint.",
    "/mnt/data-back",
    "/mnt/data-raid",
    "/opt/docker/au",
    "/opt/docker/ca",
    "/opt/docker/ma",
    "/opt/docker/se",
    "/opt/docker/va",
    "/opt/docker/we",
    "/opt/docker/wo",
    "/usr/local/bin/entr",
    "/usr/local/bin/mas-",
    "/usr/local/searxng/",
    "/var/run/docke",
    "Auflistung",
    "HDD2000",
    "aufgebaut",
    "berechnet",
    "docker-entr",
    "docker-entrypoint.s",
    "eingelesen",
    "gelesen",
    "nextcloud_aio_",
    "start-",
    "vaultwarden-da",
    "wordpress-alph",
    "wordpress-beta",
];

fn cut_off(text: &str) -> Vec<String> {
    let pattern = regex::Regex::new(r"([\p{L}\p{N}_./@:-]+)(?:…|\\u2026|\.\.\.)").unwrap();
    pattern
        .captures_iter(text)
        .map(|c| c[1].to_owned())
        .filter(|name| !CUT_OFF.contains(&name.as_str()))
        .collect()
}

fn leaks(text: &str) -> Vec<String> {
    let pattern = regex::Regex::new(r#"([A-Z][A-Z0-9_]*)=([^"\\\s]{6,})"#).unwrap();
    pattern
        .captures_iter(text)
        .filter(|c| WORDS.iter().any(|w| c[1].contains(w)))
        .filter(|c| !c[2].starts_with(['[', '/', '<', '$']) || c[2].starts_with("$pbkdf2"))
        .map(|c| c[1].to_owned())
        .collect()
}

fn walk(dir: &Path, find: fn(&str) -> Vec<String>, found: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            walk(&path, find, found);
        } else {
            let text = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
            found.extend(
                find(&text)
                    .into_iter()
                    .map(|name| format!("{}: {name}", path.display())),
            );
        }
    }
}

#[test]
fn the_shape_of_the_incident_is_found() {
    let real = r#"{"Env":["SECRET_STORAGE_KEY=not-a-real-key","SMTP_PASSWORD=[REDACTED]"]}"#;
    assert_eq!(leaks(real), ["SECRET_STORAGE_KEY"]);
}

#[test]
fn no_fixture_carries_a_secret() {
    let mut found = Vec::new();
    walk(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"),
        leaks,
        &mut found,
    );
    assert!(found.is_empty(), "redact these values: {found:#?}");
}

#[test]
fn a_shortened_name_is_found() {
    let real = r#"{"Mounts":"blog-of-somebo…,/opt/docker/ma…","Names":"shop-of\u2026"}"#;
    assert_eq!(cut_off(real), ["blog-of-somebo", "shop-of"]);
}

#[test]
fn no_fixture_carries_an_unknown_shortened_name() {
    let mut found = Vec::new();
    walk(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"),
        cut_off,
        &mut found,
    );
    assert!(
        found.is_empty(),
        "replace these names, or add them to CUT_OFF if they say nothing about the machine: {found:#?}"
    );
}
