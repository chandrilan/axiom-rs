//! Tests of the planned reboot, with the outside world replayed.

use super::*;
use crate::aio::tests::{answer, idle_routes};
use crate::exec::{Output, RoutedRunner, Runner};
use crate::notify::Level;
use crate::record::Facts;
use crate::testing::Bench;
use jiff::tz::TimeZone;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

const NOW: i64 = 1_796_000_000;
const BOOT: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
const COMPOSE: &str = "/opt/docker/matrix/compose.yml";
const STOP: &str =
    "docker exec --env STOP_CONTAINERS=1 nextcloud-aio-mastercontainer /daily-backup.sh";
const START: &str =
    "docker exec --env START_CONTAINERS=1 nextcloud-aio-mastercontainer /daily-backup.sh";
const KERNEL: &str = "NEEDRESTART-VER: 3.11\nNEEDRESTART-KSTA: 3\nNEEDRESTART-UCSTA: 1\n";
const NOTHING: &str = "NEEDRESTART-VER: 3.11\nNEEDRESTART-KSTA: 1\nNEEDRESTART-UCSTA: 1\n";

/// A server whose AIO and Compose project stop and start like the real ones.
struct Sim {
    base: RoutedRunner,
    aio_stopped: AtomicBool,
    compose_down: AtomicBool,
    /// Status of `systemctl reboot`.
    reboot_status: i32,
    /// `STOP` answers with an error text instead of stopping.
    stop_fails: bool,
    /// `compose down` fails.
    down_fails: bool,
    /// V-546: `STOP` answers only once `compose down` was called: seen is
    /// whether it was, within a few seconds.
    together: Option<(Sender<()>, Mutex<Receiver<()>>)>,
    met: AtomicBool,
    /// `START` answers with an error text and AIO stays stopped.
    start_fails: bool,
    /// What `systemctl is-system-running` says.
    system: Mutex<String>,
    calls: Mutex<Vec<String>>,
}

