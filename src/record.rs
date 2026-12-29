//! What a failed or unconfirmed run leaves behind: incident files, evidence
//! files and the facts of the nightly run.
//!
//! None of it may change the outcome of the operation it reports on, so
//! every function here reports its own problems as warnings only.

use crate::exec::{Command, Runner, tail_lines};
use crate::fsutil;
use crate::history::History;
use crate::log::Logger;
use crate::paths::Paths;
use crate::timefmt::format_epoch;
use jiff::tz::TimeZone;
use regex::Regex;
use serde_json::json;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

/// Evidence files kept per kind.
pub const EVIDENCE_KEEP: usize = 10;
/// Largest evidence file in bytes.
pub const EVIDENCE_MAX_BYTES: usize = 262_144;
/// Lines of a command output kept in evidence.
const EVIDENCE_COMMAND_TAIL_LINES: usize = 300;

/// Kind names: `^[a-z][a-z0-9-]{0,47}$`.
fn valid_kind(kind: &str) -> bool {
    let mut chars = kind.chars();
    kind.len() <= 48
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Writes incident and evidence files below the state directory.
pub struct Recorder<'a> {
    pub paths: &'a Paths,
    pub logger: &'a Logger,
    pub history: Option<&'a History>,
    pub now: i64,
    pub zone: TimeZone,
}

