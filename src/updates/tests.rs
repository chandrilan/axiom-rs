//! Tests of the updates run, with the outside world replayed.

use super::*;
use crate::aio::tests::{answer, idle_routes};
use crate::exec::{RoutedRunner, Runner};
use crate::job::RunFailure;
use crate::lock::{Locks, MaintenanceLock, Mode};
use crate::notify::Level;
use crate::record::Facts;
use crate::state::RunState;
use crate::testing::Bench;
use jiff::tz::TimeZone;
use std::sync::atomic::{AtomicI64, Ordering};

const NOW: i64 = 1_796_000_000;
const NONE: &str =
    "Reading package lists...\n0 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n";
const ONE: &str = "Inst curl [7.1] (7.2 Debian:12/stable [amd64])\n1 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n";
const DOCKER: &str = "Inst docker-ce [5:1] (5:2 Docker [amd64])\n1 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n";
const REMOVAL: &str =
    "Remv old [1]\n0 upgraded, 0 newly installed, 1 to remove and 0 not upgraded.\n";
const SECURITY_AND_REMOVAL: &str = "Inst openssl [3.0.1] (3.0.2 Debian-Security:12/stable-security [amd64])\nRemv old [1]\n1 upgraded, 0 newly installed, 1 to remove and 0 not upgraded.\n";
const SECURITY_ALONE: &str = "Inst openssl [3.0.1] (3.0.2 Debian-Security:12/stable-security [amd64])\n1 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n";
const SECURITY_WITH_REMOVAL: &str = "Inst openssl [3.0.1] (3.0.2 Debian-Security:12/stable-security [amd64])\nRemv libold [1]\n1 upgraded, 0 newly installed, 1 to remove and 0 not upgraded.\n";
const INSTALL_SECURITY: &str = "apt-get -y --no-remove -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold install openssl";
const DIST: &str = "apt-get -y --no-remove -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold dist-upgrade";

const STOPPED: &str = "docker ps -a --filter status=exited --filter status=created --filter status=dead --format {{.Names}}|{{.Label \"com.docker.compose.project\"}}";

fn healthy_system(r: &RoutedRunner) {
    idle_routes(r);
    answer(r, "systemctl is-system-running", 0, "running\n");
    answer(r, "systemctl --failed --output=json", 0, "[]");
    answer(r, "dpkg --audit", 0, "");
    answer(r, "apt-get check", 0, "");
    answer(
        r,
        "apt-get update",
        0,
        "Hit:1 http://deb.debian.org stable InRelease\n",
    );
    answer(r, "docker image prune -f", 0, "Total reclaimed space: 0B\n");
    answer(r, STOPPED, 0, "");
    answer(r, "docker image ls --no-trunc --quiet", 0, "");
    answer(r, "docker builder prune -a -f", 0, "Total:\t0B\n");
    answer(r, "docker ps --format json", 0, "");
    answer(
        r,
        "docker ps --format {{.Names}}",
        0,
        "nextcloud-aio-mastercontainer\n",
    );
}

fn disk(b: &Bench, percent: u32) {
    let mount = b.paths.backup_mount();
    answer(
        &b.runner,
        &format!("df -P -- {}", mount.display()),
        0,
        &format!(
            "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/x 100 50 50 {percent}% /m\n"
        ),
    );
}

fn simulate(r: &RoutedRunner, text: &str) {
    answer(r, "apt-get -s dist-upgrade", 0, text);
}

struct Rig {
    bench: Bench,
    state: RunState,
    locks: Locks,
    maintenance: MaintenanceLock,
    facts: Facts,
    clock: AtomicI64,
    lists: Lists,
    /// Run as a step of the night (V-151).
    nightly: std::cell::Cell<bool>,
    /// Which optional programs are installed (`cscli`).
    tools: std::cell::Cell<bool>,
}

impl Rig {
    fn new() -> Self {
        let bench = Bench::new();
        let locks = Locks::open(bench.paths.lock_dir()).unwrap();
        let maintenance = locks.maintenance().unwrap().unwrap();
        let state = RunState::new(bench.paths.run_marker());
        healthy_system(&bench.runner);
        Self {
            bench,
            state,
            locks,
            maintenance,
            facts: Facts::none(),
            clock: AtomicI64::new(NOW),
            nightly: std::cell::Cell::new(false),
            tools: std::cell::Cell::new(false),
            lists: Lists {
                compose: vec!["/srv/a/compose.yml".to_owned()],
                excluded: Vec::new(),
                healthchecks: Vec::new(),
            },
        }
    }

    fn env<'a>(&'a self, runner: &'a dyn Runner) -> Env<'a> {
        Env {
            paths: &self.bench.paths,
            runner,
            logger: &self.bench.logger,
            notify: &self.bench.notify,
            history: Some(&self.bench.history),
            facts: &self.facts,
            now: NOW,
            zone: TimeZone::get("Europe/Berlin").unwrap(),
            nightly_run_id: self.nightly.get().then(|| "nightly-1".to_owned()),
            aio: self.bench.aio(),
        }
    }

    fn run(&self) -> Result<(), RunFailure> {
        let env = self.env(self.bench.runner.as_ref());
        let clock = || self.clock.fetch_add(10, Ordering::SeqCst);
        let sleep = |_: Duration| {};
        let has_tool = |_: &str| self.tools.get();
        let mut updates = Updates::new(
            &env,
            &self.state,
            &self.locks,
            &self.lists,
            &clock,
            &sleep,
            &has_tool,
            "host",
        );
        updates.run(&self.maintenance)
    }

    /// Another process holds the AIO repository.
    fn busy_aio(&self) -> (Locks, crate::lock::Lock) {
        let other = Locks::open(self.bench.paths.lock_dir()).unwrap();
        let lock = other
            .repository("aio-borg", Mode::Exclusive)
            .unwrap()
            .unwrap();
        (other, lock)
    }

