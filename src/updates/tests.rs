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
                ignored_units: Vec::new(),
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
fn a_needed_unit_from_the_operators_list_does_not_stop_the_run() {
    let mut rig = Rig::new();
    failed_unit(&rig, "docker.service");
    rig.lists.ignored_units = vec!["docker.service".to_owned()];
    simulate(&rig.bench.runner, NONE);
    rig.run().unwrap();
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

mod aio_record {
    use super::*;
    use crate::history::Query;

    #[test]
    fn the_nextcloud_version_reaches_the_report_after_a_failed_aio_backup() {
        // 2026-12-20: the AIO backup failed, AIO updated its containers anyway;
        // the version was announced but missing from the night's message (V-169).
        let mut rig = Rig::new();
        let file = rig.bench.dir.path().join("facts");
        std::fs::create_dir_all(rig.bench.paths.state_dir()).unwrap();
        std::fs::write(&file, "").unwrap();
        rig.facts = Facts::at(file);
        let env = rig.env(rig.bench.runner.as_ref());
        let clock = || NOW;
        let sleep = |_: Duration| {};
        let has_tool = |_: &str| false;
        let updates = Updates::new(
            &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
        );
        updates.record_version_fact("32.0.1", "32.0.2");
        assert_eq!(rig.facts.read(), "nextcloud_version\t32.0.1|32.0.2\n");
    }

    const OLD: &str = "sha256:aaaaaaaaaaaa1111111111111111111111111111111111111111111111111111";
    const NEW: &str = "sha256:bbbbbbbbbbbb2222222222222222222222222222222222222222222222222222";
    const NC: &str = "nextcloud-aio-nextcloud";

    fn snapshot(version: &str, image: &str) -> aio::Snapshot {
        aio::Snapshot {
            version: version.to_owned(),
            images: vec![(NC.to_owned(), image.to_owned())],
            labels: Vec::new(),
        }
    }

    fn reconcile(rig: &Rig, before: &aio::Snapshot, now: &aio::Snapshot) -> String {
        let env = rig.env(rig.bench.runner.as_ref());
        let clock = || NOW;
        let sleep = |_: Duration| {};
        let has_tool = |_: &str| false;
        let updates = Updates::new(
            &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
        );
        updates.reconcile_aio(before, now)
    }

    fn updated(rig: &Rig) -> Vec<String> {
        let query = Query {
            kind: Some("ctu".to_owned()),
            since: None,
            until: None,
        };
        rig.bench
            .history
            .events(&query)
            .unwrap()
            .iter()
            .map(|e| {
                format!(
                    "{} {}",
                    e.data["n"].as_str().unwrap(),
                    e.data["v"].as_str().unwrap()
                )
            })
            .collect()
    }

    /// 2026-12-18: AIO updated Nextcloud (35.0.3 to 35.0.4) in a run that
    /// failed on the unhealthy state before its second snapshot. The next
    /// run starts on 35.0.4, so only the record of the last run can show it.
    #[test]
    fn an_update_in_a_run_that_failed_is_found_by_the_next_run() {
        let rig = Rig::new();
        std::fs::write(
            rig.bench.paths.aio_record_file(),
            format!("nextcloud\t35.0.3\nimage\t{NC}\t{OLD}\n"),
        )
        .unwrap();
        let start = snapshot("35.0.4", NEW);
        assert_eq!(reconcile(&rig, &start, &start), "35.0.3");
        assert_eq!(updated(&rig), ["nextcloud-aio-nextcloud bbbbbbbbbbbb"]);
        let record = std::fs::read_to_string(rig.bench.paths.aio_record_file()).unwrap();
        assert_eq!(record, format!("nextcloud\t35.0.4\nimage\t{NC}\t{NEW}\n"));
        assert_eq!(reconcile(&rig, &start, &start), "35.0.4");
        assert_eq!(updated(&rig).len(), 1, "reported once");
    }

    #[test]
    fn without_a_record_the_start_of_the_run_is_the_reference() {
        let rig = Rig::new();
        let unchanged = snapshot("35.0.3", OLD);
        assert_eq!(reconcile(&rig, &unchanged, &unchanged), "35.0.3");
        assert!(updated(&rig).is_empty(), "the first run only saves");
        std::fs::remove_file(rig.bench.paths.aio_record_file()).unwrap();
        assert_eq!(
            reconcile(&rig, &unchanged, &snapshot("35.0.4", NEW)),
            "35.0.3"
        );
        assert_eq!(updated(&rig).len(), 1);
    }

    #[test]
    fn an_unreadable_version_keeps_the_recorded_one() {
        let rig = Rig::new();
        std::fs::write(
            rig.bench.paths.aio_record_file(),
            format!("nextcloud\t35.0.3\nimage\t{NC}\t{OLD}\n"),
        )
        .unwrap();
        let blind = snapshot("unknown", OLD);
        assert_eq!(reconcile(&rig, &blind, &blind), "35.0.3");
        let record = std::fs::read_to_string(rig.bench.paths.aio_record_file()).unwrap();
        assert!(record.starts_with("nextcloud\t35.0.3\n"), "{record}");
    }
}

mod check_command {
    use super::*;
    use crate::testing::Bench;

    fn run(b: &Bench) -> (Result<(), String>, String) {
        let facts = crate::record::Facts::none();
        let env = Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            notify: &b.notify,
            history: Some(&b.history),
            facts: &facts,
            now: NOW,
            zone: TimeZone::get("Europe/Berlin").unwrap(),
            nightly_run_id: None,
            aio: b.aio(),
        };
        let mut out = Vec::new();
        let result = check(&env, &mut out).map_err(|e| e.message().to_owned());
        (result, String::from_utf8(out).unwrap())
    }

    fn prepared() -> Bench {
        let b = Bench::new();
        b.route("docker info", "ok\n");
        b.route("docker compose version", "Docker Compose version v2\n");
        b
    }

    #[test]
    fn everything_in_place_is_ok_and_a_missing_backup_is_only_a_note() {
        let b = prepared();
        let (result, text) = run(&b);
        assert_eq!(result, Ok(()), "{text}");
        assert!(text.contains("[ok]   docker: the daemon answers\n"));
        assert!(text.contains("[ok]   compose: docker compose is available\n"));
        assert!(text.contains("[ok]   rollback: every recorded old image is kept\n"));
        assert!(text.contains("[note] backup: No confirmed successful backup is recorded."));
    }

    #[test]
    fn a_missing_compose_plugin_fails() {
        let b = prepared();
        b.route_exit("docker compose version", 1, "");
        let (result, text) = run(&b);
        assert_eq!(
            result,
            Err("1 precondition(s) of the updates are not met.".to_owned())
        );
        assert!(text.contains("[fail] compose: docker compose does not answer\n"));
    }

    #[test]
    fn a_recorded_old_image_that_is_gone_fails() {
        let b = prepared();
        b.write(
            "var/lib/axiom/image-rollback.tsv",
            "cinny\tref\told\tnew\t2026-12-11\t\t\t\n",
        );
        b.route_exit("docker image inspect axiom-rollback/cinny:previous", 1, "");
        let (result, text) = run(&b);
        assert!(result.is_err());
        assert!(
            text.contains("[fail] rollback: the old image is gone for: cinny\n"),
            "{text}"
        );
    }

    #[test]
    fn without_docker_nothing_else_is_checked() {
        let b = Bench::new();
        let (result, text) = run(&b);
        assert!(result.is_err());
        assert!(text.contains("[fail] docker: the daemon does not answer\n"));
        assert!(text.contains("[fail] compose: not checked (Docker is not reachable)\n"));
    }
}

mod version_hints {
    use super::*;

    fn inspect(rig: &Rig, version: &str) {
        answer(
            &rig.bench.runner,
            "docker inspect --type container --format {{index .Config.Labels \"org.opencontainers.image.version\"}} authelia",
            0,
            &format!("{version}\n"),
        );
    }

