use super::*;
use crate::exec::{Output, RoutedRunner};
use crate::testing::{Bench, chatty_logger, fixture};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU32, Ordering};

const CONFIG: &str = "/mnt/docker-aio-config/data/configuration.json";
const STARTED: &str = r#"docker exec nextcloud-aio-mastercontainer grep -Eq "wasStartButtonClicked"[[:space:]]*:[[:space:]]*(1|true) /mnt/docker-aio-config/data/configuration.json"#;
const RESTORE: &str = r#"docker exec nextcloud-aio-mastercontainer grep -Eq "backup-mode"[[:space:]]*:[[:space:]]*"restore" /mnt/docker-aio-config/data/configuration.json"#;
const APACHE: &str = "docker inspect --format {{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}} nextcloud-aio-apache";
const OCC: &str = "docker exec -u www-data nextcloud-aio-nextcloud php occ status";
const MARKER: &str = "docker exec nextcloud-aio-mastercontainer test -f /mnt/docker-aio-config/data/daily_backup_running";

pub(crate) fn answer(r: &RoutedRunner, command: &str, code: i32, stdout: &str) {
    r.route(command, Output::exited(code, stdout, ""));
}

/// On top of [`idle_routes`]: only the master container runs.
pub(crate) fn stopped_routes(r: &RoutedRunner) {
    answer(
        r,
        "docker ps -a --format json",
        0,
        &crate::testing::ps_json(
            "nextcloud-aio-mastercontainer running\nnextcloud-aio-apache exited\nnextcloud-aio-nextcloud exited\nnextcloud-aio-database exited\nnextcloud-aio-borgbackup exited\n",
        ),
    );
    answer(
        r,
        "docker ps --format {{.Names}}",
        0,
        "nextcloud-aio-mastercontainer\n",
    );
}

/// A healthy, idle AIO: every probe answers like the real system.
pub(crate) fn idle_routes(r: &RoutedRunner) {
    answer(r, "docker info", 0, "Server: ...\n");
    answer(
        r,
        "docker inspect --format {{.State.Running}} nextcloud-aio-mastercontainer",
        0,
        "true\n",
    );
    answer(
        r,
        &format!("docker exec nextcloud-aio-mastercontainer test -f {CONFIG}"),
        0,
        "",
    );
    answer(r, STARTED, 0, "");
    answer(r, MARKER, 1, "");
    answer(
        r,
        "docker ps -a --format json",
        0,
        &crate::testing::ps_json(
            "nextcloud-aio-mastercontainer running\nnextcloud-aio-apache running\nnextcloud-aio-nextcloud running\nnextcloud-aio-database running\nnextcloud-aio-borgbackup exited\nmatrix-livekit running\n",
        ),
    );
    answer(
        r,
        "docker ps --filter status=restarting --format {{.Names}}",
        0,
        "",
    );
    answer(
        r,
        "docker ps --filter health=starting --format {{.Names}}",
        0,
        "",
    );
    answer(
        r,
        "docker ps --filter health=unhealthy --format {{.Names}}",
        0,
        "",
    );
    answer(r, APACHE, 0, "healthy\n");
    answer(r, OCC, 0, &fixture("occ-status"));
}

fn idle(b: &Bench) {
    idle_routes(&b.runner);
}

fn state(b: &Bench) -> Inspection {
    inspect(b.runner.as_ref(), &b.logger)
}

#[test]
fn a_healthy_system_is_idle_and_ready() {
    let b = Bench::new();
    idle(&b);
    let got = state(&b);
    assert_eq!(got.state, State::Idle);
    assert_eq!(
        got.reason,
        "AIO is configured, Nextcloud is running, Apache is healthy, and no maintenance signal was detected."
    );
    assert!(got.state.ready());
    // the fixture of the real status command says the same
    assert!(fixture("axiom-aio-status").contains("AIO state: idle"));
}

#[test]
fn a_stopped_mastercontainer_is_unavailable() {
    let b = Bench::new();
    idle(&b);
    b.route(
        "docker inspect --format {{.State.Running}} nextcloud-aio-mastercontainer",
        "false\n",
    );
    let got = state(&b);
    assert_eq!(got.state, State::Unavailable);
    assert_eq!(got.reason, "The AIO mastercontainer is not running.");
}

