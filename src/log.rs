//! Logging in the documented line format, with secret redaction.
//!
//! File line: `<ISO time with zone> <LEVEL, 5 wide> [<run id>] <text>`;
//! multi-line text becomes several lines. Rotation: see [`crate::logrotate`].

use crate::redact::Redactor;
use crate::ui::{self, Style};
use jiff::ZonedDateTime;
use std::fmt::{self, Write as _};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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

/// One running step shown in the live region of an interactive terminal.
struct Live {
    id: u64,
    title: String,
    since: Instant,
    /// 0 for a step, 1 and more for what runs inside it.
    depth: usize,
    /// Shown only after it ran this long, so quick calls never flash by.
    delay: Duration,
}

/// The live region: the running steps, one line each, parent above child.
#[derive(Default)]
struct LiveState {
    stack: Vec<Live>,
    /// Lines of the region on the screen right now.
    drawn: usize,
    frame: usize,
    next_id: u64,
}

/// Deepest nesting shown (a step, a tool inside it, one more).
const MAX_LIVE_DEPTH: usize = 3;
/// A tool shows its line only after this long.
const TOOL_DELAY: Duration = Duration::from_millis(400);

/// How often the live line is redrawn.
const LIVE_TICK: Duration = Duration::from_millis(120);

/// The last error this process logged, redacted (V-312).
static LAST_ERROR: Mutex<String> = Mutex::new(String::new());

/// Remembers `text` as the last error; the record of the job quotes it.
pub fn note_error(text: &str) {
    if let Ok(mut last) = LAST_ERROR.lock() {
        text.clone_into(&mut last);
    }
}

/// The last error this process logged; `None` if there was none.
#[must_use]
pub fn last_error() -> Option<String> {
    let last = LAST_ERROR.lock().ok()?.clone();
    (!last.is_empty()).then_some(last)
}

