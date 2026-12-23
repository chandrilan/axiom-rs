use super::*;
use crate::exec::{FakeRunner, Output};
use crate::log::memory::Buffer;
use crate::log::{RunId, Verbosity};
use crate::redact::Redactor;
use std::collections::VecDeque;
use std::sync::Mutex;

#[derive(Default)]
struct FakeHttp {
    replies: Mutex<VecDeque<std::result::Result<u16, String>>>,
    requests: Mutex<Vec<(String, String, String)>>,
    pushes: Mutex<Vec<(String, String, String)>>,
    priorities: Mutex<Vec<String>>,
    push_reply: Mutex<Option<std::result::Result<u16, String>>>,
}

impl FakeHttp {
    fn with(replies: Vec<std::result::Result<u16, String>>) -> Self {
        Self {
            replies: Mutex::new(replies.into()),
            requests: Mutex::default(),
            pushes: Mutex::default(),
            priorities: Mutex::default(),
            push_reply: Mutex::default(),
        }
    }
}

impl Http for FakeHttp {
    fn put_json(&self, url: &str, bearer: &str, body: &str) -> std::result::Result<u16, String> {
        self.requests
            .lock()
            .unwrap()
            .push((url.to_owned(), bearer.to_owned(), body.to_owned()));
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Err("no reply scripted".to_owned()))
    }

    fn post_text(
        &self,
        url: &str,
        bearer: &str,
        priority: &str,
        body: &str,
    ) -> std::result::Result<u16, String> {
        self.priorities.lock().unwrap().push(priority.to_owned());
        self.pushes
            .lock()
            .unwrap()
            .push((url.to_owned(), bearer.to_owned(), body.to_owned()));
        self.push_reply
            .lock()
            .unwrap()
            .clone()
            .unwrap_or(Err("no push scripted".to_owned()))
    }

    fn get(&self, _: &str) -> std::result::Result<u16, String> {
        Err("no reply scripted".to_owned())
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    logger: Logger,
    stderr: Buffer,
    http: FakeHttp,
    runner: FakeRunner,
}

fn fixture(http: FakeHttp) -> Fixture {
    let stderr = Buffer::default();
    let redactor = Redactor::new();
    redactor.register("syt_secret_token");
    let logger = Logger::new(
        RunId::from_string("20261210T030000-7".to_owned()),
        redactor,
        Verbosity::default(),
        None,
        Box::new(stderr.clone()),
        Box::new(|| "2026-12-10T03:00:00+01:00[Europe/Berlin]".parse().unwrap()),
    );
    Fixture {
        dir: tempfile::tempdir().unwrap(),
        logger,
        stderr,
        http,
        runner: FakeRunner::new(),
    }
}

fn settings() -> Settings {
    Settings {
        hostname: "server".to_owned(),
        email: "admin@example.org".to_owned(),
        matrix_url: "https://matrix.example.org/".to_owned(),
        room_info: "!info:example.org".to_owned(),
        room_alert: "!alert:example.org".to_owned(),
        room_versions: String::new(),
        matrix_token: "syt_secret_token".to_owned(),
        ntfy_url: String::new(),
        ntfy_token: String::new(),
    }
}

fn notifier(f: &Fixture) -> Notifier<'_> {
    Notifier::new(
        settings(),
        &f.http,
        &f.runner,
        &f.logger,
        f.dir.path().join("undelivered"),
    )
    .with_sleep(|_| {})
}

#[test]
fn matrix_success_sends_one_request_with_the_documented_shape() {
    let f = fixture(FakeHttp::with(vec![Ok(200)]));
    let channel = notifier(&f).notify(
        Level::Alert(Why::DataAtRisk),
        "Backup failed",
        "See the log.\nLine 2",
        None,
    );
    assert_eq!(channel, Channel::Matrix);
    let requests = f.http.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let (url, bearer, body) = &requests[0];
    assert_eq!(
        url,
        "https://matrix.example.org/_matrix/client/v3/rooms/%21alert%3Aexample.org/send/m.room.message/axiom-20261210T030000-7-1"
    );
    assert_eq!(bearer, "syt_secret_token");
    insta::assert_snapshot!("matrix_body_alert", body);
    assert!(f.runner.calls().is_empty(), "no mail when Matrix works");
}

