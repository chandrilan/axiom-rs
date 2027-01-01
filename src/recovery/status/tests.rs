use super::*;
use crate::aio::tests::idle_routes;
use crate::fsutil::OwnerCheck;
use crate::lock::Locks;
use crate::testing::Bench;
use crate::tick::Spawner;
use std::os::fd::OwnedFd;

const NOW: i64 = 1_796_868_000;
const BOOT: &str = "0b9c1d2e-3f4a-4b5c-8d6e-7f8091a2b3c4";

struct NoSpawn;
impl Spawner for NoSpawn {
    fn spawn(&self, _: &Path, _: &[(&str, &str)], _: &[&str], _: Option<OwnedFd>) -> bool {
        false
    }
}

fn report(bench: &Bench, docker: bool) -> String {
    let locks = Locks::open(bench.paths.lock_dir()).unwrap();
    let schedule = Schedule {
        paths: &bench.paths,
        logger: &bench.logger,
        locks: &locks,
        spawner: &NoSpawn,
        exe: None,
        zone: TimeZone::UTC,
        now: NOW,
        owner: OwnerCheck::Ignore,
        lock_wait: Duration::from_millis(10),
        style: crate::ui::Style::PLAIN,
    };
    let status = Status {
        paths: &bench.paths,
        runner: bench.runner.as_ref(),
        logger: &bench.logger,
        now: NOW,
        zone: TimeZone::UTC,
        has_docker: docker,
        aio: bench.aio(),
        roles: crate::roles::Roles::of(&[crate::roles::Role::Service]),
        mount: crate::pi::MOUNT,
        pull_overdue: Some(259_200),
    };
    let mut out = Vec::new();
    status.report(&schedule, &mut out);
    String::from_utf8(out).unwrap()
}

#[test]
fn a_bare_system_reports_what_is_missing() {
    let bench = Bench::new();
    let out = report(&bench, false);
    let head: Vec<&str> = out.lines().take(14).collect();
    assert_eq!(head[0], "AXIOM status");
    assert_eq!(head[1], "roles: service-node");
    assert!(
        head[2].starts_with("boot-id: unknown (cannot read "),
        "{}",
        head[2]
    );
    assert_eq!(
        &head[3..],
        [
            "last-recorded-boot: none",
            "running now: nothing",
            "offsite: no pull served yet",
            "pi-version: not reported yet",
            "last-nightly: none",
            "active-run: none",
            "last-successful-backup: none",
            "last-successful-aio-backup: none",
            "incidents: none",
            "aio-state: unknown (docker is not installed)",
            "managed-compose: list is missing (",
        ]
        .iter()
        .enumerate()
        .map(|(i, want)| if i == 10 { head[13] } else { *want })
        .collect::<Vec<_>>()
        .as_slice()
    );
    assert!(head[13].starts_with("managed-compose: list is missing ("));
}

