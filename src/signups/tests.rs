//! Tests of the sign-up notices and the rebuild.

use super::*;
use crate::exec::{Output, RoutedRunner};
use crate::record::Facts;
use crate::testing::Bench;
use jiff::tz::TimeZone;

const NOW: i64 = 1_796_000_000;

struct Rig {
    bench: Bench,
    runner: RoutedRunner,
    locks: Locks,
}

impl Rig {
    fn new() -> Self {
        let bench = Bench::new();
        let locks = Locks::open(bench.paths.lock_dir()).unwrap();
        Self {
            bench,
            runner: RoutedRunner::new(),
            locks,
        }
    }

    fn with_env<R>(&self, job: impl FnOnce(&Env<'_>) -> R) -> R {
        let facts = Facts::none();
        let env = Env {
            paths: &self.bench.paths,
            runner: &self.runner,
            logger: &self.bench.logger,
            notify: &self.bench.notify,
            history: Some(&self.bench.history),
            facts: &facts,
            now: NOW,
            zone: TimeZone::get("Europe/Berlin").unwrap(),
            nightly_run_id: None,
        };
        job(&env)
    }

    fn queue(&self) -> String {
        let dir = self.bench.dir.path().join("queue");
        fs::create_dir_all(&dir).unwrap();
        dir.display().to_string()
    }

    fn drop_file(&self, name: &str, content: &str) {
        fs::write(Path::new(&self.queue()).join(name), content).unwrap();
    }

    fn notify(&self) {
        let dir = self.queue();
        self.with_env(|env| notify(env, &self.locks, Some(&dir)).unwrap());
    }

    fn left(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.queue())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn rebuild(&self, compose: Option<&str>, tick: &Tick) -> bool {
        self.with_env(|env| rebuild(env, &self.locks, compose, tick, &|| NOW).unwrap())
    }
}

fn name(n: u32) -> String {
    format!("{n:032x}.json")
}

const CREATED: &str = r#"{"kind":"angelegt","name":"alice","mail":"alice@example.org","code_label":"friends","code_id":"ab12","uses_left":2.9,"time":"2026-12-11 10:00"}"#;

#[test]
fn control_and_invisible_characters_become_spaces_and_the_text_is_cut() {
    assert_eq!(clean("a\nb\tc\u{0}d", 40), "a b c d");
    assert_eq!(
        clean("x\u{202E}evil\u{200B}y\u{FEFF}\u{00AD}z", 40),
        "x evil y  z"
    );
    assert_eq!(clean("l1\u{2028}l2\u{2029}l3", 40), "l1 l2 l3");
    assert_eq!(clean("ääää", 2), "ää");
    assert_eq!(clean("ordinary é 日本 text", 40), "ordinary é 日本 text");
}

#[test]
fn only_a_json_object_of_a_known_kind_within_the_size_is_a_notice() {
    let notice = parse(CREATED.as_bytes()).unwrap();
    assert_eq!(notice.kind, Kind::Created);
    assert_eq!(
        (
            notice.name.as_str(),
            notice.uses_left.as_str(),
            notice.reason.as_str()
        ),
        ("alice", "2", "")
    );
    for bad in [
        "",
        "[]",
        "null",
        r#"{"kind":"other"}"#,
        r#"{"kind":7}"#,
        r#"{"name":"x"}"#,
        "not json",
        r#"{"kind":"hinweis"} {"kind":"hinweis"}"#,
    ] {
        assert_eq!(parse(bad.as_bytes()), None, "{bad}");
    }
    let big = format!(r#"{{"kind":"hinweis","reason":"{}"}}"#, "x".repeat(17000));
    assert_eq!(parse(big.as_bytes()), None);
    let fits = format!(r#"{{"kind":"hinweis","reason":"{}"}}"#, "x".repeat(300));
    assert_eq!(parse(fits.as_bytes()).unwrap().reason.len(), 200);
}

#[test]
fn fields_that_are_not_text_are_empty_and_uses_count_only_as_a_number() {
    let notice = parse(
        br#"{"kind":"abgelehnt","name":5,"mail":null,"reason":["x"],"code_id":"a\nb","uses_left":"3"}"#,
    )
    .unwrap();
    assert_eq!(
        (
            notice.name.as_str(),
            notice.mail.as_str(),
            notice.reason.as_str(),
            notice.code_id.as_str(),
            notice.uses_left.as_str()
        ),
        ("", "", "", "a b", "")
    );
    assert_eq!(
        parse(br#"{"kind":"hinweis","uses_left":0}"#)
            .unwrap()
            .uses_left,
        "0"
    );
    assert_eq!(
        parse(br#"{"kind":"hinweis","uses_left":-0.5}"#)
            .unwrap()
            .uses_left,
        "-1"
    );
}

#[test]
fn a_created_account_goes_to_matrix_and_mail_the_others_to_matrix() {
    let rig = Rig::new();
    rig.drop_file(&name(1), CREATED);
    rig.drop_file(
        &name(2),
        r#"{"kind":"abgelehnt","reason":"code used up","name":"bob","mail":"b@example.org","code_id":"cd34","code_label":"old"}"#,
    );
    rig.drop_file(
        &name(3),
        r#"{"kind":"hinweis","reason":"The page was restarted."}"#,
    );
    rig.notify();
    let sent = rig.bench.notify.sent();
    let subjects: Vec<_> = sent.iter().map(|(_, s, _)| s.as_str()).collect();
    assert_eq!(
        subjects,
        [
            "New account on the sign-up page: alice",
            "Sign-up refused",
            "Sign-up page notice"
        ]
    );
    assert_eq!(
        sent[0].2,
        "User name: alice\nE-mail: alice@example.org\nInvitation code: friends (ab12), 2 uses left\nTime: 2026-12-11 10:00"
    );
    assert_eq!(
        sent[1].2,
        "Reason: code used up\nUser name: bob\nE-mail: b@example.org\nInvitation code: old (cd34)"
    );
    assert_eq!(sent[2].2, "The page was restarted.");
    assert!(rig.left().is_empty());
}

#[test]
fn a_refusal_without_a_person_or_a_code_has_only_the_reason() {
    let rig = Rig::new();
    rig.drop_file(&name(1), r#"{"kind":"abgelehnt","reason":"rate limit"}"#);
    rig.notify();
    assert_eq!(rig.bench.notify.sent()[0].2, "Reason: rate limit");
}

#[test]
fn invalid_files_are_removed_with_a_warning_and_foreign_names_stay() {
    let rig = Rig::new();
    rig.drop_file(&name(1), "garbage");
    rig.drop_file("notes.json", CREATED);
    rig.drop_file(&format!("{:032X}.json", 0xAB), CREATED);
    rig.drop_file(&format!("{}.txt", "a".repeat(32)), CREATED);
    rig.notify();
    assert!(rig.bench.notify.sent().is_empty());
    assert_eq!(
        rig.left(),
        vec![
            format!("{:032X}.json", 0xAB),
            format!("{}.txt", "a".repeat(32)),
            "notes.json".to_owned()
        ]
    );
    let log = rig.bench.log.text();
    assert!(
        log.contains(&format!(
            "Sign-up queue file {} is not a valid notice; it is removed.",
            name(1)
        )),
        "{log}"
    );
}

#[test]
fn at_most_twenty_files_are_taken_in_name_order_and_the_rest_wait() {
    let rig = Rig::new();
    for n in 1..=25 {
        rig.drop_file(&name(n), r#"{"kind":"hinweis","reason":"n"}"#);
    }
    rig.notify();
    assert_eq!(rig.bench.notify.sent().len(), 20);
    assert_eq!(rig.left(), (21..=25).map(name).collect::<Vec<_>>());
    rig.notify();
    assert!(rig.left().is_empty());
}

#[test]
fn foreign_files_never_use_up_the_twenty_slots() {
    let rig = Rig::new();
    for n in 0..25 {
        rig.drop_file(&format!("foreign-{n:02}.json"), "{}");
    }
    rig.drop_file(&name(1), r#"{"kind":"hinweis","reason":"n"}"#);
    rig.notify();
    assert_eq!(rig.bench.notify.sent().len(), 1);
    assert_eq!(rig.left().len(), 25, "the foreign files stay");
}

#[test]
fn links_and_folders_in_the_queue_are_never_followed() {
    let rig = Rig::new();
    let queue = rig.queue();
    let outside = rig.bench.write("secret.json", CREATED);
    std::os::unix::fs::symlink(&outside, Path::new(&queue).join(name(1))).unwrap();
    fs::create_dir(Path::new(&queue).join(name(2))).unwrap();
    rig.notify();
    assert!(rig.bench.notify.sent().is_empty());
    assert!(outside.exists());
    assert_eq!(rig.left().len(), 2);
}

#[test]
fn without_a_directory_or_with_a_bad_one_nothing_happens() {
    let rig = Rig::new();
    rig.with_env(|env| notify(env, &rig.locks, None).unwrap());
    rig.with_env(|env| notify(env, &rig.locks, Some("")).unwrap());
    rig.with_env(|env| notify(env, &rig.locks, Some("/nonexistent/queue")).unwrap());
    assert!(
        rig.bench
            .log
            .text()
            .contains("SIGNUPS_NOTIFY_DIR /nonexistent/queue is not a directory.")
    );
    let real = rig.queue();
    let link = rig.bench.dir.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    rig.drop_file(&name(1), CREATED);
    rig.with_env(|env| notify(env, &rig.locks, Some(&link.display().to_string())).unwrap());
    assert!(rig.bench.notify.sent().is_empty());
    assert_eq!(rig.left().len(), 1);
}

#[test]
fn a_second_reporter_waits_for_the_first() {
    let rig = Rig::new();
    rig.drop_file(&name(1), CREATED);
    let other = Locks::open(rig.bench.paths.lock_dir()).unwrap();
    let _held = other
        .acquire("signups", Mode::Exclusive, Duration::ZERO)
        .unwrap()
        .unwrap();
    rig.notify();
    assert!(rig.bench.notify.sent().is_empty());
    assert_eq!(rig.left().len(), 1);
}

fn compose_file(rig: &Rig) -> String {
    rig.bench
        .write("srv/signup/compose.yml", "services: {}\n")
        .display()
        .to_string()
}

fn docker_ok(rig: &Rig, compose: &str) {
    rig.runner.route(
        &format!("docker compose -f {compose} build --pull --no-cache"),
        Output::exited(0, "built\n", ""),
    );
    rig.runner.route(
        &format!("docker compose -f {compose} up -d --remove-orphans"),
        Output::exited(0, "", ""),
    );
}

#[test]
fn a_quiet_system_builds_and_starts_the_stack() {
    let rig = Rig::new();
    let compose = compose_file(&rig);
    docker_ok(&rig, &compose);
    assert!(rig.rebuild(Some(&compose), &Tick::default()));
    let calls: Vec<_> = rig.runner.calls().iter().map(Command::display).collect();
    assert_eq!(
        calls,
        [
            format!("docker compose -f {compose} build --pull --no-cache"),
            format!("docker compose -f {compose} up -d --remove-orphans"),
        ]
    );
    assert!(rig.bench.notify.sent().is_empty());
}

#[test]
fn a_failing_build_alerts_and_does_not_start_the_stack() {
    let rig = Rig::new();
    let compose = compose_file(&rig);
    rig.runner.route(
        &format!("docker compose -f {compose} build --pull --no-cache"),
        Output::exited(2, "", "govulncheck found a vulnerability\n"),
    );
    assert!(!rig.rebuild(Some(&compose), &Tick::default()));
    assert_eq!(rig.runner.calls().len(), 1);
    let sent = rig.bench.notify.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].0,
        Level::Alert(crate::notify::Why::ActionNeeded("axiom signups rebuild"))
    );
    assert_eq!(sent[0].1, "AXIOM sign-up rebuild failed");
    assert_eq!(
        crate::testing::headline(&sent[0].2),
        "docker compose build or up for the sign-up stack failed (exit status 2). The running containers were not replaced if the build failed; check the log."
    );
    assert!(sent[0].2.contains("\nEvidence: ") && sent[0].2.contains("\nIncident: "));
}

#[test]
fn a_failing_start_alerts_too() {
    let rig = Rig::new();
    let compose = compose_file(&rig);
    docker_ok(&rig, &compose);
    rig.runner.route(
        &format!("docker compose -f {compose} up -d --remove-orphans"),
        Output::exited(1, "", "port in use\n"),
    );
    assert!(!rig.rebuild(Some(&compose), &Tick::default()));
    assert_eq!(rig.runner.calls().len(), 2);
    assert!(rig.bench.notify.sent()[0].2.contains("exit status 1"));
}

#[test]
fn without_a_compose_file_or_with_a_link_nothing_is_built() {
    let rig = Rig::new();
    assert!(rig.rebuild(None, &Tick::default()));
    assert!(rig.rebuild(Some(""), &Tick::default()));
    assert!(rig.rebuild(Some("/nonexistent/compose.yml"), &Tick::default()));
    let compose = compose_file(&rig);
    let link = rig.bench.dir.path().join("compose-link.yml");
    std::os::unix::fs::symlink(&compose, &link).unwrap();
    assert!(rig.rebuild(Some(&link.display().to_string()), &Tick::default()));
    assert!(rig.runner.calls().is_empty());
}

#[test]
fn a_maintenance_run_defers_the_rebuild_and_the_tick_is_asked_once() {
    let rig = Rig::new();
    let compose = compose_file(&rig);
    docker_ok(&rig, &compose);
    let tick = Tick {
        job: Some("signups-rebuild".to_owned()),
        new_slot: true,
    };
    {
        let other = Locks::open(rig.bench.paths.lock_dir()).unwrap();
        let _held = other.maintenance().unwrap().unwrap();
        assert!(rig.rebuild(Some(&compose), &tick));
        assert!(rig.runner.calls().is_empty());
        assert_eq!(
            defer::pending(&rig.bench.paths, "signups-rebuild"),
            Some(NOW)
        );
        // a retry in the same slot keeps the note
        let retry = Tick {
            new_slot: false,
            ..tick.clone()
        };
        assert!(rig.rebuild(Some(&compose), &retry));
    }
    assert!(rig.rebuild(Some(&compose), &Tick::default()));
    assert_eq!(rig.runner.calls().len(), 2);
    assert_eq!(defer::pending(&rig.bench.paths, "signups-rebuild"), None);
}

#[test]
fn a_run_by_hand_never_leaves_a_deferral_note() {
    let rig = Rig::new();
    let compose = compose_file(&rig);
    let other = Locks::open(rig.bench.paths.lock_dir()).unwrap();
    let _held = other.maintenance().unwrap().unwrap();
    assert!(rig.rebuild(Some(&compose), &Tick::default()));
    assert_eq!(defer::pending(&rig.bench.paths, "signups-rebuild"), None);
}

/// Answers every program with success and records whether the maintenance
/// lock was taken at that moment.
struct LockProbe {
    other: Locks,
    held: std::sync::Mutex<Vec<bool>>,
}

impl crate::exec::Runner for LockProbe {
    fn run(&self, _command: &crate::exec::Command) -> crate::error::Result<Output> {
        let taken = self.other.maintenance().unwrap().is_none();
        self.held.lock().unwrap().push(taken);
        Ok(Output::exited(0, "", ""))
    }
}

#[test]
fn the_maintenance_lock_is_held_during_the_whole_build() {
    let rig = Rig::new();
    let compose = compose_file(&rig);
    let probe = LockProbe {
        other: Locks::open(rig.bench.paths.lock_dir()).unwrap(),
        held: std::sync::Mutex::new(Vec::new()),
    };
    let facts = Facts::none();
    let env = Env {
        paths: &rig.bench.paths,
        runner: &probe,
        logger: &rig.bench.logger,
        notify: &rig.bench.notify,
        history: Some(&rig.bench.history),
        facts: &facts,
        now: NOW,
        zone: TimeZone::get("Europe/Berlin").unwrap(),
        nightly_run_id: None,
    };
    assert!(rebuild(&env, &rig.locks, Some(&compose), &Tick::default(), &|| NOW).unwrap());
    assert_eq!(
        *probe.held.lock().unwrap(),
        vec![true, true],
        "build and up"
    );
    assert!(
        probe.other.maintenance().unwrap().is_some(),
        "released afterwards"
    );
}