#[test]
fn a_failing_probe_makes_the_state_unknown() {
    for broken in [
        "docker info",
        "docker ps -a --format json",
        "docker ps --filter status=restarting --format {{.Names}}",
        "docker ps --filter health=starting --format {{.Names}}",
        "docker ps --filter health=unhealthy --format {{.Names}}",
        APACHE,
        OCC,
    ] {
        let b = Bench::new();
        idle(&b);
        b.route_exit(broken, 125, "");
        let got = state(&b);
        assert_eq!(got.state, State::Unknown, "{broken}");
        assert!(!got.state.ready());
    }
}

#[test]
fn unexpected_exit_codes_of_test_and_grep_are_failures_not_answers() {
    for broken in [MARKER, STARTED] {
        let b = Bench::new();
        idle(&b);
        b.route_exit(broken, 2, "");
        assert_eq!(state(&b).state, State::Unknown, "{broken}");
    }
    let b = Bench::new();
    idle(&b);
    b.runner.route(
        MARKER,
        Output {
            status: crate::exec::Status::TimedOut,
            ..Output::exited(0, "", "")
        },
    );
    assert_eq!(state(&b).state, State::Unknown);
}

#[test]
fn a_missing_docker_program_is_unknown() {
    let b = Bench::new();
    assert_eq!(state(&b).state, State::Unknown);
}

#[test]
fn setup_not_finished_is_unconfigured() {
    let b = Bench::new();
    idle(&b);
    b.route_exit(STARTED, 1, "");
    assert_eq!(state(&b).state, State::Unconfigured);
    let b = Bench::new();
    idle(&b);
    b.route_exit(
        &format!("docker exec nextcloud-aio-mastercontainer test -f {CONFIG}"),
        1,
        "",
    );
    assert_eq!(state(&b).state, State::Unconfigured);
}

#[test]
fn backup_marker_borg_or_maintenance_make_it_busy() {
    let b = Bench::new();
    idle(&b);
    b.route(MARKER, "");
    assert_eq!(state(&b).state, State::Busy);

    let b = Bench::new();
    idle(&b);
    b.route_exit(RESTORE, 1, "");
    b.route(
        "docker ps -a --format json",
        &crate::testing::ps_json("nextcloud-aio-mastercontainer running\nnextcloud-aio-nextcloud running\nnextcloud-aio-borgbackup running\n"),
    );
    assert_eq!(state(&b).state, State::Busy);

    let b = Bench::new();
    idle(&b);
    b.route(OCC, "  - maintenance: true\n  - needsDbUpgrade: false\n");
    assert_eq!(state(&b).state, State::Busy);
    b.route(OCC, "  - maintenance: false\n  - needsDbUpgrade: true\n");
    assert_eq!(state(&b).state, State::Busy);

    let b = Bench::new();
    idle(&b);
    b.route(APACHE, "starting\n");
    assert_eq!(state(&b).state, State::Busy);
}

#[test]
fn a_restore_wins_over_everything_but_a_missing_master() {
    let b = Bench::new();
    idle(&b);
    b.route(MARKER, "");
    b.route(
        "docker ps -a --format json",
        &crate::testing::ps_json(
            "nextcloud-aio-mastercontainer running\nnextcloud-aio-borgbackup running\n",
        ),
    );
    b.route(RESTORE, "");
    let got = state(&b);
    assert_eq!(got.state, State::Restore);
    assert_eq!(got.reason, "An AIO Borg restore is active.");
}

#[test]
fn starting_containers_count_unless_they_are_restarting_services() {
    let b = Bench::new();
    idle(&b);
    b.route(
        "docker ps --filter health=starting --format {{.Names}}",
        "nextcloud-aio-database\n",
    );
    assert_eq!(state(&b).state, State::Busy, "a core-adjacent container");

    // a non-core service in a restart loop is not startup activity
    let b = Bench::new();
    idle(&b);
    b.route(
        "docker ps --filter health=starting --format {{.Names}}",
        "nextcloud-aio-collabora\n",
    );
    b.route(
        "docker ps --filter status=restarting --format {{.Names}}",
        "nextcloud-aio-collabora\n",
    );
    assert_eq!(state(&b).state, State::Idle);

    // but Nextcloud itself never is, and other projects' containers are ignored
    let b = Bench::new();
    idle(&b);
    b.route(
        "docker ps --filter health=starting --format {{.Names}}",
        "nextcloud-aio-nextcloud\n",
    );
    b.route(
        "docker ps --filter status=restarting --format {{.Names}}",
        "nextcloud-aio-nextcloud\n",
    );
    assert_eq!(state(&b).state, State::Busy);
    let b = Bench::new();
    idle(&b);
    b.route(
        "docker ps --filter health=starting --format {{.Names}}",
        "matrix-livekit\n",
    );
    assert_eq!(state(&b).state, State::Idle);
}

