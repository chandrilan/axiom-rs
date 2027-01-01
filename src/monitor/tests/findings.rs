//! What the single checks find.

use super::*;

#[test]
fn the_real_server_is_healthy_and_yields_the_known_checks() {
    let b = server();
    let results = run_checks(&b, false);
    let failing: Vec<_> = results.iter().filter(|r| !r.ok).collect();
    assert!(failing.is_empty(), "{failing:#?}");
    let mut keys: Vec<&str> = results.iter().map(|r| r.key.as_str()).collect();
    keys.sort_unstable();
    keys.dedup();
    // Checks that the Bash version did not have are not in its dry run.
    keys.retain(|k| {
        *k != "apps:deferred"
            && *k != "notify:undelivered"
            && *k != "backup:restore-mount"
            && *k != "backup:coverage"
            && *k != "btrfs:list"
            && !k.starts_with("trend:")
            && !k.starts_with("unanswered:")
    });
    let dry = fixture("axiom-monitor-dry");
    let expected: Vec<&str> = dry
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .filter(|k| k.contains(':'))
        .collect();
    let mut expected = expected;
    // The second repository (V-122) and the tool review (V-309) are gone.
    // And the arrays of mdadm (V-389).
    expected.retain(|k| {
        !matches!(
            *k,
            "borgcheck:manual-borg" | "tools:review" | "raid:mdstat" | "backup:timeshift"
        )
    });
    expected.sort_unstable();
    assert_eq!(keys, expected);
}

#[test]
fn dry_run_lines_are_sorted_and_padded() {
    let lines = checks::dry_run_lines(&[
        CheckResult::fail("b:two", "broken"),
        CheckResult::ok("a:one"),
    ]);
    // Failures come first; the marks are those of every check list.
    assert_eq!(lines[0], format!("[fail] {:<36} broken", "b:two"));
    assert_eq!(lines[1], "[ok]   a:one");
}

#[test]
fn docker_daemon_down_reports_only_the_daemon() {
    let b = server();
    b.runner.route(
        "docker info",
        crate::exec::Output::exited(1, "", "cannot connect"),
    );
    let results = run_checks(&b, false);
    assert_eq!(
        detail(&results, "docker:daemon"),
        "the Docker daemon does not answer"
    );
    assert!(results.iter().all(|r| !r.key.starts_with("container:")));
    assert_eq!(find(&results, "docker:daemon").threshold, Some(1));
}

#[test]
fn container_problems_are_named() {
    let b = server();
    b.runner.route(
        "docker ps --format {{.Names}}",
        crate::exec::Output::exited(0, "caddy\n", ""),
    );
    // The first run that sees the AIO core down only starts the clock (V-179).
    let results = run_checks(&b, false);
    assert!(find(&results, "container:nextcloud-aio-apache").ok);
    assert!(b.dir.path().join("var/lib/axiom/aio-core-down").is_file());
    // Fifteen minutes later, with no maintenance in between, it alerts at once.
    let later = checks::collect(&context(&b, NOW + 900, false));
    assert_eq!(
        detail(&later, "container:nextcloud-aio-apache"),
        "the container is not running (for 15 minutes)"
    );
    assert_eq!(
        find(&later, "container:nextcloud-aio-apache").threshold,
        Some(1)
    );
    // Running again: the clock is reset.
    b.runner.route(
        "docker ps --format {{.Names}}",
        crate::exec::Output::exited(
            0,
            "caddy\nnextcloud-aio-mastercontainer\nnextcloud-aio-apache\nnextcloud-aio-nextcloud\nnextcloud-aio-database\n",
            "",
        ),
    );
    let healed = checks::collect(&context(&b, NOW + 1000, false));
    assert!(find(&healed, "container:nextcloud-aio-apache").ok);
    assert!(!b.dir.path().join("var/lib/axiom/aio-core-down").exists());
}