    fn hints(rig: &mut Rig) -> String {
        let file = rig.bench.dir.path().join("facts");
        std::fs::create_dir_all(rig.bench.paths.state_dir()).unwrap();
        std::fs::write(&file, "").unwrap();
        rig.facts = Facts::at(file);
        let env = rig.env(rig.bench.runner.as_ref());
        let clock = || NOW;
        let sleep = |_: Duration| {};
        let has_tool = |_: &str| false;
        let updates = Updates::new(
            &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
        );
        updates.version_hints();
        rig.facts.read()
    }

    #[test]
    fn the_first_night_only_records_and_a_jump_is_told_once() {
        let mut rig = Rig::new();
        crate::versions::install_examples(&rig.bench.paths).unwrap();
        rig.bench.write("etc/os-release", "VERSION_ID=\"13\"\n");
        inspect(&rig, "4.39.1");
        assert_eq!(hints(&mut rig), "");

        // A patch update is silent; a minor jump gives one hint.
        rig.bench.runner = Bench::new().runner;
        inspect(&rig, "4.40.0");
        let text = hints(&mut rig);
        assert!(
            text.contains("version_hint\tAuthelia 4.39.1 → 4.40.0 (minor jump; 'axiom versions notes authelia')"),
            "{text}"
        );
        assert_eq!(hints(&mut rig), "");

        // Debian is watched for major versions only.
        rig.bench.write("etc/os-release", "VERSION_ID=\"14\"\n");
        let text = hints(&mut rig);
        assert!(
            text.contains("Debian 13 → 14 (major jump; 'axiom versions notes debian')"),
            "{text}"
        );
        // The monitor's own record keeps what the night knows.
        let state = rig.bench.read("var/lib/axiom/versions-installed");
        assert!(state.contains("night.authelia=4.40.0\n"), "{state}");
    }
}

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
fn old_rollback_images_are_removed_after_two_weeks() {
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
            day(20),
            day(5)
        ),
    );
    let r = &rig.bench.runner;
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

mod containers_two_phase {
    use super::*;

    const FILE: &str = "/srv/a/compose.yml";
    const PS_ALL: &str = "docker ps -a --format {{.Names}}|{{.State}}|{{.Status}}|{{.Label \"com.docker.compose.project.config_files\"}}";
    const INSPECT: &str = "docker inspect --format {{.Name}}|{{.Config.Image}}|{{.Image}}|{{index .Config.Labels \"com.docker.compose.project.config_files\"}}|{{index .Config.Labels \"com.docker.compose.service\"}}|{{index .Config.Labels \"com.docker.compose.project\"}}|{{index .Config.Labels \"org.opencontainers.image.version\"}} web";

    fn old() -> String {
        format!("sha256:{}", "a".repeat(64))
    }

    fn new() -> String {
        format!("sha256:{}", "b".repeat(64))
    }

    fn pending(rig: &Rig, pulled: i64) {
        rig.bench.write(
            "var/lib/axiom/image-pending.tsv",
            &format!(
                "# pulled {pulled}\nweb\timg:1\t{}\t{FILE}\tweb\tproj\n",
                old()
            ),
        );
    }

    fn pulled_rig(rig: &Rig) {
        let r = &rig.bench.runner;
        answer(r, "docker ps --format {{.Names}}", 0, "web\n");
        answer(
            r,
            INSPECT,
            0,
            &format!("/web|img:1|{}|{FILE}|web|proj\n", old()),
        );
        answer(
            r,
            &format!("docker tag {} axiom-rollback/web:candidate", old()),
            0,
            "",
        );
    }

    fn pull_result(rig: &Rig) -> Result<(), String> {
        let env = rig.env(rig.bench.runner.as_ref());
        containers::pull(&env, &rig.lists, NOW, &|_| {})
    }

    fn stage(rig: &mut Rig) -> Result<(), RunFailure> {
        let file = rig.bench.dir.path().join("facts");
        std::fs::create_dir_all(rig.bench.paths.state_dir()).unwrap();
        std::fs::write(&file, "").unwrap();
        rig.facts = Facts::at(file);
        if !rig.bench.paths.backup_success_file().exists() {
            rig.bench.write(
                "var/lib/axiom/last-successful-backup",
                &format!("format=1\ntimestamp={NOW}\nhostname=h\nrun_id=r\n"),
            );
        }
        let env = rig.env(rig.bench.runner.as_ref());
        let clock = || NOW;
        let sleep = |_: Duration| {};
        let has_tool = |_: &str| false;
        let mut updates = Updates::new(
            &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
        );
        updates.container_stage()
    }

    #[test]
    fn a_successful_pull_records_the_images_for_the_restart() {
        let mut rig = Rig::new();
        rig.lists.compose = vec![FILE.to_owned()];
        pulled_rig(&rig);
        answer(
            &rig.bench.runner,
            &format!("docker compose -f {FILE} pull --ignore-buildable"),
            0,
            "",
        );
        pull_result(&rig).unwrap();
        let record = rig.bench.read("var/lib/axiom/image-pending.tsv");
        assert!(
            record.starts_with(&format!("# pulled {NOW}\nweb\timg:1\t")),
            "{record}"
        );
        assert!(!rig.calls().iter().any(|c| c.contains(" up ")));
    }

    #[test]
    fn a_failed_pull_ends_the_phase_and_keeps_the_rollback_images() {
        let mut rig = Rig::new();
        rig.lists.compose = vec![FILE.to_owned()];
        pulled_rig(&rig);
        // A record of an earlier night must not survive a failed pull.
        pending(&rig, NOW - 100);
        answer(
            &rig.bench.runner,
            &format!("docker compose -f {FILE} pull --ignore-buildable"),
            1,
            "",
        );
        let error = pull_result(&rig).unwrap_err();
        assert!(
            error.contains("docker compose pull failed for a (exit status 1)"),
            "{error}"
        );
        assert!(!rig.bench.paths.image_pending_file().exists());
        assert!(
            !rig.calls()
                .iter()
                .any(|c| c.contains("rmi") && c.contains(":previous"))
        );
    }

    /// 2026-12-21: `henrygd/beszel` answered "unauthorized" for a moment and
    /// one project stopped the container updates of all (V-220, V-221).
    const HUB_REFUSED: &str = "Image henrygd/beszel:latest Error unauthorized: authentication required\nError response from daemon: unauthorized: authentication required\n";

    #[test]
    fn a_hub_hiccup_is_tried_once_more_after_a_minute() {
        let mut rig = Rig::new();
        rig.lists.compose = vec![FILE.to_owned()];
        pulled_rig(&rig);
        rig.bench.runner.route(
            &format!("docker compose -f {FILE} pull --ignore-buildable"),
            crate::exec::Output::exited(1, "", HUB_REFUSED),
        );
        let slept = std::cell::RefCell::new(Vec::new());
        let env = rig.env(rig.bench.runner.as_ref());
        let error =
            containers::pull(&env, &rig.lists, NOW, &|p| slept.borrow_mut().push(p)).unwrap_err();
        assert_eq!(*slept.borrow(), [Duration::from_mins(1)]);
        let pulls = rig
            .calls()
            .iter()
            .filter(|c| c.contains(" pull --ignore-buildable"))
            .count();
        assert_eq!(pulls, 2);
        assert!(
            error.contains("a (unauthorized: authentication required)"),
            "{error}"
        );
    }

    #[test]
    fn one_project_that_cannot_be_pulled_does_not_stop_the_others() {
        const OTHER: &str = "/srv/b/compose.yml";
        let mut rig = Rig::new();
        rig.lists.compose = vec![FILE.to_owned(), OTHER.to_owned()];
        pulled_rig(&rig);
        rig.bench.runner.route(
            &format!("docker compose -f {FILE} pull --ignore-buildable"),
            crate::exec::Output::exited(1, "", "Error response from daemon: pull access denied"),
        );
        answer(
            &rig.bench.runner,
            &format!("docker compose -f {OTHER} pull --ignore-buildable"),
            0,
            "",
        );
        pull_result(&rig).unwrap();
        assert!(rig.bench.paths.image_pending_file().exists());
    }

