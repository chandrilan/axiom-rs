//! The monitor run: quiet times, locks, limits.

use super::*;

#[test]
fn healthy_run_records_state_and_stays_silent() {
    let b = server();
    b.write("proc/uptime", "116249.21 400202.95\n");
    let outcome = run_once(&b, NOW, monitor::AioState::Other);
    assert!(matches!(outcome, monitor::Outcome::Checked(e) if e == monitor::Evaluation::default()));
    assert!(b.notify.sent().is_empty());
    assert_eq!(
        b.read("var/lib/axiom/monitor-last-run"),
        format!("last_run={NOW}\n")
    );
    assert_eq!(b.read("var/lib/axiom/monitor-state.tsv"), "");
    assert_eq!(
        b.read("run/axiom/monitor-heartbeat"),
        format!("started={NOW}\n")
    );
}

#[test]
fn run_alerts_after_two_failing_runs_then_recovers() {
    let b = server();
    b.write("proc/uptime", "116249.21 400202.95\n");
    b.route_exit("systemctl is-active --quiet cron", 3, "");
    let tick = |now: i64| {
        b.write(
            "run/axiom/tick-status",
            &format!("format=1\nlast_tick={now}\nstate=ok\n"),
        )
    };
    tick(NOW);
    run_once(&b, NOW, monitor::AioState::Other);
    assert!(
        b.notify.sent().is_empty(),
        "first failure: below the threshold"
    );
    assert!(
        b.read("var/lib/axiom/monitor-state.tsv")
            .starts_with("service:cron\t1\t")
    );
    tick(NOW + 300);
    run_once(&b, NOW + 300, monitor::AioState::Other);
    let sent = b.notify.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1, "Monitoring: service cron");
    assert!(
        b.read("var/lib/axiom/monitor-state.tsv")
            .starts_with(&format!("service:cron\t2\t{NOW}\t{}", NOW + 300))
    );
    b.route("systemctl is-active --quiet cron", "");
    tick(NOW + 600);
    run_once(&b, NOW + 600, monitor::AioState::Other);
    // V-209: a short problem leaves no message of its own; the next nightly
    // report names it.
    let sent = b.notify.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(
        b.read("var/lib/axiom/monitor-state.tsv")
            .ends_with(&format!("\t{}\n", NOW + 600)),
        "remembered as recovered (V-226)"
    );
    let digest = monitor::digest::take(&b.paths);
    assert!(digest.starts_with("service cron ("), "{digest}");
}

#[test]
fn a_problem_of_more_than_a_day_gets_its_own_recovery_message() {
    let b = server();
    b.write("proc/uptime", "116249.21 400202.95\n");
    b.route_exit("systemctl is-active --quiet cron", 3, "");
    let tick = |now: i64| {
        b.write(
            "run/axiom/tick-status",
            &format!("format=1\nlast_tick={now}\nstate=ok\n"),
        )
    };
    tick(NOW);
    run_once(&b, NOW, monitor::AioState::Other);
    tick(NOW + 300);
    run_once(&b, NOW + 300, monitor::AioState::Other);
    b.route("systemctl is-active --quiet cron", "");
    let later = NOW + 90_000;
    tick(later);
    run_once(&b, later, monitor::AioState::Other);
    let sent = b.notify.sent();
    assert!(
        sent.iter()
            .any(|m| m.1 == "Monitoring: recovered - service cron"),
        "{sent:?}"
    );
    assert_eq!(monitor::digest::take(&b.paths), "");
}

