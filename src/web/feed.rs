//! What happens right now (V-343, V-354): `axiom web feed` runs as root and
//! writes, every second and only if something changed, the newest requests
//! and what AXIOM is doing into `/run/axiom/live`. It reads nothing that
//! comes from a browser; the service of the second lock passes the files on.
//!
//! The files are for one moment: `web.db` and `data.json` stay what counts.

use super::caddy::{self, Live, Rules};
use super::country::Countries;
use super::place::{Place, Places};
use super::store::Request;
use super::{Env, Settings};
use crate::error::Result;
use crate::fsutil;
use crate::history::{History, Query};
use crate::output::Run;
use crate::paths::Paths;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// So many requests are kept for a page that opens.
const KEPT: usize = 400;
/// How often the settings and the sources are looked at, in rounds.
const RELOAD: u32 = 30;
/// Without a change the state is written at least this often, in seconds:
/// the page sees that the service lives.
const ALIVE: i64 = 10;
/// How often all of `/proc` is searched for Borg and `rsync` (V-565).
const SEARCH: i64 = 5;

/// What the requests are judged with; written by `axiom web update`, which
/// asks Docker and the interfaces.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sources {
    pub places: Places,
    /// Access log → project.
    pub logs: BTreeMap<String, String>,
    /// Running container → its first process, and whether it is on the
    /// network of the host; for the values every few seconds.
    #[serde(default)]
    pub containers: BTreeMap<String, (u32, bool)>,
    /// The names of the kernel of the disks in a mirror; what each has read
    /// and written goes into the state.
    #[serde(default)]
    pub members: Vec<String>,
}

/// Where the files for the second lock lie.
#[must_use]
pub fn dir(paths: &Paths) -> PathBuf {
    paths.run_dir().join("live")
}

fn sources_file(paths: &Paths) -> PathBuf {
    paths.state_dir().join("web-live.json")
}

/// Keeps the sources for the feed.
///
/// # Errors
/// The file cannot be written.
pub fn keep(paths: &Paths, sources: &Sources) -> Result<()> {
    let text = json!(sources).to_string();
    let file = sources_file(paths);
    if fs::read_to_string(&file).is_ok_and(|now| now == text) {
        return Ok(());
    }
    fsutil::write_atomic(&file, text.as_bytes(), 0o600)
}

/// The runs in the folder of the outputs: job and what its marks say.
#[must_use]
pub fn runs(paths: &Paths) -> BTreeMap<String, Run> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(crate::output::dir(paths))
        .into_iter()
        .flatten()
        .flatten()
    {
        let Ok(text) = fs::read(entry.path()) else {
            continue;
        };
        let mut run = Run::default();
        for line in text
            .split(|b| *b == b'\n')
            .filter(|l| l.first() == Some(&b'#'))
        {
            run.line(&String::from_utf8_lossy(line));
        }
        if run.start > 0 {
            found.insert(entry.file_name().to_string_lossy().into_owned(), run);
        }
    }
    found
}

/// Reads the marks only of files that changed.
#[derive(Default)]
struct Outputs(HashMap<PathBuf, (u64, SystemTime, String, Run)>);