    /// 2026-12-18: the update stage of the night failed at the AIO check
    /// after the backup had restarted the containers with the pulled
    /// images. The next pull must find, name and keep them before the record
    /// of the pull goes.
    #[test]
    fn a_night_that_did_not_finish_is_reported_by_the_next_pull() {
        let mut rig = Rig::new();
        rig.lists.compose = vec![FILE.to_owned()];
        pending(&rig, NOW - 24 * 3600);
        let r = &rig.bench.runner;
        answer(r, "docker ps --format {{.Names}}", 0, "web\n");
        answer(
            r,
            INSPECT,
            0,
            &format!("/web|img:1|{}|{FILE}|web|proj|v1.1.0\n", new()),
        );
        answer(
            r,
            &format!("docker tag {} axiom-rollback/web:previous", old()),
            0,
            "",
        );
        answer(r, "docker rmi axiom-rollback/web:candidate", 0, "");
        answer(
            r,
            &format!("docker tag {} axiom-rollback/web:candidate", new()),
            0,
            "",
        );
        answer(
            r,
            &format!("docker compose -f {FILE} pull --ignore-buildable"),
            1,
            "",
        );
        assert!(pull_result(&rig).is_err());
        assert!(
            rig.calls()
                .iter()
                .any(|c| c == &format!("docker tag {} axiom-rollback/web:previous", old())),
            "{:?}",
            rig.calls()
        );
        assert!(
            rig.titles()
                .contains(&"AXIOM found containers updated after an unfinished night".to_owned())
        );
        let query = crate::history::Query {
            kind: Some("ctu".to_owned()),
            since: None,
            until: None,
        };
        let events = rig.bench.history.events(&query).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data["n"], "web");
        assert_eq!(events[0].data["nv"], "v1.1.0");
        assert!(
            rig.bench
                .read("var/lib/axiom/image-rollback.tsv")
                .starts_with("web\t")
        );
    }

    #[test]
    fn a_running_project_outside_the_list_is_pulled_too() {
        let mut rig = Rig::new();
        rig.lists.compose = vec![FILE.to_owned()];
        pulled_rig(&rig);
        let other = rig.bench.write("opt/caddy/compose.yml", "");
        let other = other.display().to_string();
        answer(
            &rig.bench.runner,
            &format!("docker ps --format {}", containers::PROJECT_FORMAT),
            0,
            &format!("caddy|{other}|caddy\nweb|{FILE}|web\n"),
        );
        for call in [
            format!("docker compose -f {FILE} pull --ignore-buildable"),
            format!("docker compose -f {other} pull --ignore-buildable caddy"),
        ] {
            answer(&rig.bench.runner, &call, 0, "");
        }
        pull_result(&rig).unwrap();
        let calls = rig.calls();
        assert!(
            calls
                .iter()
                .any(|c| c.contains(&format!("-f {other} pull --ignore-buildable caddy"))),
            "{calls:?}"
        );
    }

    #[test]
    fn excluded_projects_are_not_pulled() {
        let mut rig = Rig::new();
        rig.lists.compose = vec![FILE.to_owned()];
        rig.lists.excluded = vec![FILE.to_owned()];
        pull_result(&rig).unwrap();
        assert!(
            !rig.calls().iter().any(|c| c.contains(" pull")),
            "{:?}",
            rig.calls()
        );
    }

    #[test]
    fn without_a_pending_pull_nothing_restarts() {
        let mut rig = Rig::new();
        rig.lists.compose = vec![FILE.to_owned()];
        stage(&mut rig).unwrap();
        assert!(rig.calls().is_empty());
        // A record of an earlier night is dropped.
        pending(&rig, NOW - 31 * 3600);
        stage(&mut rig).unwrap();
        assert!(rig.calls().is_empty());
        assert!(!rig.bench.paths.image_pending_file().exists());
    }

    #[test]
    fn a_healthy_restart_keeps_the_old_image_and_reports_the_update() {
        let mut rig = Rig::new();
        rig.lists.compose = vec![FILE.to_owned()];
        pending(&rig, NOW - 3600);
        let record = rig.bench.read("var/lib/axiom/image-pending.tsv");
        rig.bench.write(
            "var/lib/axiom/image-pending.tsv",
            &record.replace("\tproj\n", "\tproj\tv1.0.0\n"),
        );
        let r = &rig.bench.runner;
        answer(r, &format!("docker compose -f {FILE} up -d"), 0, "");
        answer(
            r,
            PS_ALL,
            0,
            &format!("web|running|Up 5 seconds (healthy)|{FILE}\n"),
        );
        answer(r, "docker ps --format {{.Names}}", 0, "web\n");
        answer(
            r,
            INSPECT,
            0,
            &format!("/web|img:1|{}|{FILE}|web|proj|v1.1.0\n", new()),
        );
        answer(
            r,
            &format!("docker tag {} axiom-rollback/web:previous", old()),
            0,
            "",
        );
        answer(r, "docker rmi axiom-rollback/web:candidate", 0, "");
        stage(&mut rig).unwrap();
        let facts = rig.facts.read();
        assert!(facts.contains("container_counts\t1|1|0|1\n"), "{facts}");
        assert!(
            facts.contains("container_update\tweb|img:1|bbbbbbbbbbbb|v1.0.0|v1.1.0||\n"),
            "{facts}"
        );
        assert!(
            rig.bench
                .read("var/lib/axiom/image-rollback.tsv")
                .starts_with("web\timg:1\t")
        );
        assert!(!rig.bench.paths.image_pending_file().exists());
    }

    #[test]
    fn an_image_without_a_version_label_is_reported_with_its_build_dates() {
        let mut rig = Rig::new();
        rig.lists.compose = vec![FILE.to_owned()];
        pending(&rig, NOW - 3600);
        let record = rig.bench.read("var/lib/axiom/image-pending.tsv");
        rig.bench.write("var/lib/axiom/image-pending.tsv", &record);
        let r = &rig.bench.runner;
        answer(r, &format!("docker compose -f {FILE} up -d"), 0, "");
        answer(
            r,
            PS_ALL,
            0,
            &format!("web|running|Up 5 seconds (healthy)|{FILE}\n"),
        );
        answer(r, "docker ps --format {{.Names}}", 0, "web\n");
        answer(
            r,
            INSPECT,
            0,
            &format!("/web|img:1|{}|{FILE}|web|proj|\n", new()),
        );
        answer(
            r,
            &format!("docker tag {} axiom-rollback/web:previous", old()),
            0,
            "",
        );
        answer(r, "docker rmi axiom-rollback/web:candidate", 0, "");
        answer(
            r,
            &format!("docker image inspect --format {{{{.Created}}}} {}", old()),
            0,
            "2026-12-18T10:11:12.5Z\n",
        );
        answer(
            r,
            &format!("docker image inspect --format {{{{.Created}}}} {}", new()),
            0,
            "2026-12-20T03:00:00Z\n",
        );
        stage(&mut rig).unwrap();
        let facts = rig.facts.read();
        assert!(facts.contains("container_counts\t1|1|0|1\n"), "{facts}");
        assert!(
            facts.contains("container_update\tweb|img:1|bbbbbbbbbbbb|||2026-12-18|2026-12-20\n"),
            "{facts}"
        );
        assert!(
            rig.bench
                .read("var/lib/axiom/image-rollback.tsv")
                .starts_with("web\timg:1\t")
        );
        assert!(!rig.bench.paths.image_pending_file().exists());
    }

    /// The world after the backup: `web` runs the image of tonight's pull.
    /// While it is broken it hangs in a restart; the old image heals it.
    fn broken_after_the_backup() -> Rig {
        let mut rig = Rig::new();
        rig.lists.compose = vec![FILE.to_owned()];
        pending(&rig, NOW - 3600);
        simulate(&rig.bench.runner, NONE);
        disk(&rig.bench, 40);
        rig.bench.write(
            "var/lib/axiom/last-successful-backup",
            &format!("format=1\ntimestamp={NOW}\nhostname=h\nrun_id=r\n"),
        );
        let r = &rig.bench.runner;
        answer(r, RESTARTING, 0, "web\n");
        answer(r, "docker ps --format {{.Names}}", 0, "web\n");
        answer(
            r,
            INSPECT,
            0,
            &format!("/web|img:1|{}|{FILE}|web|proj\n", new()),
        );
        answer(
            r,
            PS_ALL,
            0,
            &format!("web|restarting|Restarting (1) 2 seconds ago|{FILE}\n"),
        );
        answer(r, &format!("docker compose -f {FILE} up -d"), 0, "");
        answer(r, "docker tag axiom-rollback/web:candidate img:1", 0, "");
        answer(r, RECREATE, 0, "");
        rig
    }

    const RESTARTING: &str = "docker ps --filter status=restarting --format {{.Names}}";
    const RECREATE: &str = "docker compose -p proj -f /srv/a/compose.yml up -d --no-deps --force-recreate --pull never web";

    /// A runner whose world is healthy once the old image runs again.
    struct Healing<'a>(&'a crate::exec::RoutedRunner);
    impl crate::exec::Runner for Healing<'_> {
        fn run(&self, command: &crate::exec::Command) -> crate::error::Result<crate::exec::Output> {
            let out = self.0.run(command);
            if command.display() == RECREATE {
                answer(self.0, RESTARTING, 0, "");
                answer(
                    self.0,
                    PS_ALL,
                    0,
                    &format!("web|running|Up 15 seconds|{FILE}\n"),
                );
                answer(
                    self.0,
                    INSPECT,
                    0,
                    &format!("/web|img:1|{}|{FILE}|web|proj\n", old()),
                );
            }
            out
        }
    }

    /// V-237: the whole run, not the stage alone. The preflight saw a
    /// container that hangs in a restart and ended the night before the check
    /// that puts the old image back.
    #[test]
    fn a_broken_new_image_is_put_back_although_the_preflight_is_red() {
        let rig = broken_after_the_backup();
        let healing = Healing(&rig.bench.runner);
        let env = rig.env(&healing);
        let clock = || NOW;
        let sleep = |_: Duration| {};
        let has_tool = |_: &str| false;
        let mut updates = Updates::new(
            &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
        );
        let failure = updates.run(&rig.maintenance).unwrap_err();
        assert!(
            failure.error.message().contains("Rolled back: web."),
            "{}",
            failure.error.message()
        );
        assert!(failure.safe, "everything is healthy again");
        assert!(
            rig.titles()
                .contains(&"AXIOM container update rolled back".to_owned())
        );
        assert!(!rig.bench.paths.image_pending_file().exists());
        assert!(
            rig.calls().iter().any(|c| c.contains("apt-get update")),
            "the apt work goes on: {:#?}",
            rig.calls()
        );
    }

    #[test]
    fn a_red_preflight_without_a_pull_on_record_changes_nothing() {
        let rig = broken_after_the_backup();
        std::fs::remove_file(rig.bench.paths.image_pending_file()).unwrap();
        let failure = rig.run().unwrap_err();
        assert!(
            failure
                .error
                .message()
                .starts_with("Update preflight is unsafe"),
            "{}",
            failure.error.message()
        );
        assert!(!rig.calls().iter().any(|c| c.contains(" up -d")));
    }

    #[test]
    fn the_next_pull_puts_back_what_nobody_judged() {
        // V-237: the update step of the night never ran.
        let rig = broken_after_the_backup();
        let r = &rig.bench.runner;
        answer(
            r,
            &format!("docker tag {} axiom-rollback/web:previous", old()),
            0,
            "",
        );
        answer(
            r,
            &format!("docker tag {} axiom-rollback/web:candidate", new()),
            0,
            "",
        );
        answer(
            r,
            &format!("docker compose -f {FILE} pull --ignore-buildable"),
            0,
            "",
        );
        pull_result(&rig).unwrap();
        assert!(rig.calls().iter().any(|c| c == RECREATE));
        assert!(
            rig.titles()
                .contains(&"AXIOM put back images of an unfinished night".to_owned())
        );
    }

    /// `INSPECT` for `names`.
    fn inspect(names: &str) -> String {
        format!("{} {names}", INSPECT.strip_suffix(" web").unwrap())
    }

    #[test]
    fn a_container_that_vanishes_does_not_cost_the_others_their_way_back() {
        // V-241: one missing name failed the whole inspect, and everything
        // was updated without a way back.
        let mut rig = Rig::new();
        rig.lists.compose = vec![FILE.to_owned()];
        pulled_rig(&rig);
        let r = &rig.bench.runner;
        let gone = "Error: No such object: gone\n";
        answer(r, &inspect("web gone"), 1, gone);
        answer(r, &inspect("gone"), 1, gone);
        let pull = format!("docker compose -f {FILE} pull --ignore-buildable");
        answer(r, &pull, 0, "");
        // Listed, but gone a moment later.
        let listing = Vanishing(r, std::cell::Cell::new(0).into());
        let env = rig.env(&listing);
        containers::pull(&env, &rig.lists, NOW, &|_| {}).unwrap();
        let record = rig.bench.read("var/lib/axiom/image-pending.tsv");
        assert!(record.contains("web\timg:1"), "{record}");
    }

    /// Lists `gone` once.
    struct Vanishing<'a>(
        &'a crate::exec::RoutedRunner,
        std::sync::Mutex<std::cell::Cell<u32>>,
    );
    impl crate::exec::Runner for Vanishing<'_> {
        fn run(&self, command: &crate::exec::Command) -> crate::error::Result<crate::exec::Output> {
            if command.display() == "docker ps --format {{.Names}}" {
                let seen = self.1.lock().unwrap();
                seen.set(seen.get() + 1);
                let names = if seen.get() == 1 {
                    "web\ngone\n"
                } else {
                    "web\n"
                };
                answer(self.0, "docker ps --format {{.Names}}", 0, names);
            }
            self.0.run(command)
        }
    }

    #[test]
    fn without_a_way_back_nothing_is_pulled() {
        // The image cannot be tagged: this project keeps its image.
        let mut rig = Rig::new();
        rig.lists.compose = vec![FILE.to_owned()];
        pulled_rig(&rig);
        let r = &rig.bench.runner;
        answer(
            r,
            &format!("docker tag {} axiom-rollback/web:candidate", old()),
            1,
            "",
        );
        let error = pull_result(&rig).unwrap_err();
        assert!(error.contains("could not be kept as a way back"), "{error}");
        // The container runs, but Docker does not describe it.
        let mut rig = Rig::new();
        rig.lists.compose = vec![FILE.to_owned()];
        pulled_rig(&rig);
        answer(&rig.bench.runner, INSPECT, 1, "");
        let error = pull_result(&rig).unwrap_err();
        assert!(error.contains("Without a way back"), "{error}");
        assert!(!rig.calls().iter().any(|c| c.contains(" pull ")));
    }

    #[test]
    fn a_failed_check_puts_the_old_image_back_and_alerts() {
        let mut rig = Rig::new();
        rig.lists.compose = vec![FILE.to_owned()];
        pending(&rig, NOW - 3600);
        let r = &rig.bench.runner;
        answer(r, &format!("docker compose -f {FILE} up -d"), 0, "");
        answer(
            r,
            PS_ALL,
            0,
            &format!("web|restarting|Restarting (1) 2 seconds ago|{FILE}\n"),
        );
        answer(r, "docker ps --format {{.Names}}", 0, "web\n");
        answer(
            r,
            INSPECT,
            0,
            &format!("/web|img:1|{}|{FILE}|web|proj\n", new()),
        );
        answer(r, "docker tag axiom-rollback/web:candidate img:1", 0, "");
        answer(
            r,
            &format!(
                "docker compose -p proj -f {FILE} up -d --no-deps --force-recreate --pull never web"
            ),
            0,
            "",
        );
        let failure = stage(&mut rig).unwrap_err();
        assert!(!failure.safe);
        assert!(
            failure.error.message().contains("Rolled back: web."),
            "{}",
            failure.error.message()
        );
        assert!(
            rig.titles()
                .contains(&"AXIOM container update rolled back".to_owned())
        );
        assert!(
            rig.calls()
                .iter()
                .any(|c| c.contains("--force-recreate --pull never web"))
        );
    }

    /// V-174: the AIO gate blocks the apt work, but the restart after the
    /// backup already started the pulled image: the container stage still
    /// runs, so the image goes back (no backup today) and the night says so.
    #[test]
    fn a_blocked_aio_gate_still_settles_the_restarted_containers() {
        let rig = Rig::new();
        simulate(&rig.bench.runner, ONE);
        disk(&rig.bench, 40);
        answer(
            &rig.bench.runner,
            "docker inspect --format {{.State.Running}} nextcloud-aio-mastercontainer",
            0,
            "false\n",
        );
        let mut rig = rig;
        rig.lists.compose = vec![FILE.to_owned()];
        pending(&rig, NOW - 3600);
        rig.bench.write(
            "var/lib/axiom/last-successful-backup",
            &format!(
                "format=1\ntimestamp={}\nhostname=h\nrun_id=r\n",
                NOW - 3 * 86_400
            ),
        );
        let r = &rig.bench.runner;
        answer(r, "docker ps --format {{.Names}}", 0, "web\n");
        answer(
            r,
            INSPECT,
            0,
            &format!("/web|img:1|{}|{FILE}|web|proj\n", new()),
        );
        answer(r, "docker tag axiom-rollback/web:candidate img:1", 0, "");
        let failure = rig.run().unwrap_err();
        assert_eq!(
            failure.error.message(),
            "AIO is not in a verified safe state; apt updates were not started."
        );
        assert!(
            rig.titles()
                .contains(&"AXIOM container update skipped: no backup from today".to_owned()),
            "{:?}",
            rig.titles()
        );
    }

    /// V-147: no confirmed backup of today, the restart after the failed
    /// backup already started the pulled image: it goes back, nothing else
    /// is restarted.
    #[test]
    fn without_a_backup_from_today_no_container_is_updated() {
        let mut rig = Rig::new();
        rig.lists.compose = vec![FILE.to_owned()];
        pending(&rig, NOW - 3600);
        rig.bench.write(
            "var/lib/axiom/last-successful-backup",
            &format!(
                "format=1\ntimestamp={}\nhostname=h\nrun_id=r\n",
                NOW - 3 * 86_400
            ),
        );
        let r = &rig.bench.runner;
        answer(r, "docker ps --format {{.Names}}", 0, "web\n");
        answer(
            r,
            INSPECT,
            0,
            &format!("/web|img:1|{}|{FILE}|web|proj\n", new()),
        );
        answer(r, "docker tag axiom-rollback/web:candidate img:1", 0, "");
        answer(
            r,
            &format!(
                "docker compose -p proj -f {FILE} up -d --no-deps --force-recreate --pull never web"
            ),
            0,
            "",
        );
        stage(&mut rig).unwrap();
        assert!(
            rig.titles()
                .contains(&"AXIOM container update skipped: no backup from today".to_owned())
        );
        let calls = rig.calls();
        assert!(
            calls
                .iter()
                .any(|c| c.contains("--force-recreate --pull never web"))
        );
        assert!(
            !calls
                .iter()
                .any(|c| c.ends_with(&format!("-f {FILE} up -d")))
        );
        assert!(!rig.bench.paths.image_pending_file().exists());
    }
}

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

