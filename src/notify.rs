//! Notifications: Matrix first, then e-mail, then a file as last resort.
//! Without Matrix (V-302) e-mail is the first channel, and ntfy carries every
//! message that e-mail does not.
//!
//! Sending never fails: the result is the [`Channel`] that carried the
//! message. The Matrix API is called directly over HTTP
//! (`docs/proposals.md`, V-005); e-mail goes through the local `mail`
//! program.

use crate::config::Config;
use crate::error::{Error, Result};
use crate::exec::{Attempt, Command, Runner, retry};
use crate::fsutil;
use crate::log::Logger;
use serde_json::json;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Alerts this process has handed to a notifier (V-116): the safety net in
/// `cli::run` looks whether a failed job said anything.
static ALERTS_SENT: AtomicU32 = AtomicU32::new(0);

/// Of these, the ones no channel accepted: they wait in `undelivered/`.
static ALERTS_LOST: AtomicU32 = AtomicU32::new(0);

/// Failures this process ended with that are already alerted: the job's own
/// state says it is failing since an earlier run (V-159).
static KNOWN_FAILURES: AtomicU32 = AtomicU32::new(0);

/// How many alerts this process has sent so far (delivered or kept as
/// undelivered).
#[must_use]
pub fn alerts_sent() -> u32 {
    ALERTS_SENT.load(Ordering::Relaxed)
}

/// A job whose failure is not new says so here: its own state already holds
/// "failed" and an earlier run alerted, so the safety net of `cli::run` must
/// not repeat it on every run (V-159).
pub fn note_known_failure() {
    KNOWN_FAILURES.fetch_add(1, Ordering::Relaxed);
}

/// Alerts sent plus known failures noted: what the safety net compares.
#[must_use]
pub fn reports_made() -> u32 {
    alerts_sent().saturating_add(KNOWN_FAILURES.load(Ordering::Relaxed))
}

/// Like [`reports_made`], but only what somebody received (V-242): the
/// monitor stays silent about a failure only if it was really told.
#[must_use]
pub fn reports_received() -> u32 {
    reports_made().saturating_sub(ALERTS_LOST.load(Ordering::Relaxed))
}
use std::time::Duration;

/// Attempts per Matrix message and pause between them.
pub const MATRIX_ATTEMPTS: u32 = 3;
pub const MATRIX_PAUSE: Duration = Duration::from_secs(5);

/// Time limit of the local mailer.
const MAIL_TIMEOUT: Duration = Duration::from_mins(1);

const MAIL_FOOTER: &str = "(Sent by e-mail because the Matrix delivery failed.)";

/// Importance of a message; decides the Matrix room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Goes to the silent info room.
    Info,
    /// Goes to the alert room, with the reason why it cannot be less; from a
    /// nightly step into the report, unless something is down (V-234).
    Alert(Why),
    /// Goes to the room of the version watcher (`MATRIX_ROOM_VERSIONS`;
    /// the info room if none is set, V-229), never collected.
    Versions,
}

/// Why a message is an alert (V-235). Whatever fits none of these is an info
/// message or a line of the nightly report; what resolves itself goes through
/// [`crate::streak`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// A backup, a copy or a disk is not as it should be.
    DataAtRisk,
    /// Something people use does not run, or may not run.
    ServiceDown,
    /// Only the operator can go on; the command to start with.
    ActionNeeded(&'static str),
}

impl Level {
    /// Whether it is an alert, for whatever reason.
    #[must_use]
    pub fn is_alert(self) -> bool {
        matches!(self, Self::Alert(_))
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Alert(_) => "ALERT",
            Self::Versions => "VERSIONS",
        }
    }
}

/// Where a message ended up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Matrix,
    Mail,
    /// ntfy: the independent last stage (V-194), or the only channel that is
    /// set up (V-302).
    Push,
    /// Both channels accepted it (`notify_both`).
    Both,
    /// Collected in the nightly report instead of being sent.
    Nightly,
    /// Not delivered; saved as a file.
    None,
}

impl Channel {
    /// The word used in messages (`matrix`, `mail`, `both`, `nightly`,
    /// `none`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Matrix => "matrix",
            Self::Mail => "mail",
            Self::Push => "push",
            Self::Both => "both",
            Self::Nightly => "nightly",
            Self::None => "none",
        }
    }

    /// The channel in a sentence of `notify test` and `nightly-sample`.
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::Matrix => "Matrix",
            Self::Mail => "e-mail",
            Self::Push => "ntfy",
            other => other.as_str(),
        }
    }
}

/// HTTP access, replaceable in tests.
pub trait Http: Send + Sync {
    /// `PUT`s `body` as JSON with a bearer token and returns the HTTP
    /// status code, or a transport error text.
    ///
    /// # Errors
    /// Returns the transport error (no connection, timeout, TLS failure).
    fn put_json(&self, url: &str, bearer: &str, body: &str) -> std::result::Result<u16, String>;