impl Outputs {
    fn read(&mut self, paths: &Paths) -> BTreeMap<String, Run> {
        let mut seen = HashMap::new();
        for entry in fs::read_dir(crate::output::dir(paths))
            .into_iter()
            .flatten()
            .flatten()
        {
            let Ok(meta) = entry.metadata() else { continue };
            let stamp = (
                meta.len(),
                meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            );
            let file = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let run = match self.0.remove(&file) {
                Some((len, at, _, run)) if (len, at) == stamp => run,
                old => {
                    // A file that began anew in the middle of a run has lost
                    // its marks; what was known stays.
                    let mut run = Run::default();
                    let text = fs::read(&file).unwrap_or_default();
                    let marks = text
                        .split(|b| *b == b'\n')
                        .filter(|l| l.first() == Some(&b'#'));
                    let fresh = text.starts_with(b"#run ");
                    if let (false, Some((_, _, _, known))) = (fresh, old) {
                        run = known;
                    }
                    for line in marks {
                        let line = String::from_utf8_lossy(line);
                        let had = run.steps.iter().any(|(name, at, _, _)| {
                            line.strip_prefix("#step ") == Some(&format!("{at} {name}"))
                        });
                        if !had {
                            run.line(&line);
                        }
                    }
                    run
                }
            };
            seen.insert(file, (stamp.0, stamp.1, name, run));
        }
        self.0 = seen;
        self.0
            .values()
            .filter(|(_, _, _, run)| run.start > 0)
            .map(|(_, _, name, run)| (name.clone(), run.clone()))
            .collect()
    }
}