mod apt_job {
    use super::*;

    const PI_PLAN: &str = "Inst libcamera0.8 (0.8.0 Pi:stable [arm64]) []\nRemv libcamera0.7 [0.7.2] [libcamera-ipa:arm64 ]\nInst libcamera-ipa [0.7.2] (0.8.0 Pi:stable [arm64])\n1 upgraded, 1 newly installed, 1 to remove and 0 not upgraded.\n";
    const FREE: &str = "apt-get -y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold dist-upgrade";

    fn job(rig: &Rig, dry: bool) -> (Result<(), crate::error::Error>, String) {
        let env = rig.env(rig.bench.runner.as_ref());
        let mut out = Vec::new();
        let result = aptjob::run(&env, &rig.maintenance, dry, &|_| {}, &mut out);
        (result, String::from_utf8(out).unwrap())
    }

    #[test]
    fn a_removal_that_the_plan_replaces_runs_without_no_remove_and_never_restarts() {
        let rig = Rig::new();
        simulate(&rig.bench.runner, PI_PLAN);
        answer(&rig.bench.runner, FREE, 0, "done\n");
        answer(&rig.bench.runner, "apt-get -y autoremove", 0, "");
        answer(&rig.bench.runner, "apt-get clean", 0, "");
        let (result, _) = job(&rig, false);
        result.unwrap();
        let calls = rig.calls();
        assert!(calls.iter().any(|c| c == FREE), "{calls:?}");
        assert!(!calls.iter().any(|c| c == DIST || c.contains("reboot")));
        let sent = rig.sent();
        let (level, title, _) = sent.last().unwrap();
        assert_eq!(
            (*level, title.as_str()),
            (Level::Info, "AXIOM apt updates completed")
        );
    }

