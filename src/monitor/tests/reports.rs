//! Jobs, messages and what the monitor reports about them.

use super::*;

#[test]
fn kept_messages_are_sent_again_and_reported_while_they_wait() {
    let b = server();
    let dir = b.paths.undelivered_dir();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("run1-1.txt"),
        "ALERT: Backup failed\n\nthe disk is full\n",
    )
    .unwrap();
    let results = run_checks(&b, false);
    assert!(
        detail(&results, "notify:undelivered").starts_with("1 message(s) could not be delivered")
    );
    assert_eq!(
        crate::monitor::undelivered::resend(&b.paths, &b.notify, &b.logger),
        0
    );
    let sent = b.notify.sent();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].1.starts_with("(late) Backup failed"), "{sent:?}");
    assert!(sent[0].2.contains("the disk is full"));
    assert!(!dir.join("run1-1.txt").exists());
    assert!(find(&run_checks(&b, false), "notify:undelivered").ok);
}

#[test]
fn a_configured_archive_that_was_left_out_or_is_old_fails_the_archive_check() {
    use std::fmt::Write as _;
    // V-140: the expectation comes from the configuration, not from what the
    // repository happens to contain.
    let b = server();
    let path = "etc/axiom/config.toml";
    let config = std::fs::read_to_string(b.dir.path().join(path)).unwrap();
    let mut config = config.replacen("targets = [\n]", "targets = [\"/srv\"]", 1);
    for (n, line) in config
        .clone()
        .lines()
        .filter(|l| l.starts_with("file = "))
        .enumerate()
    {
        let _ = write!(
            config,
            "\n[[service]]\nname = \"s{n}\"\ncompose = {}\npaths = [\"/srv/s{n}\"]\n",
            line.trim_start_matches("file = ")
        );
    }
    b.write(path, &config);
    let results = run_checks(&b, false);
    assert_eq!(
        find(&results, "backup:archives").detail,
        "no archive manifest is recorded yet"
    );
    let now = 1_796_890_000;
    b.write(
        "var/lib/axiom/last-backup-archives",
        &format!("format=1\ns0\t{now}\nrest\t{now}\n"),
    );
    // V-370: seen for the first time, so it only waits for its first night.
    let look = |at: i64| {
        monitor::awaited::note(&b.paths, &b.logger, at);
        checks::collect(&context(&b, at, false))
    };
    assert!(find(&look(NOW), "backup:archives").ok);
    let waiting = monitor::awaited::status_line(&b.paths);
    assert!(
        waiting.starts_with("waiting-for-the-first-backup: s1, "),
        "{waiting}"
    );
    // A run that began before that says nothing; one after it left it out.
    let backup = |stamp: &str| {
        b.write(
            "var/lib/axiom/last-successful-backup",
            &format!("format=1\ntimestamp={NOW}\nhostname=h\nrun_id={stamp}-1\n"),
        );
    };
    let local = |at: i64| {
        let at = jiff::Timestamp::from_second(at).unwrap();
        at.to_zoned_datetime(berlin())
            .strftime("%Y%m%dT%H%M%S")
            .to_string()
    };
    backup(&local(NOW - 60));
    assert!(find(&look(NOW + 600), "backup:archives").ok);
    assert!(
        !find(&look(NOW + 37 * 3600), "backup:archives").ok,
        "no backup at all for too long"
    );
    backup(&local(NOW + 60));
    let results = look(NOW + 600);
    let text = detail(&results, "backup:archives");
    assert!(
        text.starts_with("configured archives not saved recently: s1 (never)"),
        "{text}"
    );
    assert!(!text.contains("s0"), "{text}");
}

#[test]
fn an_open_port_that_nobody_wants_is_an_alert() {
    // V-357
    let b = server();
    assert!(run_checks(&b, false).iter().all(|r| r.key != "ports:open"));
    let path = "etc/axiom/config.toml";
    let config = std::fs::read_to_string(b.dir.path().join(path)).unwrap();
    b.write(
        path,
        &format!("{config}\n[web]\nenabled = true\nports = [22, 443]\n"),
    );
    let look = |at: i64| {
        monitor::awaited::note(&b.paths, &b.logger, at);
        checks::collect(&context(&b, at, false))
    };
    assert!(find(&look(NOW), "ports:open").ok, "the Pi looks once a day");
    assert!(detail(&look(NOW + 4 * 86_400), "ports:open").contains("never looked"));
    let seen = |ports: &str| {
        b.write(
            "var/lib/axiom/last-pi-ports",
            &format!("at={NOW} checked=30 {ports}\n"),
        );
    };
    seen("v4=22,443 v6=443");
    assert!(find(&look(NOW + 60), "ports:open").ok);
    assert!(detail(&look(NOW + 4 * 86_400), "ports:open").contains("4 days ago"));
    seen("v4=22,443 v6=443,8080");
    assert_eq!(
        detail(&look(NOW + 60), "ports:open"),
        "open from outside, but not in web.ports: TCP 8080 (IPv6)"
    );
}