/// Writes log lines to a file sink and, per the rules, to stderr.
pub struct Logger {
    run_id: RunId,
    redactor: Redactor,
    verbosity: Verbosity,
    file: Mutex<Option<Sink>>,
    stderr: Arc<Mutex<Sink>>,
    clock: Clock,
    /// How stderr looks (V-079); plain unless the caller says otherwise.
    style: Style,
    started: Instant,
    /// The steps whose live lines are shown. Lock order: `stderr`, then
    /// `live`.
    live: Arc<Mutex<LiveState>>,
    /// How long the run already lasted when this process started (a nightly
    /// step continues the clock of the night).
    offset: Duration,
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
            stderr: Arc::new(Mutex::new(stderr)),
            clock,
            style: Style::PLAIN,
            started: Instant::now(),
            live: Arc::new(Mutex::new(LiveState::default())),
            offset: inherited_offset(),
        }
    }

    /// How long the whole run lasts so far (the run clock in the margin).
    fn run_elapsed(&self) -> Duration {
        self.started.elapsed() + self.offset
    }

    /// The start of the run as Unix milliseconds, for a child process that
    /// shows the same run clock (`AXIOM_UI_EPOCH`).
    #[must_use]
    pub fn ui_epoch_ms(&self) -> u128 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        now.saturating_sub(self.run_elapsed()).as_millis()
    }

    /// Sets how stderr looks. Only the stream changes: the log file always
    /// keeps the documented line format.
    #[must_use]
    pub fn with_style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// The style of stderr.
    #[must_use]
    pub fn style(&self) -> Style {
        self.style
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
        if level == Level::Error {
            note_error(&text);
        }
        self.write_file(level, &text);
        self.to_stderr(level, &text);
    }

    /// The file part of `log`; `text` is already redacted.
    fn write_file(&self, level: Level, text: &str) {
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
        // What a tool says is passed on while it runs.
        if level != Level::Out {
            crate::output::say(level.label(), text);
        }
    }

    fn shown_on_stderr(&self, level: Level) -> bool {
        match level {
            Level::Warn | Level::Error => true,
            Level::Info => self.verbosity.info_on_stderr || self.verbosity.debug,
            Level::Debug | Level::Out => self.verbosity.debug,
        }
    }

    fn to_stderr(&self, level: Level, text: &str) {
        if !self.shown_on_stderr(level) {
            return;
        }
        let Ok(mut err) = self.stderr.lock() else {
            return;
        };
        let Ok(mut state) = self.live.lock() else {
            return;
        };
        // The live region is erased, the message written above it, the
        // region drawn again below.
        let active = self.style.pretty && state.drawn > 0;
        if active {
            let _ = write!(err, "{}", erase(&mut state));
        }
        for line in text.lines() {
            let _ = writeln!(err, "{}", self.render(level, line));
        }
        if self.style.pretty {
            let _ = write!(
                err,
                "{}",
                repaint(self.style, &mut state, self.run_elapsed())
            );
        }
    }

    /// One line as stderr shows it.
    fn render(&self, level: Level, line: &str) -> String {
        let style = self.style;
        if !style.pretty {
            return match level {
                Level::Out => format!("  | {line}"),
                other => format!("axiom: {}: {line}", other.label()),
            };
        }
        let clock = style.dim(&ui::clock(self.run_elapsed()));
        match level {
            Level::Info => format!("{clock} {} {line}", style.info_mark()),
            Level::Warn => format!("{clock} {} {}", style.warn_mark(), style.yellow(line)),
            Level::Error => format!("{clock} {} {}", style.fail_mark(), style.red(line)),
            Level::Debug => format!("{clock} {} {}", style.debug_mark(), style.dim(line)),
            Level::Out => format!("{clock}   {}", style.dim(&format!("│ {line}"))),
        }
    }

    /// Starts a step: on an interactive terminal a live line with a spinner
    /// and the elapsed time, everywhere a result line with the duration when
    /// it ends. Nothing is written when it starts, so a step adds no lines
    /// to a plain run and the log file only gets the result.
    pub fn step(&self, title: &str) -> Step<'_> {
        self.step_with(title, true, true, Duration::ZERO)
    }

    /// Like [`Logger::step`], for a step the caller already logs itself: it
    /// only shows the live line and the result on an interactive terminal
    /// and writes nothing in a plain run or to the log file.
    pub fn live(&self, title: &str) -> Step<'_> {
        self.step_with(title, false, true, Duration::ZERO)
    }

    /// A live line for an external tool (see `exec::run_logged`): shown under
    /// the step it belongs to once it runs a little while. A call that
    /// `changes` something always leaves its result line (V-216); a reading
    /// call only if it took two seconds or more or failed.
    pub fn tool(&self, title: &str, changes: bool) -> Step<'_> {
        if changes {
            // V-216: a call that changes something always leaves its result
            // line, on the terminal and in the log file.
            return self.step_with(title, true, true, TOOL_DELAY);
        }
        let mut step = self.step_with(title, false, true, TOOL_DELAY);
        step.quiet_under = Duration::from_secs(2);
        step
    }

    /// A section of a run whose work is done by another process (a nightly
    /// step): a rule with the title when it starts and a result line when it
    /// ends. It draws no live line of its own, because the process that does
    /// the work does.
    pub fn section(&self, title: &str) -> Step<'_> {
        let title = self.redactor.apply(title);
        if self.style.pretty
            && self.shown_on_stderr(Level::Info)
            && let Ok(mut err) = self.stderr.lock()
            && let Ok(mut state) = self.live.lock()
        {
            let style = self.style;
            let mut out = erase(&mut state);
            let clock = style.dim(&ui::clock(self.run_elapsed()));
            let _ = writeln!(out, "\n{clock} {}", ui::rule(style, &title));
            out.push_str(&repaint(style, &mut state, self.run_elapsed()));
            let _ = write!(err, "{out}");
            let _ = err.flush();
        }
        self.step_with(&title, false, false, Duration::ZERO)
    }

    fn step_with(&self, title: &str, record: bool, live_line: bool, delay: Duration) -> Step<'_> {
        let title = self.redactor.apply(title);
        let since = Instant::now();
        let mut ticker = None;
        let mut id = None;
        let mut depth = 0;
        let stop = Arc::new(AtomicBool::new(false));
        if self.style.pretty
            && live_line
            && self.shown_on_stderr(Level::Info)
            && let Ok(mut err) = self.stderr.lock()
            && let Ok(mut state) = self.live.lock()
            && state.stack.len() < MAX_LIVE_DEPTH
        {
            depth = state.stack.len();
            let first = state.stack.is_empty();
            state.next_id += 1;
            let new_id = state.next_id;
            state.stack.push(Live {
                id: new_id,
                title: title.clone(),
                since,
                depth,
                delay,
            });
            id = Some(new_id);
            let out = erase(&mut state) + &repaint(self.style, &mut state, self.run_elapsed());
            let _ = write!(err, "{out}");
            let _ = err.flush();
            drop(state);
            drop(err);
            if first {
                let (err, live, stop, style) = (
                    Arc::clone(&self.stderr),
                    Arc::clone(&self.live),
                    Arc::clone(&stop),
                    self.style,
                );
                let (started, offset) = (self.started, self.offset);
                ticker = Some(std::thread::spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        std::thread::park_timeout(LIVE_TICK);
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        let Ok(mut err) = err.lock() else { return };
                        let Ok(mut state) = live.lock() else { return };
                        if state.stack.is_empty() {
                            continue;
                        }
                        state.frame += 1;
                        let out = repaint(style, &mut state, started.elapsed() + offset);
                        let _ = write!(err, "{out}");
                        let _ = err.flush();
                    }
                }));
            }
        }
        Step {
            logger: self,
            title,
            since,
            stop,
            ticker,
            id,
            depth,
            finished: false,
            record,
            quiet_under: Duration::ZERO,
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

/// How long the run lasted before this process started, from the clock the
/// parent process passed on (`AXIOM_UI_EPOCH`, Unix milliseconds).
fn inherited_offset() -> Duration {
    if cfg!(test) {
        return Duration::ZERO;
    }
    std::env::var("AXIOM_UI_EPOCH")
        .ok()
        .and_then(|text| text.parse::<u64>().ok())
        .and_then(|ms| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?;
            now.checked_sub(Duration::from_millis(ms))
        })
        .filter(|offset| *offset < Duration::from_hours(24))
        .unwrap_or_default()
}