impl Recorder<'_> {
    /// Records an incident; never fails (a problem is a warning).
    pub fn note_incident(&self, kind: &str, summary: &str, details: Option<&str>) {
        if self.stopped() {
            return;
        }
        // Every incident says in one line how the machine was (V-116).
        let mut text = details.unwrap_or_default().to_owned();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        let _ = write!(text, "machine: {}", machine_state(self.paths));
        if self.incident(kind, summary, Some(&text)).is_none() {
            self.logger.warn(&format!(
                "Could not record the incident file for: {summary}"
            ));
        }
    }

    /// A stop request (Ctrl+C, SIGTERM) is pending: what failed since is a
    /// consequence of it, not a fault, so no incident is written (V-158).
    fn stopped(&self) -> bool {
        if let Some(signal) = crate::signals::stopping() {
            self.logger.info(&format!(
                "No incident is recorded: the run was stopped by {}.",
                crate::signals::name(signal)
            ));
            true
        } else {
            false
        }
    }

    /// `incident-<time>-<kind>.txt` in the state directory: never overwrites
    /// an earlier one, private, atomic. `None` on any problem.
    fn incident(&self, kind: &str, summary: &str, details: Option<&str>) -> Option<PathBuf> {
        if !valid_kind(kind) {
            return None;
        }
        let redactor = self.logger.redactor();
        let summary = redactor.apply(summary);
        let stamp = format_epoch(self.now, &self.zone, "%Y%m%dT%H%M%S");
        let date = format_epoch(self.now, &TimeZone::UTC, "%Y-%m-%dT%H:%M:%SZ");
        let mut body = format!(
            "kind={kind}\ndate={date}\nrun_id={}\nsummary={summary}\n",
            self.logger.run_id().as_str()
        );
        if let Some(details) = details.filter(|d| !d.is_empty()) {
            body.push_str("details:\n");
            body.push_str(&redactor.apply(details));
            body.push('\n');
        }
        let dir = self.paths.state_dir();
        fsutil::create_private_dir(&dir).ok()?;
        let mut file = dir.join(format!("incident-{stamp}-{kind}.txt"));
        let mut suffix = 0;
        while fs::symlink_metadata(&file).is_ok() {
            suffix += 1;
            file = dir.join(format!(
                "incident-{stamp}-{}-{suffix}-{kind}.txt",
                std::process::id()
            ));
        }
        fsutil::write_atomic(&file, body.as_bytes(), 0o600).ok()?;
        prune_incidents(&dir, kind);
        self.logger
            .info(&format!("Incident recorded: {}", file.display()));
        if let Some(history) = self.history {
            history.record(
                self.logger,
                self.now,
                "inc",
                None,
                &[("c", json!(kind)), ("st", json!("open"))],
            );
        }
        Some(file)
    }

    /// The one way a module reports a failure that needs a person (V-116):
    /// first the evidence, then the incident file that names the evidence
    /// (or says that there is none) and the state of the machine, and the
    /// caller then alerts with [`Raised::note`] in the message. Never fails.
    #[allow(clippy::must_use_candidate)] // a caller may only want the files written
    pub fn raise(
        &self,
        kind: &str,
        reason: &str,
        evidence: Option<Evidence>,
        details: Option<&str>,
    ) -> Raised {
        if self.stopped() {
            return Raised::default();
        }
        let evidence_file = evidence.and_then(|e| self.keep_evidence(kind, e));
        let mut text = details.unwrap_or_default().to_owned();
        if !text.is_empty() {
            text.push('\n');
        }
        match &evidence_file {
            Some(file) => {
                let _ = writeln!(text, "evidence: {}", file.display());
            }
            None => text.push_str("evidence: none was kept\n"),
        }
        let _ = writeln!(text, "machine: {}", machine_state(self.paths));
        let incident = self.incident(kind, reason, Some(text.trim_end()));
        if incident.is_none() {
            self.logger
                .warn(&format!("Could not record the incident file for: {reason}"));
        }
        Raised {
            incident,
            evidence: evidence_file,
        }
    }

    #[must_use = "the file may be named in a message"]
    /// Writes the collected `evidence` as `evidence/<kind>-<time>-<random>.txt`
    /// (redacted before it is shortened) and prunes old files of the kind.
    /// Never fails; returns the file if one was written.
    #[allow(clippy::needless_pass_by_value)] // the text is spent once it is written
    pub fn keep_evidence(&self, kind: &str, evidence: Evidence) -> Option<PathBuf> {
        if !valid_kind(kind) {
            return None;
        }
        let dir = self.paths.state_dir().join("evidence");
        if fs::symlink_metadata(&dir).is_err() && fsutil::create_private_dir(&dir).is_err() {
            return None;
        }
        let usable = fs::symlink_metadata(&dir)
            .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink() && m.mode() & 0o200 != 0);
        if !usable {
            self.logger
                .warn("The evidence directory is not usable; no evidence was kept.");
            return None;
        }
        let text = redact_evidence(&self.logger.redactor().apply(&evidence.text));
        let stamp = format_epoch(self.now, &self.zone, "%Y%m%dT%H%M%S");
        let (file, mut handle) = create_unique(&dir, &format!("{kind}-{stamp}-"))?;
        let bytes = text.as_bytes();
        let cut = floor_char_boundary(&text, EVIDENCE_MAX_BYTES.min(bytes.len()));
        if handle
            .write_all(&bytes[..cut])
            .and_then(|()| handle.sync_all())
            .is_err()
        {
            let _ = fs::remove_file(&file);
            self.logger.warn("The evidence file could not be written.");
            return None;
        }
        self.logger
            .info(&format!("Evidence was kept in {}", file.display()));
        prune(&dir, kind);
        Some(file)
    }
}

/// What `raise` left behind.
#[derive(Clone, Debug, Default)]
pub struct Raised {
    pub incident: Option<PathBuf>,
    pub evidence: Option<PathBuf>,
}

impl Raised {
    /// The lines for the end of an alert: where the evidence and the incident
    /// are, so that nobody has to look for them.
    #[must_use]
    pub fn note(&self) -> String {
        let mut text = String::new();
        if let Some(file) = &self.evidence {
            let _ = write!(text, "\nEvidence: {}", file.display());
        }
        if let Some(file) = &self.incident {
            let _ = write!(text, "\nIncident: {}", file.display());
        }
        text
    }
}