#[test]
fn a_pause_of_the_nightly_run_does_not_open_the_archive_check_when_it_ends() {
    use std::fmt::Write as _;
    // V-163: the archive ages are old because the run was postponed; ten
    // minutes after the end of the pause they must not alarm at once.
    let b = server();
    let path = "etc/axiom/config.toml";
    let config = std::fs::read_to_string(b.dir.path().join(path)).unwrap();
    let mut config = config.replacen("targets = [\n]", "targets = [\"/srv\"]", 1);
    for (n, line) in config
        .clone()
        .lines()
        .filter(|l| l.starts_with("file = "))
        .enumerate()
    {
        let _ = write!(
            config,
            "\n[[service]]\nname = \"s{n}\"\ncompose = {}\npaths = [\"/srv/s{n}\"]\n",
            line.trim_start_matches("file = ")
        );
    }
    b.write(path, &config);
    let old = 1_796_700_000;
    let mut manifest = String::from("format=1\nrest\t1796700000\n");
    for n in 0..config.matches("[[service]]").count() {
        let _ = writeln!(manifest, "s{n}\t{old}");
    }
    b.write("var/lib/axiom/last-backup-archives", &manifest);
    let state = |until: i64| {
        b.write(
            "var/lib/axiom/schedule-state",
            &format!(
                "format=1\nnightly|2026-12-09T03:00|1796700000|paused|{until}|1796600000|import\n"
            ),
        );
    };
    state(999_999_999_999);
    assert!(find(&run_checks(&b, false), "backup:archives").ok, "paused");
    state(NOW - 600);
    assert!(
        find(&run_checks(&b, false), "backup:archives").ok,
        "ten minutes after the end of the pause"
    );
    state(NOW - 100 * 3600);
    assert!(
        detail(&run_checks(&b, false), "backup:archives")
            .starts_with("configured archives not saved recently"),
        "long after the pause it alarms again"
    );
}

#[test]
fn a_borg_mount_that_stays_is_reported_by_the_monitor() {
    let b = server();
    let results = run_checks(&b, false);
    assert!(find(&results, "backup:restore-mount").ok);
    b.write(
        "proc/mounts",
        "borgfs /mnt/stand.parts/a fuse.borgfs ro,nosuid 0 0\n",
    );
    let results = run_checks(&b, false);
    let text = detail(&results, "backup:restore-mount");
    assert!(text.contains("/mnt/stand.parts/a"), "{text}");
}

#[test]
fn a_borg_mount_is_an_alert_only_when_it_gets_in_the_way() {
    // V-233: NOW is 11:38 local time, the nightly run starts at 03:00.
    let b = server();
    b.write(
        "proc/mounts",
        "borgfs /mnt/stand.parts/a fuse.borgfs ro,nosuid 0 0\n",
    );
    let conf = crate::tick::conf::Config::file(&b.paths);
    std::fs::create_dir_all(conf.parent().unwrap()).unwrap();
    std::fs::write(conf, "nightly = 03:00\n").unwrap();
    let at = |now: i64| {
        let results = checks::collect(&context(&b, now, false));
        find(&results, "backup:restore-mount").clone()
    };
    let three = NOW + 15 * 3600 + 22 * 60 - 20;
    assert!(at(NOW).quiet_for > 0 && !at(NOW).ok);
    assert!(at(three - 3 * 3600).quiet_for > 0);
    assert_eq!(at(three - 3600).quiet_for, 0);
    // Quiet for as long as it is short, shown all the same.
    let quiet = Bench::new();
    let mut store = Store::default();
    let settings = Settings::default();
    let mount = [at(NOW)];
    for i in 0..144 {
        cycle(&quiet, &mut store, &settings, &mount, NOW + i * 600);
    }
    assert!(quiet.notify.sent().is_empty());
    assert!(store.entries()["backup:restore-mount"].open());
    cycle(&quiet, &mut store, &settings, &mount, NOW + 144 * 600);
    assert_eq!(quiet.notify.sent().len(), 1);
}

