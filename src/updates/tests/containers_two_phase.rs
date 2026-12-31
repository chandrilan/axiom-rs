use super::*;

const FILE: &str = "/srv/a/compose.yml";
const PS_ALL: &str = "docker ps -a --format {{.Names}}|{{.State}}|{{.Status}}|{{.Label \"com.docker.compose.project.config_files\"}}";
const INSPECT: &str = "docker inspect --format {{.Name}}|{{.Config.Image}}|{{.Image}}|{{index .Config.Labels \"com.docker.compose.project.config_files\"}}|{{index .Config.Labels \"com.docker.compose.service\"}}|{{index .Config.Labels \"com.docker.compose.project\"}}|{{index .Config.Labels \"org.opencontainers.image.version\"}} web";

fn old() -> String {
    format!("sha256:{}", "a".repeat(64))
}

fn new() -> String {
    format!("sha256:{}", "b".repeat(64))
}

fn pending(rig: &Rig, pulled: i64) {
    rig.bench.write(
        "var/lib/axiom/image-pending.tsv",
        &format!(
            "# pulled {pulled}\nweb\timg:1\t{}\t{FILE}\tweb\tproj\n",
            old()
        ),
    );
}

fn pulled_rig(rig: &Rig) {
    let r = &rig.bench.runner;
    answer(r, "docker ps --format {{.Names}}", 0, "web\n");
    answer(
        r,
        INSPECT,
        0,
        &format!("/web|img:1|{}|{FILE}|web|proj\n", old()),
    );
    answer(
        r,
        &format!("docker tag {} axiom-rollback/web:candidate", old()),
        0,
        "",
    );
}

fn pull_result(rig: &Rig) -> Result<(), String> {
    let env = rig.env(rig.bench.runner.as_ref());
    containers::pull(&env, &rig.lists, NOW, &|_| {})
}

fn stage(rig: &mut Rig) -> Result<(), RunFailure> {
    let file = rig.bench.dir.path().join("facts");
    std::fs::create_dir_all(rig.bench.paths.state_dir()).unwrap();
    std::fs::write(&file, "").unwrap();
    rig.facts = Facts::at(file);
    if !rig.bench.paths.backup_success_file().exists() {
        rig.bench.write(
            "var/lib/axiom/last-successful-backup",
            &format!("format=1\ntimestamp={NOW}\nhostname=h\nrun_id=r\n"),
        );
    }
    let env = rig.env(rig.bench.runner.as_ref());
    let clock = || NOW;
    let sleep = |_: Duration| {};
    let has_tool = |_: &str| false;
    let mut updates = Updates::new(
        &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
    );
    updates.container_stage()
}

#[test]
fn a_successful_pull_records_the_images_for_the_restart() {
    let mut rig = Rig::new();
    rig.lists.compose = vec![FILE.to_owned()];
    pulled_rig(&rig);
    answer(
        &rig.bench.runner,
        &format!("docker compose -f {FILE} pull --ignore-buildable"),
        0,
        "",
    );
    pull_result(&rig).unwrap();
    let record = rig.bench.read("var/lib/axiom/image-pending.tsv");
    assert!(
        record.starts_with(&format!("# pulled {NOW}\nweb\timg:1\t")),
        "{record}"
    );
    assert!(!rig.calls().iter().any(|c| c.contains(" up ")));
}

#[test]
fn a_failed_pull_ends_the_phase_and_keeps_the_rollback_images() {
    let mut rig = Rig::new();
    rig.lists.compose = vec![FILE.to_owned()];
    pulled_rig(&rig);
    // A record of an earlier night must not survive a failed pull.
    pending(&rig, NOW - 100);
    answer(
        &rig.bench.runner,
        &format!("docker compose -f {FILE} pull --ignore-buildable"),
        1,
        "",
    );
    let error = pull_result(&rig).unwrap_err();
    assert!(
        error.contains("docker compose pull failed for a (exit status 1)"),
        "{error}"
    );
    assert!(!rig.bench.paths.image_pending_file().exists());
    assert!(
        !rig.calls()
            .iter()
            .any(|c| c.contains("rmi") && c.contains(":previous"))
    );
}