    #[test]
    fn a_foreign_removal_is_deferred_with_an_alert_and_installs_nothing() {
        let rig = Rig::new();
        simulate(&rig.bench.runner, REMOVAL);
        let (result, _) = job(&rig, false);
        result.unwrap();
        assert!(
            !rig.calls()
                .iter()
                .any(|c| c.contains("dist-upgrade") && !c.contains("-s"))
        );
        let sent = rig.sent();
        let (level, title, _) = sent.last().unwrap();
        assert_eq!(
            (*level, title.as_str()),
            (Level::Info, "AXIOM apt updates deferred")
        );
    }

    #[test]
    fn a_dry_run_only_shows_the_plan_and_the_decision() {
        let rig = Rig::new();
        simulate(&rig.bench.runner, PI_PLAN);
        let (result, out) = job(&rig, true);
        result.unwrap();
        assert!(out.contains("Removals: libcamera0.7"), "{out}");
        assert!(out.contains("Decision: Apply"), "{out}");
        assert!(!rig.calls().iter().any(|c| c == FREE));
    }

    /// V-407: the failures of the Pi's apt job, which nothing reached.
    #[test]
    fn a_failed_refresh_installs_nothing_and_says_so() {
        let rig = Rig::new();
        answer(&rig.bench.runner, "apt-get update", 100, "");
        let (result, _) = job(&rig, false);
        let error = result.unwrap_err();
        assert!(
            error.message().contains("apt refresh"),
            "{}",
            error.message()
        );
        assert!(!rig.calls().iter().any(|c| c.contains("dist-upgrade")));
        assert!(
            rig.titles()
                .contains(&"AXIOM apt refresh failed".to_owned())
        );
    }

    #[test]
    fn a_failed_installation_is_an_alert() {
        let rig = Rig::new();
        simulate(&rig.bench.runner, PI_PLAN);
        answer(&rig.bench.runner, FREE, 100, "E: broken\n");
        let (result, _) = job(&rig, false);
        assert!(result.is_err());
        let sent = rig.sent();
        let (level, title, _) = sent.last().unwrap();
        assert!(level.is_alert());
        assert_eq!(title, "AXIOM apt transaction failed");
    }

