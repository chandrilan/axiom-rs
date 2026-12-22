//! Helpers shared by the unit tests of the check modules.

use crate::exec::{Output, RoutedRunner};
use crate::history::History;
use crate::log::memory::Buffer;
use crate::log::{Logger, RunId, Verbosity};
use crate::notify::{Channel, RecordingNotify};
use crate::paths::Paths;
use crate::redact::Redactor;
use std::path::PathBuf;

/// A temporary installation root with everything a check needs.
/// A message without the lines that name the evidence and incident files
/// (`Recorder::raise`): what the tests compare. The paths differ per run.
#[must_use]
pub fn headline(text: &str) -> &str {
    text.split("\nEvidence: ").next().unwrap_or(text)
}

pub struct Bench {
    pub dir: tempfile::TempDir,
    pub paths: Paths,
    pub runner: std::sync::Arc<RoutedRunner>,
    pub notify: RecordingNotify,
    pub logger: Logger,
    #[allow(dead_code)]
    pub log: Buffer,
    pub history: History,
    /// `AIO_ENABLED` of the environments built on this bench.
    pub aio: std::sync::atomic::AtomicBool,
}

impl Bench {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(dir.path());
        let log = Buffer::default();
        let logger = Logger::new(
            RunId::from_string("r1".to_owned()),
            Redactor::new(),
            Verbosity::default(),
            None,
            Box::new(log.clone()),
            Box::new(|| "2026-12-10T03:00:00+01:00[Europe/Berlin]".parse().unwrap()),
        );
        let history = History::open(&paths.history_db()).unwrap();
        Self {
            dir,
            paths,
            runner: std::sync::Arc::new(RoutedRunner::new()),
            notify: RecordingNotify::new(Channel::Matrix),
            logger,
            log,
            history,
            aio: std::sync::atomic::AtomicBool::new(true),
        }
    }

    /// `AIO_ENABLED = false` (V-298).
    pub fn without_aio(&self) {
        self.aio.store(false, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn aio(&self) -> bool {
        self.aio.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Writes `content` to `relative` below the root (parents are created).
    pub fn write(&self, relative: &str, content: &str) -> PathBuf {
        let path = self.dir.path().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        path
    }

    pub fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(relative)).unwrap_or_default()
    }

    /// Answers `command_line` with exit status 0 and `stdout`.
    pub fn route(&self, command_line: &str, stdout: &str) {
        self.runner
            .route(command_line, Output::exited(0, stdout, ""));
    }

    pub fn route_exit(&self, command_line: &str, code: i32, stdout: &str) {
        self.runner
            .route(command_line, Output::exited(code, stdout, ""));
    }
}

/// A recorded output from `tests/fixtures/srv/<name>.txt`, without the
/// leading `$ command` line and the trailing `[exit N]` line.
pub fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/srv/{name}.txt",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut lines: Vec<&str> = text.lines().collect();
    if lines.first().is_some_and(|l| l.starts_with("$ ")) {
        lines.remove(0);
    }
    if lines.last().is_some_and(|l| l.starts_with("[exit ")) {
        lines.pop();
    }
    let mut body = lines.join("\n");
    body.push('\n');
    body
}

/// A recorded machine-readable output, verbatim, from
/// `tests/fixtures/<area>/json/<file>` (`area` is `srv` or `pi`).
pub fn json_fixture(area: &str, file: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/{area}/json/{file}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// The part of a fixture that follows the line `== <title>` up to the next
/// `== ` line.
pub fn section(text: &str, title: &str) -> String {
    let marker = format!("== {title}");
    let mut out = String::new();
    let mut inside = false;
    for line in text.lines() {
        if line.starts_with("== ") {
            inside = line == marker;
            continue;
        }
        if inside {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// A logger that also writes info lines to the captured stderr.
pub fn chatty_logger() -> (Logger, Buffer) {
    let log = Buffer::default();
    let logger = Logger::new(
        RunId::from_string("r1".to_owned()),
        Redactor::new(),
        Verbosity {
            debug: false,
            info_on_stderr: true,
        },
        None,
        Box::new(log.clone()),
        Box::new(|| "2026-12-10T03:00:00+01:00[Europe/Berlin]".parse().unwrap()),
    );
    (logger, log)
}

/// `docker ps --format json` lines from "name state" text lines.
#[must_use]
pub fn ps_json(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let (name, state) = line.split_once(' ').unwrap_or((line, ""));
        out.push_str(
            &serde_json::json!({"Names": name, "State": state, "Image": "x/y:latest", "Status": state})
                .to_string(),
        );
        out.push('\n');
    }
    out
}