#[test]
fn info_goes_to_the_info_room() {
    let f = fixture(FakeHttp::with(vec![Ok(200)]));
    notifier(&f).notify(Level::Info, "Done", "ok", None);
    assert!(
        f.http.requests.lock().unwrap()[0]
            .0
            .contains("%21info%3Aexample.org")
    );
}

#[test]
fn custom_html_replaces_the_generated_one() {
    let body = matrix_body("S", "t", Some("<i>x</i>"));
    assert!(body.contains(r#""formatted_body":"<i>x</i>""#));
    let body = matrix_body("a<b", "x & y", None);
    assert!(body.contains("<b>a&lt;b</b><br/>x &amp; y"));
}

#[test]
fn transient_errors_are_retried_with_the_same_transaction_id() {
    let f = fixture(FakeHttp::with(vec![
        Err("timeout".to_owned()),
        Ok(503),
        Ok(200),
    ]));
    let sleeps = Mutex::new(Vec::new());
    let n = Notifier::new(
        settings(),
        &f.http,
        &f.runner,
        &f.logger,
        f.dir.path().join("undelivered"),
    )
    .with_sleep({
        let sleeps = std::sync::Arc::new(sleeps);
        let inner = std::sync::Arc::clone(&sleeps);
        move |d| inner.lock().unwrap().push(d)
    });
    assert_eq!(n.notify(Level::Info, "s", "t", None), Channel::Matrix);
    let requests = f.http.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert!(
        requests.iter().all(|r| r.0 == requests[0].0),
        "same transaction id"
    );
}

#[test]
fn http_429_is_transient_and_other_codes_are_final() {
    let f = fixture(FakeHttp::with(vec![Ok(429), Ok(200)]));
    assert_eq!(
        notifier(&f).notify(Level::Info, "s", "t", None),
        Channel::Matrix
    );

    let f = fixture(FakeHttp::with(vec![Ok(403)]));
    f.runner.push(Output::exited(0, "", ""));
    assert_eq!(
        notifier(&f).notify(Level::Info, "s", "t", None),
        Channel::Mail
    );
    assert_eq!(
        f.http.requests.lock().unwrap().len(),
        1,
        "no retry after a rejection"
    );
    assert!(
        f.stderr
            .text()
            .contains("Matrix rejected the message (HTTP 403).")
    );
}

#[test]
fn after_three_failed_attempts_mail_takes_over() {
    let f = fixture(FakeHttp::with(vec![
        Ok(500),
        Ok(502),
        Err("down".to_owned()),
    ]));
    f.runner.push(Output::exited(0, "", ""));
    assert_eq!(
        notifier(&f).notify(Level::Alert(Why::DataAtRisk), "Disk full", "details", None),
        Channel::Mail
    );
    assert_eq!(f.http.requests.lock().unwrap().len(), 3);
    let calls = f.runner.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].program, "mail");
    assert_eq!(
        calls[0].args,
        ["-s", "[axiom server] ALERT: Disk full", "admin@example.org"]
    );
    let stdin = String::from_utf8(calls[0].stdin.clone().unwrap()).unwrap();
    insta::assert_snapshot!("mail_body_after_matrix_failure", stdin);
}

#[test]
fn when_axiom_stopped_matrix_mail_is_used_at_once_without_footer() {
    let f = fixture(FakeHttp::default());
    f.runner.push(Output::exited(0, "", ""));
    let n = notifier(&f);
    n.set_matrix_stopped(true);
    assert_eq!(
        n.notify(Level::Info, "Maintenance", "text", None),
        Channel::Mail
    );
    assert!(f.http.requests.lock().unwrap().is_empty());
    let stdin = String::from_utf8(f.runner.calls()[0].stdin.clone().unwrap()).unwrap();
    assert_eq!(stdin, "text");
    assert_eq!(f.stderr.text(), "", "no warning");
}

fn push_notifier(f: &Fixture) -> Notifier<'_> {
    let mut settings = settings();
    settings.ntfy_url = "https://ntfy.example.org/axiom".to_owned();
    settings.ntfy_token = "tk_push".to_owned();
    Notifier::new(
        settings,
        &f.http,
        &f.runner,
        &f.logger,
        f.dir.path().join("undelivered"),
    )
}