    fn sent(&self) -> Vec<(Level, String, String)> {
        self.bench.notify.sent()
    }

    fn titles(&self) -> Vec<String> {
        self.sent().into_iter().map(|(_, title, _)| title).collect()
    }

    fn marker_exists(&self) -> bool {
        self.bench.paths.run_marker().exists()
    }

    fn calls(&self) -> Vec<String> {
        self.bench
            .runner
            .calls()
            .iter()
            .map(crate::exec::Command::display)
            .collect()
    }
}

#[test]
fn an_unhealthy_system_stops_the_run_before_anything_is_written() {
    let rig = Rig::new();
    answer(
        &rig.bench.runner,
        "systemctl is-system-running",
        1,
        "degraded\n",
    );
    let failure = rig.run().unwrap_err();
    assert!(failure.safe);
    assert_eq!(
        failure.error.message(),
        "Update preflight is unsafe: Critical maintenance errors: systemd is not fully running."
    );
    assert!(!rig.marker_exists());
}

fn one_failed_unit(rig: &Rig) {
    // The state "degraded" exits with 1 whenever one unit failed.
    answer(
        &rig.bench.runner,
        "systemctl is-system-running",
        1,
        "degraded\n",
    );
    answer(
        &rig.bench.runner,
        "systemctl --failed --output=json",
        0,
        &crate::testing::json_fixture("srv", "systemctl-failed-output-json.txt"),
    );
}

fn failed_unit(rig: &Rig, name: &str) {
    one_failed_unit(rig);
    let list = serde_json::json!([{"unit": name}]).to_string();
    answer(
        &rig.bench.runner,
        "systemctl --failed --output=json",
        0,
        &list,
    );
}

#[test]
fn a_failed_unit_the_services_need_stops_the_run_and_is_named() {
    // V-199: the report has to say which. V-491: only what concerns them.
    for unit in ["docker.service", "containerd.service"] {
        let rig = Rig::new();
        failed_unit(&rig, unit);
        let failure = rig.run().unwrap_err();
        assert!(failure.safe);
        let text = failure.error.message().to_owned();
        assert!(text.contains(unit), "{text}");
        assert!(text.contains("systemd units are failed"), "{text}");
    }
}

#[test]
fn a_failed_unit_beside_the_services_is_named_and_holds_nothing_up() {
    // V-491: a failed mnt.mount of the runner blocked every night.
    let rig = Rig::new();
    one_failed_unit(&rig);
    simulate(&rig.bench.runner, NONE);
    rig.run().unwrap();
    assert!(
        rig.bench.notify.sent().iter().any(|m| m
            .2
            .contains("do not concern the services: axiom-fixture-fail.service")),
        "{:?}",
        rig.bench.notify.sent()
    );
}

#[test]
fn a_busy_aio_repository_only_skips_the_backup_and_the_run_goes_on() {
    let rig = Rig::new();
    simulate(&rig.bench.runner, NONE);
    let _busy = rig.busy_aio();
    rig.run().unwrap();
    let titles = rig.titles();
    assert!(
        titles.contains(&"AXIOM AIO backup skipped".to_owned()),
        "{titles:?}"
    );
    assert_eq!(titles.last().unwrap(), "AXIOM update checks completed");
    assert!(!rig.marker_exists());
}

#[test]
fn a_failed_refresh_installs_nothing_and_removes_the_marker() {
    let rig = Rig::new();
    answer(&rig.bench.runner, "apt-get update", 100, "E: boom\n");
    let _busy = rig.busy_aio();
    let failure = rig.run().unwrap_err();
    assert!(failure.safe);
    assert_eq!(
        failure.error.message(),
        "apt refresh or simulation failed; no packages were installed."
    );
    assert!(
        rig.titles()
            .contains(&"AXIOM apt refresh failed".to_owned())
    );
    assert!(!rig.marker_exists());
    assert!(!rig.calls().iter().any(|c| c == DIST));
}

#[test]
fn a_failed_simulation_names_its_own_reason_not_the_refresh_success_text() {
    let rig = Rig::new();
    answer(
        &rig.bench.runner,
        "apt-get -s dist-upgrade",
        100,
        "E: broken\n",
    );
    let _busy = rig.busy_aio();
    rig.run().unwrap_err();
    let sent = rig.sent();
    let (_, title, text) = sent.last().unwrap();
    assert_eq!(title, "AXIOM apt refresh failed");
    assert_eq!(
        text,
        "apt-get simulation failed with exit status 100. No package installation was attempted."
    );
}

#[test]
fn a_plan_with_removals_waits_for_the_operator() {
    let rig = Rig::new();
    simulate(&rig.bench.runner, REMOVAL);
    let _busy = rig.busy_aio();
    rig.run().unwrap();
    let sent = rig.sent();
    let (level, title, text) = sent.last().unwrap();
    assert_eq!(
        (*level, title.as_str()),
        (Level::Info, "AXIOM updates deferred")
    );
    assert!(text.starts_with("The plan would remove packages"), "{text}");
    assert!(!rig.calls().iter().any(|c| c == DIST));
    assert!(!rig.marker_exists());
}

#[test]
fn a_security_package_without_removal_is_installed_although_the_plan_waits() {
    // V-197: one removal held back every security update.
    let rig = Rig::new();
    simulate(&rig.bench.runner, SECURITY_AND_REMOVAL);
    answer(
        &rig.bench.runner,
        "apt-get -s install openssl",
        0,
        SECURITY_ALONE,
    );
    answer(&rig.bench.runner, INSTALL_SECURITY, 0, "");
    let _busy = rig.busy_aio();
    rig.run().unwrap();
    let calls = rig.calls();
    assert!(calls.iter().any(|c| c == INSTALL_SECURITY), "{calls:?}");
    assert!(!calls.iter().any(|c| c == DIST));
    let sent = rig.sent();
    let (level, title, text) = sent.last().unwrap();
    assert_eq!(
        (*level, title.as_str()),
        (Level::Info, "AXIOM updates deferred")
    );
    assert!(
        text.starts_with("Security update(s) installed (openssl)"),
        "{text}"
    );
    assert!(!rig.marker_exists());
}

