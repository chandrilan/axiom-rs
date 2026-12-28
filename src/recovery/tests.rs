//! Tests of boot recovery with replayed command outputs.

use super::*;
use crate::aio::tests::{answer, idle_routes};
use crate::history::Query;
use crate::lock::Locks;
use crate::lock::Mode;
use crate::notify::Level;
use crate::record::Facts;
use crate::testing::Bench;
use jiff::tz::TimeZone;
use std::cell::{Cell, RefCell};

const NOW: i64 = 1_796_868_000;
const BOOT: &str = "0b9c1d2e-3f4a-4b5c-8d6e-7f8091a2b3c4";
const OLD_BOOT: &str = "1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d";
const FILE: &str = "/srv/stack/docker-compose.yml";

struct Rig {
    bench: Bench,
    locks: Locks,
    facts: Facts,
    sleeps: Cell<u32>,
    compose: Vec<String>,
}

fn rig() -> Rig {
    let bench = Bench::new();
    bench.write("proc/sys/kernel/random/boot_id", &format!("{BOOT}\n"));
    crate::fsutil::create_private_dir(&bench.paths.state_dir()).unwrap();
    let locks = Locks::open(bench.paths.lock_dir()).unwrap();
    Rig {
        bench,
        locks,
        facts: Facts::none(),
        sleeps: Cell::new(0),
        compose: vec![FILE.to_owned()],
    }
}

fn mounts_ok(rig: &Rig) {
    for mount in rig.bench.paths.required_mounts() {
        rig.bench
            .route(&format!("mountpoint -q -- {}", mount.display()), "");
    }
}

fn compose_ok(rig: &Rig, running: &str) {
    rig.bench
        .route(&format!("docker compose -f {FILE} up -d"), "");
    rig.bench.route(
        &format!("docker compose -f {FILE} ps --services --status running --status restarting --status paused"),
        running,
    );
    for profiles in ["", " --profile *"] {
        rig.bench.route(
            &format!("docker compose -f {FILE}{profiles} config --services"),
            "web\ndb\n",
        );
    }
}

fn healthy(rig: &Rig) {
    idle_routes(&rig.bench.runner);
    mounts_ok(rig);
    compose_ok(rig, "web\ndb\n");
}

impl Rig {
    fn record_boot(&self, id: &str) {
        self.bench.write(
            "var/lib/axiom/boot-state",
            &format!("format=1\nboot_id={id}\nupdated_at=1\n"),
        );
    }

    fn marker(&self, boot: &str, created: i64, extra: &str) {
        self.bench.write(
            "var/lib/axiom/planned-reboot",
            &format!(
                "format=1\nreason=kernel\ncreated_at={created}\nboot_id={boot}\nrun_id=r7\n{extra}"
            ),
        );
    }

    fn run(&self, nightly_step: bool) -> Result<()> {
        self.run_as(nightly_step, false)
    }

    fn run_as(&self, nightly_step: bool, scheduled: bool) -> Result<()> {
        let env = Env {
            paths: &self.bench.paths,
            runner: self.bench.runner.as_ref(),
            logger: &self.bench.logger,
            notify: &self.bench.notify,
            history: Some(&self.bench.history),
            facts: &self.facts,
            now: NOW,
            zone: TimeZone::UTC,
            nightly_run_id: None,
            aio: self.bench.aio(),
        };
        let state = RunState::new(self.bench.paths.run_marker());
        let clock = || NOW;
        let sleep = |_: Duration| self.sleeps.set(self.sleeps.get() + 1);
        let has_tool = |_: &str| true;
        Recovery {
            env: &env,
            state: &state,
            locks: &self.locks,
            compose: &self.compose,
            clock: &clock,
            sleep: &sleep,
            has_tool: &has_tool,
            nightly_step,
            scheduled,
        }
        .run()
    }

    fn sent(&self) -> Vec<(Level, String)> {
        self.bench
            .notify
            .sent()
            .into_iter()
            .map(|(l, s, _)| (l, s))
            .collect()
    }

    fn boot_state(&self) -> String {
        self.bench.read("var/lib/axiom/boot-state")
    }

    fn events(&self, kind: &str) -> Vec<String> {
        self.bench
            .history
            .events(&Query {
                kind: Some(kind.to_owned()),
                ..Query::default()
            })
            .unwrap()
            .into_iter()
            .map(|e| serde_json::Value::Object(e.data).to_string())
            .collect()
    }

    fn incidents(&self) -> Vec<String> {
        let dir = self.bench.paths.state_dir();
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(std::result::Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("incident-"))
            .collect();
        names.sort();
        names
    }
}

#[test]
fn the_first_boot_is_recorded_when_there_is_nothing_to_recover() {
    let rig = rig();
    rig.run(false).unwrap();
    assert_eq!(
        rig.boot_state(),
        format!("format=1\nboot_id={BOOT}\nupdated_at={NOW}\n")
    );
    assert!(rig.sent().is_empty());
    assert!(rig.bench.runner.calls().is_empty());
}

#[test]
fn the_same_boot_without_evidence_does_nothing() {
    let rig = rig();
    rig.record_boot(BOOT);
    let before = rig.boot_state();
    rig.run(false).unwrap();
    assert_eq!(rig.boot_state(), before);
    assert!(rig.bench.runner.calls().is_empty());
    assert!(rig.sent().is_empty());
}

