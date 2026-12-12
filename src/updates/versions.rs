//! Version-jump hints (V-009, V-035): one line in the nightly message when
//! the Debian release makes a major jump or Authelia, MAS or lk-jwt make a
//! minor jump. Hints only: nothing here fails a run, alarms or blocks, and
//! the first run only records.

use super::Updates;
use crate::fsutil;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::time::Duration;

/// How far a jump must reach to be worth a hint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    Major,
    Minor,
}

/// What is watched: the key in the state file, the name in the message, the
/// container whose image label is read (`None`: the Debian release), the
/// reach and the section of `axiom upgrade-notes`.
pub const WATCHED: [(&str, &str, Option<&str>, Reach, &str); 4] = [
    ("debian", "Debian", None, Reach::Major, "debian"),
    (
        "authelia",
        "Authelia",
        Some("authelia"),
        Reach::Minor,
        "authelia",
    ),
    (
        "mas",
        "MAS",
        Some("matrix-auth-service"),
        Reach::Minor,
        "mas",
    ),
    (
        "lk-jwt",
        "lk-jwt",
        Some("matrix-lk-jwt-service"),
        Reach::Minor,
        "lk-jwt",
    ),
];

/// The leading numbers of a version (`v4.39.1` gives `[4, 39, 1]`).
fn numbers(version: &str) -> Vec<u64> {
    version
        .trim_start_matches(|c: char| !c.is_ascii_digit())
        .split(|c: char| !c.is_ascii_digit())
        .map_while(|part| part.parse().ok())
        .collect()
}

/// Whether `new` is a jump of at least `reach` over `old`. Unreadable
/// versions never count as a jump.
#[must_use]
pub fn jumped(old: &str, new: &str, reach: Reach) -> bool {
    let (old, new) = (numbers(old), numbers(new));
    let depth = match reach {
        Reach::Major => 1,
        Reach::Minor => 2,
    };
    if old.len() < depth || new.len() < depth {
        return false;
    }
    old[..depth] != new[..depth]
}

/// A version text that may be stored and shown: short, plain characters.
fn plain(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 40
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
}

/// `VERSION_ID` of an os-release text.
#[must_use]
pub fn os_release_version(text: &str) -> Option<String> {
    text.lines()
        .find_map(|line| line.strip_prefix("VERSION_ID="))
        .map(|value| value.trim().trim_matches('"').to_owned())
}

impl Updates<'_> {
    fn current_version(&self, container: Option<&str>) -> Option<String> {
        let found = match container {
            None => fs::read_to_string(self.env.paths.root().join("etc/os-release"))
                .ok()
                .and_then(|text| os_release_version(&text)),
            Some(name) => {
                let out = self.command(
                    Duration::from_secs(20),
                    "docker",
                    &[
                        "inspect",
                        "-f",
                        "{{index .Config.Labels \"org.opencontainers.image.version\"}}",
                        name,
                    ],
                );
                out.success().then(|| out.stdout.trim().to_owned())
            }
        };
        found.filter(|v| plain(v))
    }

    /// Compares the watched versions with the last run, adds a `version_hint`
    /// fact per jump and saves the new state. Best effort.
    pub(super) fn version_hints(&self) {
        let file = self.env.paths.state_dir().join("versions");
        let regular = fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file());
        let mut known: BTreeMap<String, String> = BTreeMap::new();
        if regular && let Ok(text) = fs::read_to_string(&file) {
            for line in text.lines() {
                if let Some((key, version)) = line.split_once('\t')
                    && plain(version)
                {
                    known.insert(key.to_owned(), version.to_owned());
                }
            }
        }
        let mut next = known.clone();
        for (key, name, container, reach, section) in WATCHED {
            let Some(version) = self.current_version(container) else {
                continue;
            };
            if let Some(old) = known.get(key)
                && jumped(old, &version, reach)
            {
                // A minor watch also reports a major jump, and says so.
                let kind = if jumped(old, &version, Reach::Major) {
                    "major"
                } else {
                    "minor"
                };
                self.env.facts.add(
                    self.env.logger,
                    "version_hint",
                    &format!(
                        "{name} {old} → {version} ({kind} jump; 'axiom upgrade-notes {section}')"
                    ),
                );
            }
            next.insert(key.to_owned(), version);
        }
        if next != known {
            let mut text = String::new();
            for (key, version) in &next {
                let _ = writeln!(text, "{key}\t{version}");
            }
            let _ = fsutil::write_atomic(&file, text.as_bytes(), 0o600);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn major_and_minor_jumps_are_told_apart() {
        assert!(jumped("12", "13", Reach::Major));
        assert!(!jumped("12", "12", Reach::Major));
        assert!(jumped("v4.39.1", "4.40.0", Reach::Minor));
        assert!(!jumped("4.39.1", "4.39.9", Reach::Minor));
        assert!(jumped("4.39", "5.0", Reach::Minor));
    }

    #[test]
    fn unreadable_versions_are_never_a_jump() {
        assert!(!jumped("", "4.40", Reach::Minor));
        assert!(!jumped("latest", "4.40", Reach::Minor));
        assert!(!jumped("4", "5", Reach::Minor));
    }

    #[test]
    fn the_release_comes_from_os_release() {
        let text = "PRETTY_NAME=\"Debian GNU/Linux 13\"\nVERSION_ID=\"13\"\n";
        assert_eq!(os_release_version(text).as_deref(), Some("13"));
        assert_eq!(os_release_version("ID=debian\n"), None);
    }

    #[test]
    fn only_plain_version_texts_are_kept() {
        assert!(plain("4.39.1"));
        assert!(!plain("4.39 1; rm"));
        assert!(!plain(""));
    }
}