/// The entries that are old enough to be shown.
fn visible(state: &LiveState) -> impl Iterator<Item = &Live> {
    state
        .stack
        .iter()
        .filter(|live| live.since.elapsed() >= live.delay)
}

/// Moves to the first line of the live region and clears it and everything
/// below. Returns the escape codes; the region is empty afterwards.
fn erase(state: &mut LiveState) -> String {
    let lines = std::mem::take(&mut state.drawn);
    match lines {
        0 => String::new(),
        1 => "\r\x1b[J".to_owned(),
        n => format!("\r\x1b[{}A\x1b[J", n - 1),
    }
}

/// Draws the live region in place (over what it showed before, or fresh
/// after [`erase`]): one line per running step, the step above what runs
/// inside it.
fn repaint(style: Style, state: &mut LiveState, run: Duration) -> String {
    let width = ui::columns();
    let mut out = String::new();
    if state.drawn > 1 {
        let _ = write!(out, "\r\x1b[{}A", state.drawn - 1);
    }
    let frame = state.frame;
    let lines: Vec<String> = visible(state)
        .map(|live| live_line(style, live, frame, run, width))
        .collect();
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(ui::CLEAR_LINE);
        out.push_str(line);
    }
    state.drawn = lines.len();
    out
}

/// One line of the region: run clock, spinner, title, elapsed time.
fn live_line(style: Style, live: &Live, frame: usize, run: Duration, width: usize) -> String {
    let spinner = ui::SPINNER[frame % ui::SPINNER.len()];
    let clock = ui::clock(run);
    let took = ui::elapsed(live.since.elapsed());
    let indent = "  ".repeat(live.depth);
    let fixed = clock.chars().count() + 1 + indent.len() + 2 + 2 + took.chars().count() + 1;
    // Exactly one line: a line break would make every tick add lines.
    let title = live.title.replace(char::is_control, " ");
    let title = ui::fit(&title, width.saturating_sub(fixed));
    let title = if live.depth == 0 {
        style.bold(&title)
    } else {
        style.dim(&title)
    };
    format!(
        "{} {indent}{} {title}  {}",
        style.dim(&clock),
        style.info_mark_with(spinner),
        style.dim(&took)
    )
}