#[test]
fn an_unplanned_reboot_is_alerted_recovered_and_recorded() {
    let rig = rig();
    rig.record_boot(OLD_BOOT);
    healthy(&rig);
    rig.run(false).unwrap();
    assert_eq!(
        rig.sent(),
        [
            (
                Level::Alert(crate::notify::Why::ServiceDown),
                "AXIOM detected an unplanned reboot".to_owned()
            ),
            (Level::Info, "AXIOM boot recovery completed".to_owned()),
        ]
    );
    assert!(rig.boot_state().contains(&format!("boot_id={BOOT}")));
    assert!(
        !rig.bench.paths.run_marker().exists(),
        "the run marker is finished"
    );
    assert_eq!(rig.incidents().len(), 1);
    assert!(
        rig.incidents()[0].ends_with("-boot.txt"),
        "{:?}",
        rig.incidents()
    );
    let text =
        std::fs::read_to_string(rig.bench.paths.state_dir().join(&rig.incidents()[0])).unwrap();
    assert!(
        text.contains(&format!(
            "Unplanned reboot detected (previous boot id: {OLD_BOOT})."
        )),
        "{text}"
    );
    assert!(rig.bench.paths.state_dir().join("evidence").is_dir());
    let calls: Vec<String> = rig
        .bench
        .runner
        .calls()
        .iter()
        .map(Command::display)
        .collect();
    assert!(
        calls.contains(&format!("docker compose -f {FILE} up -d")),
        "{calls:?}"
    );
    assert!(
        !rig.bench
            .paths
            .run_dir()
            .join("recovery-attempts-boot-recovery")
            .exists(),
        "budget reset"
    );
}

