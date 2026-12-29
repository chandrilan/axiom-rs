use super::*;

const BACKUP: &str = "docker exec --env DAILY_BACKUP=1 --env AUTOMATIC_UPDATES=1 --env SEND_SUCCESS_NOTIFICATIONS=0 nextcloud-aio-mastercontainer /daily-backup.sh";
const BORG: &str = "docker inspect --format {{.State.Running}} {{.State.ExitCode}} {{.State.FinishedAt}} nextcloud-aio-borgbackup";
const LOGS: &str = "docker logs --since 1796000000 --tail all nextcloud-aio-borgbackup";
const START: &str =
    "docker exec --env START_CONTAINERS=1 nextcloud-aio-mastercontainer /daily-backup.sh";

/// A backup that AIO finishes, with `log` as the output of Borg.
fn backup_routes(rig: &Rig, script: &str, log: &str) {
    let r = &rig.bench.runner;
    disk(&rig.bench, 40);
    answer(
        r,
        "docker inspect --format {{.Id}} nextcloud-aio-mastercontainer",
        0,
        &format!("{}\n", "1".repeat(64)),
    );
    answer(r, BACKUP, 0, script);
    let finished = jiff::Timestamp::from_second(NOW + 200).unwrap();
    answer(r, BORG, 0, &format!("false 0 {finished}\n"));
    answer(r, LOGS, 0, log);
}