    /// `POST`s `body` as plain text to an ntfy topic with its `priority`
    /// (`high`, `default`) and returns the HTTP status code. `bearer` may be
    /// empty (no token).
    ///
    /// # Errors
    /// Returns the transport error (no connection, timeout, TLS failure).
    fn post_text(
        &self,
        url: &str,
        bearer: &str,
        priority: &str,
        body: &str,
    ) -> std::result::Result<u16, String>;

    /// `GET`s `url` and returns the HTTP status code (the sign of life for an
    /// outside service, V-028).
    ///
    /// # Errors
    /// Returns the transport error (no connection, timeout, TLS failure).
    fn get(&self, url: &str) -> std::result::Result<u16, String>;
}

/// The real HTTP client (rustls with the `ring` provider).
pub struct UreqHttp {
    agent: ureq::Agent,
}

/// An HTTP agent with rustls (`ring` provider), a 5 s connect time and
/// `total` as the limit for a whole request.
#[must_use]
pub(crate) fn agent(total: Duration) -> ureq::Agent {
    // `ring::default_provider()` is deprecated only because it lacks
    // post-quantum key exchange, which ring cannot offer anyway; the
    // servers we talk to (our own Matrix server, GitHub) accept classical TLS.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(provider)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_global(Some(total))
        .http_status_as_error(false)
        .build()
        .into()
}

/// A request to an `https://` address stays encrypted: a redirect to plain
/// `http://` is refused (V-780). Who sets an `http://` address, such as that of
/// a server on this machine, keeps it.
pub(crate) fn stay_encrypted<B>(
    request: ureq::RequestBuilder<B>,
    url: &str,
) -> ureq::RequestBuilder<B> {
    let secure = url
        .get(..8)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"));
    request.config().https_only(secure).build()
}

/// The words for a failed request. The address of a refused redirect is left
/// out: it can hold what has to stay secret.
#[allow(clippy::needless_pass_by_value)] // for `map_err`
pub(crate) fn reason(error: ureq::Error) -> String {
    match error {
        ureq::Error::RequireHttpsOnly(_) => "redirect to plain http:// refused".to_owned(),
        other => other.to_string(),
    }
}

impl UreqHttp {
    /// A client with a 5 s connect and 20 s total timeout.
    #[must_use]
    pub fn new() -> Self {
        Self {
            agent: agent(Duration::from_secs(20)),
        }
    }
}

impl Default for UreqHttp {
    fn default() -> Self {
        Self::new()
    }
}

impl Http for UreqHttp {
    fn put_json(&self, url: &str, bearer: &str, body: &str) -> std::result::Result<u16, String> {
        stay_encrypted(self.agent.put(url), url)
            .header("Authorization", &format!("Bearer {bearer}"))
            .header("Content-Type", "application/json")
            .send(body)
            .map(|response| response.status().as_u16())
            .map_err(reason)
    }

    fn post_text(
        &self,
        url: &str,
        bearer: &str,
        priority: &str,
        body: &str,
    ) -> std::result::Result<u16, String> {
        let mut request = stay_encrypted(self.agent.post(url), url)
            .header("Priority", priority)
            .header("Content-Type", "text/plain; charset=utf-8");
        if !bearer.is_empty() {
            request = request.header("Authorization", &format!("Bearer {bearer}"));
        }
        request
            .send(body)
            .map(|response| response.status().as_u16())
            .map_err(reason)
    }

    fn get(&self, url: &str) -> std::result::Result<u16, String> {
        stay_encrypted(self.agent.get(url), url)
            .call()
            .map(|response| response.status().as_u16())
            .map_err(reason)
    }
}

/// The settings the notifier needs.
#[derive(Clone, Debug, Default)]
pub struct Settings {
    pub hostname: String,
    /// Empty: no e-mail.
    pub email: String,
    /// Empty: no Matrix (V-302); then the rooms and the token are empty too.
    pub matrix_url: String,
    pub room_info: String,
    pub room_alert: String,
    /// Empty: the version findings go to the info room.
    pub room_versions: String,
    pub matrix_token: String,
    /// Empty: no ntfy (V-194).
    pub ntfy_url: String,
    pub ntfy_token: String,
}