/// A running step (see [`Logger::step`]). Ending it is explicit; a step
/// that is dropped without an ending counts as failed (an error return or
/// a panic left it).
pub struct Step<'a> {
    logger: &'a Logger,
    title: String,
    since: Instant,
    stop: Arc<AtomicBool>,
    ticker: Option<std::thread::JoinHandle<()>>,
    /// The entry in the live region, if it has one.
    id: Option<u64>,
    /// How deep it is nested (0 for a step, 1 for a tool inside it).
    depth: usize,
    finished: bool,
    /// False for [`Logger::live`]: no log lines of its own.
    record: bool,
    /// A successful step shorter than this leaves no result line.
    quiet_under: Duration,
}

impl Step<'_> {
    /// Another title for its live line, where there is one (V-747).
    pub fn retitle(&self, title: &str) {
        if let Some(id) = self.id
            && let Ok(mut state) = self.logger.live.lock()
            && let Some(live) = state.stack.iter_mut().find(|l| l.id == id)
        {
            live.title = self.logger.redactor.apply(title);
        }
    }

    /// The step ended well.
    pub fn done(mut self) {
        self.end(true, "");
    }

    /// The step ended badly; `reason` is short and optional.
    pub fn failed(mut self, reason: &str) {
        self.end(false, reason);
    }

    fn end(&mut self, ok: bool, reason: &str) {
        if self.finished {
            return;
        }
        self.finished = true;
        self.stop.store(true, Ordering::Relaxed);
        if let Some(ticker) = self.ticker.take() {
            ticker.thread().unpark();
            let _ = ticker.join();
        }
        let logger = self.logger;
        let took = ui::elapsed(self.since.elapsed());
        let (level, text) = if ok {
            (Level::Info, format!("{}: done in {took}", self.title))
        } else if reason.is_empty() {
            (Level::Warn, format!("{}: failed after {took}", self.title))
        } else {
            (
                Level::Warn,
                format!("{}: failed after {took}: {reason}", self.title),
            )
        };
        let text = logger.redactor.apply(&text);
        if self.record {
            logger.write_file(level, &text);
        }
        if logger.style.pretty {
            // The result line replaces the live line; what still runs stays.
            if let Ok(mut err) = logger.stderr.lock()
                && let Ok(mut state) = logger.live.lock()
            {
                let style = logger.style;
                let mut out = erase(&mut state);
                if let Some(id) = self.id {
                    state.stack.retain(|live| live.id != id);
                }
                if !(ok && self.since.elapsed() < self.quiet_under) {
                    let clock = style.dim(&ui::clock(logger.run_elapsed()));
                    let indent = "  ".repeat(self.depth);
                    let line = if ok {
                        format!(
                            "{clock} {indent}{} {}  {}",
                            style.ok_mark(),
                            self.title,
                            style.dim(&took)
                        )
                    } else {
                        let tail = if reason.is_empty() {
                            took.clone()
                        } else {
                            format!("{took} · {reason}")
                        };
                        format!(
                            "{clock} {indent}{} {}  {}",
                            style.fail_mark(),
                            style.red(&format!("{} failed", self.title)),
                            style.dim(&tail)
                        )
                    };
                    out.push_str(&line);
                    out.push('\n');
                }
                out.push_str(&repaint(style, &mut state, logger.run_elapsed()));
                let _ = write!(err, "{out}");
                let _ = err.flush();
            }
        } else if self.record {
            logger.to_stderr(level, &text);
        }
    }
}

