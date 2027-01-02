//! Running external programs behind a replaceable interface.
//!
//! Production code talks to [`Runner`]; [`SystemRunner`] spawns real
//! processes with a time limit, [`FakeRunner`] replays recorded outputs in
//! tests. Secrets are never passed as arguments (they appear in logs): use
//! [`Command::stdin`] or [`Command::env`].

use crate::error::{Error, Result};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command as Process, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Grace period between SIGTERM and SIGKILL when a time limit is hit.
pub const KILL_AFTER: Duration = Duration::from_secs(30);

/// Lines of tool output kept when logging.
pub const LOG_TAIL_LINES: usize = 200;

/// A program to run.
#[allow(clippy::struct_excessive_bools)] // switches that do not depend on each other
#[derive(Clone, Debug)]
pub struct Command {
    /// Program name or absolute path.
    pub program: String,
    /// Arguments (never secrets).
    pub args: Vec<String>,
    /// Hard time limit.
    pub timeout: Duration,
    /// Grace period before SIGKILL after the limit.
    pub kill_after: Duration,
    /// Extra environment variables (may carry secrets).
    pub env: Vec<(String, String)>,
    /// Data written to stdin; `None` means `/dev/null`.
    pub stdin: Option<Vec<u8>>,
    /// Working directory; `None` keeps the caller's.
    pub cwd: Option<std::path::PathBuf>,
    /// The program talks over AXIOM's own stdin, stdout and stderr (the
    /// forced SSH command serving rsync); nothing is captured then.
    pub inherit_stdio: bool,
    /// With `inherit_stdio`: stderr is still passed on unchanged, but also
    /// captured, so that the evidence of a failure can show it (V-113).
    pub tee_stderr: bool,
    /// What the program prints is captured and also shown on stderr while it
    /// runs (the live progress of a transfer, V-095).
    pub show_stdout: bool,
    /// A directory: as soon as it holds an entry, the program is stopped and
    /// ends as [`Status::Yielded`] (V-120: whoever needs the repository
    /// announces it there).
    pub yield_to: Option<std::path::PathBuf>,
    /// Every line is also passed to the file of the running job at once
    /// (V-354, set by [`run_logged`]).
    pub live: bool,
}