impl Settings {
    /// Reads the settings from a loaded configuration.
    ///
    /// # Errors
    /// Configuration error if a required setting is missing.
    pub fn from_config(config: &Config) -> Result<Self> {
        let get = |key: &str| {
            config
                .text(key)
                .map(str::to_owned)
                .ok_or_else(|| Error::config(format!("{key} is not set")))
        };
        // `Config::load` made sure that one channel is complete.
        let channel = |key: &str| config.text(key).unwrap_or_default().to_owned();
        Ok(Self {
            hostname: get("HOSTNAME")?,
            email: channel("EMAIL_ADDRESS"),
            matrix_url: channel("MATRIX_URL"),
            room_info: channel("MATRIX_ROOM_INFO"),
            room_alert: channel("MATRIX_ROOM_ALERT"),
            room_versions: config
                .text("MATRIX_ROOM_VERSIONS")
                .unwrap_or_default()
                .to_owned(),
            matrix_token: channel("MATRIX_TOKEN"),
            ntfy_url: channel("NTFY_URL"),
            ntfy_token: channel("NTFY_TOKEN"),
        })
    }

    fn has_matrix(&self) -> bool {
        !self.matrix_url.is_empty()
    }

    /// The channel a message takes while everything works.
    fn first_channel(&self) -> Channel {
        if self.has_matrix() {
            Channel::Matrix
        } else if self.email.is_empty() {
            Channel::Push
        } else {
            Channel::Mail
        }
    }
}

/// What checks need from the notifier; lets tests record messages.
pub trait Notify: Send + Sync {
    /// Sends a message (see [`Notifier::notify`]).
    fn notify(&self, level: Level, subject: &str, text: &str, html: Option<&str>) -> Channel;

    /// Tells the notifier that Matrix may be down (a service restoration
    /// failed): messages then go by e-mail only.
    fn set_matrix_stopped(&self, _stopped: bool) {}

    /// Sends a message that was kept as undelivered once more. A failure
    /// leaves nothing behind: the message is on file already (V-239).
    fn send_again(&self, level: Level, subject: &str, text: &str) -> Channel {
        self.notify(level, subject, text, None)
    }

    /// Hands a message that got out another way on to Matrix alone; `false`
    /// if Matrix does not take it.
    fn catch_up(&self, level: Level, subject: &str, text: &str) -> bool {
        self.notify(level, subject, text, None) != Channel::None
    }

    /// Announces on both channels at once, even during the nightly run.
    /// Tests record it as an info message.
    fn notify_both(&self, subject: &str, text: &str) -> Channel {
        self.notify(Level::Info, subject, text, None)
    }

    /// Sends a message at once, also an info message during the nightly
    /// run (which `notify` would collect for the nightly report). Used for
    /// the announcement before the restart of the night.
    fn notify_direct(
        &self,
        level: Level,
        subject: &str,
        text: &str,
        html: Option<&str>,
    ) -> Channel {
        self.notify(level, subject, text, html)
    }
}

impl Notify for Notifier<'_> {
    fn notify(&self, level: Level, subject: &str, text: &str, html: Option<&str>) -> Channel {
        Notifier::notify(self, level, subject, text, html)
    }

    fn set_matrix_stopped(&self, stopped: bool) {
        Notifier::set_matrix_stopped(self, stopped);
    }

    fn send_again(&self, level: Level, subject: &str, text: &str) -> Channel {
        Notifier::send_again(self, level, subject, text)
    }

    fn notify_both(&self, subject: &str, text: &str) -> Channel {
        Notifier::notify_both(self, subject, text)
    }

    fn catch_up(&self, level: Level, subject: &str, text: &str) -> bool {
        let _cleanup = crate::signals::CleanupGuard::begin();
        let number = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        let sent = self.send_matrix(level, subject, text, None, number);
        if sent {
            self.note(level, subject, Channel::Matrix);
        }
        sent
    }

    fn notify_direct(
        &self,
        level: Level,
        subject: &str,
        text: &str,
        html: Option<&str>,
    ) -> Channel {
        self.deliver(level, subject, text, html, false)
    }
}

/// A [`Notify`] for tests: records every message and answers with a fixed
/// channel.
#[derive(Debug)]
pub struct RecordingNotify {
    channel: Channel,
    sent: std::sync::Mutex<Vec<(Level, String, String)>>,
    matrix_stopped: AtomicBool,
    matrix_was_stopped: AtomicBool,
}

impl RecordingNotify {
    /// Records messages and reports them as delivered to `channel`.
    #[must_use]
    pub fn new(channel: Channel) -> Self {
        Self {
            channel,
            sent: std::sync::Mutex::default(),
            matrix_stopped: AtomicBool::new(false),
            matrix_was_stopped: AtomicBool::new(false),
        }
    }

    /// Whether the Matrix channel is reported as stopped right now.
    #[must_use]
    pub fn matrix_stopped(&self) -> bool {
        self.matrix_stopped.load(Ordering::Relaxed)
    }