/// 2026-12-21: `henrygd/beszel` answered "unauthorized" for a moment and
/// one project stopped the container updates of all (V-220, V-221).
const HUB_REFUSED: &str = "Image henrygd/beszel:latest Error unauthorized: authentication required\nError response from daemon: unauthorized: authentication required\n";

#[test]
fn a_hub_hiccup_is_tried_once_more_after_a_minute() {
    let mut rig = Rig::new();
    rig.lists.compose = vec![FILE.to_owned()];
    pulled_rig(&rig);
    rig.bench.runner.route(
        &format!("docker compose -f {FILE} pull --ignore-buildable"),
        crate::exec::Output::exited(1, "", HUB_REFUSED),
    );
    let slept = std::cell::RefCell::new(Vec::new());
    let env = rig.env(rig.bench.runner.as_ref());
    let error =
        containers::pull(&env, &rig.lists, NOW, &|p| slept.borrow_mut().push(p)).unwrap_err();
    assert_eq!(*slept.borrow(), [Duration::from_mins(1)]);
    let pulls = rig
        .calls()
        .iter()
        .filter(|c| c.contains(" pull --ignore-buildable"))
        .count();
    assert_eq!(pulls, 2);
    assert!(
        error.contains("a (unauthorized: authentication required)"),
        "{error}"
    );
}

#[test]
fn one_project_that_cannot_be_pulled_does_not_stop_the_others() {
    const OTHER: &str = "/srv/b/compose.yml";
    let mut rig = Rig::new();
    rig.lists.compose = vec![FILE.to_owned(), OTHER.to_owned()];
    pulled_rig(&rig);
    rig.bench.runner.route(
        &format!("docker compose -f {FILE} pull --ignore-buildable"),
        crate::exec::Output::exited(1, "", "Error response from daemon: pull access denied"),
    );
    answer(
        &rig.bench.runner,
        &format!("docker compose -f {OTHER} pull --ignore-buildable"),
        0,
        "",
    );
    pull_result(&rig).unwrap();
    assert!(rig.bench.paths.image_pending_file().exists());
}

/// 2026-12-18: the update stage of the night failed at the AIO check
/// after the backup had restarted the containers with the pulled
/// images. The next pull must find, name and keep them before the record
/// of the pull goes.
#[test]
fn a_night_that_did_not_finish_is_reported_by_the_next_pull() {
    let mut rig = Rig::new();
    rig.lists.compose = vec![FILE.to_owned()];
    pending(&rig, NOW - 24 * 3600);
    let r = &rig.bench.runner;
    answer(r, "docker ps --format {{.Names}}", 0, "web\n");
    answer(
        r,
        INSPECT,
        0,
        &format!("/web|img:1|{}|{FILE}|web|proj|v1.1.0\n", new()),
    );
    answer(
        r,
        &format!("docker tag {} axiom-rollback/web:previous", old()),
        0,
        "",
    );
    answer(r, "docker rmi axiom-rollback/web:candidate", 0, "");
    answer(
        r,
        &format!("docker tag {} axiom-rollback/web:candidate", new()),
        0,
        "",
    );
    answer(
        r,
        &format!("docker compose -f {FILE} pull --ignore-buildable"),
        1,
        "",
    );
    assert!(pull_result(&rig).is_err());
    assert!(
        rig.calls()
            .iter()
            .any(|c| c == &format!("docker tag {} axiom-rollback/web:previous", old())),
        "{:?}",
        rig.calls()
    );
    assert!(
        rig.titles()
            .contains(&"AXIOM found containers updated after an unfinished night".to_owned())
    );
    let query = crate::history::Query {
        kind: Some("ctu".to_owned()),
        since: None,
        until: None,
    };
    let events = rig.bench.history.events(&query).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].data["n"], "web");
    assert_eq!(events[0].data["nv"], "v1.1.0");
    assert!(
        rig.bench
            .read("var/lib/axiom/image-rollback.tsv")
            .starts_with("web\t")
    );
}