/// A held lock as the kernel lists it: who, and whether alone.
fn holders(proc_dir: &Path, folder: &Path) -> Vec<(String, u32, bool)> {
    let files: HashMap<u64, String> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            Some((
                e.metadata().ok()?.ino(),
                name.strip_suffix(".lock")?.to_owned(),
            ))
        })
        .collect();
    let mut found: Vec<(String, u32, bool)> = fs::read_to_string(proc_dir.join("locks"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            // `1: FLOCK  ADVISORY  WRITE 4242 00:19:131 0 EOF`
            let words: Vec<&str> = line.split_whitespace().collect();
            let [_, "FLOCK", _, kind, pid, place, ..] = words[..] else {
                return None;
            };
            let inode = place.rsplit(':').next()?.parse().ok()?;
            Some((
                files.get(&inode)?.clone(),
                pid.parse().ok()?,
                kind == "WRITE",
            ))
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

/// What a process of AXIOM is doing, from its command line; other programs
/// only by name, because their words can hold anything.
fn who(proc_dir: &Path, pid: u32) -> String {
    let dir = proc_dir.join(pid.to_string());
    let line = fs::read(dir.join("cmdline")).unwrap_or_default();
    let mut words = line
        .split(|b| *b == 0)
        .map(String::from_utf8_lossy)
        .filter(|w| !w.is_empty());
    if words
        .next()
        .is_some_and(|p| p.ends_with("/axiom") || p == "axiom")
    {
        let words: Vec<_> = words.take(3).map(std::borrow::Cow::into_owned).collect();
        return format!("axiom {}", words.join(" "))
            .chars()
            .take(60)
            .collect();
    }
    fs::read_to_string(dir.join("comm"))
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// What the program that serves the Pi has read so far.
fn sent(proc_dir: &Path) -> Option<u64> {
    let mut most = None;
    for entry in fs::read_dir(proc_dir).ok()?.flatten() {
        let dir = entry.path();
        if fs::read_to_string(dir.join("comm")).is_ok_and(|c| c.trim() == "rsync") {
            let line = fs::read(dir.join("cmdline")).unwrap_or_default();
            let io = fs::read_to_string(dir.join("io")).unwrap_or_default();
            let read = io
                .lines()
                .find_map(|l| l.strip_prefix("rchar: "))
                .and_then(|n| n.trim().parse::<u64>().ok());
            if line.windows(8).any(|w| w == b"--sender") {
                most = most.max(read);
            }
        }
    }
    most
}

/// The bytes below `dir` that changed after `since`: what the Pi still has
/// to fetch when its session begins.
fn newer(dir: &Path, since: i64, depth: u32) -> u64 {
    let mut sum = 0;
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() && depth > 0 {
            sum += newer(&entry.path(), since, depth - 1);
        } else if meta.is_file() && meta.mtime() > since {
            sum += meta.len();
        }
    }
    sum
}

/// What is known between two looks.
#[derive(Default)]
pub struct Watch {
    outputs: Outputs,
    /// Of the running fetch: its beginning and what it will take.
    fetch: Option<(i64, u64)>,
    /// The last search for Borg and what it found.
    borg: Option<(i64, Option<Value>)>,
    /// The same for the program that serves the Pi.
    sent: Option<(i64, Option<u64>)>,
}

impl Watch {
    /// What AXIOM does at this moment. The numbers of bytes only grow; the
    /// page makes the rate of them.
    pub fn look(&mut self, paths: &Paths, history: Option<&History>, now: i64) -> Value {
        let proc_dir = paths.proc_dir();
        let lock_dir = paths.lock_dir();
        let runs = self.outputs.read(paths);
        let alive = |run: &Run| run.end.is_none() && proc_dir.join(run.pid.to_string()).exists();
        let jobs: Vec<Value> = runs
            .iter()
            .map(|(name, run)| {
                json!({
                    "name": name, "start": run.start, "end": run.end, "code": run.code,
                    "live": alive(run), "steps": run.steps,
                })
            })
            .collect();
        let held = holders(&proc_dir, &lock_dir);
        let locks: Vec<Value> = held
            .iter()
            // Every job of the schedule holds one of its own; it says nothing new.
            .filter(|(name, _, _)| !name.starts_with("job-") && !matches!(&**name, "tick" | "web"))
            .map(|(name, pid, alone)| {
                let since = crate::kv::value(&lock_dir.join(format!("{name}.lock")), "started")
                    .and_then(|t| t.parse::<i64>().ok());
                json!([name, who(&proc_dir, *pid), alone, since])
            })
            .collect();
        let waits: Vec<Value> = fs::read_dir(lock_dir.join("repo-demand"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let (pid, id) = name.split_once('-')?;
                let pid: u32 = pid.parse().ok()?;
                proc_dir
                    .join(pid.to_string())
                    .exists()
                    .then(|| json!([format!("repository-{id}"), who(&proc_dir, pid)]))
            })
            .collect();
        let marker = crate::state::RunState::new(paths.run_marker())
            .read()
            .ok()
            .flatten();
        let running = marker.filter(|m| proc_dir.join(m.pid.to_string()).exists());
        let phases = running
            .as_ref()
            .zip(history)
            .map(|(m, history)| phases_since(history, m.started_at))
            .unwrap_or_default();
        let running = running.map(|m| m.phase);
        // Looking through all processes costs; only when there is a reason.
        let repository = held
            .iter()
            .any(|(name, _, _)| name.starts_with("repository"));
        let borg = if repository {
            let fresh = |(at, _): &(i64, _)| (0..SEARCH).contains(&(now - at));
            if !self.borg.as_ref().is_some_and(fresh) {
                let found = Some(crate::progress::read_borg_activity(&proc_dir))
                    .filter(|a| a.processes > 0)
                    .map(|a| json!([a.read, a.written, a.processes]));
                self.borg = Some((now, found));
            }
            self.borg.as_ref().and_then(|(_, found)| found.clone())
        } else {
            self.borg = None;
            None
        };
        let session = held.iter().any(|(name, _, _)| name == "offsite-session");
        let fetch = if session {
            let since = crate::kv::value(&lock_dir.join("offsite-session.lock"), "started")
                .and_then(|t| t.parse::<i64>().ok())
                .unwrap_or(now);
            if self.fetch.is_none_or(|(at, _)| at != since) {
                let last = crate::kv::epoch(&paths.offsite_pull_file(), "served_at").unwrap_or(0);
                // Only the names from the export: whoever looks into its
                // mounts keeps them busy when the session ends.
                let all = fs::read_dir(paths.offsite_export_dir())
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| newer(&paths.backup_mount().join(e.file_name()), last, 6))
                    .sum();
                self.fetch = Some((since, all));
            }
            let all = self.fetch.map(|(_, all)| all).filter(|all| *all > 0);
            if !self
                .sent
                .is_some_and(|(at, _)| (0..SEARCH).contains(&(now - at)))
            {
                self.sent = Some((now, sent(&proc_dir)));
            }
            self.sent
                .and_then(|(_, read)| read)
                .map(|read| json!([since, read, all]))
        } else {
            self.sent = None;
            self.fetch = None;
            None
        };
        json!({
            "jobs": jobs, "phase": running, "phases": phases, "locks": locks, "waits": waits,
            "borg": borg, "fetch": fetch, "away": crate::services::away(paths),
        })
    }
}

/// Each phase since `start` with the moment it began: the page loaded its
/// data maybe before the run, and the marker only knows when the run started.
fn phases_since(history: &History, start: i64) -> Vec<Value> {
    let query = Query {
        kind: Some("phase".to_owned()),
        since: Some(start),
        until: None,
    };
    let events = history.events(&query).unwrap_or_default();
    events
        .iter()
        .filter_map(|e| Some(json!([e.time, e.data.get("p")?])))
        .collect()
}

/// Bytes read and written since the start of each of these disks.
fn io(proc_dir: &Path, members: &[String]) -> BTreeMap<String, (u64, u64)> {
    let text = fs::read_to_string(proc_dir.join("diskstats")).unwrap_or_default();
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            let name = *f.get(2)?;
            if !members.iter().any(|m| m == name) {
                return None;
            }
            // Sectors of 512 bytes, whatever the disk uses.
            let bytes = |i: usize| f.get(i)?.parse::<u64>().ok().map(|n| n * 512);
            Some((name.to_owned(), (bytes(5)?, bytes(9)?)))
        })
        .collect()
}

