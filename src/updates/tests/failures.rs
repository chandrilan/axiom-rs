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