impl Command {
    /// A command with a time limit.
    #[must_use]
    pub fn new(program: &str, args: &[&str], timeout: Duration) -> Self {
        Self {
            program: program.to_owned(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            timeout,
            kill_after: KILL_AFTER,
            env: Vec::new(),
            stdin: None,
            cwd: None,
            inherit_stdio: false,
            tee_stderr: false,
            show_stdout: false,
            yield_to: None,
            live: false,
        }
    }

    /// Stops the program when the directory holds an entry.
    #[must_use]
    pub fn yield_to(mut self, dir: std::path::PathBuf) -> Self {
        self.yield_to = Some(dir);
        self
    }

    /// Shows the output on stderr while the program runs; it is still captured.
    #[must_use]
    pub fn show_stdout(mut self) -> Self {
        self.show_stdout = true;
        self
    }

    /// Lets the program use AXIOM's stdin, stdout and stderr directly.
    #[must_use]
    pub fn inherit_stdio(mut self) -> Self {
        self.inherit_stdio = true;
        self
    }

    /// Like [`Command::inherit_stdio`], but stderr is copied: the program
    /// still writes to AXIOM's stderr, and AXIOM keeps what was written.
    #[must_use]
    pub fn inherit_stdio_keeping_stderr(mut self) -> Self {
        self.inherit_stdio = true;
        self.tee_stderr = true;
        self
    }

    /// Sets the working directory of the program.
    #[must_use]
    pub fn cwd(mut self, dir: &std::path::Path) -> Self {
        self.cwd = Some(dir.to_path_buf());
        self
    }

    /// Adds an environment variable.
    #[must_use]
    pub fn env(mut self, key: &str, value: &str) -> Self {
        self.env.push((key.to_owned(), value.to_owned()));
        self
    }

    /// Sets the data piped to stdin.
    #[must_use]
    pub fn stdin(mut self, data: impl Into<Vec<u8>>) -> Self {
        self.stdin = Some(data.into());
        self
    }

    /// The command line for log messages (program and arguments only).
    #[must_use]
    pub fn display(&self) -> String {
        std::iter::once(self.program.as_str())
            .chain(self.args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// How a program ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Exited with a status code.
    Exited(i32),
    /// Killed by a signal it received from elsewhere.
    Signaled(i32),
    /// Stopped by AXIOM because the time limit was reached.
    TimedOut,
    /// Stopped by AXIOM because someone needs what the program holds
    /// ([`Command::yield_to`]).
    Yielded,
}

/// The result of a finished program.
#[derive(Clone, Debug)]
pub struct Output {
    pub status: Status,
    pub stdout: String,
    pub stderr: String,
    pub elapsed: Duration,
}

impl Output {
    /// True if a stream was longer than the limit and its middle was dropped
    /// (V-109). Callers that read the content must not take such an output as
    /// complete.
    #[must_use]
    pub fn is_truncated(&self) -> bool {
        let marked = |text: &str| text.contains(&format!("\n{CUT_MARK} "));
        marked(&self.stdout) || marked(&self.stderr)
    }

    /// True only for a clean exit with status 0.
    #[must_use]
    pub fn success(&self) -> bool {
        self.status == Status::Exited(0)
    }

    /// The exit code, if the program exited normally.
    #[must_use]
    pub fn code(&self) -> Option<i32> {
        match self.status {
            Status::Exited(code) => Some(code),
            _ => None,
        }
    }

    /// The status as the Bash version saw it: the exit code, 124 for a
    /// stopped program, 128 plus the signal for a killed one.
    #[must_use]
    pub fn status_number(&self) -> i32 {
        match self.status {
            Status::Exited(code) => code,
            Status::TimedOut => 124,
            Status::Yielded => 75,
            Status::Signaled(signal) => 128 + signal,
        }
    }

    /// stdout and stderr in one text, as the Bash `run_command` captured it.
    #[must_use]
    pub fn combined(&self) -> String {
        let mut text = self.stdout.clone();
        if !self.stderr.is_empty() {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&self.stderr);
        }
        text
    }

    /// An output for tests: exited with `code`.
    #[must_use]
    pub fn exited(code: i32, stdout: &str, stderr: &str) -> Self {
        Self {
            status: Status::Exited(code),
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
            elapsed: Duration::ZERO,
        }
    }
}

/// Runs external programs.
pub trait Runner: Send + Sync {
    /// Runs `command` to completion or until its time limit.
    ///
    /// # Errors
    /// Fails only if the program cannot be started (for example because it
    /// is not installed); a non-zero exit is a normal [`Output`].
    fn run(&self, command: &Command) -> Result<Output>;
}

impl<T: Runner + ?Sized> Runner for std::sync::Arc<T> {
    fn run(&self, command: &Command) -> Result<Output> {
        (**self).run(command)
    }
}

/// The fixed `PATH` of production runs (never the caller's).
pub const PRODUCTION_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// Spawns real processes with `LC_ALL=C`; Borg credentials from the
/// caller's environment are never passed on (they come from the
/// configuration only).
#[derive(Clone, Debug, Default)]
pub struct SystemRunner {
    path: Option<String>,
    /// Where a request to stop comes from; the process signals by default.
    interrupt: Option<fn() -> Option<i32>>,
}

impl SystemRunner {
    /// Replaces the source of stop requests (tests).
    #[must_use]
    pub fn with_interrupt(mut self, source: fn() -> Option<i32>) -> Self {
        self.interrupt = Some(source);
        self
    }

    fn interrupted(&self) -> Option<i32> {
        if crate::signals::cleaning_up() {
            return None;
        }
        self.interrupt
            .map_or_else(crate::signals::pending, |source| source())
    }

    /// A runner that gives children a fixed `PATH` instead of the caller's.
    #[must_use]
    pub fn with_path(path: &str) -> Self {
        Self {
            path: Some(path.to_owned()),
            interrupt: None,
        }
    }
}

/// Variables of the caller that would redirect Docker, Compose or Borg
/// (another daemon, a password command, a repository) are not handed on;
/// what a command needs it sets itself in `command.env`.
fn scrub_inherited_env(process: &mut Process) {
    for (key, _) in std::env::vars_os() {
        let key_text = key.to_string_lossy();
        if ["DOCKER_", "COMPOSE_", "BORG_"]
            .iter()
            .any(|prefix| key_text.starts_with(prefix))
        {
            process.env_remove(&key);
        }
    }
}

/// Goes to `/` if the folder AXIOM was started in is gone: `docker compose`
/// fails without one, whatever it is asked.
pub fn leave_a_deleted_folder() {
    if std::env::current_dir().is_err() {
        let _ = std::env::set_current_dir("/");
    }
}

/// A captured output stream, or the caller's own one.
fn stream(inherit: bool) -> Stdio {
    if inherit {
        Stdio::inherit()
    } else {
        Stdio::piped()
    }
}

impl Runner for SystemRunner {
    #[allow(clippy::too_many_lines)]
    fn run(&self, command: &Command) -> Result<Output> {
        if let Some(signal) = self.interrupted() {
            return Err(Error::interrupted(signal));
        }
        let started = Instant::now();
        let mut process = Process::new(&command.program);
        process.args(&command.args).env("LC_ALL", "C");
        scrub_inherited_env(&mut process);
        if let Some(path) = &self.path {
            process.env("PATH", path);
        }
        if let Some(dir) = &command.cwd {
            process.current_dir(dir);
        }
        process
            .envs(command.env.iter().map(|(k, v)| (k, v)))
            .stdin(if command.inherit_stdio {
                Stdio::inherit()
            } else if command.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(stream(command.inherit_stdio))
            .stderr(stream(command.inherit_stdio && !command.tee_stderr))
            .process_group(0);
        let mut child = process
            .spawn()
            .map_err(|err| Error::failure(format!("cannot start {}: {err}", command.program)))?;

        let writer = command.stdin.clone().and_then(|data| {
            child.stdin.take().map(|mut pipe| {
                thread::spawn(move || {
                    let _ = pipe.write_all(&data);
                })
            })
        });
        let out_reader = child
            .stdout
            .take()
            .map(|r| read_all(r, command.show_stdout, command.live));
        let err_reader = child
            .stderr
            .take()
            .map(|r| read_all(r, command.tee_stderr, command.live));

        let deadline = started + command.timeout;
        let mut timed_out = false;
        let mut yielded = false;
        let mut last_look = Instant::now();
        let mut stopped_by = None;
        let status = loop {
            if let Some(signal) = self.interrupted() {
                // The tool is stopped first (its time to finish is the grace
                // period of the command), the cleanup follows.
                stopped_by = Some(signal);
                break stop_group(&mut child, command.kill_after);
            }
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() >= deadline => {
                    timed_out = true;
                    break stop_group(&mut child, command.kill_after);
                }
                Ok(None) => {
                    if let Some(dir) = &command.yield_to
                        && last_look.elapsed() >= Duration::from_secs(1)
                    {
                        last_look = Instant::now();
                        if std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_some()) {
                            yielded = true;
                            break stop_group(&mut child, command.kill_after);
                        }
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(err) => {
                    // The tool and its group must not run on unobserved.
                    let _ = stop_group(&mut child, command.kill_after);
                    return Err(Error::failure(format!(
                        "cannot wait for {}: {err}",
                        command.program
                    )));
                }
            }
        };
        if !timed_out && !yielded && stopped_by.is_none() {
            // Members of the group that outlive the tool get a SIGTERM (V-053);
            // a daemon that wants to stay starts its own session.
            use rustix::process::{Pid, Signal, kill_process_group};
            if let Some(pid) = i32::try_from(child.id()).ok().and_then(Pid::from_raw) {
                let _ = kill_process_group(pid, Signal::TERM);
            }
        }
        if let Some(handle) = writer {
            let _ = handle.join();
        }
        let stdout = out_reader.map(|c| join_text(&c)).unwrap_or_default();
        let stderr = err_reader.map(|c| join_text(&c)).unwrap_or_default();
        if let Some(signal) = stopped_by {
            return Err(Error::interrupted(signal));
        }
        let status = if timed_out {
            Status::TimedOut
        } else if yielded {
            Status::Yielded
        } else {
            match status {
                Some(s) => s
                    .code()
                    .map(Status::Exited)
                    .or_else(|| s.signal().map(Status::Signaled))
                    .unwrap_or(Status::Exited(1)),
                None => Status::Exited(1),
            }
        };
        Ok(Output {
            status,
            stdout,
            stderr,
            elapsed: started.elapsed(),
        })
    }
}

/// The most output of one stream that is kept: the first and the last half
/// (V-109). What lies between is read and dropped, so that the tool never
/// blocks on a full pipe, and the loss is marked in the text.
const MAX_OUTPUT: usize = 16 * 1024 * 1024;
/// How much of the beginning is kept; the end gets the same.
const KEEP_HEAD: usize = MAX_OUTPUT / 2;
/// How long the readers may take to finish once the tool has ended. A
/// descendant that keeps the pipe open (a daemon) must not hold the run.
const READ_GRACE: Duration = Duration::from_secs(5);
/// The start of the line that marks the cut (see [`Output::is_truncated`]).
pub const CUT_MARK: &str = "[output cut:";

/// The kept parts of one stream: the beginning, the end and what was dropped.
#[derive(Default)]
struct Kept {
    head: Vec<u8>,
    tail: std::collections::VecDeque<u8>,
    dropped: u64,
}

impl Kept {
    fn push(&mut self, mut data: &[u8]) {
        let room = KEEP_HEAD.saturating_sub(self.head.len());
        let take = room.min(data.len());
        self.head.extend_from_slice(&data[..take]);
        data = &data[take..];
        if data.is_empty() {
            return;
        }
        let keep = MAX_OUTPUT - KEEP_HEAD;
        if data.len() >= keep {
            self.dropped += (self.tail.len() + data.len() - keep) as u64;
            self.tail.clear();
            self.tail.extend(&data[data.len() - keep..]);
        } else {
            let overflow = (self.tail.len() + data.len()).saturating_sub(keep);
            self.tail.drain(..overflow);
            self.dropped += overflow as u64;
            self.tail.extend(data);
        }
    }

    fn into_text(self) -> String {
        let mut bytes = self.head;
        if self.dropped > 0 {
            bytes.extend_from_slice(
                format!(
                    "\n{CUT_MARK} {} bytes in the middle dropped, the beginning and the end are kept]\n",
                    self.dropped
                )
                .as_bytes(),
            );
        }
        bytes.extend(self.tail);
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// One stream that is read by its own thread into a shared, bounded buffer.
struct Capture {
    buffer: Arc<Mutex<Kept>>,
    handle: thread::JoinHandle<()>,
}

fn read_all<R: Read + Send + 'static>(mut reader: R, pass_on: bool, live: bool) -> Capture {
    let buffer = Arc::new(Mutex::new(Kept::default()));
    let shared = Arc::clone(&buffer);
    let handle = thread::spawn(move || {
        let mut chunk = [0_u8; 8192];
        let mut lines = live.then(crate::output::Pieces::default);
        loop {
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if let Some(lines) = &mut lines {
                        lines.push(&chunk[..n]);
                    }
                    if pass_on {
                        let _ = std::io::stderr().write_all(&chunk[..n]);
                    }
                    let Ok(mut kept) = shared.lock() else { break };
                    kept.push(&chunk[..n]);
                }
            }
        }
    });
    Capture { buffer, handle }
}

fn join_text(capture: &Capture) -> String {
    let deadline = Instant::now() + READ_GRACE;
    while !capture.handle.is_finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    capture
        .buffer
        .lock()
        .map(|mut kept| std::mem::take(&mut *kept))
        .unwrap_or_default()
        .into_text()
}

/// SIGTERM to the whole process group, SIGKILL after `grace` for whatever is
/// still in the group, also when the tool itself ended earlier (a
/// descendant that ignores SIGTERM does not outlive the grace period).
fn stop_group(
    child: &mut std::process::Child,
    grace: Duration,
) -> Option<std::process::ExitStatus> {
    use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
    let pid = i32::try_from(child.id()).ok().and_then(Pid::from_raw);
    if let Some(pid) = pid {
        let _ = kill_process_group(pid, Signal::TERM);
    }
    let deadline = Instant::now() + grace;
    let mut status = None;
    while Instant::now() < deadline {
        if status.is_none() {
            status = child.try_wait().ok().flatten();
        }
        if status.is_some() {
            // The tool is gone: wait on for the rest of its group.
            let empty = pid.is_none_or(|pid| test_kill_process_group(pid).is_err());
            if empty {
                return status;
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    if let Some(pid) = pid {
        let _ = kill_process_group(pid, Signal::KILL);
    }
    status.or_else(|| child.wait().ok())
}

/// Fails with a configuration error naming every program of `tools` that
/// is not an executable file in one of the `path` directories.
///
/// # Errors
/// Exit status 3 (configuration) if any program is missing.
pub fn require_tools(path: &str, tools: &[&str]) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let found = |tool: &str| {
        path.split(':').filter(|dir| !dir.is_empty()).any(|dir| {
            std::fs::metadata(std::path::Path::new(dir).join(tool))
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
    };
    let missing: Vec<&str> = tools.iter().copied().filter(|t| !found(t)).collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(Error::config(format!(
            "Required tools are not installed: {}",
            missing.join(", ")
        )))
    }
}

/// Why a tool that was stopped counts as stopped (statuses 124 and 137 of
/// the Bash version): `None` if it ended normally.
///
/// A limit hit is reported as "did not finish within Ns and was stopped";
/// a kill before the limit as "was killed by a signal after Ns (status S),
/// before its time limit of Ls".
#[must_use]
pub fn stopped_reason(limit: Duration, output: &Output) -> Option<String> {
    let limit_secs = limit.as_secs();
    let elapsed = output.elapsed.as_secs();
    let status = match output.status {
        Status::TimedOut => 124,
        Status::Signaled(signal) => 128 + signal,
        Status::Exited(code @ (124 | 137)) => code,
        Status::Exited(_) | Status::Yielded => return None,
    };
    Some(if status == 124 || elapsed >= limit_secs {
        format!("did not finish within {limit_secs}s and was stopped")
    } else {
        format!(
            "was killed by a signal after {elapsed}s (status {status}), before its time limit of {limit_secs}s"
        )
    })
}

/// How [`run_logged`] logs one call.
#[derive(Clone, Copy, Debug, Default)]
pub struct LogOptions<'a> {
    /// Exit codes that are a normal answer of a probe (debug level only).
    pub expected: &'a [i32],
    /// Successful output goes to debug level (frequent probes).
    pub quiet_ok: bool,
}

/// The words of a command line that are not options with their values, in
/// order, for the programs whose first words name what they do.
fn words<'a>(args: &'a [String], with_value: &[&str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
        } else if with_value.contains(&arg.as_str()) {
            skip = true;
        } else if !arg.starts_with('-') {
            out.push(arg.as_str());
        }
    }
    out
}

/// Whether the call changes something on the machine (V-216): then it is
/// shown and logged every time, however quick. Reading calls (`ps`,
/// `inspect`, `is-active`) are not; they stay quiet when they are fast.
#[must_use]
pub fn changes_state(command: &Command) -> bool {
    let program = command
        .program
        .rsplit('/')
        .next()
        .unwrap_or(&command.program);
    let args = &command.args;
    match program {
        "docker" => docker_changes(args),
        "systemctl" => first_word_is(
            args,
            &[],
            &[
                "start",
                "stop",
                "restart",
                "reload",
                "try-restart",
                "reboot",
                "enable",
                "disable",
                "mask",
                "unmask",
                "daemon-reload",
                "poweroff",
            ],
        ),
        "apt-get" | "apt" => {
            let simulated = args
                .iter()
                .any(|a| a == "-s" || a == "--simulate" || a == "--dry-run");
            !simulated
                && first_word_is(
                    args,
                    &["-o", "-t"],
                    &[
                        "update",
                        "install",
                        "upgrade",
                        "dist-upgrade",
                        "full-upgrade",
                        "remove",
                        "purge",
                        "autoremove",
                        "clean",
                        "autoclean",
                    ],
                )
        }
        "borg" => first_word_is(
            args,
            &["--lock-wait", "--remote-path"],
            &[
                "create",
                "prune",
                "compact",
                "delete",
                "check",
                "init",
                "break-lock",
            ],
        ),
        "rsync" | "reboot" | "shutdown" => true,
        "cscli" => matches!(
            words(args, &[]).as_slice(),
            ["hub", "update" | "upgrade", ..] | ["decisions", "delete", ..]
        ),
        _ => false,
    }
}

fn first_word_is(args: &[String], with_value: &[&str], verbs: &[&str]) -> bool {
    words(args, with_value)
        .first()
        .is_some_and(|word| verbs.contains(word))
}

fn docker_changes(args: &[String]) -> bool {
    let w = words(
        args,
        &[
            "-f",
            "-p",
            "--file",
            "--project-name",
            "--env-file",
            "-u",
            "--user",
            "--env",
            "-e",
        ],
    );
    match w.as_slice() {
        ["compose", verb, ..] => matches!(
            *verb,
            "up" | "down"
                | "pull"
                | "stop"
                | "start"
                | "restart"
                | "rm"
                | "kill"
                | "create"
                | "run"
                | "build"
        ),
        [
            "exec",
            _container,
            "authelia",
            "storage",
            "bans",
            _,
            "list",
            ..,
        ] => false,
        ["exec", _container, program, ..] => !matches!(*program, "true" | "cat" | "test"),
        ["image", "prune" | "rm", ..] | ["builder", "prune", ..] => true,
        [verb, ..] => matches!(
            *verb,
            "pull" | "rm" | "rmi" | "stop" | "start" | "restart" | "kill" | "run" | "tag"
        ),
        [] => false,
    }
}

/// The most characters of a title; a script given to a shell can be long.
const TITLE: usize = 600;

/// A title on one line, as the live display needs it. It is not cut to a
/// width here: that line takes what the terminal has, result lines wrap.
fn one_line(title: &str) -> String {
    let line = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= TITLE {
        line
    } else {
        line.chars().take(TITLE - 1).collect::<String>() + "…"
    }
}

/// The title of a call in the live display: `docker compose -f
/// /opt/docker/x/compose.yml down --timeout 300` reads `docker compose down
/// x`.
fn tool_title(command: &Command) -> String {
    let compose = command.program.rsplit('/').next() == Some("docker")
        && command.args.first().map(String::as_str) == Some("compose");
    if compose
        && let Some(at) = command.args.iter().position(|a| a == "-f" || a == "--file")
        && let Some(file) = command.args.get(at + 1)
    {
        let rest: Vec<&String> = command
            .args
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != 0 && *i != at && *i != at + 1)
            .map(|(_, a)| a)
            .collect();
        if let Some(verb) = rest.first() {
            let project = std::path::Path::new(file)
                .parent()
                .and_then(|dir| dir.file_name())
                .and_then(|name| name.to_str())
                .unwrap_or(file);
            return format!("docker compose {verb} {project}");
        }
    }
    command.display()
}

/// The cause of a failed call in one short line (V-220): the last line of
/// the output that says something, without Docker's "Error response from
/// daemon: " prefix, at most 120 characters. `None` for a call that worked
/// or printed nothing.
#[must_use]
pub fn failure_reason(output: &Output) -> Option<String> {
    if output.success() {
        return None;
    }
    let text = output.combined();
    let line = text
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let line = line
        .strip_prefix("Error response from daemon: ")
        .unwrap_or(line);
    let line = line.strip_prefix("Error ").unwrap_or(line);
    Some(line.chars().take(120).collect())
}

/// Seconds after which a successful call is mentioned at info level.
const NOTE_AFTER: Duration = Duration::from_secs(30);

/// Runs `command` and logs it like the Bash `run_command`: the output
/// (redacted, the last [`LOG_TAIL_LINES`] lines) at `OUT`, then one line
/// about the outcome. The caller reads the result from the returned output.
///
/// # Errors
/// Fails only if the program cannot be started.
pub fn run_logged(
    runner: &dyn Runner,
    logger: &crate::log::Logger,
    command: &Command,
    options: LogOptions<'_>,
) -> Result<Output> {
    use crate::log::Level;
    logger.debug(&format!(
        "Running (time limit {}s): {}",
        command.timeout.as_secs(),
        command.display()
    ));
    let title = one_line(&tool_title(command));
    // V-216: what changes something is always shown, however short; only
    // reading calls stay quiet when they are quick.
    let live = logger.tool(&title, changes_state(command) && !options.quiet_ok);
    // V-751: what Docker is only asked (names of containers, images, volumes
    // and services) is read by AXIOM alone; it stays out of the log and the
    // live view. A failed call shows what it said.
    let asked = command.program.rsplit('/').next() == Some("docker") && !changes_state(command);
    // V-747: `--json` is an answer for AXIOM; its warnings are on stderr.
    let machine = command.args.iter().any(|a| a == "--json");
    // V-354: the cockpit shows what it says while it runs.
    let output = if crate::output::active() && !options.quiet_ok && !asked && !machine {
        let mut command = command.clone();
        command.live = true;
        runner.run(&command)
    } else {
        runner.run(command)
    };
    match &output {
        Ok(o) if o.success() || options.expected.contains(&o.code().unwrap_or(-1)) => live.done(),
        Ok(o) => live.failed(&failure_reason(o).unwrap_or_else(|| "see the output".to_owned())),
        Err(error) if error.signal().is_some() => live.failed("stopped"),
        Err(_) => live.failed("could not run"),
    }
    let output = output?;
    let level = if (options.quiet_ok || asked) && output.success() {
        Level::Debug
    } else {
        Level::Out
    };
    let mut text = output.stdout.clone();
    if machine {
        for line in tail_lines(&text, LOG_TAIL_LINES).lines() {
            logger.log(Level::Debug, line);
        }
        text.clear();
    }
    if !output.stderr.is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&output.stderr);
    }
    for line in tail_lines(&text, LOG_TAIL_LINES).lines() {
        logger.log(level, line);
    }
    let name = &command.program;
    let secs = output.elapsed.as_secs();
    if let Some(reason) = stopped_reason(command.timeout, &output) {
        logger.warn(&format!("{name} {reason}."));
    } else if let Some(code) = output.code() {
        if code == 0 {
            let message = format!("{name} succeeded after {secs}s.");
            if output.elapsed >= NOTE_AFTER {
                logger.info(&message);
            } else {
                logger.debug(&message);
            }
        } else if options.expected.contains(&code) {
            logger.debug(&format!(
                "{name} exited with the expected status {code} after {secs}s."
            ));
        } else {
            logger.info(&format!("{name} exited with status {code} after {secs}s."));
        }
    }
    Ok(output)
}