#[test]
fn a_busy_system_shows_boot_runs_ages_incidents_and_services() {
    let bench = Bench::new();
    bench.write("proc/sys/kernel/random/boot_id", &format!("{BOOT}\n"));
    bench.write(
        "var/lib/axiom/boot-state",
        &format!("format=1\nboot_id={BOOT}\nupdated_at=1\n"),
    );
    bench.write("var/lib/axiom/planned-reboot", "format=1\n");
    bench.write(
        "var/lib/axiom/last-nightly",
        &format!(
            "format=1\nfinished_at={}\nstatus=ok\nduration_seconds=5\nsummary=x\n",
            NOW - 90
        ),
    );
    bench.write(
        "var/lib/axiom/last-successful-backup",
        &format!("format=1\ntimestamp={}\n", NOW - 3600),
    );
    bench.write(
        "var/lib/axiom/last-successful-aio-backup",
        &format!("timestamp={}\n", NOW - 7200),
    );
    for n in 1..=7 {
        bench.write(
            &format!("var/lib/axiom/incident-2026120{n}T030000-boot.txt"),
            "x",
        );
    }
    idle_routes(&bench.runner);
    bench.write(
        "etc/axiom/config.toml",
        "[[compose]]\nfile = \"/srv/a/compose.yml\"\n\n[[compose]]\nfile = \"/srv/b/compose.yml\"\n",
    );
    bench.route(
        "docker compose -f /srv/a/compose.yml ps --services --status running",
        "web\ndb\n",
    );
    bench.route(
        "docker compose -f /srv/b/compose.yml ps --services --status running",
        "",
    );
    let out = report(&bench, true);
    let expected = format!(
        "AXIOM status\nroles: service-node\nboot-id: {BOOT}\nlast-recorded-boot: {BOOT}\nplanned-reboot: marker exists\nrunning now: nothing\noffsite: no pull served yet\npi-version: not reported yet\nlast-nightly: ok, finished 90s ago\nactive-run: none\nlast-successful-backup: 3600s ago\nlast-successful-aio-backup: 7200s ago\nrecent incidents:\n  incident-20261203T030000-boot.txt\n  incident-20261204T030000-boot.txt\n  incident-20261205T030000-boot.txt\n  incident-20261206T030000-boot.txt\n  incident-20261207T030000-boot.txt\naio-state: idle ("
    );
    assert!(out.starts_with(&expected), "{out}");
    assert!(out.contains("\nservices running in /srv/a/compose.yml: web, db\nservices running in /srv/b/compose.yml: none\n"), "{out}");
}

#[test]
fn a_project_without_an_answer_says_why() {
    let bench = Bench::new();
    idle_routes(&bench.runner);
    bench.write(
        "etc/axiom/config.toml",
        "[[compose]]\nfile = \"/srv/a/compose.yml\"\n",
    );
    bench.runner.route(
        "docker compose -f /srv/a/compose.yml ps --services --status running",
        crate::exec::Output::exited(1, "", "getwd: no such file or directory\n"),
    );
    let out = report(&bench, true);
    let line =
        "\nservices running in /srv/a/compose.yml: unknown (getwd: no such file or directory)\n";
    assert!(out.contains(line), "{out}");
}

#[test]
fn an_active_run_is_shown_with_its_phase_and_status() {
    let bench = Bench::new();
    bench.write("var/lib/axiom/active-run", "format = 1\nrun_id = \"r1\"\nboot_id = \"b\"\npid = 4\nstarted_at = 5\nphase = \"backup\"\nstatus = \"running\"\n");
    let out = report(&bench, false);
    assert!(
        out.contains(
            "active-run: present\n  run_id=r1\n  started_at=5\n  phase=backup\n  status=running\n"
        ),
        "{out}"
    );
    assert!(!out.contains("last-interrupted-run"));
}

#[test]
fn the_borg_check_lines_follow_the_bash_report() {
    let bench = Bench::new();
    bench.write(
        "var/lib/axiom/borg-check-aio-borg",
        &format!(
            "format=1\nstatus=ok\nmode=quick\nfinished_at={}\n",
            NOW - 108 * 3600 - 5
        ),
    );
    let out = report(&bench, false);
    assert!(
        out.contains("borg-check aio-borg: ok (quick), 108 h ago\n"),
        "{out}"
    );
    let bare = report(&Bench::new(), false);
    assert!(
        bare.contains("borg-check aio-borg: no result yet\n"),
        "{bare}"
    );
}