    #[test]
    fn a_failed_cleanup_does_not_fail_the_job_but_is_named() {
        let rig = Rig::new();
        simulate(&rig.bench.runner, PI_PLAN);
        answer(&rig.bench.runner, FREE, 0, "done\n");
        answer(&rig.bench.runner, "apt-get -y autoremove", 1, "");
        answer(&rig.bench.runner, "apt-get clean", 0, "");
        let (result, _) = job(&rig, false);
        result.unwrap();
        let sent = rig.sent();
        let (_, title, text) = sent.last().unwrap();
        assert_eq!(title, "AXIOM apt updates completed with warnings");
        assert!(text.contains("autoremove"), "{text}");
    }

    #[test]
    fn docker_packages_are_left_to_the_server() {
        let rig = Rig::new();
        simulate(&rig.bench.runner, DOCKER);
        let (result, _) = job(&rig, false);
        result.unwrap();
        assert!(!rig.calls().iter().any(|c| c == DIST || c == FREE));
        let sent = rig.sent();
        assert_eq!(sent.last().unwrap().1, "AXIOM apt updates deferred");
    }
}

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
mod without_aio {
    use super::*;

    const PS: &str = "docker compose -f /srv/a/compose.yml ps --services --status running --status restarting --status paused";

    fn rig(plan: &str) -> Rig {
        let rig = Rig::new();
        rig.bench.without_aio();
        simulate(&rig.bench.runner, plan);
        answer(&rig.bench.runner, DIST, 0, "done\n");
        answer(&rig.bench.runner, "apt-get -y autoremove", 0, "");
        answer(&rig.bench.runner, "apt-get clean", 0, "");
        answer(&rig.bench.runner, "docker info", 0, "Server: ...\n");
        answer(&rig.bench.runner, "docker ps --format {{.Names}}", 0, "");
        answer(&rig.bench.runner, PS, 0, "");
        rig
    }

    fn no_aio_call(rig: &Rig) {
        let calls = rig.calls();
        assert!(
            !calls.iter().any(|c| c.contains("nextcloud-aio")),
            "{calls:?}"
        );
    }

    #[test]
    fn a_plan_with_docker_needs_only_the_local_backup_of_today() {
        let rig = rig(DOCKER);
        rig.run().unwrap();
        let (_, title, text) = rig.sent().pop().unwrap();
        assert_eq!(title, "AXIOM updates deferred");
        assert!(
            text.contains("need a confirmed backup from today") && !text.contains("AIO"),
            "{text}"
        );
        assert!(!rig.calls().iter().any(|c| c == DIST));

        rig.bench.write(
            "var/lib/axiom/last-successful-backup",
            &format!("format=1\ntimestamp={}\n", NOW - 100),
        );
        rig.run().unwrap();
        assert!(rig.calls().iter().any(|c| c == DIST));
        let (level, title, text) = rig.sent().pop().unwrap();
        assert_eq!(
            (level, title.as_str()),
            (Level::Info, "AXIOM Docker updates completed")
        );
        assert!(!text.contains("AIO"), "{text}");
        assert!(!rig.marker_exists());
        no_aio_call(&rig);
    }

    #[test]
    fn an_ordinary_plan_is_installed_without_a_word_about_aio() {
        let rig = rig(ONE);
        rig.run().unwrap();
        let sent = rig.sent();
        assert!(
            sent.iter().all(|(level, title, text)| !level.is_alert()
                && !title.contains("AIO")
                && !text.contains("AIO")),
            "{sent:?}"
        );
        no_aio_call(&rig);
    }

    #[test]
    fn the_aio_backup_command_refuses() {
        let rig = rig(NONE);
        let env = rig.env(rig.bench.runner.as_ref());
        let clock = || NOW;
        let sleep = |_: Duration| {};
        let has_tool = |_: &str| false;
        let mut updates = Updates::new(
            &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
        );
        let failure = updates.aio_backup_run(&rig.maintenance).unwrap_err();
        assert!(failure.safe);
        assert_eq!(failure.error.message(), crate::aio::SWITCHED_OFF);
        assert!(!rig.marker_exists());
        assert!(rig.calls().is_empty());
    }
}

/// V-407: the failure paths of the stages after the packages and of the run.
mod failures {
    use super::*;

    const URL: &str = "https://a.example.org/health";
    const CURL: &str = "curl -fsS -m 10 -o /dev/null https://a.example.org/health";
    const VERSION_PHP: &str = "docker exec blog cat /var/www/html/wp-includes/version.php";

    fn crowdsec_routes(rig: &Rig) {
        rig.tools.set(true);
        for command in [
            "cscli hub update",
            "cscli hub upgrade",
            "systemctl restart crowdsec",
            "systemctl is-active --quiet crowdsec",
        ] {
            answer(&rig.bench.runner, command, 0, "");
        }
    }

    #[test]
    fn a_crowdsec_step_that_fails_is_named_and_ends_the_run() {
        for (broken, said) in [
            (
                "cscli hub update",
                "cscli hub update failed with exit status 2.",
            ),
            (
                "cscli hub upgrade",
                "cscli hub upgrade failed with exit status 2.",
            ),
            (
                "systemctl restart crowdsec",
                "Restarting the CrowdSec service failed with exit status 2.",
            ),
            (
                "systemctl is-active --quiet crowdsec",
                "CrowdSec is not confirmed active after restart (exit status 2).",
            ),
        ] {
            let rig = Rig::new();
            simulate(&rig.bench.runner, NONE);
            crowdsec_routes(&rig);
            answer(&rig.bench.runner, broken, 2, "");
            let failure = rig.run().unwrap_err();
            assert_eq!(
                failure.error.message(),
                format!("CrowdSec hub maintenance failed: {said}"),
                "{broken}"
            );
            // Nothing else is broken: the marker does not block the night.
            assert!(failure.safe, "{broken}");
            assert!(
                rig.titles()
                    .contains(&"AXIOM CrowdSec maintenance failed".to_owned()),
                "{broken}: {:?}",
                rig.titles()
            );
        }
    }

    #[test]
    fn crowdsec_that_works_is_part_of_the_completion_message() {
        let rig = Rig::new();
        simulate(&rig.bench.runner, NONE);
        crowdsec_routes(&rig);
        rig.run().unwrap();
        let (_, _, text) = rig.sent().pop().unwrap();
        assert!(
            text.contains("CrowdSec hub update and upgrade completed"),
            "{text}"
        );
    }

    #[test]
    fn a_failed_image_prune_and_apt_cleanup_are_warnings_not_aborts() {
        let rig = Rig::new();
        simulate(&rig.bench.runner, ONE);
        let r = &rig.bench.runner;
        answer(r, DIST, 0, "done\n");
        answer(r, "apt-get -y autoremove", 100, "E: locked\n");
        answer(r, "apt-get clean", 0, "");
        answer(r, "docker image prune -f", 1, "");
        let _busy = rig.busy_aio();
        rig.run().unwrap();
        let (_, title, text) = rig.sent().pop().unwrap();
        assert_eq!(title, "AXIOM apt updates completed with warnings");
        assert!(
            text.contains("autoremove exit status 100, clean exit status 0"),
            "{text}"
        );
        assert!(text.contains("docker image prune failed."), "{text}");
        assert!(!rig.marker_exists());
    }

    #[test]
    fn an_endpoint_that_stays_down_ends_the_run_and_is_named() {
        let mut rig = Rig::new();
        rig.lists.healthchecks = vec![URL.to_owned()];
        simulate(&rig.bench.runner, NONE);
        answer(&rig.bench.runner, CURL, 22, "");
        let failure = rig.run().unwrap_err();
        assert!(!failure.safe);
        assert!(
            failure.error.message().ends_with(URL),
            "{}",
            failure.error.message()
        );
        let rounds = rig.calls().iter().filter(|c| *c == CURL).count();
        assert_eq!(rounds, 12);
        assert!(
            rig.titles()
                .contains(&"AXIOM endpoint health checks failed".to_owned())
        );
        assert!(rig.marker_exists());
    }

    /// Fails the first `times` calls of `command`.
    struct Late {
        inner: std::sync::Arc<RoutedRunner>,
        command: &'static str,
        times: std::sync::atomic::AtomicU32,
    }