#[test]
fn a_stopped_nextcloud_container_is_stopped() {
    let b = Bench::new();
    idle(&b);
    b.route(
        "docker ps -a --format json",
        &crate::testing::ps_json(
            "nextcloud-aio-mastercontainer running\nnextcloud-aio-nextcloud exited\n",
        ),
    );
    let got = state(&b);
    assert_eq!(got.state, State::Stopped);
    assert_eq!(
        got.reason,
        "AIO is configured, but its Nextcloud service container is not running."
    );
}

#[test]
fn apache_health_decides_between_unhealthy_unknown_and_idle() {
    let b = Bench::new();
    idle(&b);
    b.route(APACHE, "unhealthy\n");
    let got = state(&b);
    assert_eq!(got.state, State::Unhealthy);
    assert_eq!(
        got.reason,
        "The AIO Apache service reports an unhealthy state."
    );
    b.route(APACHE, "none\n");
    let got = state(&b);
    assert_eq!(got.state, State::Unknown);
    assert_eq!(
        got.reason,
        "The AIO Apache service health state could not be confirmed."
    );
}

#[test]
fn unhealthy_containers_degrade_or_block_by_importance() {
    let b = Bench::new();
    idle(&b);
    b.route(
        "docker ps --filter health=unhealthy --format {{.Names}}",
        "nextcloud-aio-collabora\nmatrix-livekit\n",
    );
    let got = state(&b);
    assert_eq!(got.state, State::Degraded);
    assert!(got.state.ready());
    assert!(got.reason.ends_with("the core containers are healthy."));

    b.route(
        "docker ps --filter health=unhealthy --format {{.Names}}",
        "nextcloud-aio-collabora\nnextcloud-aio-nextcloud\n",
    );
    let got = state(&b);
    assert_eq!(got.state, State::Unhealthy);
    assert_eq!(
        got.reason,
        "The AIO Nextcloud or Apache container reports an unhealthy state."
    );

    // other projects' unhealthy containers do not matter for AIO
    b.route(
        "docker ps --filter health=unhealthy --format {{.Names}}",
        "matrix-livekit\n",
    );
    assert_eq!(state(&b).state, State::Idle);
}

#[test]
fn classify_follows_the_documented_precedence() {
    let idle = Facts {
        master_running: Tri::Yes,
        configured: true,
        nextcloud_running: true,
        apache: Health::Other("healthy".into()),
        ..Facts::default()
    };
    assert_eq!(classify(&idle).state, State::Idle);
    let busy_and_stopped = Facts {
        marker: true,
        nextcloud_running: false,
        ..idle.clone()
    };
    assert_eq!(classify(&busy_and_stopped).state, State::Busy);
    let restore_and_unconfigured = Facts {
        restore: true,
        configured: false,
        ..idle.clone()
    };
    assert_eq!(classify(&restore_and_unconfigured).state, State::Restore);
    let incomplete_but_missing = Facts {
        master_running: Tri::No,
        complete: false,
        ..idle.clone()
    };
    assert_eq!(classify(&incomplete_but_missing).state, State::Unavailable);
    let incomplete = Facts {
        complete: false,
        ..idle
    };
    assert_eq!(classify(&incomplete).state, State::Unknown);
}

/// Runs the inner runner, but lets one command answer differently for its
/// first `times` calls.
struct Flip {
    inner: RoutedRunner,
    command: &'static str,
    first: Output,
    times: u32,
    seen: AtomicU32,
}

impl Runner for Flip {
    fn run(&self, command: &Command) -> Result<Output> {
        if command.display() == self.command
            && self.seen.fetch_add(1, Ordering::SeqCst) < self.times
        {
            return Ok(self.first.clone());
        }
        self.inner.run(command)
    }
}

fn flip(command: &'static str, first: Output, times: u32) -> Flip {
    let inner = RoutedRunner::new();
    idle_routes(&inner);
    Flip {
        inner,
        command,
        first,
        times,
        seen: AtomicU32::new(0),
    }
}