#[test]
fn a_job_that_failed_the_last_time_is_reported_until_it_succeeds() {
    let b = server();
    let results = run_checks(&b, false);
    assert!(results.iter().all(|r| !r.key.starts_with("job:")));
    crate::jobresult::record(&b.paths, "borg-check", ended(1, false), NOW - 7200);
    crate::jobresult::record(&b.paths, "previews", ended(0, false), NOW - 60);
    let results = run_checks(&b, false);
    let text = detail(&results, "job:borg-check");
    assert!(
        text.contains("exit code 1") && text.contains(" on 20"),
        "{text}"
    );
    assert!(find(&results, "job:previews").ok);
    crate::jobresult::record(&b.paths, "borg-check", ended(0, false), NOW - 10);
    assert!(find(&run_checks(&b, false), "job:borg-check").ok);
    // V-526: a job that no schedule runs again goes after a day.
    crate::jobresult::record(&b.paths, "boot-recovery", ended(1, false), NOW - 3600);
    assert!(!find(&run_checks(&b, false), "job:boot-recovery").ok);
    crate::jobresult::record(&b.paths, "boot-recovery", ended(1, false), NOW - 90_000);
    let results = run_checks(&b, false);
    assert!(results.iter().all(|r| r.key != "job:boot-recovery"));
}

#[test]
fn a_failed_job_names_its_reason_and_a_repaired_configuration_is_no_failure() {
    // Pi 2026-12-22: "job storage-pull ended with exit code 3" explained
    // nothing; a key had been in config.toml twice while it was edited.
    let b = server();
    let reason =
        "/etc/axiom/config.toml: duplicate key OFFSITE_TARGET in line 4 (already in line 2)";
    let end = |bad_config| crate::jobresult::End {
        code: 3,
        reason: Some(reason),
        bad_config,
        ..Default::default()
    };
    crate::jobresult::record(&b.paths, "storage-pull", end(false), NOW - 60);
    let results = run_checks(&b, false);
    let text = detail(&results, "job:storage-pull");
    assert!(
        text.starts_with("job storage-pull ended with exit code 3 on 20")
            && text.ends_with(&format!(": {reason}")),
        "{text}"
    );
    crate::jobresult::record(&b.paths, "storage-pull", end(true), NOW - 60);
    assert!(find(&run_checks(&b, false), "job:storage-pull").ok);
}

#[test]
fn a_new_version_is_no_problem_in_the_status() {
    // V-320, with the finding of the server of 2026-12-23.
    let b = server();
    let detail = "PostgreSQL: 19.0 is out (running 18, reported at 'major'): https://www.postgresql.org/docs/release/ - PostgreSQL: Release Notes Home";
    b.write(
        "var/lib/axiom/monitor-state.tsv",
        &format!(
            "versions:postgres:update\t9\t{0}\t{0}\t{0}\t{0}\t{detail}\n",
            NOW - 60
        ),
    );
    let text = monitor::status(&b.paths, &berlin(), NOW);
    assert!(text.contains("monitor-open-problems: none\n"), "{text}");
    assert!(
        text.contains("new-versions: 1\n  PostgreSQL: 19.0 is out (running 18, reported at 'major'): https://www.postgresql.org/docs/release/\n"),
        "{text}"
    );
    let lines = checks::dry_run_lines(&[CheckResult::fail_now("versions:x:update", "2 is out")]);
    assert!(lines[0].starts_with("[note]"), "{lines:?}");
}

#[test]
fn a_rare_job_stays_reported_and_a_lost_slot_is_named() {
    // V-316: the scrub runs monthly; its failure was forgotten after a week.
    let b = server();
    b.write("etc/axiom/config.toml", "ROLES = [\"storage-node\"]\n");
    let job = |name: &str, end| {
        crate::jobresult::record(&b.paths, name, end, NOW - 20 * 86_400);
        checks::collect(&context(&b, NOW, false))
            .into_iter()
            .find(|r| r.key == format!("job:{name}"))
    };
    assert!(!job("storage-scrub", ended(1, false)).unwrap().ok);
    assert!(
        job("borg-check", ended(1, false)).is_none(),
        "not planned here"
    );
    let bad = crate::jobresult::End {
        code: 3,
        bad_config: true,
        reason: Some("duplicate key X"),
        ..Default::default()
    };
    b.write("var/lib/axiom/defer-storage-scrub", "100\n");
    assert!(job("storage-scrub", bad).unwrap().ok, "will be made up");
    b.write("var/lib/axiom/defer-storage-scrub", "");
    let lost = job("storage-scrub", bad).unwrap();
    assert!(
        !lost.ok && lost.detail.contains("schedule run storage-scrub"),
        "{lost:?}"
    );
    assert!(job("storage-pull", bad).unwrap().ok, "runs again anyway");
}