/// Follows the access logs from their end on.
#[derive(Default)]
struct Tail {
    at: HashMap<PathBuf, (u64, u64)>,
    began: bool,
}

impl Tail {
    fn read(&mut self, env: &Env<'_>, sources: &Sources) -> Vec<(Request, Live)> {
        let rules = Rules {
            settings: env.settings,
            places: &sources.places,
        };
        let mut found = Vec::new();
        for (file, log, inode, size) in caddy::logs(env) {
            let from = match self.at.get(&file) {
                Some((old, at)) if *old == inode && *at <= size => *at,
                // New or emptied: from its beginning. On the first look only
                // what comes from now on.
                Some(_) => 0,
                None if self.began => 0,
                None => size,
            };
            if from == size {
                self.at.insert(file, (inode, size));
                continue;
            }
            let Ok((data, end)) = caddy::read_from(&file, from) else {
                continue;
            };
            let stack = sources.logs.get(&log).unwrap_or(&log);
            found.extend(
                data.split(|b| *b == b'\n')
                    .filter(|l| !l.is_empty())
                    .filter_map(|l| caddy::parse_live(l, stack, &rules)),
            );
            self.at.insert(file, (inode, end));
        }
        self.began = true;
        found.sort_by_key(|(r, _)| r.time);
        found
    }
}

/// The columns of a request for the page: a number that only grows, then the
/// ones of `traffic.tail`, then the country, the bytes and the user. Unlike
/// there, the path is whole.
fn row(number: i64, r: &Request, live: &Live, country: &str) -> Value {
    json!([
        number, r.time, r.source, r.who, r.ip, r.verdict, r.stack, live.line, r.status, r.ms,
        r.program, country, r.bytes, live.user
    ])
}

fn publish(file: &Path, text: &str) -> Result<()> {
    // Not to the disk: it lies in memory and is replaced every second.
    let part = file.with_extension("part");
    fs::write(&part, text)?;
    fs::set_permissions(&part, fs::Permissions::from_mode(0o644))?;
    fs::rename(&part, file)?;
    Ok(())
}

/// One feed: what it remembers from round to round.
pub struct Feed {
    tail: Tail,
    watch: Watch,
    list: VecDeque<String>,
    unwritten: bool,
    number: i64,
    last: (i64, String),
    sources: Sources,
    land: Option<Countries>,
    land_at: Option<SystemTime>,
    round: u32,
    seconds: super::seconds::Seconds,
    programs: super::procs::Sampler,
}

