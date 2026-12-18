//! Version-jump hints (V-009, V-035): one line in the nightly message when
//! the Debian release makes a major jump or Authelia, MAS or lk-jwt make a
//! minor jump. Hints only: nothing here fails a run, alarms or blocks, and
//! the first run only records.

use super::Updates;
use crate::fsutil;
use crate::monitor::{MonitorList, VersionSource, VersionWatch};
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

/// One watched version: the key in the state file, the name in the message,
/// the reach, the source and the section of `axiom upgrade-notes`.
pub struct Watch {
    pub key: String,
    pub name: String,
    pub reach: Reach,
    pub source: Source,
    pub section: Option<&'static str>,
}

/// Where the version comes from.
pub enum Source {
    OsRelease,
    Config(VersionSource),
}

const LABEL: &str = "org.opencontainers.image.version";

fn label(container: &str) -> Source {
    Source::Config(VersionSource::Label {
        container: container.to_owned(),
        label: LABEL.to_owned(),
    })
}

/// The built-in watches (V-009, V-035) plus the configured ones; a
/// configured entry with the same name replaces the built-in one.
#[must_use]
pub fn watches(configured: &[VersionWatch]) -> Vec<Watch> {
    let mut all = vec![
        ("Debian", Reach::Major, Source::OsRelease, Some("debian")),
        (
            "Authelia",
            Reach::Minor,
            label("authelia"),
            Some("authelia"),
        ),
        (
            "MAS",
            Reach::Minor,
            label("matrix-auth-service"),
            Some("mas"),
        ),
        (
            "lk-jwt",
            Reach::Minor,
            label("matrix-lk-jwt-service"),
            Some("lk-jwt"),
        ),
    ]
    .into_iter()
    .map(|(name, reach, source, section)| Watch {
        key: name.to_lowercase(),
        name: name.to_owned(),
        reach,
        source,
        section,
    })
    .collect::<Vec<_>>();
    for entry in configured {
        let key = entry.name.to_lowercase();
        all.retain(|w| w.key != key);
        all.push(Watch {
            key,
            name: entry.name.clone(),
            reach: if entry.major_only {
                Reach::Major
            } else {
                Reach::Minor
            },
            source: Source::Config(entry.source.clone()),
            section: None,
        });
    }
    all
}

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
    fn current_version(&self, source: &Source) -> Option<String> {
        let found = match source {
            Source::OsRelease => fs::read_to_string(self.env.paths.root().join("etc/os-release"))
                .ok()
                .and_then(|text| os_release_version(&text)),
            Source::Config(VersionSource::Label { container, label }) => {
                let format = format!("{{{{index .Config.Labels \"{label}\"}}}}");
                let out = self.command(
                    Duration::from_secs(20),
                    "docker",
                    &["inspect", "--type", "container", "-f", &format, container],
                );
                out.success().then(|| out.stdout.trim().to_owned())
            }
            Source::Config(VersionSource::Log { container, pattern }) => {
                let out = self.command(
                    Duration::from_secs(30),
                    "docker",
                    &["logs", "--tail", "500", container],
                );
                let text = format!("{}\n{}", out.stdout, out.stderr);
                out.success()
                    .then(|| {
                        // The newest start line wins (stdout, then stderr: a container that
                        // logs versions to both streams is read as stderr last).
                        pattern
                            .captures_iter(&text)
                            .last()
                            .and_then(|c| c.get(1))
                            .map(|m| m.as_str().to_owned())
                    })
                    .flatten()
            }
            Source::Config(VersionSource::Command {
                program,
                args,
                pattern,
            }) => {
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                let out = self.command(Duration::from_secs(20), program, &args);
                let text = format!("{}\n{}", out.stdout, out.stderr);
                out.success()
                    .then(|| match pattern {
                        Some(re) => re
                            .captures(&text)
                            .and_then(|c| c.get(1))
                            .map(|m| m.as_str().to_owned()),
                        None => text.lines().next().map(|l| l.trim().to_owned()),
                    })
                    .flatten()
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
        let list = MonitorList::from_config(&crate::lists::config_file(self.env.paths));
        let mut next = known.clone();
        for watch in watches(&list.versions) {
            let Some(version) = self.current_version(&watch.source) else {
                continue;
            };
            if let Some(old) = known.get(&watch.key)
                && jumped(old, &version, watch.reach)
            {
                // A minor watch also reports a major jump, and says so.
                let kind = if jumped(old, &version, Reach::Major) {
                    "major"
                } else {
                    "minor"
                };
                let notes = watch
                    .section
                    .map(|s| format!("; 'axiom upgrade-notes {s}'"))
                    .unwrap_or_default();
                self.env.facts.add(
                    self.env.logger,
                    "version_hint",
                    &format!("{} {old} → {version} ({kind} jump{notes})", watch.name),
                );
            }
            next.insert(watch.key.clone(), version);
        }
        if next != known {
            let mut text = String::new();
            for (key, version) in &next {
                let _ = writeln!(text, "{key}\t{version}");
            }
            if let Err(e) = fsutil::write_atomic(&file, text.as_bytes(), 0o600) {
                self.env.logger.warn(&format!(
                    "The version record {} could not be written: {e}.",
                    file.display()
                ));
            }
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
