//! Version findings.

use super::*;

#[test]
fn versions_report_what_each_scheme_asks_for_and_ignore_pre_releases() {
    let b = versions_server();
    let results = run_checks(&b, false);
    assert!(find(&results, "versions:files").ok);
    let immich = detail(&results, "versions:immich:update");
    assert!(immich.contains("3.0.0 is out (running 2.4.1"), "{immich}");
    assert!(immich.contains("releases/tag/v3.0.0"), "{immich}");
    // The release candidate is not "newest": 1.121.0 is.
    let synapse = detail(&results, "versions:synapse:update");
    assert!(
        synapse.contains("1.121.0 is out (running 1.120.2"),
        "{synapse}"
    );
    // Postgres 17 to 18 would be major, but the server runs 17 and 18 exists: reported.
    assert!(!find(&results, "versions:postgres:update").ok);
    assert!(find(&results, "versions:postgres:fetch").ok);
    // Nothing is fetched twice within a day.
    let fetches = |b: &Bench| {
        b.runner
            .calls()
            .iter()
            .filter(|c| {
                c.program == "curl"
                    && ["releases", "hub.docker.com"]
                        .iter()
                        .any(|w| c.display().contains(w))
            })
            .count()
    };
    let before = fetches(&b);
    assert_eq!(before, 4);
    run_checks(&b, false);
    assert_eq!(fetches(&b), before);
}

#[test]
fn versions_are_quiet_when_nothing_new_matches_and_silent_when_a_fetch_fails() {
    let b = versions_server();
    // Same major, same minor: nothing to report for these schemes.
    b.runner.route(
        "docker inspect --type container --format {{.Config.Image}} immich_server",
        crate::exec::Output::exited(0, "ghcr.io/immich-app/immich-server:v3.1.0\n", ""),
    );
    b.runner.route(
        "docker inspect --type container --format {{.Config.Image}} synapse",
        crate::exec::Output::exited(0, "ghcr.io/element-hq/synapse:v1.121.4\n", ""),
    );
    b.runner.route(
        "docker inspect --type container --format {{.Config.Image}} db",
        crate::exec::Output::exited(0, "postgres:18.1\n", ""),
    );
    let results = run_checks(&b, false);
    assert!(find(&results, "versions:immich:update").ok);
    assert!(find(&results, "versions:synapse:update").ok);
    assert!(find(&results, "versions:postgres:update").ok);
    // Fails for a day: silent. After three weeks without success: a finding.
    let c = context(&b, NOW + 2 * 86_400, false);
    b.runner.route_error(
        "curl -fsSL --retry 2 --retry-delay 5 --retry-connrefused --max-time 30 --max-filesize 1048576 -o /dev/null -w %{url_effective} https://github.com/immich-app/immich/releases/latest",
        "no network",
    );
    let results = checks::collect(&c);
    assert!(find(&results, "versions:immich:fetch").ok);
    let c = context(&b, NOW + 23 * 86_400, false);
    let results = checks::collect(&c);
    assert!(
        detail(&results, "versions:immich:fetch").contains("for three weeks"),
        "{results:#?}"
    );
}

#[test]
fn a_broken_versions_file_is_one_finding_and_the_rest_keeps_working() {
    let b = versions_server();
    b.write(
        "etc/axiom/versions.d/bad.toml",
        "[[component]]\nnotify = \"often\"\n",
    );
    let results = run_checks(&b, false);
    assert!(detail(&results, "versions:files").contains("bad.toml"));
    assert!(!find(&results, "versions:immich:update").ok);
}

#[test]
fn version_findings_go_out_on_their_own_and_do_not_mix_with_alarms() {
    use crate::notify::Level;
    let settings = Settings::default();
    let bench = Bench::new();
    let zone = berlin();
    let mut store = Store::default();
    let results = [
        CheckResult::fail_now("disk:/", "95% used"),
        CheckResult::fail_now(
            "versions:immich:update",
            "Immich: 3.0.0 is out (running 2.4.1)",
        ),
        CheckResult::fail_now("versions:synapse:update", "Synapse: 1.121.0 is out"),
    ];
    let eval = store.evaluate(&results, &settings, NOW, &redact);
    let reporter = |now| Reporter {
        paths: &bench.paths,
        notify: &bench.notify,
        logger: &bench.logger,
        hostname: "srv",
        zone: &zone,
        now,
    };
    reporter(NOW).report(&mut store, &eval);
    let sent = bench.notify.sent();
    assert_eq!(sent.len(), 2, "{sent:#?}");
    let alarm = sent.iter().find(|m| m.0.is_alert()).unwrap();
    assert!(!alarm.2.contains("Immich"), "{}", alarm.2);
    let versions = sent.iter().find(|m| m.0 == Level::Versions).unwrap();
    assert!(
        versions.2.contains("Immich") && versions.2.contains("Synapse"),
        "{}",
        versions.2
    );
    assert!(!versions.2.contains("disk"), "{}", versions.2);
    assert_eq!(versions.1, "Versions: immich update, synapse update");
    assert!(versions.2.contains("\nVersions:\n"), "{}", versions.2);
    // V-320: an installed update needs no all-clear.
    let eval = store.evaluate(
        &[CheckResult::ok("versions:immich:update")],
        &settings,
        NOW + 600,
        &redact,
    );
    reporter(NOW + 600).report(&mut store, &eval);
    assert_eq!(bench.notify.sent().len(), 2);
    assert!(!store.entries().contains_key("versions:immich:update"));
}
