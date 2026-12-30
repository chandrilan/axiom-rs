//! Reminders, the Pi, muted checks and the rest.

use super::*;

#[test]
fn a_reminder_of_the_pi_names_the_alerts_that_were_held_back() {
    // V-242: the server names them in the nightly report, the Pi has none.
    let settings = Settings::default();
    for (roles, named) in [("storage-node", true), ("service-node", false)] {
        let b = Bench::new();
        b.write("etc/axiom/config.toml", &format!("ROLES = [\"{roles}\"]\n"));
        b.write("var/lib/axiom/alert-suppressed", "AXIOM apt failed\n");
        let zone = berlin();
        let mut store = Store::default();
        let down = [CheckResult::fail_now("disk:/", "95% used")];
        for now in [NOW, NOW + 90_000] {
            let eval = store.evaluate(&down, &settings, now, &redact);
            Reporter {
                paths: &b.paths,
                notify: &b.notify,
                logger: &b.logger,
                hostname: "pi",
                zone: &zone,
                now,
            }
            .report(&mut store, &eval);
        }
        let sent = b.notify.sent();
        assert!(!sent[0].2.contains("not repeated"), "no reminder yet");
        assert_eq!(
            sent[1].2.contains("Alerts not repeated: AXIOM apt failed"),
            named,
            "{roles}: {}",
            sent[1].2
        );
    }
}

#[test]
fn stop_keeps_a_longer_hold_and_start_lifts_only_its_own() {
    // V-257
    let bench = Bench::new();
    let zone = berlin();
    let held = || monitor::status(&bench.paths, &zone, NOW);
    // start without a hold says nothing
    assert_eq!(monitor::release_switch(&bench.paths), None);
    // stop, start: the hold of stop is gone
    monitor::hold_for_switch(&bench.paths, &zone, NOW).unwrap();
    assert!(held().contains("monitor-hold: until 2026-12-10 12:38:20\n"));
    assert_eq!(monitor::release_switch(&bench.paths), None);
    assert!(held().contains("monitor-hold: none\n"));
    // a longer hold set by hand is neither shortened nor lifted
    monitor::hold(&bench.paths, &zone, NOW, Some("480")).unwrap();
    let said = monitor::hold_for_switch(&bench.paths, &zone, NOW).unwrap();
    assert_eq!(
        said,
        "Monitor alerts stay on hold until 2026-12-10 19:38:20."
    );
    assert!(
        monitor::release_switch(&bench.paths)
            .unwrap()
            .contains("stays")
    );
    assert!(held().contains("monitor-hold: until 2026-12-10 19:38:20\n"));
}

#[test]
fn container_logs_with_errors_or_unreadable_are_findings() {
    let b = server();
    b.runner.route(
        "docker logs --since 24h --tail 5000 noisy",
        crate::exec::Output::exited(0, &"time=\"x\" level=error msg=\"boom\"\n".repeat(5), ""),
    );
    b.runner.route(
        "docker logs --since 24h --tail 5000 quiet",
        crate::exec::Output::exited(0, "level=info msg=\"fine\"\n", ""),
    );
    b.runner.route(
        "docker logs --since 24h --tail 5000 gone",
        crate::exec::Output::exited(1, "", "No such container"),
    );
    let mut ctx = context(&b, NOW, false);
    let list = &mut std::sync::Arc::get_mut(&mut ctx).unwrap().list;
    list.log_containers = vec!["noisy".to_owned(), "quiet".to_owned(), "gone".to_owned()];
    let results = checks::logs::logs(&ctx);
    assert_eq!(results.len(), 3);
    assert!(detail(&results, "log:noisy").starts_with("5 error line(s) in 1 kind(s) within 24h"));
    assert!(find(&results, "log:quiet").ok);
    assert!(detail(&results, "log:gone").contains("cannot be read"));
}

