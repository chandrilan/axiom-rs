//! The foundation pieces working together the way a maintenance run will
//! use them: lock, marker, history, notification, with fakes for the outside
//! world.

use axiom::exec::{FakeRunner, Output};
use axiom::history::{History, Query};
use axiom::lock::Locks;
use axiom::log::{Logger, RunId, Verbosity};
use axiom::notify::{Channel, Http, Level, Notifier, Settings};
use axiom::paths::Paths;
use axiom::redact::Redactor;
use axiom::state::{Ending, RunState};
use serde_json::json;

struct MatrixDown;

impl Http for MatrixDown {
    fn put_json(&self, _: &str, _: &str, _: &str) -> Result<u16, String> {
        Err("connection refused".to_owned())
    }

    fn post_text(&self, _: &str, _: &str, _: &str, _: &str) -> Result<u16, String> {
        Err("connection refused".to_owned())
    }

    fn get(&self, _: &str) -> std::result::Result<u16, String> {
        Err("connection refused".to_owned())
    }
}

fn logger() -> Logger {
    Logger::new(
        RunId::from_string("20261210T030000-1".to_owned()),
        Redactor::new(),
        Verbosity::default(),
        None,
        Box::new(std::io::sink()),
        Box::new(|| "2026-12-10T03:00:00+01:00[Europe/Berlin]".parse().unwrap()),
    )
}

fn settings() -> Settings {
    Settings {
        hostname: "server".to_owned(),
        email: "admin@example.org".to_owned(),
        matrix_url: "https://matrix.example.org".to_owned(),
        room_info: "!i:example.org".to_owned(),
        room_alert: "!a:example.org".to_owned(),
        room_versions: String::new(),
        matrix_token: "token-123456".to_owned(),
        ntfy_url: String::new(),
        ntfy_token: String::new(),
    }
}

#[test]
fn a_failed_run_leaves_a_marker_blocks_the_next_run_and_is_reported_by_mail() {
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::with_root(root.path());
    let logger = logger();
    let locks = Locks::open(paths.lock_dir()).unwrap();
    let state = RunState::new(paths.run_marker());
    std::fs::create_dir_all(paths.state_dir()).unwrap();
    let history = History::open(&paths.history_db()).unwrap();

    // The run starts and records a step.
    let maintenance = locks.maintenance().unwrap().expect("no other run");
    state
        .begin(&maintenance, "20261210T030000-1", "boot", 1, 1_800_000_000)
        .unwrap();
    state.set_phase("20261210T030000-1", "backup").unwrap();
    history.record(
        &logger,
        1_800_000_001,
        "step",
        Some("20261210T030000-1"),
        &[("s", json!("backup")), ("st", json!(2))],
    );

    // The step fails; Matrix is down, so the alert goes out by mail.
    let runner = FakeRunner::new();
    runner.push(Output::exited(0, "", ""));
    let notifier = Notifier::new(
        settings(),
        &MatrixDown,
        &runner,
        &logger,
        paths.undelivered_dir(),
    )
    .with_sleep(|_| {});
    let channel = notifier.notify(
        Level::Alert(axiom::notify::Why::DataAtRisk),
        "Backup failed",
        "borg exited with 2",
        None,
    );
    assert_eq!(channel, Channel::Mail);

    // The process ends with a failure that is not known to be safe.
    state
        .conclude(
            "20261210T030000-1",
            Ending::Failure {
                safe: false,
                exit_status: 1,
            },
        )
        .unwrap();
    drop(maintenance);

    // The next run is refused until recovery has looked at the marker.
    let next = locks.maintenance().unwrap().expect("lock is free again");
    let err = state
        .begin(&next, "20261211T030000-1", "boot", 2, 1_800_086_400)
        .unwrap_err();
    assert!(err.to_string().contains("status=failed, phase=backup"));

    let events = history.events(&Query::default()).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].data["st"], json!(2));
}
