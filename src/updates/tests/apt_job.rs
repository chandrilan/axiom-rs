use super::*;

const PI_PLAN: &str = "Inst libcamera0.8 (0.8.0 Pi:stable [arm64]) []\nRemv libcamera0.7 [0.7.2] [libcamera-ipa:arm64 ]\nInst libcamera-ipa [0.7.2] (0.8.0 Pi:stable [arm64])\n1 upgraded, 1 newly installed, 1 to remove and 0 not upgraded.\n";
const FREE: &str =
    "apt-get -y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold dist-upgrade";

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