#[test]
fn upstream_reports_a_differing_image_once_a_day() {
    let b = server();
    let config = b.read("etc/axiom/config.toml");
    b.write(
        "etc/axiom/config.toml",
        &format!(
            "{config}\n[[monitor.upstream]]\nname = \"immich\"\nrepo = \"immich-app/immich\"\nasset = \"docker-compose.yml\"\ncompose = \"/opt/immich.yml\"\nservice = \"database\"\n"
        ),
    );
    b.write(
        "opt/immich.yml",
        "services:\n  database:\n    image: ghcr.io/immich-app/postgres:14-old # pinned\n  server:\n    image: ghcr.io/immich-app/immich-server:v3\n",
    );
    let theirs = "services:\n  server:\n    image: x:v4\n  database:\n    image: ghcr.io/immich-app/postgres:14-new@sha256:abc\n";
    let curl = "curl -fsSL --max-time 30 --max-filesize 1048576 https://github.com/immich-app/immich/releases/latest/download/docker-compose.yml";
    b.runner
        .route(curl, crate::exec::Output::exited(0, theirs, ""));
    let results = run_checks(&b, false);
    assert!(detail(&results, "upstream:immich:image").contains(
        "ours ghcr.io/immich-app/postgres:14-old, theirs ghcr.io/immich-app/postgres:14-new"
    ));
    assert!(find(&results, "upstream:immich:fetch").ok);
    // The second run of the day does not fetch again.
    let before = b
        .runner
        .calls()
        .iter()
        .filter(|c| c.program == "curl" && c.display().contains("latest/download"))
        .count();
    run_checks(&b, false);
    let after = b
        .runner
        .calls()
        .iter()
        .filter(|c| c.program == "curl" && c.display().contains("latest/download"))
        .count();
    assert_eq!(before, after);
    // Our file follows upstream: quiet.
    b.write(
        "opt/immich.yml",
        "services:\n  database:\n    image: ghcr.io/immich-app/postgres:14-new\n",
    );
    let results = run_checks(&b, false);
    assert!(find(&results, "upstream:immich:image").ok);
}

#[test]
fn a_failed_fetch_is_silent_for_three_weeks() {
    let b = server();
    let config = b.read("etc/axiom/config.toml");
    b.write(
        "etc/axiom/config.toml",
        &format!(
            "{config}\n[[monitor.upstream]]\nname = \"immich\"\nrepo = \"immich-app/immich\"\nasset = \"docker-compose.yml\"\ncompose = \"/opt/immich.yml\"\nservice = \"database\"\n"
        ),
    );
    // No route for curl: the fetch fails.
    assert!(find(&run_checks(&b, false), "upstream:immich:fetch").ok);
    let later = context(&b, NOW + 22 * 86_400, false);
    let results = checks::collect(&later);
    assert!(
        detail(&results, "upstream:immich:fetch").contains("could not be fetched for three weeks")
    );
}

#[test]
fn healthcheck_urls_are_watched_without_a_second_entry() {
    // V-273: Vaultwarden stood in healthcheck.urls only and was not watched.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("config.toml");
    std::fs::write(
        &file,
        "[healthcheck]\nurls = [\"https://vault.example/alive\", \"https://m.example/v\", \"https://vault.example/b\"]\n\
         [[monitor.http]]\nname = \"Matrix\"\nurl = \"https://m.example/v\"\n",
    )
    .unwrap();
    let list = super::MonitorList::from_config(&file);
    let names: Vec<&str> = list.http.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["Matrix", "vault.example", "vault.example-2"]);
    assert!(list.problem.is_none());
}

#[test]
fn without_aio_nothing_of_it_is_checked() {
    // V-298
    let b = server();
    let with = context(&b, NOW, false);
    assert!(
        checks::collect(&with)
            .iter()
            .any(|r| r.key == "backup:aio-borg")
    );
    b.runner.route(
        "docker ps --format {{.Names}}",
        crate::exec::Output::exited(0, "caddy\n", ""),
    );
    std::fs::remove_file(b.paths.aio_success_file()).ok();
    let ctx = std::sync::Arc::new(Ctx {
        paths: b.paths.clone(),
        runner: b.runner.clone(),
        settings: Settings::default(),
        list: MonitorList::from_config(&crate::lists::config_file(&b.paths)),
        options: Options {
            without_aio: true,
            ..with.options.clone()
        },
        zone: berlin(),
        now: NOW,
        started_by_tick: false,
        deadline: std::time::Duration::from_secs(30),
        asked: std::sync::Mutex::default(),
    });
    let results = checks::collect(&ctx);
    assert!(
        !results.iter().any(|r| r.key == "backup:aio-borg"),
        "{results:?}"
    );
    assert!(!b.dir.path().join("var/lib/axiom/aio-core-down").exists());
    assert!(results.iter().any(|r| r.key == "backup:manual-borg"));
}

