//! What a running job says, line by line, for the cockpit (V-354).
//!
//! The log gets the output of a tool only when the tool has ended. Here
//! every line is written as soon as it is complete, through the redactor of
//! the log, into one file per job (`/run/axiom/output/<job>`): the newest run
//! replaces the one before. The files are gone after a restart.
//!
//! Lines: `<time> <LEVEL> <text>`; marks: `#run <time> <pid> <run>`,
//! `#step <time> <name>`, `#phase <time> <name>`,
//! `#svc <time> stop|start`, `#now <time> <text>`, `#done <time> <code>` (of the step), `#end <time>
//! <code>` (of the job). Best effort: nothing here changes a run.

use crate::paths::Paths;
use crate::redact::Redactor;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// A file that grows beyond this begins anew.
const LIMIT: u64 = 2 * 1024 * 1024;
/// No line is longer.
const LINE: usize = 2000;

/// Commands that change something or take long, by their first two words
/// (an empty second word: every one).
const WATCHED: [(&str, &str); 17] = [
    ("nightly", ""),
    ("backup", "run"),
    ("backup", "check"),
    ("aio", "backup"),
    ("restore", ""),
    ("updates", "run"),
    ("updates", "pull"),
    ("apps", "update"),
    ("snapshot", "create"),
    ("reboot", "run"),
    ("reboot", "now"),
    ("poweroff", ""),
    ("boot", "recover"),
    ("health", "run"),
    ("storage", ""),
    ("script", ""),
    ("self-update", ""),
];

struct Out {
    file: Mutex<File>,
    /// A step of the night writes into the file of the night.
    step: bool,
    /// For [`took`].
    name: String,
    state: PathBuf,
    start: i64,
}

static OUT: OnceLock<Out> = OnceLock::new();
static REDACTOR: OnceLock<Redactor> = OnceLock::new();

/// Where the files lie.
#[must_use]
pub fn dir(paths: &Paths) -> PathBuf {
    paths.run_dir().join("output")
}

/// The name of the job a command line is: the one of the schedule, or its
/// first two words.
#[must_use]
pub fn name_of(words: &[&str], scheduled: Option<&str>) -> Option<String> {
    let (first, second) = (*words.first()?, words.get(1).copied().unwrap_or(""));
    if words.contains(&"--dry-run")
        || !WATCHED
            .iter()
            .any(|(a, b)| *a == first && (b.is_empty() || *b == second))
    {
        return None;
    }
    let name = if let Some(job) = scheduled {
        job.to_owned()
    } else {
        crate::tick::conf::SPECS
            .iter()
            .find(|spec| spec.command == words)
            .map_or_else(
                || match (first, second) {
                    ("script", own) => own.to_owned(),
                    (first, second)
                        if second.is_empty() || !second.bytes().all(|b| b.is_ascii_lowercase()) =>
                    {
                        first.to_owned()
                    }
                    (first, second) => format!("{first}-{second}"),
                },
                |spec| spec.name.to_owned(),
            )
    };
    crate::scripts::valid_name(&name).then_some(name)
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

fn open(folder: &Path, name: &str, anew: bool) -> std::io::Result<File> {
    fs::create_dir_all(folder)?;
    // The second lock reads here without rights; the folder above is closed.
    fs::set_permissions(folder, fs::Permissions::from_mode(0o755))?;
    let file = folder.join(name);
    if anew {
        // Never written over: whoever reads the old run keeps it.
        let _ = fs::remove_file(&file);
    }
    let open = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o644)
        .open(&file)?;
    open.set_permissions(fs::Permissions::from_mode(0o644))?;
    Ok(open)
}

/// Begins the file of this process, if its command line is a job.
pub fn begin(args: &[String], paths: &Paths) {
    if !rustix::process::geteuid().is_root() {
        return;
    }
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let env = |name: &str| std::env::var(name).ok();
    let step = env("AXIOM_NIGHTLY_RUN_ID").is_some();
    let name = if step {
        Some("nightly".to_owned())
    } else {
        name_of(&words, env("AXIOM_TICK_JOB").as_deref())
    };
    let Some(name) = name else { return };
    let Ok(mut file) = open(&dir(paths), &name, !step) else {
        return;
    };
    let mark = if step {
        let name = crate::nightly::STEPS
            .iter()
            .find(|s| words.starts_with(s.args))
            .map_or_else(|| words.join("-"), |s| s.name.to_owned());
        format!("#step {} {name}\n", now())
    } else {
        format!("#run {} {}\n", now(), std::process::id())
    };
    let _ = file.write_all(mark.as_bytes());
    let _ = OUT.set(Out {
        file: Mutex::new(file),
        step,
        name,
        state: paths.state_dir(),
        start: now(),
    });
}