#[test]
fn a_planned_reboot_is_confirmed_without_alert_and_without_a_second_message() {
    let rig = rig();
    rig.record_boot(OLD_BOOT);
    rig.marker(OLD_BOOT, NOW - 120, "");
    healthy(&rig);
    rig.run(false).unwrap();
    // no unplanned alert; the confirmation is the only message
    assert_eq!(
        rig.sent(),
        [(Level::Info, "AXIOM planned reboot completed".to_owned())]
    );
    let text = &rig.bench.notify.sent()[0].2;
    assert_eq!(
        text,
        "The server restarted as planned (reason: kernel). Docker, mounts, AIO and managed services were verified."
    );
    assert!(!rig.bench.paths.planned_reboot_file().exists());
    assert_eq!(rig.events("rbt"), [r#"{"why":"kernel","st":"ok"}"#]);
    assert!(rig.incidents().is_empty());
}

#[test]
fn a_planned_reboot_of_the_nightly_run_settles_the_night_and_stays_quiet() {
    let rig = rig();
    rig.record_boot(OLD_BOOT);
    rig.marker(OLD_BOOT, NOW - 120, "summary=Nightly run: backup: ok, 5s\n");
    crate::nightly::state::write(
        &rig.bench.paths,
        NOW - 300,
        "reboot-pending",
        1234,
        "backup: ok, 5s",
    )
    .unwrap();
    healthy(&rig);
    rig.run(false).unwrap();
    assert!(rig.sent().is_empty(), "{:?}", rig.sent());
    let last = crate::nightly::state::read(&rig.bench.paths).unwrap();
    assert_eq!((last.status.as_str(), last.duration_seconds), ("ok", 1234));
    assert_eq!(last.finished_at, Some(NOW));
    assert_eq!(rig.events("rbt").len(), 1);
}

#[test]
fn an_invalid_marker_is_removed_and_the_boot_counts_as_unplanned() {
    let rig = rig();
    rig.record_boot(OLD_BOOT);
    // bound to another boot
    rig.marker("2b9c1d2e-3f4a-4b5c-8d6e-7f8091a2b3c4", NOW - 120, "");
    healthy(&rig);
    rig.run(false).unwrap();
    assert!(!rig.bench.paths.planned_reboot_file().exists());
    assert_eq!(rig.sent()[0].1, "AXIOM detected an unplanned reboot");
    assert_eq!(rig.incidents().len(), 2, "{:?}", rig.incidents());
}

#[test]
fn what_makes_a_marker_valid() {
    let rig = rig();
    let paths = &rig.bench.paths;
    let file = "var/lib/axiom/planned-reboot";
    let good = format!(
        "format=1\nreason=kernel\ncreated_at={}\nboot_id={OLD_BOOT}\nrun_id=r7\n",
        NOW - 5
    );
    rig.bench.write(file, &good);
    assert!(boot::planned_marker_valid(paths, OLD_BOOT, NOW));
    for bad in [
        good.replace("format=1", "format=2"),
        good.replace("reason=kernel\n", ""),
        good.replace("run_id=r7", "run_id=a b"),
        good.replace("reason=kernel", "reason="),
        format!("{good}reason=again\n"),
        format!("{good}extra=1\n"),
        format!("{good}no equals sign\n"),
        good.replace(
            &format!("created_at={}", NOW - 5),
            &format!("created_at={}", NOW + 400),
        ),
        good.replace(&format!("created_at={}", NOW - 5), "created_at=soon"),
    ] {
        rig.bench.write(file, &bad);
        assert!(!boot::planned_marker_valid(paths, OLD_BOOT, NOW), "{bad}");
    }
    rig.bench.write(file, &format!("{good}summary=\n"));
    assert!(
        boot::planned_marker_valid(paths, OLD_BOOT, NOW),
        "an empty summary is allowed"
    );
    rig.bench.write(file, &good);
    assert!(
        !boot::planned_marker_valid(paths, BOOT, NOW),
        "bound to the previous boot"
    );
    // a marker that lies up to five minutes ahead is tolerated
    rig.bench.write(
        file,
        &good.replace(
            &format!("created_at={}", NOW - 5),
            &format!("created_at={}", NOW + 300),
        ),
    );
    assert!(boot::planned_marker_valid(paths, OLD_BOOT, NOW));
}

#[test]
fn a_recorded_plan_starts_exactly_the_recorded_services_and_is_removed_after_verification() {
    let rig = rig();
    rig.record_boot(OLD_BOOT);
    rig.bench
        .write("var/lib/axiom/backup-services", &format!("{FILE}\tweb\n"));
    healthy(&rig);
    rig.bench
        .route(&format!("docker compose -f {FILE} up -d web"), "");
    rig.bench.route(
        &format!("docker compose -f {FILE} ps --services --status running --status restarting --status paused"),
        "web\n",
    );
    rig.run(false).unwrap();
    let calls: Vec<String> = rig
        .bench
        .runner
        .calls()
        .iter()
        .map(Command::display)
        .collect();
    assert!(
        calls.contains(&format!("docker compose -f {FILE} up -d web")),
        "{calls:?}"
    );
    assert!(
        !calls.contains(&format!("docker compose -f {FILE} up -d")),
        "no fallback start"
    );
    assert!(
        !rig.bench.paths.backup_services_file().exists(),
        "plan removed after the verification"
    );
    // Only an unusable plan gets the fallback warning, a recorded one not.
    assert!(
        !rig.bench
            .log
            .text()
            .contains("was removed after the verified fallback"),
        "{}",
        rig.bench.log.text()
    );
}

#[test]
fn a_file_the_plan_shows_as_started_is_only_verified_not_started_again() {
    // V-143: after a power cut the plan says how far each file got.
    let rig = rig();
    rig.record_boot(OLD_BOOT);
    rig.bench.write(
        "var/lib/axiom/backup-services",
        &format!("{FILE}\tweb\tstarted\n"),
    );
    healthy(&rig);
    rig.bench.route(
        &format!("docker compose -f {FILE} ps --services --status running --status restarting --status paused"),
        "web\n",
    );
    rig.run(false).unwrap();
    let calls: Vec<String> = rig
        .bench
        .runner
        .calls()
        .iter()
        .map(Command::display)
        .collect();
    assert!(calls.iter().all(|c| !c.contains(" up -d")), "{calls:?}");
    assert!(!rig.bench.paths.backup_services_file().exists());
}

#[test]
fn a_plan_survives_a_changed_list_of_managed_files() {
    // V-154: a file taken out of the list since the plan was written is named,
    // not started; the rest of the plan is still restored (no fallback start).
    let rig = rig();
    rig.record_boot(OLD_BOOT);
    rig.bench.write(
        "var/lib/axiom/backup-services",
        &format!("{FILE}\tweb\n/srv/gone/docker-compose.yml\tdb\n"),
    );
    healthy(&rig);
    rig.bench
        .route(&format!("docker compose -f {FILE} up -d web"), "");
    rig.bench.route(
        &format!("docker compose -f {FILE} ps --services --status running --status restarting --status paused"),
        "web\n",
    );
    rig.run(false).unwrap();
    let calls: Vec<String> = rig
        .bench
        .runner
        .calls()
        .iter()
        .map(Command::display)
        .collect();
    assert!(calls.contains(&format!("docker compose -f {FILE} up -d web")));
    assert!(!calls.iter().any(|c| c.contains("/srv/gone")), "{calls:?}");
    assert!(!calls.contains(&format!("docker compose -f {FILE} up -d")));
    let log = rig.bench.log.text();
    assert!(
        log.contains("/srv/gone/docker-compose.yml is no longer a managed Compose file"),
        "{log}"
    );
    assert!(!log.contains("The recorded service state is unreadable"));
}

#[test]
fn a_plan_with_an_unknown_step_is_unusable() {
    let rig = rig();
    rig.record_boot(OLD_BOOT);
    rig.bench.write(
        "var/lib/axiom/backup-services",
        &format!("{FILE}\tweb\tsideways\n"),
    );
    healthy(&rig);
    rig.run(false).unwrap();
    assert!(
        rig.bench
            .log
            .text()
            .contains("The recorded service state is unreadable")
    );
}

#[test]
fn an_unreadable_plan_falls_back_to_starting_everything() {
    let rig = rig();
    rig.record_boot(OLD_BOOT);
    rig.bench
        .write("var/lib/axiom/backup-services", "garbage without a tab\n");
    healthy(&rig);
    rig.run(false).unwrap();
    let calls: Vec<String> = rig
        .bench
        .runner
        .calls()
        .iter()
        .map(Command::display)
        .collect();
    assert!(calls.contains(&format!("docker compose -f {FILE} up -d")));
    assert!(rig.bench.log.text().contains(
        "The recorded service state is unreadable; falling back to starting all managed services."
    ));
    // Verified: the unusable plan must not stay behind (it would block the
    // next maintenance run and repeat the fallback).
    assert!(
        !rig.bench.paths.backup_services_file().exists(),
        "the unusable plan is removed after the verified fallback"
    );
}

#[test]
fn without_any_plan_the_fallback_has_nothing_to_remove_and_does_not_fail() {
    let rig = rig();
    rig.record_boot(OLD_BOOT);
    assert!(!rig.bench.paths.backup_services_file().exists());
    healthy(&rig);
    rig.run(false).unwrap();
    let log = rig.bench.log.text();
    assert!(!log.contains("Could not remove"), "{log}");
    assert!(
        !log.contains("was removed after the verified fallback"),
        "{log}"
    );
}

#[test]
fn a_service_that_does_not_come_back_fails_the_recovery_and_keeps_the_plan() {
    let rig = rig();
    rig.record_boot(OLD_BOOT);
    rig.bench.write(
        "var/lib/axiom/backup-services",
        &format!("{FILE}\tweb db\n"),
    );
    healthy(&rig);
    rig.bench
        .route(&format!("docker compose -f {FILE} up -d web db"), "");
    rig.bench
        .route(&format!("docker compose -f {FILE} up -d db"), "");
    rig.bench.route(
        &format!("docker compose -f {FILE} ps --services --status running --status restarting --status paused"),
        "web\n",
    );
    let error = rig.run(false).unwrap_err();
    assert_eq!(
        error.message(),
        "Boot recovery finished with an unverified system state."
    );
    assert_eq!(error.exit_code(), 1);
    assert!(
        rig.bench.paths.backup_services_file().exists(),
        "the next attempt starts the same services"
    );
    assert!(
        rig.boot_state().contains(OLD_BOOT),
        "the boot is not recorded"
    );
    assert!(
        rig.bench.paths.run_marker().exists(),
        "the marker stays as the trigger of the next attempt (V-177)"
    );
    let subjects: Vec<String> = rig.sent().into_iter().map(|(_, s)| s).collect();
    assert!(
        subjects.contains(&"AXIOM boot recovery is incomplete".to_owned()),
        "{subjects:?}"
    );
    assert!(
        subjects.contains(&"AXIOM could not restore managed services".to_owned()),
        "{subjects:?}"
    );
    assert!(
        rig.sleeps.get() >= 11,
        "twelve verification attempts: {}",
        rig.sleeps.get()
    );
    // a second attempt in the same boot does not repeat the alert
    let before = rig.sent().len();
    rig.run(false).unwrap_err();
    assert_eq!(
        rig.sent()
            .iter()
            .filter(|(_, s)| s == "AXIOM boot recovery is incomplete")
            .count(),
        1,
        "{:?} (before: {before})",
        rig.sent()
    );
}

#[test]
fn a_boot_without_docker_stops_after_the_wait() {
    let rig = rig();
    rig.record_boot(OLD_BOOT);
    answer(&rig.bench.runner, "docker info", 1, "");
    let error = rig.run(false).unwrap_err();
    assert_eq!(
        error.message(),
        "Boot recovery stopped: Docker is not functional."
    );
    assert_eq!(rig.sleeps.get(), 29, "thirty attempts");
    let subjects: Vec<String> = rig.sent().into_iter().map(|(_, s)| s).collect();
    assert_eq!(
        subjects,
        [
            "AXIOM detected an unplanned reboot",
            "AXIOM boot recovery failed: Docker is not functional"
        ]
    );
    assert!(
        rig.bench.paths.run_marker().exists(),
        "nothing was verified (V-244)"
    );
    assert!(rig.boot_state().contains(OLD_BOOT), "the old record stays");
}

#[test]
fn a_recovery_that_docker_or_a_mount_stopped_is_tried_again_in_the_same_boot() {
    // V-244: the marker went although nothing was started, and the next
    // check said "nothing to recover".
    for docker in [1, 0] {
        let rig = rig();
        rig.record_boot(BOOT);
        rig.bench
            .write("var/lib/axiom/active-run", FAILED_NIGHT_MARKER);
        answer(&rig.bench.runner, "docker info", docker, "");
        for mount in rig.bench.paths.required_mounts() {
            answer(
                &rig.bench.runner,
                &format!("mountpoint -q -- {}", mount.display()),
                1,
                "",
            );
        }
        for attempt in 1..=2 {
            let error = rig.run_as(false, true).unwrap_err();
            assert!(
                error.message().starts_with("Boot recovery stopped"),
                "attempt {attempt}: {}",
                error.message()
            );
        }
    }
}

#[test]
fn a_missing_mount_stops_before_anything_is_started() {
    let rig = rig();
    rig.record_boot(OLD_BOOT);
    answer(&rig.bench.runner, "docker info", 0, "");
    rig.bench.route(
        &format!(
            "mountpoint -q -- {}",
            rig.bench.paths.data_mount().unwrap().display()
        ),
        "",
    );
    answer(
        &rig.bench.runner,
        &format!(
            "mountpoint -q -- {}",
            rig.bench.paths.backup_mount().display()
        ),
        1,
        "",
    );
    let error = rig.run(false).unwrap_err();
    assert_eq!(
        error.message(),
        "Boot recovery stopped: a required filesystem is not mounted."
    );
    let subjects: Vec<String> = rig.sent().into_iter().map(|(_, s)| s).collect();
    assert_eq!(
        subjects[1],
        "AXIOM boot recovery failed: required mount is missing"
    );
    let calls: Vec<String> = rig
        .bench
        .runner
        .calls()
        .iter()
        .map(Command::display)
        .collect();
    assert!(calls.iter().all(|c| !c.contains(" up ")), "{calls:?}");
    assert!(
        rig.bench
            .log
            .text()
            .contains("A required filesystem is not mounted or does not respond: ")
    );
}

#[test]
fn three_attempts_per_boot_then_one_alert() {
    let rig = rig();
    rig.record_boot(OLD_BOOT);
    answer(&rig.bench.runner, "docker info", 1, "");
    for _ in 0..3 {
        rig.run_as(false, true).unwrap_err();
    }
    let sent = rig.sent().len();
    let error = rig.run_as(false, true).unwrap_err();
    assert_eq!(
        error.message(),
        "Boot recovery attempts are exhausted for this boot; manual inspection is required."
    );
    assert_eq!(rig.sent().len(), sent + 1);
    assert_eq!(
        rig.sent().last().unwrap().1,
        "AXIOM boot recovery attempts exhausted"
    );
    rig.run_as(false, true).unwrap_err();
    assert_eq!(rig.sent().len(), sent + 1, "the alert is sent once");
}

#[test]
fn a_running_nightly_is_left_alone_unless_this_is_its_own_step() {
    let rig = rig();
    rig.record_boot(OLD_BOOT);
    healthy(&rig);
    let _night = rig
        .locks
        .acquire("nightly", Mode::Exclusive, Duration::ZERO)
        .unwrap()
        .unwrap();
    rig.run(false).unwrap();
    assert!(rig.bench.runner.calls().is_empty());
    assert!(rig.boot_state().contains(OLD_BOOT));
    rig.run(true).unwrap();
    assert!(
        rig.boot_state().contains(BOOT),
        "as the nightly's step it recovers"
    );
}

#[test]
fn another_maintenance_run_means_no_recovery() {
    let rig = rig();
    let _busy = rig.locks.maintenance().unwrap().unwrap();
    let error = rig.run(false).unwrap_err();
    assert_eq!(
        error.message(),
        "Another AXIOM maintenance run is active; boot recovery was not started."
    );
}

#[test]
fn the_scheduled_check_leaves_a_running_maintenance_alone_quietly() {
    let rig = rig();
    let _busy = rig.locks.maintenance().unwrap().unwrap();
    rig.run_as(false, true).unwrap();
    assert!(rig.sent().is_empty());
    assert!(rig.run_as(true, true).is_err());
}

#[test]
fn without_a_readable_boot_id_nothing_is_recovered() {
    let rig = rig();
    std::fs::remove_file(rig.bench.dir.path().join("proc/sys/kernel/random/boot_id")).unwrap();
    let error = rig.run(false).unwrap_err();
    assert_eq!(error.exit_code(), 3);
    assert_eq!(
        error.message(),
        "Boot recovery could not determine the current boot id."
    );
    assert!(
        rig.bench
            .log
            .text()
            .contains("Cannot read the current boot id from ")
    );
}

#[test]
fn a_marker_of_this_boot_that_is_old_means_the_reboot_did_not_happen() {
    let rig = rig();
    rig.record_boot(BOOT);
    rig.marker(BOOT, NOW - 700, "summary=Nightly run: ok\n");
    rig.run(false).unwrap();
    assert_eq!(
        rig.sent(),
        [(
            Level::Alert(crate::notify::Why::ActionNeeded("axiom reboot evaluate")),
            "AXIOM planned reboot did not happen".to_owned()
        )]
    );
    assert!(!rig.bench.paths.planned_reboot_file().exists());
    let text =
        std::fs::read_to_string(rig.bench.paths.state_dir().join(&rig.incidents()[0])).unwrap();
    assert!(
        text.contains("Summary of the run before the reboot: Nightly run: ok"),
        "{text}"
    );
    // a young marker stays
    let rig = self::rig();
    rig.record_boot(BOOT);
    rig.marker(BOOT, NOW - 100, "");
    rig.run(false).unwrap();
    assert!(rig.bench.paths.planned_reboot_file().exists());
    assert!(rig.sent().is_empty());
}

#[test]
fn leftover_evidence_in_the_same_boot_starts_a_recovery_and_the_old_marker_is_cleared() {
    let rig = rig();
    rig.record_boot(BOOT);
    rig.bench.write(
        "var/lib/axiom/active-run",
        "format = 1\nrun_id = \"old\"\nboot_id = \"x\"\npid = 1\nstarted_at = 5\nphase = \"stopping-services\"\nstatus = \"failed\"\n",
    );
    healthy(&rig);
    // an archive of the format before V-207 is no longer needed (V-207)
    rig.bench
        .write("var/lib/axiom/last-interrupted-run", FAILED_NIGHT_MARKER);
    rig.run(false).unwrap();
    assert!(!rig.bench.paths.run_marker().exists());
    assert!(
        !rig.bench
            .paths
            .state_dir()
            .join("last-interrupted-run")
            .exists(),
        "the old archive is removed"
    );
    // no unplanned alert for the same boot
    assert_eq!(
        rig.sent(),
        [(Level::Info, "AXIOM boot recovery completed".to_owned())]
    );
    assert!(
        rig.bench
            .log
            .text()
            .contains("The unfinished run marker was cleared for recovery: run old (failed), phase stopping-services, exit status none.")
    );
    let _ = RefCell::new(0);
}

#[test]
fn a_damaged_attempt_counter_is_not_taken_for_zero() {
    for content in ["", "abc\n", "99999\n"] {
        let rig = rig();
        rig.record_boot(OLD_BOOT);
        answer(&rig.bench.runner, "docker info", 1, "");
        let run = rig.bench.paths.run_dir();
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(run.join("recovery-attempts-boot-recovery"), content).unwrap();
        let error = rig.run(false).unwrap_err();
        assert!(
            error.message().contains("attempt counter is unusable"),
            "{content:?}: {}",
            error.message()
        );
        assert_eq!(
            rig.sent().last().unwrap().1,
            "AXIOM boot recovery counter damaged"
        );
        assert_eq!(
            std::fs::read_to_string(run.join("recovery-attempts-boot-recovery")).unwrap(),
            content,
            "a damaged counter is left for inspection"
        );
    }
}

const AIO_START: &str =
    "docker exec --env START_CONTAINERS=1 nextcloud-aio-mastercontainer /daily-backup.sh";

/// AIO stopped (Nextcloud container exited) and a start script that fails.
fn aio_stopped_and_start_fails(rig: &Rig) {
    healthy(rig);
    answer(
        &rig.bench.runner,
        "docker ps -a --format json",
        0,
        &crate::testing::ps_json(
            "nextcloud-aio-mastercontainer running\nnextcloud-aio-nextcloud exited\n",
        ),
    );
    answer(
        &rig.bench.runner,
        "docker ps --format {{.Names}}",
        0,
        "nextcloud-aio-mastercontainer\n",
    );
    answer(
        &rig.bench.runner,
        AIO_START,
        0,
        "Daily backup script has started\nERROR: could not start the containers\n",
    );
}

const FAILED_NIGHT_MARKER: &str = "format = 1\nrun_id = \"20261220T041141-289004\"\nboot_id = \"x\"\npid = 1\nstarted_at = 1797736301\nphase = \"aio-daily-backup\"\nstatus = \"failed\"\n";

#[test]
fn a_recovery_that_could_not_start_aio_is_tried_again_by_the_next_check() {
    // 2026-12-20 08:03: the nightly's AIO step had failed with AIO stopped.
    // The recovery check found the marker, could not bring AIO back and
    // removed the marker. The next check said "nothing to recover" and
    // Nextcloud stayed down (V-177).
    let rig = rig();
    rig.record_boot(BOOT);
    rig.bench
        .write("var/lib/axiom/active-run", FAILED_NIGHT_MARKER);
    aio_stopped_and_start_fails(&rig);
    let error = rig.run_as(false, true).unwrap_err();
    assert_eq!(
        error.message(),
        "Boot recovery finished with an unverified system state."
    );
    assert!(
        rig.bench.paths.run_marker().exists(),
        "the unverified recovery keeps its marker as the trigger of the next attempt"
    );
    let error = rig.run_as(false, true).unwrap_err();
    assert_eq!(
        error.message(),
        "Boot recovery finished with an unverified system state."
    );
    // The second check recovered again (it cleared the marker once more)
    // instead of ending with "nothing to recover", which returns Ok.
    let log = rig.bench.log.text();
    assert_eq!(
        log.matches("The unfinished run marker was cleared for recovery")
            .count(),
        2,
        "{log}"
    );
}

#[test]
fn a_repository_check_does_not_hold_back_the_start_of_aio() {
    // 2026-12-20: `borg-check` was running and held the AIO repository. The
    // start of the containers does not need it (V-180).
    let rig = rig();
    rig.record_boot(BOOT);
    rig.bench
        .write("var/lib/axiom/active-run", FAILED_NIGHT_MARKER);
    aio_stopped_and_start_fails(&rig);
    let _check = rig
        .locks
        .repository("aio-borg", crate::lock::Mode::Exclusive)
        .unwrap()
        .unwrap();
    rig.run_as(false, true).unwrap_err();
    assert!(
        rig.bench
            .runner
            .calls()
            .iter()
            .any(|c| c.display() == AIO_START),
        "the start was requested although the repository was busy"
    );
    assert!(
        !rig.bench
            .log
            .text()
            .contains("The AIO Borg repository is busy"),
        "{}",
        rig.bench.log.text()
    );
}

#[test]
fn a_hand_started_recovery_gets_a_fresh_attempt_budget() {
    // V-177: after three scheduled attempts the operator's `boot recover`
    // must still try (a damaged counter stays damaged: V-110).
    let rig = rig();
    rig.record_boot(OLD_BOOT);
    answer(&rig.bench.runner, "docker info", 1, "");
    for _ in 0..3 {
        rig.run_as(false, true).unwrap_err();
    }
    let error = rig.run_as(false, true).unwrap_err();
    assert!(error.message().contains("exhausted"), "{}", error.message());
    let error = rig.run(false).unwrap_err();
    assert!(
        !error.message().contains("exhausted"),
        "{}",
        error.message()
    );
}

#[test]
fn a_recovery_after_a_night_that_reported_itself_stays_in_the_info_room() {
    // 2026-12-20: report (07:56), "boot recovery is incomplete" (08:14) and
    // the monitor (08:30) were three messages for one cause (V-183).
    let rig = rig();
    rig.record_boot(BOOT);
    rig.bench
        .write("var/lib/axiom/active-run", FAILED_NIGHT_MARKER);
    aio_stopped_and_start_fails(&rig);
    rig.run_as(false, true).unwrap_err();
    let level = rig
        .sent()
        .into_iter()
        .find(|(_, s)| s == "AXIOM boot recovery is incomplete")
        .map(|(l, _)| l);
    assert_eq!(level, Some(Level::Info));
}

#[test]
fn a_recovery_after_an_interrupted_run_stays_an_alert() {
    let rig = rig();
    rig.record_boot(BOOT);
    rig.bench.write(
        "var/lib/axiom/active-run",
        &FAILED_NIGHT_MARKER.replace("\"failed\"", "\"interrupted\""),
    );
    aio_stopped_and_start_fails(&rig);
    rig.run_as(false, true).unwrap_err();
    let level = rig
        .sent()
        .into_iter()
        .find(|(_, s)| s == "AXIOM boot recovery is incomplete")
        .map(|(l, _)| l);
    assert_eq!(level, Some(Level::Alert(crate::notify::Why::ServiceDown)));
}

#[test]
fn an_old_archive_does_not_turn_the_alert_into_an_info() {
    // V-185 (a): an archive of an older version may linger. A recovery that
    // cleared no marker must not take it for the report of a failed night.
    let rig = rig();
    rig.record_boot(OLD_BOOT);
    rig.bench
        .write("var/lib/axiom/last-interrupted-run", FAILED_NIGHT_MARKER);
    aio_stopped_and_start_fails(&rig);
    rig.run_as(false, true).unwrap_err();
    let level = rig
        .sent()
        .into_iter()
        .find(|(_, s)| s == "AXIOM boot recovery is incomplete")
        .map(|(l, _)| l);
    assert_eq!(level, Some(Level::Alert(crate::notify::Why::ServiceDown)));
}

#[test]
fn the_delivered_info_does_not_swallow_a_later_alert() {
    // V-185 (b): attempt 1 follows a night that reported itself (info). Its
    // own kept marker is what attempt 2 archives, so attempt 2 is an alert
    // and must be delivered although the info went out already.
    let rig = rig();
    rig.record_boot(BOOT);
    rig.bench
        .write("var/lib/axiom/active-run", FAILED_NIGHT_MARKER);
    aio_stopped_and_start_fails(&rig);
    rig.run_as(false, true).unwrap_err();
    rig.run_as(false, true).unwrap_err();
    let levels: Vec<Level> = rig
        .sent()
        .into_iter()
        .filter(|(_, s)| s == "AXIOM boot recovery is incomplete")
        .map(|(l, _)| l)
        .collect();
    assert_eq!(
        levels,
        vec![Level::Info, Level::Alert(crate::notify::Why::ServiceDown)]
    );
}

#[test]
fn the_alert_for_a_reboot_that_did_not_happen_carries_the_summary_of_the_night() {
    // V-190: the summary must not stay in the incident file only.
    let rig = rig();
    rig.record_boot(BOOT);
    rig.marker(
        BOOT,
        NOW - 700,
        "summary=Nightly run: backup: FAILED (exit status 3), 1s\n",
    );
    rig.run(false).unwrap();
    let sent = rig.bench.notify.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(
        sent[0]
            .2
            .contains("Nightly run: backup: FAILED (exit status 3)"),
        "{}",
        sent[0].2
    );
}

/// V-206: every way a run marker can reach boot recovery, in a healthy world
/// and in one where a service does not come up. The rule behind the rows:
/// no way ends with a marker that has no way back. After a healthy recovery
/// the marker is gone, so `updates`, `apps` and `reboot` of the same night
/// start; where recovery cannot verify the world the marker stays, the next
/// recovery is its way back, and somebody is told: an alert, or only an info
/// where the night already reported itself (V-185).
#[test]
fn every_marker_way_ends_in_a_cleared_marker_or_a_way_back_and_a_message() {
    // (status, the night reported itself)
    let statuses = [
        ("running", false),
        ("incomplete", false),
        ("failed", true),
        ("failed-recovered", true),
        ("interrupted", false),
    ];
    for broken in [false, true] {
        for (status, reported) in statuses {
            for nightly in [true, false] {
                let row = format!("broken={broken} status={status} nightly={nightly}");
                let rig = rig();
                healthy(&rig);
                if broken {
                    compose_ok(&rig, "web\n");
                }
                rig.record_boot(BOOT);
                rig.bench.write(
                    "var/lib/axiom/active-run",
                    &format!(
                        "format = 1\nrun_id = \"old\"\nboot_id = \"{BOOT}\"\npid = 1\nstarted_at = 1\nphase = \"backup\"\nstatus = \"{status}\"\n"
                    ),
                );
                let result = rig.run(nightly);
                let marker_left = rig.bench.paths.run_marker().exists();
                let sent = rig.bench.notify.sent();
                let levels: Vec<Level> = sent.iter().map(|(level, _, _)| *level).collect();

                // what the old marker said is in the log (V-207: no archive file)
                assert!(
                    rig.bench
                        .log
                        .text()
                        .contains("The unfinished run marker was cleared for recovery: run old"),
                    "{row}"
                );
                // whether the night counts as reported depends on the old marker alone
                assert_eq!(
                    rig.bench.paths.run_dir().join("night-reported").exists(),
                    reported,
                    "{row}"
                );
                if broken {
                    assert!(result.is_err(), "{row}");
                    assert!(marker_left, "{row}: the marker is the way back");
                    let expected = if reported {
                        Level::Info
                    } else {
                        Level::Alert(crate::notify::Why::ServiceDown)
                    };
                    assert_eq!(levels, [expected], "{row}: {sent:?}");
                    // and the next run is held back until recovery has run again
                    let state = RunState::new(rig.bench.paths.run_marker());
                    let proof = rig.locks.maintenance().unwrap().unwrap();
                    assert!(state.begin(&proof, "next", BOOT, 1, NOW).is_err(), "{row}");
                } else {
                    result.unwrap_or_else(|e| panic!("{row}: {}", e.message()));
                    assert!(!marker_left, "{row}: nothing may be left behind");
                    assert_eq!(levels, [Level::Info], "{row}: {sent:?}");
                    let state = RunState::new(rig.bench.paths.run_marker());
                    let proof = rig.locks.maintenance().unwrap().unwrap();
                    assert!(
                        state.begin(&proof, "next", BOOT, 1, NOW).is_ok(),
                        "{row}: updates, apps and reboot of the night start"
                    );
                }
            }
        }
    }
}

#[test]
fn a_night_that_broke_off_is_told_by_the_recovery_but_not_by_its_own_step() {
    // V-234
    let rig = rig();
    rig.record_boot(BOOT);
    assert!(crate::nightly::alerts::add(
        &rig.bench.paths,
        "AXIOM Borg backup failed",
        "status 2"
    ));
    rig.run(true).unwrap();
    assert!(rig.bench.notify.sent().is_empty());
    rig.run(false).unwrap();
    rig.run(false).unwrap();
    let sent = rig.bench.notify.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].1, "AXIOM nightly run broke off before its report");
    assert!(sent[0].2.contains("- AXIOM Borg backup failed: status 2"));
}