#[test]
fn inspect_states_restarting_unhealthy_and_stopped() {
    let b = server();
    let inspect = "/a|restarting|none|always\n/b|running|unhealthy|always\n/c|exited|none|unless-stopped\n/d|exited|none|no\n/e|paused|none|no\n/f|weird|none|no\n/nextcloud-aio-memories|exited|none|always\n";
    b.route("docker ps -aq", "1\n2\n3\n4\n5\n6\n7\n8\n");
    b.route(
        "docker inspect --format {{.Name}}|{{.State.Status}}|{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}|{{.HostConfig.RestartPolicy.Name}} 1 2 3 4 5 6 7 8",
        inspect,
    );
    let results = run_checks(&b, false);
    assert_eq!(detail(&results, "container:a"), "restart loop");
    assert_eq!(
        detail(&results, "container:b"),
        "running, but its health check reports unhealthy"
    );
    assert_eq!(detail(&results, "container:c"), "stopped (exited)");
    assert!(
        results.iter().all(|r| r.key != "container:d"),
        "no restart policy: not monitored"
    );
    assert_eq!(detail(&results, "container:e"), "paused");
    assert_eq!(
        detail(&results, "container:f"),
        "unexpected container state: weird"
    );
    assert!(
        results
            .iter()
            .all(|r| r.key != "container:nextcloud-aio-memories")
    );
    assert_eq!(
        detail(&results, "docker:container-details"),
        "Docker returned details for 7 of 8 containers"
    );
}

#[test]
fn stack_without_running_service_fails() {
    let b = server();
    b.runner.route(
        "docker compose -f /opt/docker/mariadb/compose.yml ps --services --status running",
        crate::exec::Output::exited(0, "", ""),
    );
    let results = run_checks(&b, false);
    assert_eq!(
        detail(&results, "stack:mariadb"),
        "no service of this managed stack is running"
    );
}

#[test]
fn storage_problems() {
    let b = server();
    let raid = format!("{}/mnt/data-raid", b.dir.path().display());
    b.runner.route(
        &format!("findmnt -rno OPTIONS --target {raid}"),
        crate::exec::Output::exited(0, "ro,noatime\n", ""),
    );
    b.runner.route(
        &format!("df -P {raid}"),
        crate::exec::Output::exited(
            0,
            "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/md0 100 95 5 95% /x\n",
            "",
        ),
    );
    let results = run_checks(&b, false);
    assert_eq!(
        detail(&results, "mount:/mnt/data-raid"),
        "mounted read-only (I/O error?)"
    );
    assert_eq!(
        detail(&results, "disk:/mnt/data-raid"),
        "95% used (limit 90%)"
    );
    assert_eq!(find(&results, "disk:/mnt/data-raid").threshold, Some(1));
}

#[test]
fn resources_load_and_memory() {
    let b = server();
    b.write("proc/loadavg", "9.00 9.00 9.50 1/100 1\n");
    b.write("proc/meminfo", "MemAvailable:  102400 kB\n");
    let results = run_checks(&b, false);
    assert_eq!(
        detail(&results, "res:load"),
        "15 minute load 9.50 on 4 cores, only 100 MB of memory available"
    );
    assert_eq!(
        detail(&results, "res:memory"),
        "only 100 MB of memory are available"
    );
}

#[test]
fn http_and_tls_problems() {
    let b = server();
    let url = "https://cloud.example.org/status.php";
    let prefix = "curl --silent --max-time 10 --connect-timeout 5 --retry 1 --retry-delay 3 --user-agent axiom-monitor --write-out \n%{http_code}";
    b.runner.route(
        &format!("{prefix} {url}"),
        crate::exec::Output::exited(0, "{\"maintenance\":true}\n200", ""),
    );
    b.runner.route(
        &format!("{prefix} https://matrix.example.org/_matrix/client/versions"),
        crate::exec::Output::exited(0, "x\n503", ""),
    );
    b.runner.route(
        &format!("{prefix} https://matrix-auth.example.org/.well-known/openid-configuration"),
        crate::exec::Output::exited(7, "", ""),
    );
    b.runner.route(
        "openssl x509 -noout -enddate",
        crate::exec::Output::exited(0, "notAfter=Dec 20 06:04:16 2026 GMT\n", ""),
    );
    let results = run_checks(&b, false);
    assert_eq!(
        detail(&results, "http:Nextcloud"),
        "Nextcloud: the response does not contain the expected content"
    );
    assert_eq!(
        detail(&results, "http:Matrix"),
        "Matrix: HTTP 503 (expected: 200)"
    );
    assert_eq!(
        detail(&results, "http:Matrix-Auth"),
        "Matrix-Auth: connection refused"
    );
    assert_eq!(
        detail(&results, "tls:cloud.example.org"),
        "the certificate expires in 9 days"
    );
}