/// Load, available memory and uptime in one line, from `/proc` (what a
/// person wants to know first when reading an incident later).
#[must_use]
pub fn machine_state(paths: &Paths) -> String {
    let proc = paths.proc_dir();
    let read = |name: &str| fs::read_to_string(proc.join(name)).unwrap_or_default();
    let load = read("loadavg");
    let load: Vec<&str> = load.split_whitespace().take(3).collect();
    let memory = read("meminfo")
        .lines()
        .find_map(|l| l.strip_prefix("MemAvailable:"))
        .and_then(|v| {
            v.split_whitespace()
                .next()
                .and_then(|n| n.parse::<u64>().ok())
        })
        .map(|kib| format!("{} MiB free", kib / 1024));
    let uptime = read("uptime")
        .split_whitespace()
        .next()
        .and_then(|s| s.split('.').next().and_then(|n| n.parse::<u64>().ok()))
        .map(|s| format!("up {} d {} h", s / 86_400, s % 86_400 / 3600));
    let parts = [
        (!load.is_empty()).then(|| format!("load {}", load.join(" "))),
        memory,
        uptime,
    ];
    let line: Vec<String> = parts.into_iter().flatten().collect();
    if line.is_empty() {
        "not readable".to_owned()
    } else {
        line.join(", ")
    }
}

fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    while !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// Creates `<prefix><6 random characters>.txt` exclusively, mode 0600.
fn create_unique(dir: &Path, prefix: &str) -> Option<(PathBuf, fs::File)> {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut seed = u64::from(std::process::id())
        ^ std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(0));
    for _ in 0..100 {
        let mut name = String::new();
        for _ in 0..6 {
            // xorshift: the name only has to differ, not be secret
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let index = usize::try_from(seed % 62).unwrap_or(0);
            name.push(char::from(ALPHABET[index]));
        }
        let path = dir.join(format!("{prefix}{name}.txt"));
        if let Ok(file) = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            return Some((path, file));
        }
    }
    None
}

/// Keeps the newest `EVIDENCE_KEEP` incident files of `kind`:
/// `incident-<stamp>-<kind>.txt`, or with `<pid>-<number>-` before the kind.
fn prune_incidents(dir: &Path, kind: &str) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let of_kind = |name: &str| {
        let Some(rest) = name
            .strip_prefix("incident-")
            .and_then(|r| r.strip_suffix(".txt"))
            .and_then(|r| r.get("YYYYmmddTHHMMSS-".len()..))
        else {
            return false;
        };
        let mut parts = rest.splitn(3, '-');
        let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
        rest == kind
            || matches!((parts.next(), parts.next(), parts.next()),
                (Some(pid), Some(n), Some(k)) if digits(pid) && digits(n) && k == kind)
    };
    let mut files: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .filter(|(name, _)| of_kind(name))
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, old) in files.into_iter().skip(EVIDENCE_KEEP) {
        let _ = fs::remove_file(old);
    }
}

/// Keeps the newest `EVIDENCE_KEEP` files `<kind>-<digit>*.txt`.
fn prune(dir: &Path, kind: &str) {
    let prefix = format!("{kind}-");
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.strip_prefix(&prefix)
                .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
                && Path::new(&name).extension().is_some_and(|e| e == "txt")
                && e.file_type().is_ok_and(|t| t.is_file())
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    files.sort_by_key(|(time, _)| std::cmp::Reverse(*time));
    for (_, old) in files.into_iter().skip(EVIDENCE_KEEP) {
        let _ = fs::remove_file(old);
    }
}

fn patterns() -> &'static [(Regex, &'static str)] {
    static PATTERNS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            (r"://[^/@\s]+:[^@\s]*@", "://[REDACTED]@"),
            (
                r"(?i)([A-Za-z0-9_]*(?:PASSWORD|PASSPHRASE|TOKEN|SECRET|CREDENTIAL|APIKEY|API_KEY)[A-Za-z0-9_]*)\s*[=:]\s*\S+",
                "$1=[REDACTED]",
            ),
            (r"(Bearer|Basic)\s+[A-Za-z0-9._~+/=-]+", "$1 [REDACTED]"),
        ]
        .into_iter()
        .map(|(p, r)| (Regex::new(p).expect("static pattern"), r))
        .collect()
    })
}

/// Secret-like patterns (URL credentials, variables with PASSWORD, TOKEN
/// and the like, `Bearer`/`Basic` tokens). IP addresses and host names stay
/// readable on purpose.
#[must_use]
pub fn redact_evidence(text: &str) -> String {
    let mut out = text.to_owned();
    for (pattern, replacement) in patterns() {
        out = pattern.replace_all(&out, *replacement).into_owned();
    }
    out
}