    /// Whether the Matrix channel was reported as stopped at any time.
    #[must_use]
    pub fn matrix_was_stopped(&self) -> bool {
        self.matrix_was_stopped.load(Ordering::Relaxed)
    }

    /// All messages so far: level, subject, text.
    ///
    /// # Panics
    /// If another thread panicked while holding the list.
    #[must_use]
    pub fn sent(&self) -> Vec<(Level, String, String)> {
        self.sent.lock().unwrap().clone()
    }
}

impl Notify for RecordingNotify {
    fn notify(&self, level: Level, subject: &str, text: &str, _html: Option<&str>) -> Channel {
        self.sent
            .lock()
            .unwrap()
            .push((level, subject.to_owned(), text.to_owned()));
        self.channel
    }

    fn set_matrix_stopped(&self, stopped: bool) {
        self.matrix_stopped.store(stopped, Ordering::Relaxed);
        if stopped {
            self.matrix_was_stopped.store(true, Ordering::Relaxed);
        }
    }
}

type Sleep = Box<dyn Fn(Duration) + Send + Sync>;
type NightlySink = Box<dyn Fn(&str, &str) + Send + Sync>;
type AlertSink = Box<dyn Fn(&str, &str) -> bool + Send + Sync>;
type Journal = Box<dyn Fn(Level, &str, Channel) + Send + Sync>;

enum DampingAnswer {
    /// Sent not long ago; this many repeats so far.
    Suppress(u64),
    /// Goes out now; `suppressed` repeats happened since the last one.
    Send { key: String, suppressed: u64 },
}

impl Damping {
    fn key(subject: &str, text: &str) -> String {
        let headline = text
            .split("\nEvidence: ")
            .next()
            .and_then(|t| t.lines().next())
            .unwrap_or("");
        format!("{subject} | {headline}")
            .replace(['\t', '\n', '\r'], " ")
            .chars()
            .take(300)
            .collect()
    }

    fn read(&self) -> Vec<Damped> {
        std::fs::read_to_string(&self.file)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| {
                let mut f = line.split('\t');
                let (first, sent, suppressed, key) = (f.next()?, f.next()?, f.next()?, f.next()?);
                Some(Damped {
                    key: key.to_owned(),
                    first: first.parse().ok()?,
                    sent: sent.parse().ok()?,
                    suppressed: suppressed.parse().ok()?,
                })
            })
            .collect()
    }

    fn write(&self, entries: &[Damped]) {
        let mut body = String::new();
        for e in entries {
            let _ = writeln!(body, "{}\t{}\t{}\t{}", e.first, e.sent, e.suppressed, e.key);
        }
        if let Some(dir) = self.file.parent() {
            let _ = fsutil::create_private_dir(dir);
        }
        let _ = fsutil::write_atomic(&self.file, body.as_bytes(), 0o600);
    }

    fn check(&self, window: i64, subject: &str, text: &str) -> DampingAnswer {
        let key = Self::key(subject, text);
        let now = (self.now)();
        let mut entries = self.read();
        entries.retain(|e| crate::timefmt::within(e.sent, now, DAMPING_FORGET));
        if let Some(entry) = entries.iter_mut().find(|e| e.key == key)
            && crate::timefmt::within(entry.sent, now, window)
        {
            entry.suppressed += 1;
            let count = entry.suppressed;
            self.write(&entries);
            let list = self.file.with_file_name(SUPPRESSED_FILE);
            let held = std::fs::read_to_string(&list).unwrap_or_default();
            // The newest only: nobody may read the list for a long time.
            let skip = held.lines().count().saturating_sub(SUPPRESSED_LINES - 1);
            let mut held: String = held
                .lines()
                .skip(skip)
                .fold(String::new(), |mut all, line| {
                    let _ = writeln!(all, "{line}");
                    all
                });
            let _ = writeln!(held, "{subject}");
            let _ = fsutil::write_atomic(&list, held.as_bytes(), 0o600);
            return DampingAnswer::Suppress(count);
        }
        let suppressed = entries
            .iter()
            .find(|e| e.key == key)
            .map_or(0, |e| e.suppressed);
        DampingAnswer::Send { key, suppressed }
    }

    fn sent(&self, key: &str) {
        let now = (self.now)();
        let mut entries = self.read();
        entries.retain(|e| crate::timefmt::within(e.sent, now, DAMPING_FORGET));
        match entries.iter_mut().find(|e| e.key == key) {
            Some(entry) => {
                entry.sent = now;
                entry.suppressed = 0;
            }
            None => entries.push(Damped {
                key: key.to_owned(),
                first: now,
                sent: now,
                suppressed: 0,
            }),
        }
        self.write(&entries);
    }
}

/// Beside `undelivered/`: messages Matrix still has to get.
pub(crate) const MATRIX_LATER: &str = "matrix-later";