#[test]
fn an_endpoint_without_codes_says_what_was_expected() {
    let b = server();
    let file = crate::lists::config_file(&b.paths);
    let old = std::fs::read_to_string(&file).unwrap_or_default();
    let more = "\n[healthcheck]\nurls = [\"https://vault.example/alive\"]\n";
    b.write("etc/axiom/config.toml", &(old + more));
    b.runner.route(
        "curl --silent --max-time 10 --connect-timeout 5 --retry 1 --retry-delay 3 --user-agent axiom-monitor --write-out \n%{http_code} https://vault.example/alive",
        crate::exec::Output::exited(0, "x\n500", ""),
    );
    assert_eq!(
        detail(&run_checks(&b, false), "http:vault.example"),
        "vault.example: HTTP 500 (expected: below 400)"
    );
}

#[test]
fn unreadable_certificate_uses_the_default_threshold() {
    let b = server();
    b.runner.route(
        "openssl x509 -noout -enddate",
        crate::exec::Output::exited(1, "", "unable to load"),
    );
    let results = run_checks(&b, false);
    let r = find(&results, "tls:cloud.example.org");
    assert_eq!(r.detail, "the certificate cannot be read");
    assert_eq!(r.threshold, None);
}

#[test]
fn backup_markers_old_or_failed() {
    let b = server();
    b.write(
        "var/lib/axiom/last-nightly",
        "format=1\nfinished_at=1796700000\nstatus=ok\n",
    );
    b.write(
        "var/lib/axiom/last-successful-backup",
        "format=1\ntimestamp=1796700000\n",
    );
    b.write(
        "var/lib/axiom/last-successful-aio-backup",
        "format=1\ntimestamp=9999999999\n",
    );
    let results = run_checks(&b, false);
    assert_eq!(
        detail(&results, "run:missed"),
        "no successful nightly run for 55 h (limit 26 h)"
    );
    assert_eq!(
        detail(&results, "backup:manual-borg"),
        "no confirmed local backup for 55 h"
    );
    assert_eq!(
        detail(&results, "backup:aio-borg"),
        "the AIO backup marker is dated in the future"
    );
    b.write(
        "var/lib/axiom/last-nightly",
        "format=1\nfinished_at=1796868971\nstatus=failed\n",
    );
    let results = run_checks(&b, false);
    assert_eq!(
        detail(&results, "run:missed"),
        "the last nightly run ended with status failed 8 h ago; no successful run since"
    );
}

#[test]
fn a_pause_silences_what_is_old_because_of_it_and_nothing_else() {
    let b = server();
    let old = "format=1\nfinished_at=1796700000\nstatus=ok\n";
    b.write("var/lib/axiom/last-nightly", old);
    b.write(
        "var/lib/axiom/last-successful-backup",
        "format=1\ntimestamp=1796700000\n",
    );
    b.write(
        "var/lib/axiom/last-successful-aio-backup",
        "format=1\ntimestamp=1796700000\n",
    );
    let state = |until: i64, since: &str| {
        b.write(
            "var/lib/axiom/schedule-state",
            &format!(
                "format=1\nnightly|2026-12-09T03:00|1796700000|paused|{until}|{since}|import\n"
            ),
        );
    };
    // Paused: the old run, backups and a missed slot are no alarm.
    state(999_999_999_999, "1796600000");
    let results = run_checks(&b, false);
    for key in ["run:missed", "backup:manual-borg", "backup:aio-borg"] {
        assert!(find(&results, key).ok, "{key}");
    }
    // A failed run is still a failure.
    b.write(
        "var/lib/axiom/last-nightly",
        "format=1\nfinished_at=1796700000\nstatus=failed\n",
    );
    assert!(detail(&run_checks(&b, false), "run:missed").contains("status failed"));
    b.write("var/lib/axiom/last-nightly", old);
    // Just resumed: the next regular run is awaited, counted from the end of the pause.
    state(NOW - 3600, "1796600000");
    assert!(find(&run_checks(&b, false), "run:missed").ok);
    // Long after the pause the old record is an alarm again.
    state(NOW - 30 * 3600, "1796600000");
    assert!(detail(&run_checks(&b, false), "run:missed").contains("no successful nightly run"));
}

