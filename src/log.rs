//! Logging in the documented line format, with secret redaction.
//!
//! File line: `<ISO time with zone> <LEVEL, 5 wide> [<run id>] <text>`;
//! multi-line text becomes several lines. Rotation is not part of the
//! foundation (it belongs to the core functions, phase C).

use crate::redact::Redactor;
use jiff::ZonedDateTime;
use std::fmt;
use std::io::Write;
use std::sync::Mutex;

/// Log levels (`OUT` is the output of an external tool).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
    Out,
}

impl Level {
    fn label(self) -> &'static str {
        match self {
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
            Self::Out => "OUT",
        }
    }
}

/// Identifier of one run: `YYYYMMDDTHHMMSS-<PID>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunId(String);

impl RunId {
    /// Builds the id from the start time and the process id.
    #[must_use]
    pub fn new(now: &ZonedDateTime, pid: u32) -> Self {
        Self(format!("{}-{pid}", now.strftime("%Y%m%dT%H%M%S")))
    }

    /// Wraps an existing id (e.g. read back from a marker).
    #[must_use]
    pub fn from_string(id: String) -> Self {
        Self(id)
    }

    /// The id as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RunId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How verbose the logger is on stderr.
#[derive(Clone, Copy, Debug, Default)]
pub struct Verbosity {
    /// `--debug`: DEBUG lines and tool output on stderr.
    pub debug: bool,
    /// INFO on stderr (test mode or stderr is a terminal).
    pub info_on_stderr: bool,
}

type Sink = Box<dyn Write + Send>;
type Clock = Box<dyn Fn() -> ZonedDateTime + Send + Sync>;

/// Writes log lines to a file sink and, per the rules, to stderr.
pub struct Logger {
    run_id: RunId,
    redactor: Redactor,
    verbosity: Verbosity,
    file: Mutex<Option<Sink>>,
    stderr: Mutex<Sink>,
    clock: Clock,
}

impl Logger {
    /// Creates a logger. `file` is `None` if the log directory is not
    /// writable; messages then only go to stderr.
    #[must_use]
    pub fn new(
        run_id: RunId,
        redactor: Redactor,
        verbosity: Verbosity,
        file: Option<Sink>,
        stderr: Sink,
        clock: Clock,
    ) -> Self {
        Self {
            run_id,
            redactor,
            verbosity,
            file: Mutex::new(file),
            stderr: Mutex::new(stderr),
            clock,
        }
    }

    /// The id of the current run.
    #[must_use]
    pub fn run_id(&self) -> &RunId {
        &self.run_id
    }

    /// The redactor used for every message.
    #[must_use]
    pub fn redactor(&self) -> &Redactor {
        &self.redactor
    }

    /// Logs `text` at `level`. Never fails; I/O errors are ignored because
    /// logging must not change the outcome of a run.
    pub fn log(&self, level: Level, text: &str) {
        if level == Level::Debug && !self.verbosity.debug {
            return;
        }
        let text = self.redactor.apply(text);
        let stamp = (self.clock)().strftime("%Y-%m-%dT%H:%M:%S%:z").to_string();
        if let Ok(mut guard) = self.file.lock()
            && let Some(file) = guard.as_mut()
        {
            for line in text.lines() {
                let _ = writeln!(
                    file,
                    "{stamp} {:<5} [{}] {line}",
                    level.label(),
                    self.run_id
                );
            }
            let _ = file.flush();
        }
        self.to_stderr(level, &text);
    }

    fn to_stderr(&self, level: Level, text: &str) {
        let show = match level {
            Level::Warn | Level::Error => true,
            Level::Info => self.verbosity.info_on_stderr || self.verbosity.debug,
            Level::Debug | Level::Out => self.verbosity.debug,
        };
        if !show {
            return;
        }
        let Ok(mut err) = self.stderr.lock() else {
            return;
        };
        for line in text.lines() {
            let _ = match level {
                Level::Out => writeln!(err, "  | {line}"),
                other => writeln!(err, "axiom: {}: {line}", other.label()),
            };
        }
    }

    /// Logs at DEBUG.
    pub fn debug(&self, text: &str) {
        self.log(Level::Debug, text);
    }