/// Text collected for one evidence file.
#[derive(Clone, Debug, Default)]
pub struct Evidence {
    text: String,
}

impl Evidence {
    /// Starts an evidence text.
    #[must_use]
    pub fn begin(reason: &str, run_id: &str) -> Self {
        Self {
            text: format!("reason: {reason}\nrun_id: {run_id}\n"),
        }
    }

    pub fn add_text(&mut self, title: &str, text: &str) {
        self.text.push_str("\n== ");
        self.text.push_str(title);
        self.text.push('\n');
        self.text.push_str(text);
        self.text.push('\n');
    }

    /// Output and exit status of a read-only diagnostic command (own time
    /// limit; a hanging command only costs that).
    pub fn add_command(
        &mut self,
        runner: &dyn Runner,
        title: &str,
        limit: Duration,
        argv: &[&str],
    ) {
        let Some((first, rest)) = argv.split_first() else {
            return;
        };
        let _cleanup = crate::signals::CleanupGuard::begin();
        let command = Command::new(first, rest, limit);
        match runner.run(&command) {
            Ok(out) => {
                let status = match out.status {
                    crate::exec::Status::Exited(code) => code.to_string(),
                    crate::exec::Status::Signaled(sig) => format!("signal {sig}"),
                    crate::exec::Status::TimedOut => "timed out".to_owned(),
                    crate::exec::Status::Yielded => "paused for another user".to_owned(),
                };
                let mut text = out.stdout;
                text.push_str(&out.stderr);
                let text = tail_lines(&text, EVIDENCE_COMMAND_TAIL_LINES);
                self.add_text(&format!("{title} (exit status {status})"), &text);
            }
            Err(_) => self.add_text(&format!("{title} (exit status 127)"), ""),
        }
    }

    /// The state every failed mutating run needs to be understood
    /// afterwards: run phase, containers, free space of `paths`, mounts.
    pub fn add_system_state(&mut self, runner: &dyn Runner, phase: Option<&str>, paths: &[&Path]) {
        self.add_text("run phase", phase.unwrap_or("none"));
        let short = Duration::from_secs(15);
        self.add_command(
            runner,
            "docker ps -a",
            short,
            &["docker", "ps", "-a", "--format", "{{.Names}} {{.Status}}"],
        );
        for path in paths {
            let shown = path.display().to_string();
            self.add_command(runner, &format!("df {shown}"), short, &["df", "-h", &shown]);
        }
        self.add_command(
            runner,
            "mounts",
            short,
            &["findmnt", "--real", "-o", "TARGET,SOURCE,FSTYPE,OPTIONS"],
        );
    }
}

/// The private file in which the nightly run collects facts for its
/// summary message.
#[derive(Clone, Debug)]
pub struct Facts {
    file: Option<PathBuf>,
}

impl Facts {
    /// The facts file named by `AXIOM_NIGHTLY_FACTS`, if it is exactly what
    /// the nightly run creates: `<run dir>/.axiom.<6+ alphanumerics>`, a
    /// regular file (no symlink) owned by this process's user (B-074).
    #[must_use]
    pub fn from_env(paths: &Paths) -> Self {
        let file = std::env::var_os("AXIOM_NIGHTLY_FACTS")
            .map(PathBuf::from)
            .filter(|f| Self::acceptable(paths, f));
        Self { file }
    }

    fn acceptable(paths: &Paths, file: &Path) -> bool {
        let Ok(relative) = file.strip_prefix(paths.run_dir()) else {
            return false;
        };
        let name = relative.to_string_lossy();
        let valid_name = name
            .strip_prefix(".axiom.")
            .is_some_and(|rest| rest.len() >= 6 && rest.bytes().all(|b| b.is_ascii_alphanumeric()));
        valid_name
            && fs::symlink_metadata(file)
                .is_ok_and(|m| m.is_file() && m.uid() == rustix::process::geteuid().as_raw())
    }

    /// No facts are collected (outside a nightly run).
    #[must_use]
    pub fn none() -> Self {
        Self { file: None }
    }