#[test]
fn a_running_project_outside_the_list_is_pulled_too() {
    let mut rig = Rig::new();
    rig.lists.compose = vec![FILE.to_owned()];
    pulled_rig(&rig);
    let other = rig.bench.write("opt/caddy/compose.yml", "");
    let other = other.display().to_string();
    answer(
        &rig.bench.runner,
        &format!("docker ps --format {}", containers::PROJECT_FORMAT),
        0,
        &format!("caddy|{other}|caddy\nweb|{FILE}|web\n"),
    );
    for call in [
        format!("docker compose -f {FILE} pull --ignore-buildable"),
        format!("docker compose -f {other} pull --ignore-buildable caddy"),
    ] {
        answer(&rig.bench.runner, &call, 0, "");
    }
    pull_result(&rig).unwrap();
    let calls = rig.calls();
    assert!(
        calls
            .iter()
            .any(|c| c.contains(&format!("-f {other} pull --ignore-buildable caddy"))),
        "{calls:?}"
    );
}

#[test]
fn excluded_projects_are_not_pulled() {
    let mut rig = Rig::new();
    rig.lists.compose = vec![FILE.to_owned()];
    rig.lists.excluded = vec![FILE.to_owned()];
    pull_result(&rig).unwrap();
    assert!(
        !rig.calls().iter().any(|c| c.contains(" pull")),
        "{:?}",
        rig.calls()
    );
}

#[test]
fn without_a_pending_pull_nothing_restarts() {
    let mut rig = Rig::new();
    rig.lists.compose = vec![FILE.to_owned()];
    stage(&mut rig).unwrap();
    assert!(rig.calls().is_empty());
    // A record of an earlier night is dropped.
    pending(&rig, NOW - 31 * 3600);
    stage(&mut rig).unwrap();
    assert!(rig.calls().is_empty());
    assert!(!rig.bench.paths.image_pending_file().exists());
}

#[test]
fn a_healthy_restart_keeps_the_old_image_and_reports_the_update() {
    let mut rig = Rig::new();
    rig.lists.compose = vec![FILE.to_owned()];
    pending(&rig, NOW - 3600);
    let record = rig.bench.read("var/lib/axiom/image-pending.tsv");
    rig.bench.write(
        "var/lib/axiom/image-pending.tsv",
        &record.replace("\tproj\n", "\tproj\tv1.0.0\n"),
    );
    let r = &rig.bench.runner;
    answer(r, &format!("docker compose -f {FILE} up -d"), 0, "");
    answer(
        r,
        PS_ALL,
        0,
        &format!("web|running|Up 5 seconds (healthy)|{FILE}\n"),
    );
    answer(r, "docker ps --format {{.Names}}", 0, "web\n");
    answer(
        r,
        INSPECT,
        0,
        &format!("/web|img:1|{}|{FILE}|web|proj|v1.1.0\n", new()),
    );
    answer(
        r,
        &format!("docker tag {} axiom-rollback/web:previous", old()),
        0,
        "",
    );
    answer(r, "docker rmi axiom-rollback/web:candidate", 0, "");
    stage(&mut rig).unwrap();
    let facts = rig.facts.read();
    assert!(facts.contains("container_counts\t1|1|0|1\n"), "{facts}");
    assert!(
        facts.contains("container_update\tweb|img:1|bbbbbbbbbbbb|v1.0.0|v1.1.0||\n"),
        "{facts}"
    );
    assert!(
        rig.bench
            .read("var/lib/axiom/image-rollback.tsv")
            .starts_with("web\timg:1\t")
    );
    assert!(!rig.bench.paths.image_pending_file().exists());
}

