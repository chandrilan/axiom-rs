//! Live logs of containers (V-384), read only and behind the second lock.
//! The second lock has no rights: it leaves an empty file with the name of a
//! container in its runtime folder. The feed, as root, takes nothing but that
//! name, asks Docker for the last lines and puts them where the second lock
//! reads them, as long as somebody looks. Nothing is kept: the lines lie in
//! memory and are removed when the page is left.

use super::Env;
use crate::error::Result;
use crate::exec::Command;
use crate::paths::Paths;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A wish that was not renewed for so long is over, in seconds.
const WANT: i64 = 15;
/// How often Docker is asked.
const EVERY: i64 = 2;
/// Containers at the same time.
pub const MOST: usize = 8;
const LINES: usize = 300;
const LINE: usize = 2000;
const ALL: usize = 128 * 1024;

/// A name of a container as Docker allows it: never a path or an option.
#[must_use]
pub fn name_ok(name: &str) -> bool {
    name.len() <= 128
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn wanted(paths: &Paths) -> PathBuf {
    paths.root().join("run/axiom-gate/wanted")
}

/// Where the lines lie, for the second lock.
#[must_use]
pub fn dir(paths: &Paths) -> PathBuf {
    paths.run_dir().join("live/logs")
}

/// Without colours and other control characters, and not too long.
fn plain(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.next() == Some('[') {
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else if !c.is_control() || c == '\t' {
            out.push(c);
            if out.len() >= LINE {
                break;
            }
        }
    }
    out
}

/// Both streams in the order of their times, the newest lines only.
fn lines(stdout: &str, stderr: &str) -> String {
    let mut all: Vec<&str> = stdout.lines().chain(stderr.lines()).collect();
    // Each line begins with its time, all of the same width.
    all.sort_by_key(|l| l.split(' ').next().unwrap_or(""));
    let mut kept = Vec::new();
    let mut size = 0;
    for line in all.iter().rev().take(LINES) {
        let line = plain(line);
        size += line.len() + 1;
        if size > ALL {
            break;
        }
        kept.push(line);
    }
    kept.reverse();
    kept.join("\n")
}

/// What is being looked at.
#[derive(Default)]
pub struct Logs {
    asked: i64,
    said: BTreeMap<String, String>,
}

impl Logs {
    fn wishes(paths: &Paths, now: i64) -> Vec<String> {
        let mut found: Vec<String> = fs::read_dir(wanted(paths))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                // Of the entry itself, never of what a link points to.
                let meta = e.metadata().ok()?;
                let name = e.file_name().into_string().ok()?;
                (meta.is_file() && now - meta.mtime() <= WANT && name_ok(&name)).then_some(name)
            })
            .collect();
        found.sort();
        found.truncate(MOST);
        found
    }

    /// One look: removes what nobody wants and renews the rest.
    ///
    /// # Errors
    /// A file cannot be written.
    pub fn round(&mut self, env: &Env<'_>) -> Result<()> {
        let wishes = Self::wishes(env.paths, env.now);
        let folder = dir(env.paths);
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            if !wishes.iter().any(|w| entry.file_name() == w.as_str()) {
                let _ = fs::remove_file(entry.path());
            }
        }
        self.said.retain(|name, _| wishes.contains(name));
        if wishes.is_empty() || (0..EVERY).contains(&(env.now - self.asked)) {
            return Ok(());
        }
        self.asked = env.now;
        fs::create_dir_all(&folder)?;
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755))?;
        for name in wishes {
            let tail = LINES.to_string();
            let command = Command::new(
                "docker",
                &["logs", "--timestamps", "--tail", &tail, "--", &name],
                Duration::from_secs(10),
            );
            let text = match env.runner.run(&command) {
                Ok(out) if out.success() => lines(&out.stdout, &out.stderr),
                Ok(out) => plain(out.stderr.lines().next().unwrap_or("")),
                Err(error) => error.message().to_owned(),
            };
            let file = folder.join(&name);
            if self.said.get(&name) != Some(&text) || !file.exists() {
                publish(&folder, &name, &text)?;
                self.said.insert(name, text);
            }
        }
        Ok(())
    }
}

/// Replaces the file as a whole; a name never begins with a dot.
fn publish(folder: &Path, name: &str, text: &str) -> Result<()> {
    let part = folder.join(format!(".{name}.part"));
    fs::write(&part, text)?;
    fs::set_permissions(&part, fs::Permissions::from_mode(0o644))?;
    fs::rename(&part, folder.join(name))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn only_wanted_containers_are_asked_and_nothing_stays() {
        let b = Bench::new();
        let zone = jiff::tz::TimeZone::UTC;
        let settings = super::super::Settings::default();
        let now = jiff::Timestamp::now().as_second();
        let env = |now: i64| Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            history: None,
            settings: &settings,
            hostname: "",
            now,
            zone: &zone,
            fetch: &|_, _| Ok(()),
        };
        let ask = "docker logs --timestamps --tail 300 -- app";
        b.route(ask, "2026-01-01T00:00:02Z \u{1b}[31mtwo\u{1b}[0m\n");
        let mut logs = Logs::default();
        logs.round(&env(now)).unwrap();
        assert!(!dir(&b.paths).exists());
        b.write("run/axiom-gate/wanted/app", "");
        // Neither an option nor a hidden file is a name.
        b.write("run/axiom-gate/wanted/-f", "");
        b.write("run/axiom-gate/wanted/.x", "");
        logs.round(&env(now)).unwrap();
        assert_eq!(
            fs::read_to_string(dir(&b.paths).join("app")).unwrap(),
            "2026-01-01T00:00:02Z two"
        );
        // The page was left.
        logs.round(&env(now + 60)).unwrap();
        assert!(!dir(&b.paths).join("app").exists());
    }

    #[test]
    fn both_streams_come_in_the_order_of_time() {
        assert_eq!(lines("1 a\n3 c\n", "2 b\n"), "1 a\n2 b\n3 c");
        assert!(name_ok("my_app-1.web"));
        assert!(!name_ok("../x") && !name_ok("-x") && !name_ok(""));
    }
}
