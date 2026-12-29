use super::*;

fn inspect(rig: &Rig, version: &str) {
    answer(
        &rig.bench.runner,
        "docker inspect --type container --format {{index .Config.Labels \"org.opencontainers.image.version\"}} authelia",
        0,
        &format!("{version}\n"),
    );
}

fn hints(rig: &mut Rig) -> String {
    let file = rig.bench.dir.path().join("facts");
    std::fs::create_dir_all(rig.bench.paths.state_dir()).unwrap();
    std::fs::write(&file, "").unwrap();
    rig.facts = Facts::at(file);
    let env = rig.env(rig.bench.runner.as_ref());
    let clock = || NOW;
    let sleep = |_: Duration| {};
    let has_tool = |_: &str| false;
    let updates = Updates::new(
        &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
    );
    updates.version_hints();
    rig.facts.read()
}

#[test]
fn the_first_night_only_records_and_a_jump_is_told_once() {
    let mut rig = Rig::new();
    crate::versions::install_examples(&rig.bench.paths).unwrap();
    rig.bench.write("etc/os-release", "VERSION_ID=\"13\"\n");
    inspect(&rig, "4.39.1");
    assert_eq!(hints(&mut rig), "");

    // A patch update is silent; a minor jump gives one hint.
    rig.bench.runner = Bench::new().runner;
    inspect(&rig, "4.40.0");
    let text = hints(&mut rig);
    assert!(
        text.contains(
            "version_hint\tAuthelia 4.39.1 → 4.40.0 (minor jump; 'axiom versions notes authelia')"
        ),
        "{text}"
    );
    assert_eq!(hints(&mut rig), "");

    // Debian is watched for major versions only.
    rig.bench.write("etc/os-release", "VERSION_ID=\"14\"\n");
    let text = hints(&mut rig);
    assert!(
        text.contains("Debian 13 → 14 (major jump; 'axiom versions notes debian')"),
        "{text}"
    );
    // The monitor's own record keeps what the night knows.
    let state = rig.bench.read("var/lib/axiom/versions-installed");
    assert!(state.contains("night.authelia=4.40.0\n"), "{state}");
}