#[test]
fn a_security_package_that_needs_a_removal_is_reported_at_once_and_not_installed() {
    let rig = Rig::new();
    simulate(&rig.bench.runner, SECURITY_AND_REMOVAL);
    answer(
        &rig.bench.runner,
        "apt-get -s install openssl",
        0,
        SECURITY_WITH_REMOVAL,
    );
    let _busy = rig.busy_aio();
    rig.run().unwrap();
    assert!(!rig.calls().iter().any(|c| c == INSTALL_SECURITY));
    let sent = rig.sent();
    assert!(
        sent.iter().any(|(level, title, text)| level.is_alert()
            && title == "AXIOM security updates held back"
            && text.contains("openssl")),
        "{sent:?}"
    );
}

#[test]
fn docker_packages_wait_without_a_confirmed_aio_backup() {
    let rig = Rig::new();
    simulate(&rig.bench.runner, DOCKER);
    let _busy = rig.busy_aio();
    rig.run().unwrap();
    let sent = rig.sent();
    let (_, title, text) = sent.last().unwrap();
    assert_eq!(title, "AXIOM updates deferred");
    assert!(
        text.contains(
            "(AIO backup: blocked, backup of today: no); all updates wait for the next run."
        ),
        "{text}"
    );
    assert!(!rig.calls().iter().any(|c| c == DIST));
}

#[test]
fn the_aio_backup_of_the_nights_own_step_is_used_and_not_repeated() {
    // V-151: confirmed earlier today, so no second backup (and no wait for
    // the repository) in the update run.
    let rig = Rig::new();
    rig.bench.write(
        "var/lib/axiom/last-successful-aio-backup",
        &format!("format=1\ntimestamp={}\n", NOW - 100),
    );
    simulate(&rig.bench.runner, DOCKER);
    let _busy = rig.busy_aio();
    rig.run().unwrap();
    let sent = rig.sent();
    let (_, _, text) = sent.last().unwrap();
    assert!(
        text.contains("(AIO backup: confirmed, backup of today: no)"),
        "{text}"
    );
}

#[test]
fn inside_the_night_a_missing_aio_backup_is_not_attempted_again() {
    let rig = Rig::new();
    rig.nightly.set(true);
    simulate(&rig.bench.runner, DOCKER);
    rig.run().unwrap();
    let sent = rig.sent();
    let (_, _, text) = sent.last().unwrap();
    assert!(
        text.contains("(AIO backup: not-run, backup of today: no)"),
        "{text}"
    );
}

#[test]
fn an_apt_plan_without_docker_is_installed_and_reported() {
    let rig = Rig::new();
    simulate(&rig.bench.runner, ONE);
    answer(&rig.bench.runner, DIST, 0, "done\n");
    answer(&rig.bench.runner, "apt-get -y autoremove", 0, "");
    answer(&rig.bench.runner, "apt-get clean", 0, "");
    let _busy = rig.busy_aio();
    rig.run().unwrap();
    let sent = rig.sent();
    let (level, title, text) = sent.last().unwrap();
    assert_eq!(
        (*level, title.as_str()),
        (Level::Info, "AXIOM apt updates completed")
    );
    assert!(text.contains("AIO backup: blocked ("), "{text}");
    assert!(
        text.contains(
            "The apt dist-upgrade (--no-remove) completed. The whole plan has no removals."
        ),
        "{text}"
    );
    assert!(!rig.marker_exists());
    let events = rig
        .bench
        .history
        .events(&crate::history::Query::default())
        .unwrap();
    assert!(events.iter().any(|e| e.kind == "pkg"), "{events:?}");
    assert!(events.iter().any(|e| e.kind == "upd"), "{events:?}");
}

#[test]
fn a_failed_installation_keeps_the_marker_for_the_recovery() {
    let rig = Rig::new();
    simulate(&rig.bench.runner, ONE);
    answer(&rig.bench.runner, DIST, 100, "E: broken\n");
    let _busy = rig.busy_aio();
    let failure = rig.run().unwrap_err();
    assert!(!failure.safe);
    assert_eq!(
        failure.error.message(),
        "apt transaction failed: The apt dist-upgrade (--no-remove) failed with exit status 100."
    );
    let sent = rig.sent();
    let (level, title, text) = sent.last().unwrap();
    assert_eq!(
        (*level, title.as_str()),
        (
            Level::Alert(crate::notify::Why::ActionNeeded("axiom status")),
            "AXIOM apt transaction failed"
        )
    );
    assert_eq!(
        text,
        "The apt dist-upgrade (--no-remove) failed with exit status 100. The run marker is retained for recovery."
    );
    assert!(rig.marker_exists());
}

#[test]
fn an_aio_that_is_not_safe_blocks_the_apt_work() {
    let mut rig = Rig::new();
    let file = rig.bench.dir.path().join("facts");
    std::fs::create_dir_all(rig.bench.paths.state_dir()).unwrap();
    std::fs::write(&file, "").unwrap();
    rig.facts = Facts::at(file);
    simulate(&rig.bench.runner, ONE);
    // the mastercontainer does not run: AIO is unavailable and no backup is possible
    disk(&rig.bench, 40);
    answer(
        &rig.bench.runner,
        "docker inspect --format {{.State.Running}} nextcloud-aio-mastercontainer",
        0,
        "false\n",
    );
    let failure = rig.run().unwrap_err();
    assert!(!failure.safe);
    assert_eq!(
        failure.error.message(),
        "AIO is not in a verified safe state; apt updates were not started."
    );
    assert!(
        rig.titles()
            .contains(&"AXIOM updates blocked by AIO state".to_owned())
    );
    assert!(!rig.calls().iter().any(|c| c == DIST));
    // V-172: the report can say why the Docker updates are missing.
    assert!(
        rig.facts
            .read()
            .contains("docker_postponed\tthe AIO backup is not confirmed"),
        "{}",
        rig.facts.read()
    );
}

