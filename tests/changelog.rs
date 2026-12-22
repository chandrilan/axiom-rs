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