/// [`run_logged`] for callers that handle a failed call as an [`Output`]
/// (V-158). A stop request (Ctrl+C, SIGTERM) during or just before the call
/// gives an output that ended by that signal (`128 + signal`), never the
/// status 127 of a program that could not be started; callers and the
/// recorder see the stop through [`crate::signals::stopping`]. Only a real
/// start failure (program missing, no rights) becomes 127 with its message.
pub fn run_or_stop(
    runner: &dyn Runner,
    logger: &crate::log::Logger,
    command: &Command,
    options: LogOptions<'_>,
) -> Output {
    or_stop(run_logged(runner, logger, command, options))
}

/// The result of [`Runner::run`] as an [`Output`], with the rules of
/// [`run_or_stop`] (V-158).
#[must_use]
pub fn or_stop(result: Result<Output>) -> Output {
    match result {
        Ok(output) => output,
        Err(error) => match error.signal() {
            Some(signal) => Output {
                status: Status::Signaled(signal),
                stdout: String::new(),
                stderr: error.message().to_owned(),
                elapsed: Duration::ZERO,
            },
            None => Output::exited(127, "", error.message()),
        },
    }
}

/// The last `max` lines of `text`, preceded by a note if lines were cut.
#[must_use]
pub fn tail_lines(text: &str, max: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max {
        return text.trim_end_matches('\n').to_owned();
    }
    let omitted = lines.len() - max;
    let mut out = format!("({omitted} earlier output lines omitted)\n");
    out.push_str(&lines[omitted..].join("\n"));
    out
}