#[test]
fn without_a_data_disk_nothing_asks_for_one() {
    // V-303.
    let mut b = server();
    let text = std::fs::read_to_string(b.paths.config_dir().join("config.toml"));
    b.write(
        "etc/axiom/config.toml",
        &format!("DATA_MOUNT = \"off\"\n{}", text.unwrap_or_default()),
    );
    b.paths = b.paths.clone().with_configured_mounts();
    let results = run_checks(&b, false);
    assert!(
        !results.iter().any(|r| r.key.contains("data-raid")),
        "{results:#?}"
    );
    assert!(find(&results, "mount:/mnt/data-backup").ok);
    assert!(find(&results, "disk:/mnt/data-backup").ok);
}

#[test]
fn a_cause_explains_what_needs_it() {
    let bench = with_services();
    let causes = crate::monitor::causes::Causes::of(&bench.paths);
    for (root, key, expected) in [
        ("container:postgres", "http:photos", true),
        ("container:postgres", "container:immich_server", true),
        ("stack:postgres", "stack:albums", true),
        ("container:immich_server", "http:photos", true),
        ("stack:immich", "container:immich_server", true),
        ("container:immich_server", "stack:immich", false),
        ("container:immich_server", "container:postgres", false),
        ("container:immich_server", "container:immich_ml", false),
        ("container:caddy", "http:anything", true),
        ("container:caddy", "tls:example.org", true),
        ("container:caddy", "container:postgres", false),
        ("http:caddy", "http:photos", false),
        ("mount:/mnt/data", "http:photos", true),
        ("mount:/mnt/data", "disk:/mnt/data", true),
        ("mount:/mnt/data", "disk:/", false),
        ("mount:/mnt/data", "container:postgres", false),
        ("docker:daemon", "stack:caddy", true),
        ("disk:/", "http:photos", false),
    ] {
        assert_eq!(causes.explains(root, key), expected, "{root} -> {key}");
    }
    assert_eq!(causes.project("http:photos"), Some("immich"));
}

#[test]
fn services_that_need_each_other_are_both_reported() {
    let bench = Bench::new();
    bench.write("etc/axiom/config.toml", "");
    bench.write(
        "etc/axiom/services.toml",
        "[[service]]\nname = \"a\"\ncompose = \"/opt/a/compose.yml\"\npaths = [\"/opt/a\"]\nneeds = [\"b\"]\n\
         [[service]]\nname = \"b\"\ncompose = \"/opt/b/compose.yml\"\npaths = [\"/opt/b\"]\nneeds = [\"a\"]\n",
    );
    let causes = crate::monitor::causes::Causes::of(&bench.paths);
    let keys = ["stack:a".to_owned(), "stack:b".to_owned()];
    assert_eq!(causes.split(&keys, &[]).0.len(), 2);
}

#[test]
fn a_database_that_is_down_is_one_message_and_what_stays_down_speaks_up_later() {
    let bench = with_services();
    let settings = Settings::default();
    let zone = berlin();
    let mut store = Store::default();
    let mut run = |now: i64, down: &[&str]| {
        let all = ["container:postgres", "http:photos", "stack:albums"];
        let results: Vec<CheckResult> = all
            .iter()
            .map(|key| {
                if down.contains(key) {
                    CheckResult::fail_now(key, "does not run")
                } else {
                    CheckResult::ok(key)
                }
            })
            .collect();
        let eval = store.evaluate(&results, &settings, now, &redact);
        Reporter {
            paths: &bench.paths,
            notify: &bench.notify,
            logger: &bench.logger,
            hostname: "srv",
            zone: &zone,
            now,
        }
        .report(&mut store, &eval);
        bench.notify.sent()
    };
    let sent = run(NOW, &["container:postgres", "http:photos"]);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1, "Monitoring: container postgres");
    assert!(
        sent[0].2.contains("Also because of it: http photos"),
        "{}",
        sent[0].2
    );
    // Another one follows a little later: still the same cause.
    let all = ["container:postgres", "http:photos", "stack:albums"];
    assert_eq!(run(NOW + 300, &all).len(), 1);
    assert_eq!(run(NOW + 600, &all).len(), 1);
    // The database is back: what needed it gets a moment, then it counts.
    let rest = ["stack:albums"];
    assert_eq!(run(NOW + 900, &rest).len(), 1);
    assert_eq!(run(NOW + 1200, &rest).len(), 1);
    let sent = run(NOW + 1800, &rest);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].1, "Monitoring: stack albums");
    // Once, not every five minutes.
    assert_eq!(run(NOW + 2100, &rest).len(), 2);
}