#[test]
fn an_alert_that_matrix_and_mail_both_missed_goes_to_the_push_stage() {
    // V-194: Matrix and mail hang on the same server.
    let f = fixture(FakeHttp::with(vec![Ok(404)]));
    *f.http.push_reply.lock().unwrap() = Some(Ok(200));
    f.runner.push(Output::exited(1, "", ""));
    let n = push_notifier(&f);
    assert_eq!(
        n.notify(Level::Alert(Why::DataAtRisk), "Disk full", "details", None),
        Channel::Push
    );
    let pushes = f.http.pushes.lock().unwrap();
    assert_eq!(pushes.len(), 1);
    assert_eq!(pushes[0].0, "https://ntfy.example.org/axiom");
    assert_eq!(pushes[0].1, "tk_push");
    assert_eq!(pushes[0].2, "[axiom server] Disk full\n\ndetails");
    assert!(!f.dir.path().join("undelivered").exists());
}

#[test]
fn an_info_message_never_uses_the_push_stage_and_a_failed_push_is_saved() {
    let f = fixture(FakeHttp::with(vec![Ok(404), Ok(404)]));
    *f.http.push_reply.lock().unwrap() = Some(Ok(503));
    f.runner.push(Output::exited(1, "", ""));
    f.runner.push(Output::exited(1, "", ""));
    let n = push_notifier(&f);
    assert_eq!(n.notify(Level::Info, "Hello", "text", None), Channel::None);
    assert!(f.http.pushes.lock().unwrap().is_empty());
    assert_eq!(
        n.notify(Level::Alert(Why::DataAtRisk), "Disk full", "details", None),
        Channel::None
    );
    assert_eq!(f.http.pushes.lock().unwrap().len(), 1);
    assert!(f.dir.path().join("undelivered").exists());
}

#[test]
fn when_nothing_works_the_message_is_saved_and_an_error_is_logged() {
    let f = fixture(FakeHttp::with(vec![Ok(404)]));
    f.runner.push(Output::exited(1, "", ""));
    let channel = notifier(&f).notify(
        Level::Alert(Why::DataAtRisk),
        "Lost\nsubject",
        "body text",
        None,
    );
    assert_eq!(channel, Channel::None);
    let file = f.dir.path().join("undelivered/20261210T030000-7-1.txt");
    assert_eq!(
        std::fs::read_to_string(file).unwrap(),
        "ALERT: Lost subject\n\nbody text\n"
    );
    assert!(f.stderr.text().contains("ERROR"));
}

#[test]
fn secrets_never_leave_in_subject_text_or_html() {
    let f = fixture(FakeHttp::with(vec![Ok(200)]));
    notifier(&f).notify(
        Level::Info,
        "token syt_secret_token",
        "text syt_secret_token",
        Some("<b>syt_secret_token</b>"),
    );
    let body = f.http.requests.lock().unwrap()[0].2.clone();
    assert!(!body.contains("syt_secret_token"));
    assert!(body.contains("[REDACTED]"));
}

#[test]
fn a_token_with_unsupported_characters_is_never_sent() {
    let f = fixture(FakeHttp::default());
    f.runner.push(Output::exited(0, "", ""));
    let mut bad = settings();
    bad.matrix_token = "tok en\nx".to_owned();
    let n = Notifier::new(bad, &f.http, &f.runner, &f.logger, f.dir.path().join("u"));
    assert_eq!(n.notify(Level::Info, "s", "t", None), Channel::Mail);
    assert!(f.http.requests.lock().unwrap().is_empty());
    assert!(
        f.stderr
            .text()
            .contains("MATRIX_TOKEN contains unsupported characters.")
    );
}

#[test]
fn nightly_collects_info_but_alerts_go_out_immediately() {
    let f = fixture(FakeHttp::with(vec![Ok(200)]));
    let collected = std::sync::Arc::new(Mutex::new(Vec::new()));
    let sink = std::sync::Arc::clone(&collected);
    let n = notifier(&f).with_nightly_sink(move |s, t| {
        sink.lock().unwrap().push((s.to_owned(), t.to_owned()));
    });
    assert_eq!(
        n.notify(Level::Info, "Update done", "3 packages", None),
        Channel::Nightly
    );
    assert!(f.http.requests.lock().unwrap().is_empty());
    assert_eq!(collected.lock().unwrap().len(), 1);
    assert_eq!(
        n.notify(Level::Alert(Why::DataAtRisk), "Broken", "x", None),
        Channel::Matrix
    );
}

