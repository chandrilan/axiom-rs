//! Live logs of containers (V-384) and the programs inside them (V-745: names,
//! processor and memory, never arguments), read only and behind the second
//! lock.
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
/// Of a chosen range (V-759) so much at most.
const RANGE_LINES: usize = 5000;
const RANGE_ALL: usize = 1024 * 1024;

/// The ranges one may ask for; anything else is the newest lines.
#[must_use]
pub fn range(text: &str) -> Option<&'static str> {
    ["1h", "24h"].into_iter().find(|r| *r == text)
}

/// V-767: this wish means every process of the server, not a container (no
/// container can be called so).
pub const HOST: &str = "_host";
/// So many programs of the server are shown at most.
const HOST_MOST: usize = 500;

/// A container, or the server itself.
#[must_use]
pub fn wish_ok(name: &str) -> bool {
    name == HOST || name_ok(name)
}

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

/// Where the programs lie, for the second lock.
fn procs_dir(paths: &Paths) -> PathBuf {
    paths.run_dir().join("live/procs")
}

/// Programs shown of one container.
const PROGRAMS: usize = 15;
/// Clock ticks a second of the numbers in `/proc/PID/stat` (`USER_HZ`).
const TICKS: i64 = 100;

/// Processor ticks used and memory in bytes of one process.
fn used(paths: &Paths, pid: u32) -> Option<(String, i64, i64)> {
    let dir = paths.proc_dir().join(pid.to_string());
    let stat = fs::read_to_string(dir.join("stat")).ok()?;
    // The name stands in brackets and may hold anything, brackets too.
    let (head, tail) = stat.rsplit_once(')')?;
    let name = plain(head.split_once('(')?.1);
    let fields: Vec<&str> = tail.split_whitespace().collect();
    // Counted from the state: user and system time are the 12th and 13th.
    let ticks = fields.get(11)?.parse::<i64>().ok()? + fields.get(12)?.parse::<i64>().ok()?;
    let memory = fs::read_to_string(dir.join("status"))
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.strip_prefix("VmRSS:"))
                .and_then(|v| v.split_whitespace().next()?.parse::<i64>().ok())
        })
        .unwrap_or(0);
    Some((name, ticks, memory * 1024))
}

/// Id of each running container → its name.
fn containers(env: &Env<'_>) -> BTreeMap<String, String> {
    let command = Command::new(
        "docker",
        &["ps", "--no-trunc", "--format", "{{.ID}} {{.Names}}"],
        Duration::from_secs(10),
    );
    match env.runner.run(&command) {
        Ok(out) if out.success() => out
            .stdout
            .lines()
            .filter_map(|l| l.split_once(' '))
            .map(|(id, name)| (id.to_owned(), plain(name)))
            .collect(),
        _ => BTreeMap::new(),
    }
}