impl Sim {
    fn new(base: RoutedRunner) -> Self {
        Self {
            base,
            aio_stopped: AtomicBool::new(false),
            compose_down: AtomicBool::new(false),
            reboot_status: 0,
            stop_fails: false,
            down_fails: false,
            together: None,
            met: AtomicBool::new(false),
            start_fails: false,
            system: Mutex::new("running\n".to_owned()),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl Runner for Sim {
    fn run(&self, command: &crate::exec::Command) -> crate::error::Result<Output> {
        let line = command.display();
        self.calls.lock().unwrap().push(line.clone());
        let ok = |text: &str| Ok(Output::exited(0, text, ""));
        let stopped = self.aio_stopped.load(Ordering::SeqCst);
        let down = line == format!("docker compose -f {COMPOSE} down --timeout 300");
        if let Some((called, seen)) = &self.together {
            if down {
                called.send(()).unwrap();
            }
            if line == STOP {
                let wait = seen.lock().unwrap().recv_timeout(Duration::from_secs(10));
                self.met.store(wait.is_ok(), Ordering::SeqCst);
            }
        }
        if down && self.down_fails {
            return Ok(Output::exited(1, "", "no"));
        }
        match line.as_str() {
            STOP if self.stop_fails => ok("Something seems to be wrong\n"),
            STOP => {
                self.aio_stopped.store(true, Ordering::SeqCst);
                ok("stopped\n")
            }
            START if self.start_fails => ok("Something seems to be wrong\n"),
            START => {
                self.aio_stopped.store(false, Ordering::SeqCst);
                ok("started\n")
            }
            "docker ps -a --format json" if stopped => ok(&crate::testing::ps_json(
                "nextcloud-aio-mastercontainer running\nnextcloud-aio-nextcloud exited\n",
            )),
            "docker ps --format {{.Names}}" if stopped => ok("nextcloud-aio-mastercontainer\n"),
            "systemctl reboot" => Ok(Output::exited(self.reboot_status, "", "")),
            "systemctl is-system-running" => ok(&self.system.lock().unwrap().clone()),
            l if l == format!("docker compose -f {COMPOSE} down --timeout 300") => {
                self.compose_down.store(true, Ordering::SeqCst);
                ok("")
            }
            l if l.starts_with(&format!("docker compose -f {COMPOSE} up -d")) => {
                self.compose_down.store(false, Ordering::SeqCst);
                ok("")
            }
            l if l
                == format!(
                    "docker compose -f {COMPOSE} ps --services --status running --status restarting --status paused"
                ) =>
            {
                ok(if self.compose_down.load(Ordering::SeqCst) {
                    ""
                } else {
                    "synapse\n"
                })
            }
            _ => self.base.run(command),
        }
    }
}

struct Rig {
    bench: Bench,
    state: RunState,
    locks: Locks,
    maintenance: MaintenanceLock,
    facts: Facts,
    clock: AtomicI64,
    compose: Vec<String>,
}

impl Rig {
    fn new(needrestart: &str) -> (Self, RoutedRunner) {
        let bench = Bench::new();
        bench.write("proc/sys/kernel/random/boot_id", &format!("{BOOT}\n"));
        let base = RoutedRunner::new();
        idle_routes(&base);
        answer(&base, "needrestart -b -r l", 0, needrestart);
        answer(&base, "systemctl is-system-running", 0, "running\n");
        let locks = Locks::open(bench.paths.lock_dir()).unwrap();
        let maintenance = locks.maintenance().unwrap().unwrap();
        let state = RunState::new(bench.paths.run_marker());
        (
            Self {
                bench,
                state,
                locks,
                maintenance,
                facts: Facts::none(),
                clock: AtomicI64::new(NOW),
                compose: vec![COMPOSE.to_owned()],
            },
            base,
        )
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
            nightly_run_id: None,
            aio: self.bench.aio(),
        }
    }

    fn run(
        &self,
        runner: &dyn Runner,
        test: bool,
        docker: bool,
        summary: Option<&str>,
    ) -> (std::result::Result<(), RunFailure>, String) {
        let env = self.env(runner);
        let clock = || self.clock.fetch_add(1, Ordering::SeqCst);
        let sleep = |_: Duration| {};
        let has_tool = move |_: &str| docker;
        let mut reboot = Reboot::new(
            &env,
            &self.state,
            &self.locks,
            &self.compose,
            &clock,
            &sleep,
            &has_tool,
            summary.map(str::to_owned),
        );
        let mut out = Vec::new();
        let result = reboot.run(&self.maintenance, test, &mut out);
        (result, String::from_utf8(out).unwrap())
    }

    fn titles(&self) -> Vec<String> {
        self.bench
            .notify
            .sent()
            .into_iter()
            .map(|(_, t, _)| t)
            .collect()
    }

    fn marker(&self) -> String {
        std::fs::read_to_string(self.bench.paths.planned_reboot_file()).unwrap_or_default()
    }
}

#[test]
fn the_evaluation_lists_reasons_and_blockers_like_bash() {
    let (rig, base) = Rig::new(
        "NEEDRESTART-VER: 3.11\nNEEDRESTART-KSTA: 3\nNEEDRESTART-UCSTA: 2\nNEEDRESTART-SVC: ssh.service\nNEEDRESTART-SVC: cron.service\n",
    );
    // an unfinished run, unrestored services, AIO busy
    rig.bench.write("var/lib/axiom/backup-services", "x\n");
    answer(
        &base,
        "docker ps -a --format json",
        0,
        &crate::testing::ps_json(
            "nextcloud-aio-mastercontainer running\nnextcloud-aio-nextcloud exited\n",
        ),
    );
    let env = rig.env(&base);
    let found = evaluate(&env, &rig.state, true).unwrap();
    let mut out = Vec::new();
    found.print(&mut out);
    let text = String::from_utf8(out).unwrap();
    assert!(text.starts_with("Reboot required: yes\nReboot reason: kernel\nReboot reason: cpu-microcode\nReboot reason: services: ssh.service cron.service\nReboot blocked: yes\n"), "{text}");
    assert!(
        text.contains(
            "Reboot blocker: managed services were not restored (service state file exists)\n"
        ),
        "{text}"
    );
    assert!(
        text.contains("Reboot blocker: AIO services are not running (state: stopped)\n"),
        "{text}"
    );
}

#[test]
fn nothing_to_do_and_nothing_blocking_prints_the_short_form() {
    let (rig, base) = Rig::new(NOTHING);
    let env = rig.env(&base);
    let found = evaluate(&env, &rig.state, true).unwrap();
    let mut out = Vec::new();
    found.print(&mut out);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "Reboot required: no\nReboot blocked: no\n"
    );
}

#[test]
fn an_unfinished_run_without_docker_blocks() {
    let (rig, base) = Rig::new(KERNEL);
    rig.state
        .begin(&rig.maintenance, "old", "b", 1, NOW)
        .unwrap();
    let env = rig.env(&base);
    let found = evaluate(&env, &rig.state, false).unwrap();
    assert_eq!(
        found.blockers,
        [
            "unfinished maintenance run (status: running)",
            "docker is not installed; the managed services cannot be verified"
        ]
    );
}

#[test]
fn an_unusable_needrestart_answer_is_an_error() {
    let (rig, base) = Rig::new("garbage\n");
    let env = rig.env(&base);
    let error = evaluate(&env, &rig.state, true).unwrap_err();
    assert!(
        error
            .message()
            .starts_with("needrestart could not evaluate the reboot state: "),
        "{}",
        error.message()
    );
    answer(&base, "needrestart -b -r l", 1, "");
    let error = evaluate(&env, &rig.state, true).unwrap_err();
    assert_eq!(
        error.message(),
        "needrestart could not evaluate the reboot state."
    );
}

#[test]
fn without_a_reason_nothing_happens_and_nothing_is_stopped() {
    let (rig, base) = Rig::new(NOTHING);
    let sim = Sim::new(base);
    let (result, out) = rig.run(&sim, false, true, None);
    assert!(result.is_ok());
    assert_eq!(out, "Reboot required: no\nReboot blocked: no\n");
    assert!(
        !sim.calls()
            .iter()
            .any(|c| c == STOP || c == "systemctl reboot")
    );
}

#[test]
fn a_test_run_forces_the_path_but_blockers_still_block() {
    let (rig, base) = Rig::new(NOTHING);
    rig.bench.write("var/lib/axiom/backup-services", "x\n");
    let sim = Sim::new(base);
    let (result, out) = rig.run(&sim, true, true, None);
    let failure = result.unwrap_err();
    assert!(failure.safe);
    assert_eq!(
        failure.error.message(),
        "The reboot is blocked by critical errors: managed services were not restored (service state file exists)"
    );
    assert!(out.starts_with("Reboot required: no\n"), "{out}");
    let sent = rig.bench.notify.sent();
    let (level, title, text) = sent.last().unwrap();
    assert_eq!(
        (*level, title.as_str()),
        (
            Level::Alert(crate::notify::Why::ActionNeeded("axiom reboot evaluate")),
            "AXIOM reboot blocked"
        )
    );
    assert!(
        text.starts_with("A reboot is required (manual test), but critical errors prevent it: "),
        "{text}"
    );
    assert!(!sim.calls().iter().any(|c| c == STOP));
}

#[test]
fn a_planned_reboot_stops_everything_writes_the_marker_and_reboots() {
    let (rig, base) = Rig::new(KERNEL);
    let sim = Sim::new(base);
    let (result, _) = rig.run(&sim, false, true, Some("Night\nsummary"));
    result.unwrap();
    let calls = sim.calls();
    let position = |needle: &str| calls.iter().position(|c| c == needle).unwrap();
    // V-546: AIO and the services stop side by side, both before the reboot.
    assert!(position(STOP) < position("systemctl reboot"));
    assert!(
        position(&format!("docker compose -f {COMPOSE} down --timeout 300"))
            < position("systemctl reboot")
    );
    // nothing is started again: the recovery after the boot does that
    assert!(!calls.iter().any(|c| c == START || c.contains(" up -d")));
    let marker = rig.marker();
    assert!(
        marker.starts_with("format=1\nreason=kernel\ncreated_at="),
        "{marker}"
    );
    assert!(
        marker.contains(&format!(
            "boot_id={BOOT}\nrun_id=r1\nsummary=Night summary\n"
        )),
        "{marker}"
    );
    // the plan of the stopped services stays for the recovery
    assert!(rig.bench.paths.backup_services_file().exists());
    assert!(!rig.bench.paths.run_marker().exists());
    let sent = rig.bench.notify.sent();
    assert_eq!(sent[0].1, "AXIOM is restarting the server");
    assert_eq!(
        sent[0].2,
        "Restarting now; AIO and the services start again after boot.\n\nNight summary"
    );
}

#[test]
fn a_shutdown_that_ends_the_request_counts_as_a_reboot() {
    let (rig, base) = Rig::new(KERNEL);
    let mut sim = Sim::new(base);
    sim.reboot_status = 143;
    *sim.system.lock().unwrap() = "stopping\n".to_owned();
    let (result, _) = rig.run(&sim, false, true, None);
    result.unwrap();
    assert!(rig.marker().starts_with("format=1\n"));
}

#[test]
fn a_failed_reboot_request_restores_everything_and_removes_the_marker() {
    let (rig, base) = Rig::new(KERNEL);
    let mut sim = Sim::new(base);
    sim.reboot_status = 1;
    let (result, _) = rig.run(&sim, false, true, None);
    let failure = result.unwrap_err();
    // V-205: everything runs again, so nothing is left to recover
    assert!(failure.safe);
    assert_eq!(
        failure.error.message(),
        "The reboot request failed with exit status 1."
    );
    assert!(rig.marker().is_empty());
    let calls = sim.calls();
    assert!(calls.iter().any(|c| c == START), "AIO is started again");
    assert!(
        calls
            .iter()
            .any(|c| c.starts_with(&format!("docker compose -f {COMPOSE} up -d")))
    );
    assert!(
        rig.titles()
            .contains(&"AXIOM reboot request failed".to_owned())
    );
}

#[test]
fn a_failed_reboot_request_with_a_failed_restoration_leaves_the_marker_for_recovery() {
    // V-205: `safe` is read from the world after the restoration.
    let (rig, base) = Rig::new(KERNEL);
    let mut sim = Sim::new(base);
    sim.reboot_status = 1;
    sim.start_fails = true;
    let (result, _) = rig.run(&sim, false, true, None);
    let failure = result.unwrap_err();
    assert!(!failure.safe, "AIO is still stopped");
}

#[test]
fn a_failed_aio_stop_aborts_and_restores() {
    let (rig, base) = Rig::new(KERNEL);
    let mut sim = Sim::new(base);
    sim.stop_fails = true;
    let (result, _) = rig.run(&sim, false, true, None);
    let failure = result.unwrap_err();
    assert!(failure.safe, "AIO runs again after the restoration");
    assert!(
        failure
            .error
            .message()
            .starts_with("Planned reboot aborted: AIO could not be stopped safely: "),
        "{}",
        failure.error.message()
    );
    assert!(!sim.calls().iter().any(|c| c == "systemctl reboot"));
    assert!(
        rig.titles()
            .contains(&"AXIOM planned reboot aborted".to_owned())
    );
    assert!(rig.marker().is_empty());
}

#[test]
fn a_busy_aio_repository_defers_the_reboot() {
    let (rig, base) = Rig::new(KERNEL);
    let other = Locks::open(rig.bench.paths.lock_dir()).unwrap();
    let _busy = other
        .repository("aio-borg", Mode::Exclusive)
        .unwrap()
        .unwrap();
    let sim = Sim::new(base);
    let (result, _) = rig.run(&sim, false, true, None);
    result.unwrap();
    let sent = rig.bench.notify.sent();
    let (level, title, text) = sent.last().unwrap();
    assert_eq!(
        (*level, title.as_str()),
        (Level::Info, "AXIOM reboot deferred")
    );
    assert_eq!(
        text,
        "The AIO Borg repository is busy; the required reboot (kernel) was not prepared and is retried at the next run."
    );
    assert!(!sim.calls().iter().any(|c| c == STOP));
}

#[test]
fn a_marker_of_this_boot_means_the_last_reboot_did_not_happen() {
    let (rig, base) = Rig::new(KERNEL);
    rig.bench.write(
        "var/lib/axiom/planned-reboot",
        &format!("format=1\nreason=kernel\ncreated_at=1\nboot_id={BOOT}\nrun_id=x\n"),
    );
    let sim = Sim::new(base);
    let (result, _) = rig.run(&sim, false, true, None);
    result.unwrap();
    assert!(
        rig.titles()
            .contains(&"AXIOM previous planned reboot did not happen".to_owned())
    );
}

#[test]
fn a_marker_of_another_boot_is_replaced_with_a_warning_only() {
    let (rig, base) = Rig::new(KERNEL);
    rig.bench.write(
        "var/lib/axiom/planned-reboot",
        "format=1\nreason=kernel\ncreated_at=1\nboot_id=11111111-2222-3333-4444-555555555555\nrun_id=x\n",
    );
    let sim = Sim::new(base);
    let (result, _) = rig.run(&sim, false, true, None);
    result.unwrap();
    assert!(
        !rig.titles()
            .contains(&"AXIOM previous planned reboot did not happen".to_owned())
    );
    assert!(rig.marker().contains(&format!("boot_id={BOOT}")));
}

#[test]
fn the_marker_values_are_one_redacted_line_of_at_most_500_characters() {
    let (rig, _) = Rig::new(KERNEL);
    let runner = RoutedRunner::new();
    let env = rig.env(&runner);
    let long = format!("a\nb\tc{}", "x".repeat(600));
    let clean = sanitize(&env, &long);
    assert_eq!(clean.chars().count(), 500);
    assert!(clean.starts_with("a b c"));
    assert!(valid_boot_id(BOOT));
    assert!(!valid_boot_id("not-a-boot-id"));
}

#[test]
fn inside_a_nightly_run_the_announcement_carries_the_night_report_in_the_layout() {
    let (mut rig, base) = Rig::new(KERNEL);
    let file = rig.bench.dir.path().join("facts");
    std::fs::write(&file, "nextcloud_version\t35.0.2|35.0.3\n").unwrap();
    rig.facts = Facts::at(file);
    let sim = Sim::new(base);
    let (result, _) = rig.run(&sim, false, true, Some("Night summary"));
    result.unwrap();
    let sent = rig.bench.notify.sent();
    assert_eq!(sent[0].1, "AXIOM is restarting the server");
    assert!(sent[0].2.contains("Nextcloud 35.0.2"), "{}", sent[0].2);
    assert!(
        sent[0]
            .2
            .contains("Restarting now; AIO and the services start again after boot."),
        "{}",
        sent[0].2
    );
}

#[test]
fn without_aio_only_the_managed_services_stop_for_the_reboot() {
    // V-298
    let (rig, base) = Rig::new(KERNEL);
    rig.bench.without_aio();
    let sim = Sim::new(base);
    let (result, shown) = rig.run(&sim, false, true, None);
    result.unwrap();
    assert!(shown.contains("Reboot blocked: no"), "{shown}");
    let calls = sim.calls();
    assert!(calls.contains(&format!("docker compose -f {COMPOSE} down --timeout 300")));
    assert!(calls.contains(&"systemctl reboot".to_owned()));
    assert!(
        !calls.iter().any(|c| c.contains("nextcloud-aio")),
        "{calls:?}"
    );
    assert_eq!(
        rig.bench.notify.sent()[0].2,
        "Restarting now; the services start again after boot."
    );
}

#[test]
fn without_aio_a_failed_reboot_request_restores_the_services() {
    let (rig, base) = Rig::new(KERNEL);
    rig.bench.without_aio();
    let mut sim = Sim::new(base);
    sim.reboot_status = 1;
    let (result, _) = rig.run(&sim, false, true, None);
    assert!(result.unwrap_err().safe, "nothing is left to recover");
    let calls = sim.calls();
    assert!(calls.iter().any(|c| c.contains(" up -d")), "{calls:?}");
    assert!(!calls.iter().any(|c| c.contains("nextcloud-aio")));
    let (_, title, text) = rig.bench.notify.sent().pop().unwrap();
    assert_eq!(title, "AXIOM reboot request failed");
    assert!(
        text.contains("The managed services are being restored."),
        "{text}"
    );
}

#[test]
fn by_hand_nothing_is_evaluated_and_the_next_boot_knows_it_was_wanted() {
    // V-494: a plain 'systemctl poweroff' raised "unplanned reboot".
    let (rig, base) = Rig::new("unused");
    answer(&base, "systemctl poweroff", 0, "");
    let sim = Sim::new(base);
    let env = rig.env(&sim);
    let clock = || NOW;
    let sleep = |_: Duration| {};
    let has_tool = |_: &str| true;
    let mut reboot = Reboot::new(
        &env,
        &rig.state,
        &rig.locks,
        &rig.compose,
        &clock,
        &sleep,
        &has_tool,
        None,
    );
    let mut out = Vec::new();
    let result = reboot.run_by_hand(&rig.maintenance, Power::Off, &mut out);
    assert!(result.is_ok(), "{}", rig.bench.log.text());
    let calls = sim.calls();
    assert!(!calls.iter().any(|c| c.starts_with("needrestart")));
    assert!(calls.iter().any(|c| c == STOP) && calls.iter().any(|c| c == "systemctl poweroff"));
    assert!(
        rig.marker().contains("reason=power off by hand"),
        "{}",
        rig.marker()
    );
    assert!(
        rig.titles()
            .contains(&"AXIOM is powering off the server".to_owned())
    );
}

#[test]
fn aio_and_the_services_stop_side_by_side() {
    let (rig, base) = Rig::new(KERNEL);
    let mut sim = Sim::new(base);
    let (called, seen) = channel();
    sim.together = Some((called, Mutex::new(seen)));
    rig.run(&sim, false, true, None).0.unwrap();
    assert!(
        sim.met.load(Ordering::SeqCst),
        "the services did not stop while AIO was stopping"
    );
}

#[test]
fn a_failed_aio_stop_leaves_the_services_running_again() {
    let (rig, base) = Rig::new(KERNEL);
    let mut sim = Sim::new(base);
    sim.stop_fails = true;
    rig.run(&sim, false, true, None).0.unwrap_err();
    let calls = sim.calls();
    let up = format!("docker compose -f {COMPOSE} up -d");
    assert!(calls.iter().any(|c| c.starts_with(&up)), "{calls:?}");
}

#[test]
fn a_failed_service_stop_starts_aio_again_and_does_not_reboot() {
    let (rig, base) = Rig::new(KERNEL);
    let mut sim = Sim::new(base);
    sim.down_fails = true;
    let (result, _) = rig.run(&sim, false, true, None);
    assert_eq!(
        result.unwrap_err().error.message(),
        "Planned reboot aborted: A managed service could not be stopped safely."
    );
    let calls = sim.calls();
    assert!(calls.iter().any(|c| c == STOP));
    assert!(calls.iter().any(|c| c == START), "{calls:?}");
    assert!(!calls.iter().any(|c| c == "systemctl reboot"));
    assert!(rig.marker().is_empty());
}

#[test]
fn an_unfinished_run_refuses_before_anything_is_announced() {
    let (rig, base) = Rig::new("unused");
    rig.state
        .begin(&rig.maintenance, "old", BOOT, 1, NOW)
        .unwrap();
    let sim = Sim::new(base);
    let env = rig.env(&sim);
    let clock = || NOW;
    let sleep = |_: Duration| {};
    let has_tool = |_: &str| true;
    let mut reboot = Reboot::new(
        &env,
        &rig.state,
        &rig.locks,
        &rig.compose,
        &clock,
        &sleep,
        &has_tool,
        None,
    );
    let mut out = Vec::new();
    let result = reboot.run_by_hand(&rig.maintenance, Power::Off, &mut out);
    assert!(result.is_err());
    assert!(rig.titles().is_empty(), "{:?}", rig.titles());
}