#[test]
fn a_check_that_no_longer_exists_is_gone_but_a_hidden_one_stays() {
    // Pi 2026-12-22: pi:reboot-required was still reported after the update
    // that had removed it.
    let tracked = || {
        ["pi:reboot-required", "container:db", "docker:list"]
            .map(str::to_owned)
            .into_iter()
    };
    let ok = [
        CheckResult::ok("docker:daemon"),
        CheckResult::ok("docker:list"),
    ];
    assert_eq!(
        checks::vanished(&ok, tracked()),
        ["pi:reboot-required", "container:db"]
    );
    // Docker does not answer: nothing is known about the containers.
    let down = [CheckResult::fail_now("docker:daemon", "no answer")];
    assert_eq!(checks::vanished(&down, tracked()), ["pi:reboot-required"]);
    for cause in ["hang:docker", "monitor:list"] {
        let blind = [CheckResult::fail_now(cause, "x")];
        assert!(checks::vanished(&blind, tracked()).is_empty(), "{cause}");
    }
}

#[test]
fn a_removed_check_is_closed_without_a_message_by_a_full_run_only() {
    let b = server();
    let file = "var/lib/axiom/monitor-state.tsv";
    let line = format!(
        "pi:reboot-required\t9\t{0}\t{0}\t{0}\t{0}\tdue\n",
        NOW - 7200
    );
    let locks = crate::lock::Locks::open(b.paths.lock_dir()).unwrap();
    let ctx = context(&b, NOW, false);
    let run = |aio: monitor::AioState| {
        b.write(file, &line);
        monitor::run(&ctx, &locks, &b.notify, &b.logger, &|| aio).unwrap();
        b.read(file).contains("pi:reboot-required")
    };
    assert!(run(monitor::AioState::Busy), "maintenance: not looked at");
    let _ = std::fs::remove_file(b.dir.path().join("var/lib/axiom/monitor-maintenance-seen"));
    assert!(!run(monitor::AioState::Other));
    assert!(
        b.notify
            .sent()
            .iter()
            .all(|m| !m.2.contains("reboot-required"))
    );
}

#[test]
fn the_limits_default_to_the_constants_and_ignore_values_out_of_range() {
    use crate::config::{Config, Value as V};
    let none = Limits::from_config(&Config::with_values(vec![]));
    assert_eq!(
        (
            none.backup_max_hours,
            none.tls_min_days,
            none.memory_min_mb,
            none.inode_percent
        ),
        (36, 14, 300, 90)
    );
    let set = Limits::from_config(&Config::with_values(vec![
        ("MONITOR_BACKUP_MAX_HOURS", V::Integer(60)),
        ("MONITOR_TLS_MIN_DAYS", V::Integer(0)),
        ("MONITOR_INODE_PERCENT", V::Integer(85)),
    ]));
    assert_eq!(
        (set.backup_max_hours, set.tls_min_days, set.inode_percent),
        (60, 14, 85)
    );
}

#[test]
fn open_health_findings_are_checks_and_a_notice_is_not() {
    let b = server();
    b.write(
        "var/lib/axiom/health-state.tsv",
        "smart:sda:pending\tcritical\t1796000000\t1796800000\t3\tAttribute 197 rose from 0 to 8.\nkernel:usb-reset\tnotice\t1796000000\t1796800000\t1\tone reset\nraid:md1\twarning\t1796000000\t1796800000\t2\tThe RAID md1 is inactive.\n",
    );
    let mut results = run_checks(&b, false);
    results.retain(|r| r.key.starts_with("health:"));
    results.sort_by(|a, b| a.key.cmp(&b.key));
    let keys: Vec<(&str, bool)> = results.iter().map(|r| (r.key.as_str(), r.ok)).collect();
    assert_eq!(
        keys,
        [
            ("health:raid:md1", false),
            ("health:smart:sda:pending", false)
        ]
    );
    assert_eq!(
        results[1].detail,
        "critical: Attribute 197 rose from 0 to 8."
    );
    assert_eq!(
        results[1].threshold,
        Some(1),
        "the finding is deduplicated by health itself"
    );
}

#[test]
fn a_finding_that_ended_is_announced_as_recovered_and_a_hung_check_is_not() {
    let settings = Settings::default();
    let mut store = Store::default();
    let failing = [CheckResult::fail_now("health:raid:md1", "warning: down")];
    let eval = store.evaluate(&failing, &settings, NOW, &redact);
    assert_eq!(eval.new, ["health:raid:md1"]);
    let bench = Bench::new();
    let zone = berlin();
    Reporter {
        paths: &bench.paths,
        notify: &bench.notify,
        logger: &bench.logger,
        hostname: "srv",
        zone: &zone,
        now: NOW,
    }
    .report(&mut store, &eval);
    // The finding is gone from the state: the run reports nothing for it.
    let mut results = vec![CheckResult::ok("docker:daemon")];
    checks::close_ended(&mut results, store.entries().keys().cloned());
    assert!(results.iter().any(|r| r.key == "health:raid:md1" && r.ok));
    let eval = store.evaluate(&results, &settings, NOW + 300, &redact);
    assert_eq!(eval.recovered, ["health:raid:md1"]);
    // The `health` check did not finish: silence is no recovery.
    let mut results = vec![CheckResult::fail_now("hang:health", "no answer")];
    checks::close_ended(&mut results, ["health:raid:md1".to_owned()].into_iter());
    assert_eq!(results.len(), 1);
    // Other domains are never closed this way.
    let mut results = Vec::new();
    checks::close_ended(&mut results, ["docker:daemon".to_owned()].into_iter());
    assert!(results.is_empty());
}

