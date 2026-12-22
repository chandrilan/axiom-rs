//! Recorded outputs of real machines must not carry secrets (incident
//! 2026-12-22: a `docker inspect` recording held the live Authelia and SMTP
//! secrets). Every `NAME=value` whose name says "secret" must be redacted.

use std::fs;
use std::path::Path;

const WORDS: [&str; 6] = ["SECRET", "PASSWORD", "PASSPHRASE", "TOKEN", "HMAC", "_KEY"];

fn leaks(text: &str) -> Vec<String> {
    let pattern = regex::Regex::new(r#"([A-Z][A-Z0-9_]*)=([^"\\\s]{6,})"#).unwrap();
    pattern
        .captures_iter(text)
        .filter(|c| WORDS.iter().any(|w| c[1].contains(w)))
        .filter(|c| !c[2].starts_with(['[', '/', '<', '$']) || c[2].starts_with("$pbkdf2"))
        .map(|c| c[1].to_owned())
        .collect()
}

fn walk(dir: &Path, found: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            walk(&path, found);
        } else {
            let text = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
            found.extend(
                leaks(&text)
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
        &mut found,
    );
    assert!(found.is_empty(), "redact these values: {found:#?}");
}