#[test]
fn an_image_without_a_version_label_is_reported_with_its_build_dates() {
    let mut rig = Rig::new();
    rig.lists.compose = vec![FILE.to_owned()];
    pending(&rig, NOW - 3600);
    let record = rig.bench.read("var/lib/axiom/image-pending.tsv");
    rig.bench.write("var/lib/axiom/image-pending.tsv", &record);
    let r = &rig.bench.runner;
    answer(r, &format!("docker compose -f {FILE} up -d"), 0, "");
    answer(
        r,
        PS_ALL,
        0,
        &format!("web|running|Up 5 seconds (healthy)|{FILE}\n"),
    );
    answer(r, "docker ps --format {{.Names}}", 0, "web\n");
    answer(
        r,
        INSPECT,
        0,
        &format!("/web|img:1|{}|{FILE}|web|proj|\n", new()),
    );
    answer(
        r,
        &format!("docker tag {} axiom-rollback/web:previous", old()),
        0,
        "",
    );
    answer(r, "docker rmi axiom-rollback/web:candidate", 0, "");
    answer(
        r,
        &format!("docker image inspect --format {{{{.Created}}}} {}", old()),
        0,
        "2026-12-18T10:11:12.5Z\n",
    );
    answer(
        r,
        &format!("docker image inspect --format {{{{.Created}}}} {}", new()),
        0,
        "2026-12-20T03:00:00Z\n",
    );
    stage(&mut rig).unwrap();
    let facts = rig.facts.read();
    assert!(facts.contains("container_counts\t1|1|0|1\n"), "{facts}");
    assert!(
        facts.contains("container_update\tweb|img:1|bbbbbbbbbbbb|||2026-12-18|2026-12-20\n"),
        "{facts}"
    );
    assert!(
        rig.bench
            .read("var/lib/axiom/image-rollback.tsv")
            .starts_with("web\timg:1\t")
    );
    assert!(!rig.bench.paths.image_pending_file().exists());
}

/// The world after the backup: `web` runs the image of tonight's pull.
/// While it is broken it hangs in a restart; the old image heals it.
fn broken_after_the_backup() -> Rig {
    let mut rig = Rig::new();
    rig.lists.compose = vec![FILE.to_owned()];
    pending(&rig, NOW - 3600);
    simulate(&rig.bench.runner, NONE);
    disk(&rig.bench, 40);
    rig.bench.write(
        "var/lib/axiom/last-successful-backup",
        &format!("format=1\ntimestamp={NOW}\nhostname=h\nrun_id=r\n"),
    );
    let r = &rig.bench.runner;
    answer(r, RESTARTING, 0, "web\n");
    answer(r, "docker ps --format {{.Names}}", 0, "web\n");
    answer(
        r,
        INSPECT,
        0,
        &format!("/web|img:1|{}|{FILE}|web|proj\n", new()),
    );
    answer(
        r,
        PS_ALL,
        0,
        &format!("web|restarting|Restarting (1) 2 seconds ago|{FILE}\n"),
    );
    answer(r, &format!("docker compose -f {FILE} up -d"), 0, "");
    answer(r, "docker tag axiom-rollback/web:candidate img:1", 0, "");
    answer(r, RECREATE, 0, "");
    rig
}

const RESTARTING: &str = "docker ps --filter status=restarting --format {{.Names}}";
const RECREATE: &str = "docker compose -p proj -f /srv/a/compose.yml up -d --no-deps --force-recreate --pull never web";

/// A runner whose world is healthy once the old image runs again.
struct Healing<'a>(&'a crate::exec::RoutedRunner);
impl crate::exec::Runner for Healing<'_> {
    fn run(&self, command: &crate::exec::Command) -> crate::error::Result<crate::exec::Output> {
        let out = self.0.run(command);
        if command.display() == RECREATE {
            answer(self.0, RESTARTING, 0, "");
            answer(
                self.0,
                PS_ALL,
                0,
                &format!("web|running|Up 15 seconds|{FILE}\n"),
            );
            answer(
                self.0,
                INSPECT,
                0,
                &format!("/web|img:1|{}|{FILE}|web|proj\n", old()),
            );
        }
        out
    }
}