impl Feed {
    #[must_use]
    pub fn new(now: i64) -> Self {
        Self {
            tail: Tail::default(),
            watch: Watch::default(),
            list: VecDeque::new(),
            unwritten: false,
            // Also grows over a restart, so that an open page goes on.
            number: now * 1000,
            last: (0, String::new()),
            sources: Sources::default(),
            land: None,
            land_at: None,
            round: 0,
            seconds: super::seconds::Seconds::default(),
            programs: super::procs::Sampler::default(),
        }
    }

    /// One round.
    ///
    /// # Errors
    /// A file cannot be written.
    pub fn round(&mut self, env: &Env<'_>) -> Result<()> {
        let dir = dir(env.paths);
        // A full or read-only disk must not stop the live stream.
        let pace = super::pace(env.paths, env.now);
        // V-728: the counting service reads as often.
        let told = dir.join("pace");
        if fs::read_to_string(&told)
            .ok()
            .and_then(|t| t.trim().parse().ok())
            != Some(pace)
        {
            publish(&told, &pace.to_string())?;
        }
        let mut kept = self
            .seconds
            .tick(env.paths, env.now, pace, &self.sources.containers);
        if self.round.is_multiple_of(RELOAD) {
            self.sources = fs::read(sources_file(env.paths))
                .ok()
                .and_then(|t| serde_json::from_slice(&t).ok())
                .unwrap_or_default();
            let at = super::country::changed(env);
            if at != self.land_at {
                self.land = super::country::read(env);
                self.land_at = at;
            }
        }
        self.round = self.round.wrapping_add(1);
        let news = self.tail.read(env, &self.sources);
        // The list is kept here and written only for an open page (V-574).
        let watched = super::looked(env.paths, env.now);
        // The programs as often as the page gets values, else every ten
        // seconds: what one looks back at is there.
        let every = if watched { pace } else { super::seconds::EVERY };
        kept = kept.and(
            self.programs
                .tick(env, &dir, every, &self.sources.containers),
        );
        self.unwritten |= !news.is_empty();
        if !news.is_empty() {
            for (request, live) in &news {
                self.number += 1;
                let country = if self.sources.places.of(&request.ip) == Place::Outside {
                    self.land
                        .as_ref()
                        .and_then(|l| l.of(&request.ip))
                        .unwrap_or("")
                } else {
                    "home"
                };
                self.list
                    .push_back(row(self.number, request, live, country).to_string());
            }
            while self.list.len() > KEPT {
                self.list.pop_front();
            }
        }
        let requests = dir.join("requests");
        if (watched && self.unwritten) || !requests.exists() {
            let mut text = String::new();
            for line in &self.list {
                text.push_str(line);
                text.push('\n');
            }
            publish(&requests, &text)?;
            self.unwritten = false;
        }
        // V-564, V-643: the rest is for an open page only. The first state
        // tells the page that the feed is there.
        if !watched && dir.join("state").exists() {
            return kept;
        }
        if watched && let Some(hour) = self.seconds.due(env.now) {
            kept = kept.and(publish(&dir.join("seconds"), &hour));
        }
        let mut state = self.watch.look(env.paths, env.history, env.now);
        if !self.seconds.newest.is_empty() {
            state["sec"] = json!(self.seconds.newest);
        }
        if !self.sources.members.is_empty() {
            state["io"] = json!(io(&env.paths.proc_dir(), &self.sources.members));
        }
        let text = state.to_string();
        if text != self.last.1 || env.now - self.last.0 >= ALIVE {
            state["at"] = json!(env.now);
            publish(&dir.join("state"), &state.to_string())?;
            self.last = (env.now, text);
        }
        kept
    }
}