/// The first `head` and the last `tail` lines of `text`, with a note about the
/// lines in between. For a message, where the cause is often in the first line
/// and the consequences are in the last ones.
#[must_use]
pub fn head_tail_lines(text: &str, head: usize, tail: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= head + tail {
        return text.trim_end_matches('\n').to_owned();
    }
    let omitted = lines.len() - head - tail;
    format!(
        "{}\n({omitted} output lines omitted)\n{}",
        lines[..head].join("\n"),
        lines[lines.len() - tail..].join("\n")
    )
}

/// What a retried attempt wants to happen next.
#[derive(Debug, PartialEq, Eq)]
pub enum Attempt<T> {
    /// Finished successfully.
    Done(T),
    /// Failed, try again if attempts are left.
    Retry(T),
    /// Failed for good, do not try again.
    Abort(T),
}

/// Runs `attempt` up to `attempts` times, sleeping `pause` in between via
/// `sleep`. Returns the value of the last attempt.
pub fn retry<T>(
    attempts: u32,
    pause: Duration,
    mut sleep: impl FnMut(Duration),
    mut attempt: impl FnMut(u32) -> Attempt<T>,
) -> T {
    let mut number = 1;
    loop {
        match attempt(number) {
            Attempt::Done(value) | Attempt::Abort(value) => return value,
            Attempt::Retry(value) => {
                if number >= attempts {
                    return value;
                }
                sleep(pause);
                number += 1;
            }
        }
    }
}