#[test]
fn the_same_alert_goes_out_once_a_week_and_the_next_one_tells_the_count() {
    // V-157 (4): "offsite transfer refused" came six times in two hours.
    let f = fixture(FakeHttp::with(vec![Ok(200), Ok(200), Ok(200)]));
    let clock = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(1_000_000));
    let now = std::sync::Arc::clone(&clock);
    let n = notifier(&f).with_damping(f.dir.path().join("state/alert-damping"), move || {
        now.load(Ordering::Relaxed)
    });
    let text = "refused: /srv/export/x is missing";
    assert_eq!(
        n.notify(
            Level::Alert(Why::ActionNeeded("axiom offsite check")),
            "AXIOM offsite refused",
            text,
            None
        ),
        Channel::Matrix
    );
    for minutes in [5, 65, 125] {
        clock.store(1_000_000 + minutes * 60, Ordering::Relaxed);
        assert_ne!(
            n.notify(
                Level::Alert(Why::ActionNeeded("axiom offsite check")),
                "AXIOM offsite refused",
                text,
                None
            ),
            Channel::None,
            "counts as delivered"
        );
    }
    assert_eq!(f.http.requests.lock().unwrap().len(), 1, "one message");
    // Another cause under the same subject is not hidden.
    assert_eq!(
        n.notify(
            Level::Alert(Why::ActionNeeded("axiom offsite check")),
            "AXIOM offsite refused",
            "refused: disk full",
            None
        ),
        Channel::Matrix
    );
    // A week later the alert comes again and says how often it was held back.
    clock.store(1_000_000 + 169 * 3600, Ordering::Relaxed);
    assert_eq!(
        n.notify(
            Level::Alert(Why::ActionNeeded("axiom offsite check")),
            "AXIOM offsite refused",
            text,
            None
        ),
        Channel::Matrix
    );
    let requests = f.http.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert!(
        requests[2].2.contains("suppressed 3 times"),
        "{}",
        requests[2].2
    );
}

#[test]
fn an_alert_nobody_received_does_not_start_the_day_of_silence() {
    let f = fixture(FakeHttp::with(vec![]));
    f.runner.push(Output::exited(1, "", "no mail"));
    let n = notifier(&f).with_damping(f.dir.path().join("alert-damping"), || 1_000_000);
    assert_eq!(
        n.notify(Level::Alert(Why::DataAtRisk), "Broken", "x", None),
        Channel::None
    );
    assert!(
        !f.dir.path().join("alert-damping").exists()
            || std::fs::read_to_string(f.dir.path().join("alert-damping"))
                .unwrap()
                .is_empty()
    );
}

#[test]
fn an_alert_after_a_stop_signal_says_interrupted_and_names_the_state() {
    // V-160: the operator's Ctrl-C is no "failed".
    let f = fixture(FakeHttp::with(vec![Ok(200), Ok(200)]));
    let n = notifier(&f);
    {
        let _stop = crate::signals::pretend_stop(2);
        n.notify(
            Level::Alert(Why::DataAtRisk),
            "AXIOM Nextcloud app update failed",
            "The apps may be half updated.",
            None,
        );
    }
    n.notify(
        Level::Alert(Why::DataAtRisk),
        "AXIOM Nextcloud app update failed",
        "x",
        None,
    );
    let requests = f.http.requests.lock().unwrap();
    assert!(
        requests[0].2.contains("app update interrupted"),
        "{}",
        requests[0].2
    );
    assert!(
        requests[0].2.contains("Stopped by SIGINT"),
        "{}",
        requests[0].2
    );
    assert!(
        requests[1].2.contains("app update failed"),
        "{}",
        requests[1].2
    );
}