#[test]
fn a_failed_late_stage_is_safe_only_if_the_world_is_settled() {
    // V-205: `safe` is read from AIO and the system after the failure.
    let rig = Rig::new();
    let env = rig.env(rig.bench.runner.as_ref());
    let clock = || 0;
    let sleep = |_: Duration| {};
    let has_tool = |_: &str| false;
    let updates = Updates::new(
        &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
    );
    assert!(updates.world_is_settled(), "idle AIO, healthy system");
    answer(
        &rig.bench.runner,
        "systemctl is-system-running",
        1,
        "degraded\n",
    );
    assert!(!updates.world_is_settled(), "the system is not healthy");
    let failure = updates.abort(
        "Title",
        "Detail.",
        "Message",
        updates.world_is_settled(),
        crate::notify::Why::ServiceDown,
    );
    assert!(!failure.safe);
}

#[test]
fn a_docker_transaction_that_cannot_stop_aio_changes_nothing() {
    let rig = Rig::new();
    answer(
        &rig.bench.runner,
        "docker inspect --format {{.State.Running}} nextcloud-aio-mastercontainer",
        0,
        "false\n",
    );
    let env = rig.env(rig.bench.runner.as_ref());
    let clock = || NOW;
    let sleep = |_: Duration| {};
    let has_tool = |_: &str| false;
    let mut updates = Updates::new(
        &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
    );
    let result = updates.docker_transaction(&rig.maintenance);
    assert!(matches!(result, Err(aio::Transaction::Failed)));
    assert!(
        updates
            .apply_reason
            .starts_with("Could not safely stop AIO before Docker/containerd updates: "),
        "{}",
        updates.apply_reason
    );
    assert!(updates.aio_stopped, "the run still has to look at AIO");
    assert!(
        !rig.calls()
            .iter()
            .any(|c| c == DIST || c.contains("compose"))
    );
}

#[test]
fn a_docker_transaction_needs_the_aio_repository() {
    let rig = Rig::new();
    let _busy = rig.busy_aio();
    let env = rig.env(rig.bench.runner.as_ref());
    let clock = || NOW;
    let sleep = |_: Duration| {};
    let has_tool = |_: &str| false;
    let mut updates = Updates::new(
        &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
    );
    match updates.docker_transaction(&rig.maintenance) {
        Err(aio::Transaction::Busy(reason)) => assert_eq!(
            reason,
            "The AIO Borg repository became busy before Docker maintenance."
        ),
        _ => panic!("expected a busy repository"),
    }
    assert!(!updates.aio_stopped);
}

#[test]
fn the_freshness_of_the_backup_marker() {
    let zone = TimeZone::get("Europe/Berlin").unwrap();
    let stamp = |s: i64| Some(format!("format=1\ntimestamp={s}\nhostname=h\nrun_id=r\n"));
    assert!(freshness(stamp(NOW - 60).as_deref(), NOW, &zone).today);
    assert!(!freshness(stamp(NOW - 2 * 86_400).as_deref(), NOW, &zone).today);
    let future = freshness(stamp(NOW + 60).as_deref(), NOW, &zone);
    assert_eq!(
        (future.today, future.reason.as_str()),
        (
            false,
            "The backup success marker timestamp is in the future."
        )
    );
    assert_eq!(
        freshness(None, NOW, &zone).reason,
        "No confirmed successful backup is recorded."
    );
    assert_eq!(
        freshness(Some("format=1\n"), NOW, &zone).reason,
        "The backup success marker has no readable time."
    );
}

#[test]
fn aio_backup_run_reports_an_unconfirmed_backup() {
    let rig = Rig::new();
    disk(&rig.bench, 40);
    answer(
        &rig.bench.runner,
        "docker inspect --format {{.State.Running}} nextcloud-aio-mastercontainer",
        0,
        "false\n",
    );
    let env = rig.env(rig.bench.runner.as_ref());
    let clock = || NOW;
    let sleep = |_: Duration| {};
    let has_tool = |_: &str| false;
    let mut updates = Updates::new(
        &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
    );
    let failure = updates.aio_backup_run(&rig.maintenance).unwrap_err();
    assert!(!failure.safe);
    assert!(
        failure
            .error
            .message()
            .starts_with("Nextcloud AIO backup could not be confirmed: AIO did not reach idle before the daily backup."),
        "{}",
        failure.error.message()
    );
    assert!(
        rig.titles()
            .contains(&"Nextcloud AIO backup not confirmed".to_owned())
    );
}

#[test]
fn a_failed_aio_backup_with_a_running_aio_leaves_a_safe_marker() {
    // V-184: the step failed but AIO runs; `updates` and `reboot` must not be
    // blocked by an unsafe marker for the rest of the night.
    let rig = Rig::new();
    disk(&rig.bench, 40);
    idle_routes(&rig.bench.runner);
    let env = rig.env(rig.bench.runner.as_ref());
    let clock = || NOW;
    let sleep = |_: Duration| {};
    let has_tool = |_: &str| false;
    let mut updates = Updates::new(
        &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
    );
    let failure = updates.aio_backup_run(&rig.maintenance).unwrap_err();
    assert!(failure.safe, "{}", failure.error.message());
}

mod aio_record;

mod check_command;

mod version_hints;