#[test]
fn quiet_reasons_in_order() {
    let b = server();
    b.write("proc/uptime", "116249.21 400202.95\n");
    let quiet = |aio| match run_once(&b, NOW, aio) {
        monitor::Outcome::Quiet(reason) | monitor::Outcome::Focused(reason, _) => Some(reason),
        _ => None,
    };
    // hold
    monitor::hold(&b.paths, &berlin(), NOW, Some("10")).unwrap();
    assert_eq!(
        quiet(monitor::AioState::Other).unwrap(),
        "on hold until 2026-12-10 11:48:20"
    );
    monitor::release(&b.paths).unwrap();
    // boot grace
    b.write("proc/uptime", "100.00 100.00\n");
    assert_eq!(
        quiet(monitor::AioState::Other).unwrap(),
        "grace period after boot"
    );
    b.write("proc/uptime", "116249.21 400202.95\n");
    // AIO busy: quiet, bounded to 8 h, unknown changes nothing, other resets
    assert_eq!(
        quiet(monitor::AioState::Busy).unwrap(),
        "Nextcloud AIO reports busy"
    );
    assert_eq!(
        b.read("var/lib/axiom/monitor-aio-quiet-since"),
        format!("since={NOW}\n")
    );
    b.write(
        "var/lib/axiom/monitor-aio-quiet-since",
        &format!("since={}\n", NOW - 30_000),
    );
    b.write("var/lib/axiom/monitor-maintenance-seen", "");
    let old =
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(u64::try_from(NOW).unwrap() - 7_200);
    std::fs::File::options()
        .write(true)
        .open(b.dir.path().join("var/lib/axiom/monitor-maintenance-seen"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    assert!(
        quiet(monitor::AioState::Busy).is_none(),
        "busy for more than 8 h: checks run again"
    );
    assert!(quiet(monitor::AioState::Other).is_none());
    assert_eq!(b.read("var/lib/axiom/monitor-aio-quiet-since"), "");
}

#[test]
fn aio_is_inspected_only_when_nothing_earlier_keeps_the_monitor_quiet() {
    let b = server();
    let asked = std::cell::Cell::new(0);
    let run = |now| {
        let ctx = context(&b, now, false);
        let locks = crate::lock::Locks::open(b.paths.lock_dir()).unwrap();
        monitor::run(&ctx, &locks, &b.notify, &b.logger, &|| {
            asked.set(asked.get() + 1);
            monitor::AioState::Other
        })
        .unwrap()
    };
    b.write("proc/uptime", "100.00 100.00\n");
    assert!(matches!(run(NOW), monitor::Outcome::Quiet(_)));
    monitor::hold(&b.paths, &berlin(), NOW, Some("10")).unwrap();
    b.write("proc/uptime", "116249.21 400202.95\n");
    assert!(matches!(run(NOW), monitor::Outcome::Quiet(_)));
    assert_eq!(asked.get(), 0, "boot grace and hold come first");
    monitor::release(&b.paths).unwrap();
    assert!(matches!(run(NOW), monitor::Outcome::Checked(_)));
    assert_eq!(asked.get(), 1);
}

#[test]
fn active_run_and_maintenance_grace_keep_the_monitor_quiet() {
    let b = server();
    b.write("proc/uptime", "116249.21 400202.95\n");
    b.write("proc/4242/stat", "x");
    b.write(
        "var/lib/axiom/active-run",
        &format!("format = 1\nrun_id = \"r\"\nboot_id = \"unknown\"\npid = 4242\nstarted_at = {}\nphase = \"backup\"\nstatus = \"running\"\n", NOW - 600),
    );
    let outcome = run_once(&b, NOW, monitor::AioState::Other);
    assert!(
        matches!(&outcome, monitor::Outcome::Focused(reason, _)
            if reason == "a maintenance run is active (status=running, phase=backup)"),
        "{outcome:?}"
    );
    assert_eq!(
        b.read("var/lib/axiom/monitor-last-run"),
        format!("last_run={NOW}\n")
    );
    // The run ended; the services-related checks stay quiet for the grace
    // period, then everything is checked.
    std::fs::remove_file(b.dir.path().join("var/lib/axiom/active-run")).unwrap();
    let outcome = run_once(&b, NOW, monitor::AioState::Other);
    assert!(
        matches!(&outcome, monitor::Outcome::Focused(reason, _)
            if reason == "grace period after maintenance"),
        "{outcome:?}"
    );
}

#[test]
fn a_failure_that_maintenance_does_not_explain_is_still_checked() {
    // V-189: an active run or AIO busy (up to 8 h) silenced every check; a
    // full disk in that time was reported by nobody. The stopped
    // containers stay quiet, the disk does not.
    let b = server();
    b.write("proc/uptime", "116249.21 400202.95\n");
    let raid = b.dir.path().join("mnt/data-raid").display().to_string();
    b.route(
        &format!("df -P {raid}"),
        "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sdb 100 99 1 99% /x\n",
    );
    b.write(
        "var/lib/axiom/active-run",
        &format!("format = 1\nrun_id = \"r\"\nboot_id = \"unknown\"\npid = 4242\nstarted_at = {}\nphase = \"backup\"\nstatus = \"running\"\n", NOW - 600),
    );
    b.write("proc/4242/stat", "x");
    let outcome = run_once(&b, NOW, monitor::AioState::Other);
    assert!(
        matches!(outcome, monitor::Outcome::Focused(..)),
        "{outcome:?}"
    );
    let state = b.read("var/lib/axiom/monitor-state.tsv");
    assert!(state.contains("disk:"), "{state}");
    assert!(!state.contains("container:"), "{state}");
    assert!(!state.contains("docker:"), "{state}");
}

#[test]
fn second_monitor_run_is_skipped_while_the_lock_is_held() {
    let b = server();
    let locks = crate::lock::Locks::open(b.paths.lock_dir()).unwrap();
    let _held = locks
        .acquire(
            "monitor",
            crate::lock::Mode::Exclusive,
            std::time::Duration::ZERO,
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        run_once(&b, NOW, monitor::AioState::Other),
        monitor::Outcome::Skipped
    );
}

#[test]
fn a_blocked_check_is_reported_as_hang_after_the_deadline() {
    let b = server();
    let mut ctx = Arc::try_unwrap(context(&b, NOW, false)).ok().unwrap();
    ctx.runner = Arc::new(Hanging(b.runner.clone()));
    ctx.deadline = std::time::Duration::from_millis(500);
    let started = std::time::Instant::now();
    let results = checks::collect(&Arc::new(ctx));
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(
        detail(&results, "hang:docker"),
        "the check did not finish within 0s (blocked file system or Docker?)"
    );
    assert_eq!(find(&results, "hang:docker").threshold, Some(1));
    assert!(
        results.iter().any(|r| r.ok),
        "the other checks still report"
    );
}

#[test]
fn toml_monitor_tables_are_read_and_checked() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "[monitor]\ncontainers = [\"db\"]\nservices = [\"crowdsec\"]\nignore_container = \"^tmp-\"\n\n[[monitor.http]]\nname = \"Web\"\nurl = \"https://a.example/x\"\ncodes = [200, 301]\npattern = \"ok.*\"\n",
    )
    .unwrap();
    let list = MonitorList::from_config(&path);
    assert_eq!(list.problem, None);
    assert_eq!(list.http[0].codes, ["200", "301"]);
    assert_eq!(list.containers, ["db"]);
    assert_eq!(list.services, ["crowdsec"]);
    assert!(list.ignore_containers.unwrap().is_match("tmp-1"));
    for (text, problem) in [
        (
            "[monitor]\ncontainers = [\"-x\"]",
            "monitor.containers[1]: invalid container entry",
        ),
        (
            "[monitor]\nservices = [\"a b\"]",
            "monitor.services[1]: invalid service entry",
        ),
        (
            "[monitor]\nignore_container = \"(\"",
            "monitor.ignore_container: invalid regular expression",
        ),
        (
            "[monitor]\n[[monitor.http]]\nname = \"n\"\nurl = \"https://a\"\ncodes = [20]",
            "monitor.http[1]: invalid http entry",
        ),
        (
            "[monitor]\n[[monitor.http]]\nname = \"n\"\nurl = \"https://a\"\npattern = \"(\"",
            "monitor.http[1]: invalid regular expression",
        ),
        ("[monitor]\nother = 1", "monitor.other: unknown key"),
        (
            "[monitor]\ncontainers = \"db\"",
            "monitor.containers must be an array of strings",
        ),
        ("= broken", "not valid TOML: "),
    ] {
        std::fs::write(&path, text).unwrap();
        let found = MonitorList::from_config(&path).problem.unwrap_or_default();
        assert!(found.starts_with(problem), "{text}: {found}");
    }
    std::fs::write(&path, "").unwrap();
    assert_eq!(MonitorList::from_config(&path).problem, None);
    assert!(
        MonitorList::from_config(&dir.path().join("none.toml"))
            .problem
            .is_some()
    );
}