/// V-237: the whole run, not the stage alone. The preflight saw a
/// container that hangs in a restart and ended the night before the check
/// that puts the old image back.
#[test]
fn a_broken_new_image_is_put_back_although_the_preflight_is_red() {
    let rig = broken_after_the_backup();
    let healing = Healing(&rig.bench.runner);
    let env = rig.env(&healing);
    let clock = || NOW;
    let sleep = |_: Duration| {};
    let has_tool = |_: &str| false;
    let mut updates = Updates::new(
        &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
    );
    let failure = updates.run(&rig.maintenance).unwrap_err();
    assert!(
        failure.error.message().contains("Rolled back: web."),
        "{}",
        failure.error.message()
    );
    assert!(failure.safe, "everything is healthy again");
    assert!(
        rig.titles()
            .contains(&"AXIOM container update rolled back".to_owned())
    );
    assert!(!rig.bench.paths.image_pending_file().exists());
    assert!(
        rig.calls().iter().any(|c| c.contains("apt-get update")),
        "the apt work goes on: {:#?}",
        rig.calls()
    );
}

#[test]
fn a_red_preflight_without_a_pull_on_record_changes_nothing() {
    let rig = broken_after_the_backup();
    std::fs::remove_file(rig.bench.paths.image_pending_file()).unwrap();
    let failure = rig.run().unwrap_err();
    assert!(
        failure
            .error
            .message()
            .starts_with("Update preflight is unsafe"),
        "{}",
        failure.error.message()
    );
    assert!(!rig.calls().iter().any(|c| c.contains(" up -d")));
}

#[test]
fn the_next_pull_puts_back_what_nobody_judged() {
    // V-237: the update step of the night never ran.
    let rig = broken_after_the_backup();
    let r = &rig.bench.runner;
    answer(
        r,
        &format!("docker tag {} axiom-rollback/web:previous", old()),
        0,
        "",
    );
    answer(
        r,
        &format!("docker tag {} axiom-rollback/web:candidate", new()),
        0,
        "",
    );
    answer(
        r,
        &format!("docker compose -f {FILE} pull --ignore-buildable"),
        0,
        "",
    );
    pull_result(&rig).unwrap();
    assert!(rig.calls().iter().any(|c| c == RECREATE));
    assert!(
        rig.titles()
            .contains(&"AXIOM put back images of an unfinished night".to_owned())
    );
}

/// `INSPECT` for `names`.
fn inspect(names: &str) -> String {
    format!("{} {names}", INSPECT.strip_suffix(" web").unwrap())
}

#[test]
fn a_container_that_vanishes_does_not_cost_the_others_their_way_back() {
    // V-241: one missing name failed the whole inspect, and everything
    // was updated without a way back.
    let mut rig = Rig::new();
    rig.lists.compose = vec![FILE.to_owned()];
    pulled_rig(&rig);
    let r = &rig.bench.runner;
    let gone = "Error: No such object: gone\n";
    answer(r, &inspect("web gone"), 1, gone);
    answer(r, &inspect("gone"), 1, gone);
    let pull = format!("docker compose -f {FILE} pull --ignore-buildable");
    answer(r, &pull, 0, "");
    // Listed, but gone a moment later.
    let listing = Vanishing(r, std::cell::Cell::new(0).into());
    let env = rig.env(&listing);
    containers::pull(&env, &rig.lists, NOW, &|_| {}).unwrap();
    let record = rig.bench.read("var/lib/axiom/image-pending.tsv");
    assert!(record.contains("web\timg:1"), "{record}");
}

/// Lists `gone` once.
struct Vanishing<'a>(
    &'a crate::exec::RoutedRunner,
    std::sync::Mutex<std::cell::Cell<u32>>,
);
impl crate::exec::Runner for Vanishing<'_> {
    fn run(&self, command: &crate::exec::Command) -> crate::error::Result<crate::exec::Output> {
        if command.display() == "docker ps --format {{.Names}}" {
            let seen = self.1.lock().unwrap();
            seen.set(seen.get() + 1);
            let names = if seen.get() == 1 {
                "web\ngone\n"
            } else {
                "web\n"
            };
            answer(self.0, "docker ps --format {{.Names}}", 0, names);
        }
        self.0.run(command)
    }
}