/// What is done with the surroundings of one moment.
type Work<'a> = &'a mut dyn FnMut(&Env<'_>);

/// The logs of containers, beside the rest (V-774): a slow `docker logs` must
/// not hold up the values of the seconds.
fn follow_logs(env: &dyn Fn(Work<'_>)) {
    let mut logs = super::logs::Logs::default();
    let mut said = String::new();
    while crate::signals::pending().is_none() {
        env(&mut |env| tell(&mut said, logs.round(env)));
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Says a problem once, not every second.
fn tell(said: &mut String, done: Result<()>) {
    let problem = done.map_err(|e| e.message().to_owned()).err();
    let problem = problem.unwrap_or_default();
    if problem != *said {
        if !problem.is_empty() {
            eprintln!("axiom web feed: {problem}");
        }
        *said = problem;
    }
}

/// Runs until the service ends.
///
/// # Errors
/// The folder cannot be made.
pub fn run(
    paths: &Paths,
    runner: &dyn crate::exec::Runner,
    logger: &crate::log::Logger,
    zone: &jiff::tz::TimeZone,
) -> Result<()> {
    let now = || jiff::Timestamp::now().as_second();
    for (folder, mode) in [
        (paths.run_dir(), 0o700),
        (dir(paths), 0o755),
        (crate::output::dir(paths), 0o755),
    ] {
        fs::create_dir_all(&folder)?;
        fs::set_permissions(&folder, fs::Permissions::from_mode(mode))?;
    }
    let mut feed = Feed::new(now());
    let mut settings = Settings::default();
    let mut said = String::new();
    let plain = Settings::default();
    let env = |settings: &Settings, work: Work<'_>| {
        work(&Env {
            paths,
            runner,
            logger,
            history: None,
            settings,
            hostname: "",
            now: now(),
            zone,
            fetch: &super::fetch,
        });
    };
    std::thread::scope(|scope| {
        scope.spawn(|| follow_logs(&|work| env(&plain, work)));
        while crate::signals::pending().is_none() {
            if feed.round.is_multiple_of(RELOAD)
                && let Ok(read) = super::settings_of(paths)
            {
                settings = read;
            }
            env(&settings, &mut |env| tell(&mut said, feed.round(env)));
            std::thread::sleep(Duration::from_secs(1));
        }
        // systemd stopped it: no failure, which the monitor would report.
        std::process::exit(0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn only_the_disks_of_a_mirror_are_counted() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("diskstats"),
            "   8  16 sdb 1 0 4 0 1 0 6 0\n   8   0 sda 1 0 9 0 1 0 9 0\n",
        )
        .unwrap();
        let found = io(dir.path(), &["sdb".to_owned()]);
        assert_eq!(found, BTreeMap::from([("sdb".to_owned(), (2048, 3072))]));
    }

    #[test]
    fn the_kernel_tells_who_holds_a_lock() {
        let b = Bench::new();
        b.write("run/axiom/locks/maintenance.lock", "started=100\n");
        b.write("run/axiom/locks/job-web.lock", "");
        let inode = |name: &str| fs::metadata(b.paths.lock_dir().join(name)).unwrap().ino();
        b.write(
            "proc/locks",
            &format!(
                "1: FLOCK  ADVISORY  WRITE 42 00:19:{} 0 EOF\n2: FLOCK  ADVISORY  WRITE 42 00:19:{} 0 EOF\n3: POSIX  ADVISORY  READ 7 00:19:1 0 EOF\n",
                inode("maintenance.lock"),
                inode("job-web.lock")
            ),
        );
        b.write("proc/42/cmdline", "/usr/local/bin/axiom\0backup\0run\0");
        b.write("run/axiom/locks/repo-demand/42-aio-borg", "");
        b.write("run/axiom/locks/repo-demand/43-aio-borg", "");
        let seen = Watch::default().look(&b.paths, None, 200);
        assert_eq!(
            seen["locks"],
            json!([["maintenance", "axiom backup run", true, 100]])
        );
        // The process that wanted it is gone in one case.
        assert_eq!(
            seen["waits"],
            json!([["repository-aio-borg", "axiom backup run"]])
        );
    }

    #[test]
    fn a_running_night_is_seen_with_its_step_and_the_services_that_are_away() {
        let b = Bench::new();
        b.write("proc/42/comm", "axiom");
        b.write("proc/77/comm", "borg\n");
        b.write("proc/77/io", "rchar: 900\nwchar: 50\n");
        // Borg is looked for only while a repository is held (V-565).
        b.write("run/axiom/locks/repository-aio.lock", "");
        let lock = fs::metadata(b.paths.lock_dir().join("repository-aio.lock")).unwrap();
        b.write(
            "proc/locks",
            &format!("1: FLOCK  ADVISORY  WRITE 42 00:19:{} 0 EOF\n", lock.ino()),
        );
        b.write(
            "run/axiom/output/nightly",
            "#run 100 42\n#step 101 pull\n#done 110 0\n#step 111 backup\n112 OUT x\n",
        );
        b.write("run/axiom/output/vaults", "#run 50 41\n#end 60 1\n");
        b.write(
            "var/lib/axiom/backup-services",
            "/srv/blog/compose.yaml\tweb\tstopped\n/srv/chat/compose.yaml\tapp\tstarted\n",
        );
        let mut watch = Watch::default();
        let seen = watch.look(&b.paths, None, 200);
        assert_eq!(seen["jobs"][0]["name"], "nightly");
        assert_eq!(seen["jobs"][0]["live"], true);
        assert_eq!(
            seen["jobs"][0]["steps"],
            json!([["pull", 101, 110, 0], ["backup", 111, null, null]])
        );
        assert_eq!(seen["jobs"][1]["code"], 1);
        assert_eq!(seen["borg"], json!([900, 50, 1]));
        assert_eq!(seen["away"], json!(["blog"]));
        // The file began anew because it was too long: the steps stay known.
        b.write("run/axiom/output/nightly", "300 INFO …\n#done 310 0\n");
        let seen = watch.look(&b.paths, None, 320);
        assert_eq!(seen["jobs"][0]["steps"][1], json!(["backup", 111, 310, 0]));
    }

    #[test]
    fn a_phase_of_a_running_run_comes_with_its_own_time() {
        let b = Bench::new();
        b.write("proc/42/comm", "axiom");
        b.write(
            "var/lib/axiom/active-run",
            "format = 1\nrun_id = \"r\"\nboot_id = \"x\"\npid = 42\nstarted_at = 100\nphase = \"aio-update\"\nstatus = \"running\"\n",
        );
        let history = History::open(&b.paths.state_dir().join("phases.db")).unwrap();
        for (time, name) in [
            (50, "sync"),
            (105, "stopping-services"),
            (270, "aio-update"),
        ] {
            history
                .try_record(time, "phase", None, &[("p", name.into())])
                .unwrap();
        }
        let seen = Watch::default().look(&b.paths, Some(&history), 300);
        assert_eq!(seen["phase"], "aio-update");
        assert_eq!(
            seen["phases"],
            json!([[105, "stopping-services"], [270, "aio-update"]])
        );
    }

    #[test]
    fn a_fetch_knows_how_much_is_new_since_the_last_one() {
        let b = Bench::new();
        b.write("run/axiom/locks/offsite-session.lock", "started=150\n");
        let lock = fs::metadata(b.paths.lock_dir().join("offsite-session.lock")).unwrap();
        b.write(
            "proc/locks",
            &format!("1: FLOCK  ADVISORY  WRITE 42 00:19:{} 0 EOF\n", lock.ino()),
        );
        b.write("proc/90/comm", "rsync\n");
        b.write("proc/90/cmdline", "rsync\0--server\0--sender\0.\0");
        b.write("proc/90/io", "rchar: 40\n");
        fs::create_dir_all(b.paths.offsite_export_dir().join("aio")).unwrap();
        fs::create_dir_all(b.paths.backup_mount().join("aio/borg/data")).unwrap();
        fs::write(b.paths.backup_mount().join("aio/borg/data/1"), "0123456789").unwrap();
        // What does not belong to the export does not count.
        fs::write(b.paths.backup_mount().join("other"), "0123456789").unwrap();
        let seen = Watch::default().look(&b.paths, None, 200);
        assert_eq!(seen["fetch"], json!([150, 40, 10]));
    }

    #[test]
    fn only_requests_from_now_on_are_passed_on_and_numbers_grow() {
        let b = Bench::new();
        let zone = jiff::tz::TimeZone::UTC;
        let settings = Settings {
            enabled: true,
            caddy_logs: vec!["/log".into()],
            ..Settings::default()
        };
        let env = Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            history: None,
            settings: &settings,
            hostname: "",
            now: 1_798_023_600,
            zone: &zone,
            fetch: &|_, _| Ok(()),
        };
        let line = |uri: &str| {
            json!({"ts": 1_798_023_600.5, "duration": 0.01, "size": 5, "status": 200,
                "request": {"client_ip": "203.0.113.9", "method": "GET", "uri": uri}})
            .to_string()
                + "\n"
        };
        keep(
            &b.paths,
            &Sources {
                logs: BTreeMap::from([("blog".to_owned(), "wordpress".to_owned())]),
                ..Sources::default()
            },
        )
        .unwrap();
        fs::create_dir_all(dir(&b.paths)).unwrap();
        b.write("log/blog-access.log", &line("/old"));
        let mut feed = Feed::new(5);
        feed.round(&env).unwrap();
        assert_eq!(b.read("run/axiom/live/requests"), "");
        b.write(
            "log/blog-access.log",
            &(line("/old") + &line("/new?key=secret")),
        );
        b.write("log/late-access.log", &line("/late"));
        feed.round(&env).unwrap();
        assert_eq!(b.read("run/axiom/live/requests"), "");
        // Somebody opens the page: what came meanwhile is all there.
        b.write("run/axiom-gate/look", "");
        fs::File::options()
            .write(true)
            .open(b.paths.root().join("run/axiom-gate/look"))
            .unwrap()
            .set_modified(SystemTime::now())
            .unwrap();
        feed.round(&env).unwrap();
        let text = b.read("run/axiom/live/requests");
        let rows: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!((&rows[0][0], &rows[1][0]), (&json!(5001), &json!(5002)));
        assert_eq!(
            (&rows[0][6], &rows[0][7]),
            (&json!("wordpress"), &json!("GET /new"))
        );
        assert!(b.read("run/axiom/live/state").contains("\"at\":1798023600"));
    }

    #[test]
    fn without_an_open_page_the_state_is_not_made() {
        let b = Bench::new();
        let zone = jiff::tz::TimeZone::UTC;
        let settings = Settings::default();
        let mut env = Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            history: None,
            settings: &settings,
            hostname: "",
            now: 1_798_023_600,
            zone: &zone,
            fetch: &|_, _| Ok(()),
        };
        let state = dir(&b.paths).join("state");
        fs::create_dir_all(dir(&b.paths)).unwrap();
        let mut feed = Feed::new(env.now);
        feed.round(&env).unwrap();
        fs::write(&state, "old").unwrap();
        env.now += 3600;
        feed.round(&env).unwrap();
        assert_eq!(fs::read_to_string(&state).unwrap(), "old");
        // Somebody opens a page.
        b.write("run/axiom-gate/look", "");
        fs::File::options()
            .write(true)
            .open(b.paths.root().join("run/axiom-gate/look"))
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(env.now.cast_unsigned() + 1))
            .unwrap();
        env.now += 1;
        feed.round(&env).unwrap();
        assert_ne!(fs::read_to_string(&state).unwrap(), "old");
    }
}