#[test]
fn a_full_repository_check_is_no_age_for_the_backups() {
    // V-150: the days a data verification holds the repository are not a
    // reason to alarm, neither during it nor just after it.
    let b = server();
    let old = "format=1\nfinished_at=1796700000\nstatus=ok\n";
    b.write("var/lib/axiom/last-nightly", old);
    b.write(
        "var/lib/axiom/last-successful-backup",
        "format=1\ntimestamp=1796700000\n",
    );
    b.write(
        "var/lib/axiom/last-successful-aio-backup",
        "format=1\ntimestamp=1796700000\n",
    );
    let pid = std::process::id();
    b.write(&format!("proc/{pid}/stat"), "x");
    b.write(
        "run/axiom/borg-full-check",
        &format!("pid={pid}\nstarted=1796600000\nexpected_end=1797000000\n"),
    );
    let results = run_checks(&b, false);
    for key in ["run:missed", "backup:manual-borg", "backup:aio-borg"] {
        assert!(find(&results, key).ok, "during: {key}");
    }
    std::fs::remove_file(b.dir.path().join("run/axiom/borg-full-check")).unwrap();
    b.write(
        "var/lib/axiom/borg-hold-end",
        &format!("ended={}\n", NOW - 600),
    );
    let results = run_checks(&b, false);
    for key in ["run:missed", "backup:manual-borg", "backup:aio-borg"] {
        assert!(find(&results, key).ok, "ten minutes after: {key}");
    }
    b.write(
        "var/lib/axiom/borg-hold-end",
        &format!("ended={}\n", NOW - 100 * 3600),
    );
    assert!(!find(&run_checks(&b, false), "run:missed").ok, "long after");
}

#[test]
fn reboot_pending_with_marker_still_present() {
    let b = server();
    b.write(
        "var/lib/axiom/last-nightly",
        "format=1\nfinished_at=1796890000\nstatus=reboot-pending\n",
    );
    b.write("var/lib/axiom/planned-reboot", "x\n");
    let results = run_checks(&b, false);
    assert!(
        detail(&results, "run:missed")
            .starts_with("the nightly run requested a reboot 151 min ago")
    );
}

#[test]
fn borg_check_and_offsite_problems() {
    let b = server();
    b.write(
        "var/lib/axiom/borg-check-aio-borg",
        "status=failed\nfinished_at=1796890000\n",
    );
    b.write("var/lib/axiom/last-offsite-pull", "served_at=1796000000\n");
    let results = run_checks(&b, false);
    assert!(
        detail(&results, "borgcheck:aio-borg")
            .starts_with("the last repository check failed 2 h ago")
    );
    assert!(
        detail(&results, "offsite:pull")
            .starts_with("the Pi has not pulled for 249 h (limit 72 h)")
    );
}