fn with<R>(rig: &Rig, job: impl FnOnce(&mut Updates<'_>) -> R) -> R {
    let env = rig.env(rig.bench.runner.as_ref());
    let clock = || NOW;
    let sleep = |_: Duration| {};
    let has_tool = |_: &str| false;
    let mut updates = Updates::new(
        &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
    );
    job(&mut updates)
}

fn with_facts() -> Rig {
    let mut rig = Rig::new();
    let file = rig.bench.dir.path().join("facts");
    std::fs::create_dir_all(rig.bench.paths.state_dir()).unwrap();
    std::fs::write(&file, "").unwrap();
    rig.facts = Facts::at(file);
    rig
}

const DONE: &str = "Daily backup script has finished\n";

#[test]
fn a_backup_that_read_everything_again_is_named_with_its_sizes() {
    let rig = with_facts();
    // Three hours for 1 MB of new data.
    backup_routes(
        &rig,
        DONE,
        "This archive: 500.00 GB 400.00 GB 1.00 MB\nBackup finished successfully on Thu (03 hours 00 minutes 00 seconds)\n",
    );
    with(&rig, |u| u.aio_backup_run(&rig.maintenance)).unwrap();
    assert!(
        rig.titles()
            .contains(&"AIO backup read everything again".to_owned()),
        "{:?}",
        rig.titles()
    );
    assert!(
        rig.titles()
            .contains(&"Nextcloud AIO backup completed".to_owned())
    );
    let facts = rig.facts.read();
    assert!(facts.contains("aio_backup\tconfirmed"), "{facts}");
    assert!(
        facts.contains("aio_backup_stats\t500000000000|1000000|10800|1"),
        "{facts}"
    );
    assert!(!rig.marker_exists());
    assert!(rig.bench.paths.aio_success_file().exists());
}

#[test]
fn a_backup_without_statistics_is_still_recorded() {
    let rig = with_facts();
    backup_routes(&rig, DONE, "Backup finished successfully on Thu\n");
    with(&rig, |u| u.aio_backup_run(&rig.maintenance)).unwrap();
    let facts = rig.facts.read();
    assert!(facts.contains("aio_backup\tconfirmed"), "{facts}");
    assert!(!facts.contains("aio_backup_stats"), "{facts}");
}

#[test]
fn the_images_of_the_aio_containers_are_read_and_a_new_nextcloud_is_announced() {
    let rig = with_facts();
    let image = format!("sha256:{}", "a".repeat(64));
    rig.bench.write(
        "var/lib/axiom/aio-record",
        &format!("nextcloud\t30.0.0\nimage\tnextcloud-aio-nextcloud\t{image}\n"),
    );
    backup_routes(&rig, DONE, "Backup finished successfully on Thu\n");
    answer(
        &rig.bench.runner,
        "docker ps -a --format {{.Names}}",
        0,
        "nextcloud-aio-nextcloud\nmatrix\n",
    );
    answer(
        &rig.bench.runner,
        "docker inspect --format {{.Name}} {{.Image}} {{index .Config.Labels \"org.opencontainers.image.version\"}} nextcloud-aio-nextcloud",
        0,
        &format!(
            "/nextcloud-aio-nextcloud sha256:{} 31.0.1\n",
            "b".repeat(64)
        ),
    );
    with(&rig, |u| {
        assert_eq!(u.aio_snapshot().images.len(), 1);
        u.aio_backup_run(&rig.maintenance)
    })
    .unwrap();
    assert!(
        rig.titles()
            .iter()
            .any(|t| t.starts_with("Nextcloud updated: 30.0.0 → ")),
        "{:?}",
        rig.titles()
    );
}

#[test]
fn a_busy_repository_defers_the_backup_command_without_a_marker() {
    let rig = Rig::new();
    let _busy = rig.busy_aio();
    let failure = with(&rig, |u| u.aio_backup_run(&rig.maintenance)).unwrap_err();
    assert!(failure.safe);
    assert_eq!(
        failure.error.message(),
        "The AIO Borg repository is busy; backup was deferred."
    );
    assert!(!rig.marker_exists());
    assert!(rig.calls().is_empty());
}

/// Idle until the backup script ran; then only the master container runs,
/// until `START_CONTAINERS`, which answers with `start`.
struct Stops {
    idle: std::sync::Arc<RoutedRunner>,
    stopped: RoutedRunner,
    ran: std::sync::atomic::AtomicBool,
    started: std::sync::atomic::AtomicBool,
    start: i32,
}

impl Runner for Stops {
    fn run(&self, command: &crate::exec::Command) -> crate::error::Result<crate::exec::Output> {
        let line = command.display();
        if line == START {
            self.started.store(self.start == 0, Ordering::SeqCst);
            return Ok(crate::exec::Output::exited(self.start, "", ""));
        }
        let stopped = self.ran.load(Ordering::SeqCst) && !self.started.load(Ordering::SeqCst);
        let out = if stopped && line.starts_with("docker ps") {
            self.stopped.run(command)
        } else {
            self.idle.run(command)
        };
        if line == BACKUP {
            self.ran.store(true, Ordering::SeqCst);
        }
        out
    }
}

/// V-176: AIO stopped by the failed backup is started again.
#[test]
fn a_failed_backup_that_left_aio_stopped_says_how_the_start_went() {
    for (start, said, safe) in [
        (0, "AIO was started again without updates.", true),
        (1, "AIO is stopped and could not be started again", false),
    ] {
        let rig = Rig::new();
        backup_routes(&rig, DONE, "Backup failed\n");
        let stopped = RoutedRunner::new();
        crate::aio::tests::stopped_routes(&stopped);
        answer(
            &stopped,
            "docker ps --filter status=restarting --format {{.Names}}",
            0,
            "",
        );
        answer(
            &stopped,
            "docker ps --filter health=starting --format {{.Names}}",
            0,
            "",
        );
        answer(
            &stopped,
            "docker ps --filter health=unhealthy --format {{.Names}}",
            0,
            "",
        );
        let runner = Stops {
            idle: rig.bench.runner.clone(),
            stopped,
            ran: false.into(),
            started: false.into(),
            start,
        };
        let env = rig.env(&runner);
        let clock = || NOW;
        let sleep = |_: Duration| {};
        let has_tool = |_: &str| false;
        let failure = Updates::new(
            &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
        )
        .aio_backup_run(&rig.maintenance)
        .unwrap_err();
        let text = failure.error.message();
        assert!(text.contains(said), "{text}");
        assert_eq!(failure.safe, safe, "{text}");
    }
}

#[test]
fn an_unconfirmed_backup_of_a_healthy_aio_only_delays_what_needs_it() {
    let rig = with_facts();
    backup_routes(&rig, DONE, "Backup failed\n");
    let status = with(&rig, |u| {
        let status = u.attempt_aio_backup(&rig.maintenance);
        assert_eq!(u.aio_status, AioBackup::Unconfirmed);
        status
    });
    assert_eq!(status, 1);
    assert!(
        rig.titles()
            .contains(&"Nextcloud AIO backup not confirmed".to_owned())
    );
    assert!(rig.facts.read().contains("nextcloud_version\t"));
    assert!(!rig.bench.paths.aio_success_file().exists());
}

#[test]
fn a_confirmed_backup_of_the_run_is_used_for_the_updates() {
    let rig = with_facts();
    backup_routes(&rig, DONE, "Backup finished successfully on Thu\n");
    let status = with(&rig, |u| {
        let status = u.attempt_aio_backup(&rig.maintenance);
        assert_eq!(u.aio_status, AioBackup::Confirmed);
        status
    });
    assert_eq!(status, 0);
    assert!(rig.facts.read().contains("aio_backup\tconfirmed"));
}