#[test]
fn the_candidate_tag_stays_when_the_state_after_the_update_is_unknown() {
    let rig = Rig::new();
    let r = &rig.bench.runner;
    let old = format!("sha256:{}", "a".repeat(64));
    let format = "{{.Name}}|{{.Config.Image}}|{{.Image}}|{{index .Config.Labels \"com.docker.compose.project.config_files\"}}|{{index .Config.Labels \"com.docker.compose.service\"}}|{{index .Config.Labels \"com.docker.compose.project\"}}|{{index .Config.Labels \"org.opencontainers.image.version\"}}";
    answer(r, "docker ps --format {{.Names}}", 0, "web\n");
    answer(
        r,
        &format!("docker inspect --format {format} web"),
        0,
        &format!("/web|img:1|{old}|||\n"),
    );
    answer(
        r,
        &format!("docker tag {old} axiom-rollback/web:candidate"),
        0,
        "",
    );
    answer(r, "docker rmi axiom-rollback/web:candidate", 0, "");
    let env = rig.env(rig.bench.runner.as_ref());
    let mut rollback = rollback::Rollback::new(&env);
    rollback.snapshot().unwrap();
    // After the update Docker cannot be asked: nothing may be deleted.
    answer(r, "docker ps --format {{.Names}}", 1, "");
    rollback.finish(NOW);
    assert!(rig.calls().iter().any(|c| c.contains("candidate")));
    assert!(!rig.calls().iter().any(|c| c.contains("rmi")));
}

/// A rollback snapshot of the container `web` (image `old`), ready for `finish`.
fn rollback_rig(rig: &Rig, old: &str) -> String {
    let r = &rig.bench.runner;
    let format = "{{.Name}}|{{.Config.Image}}|{{.Image}}|{{index .Config.Labels \"com.docker.compose.project.config_files\"}}|{{index .Config.Labels \"com.docker.compose.service\"}}|{{index .Config.Labels \"com.docker.compose.project\"}}|{{index .Config.Labels \"org.opencontainers.image.version\"}}";
    answer(r, "docker ps --format {{.Names}}", 0, "web\n");
    answer(
        r,
        &format!("docker inspect --format {format} web"),
        0,
        &format!("/web|img:1|{old}|||\n"),
    );
    answer(
        r,
        &format!("docker tag {old} axiom-rollback/web:candidate"),
        0,
        "",
    );
    answer(r, "docker rmi axiom-rollback/web:candidate", 0, "");
    format.to_owned()
}

#[test]
fn the_candidate_tag_goes_when_the_image_did_not_change() {
    let rig = Rig::new();
    let old = format!("sha256:{}", "a".repeat(64));
    let format = rollback_rig(&rig, &old);
    let env = rig.env(rig.bench.runner.as_ref());
    let mut rollback = rollback::Rollback::new(&env);
    rollback.snapshot().unwrap();
    answer(
        &rig.bench.runner,
        &format!("docker inspect --format {format} web"),
        0,
        &format!("/web|img:1|{old}|||\n"),
    );
    rollback.finish(NOW);
    assert!(rig.calls().iter().any(|c| c.contains("rmi")));
    assert!(!rig.calls().iter().any(|c| c.contains(":previous")));
    // A second call does nothing more.
    let before = rig.calls().len();
    rollback.finish(NOW);
    assert_eq!(rig.calls().len(), before);
}

#[test]
fn a_changed_image_keeps_the_old_one_as_previous_and_is_recorded() {
    let rig = Rig::new();
    let old = format!("sha256:{}", "a".repeat(64));
    let new = format!("sha256:{}", "b".repeat(64));
    let format = rollback_rig(&rig, &old);
    let r = &rig.bench.runner;
    let env = rig.env(r.as_ref());
    let mut rollback = rollback::Rollback::new(&env);
    rollback.snapshot().unwrap();
    answer(
        r,
        &format!("docker inspect --format {format} web"),
        0,
        &format!("/web|img:1|{new}|||\n"),
    );
    answer(
        r,
        &format!("docker tag {old} axiom-rollback/web:previous"),
        0,
        "",
    );
    rollback.finish(NOW);
    assert!(
        rig.calls()
            .iter()
            .any(|c| c.contains(&format!("tag {old} axiom-rollback/web:previous")))
    );
    assert!(rig.calls().iter().any(|c| c.contains("rmi")));
    let record = rig.bench.read("var/lib/axiom/image-rollback.tsv");
    assert!(record.starts_with("web\timg:1\t"), "{record}");
    assert!(record.contains(&"a".repeat(12)) && record.contains(&"b".repeat(12)));
}

#[test]
fn observing_the_restart_names_changed_containers_and_touches_nothing() {
    let rig = Rig::new();
    let old = format!("sha256:{}", "a".repeat(64));
    let new = format!("sha256:{}", "b".repeat(64));
    let format = rollback_rig(&rig, &old);
    let r = &rig.bench.runner;
    let env = rig.env(r.as_ref());
    let mut rollback = rollback::Rollback::new(&env);
    rollback.snapshot().unwrap();
    assert!(rollback.save_pending(NOW));
    let calls_before = rig.calls().len();
    answer(
        r,
        &format!("docker inspect --format {format} web"),
        0,
        &format!("/web|img:1|{new}|||\n"),
    );
    let mut observer = rollback::Rollback::new(&env);
    let changed = observer.observe(NOW, 30 * 3600);
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].name, "web");
    assert_eq!(changed[0].id, "b".repeat(12));
    let later: Vec<String> = rig.calls().into_iter().skip(calls_before).collect();
    assert!(
        later
            .iter()
            .all(|c| c.contains("ps") || c.contains("inspect")),
        "{later:?}"
    );
    // The record stays for the update stage.
    let mut stage = rollback::Rollback::new(&env);
    assert!(stage.load_pending(NOW, 30 * 3600).is_ok());
    // Without a record nothing is observed.
    stage.clear_pending();
    assert!(
        rollback::Rollback::new(&env)
            .observe(NOW, 30 * 3600)
            .is_empty()
    );
}