    impl Runner for Late {
        fn run(&self, command: &crate::exec::Command) -> crate::error::Result<crate::exec::Output> {
            let left = self.times.load(Ordering::SeqCst);
            if command.display() == self.command && left > 0 {
                self.times.store(left - 1, Ordering::SeqCst);
                return Ok(crate::exec::Output::exited(7, "", ""));
            }
            self.inner.run(command)
        }
    }

    #[test]
    fn an_endpoint_that_answers_late_is_waited_for() {
        let mut rig = Rig::new();
        rig.lists.healthchecks = vec![URL.to_owned()];
        answer(&rig.bench.runner, CURL, 0, "");
        let runner = Late {
            inner: rig.bench.runner.clone(),
            command: CURL,
            times: 2.into(),
        };
        let env = rig.env(&runner);
        let slept = std::cell::Cell::new(0);
        let clock = || NOW;
        let sleep = |_: Duration| slept.set(slept.get() + 1);
        let has_tool = |_: &str| false;
        let updates = Updates::new(
            &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
        );
        assert_eq!(updates.healthchecks(), Ok(()));
        assert_eq!(slept.get(), 2);
    }

    fn wordpress(rig: &Rig, version: &str) {
        let line = serde_json::json!({
            "Names": "blog", "State": "running", "Image": "wordpress:latest"
        });
        let db = serde_json::json!({"Names": "db", "State": "running", "Image": "mariadb:11"});
        answer(
            &rig.bench.runner,
            "docker ps --format json",
            0,
            &format!("{line}\n{db}\n"),
        );
        answer(
            &rig.bench.runner,
            VERSION_PHP,
            0,
            &format!("<?php\n$wp_version = '{version}';\n"),
        );
    }

    #[test]
    fn a_new_wordpress_series_is_reported_once_and_a_patch_is_not() {
        let mut rig = Rig::new();
        let file = rig.bench.dir.path().join("facts");
        std::fs::create_dir_all(rig.bench.paths.state_dir()).unwrap();
        std::fs::write(&file, "").unwrap();
        rig.facts = Facts::at(file);
        let check = |version: &str| {
            wordpress(&rig, version);
            let env = rig.env(rig.bench.runner.as_ref());
            let clock = || NOW;
            let sleep = |_: Duration| {};
            let has_tool = |_: &str| false;
            Updates::new(
                &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
            )
            .wordpress_check();
        };
        check("6.8.1");
        check("6.8.2");
        assert!(!rig.facts.read().contains("wordpress_version"));
        check("6.9");
        assert_eq!(rig.facts.read(), "wordpress_version\tblog|6.8.2|6.9\n");
        let record = std::fs::read_to_string(rig.bench.paths.wordpress_versions_file()).unwrap();
        assert_eq!(record, "blog\t6.9\n");
        // An unreadable listing or version file keeps the record.
        answer(&rig.bench.runner, "docker ps --format json", 0, "blog up\n");
        check("6.9");
        answer(&rig.bench.runner, VERSION_PHP, 1, "");
        assert_eq!(
            std::fs::read_to_string(rig.bench.paths.wordpress_versions_file()).unwrap(),
            record
        );
    }

    #[test]
    fn the_run_with_only_containers_has_its_own_completion() {
        let rig = Rig::new();
        let env = rig.env(rig.bench.runner.as_ref());
        let clock = || NOW;
        let sleep = |_: Duration| {};
        let has_tool = |_: &str| false;
        let mut updates = Updates::new(
            &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
        );
        updates.kinds = Kinds {
            system: false,
            containers: true,
        };
        updates.run(&rig.maintenance).unwrap();
        let (_, title, text) = rig.sent().pop().unwrap();
        assert_eq!(title, "AXIOM container updates completed");
        assert_eq!(text, "Only the container update was requested.");
        assert!(!rig.calls().iter().any(|c| c.starts_with("apt-get -s")));
        assert!(!rig.marker_exists());
    }

    /// Answers from `before` until `trigger` ran, then `command` with `code`.
    struct Breaks {
        inner: std::sync::Arc<RoutedRunner>,
        trigger: &'static str,
        command: &'static str,
        code: i32,
        stdout: &'static str,
        hit: std::sync::atomic::AtomicBool,
    }

    impl Runner for Breaks {
        fn run(&self, command: &crate::exec::Command) -> crate::error::Result<crate::exec::Output> {
            let line = command.display();
            if line == self.command && self.hit.load(Ordering::SeqCst) {
                return Ok(crate::exec::Output::exited(self.code, self.stdout, ""));
            }
            let out = self.inner.run(command);
            if line == self.trigger {
                self.hit.store(true, Ordering::SeqCst);
            }
            out
        }
    }

    fn run_breaking(rig: &Rig, breaks: &Breaks) -> Result<(), RunFailure> {
        let env = rig.env(breaks);
        let clock = || NOW;
        let sleep = |_: Duration| {};
        let has_tool = |_: &str| false;
        Updates::new(
            &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
        )
        .run(&rig.maintenance)
    }

    #[test]
    fn a_system_that_is_degraded_after_apt_keeps_the_marker() {
        let rig = Rig::new();
        simulate(&rig.bench.runner, ONE);
        answer(&rig.bench.runner, DIST, 0, "done\n");
        let _busy = rig.busy_aio();
        let failure = run_breaking(
            &rig,
            &Breaks {
                inner: rig.bench.runner.clone(),
                trigger: DIST,
                command: "systemctl is-system-running",
                code: 1,
                stdout: "degraded\n",
                hit: false.into(),
            },
        )
        .unwrap_err();
        assert!(!failure.safe);
        assert!(
            failure
                .error
                .message()
                .starts_with("Post-update system health check failed: "),
            "{}",
            failure.error.message()
        );
        assert!(
            rig.titles()
                .contains(&"AXIOM system health degraded after apt".to_owned())
        );
        assert!(rig.marker_exists());
    }

    #[test]
    fn a_security_update_that_fails_keeps_the_marker() {
        let rig = Rig::new();
        simulate(&rig.bench.runner, SECURITY_AND_REMOVAL);
        answer(&rig.bench.runner, INSTALL_SECURITY, 100, "E: broken\n");
        answer(
            &rig.bench.runner,
            "apt-get -s install openssl",
            0,
            SECURITY_ALONE,
        );
        let _busy = rig.busy_aio();
        let failure = rig.run().unwrap_err();
        assert!(!failure.safe);
        assert!(
            failure
                .error
                .message()
                .starts_with("apt transaction failed: "),
            "{}",
            failure.error.message()
        );
        assert!(rig.marker_exists());
    }
}

/// V-407: the AIO part with a backup that runs.
mod aio_backup {
    use super::*;

    const BACKUP: &str = "docker exec --env DAILY_BACKUP=1 --env AUTOMATIC_UPDATES=1 --env SEND_SUCCESS_NOTIFICATIONS=0 nextcloud-aio-mastercontainer /daily-backup.sh";
    const BORG: &str = "docker inspect --format {{.State.Running}} {{.State.ExitCode}} {{.State.FinishedAt}} nextcloud-aio-borgbackup";
    const LOGS: &str = "docker logs --since 1796000000 --tail all nextcloud-aio-borgbackup";
    const START: &str =
        "docker exec --env START_CONTAINERS=1 nextcloud-aio-mastercontainer /daily-backup.sh";

    /// A backup that AIO finishes, with `log` as the output of Borg.
    fn backup_routes(rig: &Rig, script: &str, log: &str) {
        let r = &rig.bench.runner;
        disk(&rig.bench, 40);
        answer(
            r,
            "docker inspect --format {{.Id}} nextcloud-aio-mastercontainer",
            0,
            &format!("{}\n", "1".repeat(64)),
        );
        answer(r, BACKUP, 0, script);
        let finished = jiff::Timestamp::from_second(NOW + 200).unwrap();
        answer(r, BORG, 0, &format!("false 0 {finished}\n"));
        answer(r, LOGS, 0, log);
    }