/// Ends it with the exit code.
pub fn end(code: u8) {
    if let Some(out) = OUT.get()
        && let Ok(mut file) = out.file.lock()
    {
        let mark = if out.step { "done" } else { "end" };
        let _ = file.write_all(format!("#{mark} {} {code}\n", now()).as_bytes());
        if code == 0 && !out.step {
            remember(&out.state, &out.name, now() - out.start);
        }
    }
}

/// V-761: how long a job took when it last ran through, so that a look at a
/// running one can say how far it may be.
fn remember(state: &Path, name: &str, seconds: i64) {
    let _ = crate::fsutil::write_atomic(
        &state.join(format!("took-{name}")),
        format!("{seconds}\n").as_bytes(),
        0o600,
    );
}

/// What [`end`] noted of the last run that went through.
#[must_use]
pub fn took(paths: &Paths, name: &str) -> Option<i64> {
    std::fs::read_to_string(paths.state_dir().join(format!("took-{name}")))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// From now on tools may write: without the secrets nothing they say is
/// passed on.
pub fn redact_with(redactor: &Redactor) {
    if OUT.get().is_some() {
        let _ = REDACTOR.set(redactor.clone());
    }
}

/// Whether the output of tools is passed on.
#[must_use]
pub fn active() -> bool {
    OUT.get().is_some() && REDACTOR.get().is_some()
}

fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(LINE));
    let mut chars = text.trim_end().chars().take(LINE);
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // Colours and cursor movements of a terminal.
            if chars.next() == Some('[') {
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else if c == '\t' || !c.is_control() {
            out.push(c);
        }
    }
    out
}

/// Marks that the run entered a phase.
pub fn phase(now: i64, name: &str) {
    let Some(out) = OUT.get() else { return };
    if let Ok(mut file) = out.file.lock() {
        let _ = file.write_all(format!("#phase {now} {name}\n").as_bytes());
    }
}

/// Marks that a service went away (`stop`) or is back (`start`).
pub fn moved(now: i64, what: &str) {
    let Some(out) = OUT.get() else { return };
    if let Ok(mut file) = out.file.lock() {
        let _ = file.write_all(format!("#svc {now} {what}\n").as_bytes());
    }
}

/// V-747: how far a long call is. The live view shows it in one line that
/// the next one replaces.
pub fn progress(now: i64, text: &str) {
    let Some(out) = OUT.get() else { return };
    if let Ok(mut file) = out.file.lock() {
        let _ = file.write_all(format!("#now {now} {text}\n").as_bytes());
    }
}

/// Writes one text, already redacted.
pub fn say(level: &str, text: &str) {
    let Some(out) = OUT.get() else { return };
    let Ok(mut file) = out.file.lock() else {
        return;
    };
    if file.metadata().is_ok_and(|m| m.len() > LIMIT) {
        let _ = file.set_len(0);
        let _ = writeln!(file, "{} INFO … (the lines before are in the log)", now());
    }
    let mut lines = String::new();
    for line in text.lines().map(clean).filter(|l| !l.is_empty()) {
        let _ = writeln!(lines, "{} {level} {line}", now());
    }
    let _ = file.write_all(lines.as_bytes());
}

/// Collects the pieces a tool writes and passes on whole lines.
#[derive(Default)]
pub struct Pieces(Vec<u8>);

impl Pieces {
    /// Takes the next piece; a line also ends where a tool writes over it.
    pub fn push(&mut self, piece: &[u8]) {
        self.0.extend_from_slice(piece);
        let Some(end) = self.0.iter().rposition(|b| matches!(b, b'\n' | b'\r')) else {
            if self.0.len() > 4 * LINE {
                self.flush();
            }
            return;
        };
        let rest = self.0.split_off(end + 1);
        self.flush();
        self.0 = rest;
    }