#[test]
fn old_rollback_images_are_removed_after_three_days() {
    let rig = Rig::new();
    let day = |ago: i64| {
        jiff::Timestamp::from_second(NOW - ago * 86_400)
            .unwrap()
            .to_zoned_datetime(jiff::tz::TimeZone::UTC)
            .strftime("%Y-%m-%d")
            .to_string()
    };
    rig.bench.write(
        "var/lib/axiom/image-rollback.tsv",
        &format!(
            "old\timg:1\ta\tb\t{}\t\t\t\nfresh\timg:2\ta\tb\t{}\t\t\t\n",
            day(4),
            day(3)
        ),
    );
    let r = &rig.bench.runner;
    answer(
        r,
        "docker image ls --quiet axiom-rollback/old:previous",
        0,
        "abc\n",
    );
    answer(
        r,
        "docker image ls --quiet axiom-rollback/fresh:previous",
        0,
        "def\n",
    );
    answer(r, "docker rmi axiom-rollback/old:previous", 0, "");
    let env = rig.env(r.as_ref());
    rollback::Rollback::new(&env).expire(NOW);
    let record = rig.bench.read("var/lib/axiom/image-rollback.tsv");
    assert!(record.starts_with("fresh\t"), "{record}");
    assert!(!record.contains("old\t"), "{record}");
}

#[test]
fn a_new_image_that_docker_keeps_restarting_is_named() {
    let rig = Rig::new();
    let old = format!("sha256:{}", "a".repeat(64));
    let new = format!("sha256:{}", "b".repeat(64));
    let format = rollback_rig(&rig, &old);
    let r = &rig.bench.runner;
    let env = rig.env(r.as_ref());
    let mut rollback = rollback::Rollback::new(&env);
    rollback.snapshot().unwrap();
    let count = |n: &str| {
        answer(r, "docker inspect --format {{.RestartCount}} web", 0, n);
    };
    // The same image: restarts are not the update's fault.
    count("7\n");
    assert!(rollback.restarting(3).is_empty());
    answer(
        r,
        &format!("docker inspect --format {format} web"),
        0,
        &format!("/web|img:1|{new}|||\n"),
    );
    count("2\n");
    assert!(rollback.restarting(3).is_empty());
    count("3\n");
    assert_eq!(rollback.restarting(3), ["web"]);
}

#[test]
fn a_container_that_is_gone_after_the_update_gets_its_old_image_back() {
    // V-200: `compose up -d` removed `web` and could not create the new one
    // (port conflict); the old revert only looked at containers that exist.
    let rig = Rig::new();
    let r = &rig.bench.runner;
    let old = format!("sha256:{}", "a".repeat(64));
    let format = "{{.Name}}|{{.Config.Image}}|{{.Image}}|{{index .Config.Labels \"com.docker.compose.project.config_files\"}}|{{index .Config.Labels \"com.docker.compose.service\"}}|{{index .Config.Labels \"com.docker.compose.project\"}}|{{index .Config.Labels \"org.opencontainers.image.version\"}}";
    answer(r, "docker ps --format {{.Names}}", 0, "web\n");
    answer(
        r,
        &format!("docker inspect --format {format} web"),
        0,
        &format!("/web|img:1|{old}|/srv/a/compose.yml|web|a|\n"),
    );
    answer(
        r,
        &format!("docker tag {old} axiom-rollback/web:candidate"),
        0,
        "",
    );
    let env = rig.env(r.as_ref());
    let mut rollback = rollback::Rollback::new(&env);
    rollback.snapshot().unwrap();
    // After the update no container runs.
    answer(r, "docker ps --format {{.Names}}", 0, "");
    answer(r, "docker tag axiom-rollback/web:candidate img:1", 0, "");
    answer(
        r,
        "docker compose -p a -f /srv/a/compose.yml up -d --no-deps --force-recreate --pull never web",
        0,
        "",
    );
    let reverted = rollback.revert();
    assert_eq!(reverted.done, ["web"]);
    assert!(reverted.failed.is_empty());
}

#[test]
fn a_group_whose_backup_failed_starts_with_its_old_images() {
    // V-212: only the containers of the failed group get their reference
    // back on the old image; others and a missing pull are left alone.
    let rig = Rig::new();
    let r = &rig.bench.runner;
    let old = format!("sha256:{}", "a".repeat(64));
    rig.bench.write(
        "var/lib/axiom/image-pending.tsv",
        &format!(
            "# pulled {NOW}\nweb\timg:1\t{old}\t/srv/a/compose.yml\tweb\ta\nother\timg:2\t{old}\t/srv/b/compose.yml\tother\tb\n"
        ),
    );
    answer(r, "docker tag axiom-rollback/web:candidate img:1", 0, "");
    let env = rig.env(r.as_ref());
    containers::hold_old_images(&env, &["/srv/a/compose.yml".to_owned()], NOW);
    let calls: Vec<String> = rig.calls();
    assert!(
        calls
            .iter()
            .any(|c| c == "docker tag axiom-rollback/web:candidate img:1"),
        "{calls:?}"
    );
    assert!(!calls.iter().any(|c| c.contains("other")), "{calls:?}");
    // Without a pulled update nothing happens.
    let quiet = Rig::new();
    let env = quiet.env(quiet.bench.runner.as_ref());
    containers::hold_old_images(&env, &["/srv/a/compose.yml".to_owned()], NOW);
    assert!(quiet.calls().is_empty(), "{:?}", quiet.calls());
}

#[test]
fn without_an_answer_from_docker_nothing_is_reverted() {
    let rig = Rig::new();
    let r = &rig.bench.runner;
    let old = format!("sha256:{}", "a".repeat(64));
    let format = rollback_rig(&rig, &old);
    let env = rig.env(r.as_ref());
    let mut rollback = rollback::Rollback::new(&env);
    rollback.snapshot().unwrap();
    let _ = format;
    answer(r, "docker ps --format {{.Names}}", 1, "");
    let reverted = rollback.revert();
    assert!(reverted.done.is_empty() && reverted.failed.is_empty());
}