#[test]
fn notify_both_uses_both_channels_even_during_the_nightly_run() {
    let f = fixture(FakeHttp::with(vec![Ok(200)]));
    f.runner.push(Output::exited(0, "", ""));
    let n = notifier(&f).with_nightly_sink(|_, _| panic!("must not be collected"));
    assert_eq!(n.notify_both("Maintenance starts", "text"), Channel::Both);
    assert_eq!(
        f.runner.calls()[0].args[1],
        "[axiom server] INFO: Maintenance starts"
    );
}

#[test]
fn notify_both_succeeds_with_one_channel_and_warns_about_the_other() {
    let f = fixture(FakeHttp::with(vec![Ok(403)]));
    f.runner.push(Output::exited(0, "", ""));
    assert_eq!(notifier(&f).notify_both("s", "t"), Channel::Mail);
    assert!(f.stderr.text().contains("via Matrix"));

    let f = fixture(FakeHttp::with(vec![Ok(403)]));
    f.runner.push(Output::exited(1, "", ""));
    assert_eq!(notifier(&f).notify_both("s", "t"), Channel::None);
    let file = f.dir.path().join("undelivered/20261210T030000-7-1.txt");
    assert!(
        std::fs::read_to_string(file)
            .unwrap()
            .starts_with("INFO: s")
    );
}

#[test]
fn a_missing_mailer_counts_as_a_failed_channel() {
    let f = fixture(FakeHttp::with(vec![Ok(404)]));
    f.runner.push_error("cannot start mail: not found");
    assert_eq!(
        notifier(&f).notify(Level::Info, "s", "t", None),
        Channel::None
    );
}

#[test]
fn percent_encoding_keeps_only_unreserved_characters() {
    assert_eq!(percent_encode("!a:b.c-d_e~f"), "%21a%3Ab.c-d_e~f");
}

#[test]
fn settings_come_from_the_configuration() {
    let local: toml::Table = r#"
CONFIG_VERSION = 1
ROLES = ["service-node"]
HOSTNAME = "server.example.org"
EMAIL_ADDRESS = "admin@example.org"
MATRIX_URL = "https://matrix.example.org"
MATRIX_ROOM_INFO = "!i:example.org"
MATRIX_ROOM_ALERT = "!a:example.org"
BORG_REPO = "/b"
"#
    .parse()
    .unwrap();
    let secret: toml::Table = "BORG_PASSPHRASE = \"passphrase-1\"\nMATRIX_TOKEN = \"tok-123456\"\n"
        .parse()
        .unwrap();
    let config = Config::from_tables(&local, &secret).unwrap();
    let settings = Settings::from_config(&config).unwrap();
    assert_eq!(settings.room_alert, "!a:example.org");
    assert_eq!(settings.matrix_token, "tok-123456");
}

#[test]
fn a_suppressed_alert_leaves_a_counted_line_for_the_nightly_report() {
    // V-164, V-231: also what was held back outside the night.
    let f = fixture(FakeHttp::with(vec![Ok(200)]));
    let paths = crate::paths::Paths::with_root(f.dir.path());
    let n = notifier(&f).with_damping(paths.state_dir().join("alert-damping"), || 1_000_000);
    for _ in 0..3 {
        n.notify(
            Level::Alert(Why::ActionNeeded("axiom offsite check")),
            "AXIOM offsite refused",
            "refused: x",
            None,
        );
    }
    assert_eq!(take_suppressed(&paths), "AXIOM offsite refused (2 times)");
    assert_eq!(take_suppressed(&paths), "", "told once");
}

#[test]
fn a_failed_night_is_never_held_back_and_an_alert_about_data_comes_daily() {
    // V-231
    assert_eq!(
        damping_window(
            Why::DataAtRisk,
            "AXIOM nightly run finished with 1 failed step(s)"
        ),
        None
    );
    for daily in [Why::DataAtRisk, Why::ServiceDown] {
        assert!(damping_window(daily, "AXIOM Borg backup failed").unwrap() < 86_400);
    }
    assert_eq!(
        damping_window(Why::ActionNeeded("x"), "AXIOM app update failed"),
        Some(DAMPING_WINDOW)
    );
}