    fn flush(&mut self) {
        let Some(redactor) = REDACTOR.get() else {
            return;
        };
        let text = String::from_utf8_lossy(&self.0).replace('\r', "\n");
        say("OUT", &redactor.apply(&text));
        self.0.clear();
    }
}

impl Drop for Pieces {
    fn drop(&mut self) {
        if !self.0.is_empty() {
            self.flush();
        }
    }
}

/// One step of a run: name, start, end, exit code.
pub type StepSeen = (String, i64, Option<i64>, Option<i64>);

/// What the marks of a file say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Run {
    pub start: i64,
    pub pid: u32,
    pub end: Option<i64>,
    pub code: Option<i64>,
    pub steps: Vec<StepSeen>,
    /// Each phase entered, with its moment.
    pub phases: Vec<(i64, String)>,
    /// Each time a service went away or came back.
    pub stops: Vec<(i64, String)>,
}

impl Run {
    /// Takes one line; anything but a mark is ignored.
    pub fn line(&mut self, line: &str) {
        let Some(mark) = line.strip_prefix('#') else {
            return;
        };
        let mut words = mark.split(' ');
        let (kind, time) = (
            words.next().unwrap_or(""),
            words.next().and_then(|t| t.parse::<i64>().ok()),
        );
        let (Some(time), Some(last)) = (time, words.next()) else {
            return;
        };
        match kind {
            "run" => {
                *self = Self {
                    start: time,
                    pid: last.parse().unwrap_or(0),
                    ..Self::default()
                };
            }
            "phase" => self.phases.push((time, last.to_owned())),
            "svc" => self.stops.push((time, last.to_owned())),
            "step" => self.steps.push((last.to_owned(), time, None, None)),
            "done" => {
                if let Some(step) = self.steps.last_mut() {
                    (step.2, step.3) = (Some(time), last.parse().ok());
                }
            }
            "end" => (self.end, self.code) = (Some(time), last.parse().ok()),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_has_the_name_of_its_job() {
        let of = |line: &str, job: Option<&str>| name_of(&line.split(' ').collect::<Vec<_>>(), job);
        assert_eq!(of("nightly", Some("nightly")).as_deref(), Some("nightly"));
        assert_eq!(of("nightly", None).as_deref(), Some("nightly"));
        assert_eq!(of("backup check", None).as_deref(), Some("borg-check"));
        assert_eq!(of("backup run", None).as_deref(), Some("backup-run"));
        assert_eq!(of("script vaults", None).as_deref(), Some("vaults"));
        assert_eq!(of("backup run --dry-run", None), None);
        // Reading commands and the cockpit itself are no jobs.
        assert_eq!(of("status", None), None);
        assert_eq!(of("web update", Some("web")), None);
        assert_eq!(of("monitor run", None), None);
    }

    #[test]
    fn the_marks_tell_the_steps() {
        let mut run = Run::default();
        for line in [
            "#run 100 42",
            "101 INFO starts",
            "#step 102 pull",
            "#done 110 0",
            "#step 111 backup",
            "112 OUT #end 5 5",
        ] {
            run.line(line);
        }
        assert_eq!((run.start, run.pid, run.end), (100, 42, None));
        assert_eq!(
            run.steps,
            [
                ("pull".to_owned(), 102, Some(110), Some(0)),
                ("backup".to_owned(), 111, None, None)
            ]
        );
        run.line("#end 200 1");
        assert_eq!((run.end, run.code), (Some(200), Some(1)));
    }

    #[test]
    fn terminal_codes_and_endless_lines_do_not_get_through() {
        assert_eq!(clean("\u{1b}[32mgood\u{1b}[0m\u{7}\t1  "), "good\t1");
        assert_eq!(clean(&"x".repeat(9000)).len(), LINE);
    }

    #[test]
    fn a_new_run_begins_a_new_file_that_the_second_lock_can_read() {
        let folder = tempfile::tempdir().unwrap();
        let mut first = open(folder.path(), "job", true).unwrap();
        first.write_all(b"old\n").unwrap();
        let mut second = open(folder.path(), "job", false).unwrap();
        second.write_all(b"more\n").unwrap();
        let file = folder.path().join("job");
        assert_eq!(fs::read_to_string(&file).unwrap(), "old\nmore\n");
        open(folder.path(), "job", true).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "");
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o644);
    }
}