    /// Facts collected in `file` (tests; production uses [`Self::from_env`]).
    #[must_use]
    pub fn at(file: PathBuf) -> Self {
        Self { file: Some(file) }
    }

    /// Whether a nightly run is collecting facts.
    #[must_use]
    pub fn active(&self) -> bool {
        self.file.is_some()
    }

    /// Everything collected so far (empty if no nightly run collects).
    #[must_use]
    pub fn read(&self) -> String {
        self.file
            .as_ref()
            .and_then(|file| fs::read_to_string(file).ok())
            .unwrap_or_default()
    }

    /// One line `KEY<TAB>VALUE` (redacted, single line); without a nightly
    /// run, or for an invalid key, this does nothing. Never fails.
    pub fn add(&self, logger: &Logger, key: &str, value: &str) {
        self.add_redacted(logger.redactor(), key, value);
    }

    /// [`Self::add`] with a redactor instead of a logger (for the sink of the
    /// notifier, which outlives borrows).
    pub fn add_redacted(&self, redactor: &crate::redact::Redactor, key: &str, value: &str) {
        let Some(file) = &self.file else {
            return;
        };
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
            return;
        }
        let value = redactor.apply(&value.replace('\n', " ")).replace('\t', " ");
        if let Ok(mut handle) = OpenOptions::new().append(true).open(file) {
            let _ = writeln!(handle, "{key}\t{value}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::Output;
    use crate::history::Query;
    use crate::testing::Bench;

    fn recorder(b: &Bench) -> Recorder<'_> {
        Recorder {
            paths: &b.paths,
            logger: &b.logger,
            history: Some(&b.history),
            now: 1_796_868_241,
            zone: TimeZone::UTC,
        }
    }

    #[test]
    fn nothing_is_raised_for_what_failed_after_a_stop_request() {
        // V-158: a run stopped by Ctrl+C or SIGTERM writes no incident.
        let b = Bench::new();
        let r = recorder(&b);
        let stop = crate::signals::pretend_stop(2);
        let raised = r.raise("demo", "Demo failed.", None, None);
        r.note_incident("demo", "Demo failed.", None);
        assert!(raised.incident.is_none() && raised.evidence.is_none());
        assert!(!b.paths.state_dir().exists() || incidents(&b).is_empty());
        drop(stop);
        let raised = r.raise("demo", "Demo failed.", None, None);
        assert!(raised.incident.is_some());
    }

    fn incidents(b: &Bench) -> Vec<String> {
        std::fs::read_dir(b.paths.state_dir())
            .map(|dir| {
                dir.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|name| name.starts_with("incident-"))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn incidents_of_one_kind_are_pruned_and_others_stay() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| fs::write(dir.path().join(name), "x").unwrap();
        for n in 10..25 {
            file(&format!("incident-202612{n}T020000-backup.txt"));
        }
        file("incident-20261201T020000-12-1-backup.txt");
        file("incident-20261201T020000-timeshift-backup.txt");
        prune_incidents(dir.path(), "backup");
        let left = fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(left, EVIDENCE_KEEP + 1);
        assert!(
            dir.path()
                .join("incident-20261224T020000-backup.txt")
                .exists()
        );
        assert!(
            dir.path()
                .join("incident-20261201T020000-timeshift-backup.txt")
                .exists()
        );
    }

    #[test]
    fn raise_keeps_the_evidence_then_names_it_in_the_incident_with_the_machine_state() {
        let b = Bench::new();
        b.write("proc/loadavg", "0.52 0.40 0.31 1/200 999\n");
        b.write(
            "proc/meminfo",
            "MemTotal: 8000000 kB\nMemAvailable: 2097152 kB\n",
        );
        b.write("proc/uptime", "190000.55 100.0\n");
        let r = recorder(&b);
        let mut evidence = Evidence::begin("it broke", "r1");
        evidence.add_text("output", "boom");
        let raised = r.raise("demo", "Demo failed.", Some(evidence), Some("extra detail"));
        let evidence_file = raised.evidence.clone().expect("evidence kept");
        let incident = std::fs::read_to_string(raised.incident.clone().expect("incident")).unwrap();
        assert!(incident.contains("summary=Demo failed.\n"), "{incident}");
        assert!(incident.contains("extra detail\n"), "{incident}");
        assert!(
            incident.contains(&format!("evidence: {}\n", evidence_file.display())),
            "{incident}"
        );
        assert!(
            incident.contains("machine: load 0.52 0.40 0.31, 2048 MiB free, up 2 d 4 h"),
            "{incident}"
        );
        let note = raised.note();
        assert!(
            note.contains("\nEvidence: ") && note.contains("\nIncident: "),
            "{note}"
        );
    }

    #[test]
    fn raise_without_evidence_says_so_and_a_bad_kind_only_warns() {
        let b = Bench::new();
        let r = recorder(&b);
        let raised = r.raise("demo", "No evidence.", None, None);
        assert!(raised.evidence.is_none());
        let incident = std::fs::read_to_string(raised.incident.unwrap()).unwrap();
        assert!(incident.contains("evidence: none was kept\n"), "{incident}");
        assert!(incident.contains("machine: not readable"), "{incident}");
        let bad = r.raise("Bad Kind", "x", None, None);
        assert!(bad.incident.is_none() && bad.note().is_empty());
    }

    #[test]
    fn an_incident_is_a_private_file_and_an_archive_event() {
        let b = Bench::new();
        recorder(&b).note_incident("timeshift-snapshot", "it broke", Some("line 1\nline 2"));
        let path = b
            .paths
            .state_dir()
            .join("incident-20261210T020401-timeshift-snapshot.txt");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "kind=timeshift-snapshot\ndate=2026-12-10T02:04:01Z\nrun_id=r1\nsummary=it broke\ndetails:\nline 1\nline 2\nmachine: not readable\n"
        );
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        let events = b.history.events(&Query::default()).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, "inc");
        assert_eq!(events[0].data["c"], json!("timeshift-snapshot"));
        assert_eq!(events[0].data["st"], json!("open"));
    }