#[test]
fn tick_problems_and_missing_status() {
    let b = server();
    b.write(
        "run/axiom/tick-status",
        "format=1\nlast_tick=1796898000\nstate=overrun\noverrun=a tick took 75 s (limit 20 s)\n",
    );
    b.write(
        "var/lib/axiom/schedule-state",
        "format=1\nnightly|2026-12-10T03:00|1796868001|missed|\nborg-check|2026-12-10T11:38|1796899081|started|\n",
    );
    let results = run_checks(&b, false);
    assert_eq!(
        detail(&results, "tick:heartbeat"),
        "the tick last ran 18 min ago (axiom-tick.timer stopped or disabled?)"
    );
    assert_eq!(
        detail(&results, "tick:state"),
        "a tick took 75 s (limit 20 s)"
    );
    assert!(
        detail(&results, "schedule:nightly")
            .starts_with("the slot 2026-12-10T03:00 of nightly was missed")
    );
    assert!(find(&results, "schedule:borg-check").ok);
    assert!(results.iter().all(|r| !r.key.starts_with("script:")));
    // V-304: a script that should run and cannot.
    b.write("opt/scripts/bad.sh", "# axiom: time=x\n");
    b.write("opt/scripts/my_lib.sh", "true\n");
    b.write("var/lib/axiom/script-state-gone", "format=1\nstatus=ok\n");
    let results = run_checks(&b, false);
    assert!(detail(&results, "script:bad").contains("bad '# axiom:' line"));
    assert!(detail(&results, "script:gone").contains("is gone"));
    assert!(results.iter().all(|r| r.key != "script:my_lib"));
    std::fs::remove_file(b.dir.path().join("run/axiom/tick-status")).unwrap();
    let results = run_checks(&b, false);
    assert!(detail(&results, "tick:heartbeat").starts_with("the tick has not run since the boot"));
}

/// The incident of 2026-12-27: started by the schedule, never run.
#[test]
fn a_start_that_no_job_answered_is_reported_with_the_cron_line() {
    let b = server();
    let note = |age: i64| b.write("run/axiom/unanswered-nightly", &format!("{}\n", NOW - age));
    b.write(
        "var/log/axiom/cron.log",
        "Failed to start transient scope unit: Unit axiom-job-nightly.scope was already loaded.\n\n",
    );
    note(60);
    assert!(find(&run_checks(&b, false), "unanswered:nightly").ok);
    note(900);
    let results = run_checks(&b, false);
    let detail = detail(&results, "unanswered:nightly");
    assert!(
        detail.starts_with("the tick started nightly at "),
        "{detail}"
    );
    assert!(detail.ends_with("was already loaded."), "{detail}");
}

#[test]
fn run_marker_stale_and_active() {
    let b = server();
    let marker = |status: &str, pid: u32, started: i64| {
        format!(
            "format = 1\nrun_id = \"r\"\nboot_id = \"unknown\"\npid = {pid}\nstarted_at = {started}\nphase = \"backup\"\nstatus = \"{status}\"\n"
        )
    };
    b.write(
        "var/lib/axiom/active-run",
        &marker("incomplete", 1, NOW - 100),
    );
    let results = run_checks(&b, false);
    // Fresh stale marker: recovery gets time (the file time is "now").
    assert!(find(&results, "run:unfinished").ok);
    // An active run beyond the limit.
    b.write("proc/4242/stat", "x");
    b.write(
        "var/lib/axiom/active-run",
        &marker("running", 4242, NOW - 50_000),
    );
    let results = run_checks(&b, false);
    assert!(find(&results, "run:unfinished").ok);
    assert!(
        detail(&results, "run:duration")
            .starts_with("a run has been active for 833 min (usual: 720 min at most;")
    );
}

#[test]
fn tick_started_monitor_reports_the_missing_cron_line() {
    let b = server();
    let results = run_checks(&b, true);
    assert!(detail(&results, "monitor:timer").starts_with("no monitor run for 30 minutes"));
}

#[test]
fn invalid_monitor_list_is_reported_with_threshold_one() {
    let b = server();
    b.write("etc/axiom/config.toml", "[monitor]\nbogus = 1\n");
    let results = run_checks(&b, false);
    let r = find(&results, "monitor:list");
    assert_eq!(r.threshold, Some(1));
    assert!(
        r.detail
            .ends_with("config.toml: monitor.bogus: unknown key")
    );
}