#[test]
fn a_missing_backup_disk_names_the_kernel_lines_in_the_message() {
    let b = server();
    b.runner.route(
        "dmesg",
        crate::exec::Output::exited(
            0,
            "[ 10.1] eth0: link up\n[  4711.5] usb 1-1: USB disconnect, device number 2\n[  4711.9] sd 0:0:0:0: [sda] Synchronize Cache(10) failed: Result: hostbyte=DID_NO_CONNECT\n",
            "",
        ),
    );
    let results = pi_results(&b, NOW);
    let mount = results
        .iter()
        .find(|r| r.key.starts_with("mount:") && !r.ok)
        .expect("the missing disk fails");
    assert!(
        mount
            .detail
            .starts_with("not mounted (kernel: usb 1-1: USB disconnect"),
        "{}",
        mount.detail
    );
    assert!(mount.detail.contains("sd 0:0:0:0"), "{}", mount.detail);
    assert!(!mount.detail.contains("eth0"), "{}", mount.detail);
}

#[test]
fn an_uncovered_volume_fails_the_coverage_check_and_a_clean_week_is_not_repeated() {
    // V-162
    let b = server();
    b.write(
        "etc/axiom/config.toml",
        "[backup]\ntargets = [\"/srv\", \"/opt/docker\"]\n",
    );
    b.route("docker ps -q", "a1\n");
    b.route(
        "docker inspect --format {{.Name}}|{{range .Mounts}}{{.Type}},{{.Name}},{{.Destination}},{{.Source}};{{end}} a1",
        "/blog|volume,blog_data,/data,/var/lib/docker/volumes/blog_data/_data;\n",
    );
    let results = run_checks(&b, false);
    let failing = find(&results, "backup:coverage");
    assert!(!failing.ok);
    assert!(
        failing
            .detail
            .contains("/var/lib/docker/volumes/blog_data/_data"),
        "{}",
        failing.detail
    );
    assert_eq!(failing.threshold, Some(2));

    // Fixed: the check turns green and is not run again for a week.
    b.write(
        "etc/axiom/config.toml",
        "[backup]\ntargets = [\"/srv\", \"/opt/docker\", \"/var/lib/docker/volumes\"]\n",
    );
    let results = run_checks(&b, false);
    assert!(find(&results, "backup:coverage").ok);
    assert!(
        b.read("var/lib/axiom/coverage-checked")
            .contains("checked=")
    );
    b.write(
        "etc/axiom/config.toml",
        "[backup]\ntargets = [\"/srv\", \"/opt/docker\"]\n",
    );
    let results = run_checks(&b, false);
    assert!(find(&results, "backup:coverage").ok);
}

#[test]
fn a_silent_docker_daemon_is_left_to_the_docker_check() {
    let b = server();
    b.write(
        "etc/axiom/config.toml",
        "[backup]\ntargets = [\"/srv\", \"/opt/docker\"]\n",
    );
    b.route_exit("docker ps -q", 1, "");
    let results = run_checks(&b, false);
    assert!(find(&results, "backup:coverage").ok);
}

#[test]
fn a_long_run_is_fine_while_borg_reads_and_an_alarm_when_it_stands_still() {
    // V-165
    let b = server();
    let at = |now: i64| {
        std::sync::Arc::new(Ctx {
            paths: b.paths.clone(),
            runner: b.runner.clone(),
            settings: Settings::default(),
            list: MonitorList::from_config(&crate::lists::config_file(&b.paths)),
            options: Options {
                hostname: "srv".to_owned(),
                long_run_limit: 3600,
                ..Options::default()
            },
            zone: berlin(),
            now,
            started_by_tick: false,
            deadline: std::time::Duration::from_secs(30),
            asked: std::sync::Mutex::default(),
        })
    };
    b.write("proc/4242/stat", "x");
    b.write(
        "var/lib/axiom/active-run",
        &format!(
            "format = 1\nrun_id = \"r\"\nboot_id = \"unknown\"\npid = 4242\nstarted_at = {}\nphase = \"borg-create\"\nstatus = \"running\"\n",
            NOW - 7200
        ),
    );
    let duration = |now: i64| find(&checks::collect(&at(now)), "run:duration").ok;
    // No borg process at all: the limit counts.
    assert!(!duration(NOW));
    b.write("proc/100/comm", "borg\n");
    b.write("proc/100/io", "rchar: 1000\nwchar: 5\n");
    assert!(duration(NOW), "borg is alive: first sight is progress");
    assert!(
        duration(NOW + 600),
        "no growth for ten minutes is no stall yet"
    );
    assert!(!duration(NOW + 2400), "no growth for 40 minutes is a stall");
    b.write("proc/100/io", "rchar: 999999\nwchar: 5\n");
    assert!(duration(NOW + 2500), "reading again");
}