/// Waits with a fake clock; returns the outcome and the sleeps.
fn wait(
    logger: &Logger,
    runner: &dyn Runner,
    attempts: u32,
    delay: u64,
    stopped_allowed: u32,
) -> (Waited, Vec<Duration>) {
    let sleeps = RefCell::new(Vec::new());
    let clock = Cell::new(0_u64);
    let sleep = |d: Duration| {
        sleeps.borrow_mut().push(d);
        clock.set(clock.get() + d.as_secs());
    };
    let elapsed = || Duration::from_secs(clock.get());
    let waited = Wait {
        runner,
        logger,
        sleep: &sleep,
        elapsed: &elapsed,
    }
    .until_idle(attempts, Duration::from_secs(delay), stopped_allowed)
    .unwrap();
    (waited, sleeps.into_inner())
}

#[test]
fn waiting_retries_while_busy_and_ends_when_idle() {
    let (logger, log) = chatty_logger();
    let runner = flip(MARKER, Output::exited(0, "", ""), 2);
    let (got, sleeps) = wait(&logger, &runner, 5, 30, 0);
    assert!(got.ready);
    assert_eq!(got.last.state, State::Idle);
    assert_eq!(sleeps, [Duration::from_secs(30); 2]);
    // after 30 s of waiting the first note appears, the second one only later
    let log = log.text();
    assert_eq!(log.matches("AIO is still busy").count(), 1, "{log}");
    assert!(log.contains("inspection 2 of 5 (waiting for 30s)"), "{log}");
}

#[test]
fn waiting_gives_up_after_the_attempts_and_says_so() {
    let b = Bench::new();
    let runner = flip(MARKER, Output::exited(0, "", ""), 99);
    let (got, sleeps) = wait(&b.logger, &runner, 3, 10, 0);
    assert!(!got.ready);
    assert_eq!(got.last.state, State::Busy);
    assert_eq!(sleeps.len(), 2, "no sleep after the last attempt");
    assert!(
        b.log
            .text()
            .contains("AIO did not reach a confirmed idle state within 3 attempts.")
    );
}

#[test]
fn waiting_refuses_at_once_for_unhealthy_and_the_like() {
    let b = Bench::new();
    let runner = flip(APACHE, Output::exited(0, "unhealthy\n", ""), 99);
    let (got, sleeps) = wait(&b.logger, &runner, 5, 10, 0);
    assert!(!got.ready);
    assert_eq!(got.last.state, State::Unhealthy);
    assert!(sleeps.is_empty());
    assert!(
        b.log
            .text()
            .contains("AIO is unhealthy; refusing to continue maintenance.")
    );
}

#[test]
fn a_patient_wait_sits_out_unhealthy_while_a_new_image_starts() {
    // 2026-12-18 03:29: right after the backup Nextcloud was `unhealthy` for
    // minutes and became healthy; refusing at once left the night half done.
    let (logger, log) = chatty_logger();
    let runner = flip(APACHE, Output::exited(0, "unhealthy\n", ""), 3);
    let sleeps = RefCell::new(0_u32);
    let clock = Cell::new(0_u64);
    let sleep = |d: Duration| {
        *sleeps.borrow_mut() += 1;
        clock.set(clock.get() + d.as_secs());
    };
    let elapsed = || Duration::from_secs(clock.get());
    let waited = Wait {
        runner: &runner,
        logger: &logger,
        sleep: &sleep,
        elapsed: &elapsed,
    }
    .until_settled(120, Duration::from_secs(30), 0, true)
    .unwrap();
    assert!(waited.ready);
    assert_eq!(*sleeps.borrow(), 3);
    assert!(
        log.text()
            .contains("AIO was unhealthy for 90 s while starting and is healthy now."),
        "{}",
        log.text()
    );
    // the patience is bounded: an AIO that stays unhealthy ends the wait
    let b = Bench::new();
    let stuck = flip(APACHE, Output::exited(0, "unhealthy\n", ""), 999);
    let waited = Wait {
        runner: &stuck,
        logger: &b.logger,
        sleep: &|_| {},
        elapsed: &|| Duration::ZERO,
    }
    .until_settled(4, Duration::from_secs(30), 0, true)
    .unwrap();
    assert!(!waited.ready);
    assert_eq!(waited.last.state, State::Unhealthy);
}

