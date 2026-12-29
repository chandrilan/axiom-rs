use super::*;

const PS: &str = "docker compose -f /srv/a/compose.yml ps --services --status running --status restarting --status paused";

fn rig(plan: &str) -> Rig {
    let rig = Rig::new();
    rig.bench.without_aio();
    simulate(&rig.bench.runner, plan);
    answer(&rig.bench.runner, DIST, 0, "done\n");
    answer(&rig.bench.runner, "apt-get -y autoremove", 0, "");
    answer(&rig.bench.runner, "apt-get clean", 0, "");
    answer(&rig.bench.runner, "docker info", 0, "Server: ...\n");
    answer(&rig.bench.runner, "docker ps --format {{.Names}}", 0, "");
    answer(&rig.bench.runner, PS, 0, "");
    rig
}

fn no_aio_call(rig: &Rig) {
    let calls = rig.calls();
    assert!(
        !calls.iter().any(|c| c.contains("nextcloud-aio")),
        "{calls:?}"
    );
}

#[test]
fn a_plan_with_docker_needs_only_the_local_backup_of_today() {
    let rig = rig(DOCKER);
    rig.run().unwrap();
    let (_, title, text) = rig.sent().pop().unwrap();
    assert_eq!(title, "AXIOM updates deferred");
    assert!(
        text.contains("need a confirmed backup from today") && !text.contains("AIO"),
        "{text}"
    );
    assert!(!rig.calls().iter().any(|c| c == DIST));

    rig.bench.write(
        "var/lib/axiom/last-successful-backup",
        &format!("format=1\ntimestamp={}\n", NOW - 100),
    );
    rig.run().unwrap();
    assert!(rig.calls().iter().any(|c| c == DIST));
    let (level, title, text) = rig.sent().pop().unwrap();
    assert_eq!(
        (level, title.as_str()),
        (Level::Info, "AXIOM Docker updates completed")
    );
    assert!(!text.contains("AIO"), "{text}");
    assert!(!rig.marker_exists());
    no_aio_call(&rig);
}

#[test]
fn an_ordinary_plan_is_installed_without_a_word_about_aio() {
    let rig = rig(ONE);
    rig.run().unwrap();
    let sent = rig.sent();
    assert!(
        sent.iter().all(|(level, title, text)| !level.is_alert()
            && !title.contains("AIO")
            && !text.contains("AIO")),
        "{sent:?}"
    );
    no_aio_call(&rig);
}

#[test]
fn the_aio_backup_command_refuses() {
    let rig = rig(NONE);
    let env = rig.env(rig.bench.runner.as_ref());
    let clock = || NOW;
    let sleep = |_: Duration| {};
    let has_tool = |_: &str| false;
    let mut updates = Updates::new(
        &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
    );
    let failure = updates.aio_backup_run(&rig.maintenance).unwrap_err();
    assert!(failure.safe);
    assert_eq!(failure.error.message(), crate::aio::SWITCHED_OFF);
    assert!(!rig.marker_exists());
    assert!(rig.calls().is_empty());
}