/// A report shaped like the one the Bash version printed on the server
/// (2026-12-10): the lines that do not depend on Docker, in order.
#[test]
fn the_report_has_the_shape_of_the_bash_report_on_the_server() {
    let bench = Bench::new();
    bench.write("proc/sys/kernel/random/boot_id", &format!("{BOOT}\n"));
    bench.write(
        "var/lib/axiom/boot-state",
        &format!("format=1\nboot_id={BOOT}\nupdated_at=1\n"),
    );
    bench.write(
        "var/lib/axiom/last-nightly",
        &format!(
            "format=1\nfinished_at={}\nstatus=ok\nduration_seconds=5\nsummary=x\n",
            NOW - 62054
        ),
    );
    bench.write(
        "var/lib/axiom/last-successful-backup",
        &format!("timestamp={}\n", NOW - 62782),
    );
    bench.write(
        "var/lib/axiom/last-successful-aio-backup",
        &format!("timestamp={}\n", NOW - 62173),
    );
    bench.write(
        "var/lib/axiom/borg-check-aio-borg",
        &format!("status=ok\nmode=quick\nfinished_at={}\n", NOW - 108 * 3600),
    );
    bench.write(
        "var/lib/axiom/borg-check-manual-borg",
        &format!("status=ok\nmode=quick\nfinished_at={}\n", NOW - 108 * 3600),
    );
    bench.write(
        "run/axiom/tick-status",
        &format!("format=1\nlast_tick={}\nstate=ok\n", NOW - 27),
    );
    let out = report(&bench, false);
    assert!(out.ends_with("tick: ok, last tick 27s ago\n"), "{out}");
    let wanted = format!(
        "AXIOM status\nroles: service-node\nboot-id: {BOOT}\nlast-recorded-boot: {BOOT}\nrunning now: nothing\noffsite: no pull served yet\npi-version: not reported yet\nlast-nightly: ok, finished 62054s ago\nactive-run: none\nlast-successful-backup: 62782s ago\nlast-successful-aio-backup: 62173s ago\nincidents: none\n"
    );
    assert!(out.starts_with(&wanted), "{out}");
    let lines: Vec<&str> = out.lines().collect();
    let at = |needle: &str| {
        lines
            .iter()
            .position(|l| l.starts_with(needle))
            .unwrap_or_else(|| panic!("{needle}: {out}"))
    };
    assert!(at("borg-check aio-borg: ok (quick), 108 h ago") < at("tick:"));
}

#[test]
fn what_runs_now_comes_from_the_locks() {
    use crate::lock::Mode;
    let bench = Bench::new();
    assert!(report(&bench, false).contains("running now: nothing\n"));
    let locks = Locks::open(bench.paths.lock_dir()).unwrap();
    let _nightly = locks
        .acquire("nightly", Mode::Exclusive, Duration::ZERO)
        .unwrap();
    let _job = locks
        .acquire("job-demo", Mode::Exclusive, Duration::ZERO)
        .unwrap();
    let out = report(&bench, false);
    assert!(
        out.contains("running now: nightly run (running for ")
            && out.contains("); job demo (running for "),
        "{out}"
    );
}

#[test]
fn the_server_names_the_last_pull_and_marks_a_late_one() {
    let bench = Bench::new();
    assert!(report(&bench, false).contains("offsite: no pull served yet\n"));
    bench.write(
        "var/lib/axiom/last-offsite-pull",
        &format!("served_at={}\n", NOW - 7200),
    );
    assert!(report(&bench, false).contains("offsite: last pull served 2 h ago\n"));
    bench.write(
        "var/lib/axiom/last-offsite-pull",
        &format!("served_at={}\n", NOW - 400_000),
    );
    assert!(report(&bench, false).contains("(OVERDUE)"));
}