#[test]
fn inode_usage_over_the_limit_fails_and_a_file_system_without_inodes_is_fine() {
    let b = server();
    let raid = format!("{}/mnt/data-raid", b.dir.path().display());
    let backup = format!("{}/mnt/data-backup", b.dir.path().display());
    b.runner.route(
        &format!("df -Pi {raid}"),
        crate::exec::Output::exited(
            0,
            "Filesystem Inodes IUsed IFree IUse% Mounted on\n/dev/md0 100 90 10 90% /x\n",
            "",
        ),
    );
    b.runner.route(
        &format!("df -Pi {backup}"),
        crate::exec::Output::exited(
            0,
            "Filesystem Inodes IUsed IFree IUse% Mounted on\n/dev/sdb1 0 0 0 - /y\n",
            "",
        ),
    );
    let results = run_checks(&b, false);
    assert_eq!(
        detail(&results, "inodes:/mnt/data-raid"),
        "90% of the inodes are used"
    );
    assert!(find(&results, "inodes:/mnt/data-backup").ok);
}

#[test]
fn the_inode_format_helpers_read_the_fifth_field_of_the_second_line() {
    use crate::monitor::checks::system::{df_has_no_inodes, df_percent};
    let btrfs = "Filesystem Inodes IUsed IFree IUse% Mounted on\n/dev/sdb1 0 0 0 - /y\n";
    let ext4 = "Filesystem Inodes IUsed IFree IUse% Mounted on\n/dev/md0 100 12 88 12% /x\n";
    assert!(df_has_no_inodes(btrfs));
    assert!(!df_has_no_inodes(ext4));
    assert!(!df_has_no_inodes(""));
    assert_eq!(df_percent(ext4), Some(12));
    assert_eq!(df_percent(btrfs), None);
}