#[test]
fn the_monitor_stays_quiet_during_a_long_run_while_borg_reads() {
    // V-165: Immich is stopped on purpose while its archive is written.
    let b = server();
    b.write("proc/uptime", "116249.21 400202.95\n");
    b.write("proc/4242/stat", "x");
    b.write(
        "var/lib/axiom/active-run",
        &format!(
            "format = 1\nrun_id = \"r\"\nboot_id = \"unknown\"\npid = 4242\nstarted_at = {}\nphase = \"borg-create\"\nstatus = \"running\"\n",
            NOW - 7200
        ),
    );
    let ctx = |now: i64| Ctx {
        paths: b.paths.clone(),
        runner: b.runner.clone(),
        settings: Settings::default(),
        list: MonitorList::from_config(&crate::lists::config_file(&b.paths)),
        options: Options {
            hostname: "srv".to_owned(),
            long_run_limit: 3600,
            ..Options::default()
        },
        zone: berlin(),
        now,
        started_by_tick: false,
        deadline: std::time::Duration::from_secs(30),
        asked: std::sync::Mutex::default(),
    };
    let quiet =
        |now: i64| monitor::quiet_reason(&ctx(now), &|| monitor::AioState::Other, &b.logger);
    assert!(quiet(NOW).is_none(), "no borg: the limit counts");
    b.write("proc/100/comm", "borg\n");
    b.write("proc/100/io", "rchar: 1000\n");
    assert!(
        quiet(NOW).is_some(),
        "borg reads: the services are down on purpose"
    );
    // The grace period after maintenance (from the call above) is not what is tested.
    std::fs::remove_file(b.dir.path().join("var/lib/axiom/monitor-maintenance-seen")).ok();
    let late = quiet(NOW + 2400);
    assert!(
        late.is_none(),
        "borg stands still: the monitor speaks, got {late:?}"
    );
}

#[test]
fn a_reminder_does_not_list_a_problem_that_recovers_in_the_same_run() {
    // 2026-12-20 03:50: the reminder of "run missed" named the Immich
    // containers as open, although the same run reported them recovered.
    let settings = Settings::default();
    let bench = Bench::new();
    let zone = berlin();
    let reporter = |now| Reporter {
        paths: &bench.paths,
        notify: &bench.notify,
        logger: &bench.logger,
        hostname: "srv",
        zone: &zone,
        now,
    };
    let mut store = Store::default();
    let both = [
        CheckResult::fail_now("mount:/srv", "the systemd unit is not active"),
        CheckResult::fail_now("service:cron", "the systemd unit is not active"),
    ];
    let eval = store.evaluate(&both, &settings, NOW, &redact);
    reporter(NOW).report(&mut store, &eval);
    let later = NOW + 25 * 3600;
    let eval = store.evaluate(
        &[
            CheckResult::fail_now("mount:/srv", "the systemd unit is not active"),
            CheckResult::ok("service:cron"),
        ],
        &settings,
        later,
        &redact,
    );
    assert_eq!(eval.remind, ["mount:/srv"]);
    assert_eq!(eval.recovered, ["service:cron"]);
    reporter(later).report(&mut store, &eval);
    let sent = bench.notify.sent();
    let reminder = sent
        .iter()
        .find(|m| m.2.contains("Still open (reminder)\n"))
        .unwrap();
    assert!(!reminder.2.contains("service cron"), "{}", reminder.2);
    assert!(
        sent.iter().any(|m| m.1.contains("recovered - service:cron")
            || m.1.contains("recovered - service cron")),
        "{sent:?}"
    );
}

#[test]
fn app_updates_deferred_for_three_weeks_are_reported_by_the_monitor() {
    // V-186: the weekly job could never escalate through its streak.
    let b = server();
    assert!(find(&run_checks(&b, false), "apps:deferred").ok);
    let week = 7 * 86_400;
    for n in 0..3 {
        let _ = crate::streak::bump(&b.paths, "apps-deferred", NOW - (2 - n) * week);
    }
    let text = detail(&run_checks(&b, false), "apps:deferred");
    assert!(text.contains("deferred 3 weeks in a row"), "{text}");
}