/// Like [`retry`], but with a growing pause (V-115): the attempt after number
/// `n` follows after `pauses[n - 1]`, so there are `pauses.len() + 1` attempts
/// at most. `sleep` is injected so that tests do not wait.
pub fn retry_growing<T>(
    pauses: &[Duration],
    mut sleep: impl FnMut(Duration),
    mut attempt: impl FnMut(u32) -> Attempt<T>,
) -> T {
    let mut number = 1;
    let mut pauses = pauses.iter();
    loop {
        match attempt(number) {
            Attempt::Done(value) | Attempt::Abort(value) => return value,
            Attempt::Retry(value) => {
                let Some(pause) = pauses.next() else {
                    return value;
                };
                sleep(*pause);
                number += 1;
            }
        }
    }
}

/// Pauses between the attempts of a network step (V-115): 30 s, 2 min, 5 min.
pub const NETWORK_PAUSES: [Duration; 3] = [
    Duration::from_secs(30),
    Duration::from_mins(2),
    Duration::from_mins(5),
];

/// True if a failed program will not do better on a second try: full disk,
/// refused access, an unknown image, a broken configuration (V-115 part 4).
/// Everything else that fails by itself (network drop, DNS, a server that
/// answers 5xx) counts as transient.
#[must_use]
pub fn is_permanent_failure(output: &Output) -> bool {
    let text = output.combined().to_lowercase();
    [
        "no space left",
        "read-only file system",
        "denied",
        "unauthorized",
        "manifest unknown",
        "not found",
        "invalid",
        "yaml:",
        "permission",
    ]
    .iter()
    .any(|needle| text.contains(needle))
}

/// Runs a network step again after a transient failure. A success, a stop
/// by AXIOM (time limit, yield), a signal and a permanent failure end it;
/// `note` is told which attempt failed and how long the pause is.
pub fn retry_network(
    pauses: &[Duration],
    sleep: &dyn Fn(Duration),
    mut note: impl FnMut(u32, Duration),
    mut run: impl FnMut() -> Output,
) -> Output {
    retry_growing(pauses, sleep, |number| {
        let out = run();
        if out.success() {
            Attempt::Done(out)
        } else if matches!(out.status, Status::Exited(_)) && !is_permanent_failure(&out) {
            note(
                number,
                pauses.get(number as usize - 1).copied().unwrap_or_default(),
            );
            Attempt::Retry(out)
        } else {
            Attempt::Abort(out)
        }
    })
}

/// A scripted runner for tests: answers calls in order and records them.
#[derive(Debug, Default)]
pub struct FakeRunner {
    replies: Mutex<VecDeque<Result<Output>>>,
    calls: Mutex<Vec<Command>>,
}

impl FakeRunner {
    /// An empty script; every call fails until replies are queued.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues the next answer.
    ///
    /// # Panics
    /// If another thread panicked while holding the script.
    pub fn push(&self, reply: Output) {
        self.replies.lock().unwrap().push_back(Ok(reply));
    }

    /// Queues a "cannot start" failure.
    ///
    /// # Panics
    /// If another thread panicked while holding the script.
    pub fn push_error(&self, message: &str) {
        self.replies
            .lock()
            .unwrap()
            .push_back(Err(Error::failure(message)));
    }

    /// All commands run so far.
    ///
    /// # Panics
    /// If another thread panicked while holding the script.
    #[must_use]
    pub fn calls(&self) -> Vec<Command> {
        self.calls.lock().unwrap().clone()
    }
}

impl Runner for FakeRunner {
    fn run(&self, command: &Command) -> Result<Output> {
        self.calls.lock().unwrap().push(command.clone());
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(Error::failure("FakeRunner: no reply queued")))
    }
}

/// Marks a route that ends like an interrupted call.
const INTERRUPT_MARK: &str = "\u{0}interrupted:";

/// A runner for tests that answers by command line (`program arg arg`),
/// independent of the order of the calls, and records them.
#[derive(Debug, Default)]
pub struct RoutedRunner {
    routes: Mutex<Vec<(String, std::result::Result<Output, String>)>>,
    calls: Mutex<Vec<Command>>,
}

impl RoutedRunner {
    /// An empty set of routes; unknown commands fail like a missing program.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Answers `command_line` with `reply` (every time it is asked).
    ///
    /// # Panics
    /// If another thread panicked while holding the routes.
    pub fn route(&self, command_line: &str, reply: Output) {
        self.routes
            .lock()
            .unwrap()
            .push((command_line.to_owned(), Ok(reply)));
    }

    /// Makes `command_line` fail to start with `message`.
    ///
    /// # Panics
    /// If another thread panicked while holding the routes.
    pub fn route_error(&self, command_line: &str, message: &str) {
        self.routes
            .lock()
            .unwrap()
            .push((command_line.to_owned(), Err(message.to_owned())));
    }

    /// Makes `command_line` end like a call that a stop request (`signal`)
    /// interrupted; [`crate::signals::pretend_stop`] makes the stop pending.
    ///
    /// # Panics
    /// If another thread panicked while holding the routes.
    pub fn route_interrupted(&self, command_line: &str, signal: i32) {
        self.routes.lock().unwrap().push((
            command_line.to_owned(),
            Err(format!("{INTERRUPT_MARK}{signal}")),
        ));
    }

    /// All commands run so far.
    ///
    /// # Panics
    /// If another thread panicked while holding the routes.
    #[must_use]
    pub fn calls(&self) -> Vec<Command> {
        self.calls.lock().unwrap().clone()
    }
}