#[test]
fn stopped_is_tolerated_only_as_often_as_allowed() {
    let stopped = Output::exited(
        0,
        &crate::testing::ps_json(
            "nextcloud-aio-mastercontainer running\nnextcloud-aio-nextcloud exited\n",
        ),
        "",
    );
    // (stopped inspections tolerated, ready in the end, sleeps)
    for (allowed, ready, sleeps_expected) in [(0, false, 0), (2, true, 2), (1, false, 1)] {
        let b = Bench::new();
        let runner = flip("docker ps -a --format json", stopped.clone(), 2);
        let (got, sleeps) = wait(&b.logger, &runner, 10, 5, allowed);
        assert_eq!(got.ready, ready, "allowed {allowed}");
        assert_eq!(sleeps.len(), sleeps_expected, "allowed {allowed}");
    }
}

#[test]
fn degraded_is_ready_with_a_warning() {
    let b = Bench::new();
    idle(&b);
    b.route(
        "docker ps --filter health=unhealthy --format {{.Names}}",
        "nextcloud-aio-collabora\n",
    );
    let (got, sleeps) = wait(&b.logger, b.runner.as_ref(), 3, 10, 0);
    assert!(got.ready);
    assert!(sleeps.is_empty());
    assert!(
        b.log.text().contains("AIO is degraded ("),
        "{}",
        b.log.text()
    );
}

#[test]
fn out_of_range_arguments_are_usage_errors() {
    let b = Bench::new();
    let nothing = |_: Duration| {};
    let zero = || Duration::ZERO;
    let waiter = Wait {
        runner: b.runner.as_ref(),
        logger: &b.logger,
        sleep: &nothing,
        elapsed: &zero,
    };
    for (attempts, delay) in [(0, 1), (121, 1), (1, 301)] {
        let err = waiter
            .until_idle(attempts, Duration::from_secs(delay), 0)
            .unwrap_err();
        assert_eq!(err.exit_code(), 2);
    }
}

#[test]
fn the_keep_within_of_the_master_container_is_read_from_its_environment() {
    use super::keep_within_days;
    // Without the variable AIO keeps 7 days of everything.
    assert_eq!(keep_within_days("PATH=/usr/bin\n"), Some(7));
    assert_eq!(
        keep_within_days("A=1\nBORG_RETENTION_POLICY=--keep-within=3650d\n"),
        Some(3650)
    );
    assert_eq!(
        keep_within_days("BORG_RETENTION_POLICY=--keep-within=26w --keep-monthly=6\n"),
        Some(182)
    );
    assert_eq!(
        keep_within_days("BORG_RETENTION_POLICY=--keep-monthly=6\n"),
        None
    );
    assert_eq!(
        keep_within_days("BORG_RETENTION_POLICY=--keep-within=x\n"),
        None
    );
}

#[test]
fn a_stingy_policy_of_the_master_container_is_warned_about_a_generous_one_is_not() {
    use crate::exec::Output;
    let inspect = |env: &str| {
        let runner = crate::exec::RoutedRunner::new();
        runner.route(
            "docker inspect --format {{range .Config.Env}}{{println .}}{{end}} nextcloud-aio-mastercontainer",
            Output::exited(0, env, ""),
        );
        super::retention_warning(&runner, 186)
    };
    let warning = inspect("PATH=/bin\n").expect("the default keeps only 7 days");
    assert!(
        warning.contains("7 days") && warning.contains("186"),
        "{warning}"
    );
    assert!(inspect("BORG_RETENTION_POLICY=--keep-within=3650d\n").is_none());
    assert!(inspect("BORG_APPEND_ONLY=true\n").is_none());
    assert!(inspect("BORG_APPEND_ONLY=false\n").is_some());
}

#[test]
fn check_names_a_switch_that_contradicts_the_machine() {
    // V-298
    const NAMES: &str = "docker ps -a --format {{.Names}}";
    let r = RoutedRunner::new();
    assert_eq!(switch_warning(&r, true), None, "Docker gives no answer");
    answer(&r, NAMES, 0, "caddy\nnextcloud-aio-mastercontainer\n");
    assert_eq!(switch_warning(&r, true), None);
    let off = switch_warning(&r, false).unwrap();
    assert!(off.starts_with("AIO_ENABLED is false, but"), "{off}");
    answer(&r, NAMES, 0, "caddy\n");
    assert_eq!(switch_warning(&r, false), None);
    let on = switch_warning(&r, true).unwrap();
    assert!(on.contains("set AIO_ENABLED = false"), "{on}");
}