#[test]
fn the_pi_shows_its_jobs_disk_and_snapshots() {
    let bench = Bench::new();
    let show = |bench: &Bench| {
        let mut out = Vec::new();
        extras::pi(&bench.paths, crate::pi::MOUNT, NOW, &mut out);
        String::from_utf8(out).unwrap()
    };
    let empty = show(&bench);
    assert!(empty.contains("last pull: no result yet") && empty.contains("snapshots: none found"));
    extras::record_pi_run(&bench.paths, "pull", 0, NOW - 3600 * 5);
    extras::record_pi_run(&bench.paths, "scrub", 1, NOW - 60 * 30);
    bench.write(
        "var/lib/offsite-disk-check/last-dump",
        &format!("dumped_at={}\ndisk=mounted\n", NOW - 600),
    );
    let mount = crate::pi::MOUNT.trim_start_matches('/');
    for name in ["2026-12-16_0300", "2026-12-17_0300"] {
        std::fs::create_dir_all(bench.paths.root().join(mount).join("@snapshots").join(name))
            .unwrap();
    }
    let out = show(&bench);
    assert!(out.contains("last pull: ok, 5 h ago"), "{out}");
    assert!(out.contains("last scrub: failed, 30 min ago"), "{out}");
    assert!(
        out.contains("backup disk: mounted (checked 10 min ago)"),
        "{out}"
    );
    assert!(
        out.contains("snapshots: 2, newest 2026-12-17_0300"),
        "{out}"
    );
}

#[test]
fn a_due_restart_of_the_pi_shows_in_the_status_only_while_it_is_due() {
    // V-263
    let bench = Bench::new();
    let show = || {
        let mut out = Vec::new();
        extras::pi(&bench.paths, crate::pi::MOUNT, NOW, &mut out);
        String::from_utf8(out).unwrap()
    };
    assert!(!show().contains("restart:"));
    bench.write("run/reboot-required", "");
    assert!(show().contains("restart: due, can wait until someone is on site"));
    // V-778: without a new kernel the disks can stay on, if systemd can do it.
    bench.write("run/reboot-required.pkgs", "libc6\ndbus\n");
    assert!(show().contains("restart: due, can wait until someone is on site"));
    bench.write("usr/lib/systemd/system/soft-reboot.target", "");
    assert!(show().contains("systemctl soft-reboot"));
    bench.write("run/reboot-required.pkgs", "libc6\nlinux-base\n");
    let out = show();
    assert!(
        out.contains("restart: due, a full one for a new kernel") && !out.contains("soft-reboot"),
        "{out}"
    );
}

#[test]
fn the_server_shows_how_the_last_offsite_session_ended() {
    let bench = Bench::new();
    assert!(!report(&bench, false).contains("offsite-session:"));
    bench.write(
        "var/lib/axiom/last-offsite-session",
        "format=1\nfinished_at=1000\nstatus=failed\nseconds=5220\nnote=rrsync ended with status 12.\n",
    );
    let out = report(&bench, false);
    assert!(
        out.contains("offsite-session: failed,")
            && out.contains("took 1 h 27 min")
            && out.contains("(rrsync ended with status 12.)"),
        "{out}"
    );
}

#[test]
fn an_exclusive_lock_tells_since_when_it_is_held_and_forgets_it_afterwards() {
    use crate::lock::Mode;
    let bench = Bench::new();
    let locks = Locks::open(bench.paths.lock_dir()).unwrap();
    let held = locks
        .acquire("nightly", Mode::Exclusive, Duration::ZERO)
        .unwrap()
        .unwrap();
    assert!(locks.started("nightly").is_some());
    drop(held);
    assert_eq!(locks.started("nightly"), None);
}

#[test]
fn open_health_findings_stand_in_the_status() {
    let bench = Bench::new();
    assert!(!report(&bench, false).contains("health:"));
    bench.write(
        "var/lib/axiom/health-state.tsv",
        "smart:sda\twarning\t1000\t1000\t1\tReallocated sectors grew\n",
    );
    let out = report(&bench, false);
    assert!(out.contains("health: 1 open finding(s)"), "{out}");
}

#[test]
fn without_aio_the_status_says_so_and_names_no_aio_backup() {
    // V-298
    let bench = Bench::new();
    bench.without_aio();
    let text = report(&bench, true);
    assert!(
        text.contains("aio-state: off (Nextcloud AIO is switched off (AIO_ENABLED = false).)\n"),
        "{text}"
    );
    assert!(!text.contains("last-successful-aio-backup"), "{text}");
    assert!(text.contains("last-successful-backup: none"), "{text}");
}