#[test]
fn a_healthy_mirror_is_silent() {
    let b = mirror();
    let results = run_checks(&b, false);
    for what in [
        "list",
        "/mnt/data:stats",
        "/mnt/data:device",
        "/mnt/data:errors",
    ] {
        assert!(find(&results, &format!("btrfs:{what}")).ok, "{what}");
    }
    assert!(find(&results, "btrfs:/mnt/data:profile").ok);
}

#[test]
fn a_member_that_dropped_out_is_told_and_so_is_its_return() {
    let b = mirror();
    stats(
        &b,
        include_str!("../../../tests/fixtures/btrfs/stats-missing.json"),
    );
    b.write(&format!("sys/fs/btrfs/{UUID}/devinfo/2/missing"), "1\n");
    b.write(&format!("sys/fs/btrfs/{UUID}/allocation/data/single/x"), "");
    let results = run_checks(&b, false);
    let gone = detail(&results, "btrfs:/mnt/data:device");
    assert!(
        gone.contains("lost device 2 of 2") && gone.contains("cable"),
        "{gone}"
    );
    assert!(detail(&results, "btrfs:/mnt/data:profile").contains("data single"));

    // The disk comes back under a new name; the file system does not take it.
    b.route(
        &format!("blkid -t UUID={UUID} -o device"),
        "/dev/sda1\n/dev/sdc1\n",
    );
    let back = detail(&run_checks(&b, false), "btrfs:/mnt/data:device");
    assert!(back.contains("back as /dev/sdc1"), "{back}");
}

#[test]
fn a_usb_member_beside_its_mapping_is_told_only_with_multipath() {
    let b = mirror();
    b.write("sys/devices/usb2/2-1/sdb1/size", "1\n");
    let class = b.dir.path().join("sys/class/block");
    std::fs::create_dir_all(&class).unwrap();
    std::os::unix::fs::symlink("../../devices/usb2/2-1/sdb1", class.join("sdb1")).unwrap();
    assert!(find(&run_checks(&b, false), "btrfs:/mnt/data:multipath").ok);
    b.write("etc/multipath.conf", "defaults {\n}\n");
    let raw = detail(&run_checks(&b, false), "btrfs:/mnt/data:multipath");
    assert!(raw.contains("uses /dev/sdb1 directly"), "{raw}");
}

#[test]
fn a_device_file_that_disappeared_counts_as_gone() {
    let b = mirror();
    std::fs::remove_file(b.dir.path().join("dev/sdb1")).unwrap();
    let results = run_checks(&b, false);
    assert!(detail(&results, "btrfs:/mnt/data:device").contains("lost device 2"));
}

#[test]
fn rising_btrfs_counters_fail_until_they_are_accepted() {
    let b = mirror();
    assert!(find(&run_checks(&b, false), "btrfs:/mnt/data:errors").ok);
    let worse = include_str!("../../../tests/fixtures/btrfs/stats.json").replacen(
        "\"corruption_errs\": 0",
        "\"corruption_errs\": 3",
        1,
    );
    stats(&b, &worse);
    let results = run_checks(&b, false);
    assert!(detail(&results, "btrfs:/mnt/data:errors").contains("rose from 0 to 3"));
    checks::accept_disk_values(&b.paths);
    assert!(find(&run_checks(&b, false), "btrfs:/mnt/data:errors").ok);
}

#[test]
fn little_space_waits_for_the_scrub_but_no_space_at_all_does_not() {
    let b = mirror();
    let usage = |free: u64| {
        let disk = |name: &str| {
            format!(
                "/dev/{name}, ID: 1\n   Device size: {}\n   Data,RAID1: 1\n   Unallocated: {free}\n\n",
                2000_u64 << 30
            )
        };
        b.runner.route(
            "btrfs device usage -b /mnt/data",
            crate::exec::Output::exited(0, &(disk("sda1") + &disk("sdb1")), ""),
        );
    };
    let key = "btrfs:/mnt/data:space";
    usage(5 << 30);
    let little = run_checks(&b, false);
    assert_eq!(find(&little, key).quiet_for, 32 * 86_400);
    assert_eq!(find(&little, key).threshold, None);
    usage(0);
    let none = run_checks(&b, false);
    assert!(detail(&none, key).contains("can make no new chunk"));
    assert_eq!(find(&none, key).quiet_for, 0);
    assert_eq!(find(&none, key).threshold, Some(1));
}