#[test]
fn a_flapping_check_alerts_once_and_the_report_counts_it() {
    // V-226: 20 minutes bad, 10 minutes good gave 48 alerts a day.
    let b = Bench::new();
    let mut store = Store::default();
    let settings = Settings::default();
    for i in 0..144 {
        let result = if i % 3 == 2 {
            CheckResult::ok("container:x")
        } else {
            fail("container:x")
        };
        cycle(&b, &mut store, &settings, &[result], NOW + i * 600);
        // The state survives the end of the process.
        let file = b.paths.state_dir().join("monitor-state.tsv");
        crate::fsutil::create_private_dir(&b.paths.state_dir()).unwrap();
        store.save(&file).unwrap();
        store = Store::load(&file).0;
    }
    assert_eq!(b.notify.sent().len(), 1, "{:?}", b.notify.sent());
    let digest = monitor::digest::take(&b.paths);
    assert_eq!(digest, "container x (48 times, last 20 min)");
    // Good for longer than the window: the next failure is a new problem.
    let later = NOW + 144 * 600 + 7 * 3600;
    let good = [CheckResult::ok("container:x")];
    cycle(&b, &mut store, &settings, &good, later);
    assert!(store.entries().is_empty());
    for step in 1..3 {
        cycle(
            &b,
            &mut store,
            &settings,
            &[fail("container:x")],
            later + step * 600,
        );
    }
    assert_eq!(b.notify.sent().len(), 2);
}

#[test]
fn reminders_come_together_once_a_day_and_only_for_what_endangers_data() {
    // V-227: five open problems gave 35 messages a week.
    let b = Bench::new();
    let mut store = Store::default();
    let settings = Settings::default();
    let keys = ["mount:/a", "container:b", "disk:/c", "http:d", "raid:e"];
    let week = |store: &mut Store, settings: &Settings, b: &Bench| {
        for i in 0..144 * 7 {
            let results: Vec<CheckResult> = (0_i64..)
                .zip(keys)
                .map(|(n, key)| {
                    if i >= 12 * n {
                        CheckResult::fail_now(key, "broken")
                    } else {
                        CheckResult::ok(key)
                    }
                })
                .collect();
            cycle(b, store, settings, &results, NOW + i * 600);
        }
    };
    week(&mut store, &settings, &b);
    let sent = b.notify.sent();
    let reminders: Vec<_> = sent.iter().skip(5).collect();
    assert_eq!(reminders.len(), 6, "one a day: {sent:?}");
    assert!(
        reminders
            .iter()
            .all(|m| m.1 == "Monitoring: mount /a, disk /c, raid e"),
        "{reminders:?}"
    );
    // A machine without a nightly report hears weekly of the rest.
    let pi = Bench::new();
    let weekly = Settings {
        rest_remind_hours: 5 * 24,
        ..Settings::default()
    };
    week(&mut Store::default(), &weekly, &pi);
    let rest = |m: &&(Level, String, String)| m.1 == "Monitoring: container b, http d";
    assert_eq!(pi.notify.sent().iter().filter(rest).count(), 1);
}

#[test]
fn a_failure_somebody_reported_is_open_without_a_message_until_it_is_overdue() {
    // V-228
    let b = Bench::new();
    let mut store = Store::default();
    let settings = Settings::default();
    let night = |told| {
        [
            CheckResult::fail_now("run:missed", "status failed").told_if(told),
            fail("job:nightly").told_if(true),
        ]
    };
    for i in 0..150 {
        cycle(&b, &mut store, &settings, &night(true), NOW + i * 600);
    }
    assert!(b.notify.sent().is_empty(), "{:?}", b.notify.sent());
    assert!(store.entries().values().all(monitor::Entry::open));
    cycle(&b, &mut store, &settings, &night(false), NOW + 157 * 600);
    let sent = b.notify.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1, "Monitoring: run missed");
    cycle(&b, &mut store, &settings, &night(false), NOW + 158 * 600);
    assert_eq!(b.notify.sent().len(), 1);
}

#[test]
fn a_failed_night_is_told_by_its_report_only_while_the_next_one_is_not_overdue() {
    let b = server();
    let night = |age: i64| {
        b.write(
            "var/lib/axiom/last-nightly",
            &format!("format=1\nfinished_at={}\nstatus=failed\n", NOW - age),
        );
        find(&run_checks(&b, false), "run:missed").clone()
    };
    let fresh = night(3600);
    assert!(!fresh.ok && fresh.told);
    let old = night(27 * 3600);
    assert!(!old.ok && !old.told);
    crate::jobresult::record(&b.paths, "borg-check", ended(1, true), NOW - 60);
    assert!(find(&run_checks(&b, false), "job:borg-check").told);
}