#[test]
fn a_delivered_message_is_noted_and_a_lost_one_is_not() {
    // V-232
    let f = fixture(FakeHttp::with(vec![Ok(200)]));
    let noted = std::sync::Arc::new(Mutex::new(Vec::new()));
    let sink = std::sync::Arc::clone(&noted);
    let n = notifier(&f).with_journal(move |level, subject, channel| {
        sink.lock()
            .unwrap()
            .push((level, subject.to_owned(), channel));
    });
    n.notify(Level::Alert(Why::DataAtRisk), "Broken", "x", None);
    assert_eq!(
        *noted.lock().unwrap(),
        [(
            Level::Alert(Why::DataAtRisk),
            "Broken".to_owned(),
            Channel::Matrix
        )]
    );
    f.runner.push(Output::exited(1, "", "no mail"));
    n.set_matrix_stopped(true);
    assert_eq!(
        n.notify(Level::Alert(Why::DataAtRisk), "Lost", "x", None),
        Channel::None
    );
    assert_eq!(noted.lock().unwrap().len(), 1);
}

#[test]
fn an_alert_that_needs_an_action_names_the_command_once() {
    // V-235
    let f = fixture(FakeHttp::with(vec![Ok(200), Ok(200)]));
    let n = notifier(&f);
    let level = Level::Alert(Why::ActionNeeded("axiom aio status"));
    n.notify(level, "A", "It stopped.", None);
    n.notify(level, "B", "It stopped; run 'axiom aio status'.", None);
    let bodies: Vec<String> = {
        let requests = f.http.requests.lock().unwrap();
        requests.iter().map(|r| r.2.clone()).collect()
    };
    assert!(bodies[0].contains("To do: axiom aio status"), "{bodies:?}");
    assert!(!bodies[1].contains("To do:"), "{bodies:?}");
}

#[test]
fn in_a_nightly_step_only_what_cannot_wait_goes_out_at_once() {
    // V-234
    let f = fixture(FakeHttp::with(vec![Ok(200), Ok(200), Ok(200)]));
    let paths = crate::paths::Paths::with_root(f.dir.path());
    let state = paths.clone();
    let n = notifier(&f)
        .with_damping(paths.state_dir().join("alert-damping"), || 1_000_000)
        .with_alert_sink(move |s, t| s != "Not kept" && crate::nightly::alerts::add(&state, s, t));
    let data = Level::Alert(Why::DataAtRisk);
    let before = alerts_sent();
    assert_eq!(n.notify(data, "Backup failed", "x", None), Channel::Nightly);
    assert!(alerts_sent() > before, "the safety net knows of it");
    assert_eq!(n.notify(data, "Backup failed", "x", None), Channel::Nightly);
    let kept = crate::nightly::alerts::read(&paths);
    assert_eq!(kept, [("Backup failed".to_owned(), "x".to_owned())]);
    assert_eq!(take_suppressed(&paths), "Backup failed");
    let down = Level::Alert(Why::ServiceDown);
    assert_eq!(n.notify(down, "Down", "x", None), Channel::Matrix);
    assert_eq!(
        n.notify_direct(data, "Disk full", "x", None),
        Channel::Matrix
    );
    assert_eq!(n.notify(data, "Not kept", "x", None), Channel::Matrix);
    assert_eq!(crate::nightly::alerts::read(&paths).len(), 1);
}

#[test]
fn an_alert_goes_to_mail_and_push_and_only_what_arrived_counts_as_told() {
    // V-242: "accepted by the local mail server" is no proof of delivery.
    let f = fixture(FakeHttp::with(vec![Ok(404)]));
    f.runner.push(Output::exited(0, "", ""));
    let before = reports_received();
    let alert = Level::Alert(Why::DataAtRisk);
    assert_eq!(
        push_notifier(&f).notify(alert, "Disk full", "details", None),
        Channel::Mail
    );
    assert_eq!(f.http.pushes.lock().unwrap().len(), 1, "push as well");
    assert!(reports_received() > before);
    // Nobody got this one: the safety net knows of it, the monitor may not
    // take it for told.
    let f = fixture(FakeHttp::with(vec![Ok(404)]));
    f.runner.push(Output::exited(1, "", ""));
    // Other tests may count at the same time: the counters only grow.
    let lost = || ALERTS_LOST.load(Ordering::Relaxed);
    let lost_before = lost();
    assert_eq!(
        notifier(&f).notify(alert, "Disk full", "details", None),
        Channel::None
    );
    assert!(lost() > lost_before);
}