#[test]
fn a_hot_processor_or_disk_is_warned_about() {
    let b = Bench::new();
    let sensor = |chip: &str, name: &str, degrees: u32| {
        b.write(&format!("sys/class/hwmon/{chip}/name"), name);
        b.write(
            &format!("sys/class/hwmon/{chip}/temp1_input"),
            &format!("{degrees}000\n"),
        );
    };
    sensor("hwmon0", "coretemp", 91);
    sensor("hwmon1", "drivetemp", 38);
    let results = run_checks(&b, false);
    assert!(detail(&results, "temp:cpu").contains("91 °C (limit 85 °C)"));
    assert!(find(&results, "temp:disk").ok);
}

#[test]
fn a_service_that_stands_too_long_during_a_run_is_reported() {
    let b = server();
    let at = |now: i64, quiet: bool| checks::standing(&context(&b, now, false), quiet);
    let first = at(NOW, true);
    let stacks: Vec<&str> = first.iter().map(|r| r.key.as_str()).collect();
    assert!(!stacks.is_empty(), "the server has managed projects");
    // Every project answers with running services on the bench.
    assert!(first.iter().all(|r| r.ok));

    // Now none of them answers with a running service.
    projects_run(&b, "");
    assert!(at(NOW, true).iter().all(|r| r.ok), "only the clock starts");
    assert!(at(NOW + 600, true).iter().all(|r| r.ok));
    let late = at(NOW + 900, true);
    assert!(late.iter().all(|r| !r.ok && r.threshold == Some(1)));
    assert!(late[0].detail.starts_with("stopped for 15 minutes or more"));
    // Outside maintenance the checks of the stacks report it.
    assert!(at(NOW + 1500, false).is_empty());

    // Running again: passed, and the clock is gone.
    projects_run(&b, "web\n");
    assert!(at(NOW + 2100, true).iter().all(|r| r.ok));
    assert!(!b.dir.path().join("var/lib/axiom/stopped-since").exists());
}

#[test]
fn a_look_long_ago_and_an_update_of_docker_start_nothing() {
    let b = server();
    projects_run(&b, "");
    let at = |now: i64| checks::standing(&context(&b, now, false), true);
    at(NOW);
    // Nothing was looked at for hours: that says nothing about the time between.
    assert!(at(NOW + 40_000).iter().all(|r| r.ok));
    b.write(
        "var/lib/axiom/active-run",
        &format!(
            "format = 1\nrun_id = \"r\"\nboot_id = \"unknown\"\npid = 1\nstarted_at = {NOW}\nphase = \"docker-install\"\nstatus = \"running\"\n"
        ),
    );
    assert!(at(NOW + 40_900).is_empty());
}

#[test]
fn aio_counts_only_with_the_own_backup_and_not_while_it_updates() {
    let b = server();
    projects_run(&b, "web\n");
    let aio = |names: &str, own: bool| {
        b.route("docker ps --format {{.Names}}", names);
        let mut ctx = context(&b, NOW, false);
        Arc::get_mut(&mut ctx).unwrap().options.aio_own = own;
        checks::standing(&ctx, true)
            .into_iter()
            .any(|r| r.key == "standing:aio")
    };
    let down = "caddy\nnextcloud-aio-mastercontainer\n";
    assert!(!aio(down, false));
    assert!(aio(down, true));
    assert!(!aio("caddy\nnextcloud-aio-watchtower\n", true));
}

#[test]
fn a_pi_that_asks_no_more_is_told_after_twelve_hours() {
    let b = server();
    let asked = |ago: i64| {
        b.write(
            "var/lib/axiom/pi-version",
            &format!("version=0.40.0\nseen_at={}\n", NOW - ago),
        );
        run_checks(&b, false)
    };
    assert!(find(&asked(12 * 3600), "offsite:silent").ok);
    assert!(
        detail(&asked(13 * 3600), "offsite:silent").starts_with("the Pi has not asked for 13 h")
    );
}