#[test]
fn without_a_way_back_nothing_is_pulled() {
    // The image cannot be tagged: this project keeps its image.
    let mut rig = Rig::new();
    rig.lists.compose = vec![FILE.to_owned()];
    pulled_rig(&rig);
    let r = &rig.bench.runner;
    answer(
        r,
        &format!("docker tag {} axiom-rollback/web:candidate", old()),
        1,
        "",
    );
    let error = pull_result(&rig).unwrap_err();
    assert!(error.contains("could not be kept as a way back"), "{error}");
    // The container runs, but Docker does not describe it.
    let mut rig = Rig::new();
    rig.lists.compose = vec![FILE.to_owned()];
    pulled_rig(&rig);
    answer(&rig.bench.runner, INSPECT, 1, "");
    let error = pull_result(&rig).unwrap_err();
    assert!(error.contains("Without a way back"), "{error}");
    assert!(!rig.calls().iter().any(|c| c.contains(" pull ")));
}

#[test]
fn a_failed_check_puts_the_old_image_back_and_alerts() {
    let mut rig = Rig::new();
    rig.lists.compose = vec![FILE.to_owned()];
    pending(&rig, NOW - 3600);
    let r = &rig.bench.runner;
    answer(r, &format!("docker compose -f {FILE} up -d"), 0, "");
    answer(
        r,
        PS_ALL,
        0,
        &format!("web|restarting|Restarting (1) 2 seconds ago|{FILE}\n"),
    );
    answer(r, "docker ps --format {{.Names}}", 0, "web\n");
    answer(
        r,
        INSPECT,
        0,
        &format!("/web|img:1|{}|{FILE}|web|proj\n", new()),
    );
    answer(r, "docker tag axiom-rollback/web:candidate img:1", 0, "");
    answer(
        r,
        &format!(
            "docker compose -p proj -f {FILE} up -d --no-deps --force-recreate --pull never web"
        ),
        0,
        "",
    );
    let failure = stage(&mut rig).unwrap_err();
    assert!(!failure.safe);
    assert!(
        failure.error.message().contains("Rolled back: web."),
        "{}",
        failure.error.message()
    );
    assert!(
        rig.titles()
            .contains(&"AXIOM container update rolled back".to_owned())
    );
    assert!(
        rig.calls()
            .iter()
            .any(|c| c.contains("--force-recreate --pull never web"))
    );
}

/// V-174: the AIO gate blocks the apt work, but the restart after the
/// backup already started the pulled image: the container stage still
/// runs, so the image goes back (no backup today) and the night says so.
#[test]
fn a_blocked_aio_gate_still_settles_the_restarted_containers() {
    let rig = Rig::new();
    simulate(&rig.bench.runner, ONE);
    disk(&rig.bench, 40);
    answer(
        &rig.bench.runner,
        "docker inspect --format {{.State.Running}} nextcloud-aio-mastercontainer",
        0,
        "false\n",
    );
    let mut rig = rig;
    rig.lists.compose = vec![FILE.to_owned()];
    pending(&rig, NOW - 3600);
    rig.bench.write(
        "var/lib/axiom/last-successful-backup",
        &format!(
            "format=1\ntimestamp={}\nhostname=h\nrun_id=r\n",
            NOW - 3 * 86_400
        ),
    );
    let r = &rig.bench.runner;
    answer(r, "docker ps --format {{.Names}}", 0, "web\n");
    answer(
        r,
        INSPECT,
        0,
        &format!("/web|img:1|{}|{FILE}|web|proj\n", new()),
    );
    answer(r, "docker tag axiom-rollback/web:candidate img:1", 0, "");
    answer(
        r,
        PS_ALL,
        0,
        &format!("web|running|Up 5 seconds (healthy)|{FILE}\n"),
    );
    let failure = rig.run().unwrap_err();
    assert_eq!(
        failure.error.message(),
        "AIO is not in a verified safe state; apt updates were not started."
    );
    // V-741: the image that runs since the snapshot stays; nothing is put back.
    assert!(
        !rig.calls().iter().any(|c| c.contains("--force-recreate")),
        "{:?}",
        rig.calls()
    );
}