#[test]
fn when_the_old_image_cannot_be_kept_the_candidate_tag_stays() {
    let rig = Rig::new();
    let old = format!("sha256:{}", "a".repeat(64));
    let new = format!("sha256:{}", "b".repeat(64));
    let format = rollback_rig(&rig, &old);
    let r = &rig.bench.runner;
    let env = rig.env(r.as_ref());
    let mut rollback = rollback::Rollback::new(&env);
    rollback.snapshot().unwrap();
    answer(
        r,
        &format!("docker inspect --format {format} web"),
        0,
        &format!("/web|img:1|{new}|||\n"),
    );
    answer(
        r,
        &format!("docker tag {old} axiom-rollback/web:previous"),
        1,
        "",
    );
    rollback.finish(NOW);
    assert!(!rig.calls().iter().any(|c| c.contains("rmi")));
}

mod containers_two_phase;

#[test]
fn update_kinds_are_read_from_only_and_skip() {
    let all = Kinds::ALL;
    assert_eq!(Kinds::parse(&[]), Ok(all));
    assert_eq!(
        Kinds::parse(&["--only", "containers"]),
        Ok(Kinds {
            system: false,
            containers: true
        })
    );
    assert_eq!(
        Kinds::parse(&["--skip", "containers"]),
        Ok(Kinds {
            system: true,
            containers: false
        })
    );
    assert_eq!(Kinds::parse(&["--only", "system,containers"]), Ok(all));
    assert!(Kinds::parse(&["--skip", "system,containers"]).is_err());
    assert!(
        Kinds::parse(&["--only", "watchtower"])
            .unwrap_err()
            .contains("unknown update kind")
    );
    assert!(Kinds::parse(&["--only"]).is_err());
}

mod apt_job;

fn env_of<'a>(bench: &'a crate::testing::Bench, facts: &'a crate::record::Facts) -> Env<'a> {
    Env {
        paths: &bench.paths,
        runner: &bench.runner,
        logger: &bench.logger,
        notify: &bench.notify,
        history: None,
        facts,
        now: NOW,
        zone: TimeZone::UTC,
        nightly_run_id: None,
        aio: bench.aio(),
    }
}

/// V-276: a service in a restart loop counts as "running" for Compose; a
/// container that exited before stays out of the judgement.
#[test]
fn a_service_that_does_not_stay_up_after_the_start_is_reported() {
    let bench = crate::testing::Bench::new();
    let files = vec!["/opt/a/compose.yml".to_owned()];
    let line = |state: &str, status: &str| {
        format!(
            "web|{state}|{status}|/opt/a/compose.yml\nold|exited|Exited (1) 2 days ago|/opt/a/compose.yml\n"
        )
    };
    let ps = "docker ps -a --format {{.Names}}|{{.State}}|{{.Status}}|{{.Label \"com.docker.compose.project.config_files\"}}";
    let facts = crate::record::Facts::none();
    let slept = std::cell::Cell::new(0);
    let sleep = |_: std::time::Duration| slept.set(slept.get() + 1);

    bench.route(ps, &line("running", "Up 2 minutes"));
    super::containers::report_not_staying_up(&env_of(&bench, &facts), &files, &sleep);
    assert!(bench.notify.sent().is_empty());

    let bench = crate::testing::Bench::new();
    bench.route(ps, &line("restarting", "Restarting (1) 3 seconds ago"));
    super::containers::report_not_staying_up(&env_of(&bench, &facts), &files, &sleep);
    let sent = bench.notify.sent();
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0].2.contains("web") && !sent[0].2.contains("old"),
        "{}",
        sent[0].2
    );
    assert!(slept.get() > 0);
}

/// V-298: a server without Nextcloud AIO.
mod without_aio;

/// V-407: the failure paths of the stages after the packages and of the run.
mod failures;

/// V-407: the AIO part with a backup that runs.
mod aio_backup;

