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
        if self.incident(kind, summary, details).is_none() {
            self.logger.warn(&format!(
                "Could not record the incident file for: {summary}"
            ));
        }
    }

    /// `incident-<Zeit>-<Art>.txt` in the state directory: never overwrites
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

    #[must_use = "the file may be named in a message"]
    /// Writes the collected `evidence` as `evidence/<kind>-<Zeit>-<Zufall>.txt`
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
    fn an_incident_is_a_private_file_and_an_archive_event() {
        let b = Bench::new();
        recorder(&b).note_incident("timeshift-snapshot", "it broke", Some("line 1\nline 2"));
        let path = b
            .paths
            .state_dir()
            .join("incident-20261210T020401-timeshift-snapshot.txt");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "kind=timeshift-snapshot\ndate=2026-12-10T02:04:01Z\nrun_id=r1\nsummary=it broke\ndetails:\nline 1\nline 2\n"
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
        assert!(!first.contains("details:"));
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