/// Sends notifications.
pub struct Notifier<'a> {
    settings: Settings,
    http: &'a dyn Http,
    runner: &'a dyn Runner,
    logger: &'a Logger,
    undelivered_dir: PathBuf,
    sleep: Sleep,
    counter: AtomicU32,
    matrix_stopped: AtomicBool,
    nightly_sink: Option<NightlySink>,
    alert_sink: Option<AlertSink>,
    damping: Option<Damping>,
    journal: Option<Journal>,
}

/// V-157, V-231: the same alert (subject and first line) is sent once in this
/// time; what repeats meanwhile is a line in the nightly report.
const DAMPING_WINDOW: i64 = 7 * 24 * 3600;
/// Data at risk and a service that is down repeat daily; a little less than a day, so
/// that the same step of the next night is never just too early.
const DAMPING_WINDOW_DATA: i64 = 20 * 3600;
/// An entry nobody repeated for this long is forgotten.
const DAMPING_FORGET: i64 = 14 * 24 * 3600;
/// Beside the damping file: subjects held back since the last nightly report.
pub(crate) const SUPPRESSED_FILE: &str = "alert-suppressed";
const SUPPRESSED_LINES: usize = 200;

/// How long the same alert stays quiet; `None`: never.
fn damping_window(why: Why, subject: &str) -> Option<i64> {
    const ALWAYS: [&str; 2] = ["AXIOM nightly run", "AXIOM test message"];
    if ALWAYS.iter().any(|p| subject.starts_with(p)) {
        return None;
    }
    Some(match why {
        Why::DataAtRisk | Why::ServiceDown => DAMPING_WINDOW_DATA,
        Why::ActionNeeded(_) => DAMPING_WINDOW,
    })
}