#[test]
fn without_aio_the_recovery_is_verified_and_does_not_wait_for_it() {
    // V-298: before, the recovery waited minutes for the mastercontainer,
    // kept the run marker and blocked the maintenance (V-275).
    let rig = rig();
    rig.bench.without_aio();
    rig.record_boot(OLD_BOOT);
    rig.bench.route("docker info", "Server: ...\n");
    mounts_ok(&rig);
    compose_ok(&rig, "web\ndb\n");
    rig.run(false).unwrap();
    assert_eq!(rig.sleeps.get(), 0);
    assert!(!rig.bench.paths.run_marker().exists());
    let sent = rig.bench.notify.sent();
    let (_, title, text) = sent.last().unwrap();
    assert_eq!(title, "AXIOM boot recovery completed");
    assert_eq!(
        text,
        "Docker, the data mounts and the managed services are verified after the boot."
    );
    let calls = rig.bench.runner.calls();
    assert!(
        !calls.iter().any(|c| c.display().contains("nextcloud-aio")),
        "{calls:?}"
    );
}

#[test]
fn a_recorded_service_the_file_does_not_define_is_named_and_the_others_are_restored() {
    // V-417, found by the fault tests: half an answer of `compose ps`
    // recorded `w` for `web`, and every recovery then failed.
    let rig = rig();
    rig.record_boot(OLD_BOOT);
    rig.bench
        .write("var/lib/axiom/backup-services", &format!("{FILE}\tw db\n"));
    healthy(&rig);
    rig.bench
        .route(&format!("docker compose -f {FILE} up -d db"), "");
    rig.run(false).unwrap();
    assert!(!rig.bench.paths.backup_services_file().exists());
    assert!(
        rig.sent()
            .iter()
            .any(|(_, subject)| subject.contains("unknown service")),
        "{:?}",
        rig.sent()
    );
}

/// 2026-12-28 (V-504): an install helper that ends with status 0 made the
/// fallback recovery fail and keep the run marker.
#[test]
fn a_one_shot_that_ended_well_does_not_fail_the_fallback_recovery() {
    for (restart, code, fine) in [
        ("\"no\"", 0, true),
        ("\"no\"", 1, false),
        ("\"always\"", 0, false),
    ] {
        let rig = rig();
        rig.record_boot(OLD_BOOT);
        idle_routes(&rig.bench.runner);
        mounts_ok(&rig);
        compose_ok(&rig, "web\n");
        rig.bench.route(
            &format!("docker compose -f {FILE} ps -a --format json db"),
            &format!("{{\"Service\":\"db\",\"State\":\"exited\",\"ExitCode\":{code}}}\n"),
        );
        rig.bench.route(
            &format!("docker compose -f {FILE} config --format json"),
            &format!("{{\"services\":{{\"db\":{{\"restart\":{restart}}}}}}}"),
        );
        assert_eq!(rig.run(false).is_ok(), fine, "{restart} {code}");
    }
}