    /// Logs at INFO.
    pub fn info(&self, text: &str) {
        self.log(Level::Info, text);
    }

    /// Logs at WARN.
    pub fn warn(&self, text: &str) {
        self.log(Level::Warn, text);
    }

    /// Logs at ERROR.
    pub fn error(&self, text: &str) {
        self.log(Level::Error, text);
    }
}

/// A shared in-memory sink for tests.
#[cfg(test)]
pub(crate) mod memory {
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    /// A clonable buffer that implements `Write`.
    #[derive(Clone, Default)]
    pub struct Buffer(Arc<Mutex<Vec<u8>>>);

    impl Buffer {
        /// The collected output as text.
        ///
        /// # Panics
        /// If another thread panicked while writing.
        #[must_use]
        pub fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
        }
    }

    impl Write for Buffer {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::memory::Buffer;
    use super::*;

    fn fixed_clock() -> Clock {
        Box::new(|| {
            "2026-12-10T03:04:05+01:00[Europe/Berlin]"
                .parse::<ZonedDateTime>()
                .unwrap()
        })
    }

    fn logger(verbosity: Verbosity) -> (Logger, Buffer, Buffer) {
        let file = Buffer::default();
        let err = Buffer::default();
        let redactor = Redactor::new();
        redactor.register("topsecret-value");
        let logger = Logger::new(
            RunId::from_string("20261210T030405-42".to_owned()),
            redactor,
            verbosity,
            Some(Box::new(file.clone())),
            Box::new(err.clone()),
            fixed_clock(),
        );
        (logger, file, err)
    }

    #[test]
    fn run_id_has_the_documented_shape() {
        let now = "2026-12-10T03:04:05+01:00[Europe/Berlin]"
            .parse::<ZonedDateTime>()
            .unwrap();
        assert_eq!(RunId::new(&now, 42).as_str(), "20261210T030405-42");
    }

    #[test]
    fn file_lines_follow_the_documented_format() {
        let (logger, file, _) = logger(Verbosity::default());
        logger.info("hello");
        assert_eq!(
            file.text(),
            "2026-12-10T03:04:05+01:00 INFO  [20261210T030405-42] hello\n"
        );
    }

    #[test]
    fn multi_line_text_becomes_several_lines() {
        let (logger, file, _) = logger(Verbosity::default());
        logger.warn("one\ntwo");
        let text = file.text();
        assert_eq!(text.lines().count(), 2);
        assert!(text.contains("WARN  [20261210T030405-42] one"));
        assert!(text.contains("WARN  [20261210T030405-42] two"));
    }

    #[test]
    fn secrets_are_redacted_before_writing() {
        let (logger, file, err) = logger(Verbosity::default());
        logger.error("password is topsecret-value");
        assert!(!file.text().contains("topsecret-value"));
        assert!(file.text().contains("[REDACTED]"));
        assert_eq!(err.text(), "axiom: ERROR: password is [REDACTED]\n");
    }

    #[test]
    fn stderr_rules_by_level() {
        let (logger, file, err) = logger(Verbosity::default());
        logger.debug("d");
        logger.info("i");
        logger.log(Level::Out, "o");
        logger.warn("w");
        assert_eq!(err.text(), "axiom: WARN: w\n");
        assert!(
            !file.text().contains("DEBUG"),
            "debug is dropped without --debug"
        );
        assert!(file.text().contains("INFO"));
        assert!(file.text().contains("OUT"));
    }

    #[test]
    fn debug_mode_shows_everything_and_formats_tool_output() {
        let (logger, _, err) = logger(Verbosity {
            debug: true,
            info_on_stderr: false,
        });
        logger.debug("d");
        logger.info("i");
        logger.log(Level::Out, "tool line");
        assert_eq!(
            err.text(),
            "axiom: DEBUG: d\naxiom: INFO: i\n  | tool line\n"
        );
    }

    #[test]
    fn info_on_stderr_without_debug() {
        let (logger, _, err) = logger(Verbosity {
            debug: false,
            info_on_stderr: true,
        });
        logger.info("i");
        logger.log(Level::Out, "o");
        assert_eq!(err.text(), "axiom: INFO: i\n");
    }
}