impl Drop for Step<'_> {
    fn drop(&mut self) {
        self.end(false, "interrupted");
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

    fn styled(style: Style, info: bool) -> (Logger, Buffer, Buffer) {
        let file = Buffer::default();
        let err = Buffer::default();
        let logger = Logger::new(
            RunId::from_string("20261210T030405-42".to_owned()),
            Redactor::new(),
            Verbosity {
                debug: false,
                info_on_stderr: info,
            },
            Some(Box::new(file.clone())),
            Box::new(err.clone()),
            fixed_clock(),
        )
        .with_style(style);
        (logger, file, err)
    }

    const PRETTY: Style = Style {
        pretty: true,
        color: true,
    };

    #[test]
    fn a_terminal_gets_marks_and_colour_but_the_file_keeps_its_format() {
        let (logger, file, err) = styled(PRETTY, true);
        logger.info("hello");
        logger.warn("careful");
        logger.error("broken");
        let shown = err.text();
        assert!(shown.contains("\x1b[36m•\x1b[0m hello"), "{shown:?}");
        assert!(shown.contains("▲") && shown.contains("✖"), "{shown:?}");
        assert!(!shown.contains("axiom: INFO"), "{shown:?}");
        assert!(file.text().contains("INFO  [20261210T030405-42] hello\n"));
        assert!(file.text().contains("WARN  [20261210T030405-42] careful\n"));
        assert!(!file.text().contains('\x1b'));
    }

    #[test]
    fn no_color_keeps_the_layout_without_escape_codes() {
        let style = Style::detect(true, true, Some("xterm"));
        let (logger, _, err) = styled(style, true);
        logger.info("hello");
        logger.warn("careful");
        assert!(!err.text().contains('\x1b'), "{:?}", err.text());
        assert!(err.text().contains("• hello") && err.text().contains("▲ careful"));
    }

    #[test]
    fn a_plain_run_has_neither_marks_nor_live_lines() {
        let (logger, file, err) = styled(Style::PLAIN, true);
        logger.info("hello");
        let step = logger.step("Backup");
        step.done();
        let live = logger.live("Quiet one");
        live.failed("nothing to see");
        assert_eq!(
            err.text(),
            "axiom: INFO: hello\naxiom: INFO: Backup: done in 0.0s\n"
        );
        assert!(!err.text().contains('\x1b') && !err.text().contains('\r'));
        assert!(
            file.text()
                .contains("INFO  [20261210T030405-42] Backup: done in")
        );
        assert!(!file.text().contains("Quiet one"));
    }

    #[test]
    fn a_failed_step_is_a_warning_with_its_reason_and_a_dropped_one_counts_as_failed() {
        let (logger, file, err) = styled(Style::PLAIN, false);
        logger.step("Pull").failed("no route");
        drop(logger.step("Prune"));
        let text = err.text();
        assert!(
            text.contains("axiom: WARN: Pull: failed after 0.0s: no route"),
            "{text}"
        );
        assert!(
            text.contains("Prune: failed after 0.0s: interrupted"),
            "{text}"
        );
        assert!(
            file.text()
                .contains("WARN  [20261210T030405-42] Pull: failed")
        );
    }

    #[test]
    fn a_step_on_a_terminal_shows_a_live_line_and_replaces_it_by_the_result() {
        let (logger, file, err) = styled(PRETTY, true);
        let step = logger.step("Backup");
        std::thread::sleep(std::time::Duration::from_millis(300));
        logger.warn("a message in the middle");
        step.done();
        let text = err.text();
        assert!(text.contains("Backup"), "{text:?}");
        assert!(text.contains(ui::CLEAR_LINE), "{text:?}");
        assert!(text.contains("a message in the middle"), "{text:?}");
        let last = text.lines().last().unwrap();
        assert!(last.contains("✔") && last.contains("Backup"), "{last:?}");
        assert!(file.text().contains("Backup: done in"));
        assert!(!file.text().contains('\x1b') && !file.text().contains('\r'));
    }

    #[test]
    fn a_title_with_line_breaks_stays_one_live_line() {
        let live = Live {
            id: 1,
            title: "sh -c 'set -e\n\tmount x\r\nborg create'".to_owned(),
            since: Instant::now(),
            depth: 0,
            delay: Duration::ZERO,
        };
        for width in [40, 200] {
            let drawn = live_line(PRETTY, &live, 0, Duration::ZERO, width);
            assert!(!drawn.contains(['\n', '\r', '\t']), "{drawn:?}");
        }
    }

    #[test]
    fn a_quick_tool_leaves_no_trace_on_a_terminal() {
        let (logger, file, err) = styled(PRETTY, true);
        logger.tool("docker ps", false).done();
        assert!(!err.text().contains("✔"), "{:?}", err.text());
        assert_eq!(file.text(), "");
    }

    #[test]
    fn a_quick_tool_that_changes_something_always_leaves_its_line() {
        let (logger, file, err) = styled(PRETTY, true);
        logger.tool("docker compose down vaultwarden", true).done();
        let text = err.text();
        assert!(
            text.contains("✔") && text.contains("docker compose down vaultwarden"),
            "{text:?}"
        );
        assert!(
            file.text()
                .contains("docker compose down vaultwarden: done in"),
            "{:?}",
            file.text()
        );
    }

    #[test]
    fn a_tool_runs_under_its_step_and_ending_it_keeps_the_step_visible() {
        let (logger, _, err) = styled(PRETTY, true);
        let step = logger.live("Pulling images");
        let tool = logger.tool("docker compose pull", false);
        std::thread::sleep(std::time::Duration::from_millis(700));
        tool.done();
        std::thread::sleep(std::time::Duration::from_millis(300));
        step.done();
        let text = err.text();
        // Both lines were on the screen together (the cursor went up one line).
        assert!(text.contains("docker compose pull"), "{text:?}");
        assert!(text.contains("\x1b[1A"), "{text:?}");
        // After the tool ended the step drew its own line again.
        let after = text.rsplit("docker compose pull").next().unwrap();
        assert!(after.contains("Pulling images"), "{after:?}");
        let last = text.lines().last().unwrap();
        assert!(
            last.contains("✔") && last.contains("Pulling images"),
            "{last:?}"
        );
    }

    #[test]
    fn a_quick_tool_under_a_step_never_shows() {
        let (logger, _, err) = styled(PRETTY, true);
        let step = logger.live("Backup");
        logger.tool("docker ps", false).done();
        step.done();
        assert!(!err.text().contains("docker ps"), "{:?}", err.text());
    }

    #[test]
    fn a_section_shows_a_rule_and_a_result_line_but_no_live_line() {
        let (logger, file, err) = styled(PRETTY, true);
        let section = logger.section("Step 3/7: backup");
        std::thread::sleep(std::time::Duration::from_millis(300));
        section.done();
        let text = err.text();
        assert!(
            text.contains("━━") && text.contains("Step 3/7: backup"),
            "{text:?}"
        );
        assert!(!text.contains("⠋"), "{text:?}");
        let last = text.lines().last().unwrap();
        assert!(last.contains("✔"), "{last:?}");
        assert_eq!(file.text(), "");
    }
}