#[test]
fn never_ran_passes_only_in_the_first_days_after_the_installation() {
    let mut results = vec![
        CheckResult::not_yet(
            "backup:manual-borg",
            "no confirmed local backup is recorded",
        ),
        CheckResult::fail_now("disk:/", "95% used"),
        CheckResult::ok("docker:daemon"),
    ];
    assert_eq!(checks::apply_fresh_grace(&mut results, NOW, NOW + 3600), 1);
    assert!(results[0].ok && results[0].detail.is_empty());
    assert!(!results[1].ok, "a real problem is never graced");

    let mut later = vec![CheckResult::not_yet("borgcheck:x", "never recorded")];
    assert_eq!(
        checks::apply_fresh_grace(&mut later, NOW, NOW + checks::FRESH_GRACE),
        0,
        "after the grace period it is a problem"
    );
    assert!(!later[0].ok);
}

#[test]
fn the_consequences_of_a_docker_failure_stand_below_their_cause() {
    let settings = Settings::default();
    let bench = Bench::new();
    let zone = berlin();
    let mut store = Store::default();
    let down = [
        CheckResult::fail_now("docker:daemon", "the Docker daemon does not answer"),
        CheckResult::fail_now("stack:caddy", "no service running"),
        CheckResult::fail_now("http:cloud", "no answer"),
        CheckResult::fail_now("disk:/", "95% used"),
    ];
    let eval = store.evaluate(&down, &settings, NOW, &redact);
    Reporter {
        paths: &bench.paths,
        notify: &bench.notify,
        logger: &bench.logger,
        hostname: "srv",
        zone: &zone,
        now: NOW,
    }
    .report(&mut store, &eval);
    let sent = bench.notify.sent();
    assert_eq!(sent.len(), 1, "one message");
    assert!(
        sent[0].1.contains("docker daemon") && sent[0].1.contains("disk /"),
        "{}",
        sent[0].1
    );
    assert!(!sent[0].1.contains("stack"), "{}", sent[0].1);
    assert!(
        sent[0]
            .2
            .contains("Also because of it: stack caddy, http cloud"),
        "{}",
        sent[0].2
    );
    assert!(
        !sent[0].2.contains("  - stack caddy"),
        "no entry of its own: {}",
        sent[0].2
    );
}

#[test]
fn without_a_failing_root_cause_nothing_is_bundled() {
    let settings = Settings::default();
    let bench = Bench::new();
    let zone = berlin();
    let mut store = Store::default();
    let down = [CheckResult::fail_now("stack:caddy", "no service running")];
    let eval = store.evaluate(&down, &settings, NOW, &redact);
    Reporter {
        paths: &bench.paths,
        notify: &bench.notify,
        logger: &bench.logger,
        hostname: "srv",
        zone: &zone,
        now: NOW,
    }
    .report(&mut store, &eval);
    assert!(bench.notify.sent()[0].2.contains("• Stack caddy\n"));
}