    fn with<R>(rig: &Rig, job: impl FnOnce(&mut Updates<'_>) -> R) -> R {
        let env = rig.env(rig.bench.runner.as_ref());
        let clock = || NOW;
        let sleep = |_: Duration| {};
        let has_tool = |_: &str| false;
        let mut updates = Updates::new(
            &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
        );
        job(&mut updates)
    }

    fn with_facts() -> Rig {
        let mut rig = Rig::new();
        let file = rig.bench.dir.path().join("facts");
        std::fs::create_dir_all(rig.bench.paths.state_dir()).unwrap();
        std::fs::write(&file, "").unwrap();
        rig.facts = Facts::at(file);
        rig
    }

    const DONE: &str = "Daily backup script has finished\n";

    #[test]
    fn a_backup_that_read_everything_again_is_named_with_its_sizes() {
        let rig = with_facts();
        // Three hours for 1 MB of new data.
        backup_routes(
            &rig,
            DONE,
            "This archive: 500.00 GB 400.00 GB 1.00 MB\nBackup finished successfully on Thu (03 hours 00 minutes 00 seconds)\n",
        );
        with(&rig, |u| u.aio_backup_run(&rig.maintenance)).unwrap();
        assert!(
            rig.titles()
                .contains(&"AIO backup read everything again".to_owned()),
            "{:?}",
            rig.titles()
        );
        assert!(
            rig.titles()
                .contains(&"Nextcloud AIO backup completed".to_owned())
        );
        let facts = rig.facts.read();
        assert!(facts.contains("aio_backup\tconfirmed"), "{facts}");
        assert!(
            facts.contains("aio_backup_stats\t500000000000|1000000|10800|1"),
            "{facts}"
        );
        assert!(!rig.marker_exists());
        assert!(rig.bench.paths.aio_success_file().exists());
    }

    #[test]
    fn a_backup_without_statistics_is_still_recorded() {
        let rig = with_facts();
        backup_routes(&rig, DONE, "Backup finished successfully on Thu\n");
        with(&rig, |u| u.aio_backup_run(&rig.maintenance)).unwrap();
        let facts = rig.facts.read();
        assert!(facts.contains("aio_backup\tconfirmed"), "{facts}");
        assert!(!facts.contains("aio_backup_stats"), "{facts}");
    }

    #[test]
    fn the_images_of_the_aio_containers_are_read_and_a_new_nextcloud_is_announced() {
        let rig = with_facts();
        let image = format!("sha256:{}", "a".repeat(64));
        rig.bench.write(
            "var/lib/axiom/aio-record",
            &format!("nextcloud\t30.0.0\nimage\tnextcloud-aio-nextcloud\t{image}\n"),
        );
        backup_routes(&rig, DONE, "Backup finished successfully on Thu\n");
        answer(
            &rig.bench.runner,
            "docker ps -a --format {{.Names}}",
            0,
            "nextcloud-aio-nextcloud\nmatrix\n",
        );
        answer(
            &rig.bench.runner,
            "docker inspect --format {{.Name}} {{.Image}} {{index .Config.Labels \"org.opencontainers.image.version\"}} nextcloud-aio-nextcloud",
            0,
            &format!(
                "/nextcloud-aio-nextcloud sha256:{} 31.0.1\n",
                "b".repeat(64)
            ),
        );
        with(&rig, |u| {
            assert_eq!(u.aio_snapshot().images.len(), 1);
            u.aio_backup_run(&rig.maintenance)
        })
        .unwrap();
        assert!(
            rig.titles()
                .iter()
                .any(|t| t.starts_with("Nextcloud updated: 30.0.0 → ")),
            "{:?}",
            rig.titles()
        );
    }

    #[test]
    fn a_busy_repository_defers_the_backup_command_without_a_marker() {
        let rig = Rig::new();
        let _busy = rig.busy_aio();
        let failure = with(&rig, |u| u.aio_backup_run(&rig.maintenance)).unwrap_err();
        assert!(failure.safe);
        assert_eq!(
            failure.error.message(),
            "The AIO Borg repository is busy; backup was deferred."
        );
        assert!(!rig.marker_exists());
        assert!(rig.calls().is_empty());
    }

    /// Idle until the backup script ran; then only the master container runs,
    /// until `START_CONTAINERS`, which answers with `start`.
    struct Stops {
        idle: std::sync::Arc<RoutedRunner>,
        stopped: RoutedRunner,
        ran: std::sync::atomic::AtomicBool,
        started: std::sync::atomic::AtomicBool,
        start: i32,
    }

    impl Runner for Stops {
        fn run(&self, command: &crate::exec::Command) -> crate::error::Result<crate::exec::Output> {
            let line = command.display();
            if line == START {
                self.started.store(self.start == 0, Ordering::SeqCst);
                return Ok(crate::exec::Output::exited(self.start, "", ""));
            }
            let stopped = self.ran.load(Ordering::SeqCst) && !self.started.load(Ordering::SeqCst);
            let out = if stopped && line.starts_with("docker ps") {
                self.stopped.run(command)
            } else {
                self.idle.run(command)
            };
            if line == BACKUP {
                self.ran.store(true, Ordering::SeqCst);
            }
            out
        }
    }

    /// V-176: AIO stopped by the failed backup is started again.
    #[test]
    fn a_failed_backup_that_left_aio_stopped_says_how_the_start_went() {
        for (start, said, safe) in [
            (0, "AIO was started again without updates.", true),
            (1, "AIO is stopped and could not be started again", false),
        ] {
            let rig = Rig::new();
            backup_routes(&rig, DONE, "Backup failed\n");
            let stopped = RoutedRunner::new();
            crate::aio::tests::stopped_routes(&stopped);
            answer(
                &stopped,
                "docker ps --filter status=restarting --format {{.Names}}",
                0,
                "",
            );
            answer(
                &stopped,
                "docker ps --filter health=starting --format {{.Names}}",
                0,
                "",
            );
            answer(
                &stopped,
                "docker ps --filter health=unhealthy --format {{.Names}}",
                0,
                "",
            );
            let runner = Stops {
                idle: rig.bench.runner.clone(),
                stopped,
                ran: false.into(),
                started: false.into(),
                start,
            };
            let env = rig.env(&runner);
            let clock = || NOW;
            let sleep = |_: Duration| {};
            let has_tool = |_: &str| false;
            let failure = Updates::new(
                &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
            )
            .aio_backup_run(&rig.maintenance)
            .unwrap_err();
            let text = failure.error.message();
            assert!(text.contains(said), "{text}");
            assert_eq!(failure.safe, safe, "{text}");
        }
    }

    #[test]
    fn an_unconfirmed_backup_of_a_healthy_aio_only_delays_what_needs_it() {
        let rig = with_facts();
        backup_routes(&rig, DONE, "Backup failed\n");
        let status = with(&rig, |u| {
            let status = u.attempt_aio_backup(&rig.maintenance);
            assert_eq!(u.aio_status, AioBackup::Unconfirmed);
            status
        });
        assert_eq!(status, 1);
        assert!(
            rig.titles()
                .contains(&"Nextcloud AIO backup not confirmed".to_owned())
        );
        assert!(rig.facts.read().contains("nextcloud_version\t"));
        assert!(!rig.bench.paths.aio_success_file().exists());
    }

    #[test]
    fn a_confirmed_backup_of_the_run_is_used_for_the_updates() {
        let rig = with_facts();
        backup_routes(&rig, DONE, "Backup finished successfully on Thu\n");
        let status = with(&rig, |u| {
            let status = u.attempt_aio_backup(&rig.maintenance);
            assert_eq!(u.aio_status, AioBackup::Confirmed);
            status
        });
        assert_eq!(status, 0);
        assert!(rig.facts.read().contains("aio_backup\tconfirmed"));
    }
}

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