#[test]
fn a_release_is_told_once_and_the_next_one_again() {
    // V-229
    let b = Bench::new();
    let mut store = Store::default();
    let settings = Settings::default();
    let out = |version: &str| [CheckResult::fail_now("versions:x:update", version)];
    for i in 0..144 * 7 {
        cycle(&b, &mut store, &settings, &out("1.1 is out"), NOW + i * 600);
    }
    assert_eq!(b.notify.sent().len(), 1);
    let later = NOW + 8 * 86_400;
    cycle(&b, &mut store, &settings, &out("1.2 is out"), later);
    cycle(&b, &mut store, &settings, &out("1.2 is out"), later + 600);
    assert_eq!(b.notify.sent().len(), 2);
}

#[test]
fn the_nightly_report_names_what_is_open_but_not_what_the_night_settles() {
    let b = Bench::new();
    let mut store = Store::default();
    let results = [
        CheckResult::fail_now("container:x", "broken"),
        CheckResult::fail_now("backup:archives", "old"),
        CheckResult::fail_now("job:nightly", "failed"),
        CheckResult::fail_now("versions:element-web update", "1.2 is out"),
    ];
    cycle(&b, &mut store, &Settings::default(), &results, NOW);
    crate::fsutil::create_private_dir(&b.paths.state_dir()).unwrap();
    store
        .save(&b.paths.state_dir().join("monitor-state.tsv"))
        .unwrap();
    assert_eq!(
        monitor::open_summary(&b.paths, &berlin(), NOW - 86_400),
        "container x (since 10.12.)"
    );
    // What was there before the last report is not named again (V-766).
    assert_eq!(monitor::open_summary(&b.paths, &berlin(), NOW), "");
    // The night of a real server (anonymized): dismissed findings were
    // named again every night.
    let night = "health:kernel:io-error";
    for (key, detail) in [(night, "I/O error"), ("log:authelia", "3 errors")] {
        cycle(
            &b,
            &mut store,
            &Settings::default(),
            &[CheckResult::fail_now(key, detail)],
            NOW,
        );
    }
    store
        .save(&b.paths.state_dir().join("monitor-state.tsv"))
        .unwrap();
    assert!(crate::monitor::muted::Muted::dismiss(&b.paths, night).unwrap());
    assert!(crate::monitor::muted::Muted::add(&b.paths, "log:authelia", NOW).unwrap());
    assert_eq!(
        monitor::open_summary(&b.paths, &berlin(), NOW - 86_400),
        "container x (since 10.12.)"
    );
}

#[test]
fn every_follow_up_of_docker_uses_the_key_its_check_produces() {
    // V-245: the list named "stacks:", which no check produces.
    let settings = Settings::default();
    let bench = Bench::new();
    let zone = berlin();
    let mut store = Store::default();
    let mut down = vec![CheckResult::fail_now("docker:daemon", "no answer")];
    for prefix in [
        checks::system::CONTAINER,
        checks::system::STACK,
        checks::system::HTTP,
    ] {
        down.push(CheckResult::fail_now(&format!("{prefix}x"), "gone"));
    }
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
    assert_eq!(sent[0].1, "Monitoring: docker daemon", "{}", sent[0].2);
}

#[test]
fn a_failing_backup_disk_alarms_although_smartctl_ends_with_a_status() {
    // V-238: smartctl ends with 8 when the disk is failing; the output was
    // thrown away and the check said "ok".
    let r = pi_results(&smart_of(8, false), NOW);
    assert!(detail(&r, "pi:smart").contains("FAILED"));
    let r = pi_results(&smart_of(16, true), NOW);
    assert!(detail(&r, "pi:smart").contains("threshold"));
    // Entries in the error log say nothing about the health.
    let r = pi_results(&smart_of(64, true), NOW);
    assert!(find(&r, "pi:smart").ok && find(&r, "pi:smart-read").ok);
}

#[test]
fn smart_that_cannot_be_read_is_reported_from_the_second_day_on() {
    let (b, _) = pi_with_disk();
    b.runner.route(
        "smartctl -j -H -A -d sat /dev/sda",
        crate::exec::Output::exited(2, "", "open failed"),
    );
    assert!(find(&pi_results(&b, NOW), "pi:smart-read").ok, "first day");
    let r = pi_results(&b, NOW + 90_000);
    assert!(detail(&r, "pi:smart-read").contains("NOT confirmed healthy"));
}