#[test]
fn a_storage_node_is_checked_for_what_a_pi_keeps_and_not_for_services() {
    let b = server();
    let mut ctx = std::sync::Arc::try_unwrap(context(&b, NOW, false))
        .ok()
        .unwrap();
    ctx.options.roles = crate::roles::Roles::of(&[crate::roles::Role::Storage]);
    b.write(
        "var/lib/axiom/last-pi-pull",
        &format!("status=failed\nfinished_at={}\n", NOW - 7200),
    );
    b.write("run/reboot-required", "");
    let results = checks::collect(&std::sync::Arc::new(ctx));
    let keys: Vec<&str> = results.iter().map(|r| r.key.as_str()).collect();
    for key in ["docker:daemon", "offsite:pull", "backup:manual"] {
        assert!(!keys.contains(&key), "{key}: {keys:?}");
    }
    assert!(detail(&results, "pi:pull").starts_with("the last pull failed 2 h ago"));
    // V-263: a due restart needs a person on site; it is no finding.
    assert!(!keys.contains(&"pi:reboot-required"), "{keys:?}");
    // V-311: no Docker there.
    assert!(!keys.contains(&"service:docker"), "{keys:?}");
    assert!(keys.contains(&"service:cron") && keys.contains(&"service:ssh"));
}

#[test]
fn load_needs_its_minutes_and_a_marked_phase_doubles_the_limit() {
    let b = server();
    let strained = "MemAvailable: 4000000 kB\nSwapTotal: 8000000 kB\nSwapFree: 500000 kB\n";
    b.write("proc/meminfo", strained);
    b.write("proc/loadavg", "9.00 9.00 9.50 1/100 1\n");
    let results = run_checks(&b, false);
    // 30 minutes at one run per 10 minutes: three runs, not the default two.
    assert_eq!(find(&results, "res:load").threshold, Some(3));
    let zone = TimeZone::get("Europe/Berlin").unwrap();
    crate::monitor::expect::set(&b.paths, &zone, NOW, "3w", "photo import").unwrap();
    // 9.5 is above 8 but within twice the limit: expected, no alarm.
    assert!(find(&run_checks(&b, false), "res:load").ok);
    assert!(crate::monitor::status(&b.paths, &zone, NOW).contains("expected-load: until"));
    assert!(crate::monitor::status(&b.paths, &zone, NOW).contains("(photo import)"));
    // Far above even that: an alarm in spite of the phase.
    b.write("proc/loadavg", "17.00 17.00 17.50 1/100 1\n");
    assert!(
        detail(&run_checks(&b, false), "res:load").contains("above even the expected load phase")
    );
    // The phase ends by itself and by hand.
    b.write("proc/loadavg", "9.00 9.00 9.50 1/100 1\n");
    assert!(crate::monitor::expect::active(&b.paths, NOW + 22 * 86_400).is_none());
    crate::monitor::expect::clear(&b.paths).unwrap();
    // V-157 (5): the machine suffering is an alarm, working hard is not.
    assert_eq!(
        detail(&run_checks(&b, false), "res:load"),
        "15 minute load 9.50 on 4 cores, swap 93 percent used"
    );
    b.write("proc/meminfo", "MemAvailable: 4000000 kB\n");
    assert!(find(&run_checks(&b, false), "res:load").ok, "load alone");
    assert!(crate::monitor::expect::set(&b.paths, &zone, NOW, "100d", "").is_err());
}

#[test]
fn a_run_that_is_still_active_after_the_warning_time_is_reported() {
    let b = server();
    let marker = |started: i64| {
        format!(
            "format = 1\nrun_id = \"r\"\nboot_id = \"unknown\"\npid = 4242\nstarted_at = {started}\nphase = \"backup\"\nstatus = \"running\"\n"
        )
    };
    b.write("proc/4242/stat", "x");
    // NOW is 11:58: a run from 03:00 is still active after 08:00.
    b.write("var/lib/axiom/active-run", &marker(NOW - 32_000));
    let text = detail(&run_checks(&b, false), "run:duration");
    assert!(text.contains("still active after 08:00"), "{text}");
    // A run started after 08:00 is not late.
    b.write("var/lib/axiom/active-run", &marker(NOW - 3_000));
    assert!(find(&run_checks(&b, false), "run:duration").ok);
}