/// V-147, V-741: no confirmed backup of today, the start after the
/// snapshot already runs the pulled image: it stays and is judged, nothing
/// is started.
#[test]
fn without_a_backup_from_today_the_running_new_image_stays() {
    let mut rig = Rig::new();
    rig.lists.compose = vec![FILE.to_owned()];
    pending(&rig, NOW - 3600);
    rig.bench.write(
        "var/lib/axiom/last-successful-backup",
        &format!(
            "format=1\ntimestamp={}\nhostname=h\nrun_id=r\n",
            NOW - 3 * 86_400
        ),
    );
    let r = &rig.bench.runner;
    answer(r, "docker ps --format {{.Names}}", 0, "web\n");
    answer(
        r,
        INSPECT,
        0,
        &format!("/web|img:1|{}|{FILE}|web|proj\n", new()),
    );
    answer(r, "docker tag axiom-rollback/web:candidate img:1", 0, "");
    answer(
        r,
        PS_ALL,
        0,
        &format!("web|running|Up 5 seconds (healthy)|{FILE}\n"),
    );
    answer(
        r,
        &format!("docker tag {} axiom-rollback/web:previous", old()),
        0,
        "",
    );
    stage(&mut rig).unwrap();
    let calls = rig.calls();
    assert!(!calls.iter().any(|c| c.contains(" up ")), "{calls:?}");
    assert!(!rig.bench.paths.image_pending_file().exists());
}

/// V-741: after a failed backup no further image is pulled.
#[test]
fn an_unconfirmed_backup_stops_the_pull() {
    let mut rig = Rig::new();
    rig.lists.compose = vec![FILE.to_owned()];
    pulled_rig(&rig);
    rig.bench
        .write("var/lib/axiom/backup-unconfirmed", "unconfirmed\n");
    pull_result(&rig).unwrap();
    assert!(!rig.calls().iter().any(|c| c.contains(" pull ")));
}

/// V-741: the new image that runs without a confirmed backup still goes back
/// if it is not healthy.
#[test]
fn an_unhealthy_new_image_goes_back_even_without_a_backup() {
    let mut rig = Rig::new();
    rig.lists.compose = vec![FILE.to_owned()];
    pending(&rig, NOW - 3600);
    rig.bench.write(
        "var/lib/axiom/last-successful-backup",
        &format!(
            "format=1\ntimestamp={}\nhostname=h\nrun_id=r\n",
            NOW - 3 * 86_400
        ),
    );
    let r = &rig.bench.runner;
    answer(r, "docker ps --format {{.Names}}", 0, "web\n");
    answer(
        r,
        INSPECT,
        0,
        &format!("/web|img:1|{}|{FILE}|web|proj\n", new()),
    );
    answer(r, "docker tag axiom-rollback/web:candidate img:1", 0, "");
    answer(r, PS_ALL, 0, &format!("web|exited|Exited (1) now|{FILE}\n"));
    assert!(stage(&mut rig).is_err());
    assert!(
        rig.calls()
            .iter()
            .any(|c| c == "docker tag axiom-rollback/web:candidate img:1")
    );
}

/// V-741: the check right after the start puts a broken new image back and
/// leaves a healthy one and the record alone.
#[test]
fn right_after_the_start_only_a_broken_new_image_goes_back() {
    for (state, back) in [
        ("running|Up 5 seconds (healthy)", false),
        ("exited|Exited (1) now", true),
    ] {
        let rig = Rig::new();
        pending(&rig, NOW - 3600);
        let r = &rig.bench.runner;
        answer(r, "docker ps --format {{.Names}}", 0, "web\n");
        answer(
            r,
            INSPECT,
            0,
            &format!("/web|img:1|{}|{FILE}|web|proj\n", new()),
        );
        answer(r, "docker tag axiom-rollback/web:candidate img:1", 0, "");
        answer(r, PS_ALL, 0, &format!("web|{state}|{FILE}\n"));
        let env = rig.env(rig.bench.runner.as_ref());
        containers::judge_start(&env, NOW, &|_| {}, &[FILE.to_owned()]);
        assert_eq!(
            rig.calls()
                .iter()
                .any(|c| c == "docker tag axiom-rollback/web:candidate img:1"),
            back,
            "{state}"
        );
        assert!(rig.bench.paths.image_pending_file().exists());
    }
}