/// The alerts held back since the last call, as `a, b (3 times)`; the file is
/// gone afterwards.
#[must_use]
pub fn take_suppressed(paths: &crate::paths::Paths) -> String {
    let file = paths.state_dir().join(SUPPRESSED_FILE);
    let Ok(text) = std::fs::read_to_string(&file) else {
        return String::new();
    };
    let _ = std::fs::remove_file(&file);
    let mut seen: Vec<(&str, u32)> = Vec::new();
    for line in text.lines().filter(|l| !l.is_empty()) {
        match seen.iter_mut().find(|(s, _)| *s == line) {
            Some(item) => item.1 += 1,
            None => seen.push((line, 1)),
        }
    }
    seen.iter()
        .map(|(subject, times)| {
            if *times == 1 {
                (*subject).to_owned()
            } else {
                format!("{subject} ({times} times)")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

struct Damping {
    file: PathBuf,
    now: Box<dyn Fn() -> i64 + Send + Sync>,
}

/// One line of the damping file: key, first seen, last sent, suppressed since.
struct Damped {
    key: String,
    first: i64,
    sent: i64,
    suppressed: u64,
}

impl<'a> Notifier<'a> {
    /// Creates a notifier. `undelivered_dir` receives messages that no
    /// channel accepted.
    #[must_use]
    pub fn new(
        settings: Settings,
        http: &'a dyn Http,
        runner: &'a dyn Runner,
        logger: &'a Logger,
        undelivered_dir: PathBuf,
    ) -> Self {
        Self {
            settings,
            http,
            runner,
            logger,
            undelivered_dir,
            sleep: Box::new(std::thread::sleep),
            counter: AtomicU32::new(0),
            matrix_stopped: AtomicBool::new(false),
            nightly_sink: None,
            alert_sink: None,
            damping: None,
            journal: None,
        }
    }

    /// `journal` hears of every delivered message (V-232).
    #[must_use]
    pub fn with_journal(
        mut self,
        journal: impl Fn(Level, &str, Channel) + Send + Sync + 'static,
    ) -> Self {
        self.journal = Some(Box::new(journal));
        self
    }

    fn note(&self, level: Level, subject: &str, channel: Channel) -> Channel {
        if channel != Channel::None
            && let Some(journal) = &self.journal
        {
            journal(level, subject, channel);
        }
        channel
    }

    /// Alerts with the same subject and first line go out once a week, those
    /// about data once a day;
    /// `file` keeps the count between runs, `now` is the clock (V-157).
    #[must_use]
    pub fn with_damping(
        mut self,
        file: PathBuf,
        now: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Self {
        self.damping = Some(Damping {
            file,
            now: Box::new(now),
        });
        self
    }

    /// Replaces the sleep between Matrix attempts (tests).
    #[must_use]
    pub fn with_sleep(mut self, sleep: impl Fn(Duration) + Send + Sync + 'static) -> Self {
        self.sleep = Box::new(sleep);
        self
    }

    /// During the nightly run, info messages are handed to `sink` (subject,
    /// text) instead of being sent.
    #[must_use]
    pub fn with_nightly_sink(mut self, sink: impl Fn(&str, &str) + Send + Sync + 'static) -> Self {
        self.nightly_sink = Some(Box::new(sink));
        self
    }

    /// In a nightly step, alerts are handed to `sink` for the report (V-234);
    /// its answer `false` means it could not keep them. A service that is
    /// down and `notify_direct` still go out at once.
    #[must_use]
    pub fn with_alert_sink(
        mut self,
        sink: impl Fn(&str, &str) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.alert_sink = Some(Box::new(sink));
        self
    }

    /// Tells the notifier that AXIOM stopped the Matrix stack itself: mail
    /// is used at once, without waiting and without a warning.
    pub fn set_matrix_stopped(&self, stopped: bool) {
        self.matrix_stopped.store(stopped, Ordering::Relaxed);
    }

    /// The channel a message takes while everything works (V-302).
    #[must_use]
    pub fn first_channel(&self) -> Channel {
        self.settings.first_channel()
    }

    /// Sends a message: Matrix, else e-mail, else a file. Never fails.
    pub fn notify(&self, level: Level, subject: &str, text: &str, html: Option<&str>) -> Channel {
        // A message about an interruption must still go out.
        let _cleanup = crate::signals::CleanupGuard::begin();
        self.deliver(level, subject, text, html, true)
    }

    /// `notify`; `collect` says whether an info message may go to the
    /// nightly report instead of being sent.
    fn deliver(
        &self,
        level: Level,
        subject: &str,
        text: &str,
        html: Option<&str>,
        collect: bool,
    ) -> Channel {
        let subject = self.clean_subject(subject);
        let text = self.logger.redactor().apply(text);
        let html = html.map(|h| self.logger.redactor().apply(h));
        // V-160: what fails because the operator stopped the run is an
        // interruption with a state, not a fault.
        let (subject, text, html) = match crate::signals::pending() {
            Some(signal) if level.is_alert() => (
                if subject.contains(" failed") {
                    subject.replacen(" failed", " interrupted", 1)
                } else {
                    format!("{subject} (interrupted)")
                },
                format!(
                    "Stopped by {}; the state at this point: {text}",
                    crate::signals::name(signal)
                ),
                None,
            ),
            _ => (subject, text, html),
        };
        if collect
            && level == Level::Info
            && let Some(sink) = &self.nightly_sink
        {
            sink(&subject, &text);
            return Channel::Nightly;
        }
        if level.is_alert() {
            ALERTS_SENT.fetch_add(1, Ordering::Relaxed);
        }
        let mut text = text;
        if let Level::Alert(Why::ActionNeeded(command)) = level
            && !text.contains(command)
        {
            let _ = write!(text, "\n\nTo do: {command}");
        }
        let mut damped_key = None;
        // The monitor has its own damping (threshold, reminder interval).
        if let Level::Alert(why) = level
            && !subject.starts_with("Monitoring:")
            && let Some(damping) = &self.damping
            && let Some(window) = damping_window(why, &subject)
        {
            match damping.check(window, &subject, &text) {
                DampingAnswer::Suppress(count) => {
                    self.logger.info(&format!(
                        "Alert \"{subject}\" was sent a short time ago; not repeated ({count} suppressed), the nightly report names it."
                    ));
                    return Channel::Nightly;
                }
                DampingAnswer::Send { key, suppressed } => {
                    if suppressed > 0 {
                        let _ = write!(
                            text,
                            "\n\n(The same alert was suppressed {suppressed} times since it was last sent.)"
                        );
                    }
                    damped_key = Some(key);
                }
            }
        }
        if collect
            && let Level::Alert(why) = level
            && why != Why::ServiceDown
            && let Some(sink) = &self.alert_sink
            && sink(&subject, &text)
        {
            if let (Some(damping), Some(key)) = (&self.damping, damped_key) {
                damping.sent(&key);
            }
            return Channel::Nightly;
        }
        let number = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        let channel = self.send_everywhere(level, &subject, &text, html.as_deref(), number);
        if channel == Channel::None {
            self.keep_undelivered(level, &subject, &text, number);
            if level.is_alert() {
                ALERTS_LOST.fetch_add(1, Ordering::Relaxed);
            }
        }
        // Only an alert somebody received starts the silence.
        if channel != Channel::None
            && let (Some(damping), Some(key)) = (&self.damping, damped_key)
        {
            damping.sent(&key);
        }
        self.note(level, &subject, channel)
    }

    /// See [`Notify::send_again`]. No damping, no nightly report: the text
    /// was meant to go out long ago.
    fn send_again(&self, level: Level, subject: &str, text: &str) -> Channel {
        let _cleanup = crate::signals::CleanupGuard::begin();
        let subject = self.clean_subject(subject);
        let text = self.logger.redactor().apply(text);
        let number = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        let channel = self.send_everywhere(level, &subject, &text, None, number);
        self.note(level, &subject, channel)
    }

    /// Every channel in turn; `None` if none accepted the message.
    fn send_everywhere(
        &self,
        level: Level,
        subject: &str,
        text: &str,
        html: Option<&str>,
        number: u32,
    ) -> Channel {
        let matrix = self.settings.has_matrix();
        // Without Matrix nothing failed that the mail would have to explain.
        let matrix_stopped = !matrix || self.matrix_stopped.load(Ordering::Relaxed);
        if !matrix_stopped && self.send_matrix(level, subject, text, html, number) {
            return Channel::Matrix;
        }
        let body = if matrix_stopped {
            text.to_owned()
        } else {
            format!("{text}\n\n{MAIL_FOOTER}")
        };
        let mail = self.send_mail(level, subject, &body);
        // V-194, V-242: `mail` only says that the local mail server took the
        // message, and that hangs on the same server as Matrix. An alert goes
        // to the independent push stage as well; twice is better than never.
        // Without Matrix it also carries what the mail did not (V-302).
        let push = (level.is_alert() || (!matrix && !mail)) && self.send_push(level, subject, text);
        if matrix && (mail || push) {
            self.keep_for_matrix(level, subject, text, number, mail);
        }
        if mail {
            Channel::Mail
        } else if push {
            Channel::Push
        } else {
            Channel::None
        }
    }

    fn send_push(&self, level: Level, subject: &str, text: &str) -> bool {
        let url = &self.settings.ntfy_url;
        if url.is_empty() {
            return false;
        }
        let body = format!("[axiom {}] {subject}\n\n{text}", self.settings.hostname);
        let priority = if level.is_alert() { "high" } else { "default" };
        let token = &self.settings.ntfy_token;
        match self.http.post_text(url, token, priority, &body) {
            Ok(status) if (200..300).contains(&status) => true,
            Ok(status) => {
                self.logger.warn(&format!(
                    "The push service rejected the message (HTTP {status})."
                ));
                false
            }
            Err(err) => {
                self.logger
                    .warn(&format!("The push service is not reachable: {err}"));
                false
            }
        }
    }

    /// Announces on both channels at once (Matrix info room and e-mail;
    /// without Matrix ntfy and e-mail), even during the nightly run. Succeeds
    /// if at least one accepts.
    pub fn notify_both(&self, subject: &str, text: &str) -> Channel {
        let subject = self.clean_subject(subject);
        let text = self.logger.redactor().apply(text);
        let number = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        let (first, other) = if self.settings.has_matrix() {
            let sent = self.send_matrix(Level::Info, &subject, &text, None, number);
            if !sent {
                self.logger
                    .warn("The announcement could not be delivered via Matrix.");
            }
            (sent, Channel::Matrix)
        } else {
            (self.send_push(Level::Info, &subject, &text), Channel::Push)
        };
        let mail = self.send_mail(Level::Info, &subject, &text);
        if !mail && !self.settings.email.is_empty() {
            self.logger
                .warn("The announcement could not be delivered by e-mail.");
        }
        if mail && !first && self.settings.has_matrix() {
            self.keep_for_matrix(Level::Info, &subject, &text, number, true);
        }
        let channel = match (first, mail) {
            (true, true) => Channel::Both,
            (true, false) => other,
            (false, true) => Channel::Mail,
            (false, false) => {
                self.keep_undelivered(Level::Info, &subject, &text, number);
                Channel::None
            }
        };
        self.note(Level::Info, &subject, channel)
    }

    fn clean_subject(&self, subject: &str) -> String {
        self.logger
            .redactor()
            .apply(&subject.replace(['\r', '\n'], " "))
    }

    fn send_matrix(
        &self,
        level: Level,
        subject: &str,
        text: &str,
        html: Option<&str>,
        number: u32,
    ) -> bool {
        let token = &self.settings.matrix_token;
        if token.is_empty() || !token.chars().all(is_token_char) {
            self.logger
                .warn("MATRIX_TOKEN contains unsupported characters.");
            return false;
        }
        let room = match level {
            Level::Info => &self.settings.room_info,
            Level::Alert(_) => &self.settings.room_alert,
            Level::Versions if self.settings.room_versions.is_empty() => &self.settings.room_info,
            Level::Versions => &self.settings.room_versions,
        };
        // The same transaction id on every attempt: a lost reply must not
        // produce a duplicate message.
        let transaction = format!("axiom-{}-{number}", self.logger.run_id());
        let url = format!(
            "{}/_matrix/client/v3/rooms/{}/send/m.room.message/{}",
            self.settings.matrix_url.trim_end_matches('/'),
            percent_encode(room),
            percent_encode(&transaction),
        );
        let body = matrix_body(subject, text, html);
        retry(
            MATRIX_ATTEMPTS,
            MATRIX_PAUSE,
            |pause| (self.sleep)(pause),
            |attempt| match self.http.put_json(&url, token, &body) {
                Ok(200) => Attempt::Done(true),
                Ok(status) if status == 429 || (500..600).contains(&status) => {
                    self.logger.debug(&format!(
                        "Matrix answered HTTP {status} (attempt {attempt} of {MATRIX_ATTEMPTS})."
                    ));
                    Attempt::Retry(false)
                }
                Ok(status) => {
                    self.logger
                        .warn(&format!("Matrix rejected the message (HTTP {status})."));
                    Attempt::Abort(false)
                }
                Err(err) => {
                    self.logger.debug(&format!(
                        "Matrix is not reachable: {err} (attempt {attempt} of {MATRIX_ATTEMPTS})."
                    ));
                    Attempt::Retry(false)
                }
            },
        )
    }

    fn send_mail(&self, level: Level, subject: &str, body: &str) -> bool {
        if self.settings.email.is_empty() {
            return false;
        }
        let full_subject = format!(
            "[axiom {}] {}: {subject}",
            self.settings.hostname,
            level.label()
        );
        let command = Command::new(
            "mail",
            &["-s", &full_subject, &self.settings.email],
            MAIL_TIMEOUT,
        )
        .stdin(body);
        match self.runner.run(&command) {
            Ok(output) if output.success() => true,
            Ok(output) => {
                self.logger.warn(&format!(
                    "The mailer failed (status {}).",
                    output
                        .code()
                        .map_or_else(|| "unknown".to_owned(), |c| c.to_string())
                ));
                false
            }
            Err(err) => {
                self.logger
                    .warn(&format!("The mailer could not run: {err}"));
                false
            }
        }
    }

    /// A message that got out without Matrix is handed on to Matrix later,
    /// with the time it was sent (the monitor, when Matrix is back).
    fn keep_for_matrix(&self, level: Level, subject: &str, text: &str, number: u32, mail: bool) {
        let folder = self.undelivered_dir.with_file_name(MATRIX_LATER);
        let name = format!("{}-{number}.txt", self.logger.run_id());
        let content = format!(
            "{}: {subject}\n\n{text}\n\n(Sent {} at {}, because Matrix could not be reached then.)\n",
            level.label(),
            if mail {
                "by e-mail"
            } else {
                "as a push message"
            },
            jiff::Timestamp::now()
                .to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime("%Y-%m-%d %H:%M")
        );
        let saved = fsutil::create_private_dir(&folder)
            .and_then(|()| fsutil::write_atomic(&folder.join(name), content.as_bytes(), 0o600));
        if let Err(error) = saved {
            self.logger.warn(&format!(
                "The message \"{subject}\" cannot be kept for Matrix: {error}"
            ));
        }
    }

    fn keep_undelivered(&self, level: Level, subject: &str, text: &str, number: u32) {
        let name = format!("{}-{number}.txt", self.logger.run_id());
        let content = format!("{}: {subject}\n\n{text}\n", level.label());
        let saved = fsutil::create_private_dir(&self.undelivered_dir).and_then(|()| {
            fsutil::write_atomic(&self.undelivered_dir.join(&name), content.as_bytes(), 0o600)
        });
        match saved {
            Ok(()) => self.logger.error(&format!(
                "The notification \"{subject}\" could not be delivered; it is saved in {}/{name}.",
                self.undelivered_dir.display()
            )),
            Err(err) => self.logger.error(&format!(
                "The notification \"{subject}\" could not be delivered or saved: {err}"
            )),
        }
    }
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '~' | '+' | '/' | '=' | '-')
}

/// The JSON payload of a Matrix text message.
fn matrix_body(subject: &str, text: &str, html: Option<&str>) -> String {
    let formatted = html.map_or_else(
        || {
            format!(
                "<b>{}</b><br/>{}",
                escape_html(subject),
                escape_html(text).replace('\n', "<br/>")
            )
        },
        str::to_owned,
    );
    // Keys in alphabetical order: `serde_json` keeps the written order
    // (`preserve_order`, needed by the history display), and the body stays
    // byte-identical to the one sent before.
    json!({
        "body": format!("{subject}\n{text}"),
        "format": "org.matrix.custom.html",
        "formatted_body": formatted,
        "msgtype": "m.text",
    })
    .to_string()
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            other => out.push(other),
        }
    }
    out
}

/// Percent-encodes everything except unreserved characters.
fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests;
