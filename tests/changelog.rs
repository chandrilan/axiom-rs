//! V-285: every version of the changelog (and so of the release notes) has
//! the same sections and one line per entry.

#[test]
fn the_changelog_keeps_its_form() {
    const SECTIONS: [&str; 6] = [
        "Before the update",
        "New",
        "Changed",
        "Fixed",
        "Docs",
        "Internal",
    ];
    let log = include_str!("../CHANGELOG.md");
    let detailed = log.split("\n## Before 0.6").next().unwrap_or_default();
    let mut section = None;
    for line in detailed.lines().skip_while(|l| !l.starts_with("## ")) {
        if line.starts_with("## ") {
            section = None;
        } else if let Some(name) = line.strip_prefix("### ") {
            let at = SECTIONS.iter().position(|s| *s == name);
            assert!(at.is_some() && at > section, "section out of order: {line}");
            section = at;
        } else if !line.is_empty() {
            assert!(section.is_some() && line.starts_with("- "), "{line}");
        }
    }
}

/// V-690: the notes of a release hold every version since the last one, and
/// nothing may still stand under "Unreleased".
#[test]
fn release_notes_hold_every_version_since_the_last() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("CHANGELOG.md");
    let notes = |text: &str, version: &str, last: &str| {
        std::fs::write(&log, text).unwrap();
        let out = std::process::Command::new("sh")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/scripts/release-notes.sh"
            ))
            .args([version, last])
            .arg(&log)
            .output()
            .unwrap();
        out.status
            .success()
            .then(|| String::from_utf8(out.stdout).unwrap())
    };
    let text =
        "# Changelog\n\n## 1.2.0 (d)\n\n- two\n\n## 1.1.0 (d)\n\n- one\n\n## 1.0.0 (d)\n\n- zero\n";
    let all = notes(text, "1.2.0", "1.0.0").unwrap();
    assert!(all.contains("- two") && all.contains("- one") && !all.contains("- zero"));
    let first = notes(text, "1.2.0", "").unwrap();
    assert!(first.contains("- two") && !first.contains("- one"));
    assert_eq!(notes(text, "1.3.0", "1.0.0"), None);
    assert_eq!(notes(text, "1.2.0", "0.9.0"), None);
    let open = text.replace("## 1.2.0", "## Unreleased\n\n- new\n\n## 1.2.0");
    assert_eq!(notes(&open, "1.2.0", "1.0.0"), None);
}