/// Without Matrix (V-302): `email` and `ntfy` say which channels are set up.
fn without_matrix(f: &Fixture, email: bool, ntfy: bool) -> Notifier<'_> {
    let mut settings = settings();
    settings.matrix_url = String::new();
    settings.room_info = String::new();
    settings.room_alert = String::new();
    settings.matrix_token = String::new();
    if !email {
        settings.email = String::new();
    }
    if ntfy {
        settings.ntfy_url = "https://ntfy.example.org/axiom".to_owned();
    }
    Notifier::new(
        settings,
        &f.http,
        &f.runner,
        &f.logger,
        f.dir.path().join("undelivered"),
    )
}

#[test]
fn ntfy_alone_carries_every_message_and_only_alerts_are_loud() {
    let f = fixture(FakeHttp::default());
    *f.http.push_reply.lock().unwrap() = Some(Ok(200));
    let n = without_matrix(&f, false, true);
    assert_eq!(n.first_channel(), Channel::Push);
    assert_eq!(n.notify(Level::Info, "Night", "ok", None), Channel::Push);
    assert_eq!(n.notify(Level::Versions, "New", "2.0", None), Channel::Push);
    let alert = Level::Alert(Why::DataAtRisk);
    assert_eq!(n.notify(alert, "Disk full", "x", None), Channel::Push);
    assert_eq!(n.notify_both("Announcement", "x"), Channel::Push);
    assert_eq!(
        *f.http.priorities.lock().unwrap(),
        ["default", "default", "high", "default"]
    );
    assert!(f.http.requests.lock().unwrap().is_empty());
    assert!(f.runner.calls().is_empty());
    assert_eq!(f.stderr.text(), "", "nothing that is not set up may warn");
}

#[test]
fn mail_alone_is_no_fallback_and_says_nothing_about_matrix() {
    let f = fixture(FakeHttp::default());
    f.runner.push(Output::exited(0, "", ""));
    f.runner.push(Output::exited(0, "", ""));
    let n = without_matrix(&f, true, false);
    assert_eq!(n.first_channel(), Channel::Mail);
    assert_eq!(n.notify(Level::Info, "Night", "ok", None), Channel::Mail);
    assert_eq!(n.notify_both("Announcement", "x"), Channel::Mail);
    let stdin = String::from_utf8(f.runner.calls()[0].stdin.clone().unwrap()).unwrap();
    assert_eq!(stdin, "ok", "no footer about Matrix");
    assert_eq!(f.stderr.text(), "");
}

#[test]
fn without_matrix_ntfy_steps_in_when_the_mail_fails() {
    let f = fixture(FakeHttp::default());
    *f.http.push_reply.lock().unwrap() = Some(Ok(200));
    f.runner.push(Output::exited(0, "", ""));
    f.runner.push(Output::exited(1, "", ""));
    f.runner.push(Output::exited(0, "", ""));
    let n = without_matrix(&f, true, true);
    assert_eq!(n.notify(Level::Info, "Night", "ok", None), Channel::Mail);
    assert!(f.http.pushes.lock().unwrap().is_empty(), "mail was enough");
    assert_eq!(n.notify(Level::Info, "Night", "ok", None), Channel::Push);
    assert_eq!(n.notify_both("Announcement", "x"), Channel::Both);
}

#[test]
fn a_message_carries_its_place_in_the_cockpit_as_text_and_as_a_link() {
    let f = fixture(FakeHttp::with(vec![Ok(200), Ok(200)]));
    let n = notifier(&f).with_link(|_| "https://axiom.example.org/#night".to_owned());
    n.notify(Level::Info, "Backup", "done\n", None);
    n.notify(Level::Info, "Backup", "done", Some("<p>done</p>"));
    let bodies: Vec<serde_json::Value> = f
        .http
        .requests
        .lock()
        .unwrap()
        .iter()
        .map(|(_, _, body)| serde_json::from_str(body).unwrap())
        .collect();
    assert_eq!(
        bodies[0]["body"],
        "Backup\ndone\n\nhttps://axiom.example.org/#night"
    );
    assert_eq!(
        bodies[1]["formatted_body"],
        "<p>done</p><br/><a href=\"https://axiom.example.org/#night\">https://axiom.example.org/#night</a>"
    );
}