/// Whom a process belongs to: its container, else its unit; nothing for the
/// kernel.
fn unit(cgroup: &str, containers: &BTreeMap<String, String>) -> String {
    let last = cgroup.trim_end().rsplit('/').next().unwrap_or("");
    let container = last
        .strip_prefix("docker-")
        .and_then(|l| l.strip_suffix(".scope"))
        .and_then(|id| containers.get(id));
    container.cloned().unwrap_or_else(|| {
        plain(
            last.strip_suffix(".service")
                .or_else(|| last.strip_suffix(".scope"))
                .unwrap_or(last),
        )
    })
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
fn lines(stdout: &str, stderr: &str, most: usize, bytes: usize) -> String {
    let mut all: Vec<&str> = stdout.lines().chain(stderr.lines()).collect();
    // Each line begins with its time, all of the same width.
    all.sort_by_key(|l| l.split(' ').next().unwrap_or(""));
    let mut kept = Vec::new();
    let mut size = 0;
    for line in all.iter().rev().take(most) {
        let line = plain(line);
        size += line.len() + 1;
        if size > bytes {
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
    /// Ticks of each process at the last look, and when that was.
    ticks: BTreeMap<u32, (i64, i64)>,
    /// The same for the look at the whole server.
    host: BTreeMap<u32, (i64, i64)>,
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
                (meta.is_file() && now - meta.mtime() <= WANT && wish_ok(&name)).then_some(name)
            })
            .collect();
        found.sort();
        found.truncate(MOST);
        found
    }

    /// The programs of a container as JSON: `[name, percent of one core or
    /// null at the first look, bytes of memory]`, the busiest first.
    fn programs(&mut self, env: &Env<'_>, name: &str) -> String {
        let command = Command::new(
            "docker",
            &["top", name, "-eo", "pid"],
            Duration::from_secs(10),
        );
        let pids: Vec<u32> = match env.runner.run(&command) {
            Ok(out) if out.success() => out
                .stdout
                .lines()
                .filter_map(|l| l.trim().parse().ok())
                .collect(),
            _ => Vec::new(),
        };
        let mut found: Vec<(String, Option<i64>, i64)> = pids
            .into_iter()
            .filter_map(|pid| {
                let (program, ticks, memory) = used(env.paths, pid)?;
                let share = self
                    .ticks
                    .insert(pid, (env.now, ticks))
                    .filter(|(at, before)| env.now > *at && ticks >= *before)
                    .map(|(at, before)| (ticks - before) * 100 / TICKS / (env.now - at));
                Some((program, share, memory))
            })
            .collect();
        found.sort_by_key(|p| std::cmp::Reverse((p.1, p.2)));
        found.truncate(PROGRAMS);
        serde_json::json!(found).to_string()
    }

    /// V-767: every process as JSON: `[path, percent of one core or null,
    /// bytes of memory, how many, unit or container]`. The path of the
    /// program, never its arguments.
    fn processes(&mut self, env: &Env<'_>) -> String {
        let containers = containers(env);
        let mut found: BTreeMap<(String, String), (Option<i64>, i64, u32)> = BTreeMap::new();
        let mut seen = BTreeMap::new();
        for entry in fs::read_dir(env.paths.proc_dir())
            .into_iter()
            .flatten()
            .flatten()
        {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|n| n.parse::<u32>().ok())
            else {
                continue;
            };
            let Some((name, ticks, memory)) = used(env.paths, pid) else {
                continue;
            };
            let share = self
                .host
                .get(&pid)
                .filter(|(at, before)| env.now > *at && ticks >= *before)
                .map(|(at, before)| (ticks - before) * 100 / TICKS / (env.now - at));
            seen.insert(pid, (env.now, ticks));
            // A thread of the kernel has no file.
            let path = fs::read_link(entry.path().join("exe")).map_or_else(
                |_| format!("[{}]", name.split('/').next().unwrap_or(&name)),
                |p| plain(p.to_string_lossy().trim_end_matches(" (deleted)")),
            );
            let cgroup = fs::read_to_string(entry.path().join("cgroup")).unwrap_or_default();
            let of = found
                .entry((path, unit(&cgroup, &containers)))
                .or_insert((None, 0, 0));
            of.0 = share.map(|s| s + of.0.unwrap_or(0)).or(of.0);
            of.1 += memory;
            of.2 += 1;
        }
        self.host = seen;
        let mut found: Vec<_> = found
            .into_iter()
            .map(|((path, unit), (share, memory, count))| (path, share, memory, count, unit))
            .collect();
        found.sort_by_key(|p| std::cmp::Reverse((p.1, p.2)));
        found.truncate(HOST_MOST);
        serde_json::json!(found).to_string()
    }

    /// One look: removes what nobody wants and renews the rest.
    ///
    /// # Errors
    /// A file cannot be written.
    pub fn round(&mut self, env: &Env<'_>) -> Result<()> {
        let wishes = Self::wishes(env.paths, env.now);
        let folder = dir(env.paths);
        let programs = procs_dir(env.paths);
        for at in [&folder, &programs] {
            for entry in fs::read_dir(at).into_iter().flatten().flatten() {
                if !wishes.iter().any(|w| entry.file_name() == w.as_str()) {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        if wishes.is_empty() {
            self.ticks.clear();
        }
        if !wishes.iter().any(|w| w == HOST) {
            self.host.clear();
        }
        self.said.retain(|name, _| wishes.contains(name));
        if wishes.is_empty() || (0..EVERY).contains(&(env.now - self.asked)) {
            return Ok(());
        }
        self.asked = env.now;
        for at in [&folder, &programs] {
            fs::create_dir_all(at)?;
            fs::set_permissions(at, fs::Permissions::from_mode(0o755))?;
        }
        for name in wishes {
            if name == HOST {
                let found = self.processes(env);
                publish(&programs, &name, &found)?;
                continue;
            }
            // What the second lock wrote into the wish; only the known words.
            let asked = fs::read_to_string(wanted(env.paths).join(&name)).unwrap_or_default();
            let (most, bytes, flag, value) = match range(asked.trim()) {
                Some(since) => (RANGE_LINES, RANGE_ALL, "--since", since.to_owned()),
                None => (LINES, ALL, "--tail", LINES.to_string()),
            };
            let command = Command::new(
                "docker",
                &["logs", "--timestamps", flag, &value, "--", &name],
                Duration::from_secs(10),
            );
            let text = match env.runner.run(&command) {
                Ok(out) if out.success() => lines(&out.stdout, &out.stderr, most, bytes),
                Ok(out) => plain(out.stderr.lines().next().unwrap_or("")),
                Err(error) => error.message().to_owned(),
            };
            let file = folder.join(&name);
            if self.said.get(&name) != Some(&text) || !file.exists() {
                publish(&folder, &name, &text)?;
                self.said.insert(name.clone(), text);
            }
            let found = self.programs(env, &name);
            publish(&programs, &name, &found)?;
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
    fn a_process_belongs_to_its_container_or_unit() {
        // V-767.
        let containers = BTreeMap::from([("ab12".to_owned(), "app".to_owned())]);
        assert_eq!(
            unit("0::/system.slice/docker-ab12.scope\n", &containers),
            "app"
        );
        assert_eq!(unit("0::/system.slice/ssh.service\n", &containers), "ssh");
        assert_eq!(unit("0::/\n", &containers), "");
        assert!(wish_ok(HOST) && !name_ok(HOST));
    }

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
        // A range is asked of Docker as such.
        b.route(
            "docker logs --timestamps --since 1h -- app",
            "2026-01-01T00:00:01Z one\n",
        );
        b.write("run/axiom-gate/wanted/app", "1h");
        logs.round(&env(now + 5)).unwrap();
        assert_eq!(
            fs::read_to_string(dir(&b.paths).join("app")).unwrap(),
            "2026-01-01T00:00:01Z one"
        );
        // The page was left.
        logs.round(&env(now + 60)).unwrap();
        assert!(!dir(&b.paths).join("app").exists());
    }

    #[test]
    fn programs_are_named_with_their_share_and_never_their_arguments() {
        // V-745.
        let b = Bench::new();
        let zone = jiff::tz::TimeZone::UTC;
        let settings = super::super::Settings::default();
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
        b.route("docker top app -eo pid", "PID\n7\n8\n");
        let stat = |pid: u32, name: &str, ticks: i64| {
            b.write(
                &format!("proc/{pid}/stat"),
                &format!("{pid} ({name}) S 1 1 1 0 -1 0 0 0 0 0 {ticks} 0 0 0\n"),
            );
            b.write(&format!("proc/{pid}/status"), "VmRSS:\t  10 kB\n");
        };
        stat(7, "idle (x)", 5);
        stat(8, "node", 100);
        let mut logs = Logs::default();
        assert_eq!(
            logs.programs(&env(1000), "app"),
            r#"[["idle (x)",null,10240],["node",null,10240]]"#
        );
        stat(8, "node", 300);
        assert_eq!(
            logs.programs(&env(1004), "app"),
            r#"[["node",50,10240],["idle (x)",0,10240]]"#
        );
    }

    #[test]
    fn both_streams_come_in_the_order_of_time() {
        assert_eq!(lines("1 a\n3 c\n", "2 b\n", LINES, ALL), "1 a\n2 b\n3 c");
        assert_eq!((range("1h"), range("--all")), (Some("1h"), None));
        assert!(name_ok("my_app-1.web"));
        assert!(!name_ok("../x") && !name_ok("-x") && !name_ok(""));
    }
}