impl Runner for RoutedRunner {
    fn run(&self, command: &Command) -> Result<Output> {
        self.calls.lock().unwrap().push(command.clone());
        let line = command.display();
        let routes = self.routes.lock().unwrap();
        match routes.iter().rev().find(|(key, _)| *key == line) {
            Some((_, Ok(output))) => Ok(output.clone()),
            Some((_, Err(message))) => Err(message
                .strip_prefix(INTERRUPT_MARK)
                .and_then(|signal| signal.parse().ok())
                .map_or_else(|| Error::failure(message.clone()), Error::interrupted)),
            None => Err(Error::failure(format!(
                "cannot start {}: no such program (no route for `{line}`)",
                command.program
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str, secs: u64) -> Command {
        Command::new("sh", &["-c", script], Duration::from_secs(secs))
    }

    fn cmd(program: &str, args: &[&str]) -> Command {
        Command::new(program, args, Duration::from_secs(5))
    }

    #[test]
    fn what_docker_is_only_asked_stays_out_of_the_log() {
        // V-751.
        let b = crate::testing::Bench::new();
        b.route("docker ps --format {{.Names}}", "secretive-name\n");
        let command = cmd("docker", &["ps", "--format", "{{.Names}}"]);
        run_logged(&*b.runner, &b.logger, &command, LogOptions::default()).unwrap();
        assert!(!b.log.text().contains("secretive-name"));
    }

    #[test]
    fn calls_that_change_something_are_told_from_reading_ones() {
        let changing = [
            cmd(
                "docker",
                &[
                    "compose",
                    "-f",
                    "/opt/docker/a/compose.yml",
                    "down",
                    "--timeout",
                    "300",
                ],
            ),
            cmd(
                "docker",
                &["compose", "-f", "/opt/docker/a/compose.yml", "up", "-d"],
            ),
            cmd(
                "docker",
                &["compose", "-f", "/opt/docker/a/compose.yml", "pull"],
            ),
            cmd("docker", &["image", "prune", "-f"]),
            cmd(
                "docker",
                &["exec", "--env", "STOP_CONTAINERS=1", "master", "/daily.sh"],
            ),
            cmd("systemctl", &["restart", "crowdsec"]),
            cmd("apt-get", &["-y", "dist-upgrade"]),
            cmd("/usr/bin/borg", &["create", "::x", "/etc"]),
        ];
        for command in &changing {
            assert!(changes_state(command), "{}", command.display());
        }
        let reading = [
            cmd(
                "docker",
                &[
                    "compose",
                    "-f",
                    "/opt/docker/a/compose.yml",
                    "ps",
                    "--services",
                ],
            ),
            cmd("docker", &["ps", "-a", "--format", "{{.Names}}"]),
            cmd("docker", &["inspect", "x"]),
            cmd("docker", &["exec", "master", "true"]),
            cmd("systemctl", &["is-active", "--quiet", "crowdsec"]),
            cmd("apt-get", &["-s", "dist-upgrade"]),
            cmd("borg", &["list", "::"]),
            cmd("df", &["-P", "/"]),
        ];
        for command in &reading {
            assert!(!changes_state(command), "{}", command.display());
        }
    }

    #[test]
    fn a_title_is_one_line_and_not_cut_to_a_fixed_width() {
        let script = "if [ -e /x ]; then\n  echo a very long line of a script; fi";
        let title = one_line(&tool_title(&cmd(
            "docker",
            &["exec", "nextcloud-aio-mastercontainer", "sh", "-c", script],
        )));
        assert_eq!(
            title,
            "docker exec nextcloud-aio-mastercontainer sh -c if [ -e /x ]; then echo a very long line of a script; fi"
        );
        assert_eq!(one_line(&"x".repeat(700)).chars().count(), TITLE);
    }

    #[test]
    fn a_compose_call_is_titled_by_verb_and_project() {
        let command = cmd(
            "docker",
            &[
                "compose",
                "-f",
                "/opt/docker/matrix/compose.yml",
                "down",
                "--timeout",
                "300",
            ],
        );
        assert_eq!(tool_title(&command), "docker compose down matrix");
        assert_eq!(tool_title(&cmd("df", &["-P", "/"])), "df -P /");
    }

    static EARLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static LATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    fn early() -> Option<i32> {
        EARLY
            .load(std::sync::atomic::Ordering::SeqCst)
            .then_some(15)
    }

    fn late() -> Option<i32> {
        LATE.load(std::sync::atomic::Ordering::SeqCst).then_some(15)
    }

    #[test]
    fn a_program_with_inherited_stdio_captures_nothing_and_reports_its_status() {
        let out = SystemRunner::default()
            .run(&sh("echo shown; exit 3", 5).inherit_stdio())
            .unwrap();
        assert_eq!(out.status, Status::Exited(3));
        assert!(out.stdout.is_empty() && out.stderr.is_empty());
    }

    #[test]
    fn shown_output_is_still_captured() {
        let out = SystemRunner::default()
            .run(&sh("echo progress; echo done", 5).show_stdout())
            .unwrap();
        assert_eq!(out.stdout, "progress\ndone\n");
    }

    #[test]
    fn inherited_stdio_can_keep_a_copy_of_stderr_only() {
        let out = SystemRunner::default()
            .run(&sh("echo data; echo problem >&2; exit 2", 5).inherit_stdio_keeping_stderr())
            .unwrap();
        assert_eq!(out.status, Status::Exited(2));
        assert!(out.stdout.is_empty(), "the data stream is never captured");
        assert_eq!(out.stderr, "problem\n");
    }

    #[test]
    fn growing_pauses_give_up_after_the_last_one() {
        let mut slept = Vec::new();
        let pauses = [Duration::from_secs(1), Duration::from_secs(5)];
        let value = retry_growing(&pauses, |p| slept.push(p), Attempt::Retry);
        assert_eq!(value, 3, "three attempts for two pauses");
        assert_eq!(slept, pauses);
        let done = retry_growing(
            &pauses,
            |_| {},
            |n| {
                if n == 2 {
                    Attempt::Done(n)
                } else {
                    Attempt::Retry(n)
                }
            },
        );
        assert_eq!(done, 2);
        let aborted = retry_growing(&pauses, |_| {}, Attempt::Abort);
        assert_eq!(aborted, 1);
    }

    #[test]
    fn a_signal_before_the_start_prevents_the_program() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("started");
        EARLY.store(true, std::sync::atomic::Ordering::SeqCst);
        let err = SystemRunner::default()
            .with_interrupt(early)
            .run(&sh(&format!("touch {}", marker.display()), 5))
            .unwrap_err();
        assert_eq!(err.exit_code(), 143);
        assert_eq!(err.signal(), Some(15));
        assert!(!marker.exists());
    }

    #[test]
    fn a_cleanup_section_runs_programs_after_a_signal() {
        #[allow(clippy::unnecessary_wraps)]
        fn always() -> Option<i32> {
            Some(15)
        }
        let runner = SystemRunner::default().with_interrupt(always);
        assert!(runner.run(&sh("true", 5)).is_err());
        let _guard = crate::signals::CleanupGuard::begin();
        let out = runner.run(&sh("echo cleaned", 5)).unwrap();
        assert!(out.success(), "{out:?}");
        assert_eq!(out.stdout.trim(), "cleaned");
    }

    #[test]
    fn a_signal_during_a_run_stops_the_tool_and_ends_the_call() {
        let started = Instant::now();
        let trigger = thread::spawn(|| {
            thread::sleep(Duration::from_millis(300));
            LATE.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let err = SystemRunner::default()
            .with_interrupt(late)
            .run(&sh("sleep 30", 60))
            .unwrap_err();
        trigger.join().unwrap();
        assert_eq!(err.exit_code(), 143);
        assert!(
            err.message().starts_with("Received SIGTERM"),
            "{}",
            err.message()
        );
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_stopped_call_is_a_signal_ending_and_never_a_program_that_could_not_start() {
        // V-158: Ctrl+C during a tool call used to become "status 127".
        #[allow(clippy::unnecessary_wraps)]
        fn always() -> Option<i32> {
            Some(2)
        }
        let runner = SystemRunner::default().with_interrupt(always);
        let logger = crate::testing::chatty_logger().0;
        let out = run_or_stop(&runner, &logger, &sh("true", 5), LogOptions::default());
        assert_eq!(out.status, Status::Signaled(2), "{out:?}");
        assert_eq!(out.status_number(), 130);
        assert!(!out.success());
        assert_ne!(out.code(), Some(127));
        assert!(out.stderr.starts_with("Received SIGINT"), "{}", out.stderr);
    }

    #[test]
    fn only_the_runner_helpers_turn_a_failed_call_into_status_127() {
        // V-158: a hand-made `unwrap_or_else(.. Output::exited(127 ..))` throws
        // a stop request away; every caller goes through `or_stop`.
        fn scan(dir: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    scan(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs")
                    && path.file_name().is_some_and(|n| n != "exec.rs")
                    && std::fs::read_to_string(&path)
                        .unwrap()
                        .contains("Output::exited(127")
                {
                    found.push(path.display().to_string());
                }
            }
        }
        let mut found = Vec::new();
        scan(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        assert!(found.is_empty(), "use exec::or_stop instead: {found:?}");
    }

    #[test]
    fn a_program_that_cannot_be_started_is_still_status_127() {
        let routed = RoutedRunner::new();
        let logger = crate::testing::chatty_logger().0;
        let command = Command::new("no-such-tool", &[], Duration::from_secs(5));
        let out = run_or_stop(&routed, &logger, &command, LogOptions::default());
        assert_eq!(out.code(), Some(127));
        assert!(out.stderr.contains("no such program"), "{}", out.stderr);
    }

    #[test]
    fn require_tools_names_every_missing_program() {
        assert!(require_tools("/usr/bin:/bin", &["sh"]).is_ok());
        let err = require_tools("/usr/bin:/bin", &["sh", "no-such-a", "no-such-b"]).unwrap_err();
        assert_eq!(err.exit_code(), 3);
        assert_eq!(
            err.message(),
            "Required tools are not installed: no-such-a, no-such-b"
        );
    }

    #[test]
    fn captures_stdout_stderr_and_exit_code() {
        let out = SystemRunner::default()
            .run(&sh("echo out; echo err >&2; exit 3", 5))
            .unwrap();
        assert_eq!(out.status, Status::Exited(3));
        assert_eq!(out.stdout, "out\n");
        assert_eq!(out.stderr, "err\n");
        assert!(!out.success());
    }

    #[test]
    fn stdin_is_delivered_and_defaults_to_empty() {
        let cmd = Command::new("cat", &[], Duration::from_secs(5)).stdin("secret-input");
        assert_eq!(
            SystemRunner::default().run(&cmd).unwrap().stdout,
            "secret-input"
        );
        let out = SystemRunner::default()
            .run(&Command::new("cat", &[], Duration::from_secs(5)))
            .unwrap();
        assert_eq!(out.stdout, "", "stdin must be /dev/null, not the terminal");
    }

    #[test]
    fn environment_is_passed() {
        let cmd = sh("printf %s \"$AXIOM_TEST_VAR\"", 5).env("AXIOM_TEST_VAR", "value");
        assert_eq!(SystemRunner::default().run(&cmd).unwrap().stdout, "value");
    }

    #[test]
    fn children_run_with_the_c_locale_and_an_optional_fixed_path() {
        let out = SystemRunner::default()
            .run(&sh("printf %s \"$LC_ALL\"", 5))
            .unwrap();
        assert_eq!(out.stdout, "C");
        let out = SystemRunner::with_path(PRODUCTION_PATH)
            .run(&sh("printf %s \"$PATH\"", 5))
            .unwrap();
        assert_eq!(out.stdout, PRODUCTION_PATH);
    }

    #[test]
    fn a_program_that_exceeds_its_limit_is_stopped() {
        let mut cmd = sh("sleep 30", 1);
        cmd.kill_after = Duration::from_secs(2);
        let started = Instant::now();
        let out = SystemRunner::default().run(&cmd).unwrap();
        assert_eq!(out.status, Status::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_program_gives_way_when_the_directory_gets_an_entry() {
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("wanted");
        let writer = {
            let note = note.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(300));
                std::fs::write(note, "").unwrap();
            })
        };
        let cmd = sh("sleep 20", 30).yield_to(dir.path().to_path_buf());
        let out = SystemRunner::default().run(&cmd).unwrap();
        writer.join().unwrap();
        assert_eq!(out.status, Status::Yielded);
        assert!(out.elapsed < Duration::from_secs(10), "{:?}", out.elapsed);
    }

    #[test]
    fn children_of_a_timed_out_program_are_stopped_too() {
        let marker = tempfile::NamedTempFile::new().unwrap();
        let path = marker.path().display().to_string();
        let mut cmd = sh(&format!("(sleep 3; echo late > {path}) & wait"), 1);
        cmd.kill_after = Duration::from_secs(2);
        let _ = SystemRunner::default().run(&cmd).unwrap();
        thread::sleep(Duration::from_secs(4));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
    }

    #[test]
    fn a_descendant_that_ignores_term_is_killed_after_the_grace_period() {
        let marker = tempfile::NamedTempFile::new().unwrap();
        let path = marker.path().display().to_string();
        // The tool itself ends on TERM; its child ignores TERM.
        let mut cmd = sh(
            &format!("(trap '' TERM; sleep 3; echo late > {path}) & sleep 30"),
            1,
        );
        cmd.kill_after = Duration::from_secs(1);
        let _ = SystemRunner::default().run(&cmd).unwrap();
        thread::sleep(Duration::from_secs(4));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
    }

    #[test]
    fn a_tool_gets_its_grace_period_to_clean_up_after_term() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("cleaned");
        let script = format!(
            "trap 'sleep 0.3; echo done > {}; exit 0' TERM; sleep 30 & wait",
            marker.display()
        );
        let mut cmd = sh(&script, 1);
        cmd.kill_after = Duration::from_secs(5);
        let _ = SystemRunner::default().run(&cmd).unwrap();
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "done\n");
    }

    /// The variables cannot be set in this process (no `unsafe`): the test
    /// starts itself with them and the child does the checking.
    #[test]
    fn docker_compose_and_borg_variables_of_the_caller_are_not_handed_on() {
        const NAME: &str =
            "exec::tests::docker_compose_and_borg_variables_of_the_caller_are_not_handed_on";
        if std::env::var_os("AXIOM_SCRUB_CHILD").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", NAME, "--test-threads=1"])
                .env("AXIOM_SCRUB_CHILD", "1")
                .env("DOCKER_HOST", "tcp://elsewhere")
                .env("COMPOSE_FILE", "other.yml")
                .env("BORG_PASSPHRASE", "secret")
                .env("KEEP_ME", "yes")
                .status()
                .unwrap();
            assert!(status.success(), "the child run failed");
            return;
        }
        let out = SystemRunner::default().run(&sh("env", 5)).unwrap();
        for hidden in ["DOCKER_HOST", "COMPOSE_FILE", "BORG_PASSPHRASE"] {
            assert!(!out.stdout.contains(hidden), "{hidden} was handed on");
        }
        assert!(out.stdout.contains("KEEP_ME=yes"));
    }

    /// Server 2027-01-01: the shell stood in the cgroup of a service that had
    /// been restarted, and every `docker compose` failed. The folder belongs
    /// to the whole process, so the test starts itself in one.
    #[test]
    fn a_deleted_folder_is_left() {
        const NAME: &str = "exec::tests::a_deleted_folder_is_left";
        if std::env::var_os("AXIOM_FOLDER_CHILD").is_none() {
            let dir = tempfile::tempdir().unwrap();
            let status = std::process::Command::new("sh")
                .args(["-c", "rmdir \"$PWD\" && exec \"$0\" \"$@\""])
                .arg(std::env::current_exe().unwrap())
                .args(["--exact", NAME, "--test-threads=1"])
                .env("AXIOM_FOLDER_CHILD", "1")
                .current_dir(dir.path())
                .status()
                .unwrap();
            assert!(status.success(), "the child run failed");
            return;
        }
        assert!(std::env::current_dir().is_err());
        leave_a_deleted_folder();
        assert_eq!(std::env::current_dir().unwrap(), std::path::Path::new("/"));
    }

    #[test]
    fn a_signal_from_elsewhere_is_reported_as_signaled() {
        let out = SystemRunner::default().run(&sh("kill -9 $$", 5)).unwrap();
        assert_eq!(out.status, Status::Signaled(9));
    }

    #[test]
    fn a_missing_program_is_an_error_not_an_output() {
        let err = SystemRunner::default()
            .run(&Command::new(
                "axiom-no-such-tool",
                &[],
                Duration::from_secs(1),
            ))
            .unwrap_err();
        assert!(err.to_string().contains("cannot start axiom-no-such-tool"));
    }

    #[test]
    fn tail_keeps_the_last_lines_and_says_what_was_cut() {
        let text = "l1\nl2\nl3\nl4\nl5\n";
        assert_eq!(tail_lines(text, 10), "l1\nl2\nl3\nl4\nl5");
        assert_eq!(
            tail_lines(text, 2),
            "(3 earlier output lines omitted)\nl4\nl5"
        );
    }

    #[test]
    fn head_and_tail_keep_the_cause_and_the_consequence() {
        let text = "cause\nl2\nl3\nl4\nl5\nl6\nl7\nend\n";
        assert_eq!(
            head_tail_lines(text, 1, 2),
            "cause\n(5 output lines omitted)\nl7\nend"
        );
        assert_eq!(head_tail_lines(text, 4, 4), text.trim_end());
        assert_eq!(head_tail_lines("", 2, 5), "");
    }

    #[test]
    fn the_failure_reason_is_the_last_line_that_says_something() {
        // The real excerpt of 2026-12-21 (V-220).
        let out = Output::exited(
            1,
            "",
            " Image henrygd/beszel:latest Error unauthorized: authentication required\nError response from daemon: unauthorized: authentication required\nError response from daemon: unauthorized: authentication required\n",
        );
        assert_eq!(
            failure_reason(&out).as_deref(),
            Some("unauthorized: authentication required")
        );
        assert_eq!(failure_reason(&Output::exited(1, "", "")), None);
        assert_eq!(failure_reason(&Output::exited(0, "ok", "")), None);
    }

    #[test]
    fn network_retry_skips_permanent_and_stopped_failures() {
        let pauses = [Duration::from_secs(1), Duration::from_secs(2)];
        let slept = std::cell::RefCell::new(Vec::new());
        let sleep = |p: Duration| slept.borrow_mut().push(p);
        let mut calls = 0;
        let out = retry_network(
            &pauses,
            &sleep,
            |_, _| {},
            || {
                calls += 1;
                if calls < 3 {
                    Output::exited(1, "", "dial tcp: i/o timeout")
                } else {
                    Output::exited(0, "ok", "")
                }
            },
        );
        assert!(out.success());
        assert_eq!(*slept.borrow(), pauses);

        for stderr in [
            "no space left on device",
            "pull access denied",
            "manifest unknown",
        ] {
            let mut calls = 0;
            let out = retry_network(
                &pauses,
                &sleep,
                |_, _| {},
                || {
                    calls += 1;
                    Output::exited(1, "", stderr)
                },
            );
            assert_eq!((calls, out.code()), (1, Some(1)), "{stderr}");
        }

        let mut calls = 0;
        let out = retry_network(
            &pauses,
            &sleep,
            |_, _| {},
            || {
                calls += 1;
                Output {
                    status: Status::TimedOut,
                    ..Output::exited(0, "", "")
                }
            },
        );
        assert_eq!((calls, out.status), (1, Status::TimedOut));

        let mut calls = 0;
        retry_network(
            &pauses,
            &sleep,
            |_, _| {},
            || {
                calls += 1;
                Output::exited(1, "", "temporary failure in name resolution")
            },
        );
        assert_eq!(calls, 3);
    }

    #[test]
    fn retry_stops_on_success_abort_or_exhaustion() {
        let mut sleeps = 0;
        let value = retry(
            3,
            Duration::from_secs(5),
            |_| sleeps += 1,
            |n| {
                if n < 3 {
                    Attempt::Retry(n)
                } else {
                    Attempt::Done(n)
                }
            },
        );
        assert_eq!((value, sleeps), (3, 2));

        let mut sleeps = 0;
        let value = retry(3, Duration::ZERO, |_| sleeps += 1, Attempt::Abort);
        assert_eq!((value, sleeps), (1, 0));

        let value = retry(3, Duration::ZERO, |_| {}, Attempt::Retry);
        assert_eq!(value, 3);
    }

    #[test]
    fn the_fake_runner_replays_and_records() {
        let fake = FakeRunner::new();
        fake.push(Output::exited(0, "ok", ""));
        let cmd = Command::new("borg", &["--version"], Duration::from_secs(1));
        assert_eq!(fake.run(&cmd).unwrap().stdout, "ok");
        assert_eq!(fake.calls()[0].display(), "borg --version");
        assert!(fake.run(&cmd).is_err(), "script exhausted");
    }

    #[test]
    fn a_leftover_of_the_tool_is_stopped_and_does_not_hold_the_run() {
        let started = Instant::now();
        let out = SystemRunner::default()
            .run(&sh("sleep 31 & echo $!; exit 0", 20))
            .unwrap();
        assert!(started.elapsed() < Duration::from_secs(12));
        let pid: i32 = out.stdout.trim().parse().unwrap();
        // The SIGTERM arrives asynchronously; the process is gone soon.
        let gone = (0..50).any(|_| {
            thread::sleep(Duration::from_millis(100));
            !std::path::Path::new(&format!("/proc/{pid}/cmdline")).exists()
                || std::fs::read_to_string(format!("/proc/{pid}/stat"))
                    .is_ok_and(|s| s.contains(") Z "))
        });
        assert!(gone, "the leftover sleep ({pid}) is still running");
    }

    #[test]
    fn output_beyond_the_limit_keeps_the_beginning_and_the_end_with_a_note() {
        // 17 000 000 bytes: 'a' for the first half, 'b' to the end.
        let out = SystemRunner::default()
            .run(&sh(
                "head -c 8500000 /dev/zero | tr '\\0' a; head -c 8500000 /dev/zero | tr '\\0' b; printf END",
                60,
            ))
            .unwrap();
        assert!(out.is_truncated());
        assert!(out.stdout.starts_with("aaaa"));
        assert!(out.stdout.ends_with("bbbbEND"), "the end is kept");
        assert!(out.stdout.contains("bytes in the middle dropped"));
        assert!(out.stdout.len() < MAX_OUTPUT + 200);
        assert!(out.success());
    }

    #[test]
    fn short_output_is_not_marked() {
        let out = SystemRunner::default()
            .run(&sh("printf hello", 60))
            .unwrap();
        assert_eq!(out.stdout, "hello");
        assert!(!out.is_truncated());
    }

    #[test]
    fn the_kept_parts_add_up_across_chunks() {
        let mut kept = Kept::default();
        let total = MAX_OUTPUT + 1000;
        let data: Vec<u8> = (0..total).map(|i| u8::try_from(i % 251).unwrap()).collect();
        for part in data.chunks(8192) {
            kept.push(part);
        }
        assert_eq!(kept.head.len() + kept.tail.len(), MAX_OUTPUT);
        assert_eq!(kept.dropped, 1000);
        assert_eq!(kept.head[..], data[..KEEP_HEAD]);
        assert_eq!(
            kept.tail.iter().copied().collect::<Vec<_>>(),
            data[total - (MAX_OUTPUT - KEEP_HEAD)..]
        );
    }
}