#[test]
fn a_group_with_a_pulled_update_starts_with_its_old_images_and_keeps_the_new_ones() {
    // V-459: held for the one start, then pointed to the pulled image again.
    let rig = Rig::new();
    let r = &rig.bench.runner;
    let old = format!("sha256:{}", "a".repeat(64));
    let new = format!("sha256:{}", "b".repeat(64));
    rig.bench.write(
        "var/lib/axiom/image-pending.tsv",
        &format!("# pulled {NOW}\nweb\timg:1\t{old}\t/srv/a/compose.yml\tweb\ta\n"),
    );
    answer(r, "docker image inspect --format {{.Id}} img:1", 0, &new);
    answer(r, "docker tag axiom-rollback/web:candidate img:1", 0, "");
    answer(r, &format!("docker tag {new} img:1"), 0, "");
    let env = rig.env(r.as_ref());
    let files = ["/srv/a/compose.yml".to_owned()];
    let during = containers::start_with_old_images(&env, &files, NOW, || rig.calls());
    let during = during.expect("the images can be held");
    let tags = |calls: &[String]| {
        calls
            .iter()
            .filter(|c| c.starts_with("docker tag "))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(
        tags(&during),
        ["docker tag axiom-rollback/web:candidate img:1"]
    );
    assert_eq!(tags(&rig.calls())[1], format!("docker tag {new} img:1"));

    // An image that cannot be held: nothing is started, nothing stays moved.
    let failing = Rig::new();
    failing.bench.write(
        "var/lib/axiom/image-pending.tsv",
        &format!("# pulled {NOW}\nweb\timg:1\t{old}\t/srv/a/compose.yml\tweb\ta\n"),
    );
    answer(
        &failing.bench.runner,
        "docker image inspect --format {{.Id}} img:1",
        0,
        &new,
    );
    answer(
        &failing.bench.runner,
        "docker tag axiom-rollback/web:candidate img:1",
        1,
        "",
    );
    answer(
        &failing.bench.runner,
        &format!("docker tag {new} img:1"),
        0,
        "",
    );
    let env = failing.env(failing.bench.runner.as_ref());
    assert!(containers::start_with_old_images(&env, &files, NOW, || ()).is_none());
}

#[test]
fn only_an_image_that_was_really_pulled_is_held_or_counted() {
    // Incident 2026-12-27: the record holds every running container, so every
    // group counted as updated and stood while Borg read.
    let rig = Rig::new();
    let r = &rig.bench.runner;
    let old = format!("sha256:{}", "a".repeat(64));
    let new = format!("sha256:{}", "b".repeat(64));
    let pinned = "redis:7@sha256:0123";
    rig.bench.write(
        "var/lib/axiom/image-pending.tsv",
        &format!(
            "# pulled {NOW}\nweb\timg:1\t{old}\t/srv/a/compose.yml\tweb\ta\ndb\t{pinned}\t{old}\t/srv/b/compose.yml\tdb\tb\n"
        ),
    );
    answer(r, "docker image inspect --format {{.Id}} img:1", 0, &new);
    answer(
        r,
        &format!("docker image inspect --format {{{{.Id}}}} {pinned}"),
        0,
        &old,
    );
    answer(r, "docker tag axiom-rollback/web:candidate img:1", 0, "");
    answer(r, &format!("docker tag {new} img:1"), 0, "");
    let env = rig.env(r.as_ref());
    let updated = ["/srv/a/compose.yml".to_owned()];
    let unchanged = ["/srv/b/compose.yml".to_owned()];
    assert!(containers::has_pulled(&env, &updated, NOW));
    assert!(!containers::has_pulled(&env, &unchanged, NOW));
    // Together they are held: the unchanged one needs no tag.
    let both = [updated[0].clone(), unchanged[0].clone()];
    assert!(containers::start_with_old_images(&env, &both, NOW, || ()).is_some());
    let calls = rig.calls();
    assert!(
        !calls
            .iter()
            .any(|c| c.starts_with("docker tag ") && c.contains("redis")),
        "{calls:?}"
    );
}

/// V-645, V-647: a tag removed by hand leaves the way back without another
/// try; the digest stays to pull the image again.
#[test]
fn a_way_back_that_is_gone_keeps_only_its_digest() {
    let rig = Rig::new();
    let digest = format!("img@sha256:{}", "c".repeat(64));
    rig.bench.write(
        "var/lib/axiom/image-rollback.tsv",
        &format!(
            "kept\timg:1\ta\tb\t2026-01-01\t\t\t\t{digest}\nlost\timg:2\ta\tb\t2026-01-01\t\t\t\t\n"
        ),
    );
    let r = &rig.bench.runner;
    answer(
        r,
        "docker image ls --quiet axiom-rollback/kept:previous",
        0,
        "",
    );
    answer(
        r,
        "docker image ls --quiet axiom-rollback/lost:previous",
        0,
        "",
    );
    let env = rig.env(r.as_ref());
    rollback::Rollback::new(&env).expire(NOW);
    let record = rig.bench.read("var/lib/axiom/image-rollback.tsv");
    assert!(!record.contains("lost\t"), "{record}");
    assert!(record.ends_with(&format!("{digest}\tgone\n")), "{record}");
    assert!(rollback::missing_old_images(&env).is_empty());
    let mut out = Vec::new();
    rollback::show(&env, &mut out).unwrap();
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains(&format!("docker pull {digest}")), "{out}");
    assert!(
        out.contains("docker tag ") && out.contains(" img:1"),
        "{out}"
    );
}

/// V-644, V-658, V-652: stopped containers of no project and images nothing
/// names go; a managed project that is down keeps its images, one built here
/// stays.
#[test]
fn the_cleanup_removes_what_nothing_uses() {
    let rig = Rig::new();
    let r = &rig.bench.runner;
    answer(
        r,
        STOPPED,
        0,
        "lonely|\nweb-1|web\nnextcloud-aio-borgbackup|\n",
    );
    answer(r, "docker rm lonely", 0, "");
    answer(
        r,
        "docker image ls --no-trunc --quiet",
        0,
        "a\nb\nc\nd\ne\n",
    );
    answer(r, "docker ps -a -q --no-trunc", 0, "x\n");
    answer(r, "docker inspect --format {{.Image}} x", 0, "a\n");
    answer(
        r,
        "docker compose -f /srv/a/compose.yml config --images",
        0,
        "docker.io/library/down\n",
    );
    let format =
        "docker image inspect --format {{.Id}}\t{{json .RepoTags}}\t{{json .RepoDigests}} b c d e";
    answer(
        r,
        format,
        0,
        concat!(
            "b\t[\"down:latest\"]\t[\"down@sha256:1\"]\n",
            "c\t[\"built:latest\"]\t[]\n",
            "d\t[\"axiom-rollback/web:previous\"]\t[\"web@sha256:2\"]\n",
            "e\t[\"old:1\"]\t[\"old@sha256:3\"]\n",
        ),
    );
    answer(r, "docker manifest inspect old@sha256:3", 0, "{}");
    answer(r, "docker rmi old:1", 0, "");
    answer(r, "docker image prune -f", 0, "");
    answer(r, "docker builder prune -a -f", 0, "Total:\t1.5GB\n");
    let (logger, log) = crate::testing::chatty_logger();
    let mut env = rig.env(r.as_ref());
    env.logger = &logger;
    let clock = || NOW;
    let sleep = |_: Duration| {};
    let has_tool = |_: &str| false;
    Updates::new(
        &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
    )
    .clean_docker();
    let ran: Vec<String> = r
        .calls()
        .iter()
        .map(crate::exec::Command::display)
        .collect();
    assert!(ran.contains(&"docker rm lonely".to_owned()), "{ran:?}");
    assert_eq!(
        ran.iter().filter(|c| c.starts_with("docker rmi")).count(),
        1,
        "{ran:?}"
    );
    let text = log.text();
    assert!(text.contains("Removed unused images: old:1"), "{text}");
    assert!(text.contains("build cache: 1.5GB"), "{text}");
}