    #[test]
    fn incidents_never_overwrite_each_other_and_hide_secrets() {
        let b = Bench::new();
        b.logger.redactor().register("hunter2hunter2");
        let rec = recorder(&b);
        rec.note_incident("x", "first hunter2hunter2", None);
        rec.note_incident("x", "second", None);
        let count = fs::read_dir(b.paths.state_dir())
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("incident-")
            })
            .count();
        assert_eq!(count, 2);
        let first =
            fs::read_to_string(b.paths.state_dir().join("incident-20261210T020401-x.txt")).unwrap();
        assert!(first.contains("summary=first [REDACTED]"), "{first}");
        // Only the state of the machine stands below, no details of the caller.
        assert!(
            first.ends_with("details:\nmachine: not readable\n"),
            "{first}"
        );
    }

    #[test]
    fn an_invalid_incident_kind_only_warns() {
        let b = Bench::new();
        recorder(&b).note_incident("Bad Kind", "summary", None);
        assert!(
            b.log
                .text()
                .contains("Could not record the incident file for: summary")
        );
    }

    #[test]
    fn evidence_is_redacted_private_and_pruned_to_the_newest_ten() {
        let b = Bench::new();
        b.runner
            .route("df -h /x", Output::exited(0, "Filesystem\n", ""));
        let rec = recorder(&b);
        let mut last = None;
        for n in 0..12 {
            let mut evidence = Evidence::begin("test", "r1");
            evidence.add_text("secrets", &format!("n={n}\nBACKUP_PASSPHRASE = abc def\nurl https://user:pw@host/x\nAuthorization: Bearer abc.def-1\nip 192.0.2.1"));
            evidence.add_command(
                b.runner.as_ref(),
                "df /x",
                Duration::from_secs(5),
                &["df", "-h", "/x"],
            );
            last = rec.keep_evidence("timeshift-snapshot", evidence);
            // a distinct mtime for the pruning order
            let file = last.clone().unwrap();
            let age = std::time::SystemTime::now() - Duration::from_secs(1000 - n);
            fs::File::options()
                .write(true)
                .open(&file)
                .unwrap()
                .set_modified(age)
                .unwrap();
        }
        let file = last.unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("reason: test\nrun_id: r1\n"), "{text}");
        assert!(text.contains("BACKUP_PASSPHRASE=[REDACTED]"), "{text}");
        assert!(text.contains("://[REDACTED]@host/x"), "{text}");
        assert!(text.contains("Bearer [REDACTED]"), "{text}");
        assert!(text.contains("ip 192.0.2.1"), "addresses stay readable");
        assert!(
            text.contains("== df /x (exit status 0)\nFilesystem"),
            "{text}"
        );
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
        let dir = b.paths.state_dir().join("evidence");
        assert_eq!(fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), EVIDENCE_KEEP);
        assert!(file.exists(), "the newest file survives");
        // another kind is not touched
        rec.keep_evidence("other", Evidence::begin("x", "r1"))
            .unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), EVIDENCE_KEEP + 1);
    }

    #[test]
    fn evidence_is_cut_at_the_size_limit_without_splitting_a_character() {
        let b = Bench::new();
        let mut evidence = Evidence::begin("big", "r1");
        evidence.add_text("t", &"ä".repeat(EVIDENCE_MAX_BYTES));
        let file = recorder(&b).keep_evidence("big", evidence).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.len() <= EVIDENCE_MAX_BYTES);
        assert!(text.len() >= EVIDENCE_MAX_BYTES - 1);
    }

    #[test]
    fn an_invalid_evidence_kind_keeps_nothing() {
        let b = Bench::new();
        assert!(
            recorder(&b)
                .keep_evidence("../x", Evidence::default())
                .is_none()
        );
        assert!(!b.paths.state_dir().join("evidence").exists());
    }

    #[test]
    fn system_state_lists_phase_containers_space_and_mounts() {
        let b = Bench::new();
        let mut evidence = Evidence::begin("r", "r1");
        evidence.add_system_state(b.runner.as_ref(), Some("backup"), &[Path::new("/mnt/x")]);
        let text = &evidence.text;
        assert!(text.contains("== run phase\nbackup\n"), "{text}");
        assert!(text.contains("== docker ps -a (exit status 127)"), "{text}");
        assert!(text.contains("== df /mnt/x"), "{text}");
        assert!(text.contains("== mounts"), "{text}");
    }

    #[test]
    fn facts_need_the_exact_file_of_the_nightly_run() {
        let b = Bench::new();
        let run = b.paths.run_dir();
        fs::create_dir_all(&run).unwrap();
        let good = run.join(".axiom.AbC123xy");
        fs::write(&good, "").unwrap();
        assert!(Facts::acceptable(&b.paths, &good));
        for bad in [".axiom.short", "other", ".axiom.ab/../c1234567", "../x"] {
            let path = run.join(bad);
            fs::write(&path, "").ok();
            assert!(!Facts::acceptable(&b.paths, &path), "{bad}");
        }
        let link = run.join(".axiom.LinkLink1");
        std::os::unix::fs::symlink(&good, &link).unwrap();
        assert!(!Facts::acceptable(&b.paths, &link), "symlink");
        assert!(!Facts::acceptable(&b.paths, Path::new("/etc/passwd")));
    }

    #[test]
    fn a_fact_is_one_redacted_line_and_invalid_keys_are_ignored() {
        let b = Bench::new();
        b.logger.redactor().register("hunter2hunter2");
        let run = b.paths.run_dir();
        fs::create_dir_all(&run).unwrap();
        let file = run.join(".axiom.AbC123xy");
        fs::write(&file, "").unwrap();
        let facts = Facts::at(file.clone());
        assert!(facts.active());
        facts.add(&b.logger, "timeshift_snapshot", "2026-12-10_03-04-23");
        facts.add(&b.logger, "timeshift_warning", "a\tb\nhunter2hunter2");
        facts.add(&b.logger, "Bad-Key", "x");
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "timeshift_snapshot\t2026-12-10_03-04-23\ntimeshift_warning\ta b [REDACTED]\n"
        );
        let none = Facts::none();
        none.add(&b.logger, "key", "value");
        assert!(!none.active());
    }
}
