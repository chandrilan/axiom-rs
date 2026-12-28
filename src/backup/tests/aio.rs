//! V-411: AXIOM's own backup of Nextcloud AIO, with a stand-in for AIO that
//! knows whether its containers run.

use super::*;
use crate::aio::control::own::{self, DATA, VOLUMES};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

const MASTER: &str = "nextcloud-aio-mastercontainer";

#[allow(clippy::unnecessary_wraps)]
fn say(code: i32, text: &str) -> Result<Output> {
    Ok(Output::exited(code, text, ""))
}

#[allow(clippy::struct_excessive_bools)] // one switch per case
struct Aio<'a> {
    world: &'a World,
    running: AtomicBool,
    /// AIO's own daily backup is switched on.
    own_schedule: bool,
    /// The stop script fails and changes nothing.
    stop_fails: bool,
    /// The stop leaves `export.failed`.
    export_fails: bool,
    /// So many update calls end with an error.
    update_fails: AtomicU32,
    /// An AIO without full-text search: its volume was never made.
    no_search: bool,
}

impl<'a> Aio<'a> {
    fn new(world: &'a World) -> Self {
        let aio = Self {
            world,
            running: AtomicBool::new(true),
            own_schedule: false,
            export_fails: false,
            stop_fails: false,
            update_fails: AtomicU32::new(0),
            no_search: false,
        };
        for name in VOLUMES.iter().chain([&DATA]) {
            std::fs::create_dir_all(aio.volume(name)).unwrap();
        }
        let file = |volume: &str, path: &str, body: &str| {
            let at = aio.volume(volume).join(path);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, body).unwrap();
        };
        file(
            "nextcloud_aio_mastercontainer",
            "data/configuration.json",
            r#"{"domain":"cloud.example","wasStartButtonClicked":1}"#,
        );
        file("nextcloud_aio_nextcloud", "config/config.php", "<?php");
        file("nextcloud_aio_apache", "caddy", "");
        file("nextcloud_aio_database", "PG_VERSION", "17");
        file(DATA, ".ncdata", "");
        aio
    }

    fn volume(&self, name: &str) -> std::path::PathBuf {
        self.world.bench.paths.root().join("volumes").join(name)
    }

    fn script(&self, mode: &str) -> Result<Output> {
        match mode {
            "STOP_CONTAINERS=1" if self.stop_fails => return say(0, "could not stop\n"),
            "STOP_CONTAINERS=1" => {
                self.running.store(false, Ordering::SeqCst);
                let dumps = self.volume("nextcloud_aio_database_dump");
                std::fs::write(dumps.join("database-dump.sql"), "dump").unwrap();
                if self.export_fails {
                    std::fs::write(dumps.join("export.failed"), "").unwrap();
                }
            }
            "START_CONTAINERS=1" => self.running.store(true, Ordering::SeqCst),
            _ => {
                if self.update_fails.load(Ordering::SeqCst) > 0 {
                    self.update_fails.fetch_sub(1, Ordering::SeqCst);
                    return say(1, "boom");
                }
                self.running.store(true, Ordering::SeqCst);
            }
        }
        say(0, "Daily backup script has finished\n")
    }
}

impl Runner for Aio<'_> {
    fn run(&self, command: &Command) -> Result<Output> {
        let line = command.display();
        let args: Vec<&str> = command.args.iter().map(String::as_str).collect();
        let running = self.running.load(Ordering::SeqCst);
        if command.program == "btrfs" && matches!(args.get(1), Some(&"snapshot" | &"delete")) {
            self.world.fake.calls.lock().unwrap().push(line);
            return say(0, "");
        }
        if command.program != "docker"
            || matches!(args.first(), Some(&"compose" | &"image" | &"tag"))
        {
            return self.world.fake.run(command);
        }
        self.world.fake.calls.lock().unwrap().push(line.clone());
        match args.as_slice() {
            ["exec", "--env", mode, MASTER, "/daily-backup.sh"] => self.script(mode),
            ["exec", MASTER, "sh", "-c", _, "aio-file-test", path] => {
                let on = self.own_schedule && path.ends_with("daily_backup_time");
                say(0, if on { "present\n" } else { "absent\n" })
            }
            ["exec", MASTER, "test", "-f", path] => {
                say(i32::from(path.ends_with("daily_backup_running")), "")
            }
            ["exec", MASTER, "grep" | "true", ..] | ["ps", "--filter", ..] | ["pull", ..] => {
                say(0, "")
            }
            ["volume", "inspect", _, _, "nextcloud_aio_elasticsearch"]
                if self.no_search
                    && !(self.world.fake.calls.lock().unwrap().iter())
                        .any(|c| c.starts_with("docker volume create ")) =>
            {
                Ok(Output::exited(
                    1,
                    "",
                    "Error response from daemon: no such volume",
                ))
            }
            ["volume", "create", _] => say(0, ""),
            ["volume", "inspect", _, _, name] => {
                say(0, &format!("{}\n", self.volume(name).display()))
            }
            ["ps", "-a", ..] => {
                let state = if running { "running" } else { "exited" };
                say(
                    0,
                    &crate::testing::ps_json(&format!(
                        "{MASTER} running\nnextcloud-aio-apache {state}\nnextcloud-aio-nextcloud {state}\n"
                    )),
                )
            }
            ["ps", "--format", format] if format.contains("Image") => say(
                0,
                &format!(
                    "{MASTER}\tnextcloud/all-in-one:latest\nnextcloud-aio-nextcloud\tghcr.io/nextcloud-releases/aio-nextcloud:latest\nnextcloud-aio-database\tghcr.io/nextcloud-releases/aio-postgresql:latest\n"
                ),
            ),
            ["ps", "--format", _] => {
                let others = if running {
                    "nextcloud-aio-nextcloud\nnextcloud-aio-apache\n"
                } else {
                    ""
                };
                say(0, &format!("{MASTER}\n{others}"))
            }
            ["inspect", "--format", format, name] => match *format {
                "{{.State.Running}}" => say(0, "true\n"),
                "{{.Id}}" => say(0, &"a".repeat(64)),
                f if f.contains("Mounts") => say(
                    0,
                    &format!("/mnt/ncdata\t{}\n", self.volume(DATA).display()),
                ),
                f if f.contains("ExitCode") => say(0, "false 0 2026-12-10T02:00:00Z\n"),
                _ if *name == "nextcloud-aio-apache" => say(0, "healthy\n"),
                _ => say(1, ""),
            },
            ["info"] => say(0, "Server: ...\n"),
            ["exec", "-u", "www-data", ..] => say(0, &crate::testing::fixture("occ-status")),
            _ => self.world.fake.run(command),
        }
    }
}

fn own_world() -> World {
    let mut world = World::new();
    world.settings.aio_own = true;
    world
}

fn run(world: &World, aio: &Aio<'_>) -> std::result::Result<(), RunFailure> {
    world.execute_with(aio, |backup, proof, locks| {
        #[allow(clippy::redundant_closure_for_method_calls)]
        backup.run(proof, locks)
    })
}

fn position(calls: &[String], wanted: &str) -> usize {
    calls
        .iter()
        .position(|c| c.contains(wanted))
        .unwrap_or_else(|| panic!("{wanted} in {calls:#?}"))
}

/// The line of the `borg create` of AIO's archive.
fn aio_create(calls: &[String]) -> usize {
    calls
        .iter()
        .position(|c| c.contains("borg") && c.contains("-nextcloud-aio "))
        .unwrap_or_else(|| panic!("no AIO archive in {calls:#?}"))
}

fn marked(world: &World) -> bool {
    world.bench.paths.aio_success_file().exists()
}

#[test]
fn on_btrfs_aio_is_updated_at_once_and_borg_reads_the_snapshot() {
    let world = own_world();
    let aio = Aio::new(&world);
    let bench = &world.bench;
    on_btrfs(&world);

    run(&world, &aio).unwrap();

    let calls = world.fake.calls();
    let pull = position(
        &calls,
        "docker pull --quiet ghcr.io/nextcloud-releases/aio-nextcloud",
    );
    let stop = position(&calls, "STOP_CONTAINERS=1");
    let taken = position(&calls, "btrfs subvolume snapshot");
    let updated = position(&calls, "AUTOMATIC_UPDATES=1");
    let read = aio_create(&calls);
    let services = position(&calls, "down --timeout");
    // V-503: one standstill; no snapshot while anything still runs. V-507:
    // AIO and the services stop side by side.
    assert!(
        pull < stop && stop < taken && services < taken && taken < updated && updated < read,
        "{calls:#?}"
    );
    // Only the database is left to AIO.
    assert!(
        !calls
            .iter()
            .any(|c| c.starts_with("docker pull") && c.contains("postgresql"))
    );
    let create = &calls[read];
    let snapshot = std::path::PathBuf::from(kept_folder(&world));
    let volume = aio.volume("nextcloud_aio_database");
    // The one subvolume is that of `/`.
    let inside = volume.strip_prefix("/").unwrap();
    let view = bench.paths.run_dir().join("aio-view/nextcloud_aio_volumes");
    let bind = format!(
        "{} {}",
        snapshot.join(inside).display(),
        view.join("nextcloud_aio_database").display()
    );
    assert!(create.contains(&bind), "{bind} in {create}");
    for exclude in own::EXCLUDES {
        assert!(create.contains(exclude), "{exclude}");
    }
    assert!(create.ends_with("nextcloud_aio_volumes"), "{create}");
    assert!(marked(&world));
    assert!(world.marker().is_none());
    // The archive is there: the snapshot goes.
    assert_eq!(deletes(&world), 1);
    assert!(crate::aio::kept::sets(&bench.paths).is_empty());
}

#[test]
fn without_a_snapshot_borg_reads_before_aio_is_started_again() {
    let world = own_world();
    let aio = Aio::new(&world);
    run(&world, &aio).unwrap();
    let calls = world.fake.calls();
    assert!(
        position(&calls, "STOP_CONTAINERS=1") < aio_create(&calls)
            && position(&calls, "down --timeout") < aio_create(&calls)
            && aio_create(&calls) < position(&calls, "AUTOMATIC_UPDATES=1"),
        "{calls:#?}"
    );
    assert!(marked(&world));
}

#[test]
fn a_failed_database_export_means_no_archive_and_no_update_but_the_services_are_saved() {
    let world = own_world();
    let mut aio = Aio::new(&world);
    aio.export_fails = true;
    let failure = run(&world, &aio).unwrap_err();
    assert!(failure.safe);
    assert!(failure.error.message().contains("export.failed"));
    let calls = world.fake.calls();
    assert!(position(&calls, "STOP_CONTAINERS=1") < position(&calls, "START_CONTAINERS=1"));
    assert!(!calls.iter().any(|c| c.contains("AUTOMATIC_UPDATES")));
    assert!(!calls.iter().any(|c| c.contains("-nextcloud-aio ")));
    assert!(calls.iter().any(|c| c.starts_with("borg create")));
    assert!(!marked(&world));
    assert!(
        world
            .subjects()
            .iter()
            .any(|s| s == "Nextcloud AIO backup failed")
    );
}

#[test]
fn a_failed_stop_that_leaves_aio_running_starts_nothing_and_needs_no_recovery() {
    let world = own_world();
    let mut aio = Aio::new(&world);
    aio.stop_fails = true;
    let failure = run(&world, &aio).unwrap_err();
    assert!(failure.safe);
    let calls = world.fake.calls();
    assert!(!calls.iter().any(|c| c.contains("START_CONTAINERS")));
    assert!(!calls.iter().any(|c| c.contains("-nextcloud-aio ")));
    assert!(world.marker().is_none());
}

#[test]
fn aio_is_left_alone_while_its_own_backup_is_switched_on() {
    let world = own_world();
    let mut aio = Aio::new(&world);
    aio.own_schedule = true;
    let failure = run(&world, &aio).unwrap_err();
    assert!(failure.error.message().contains("switched on"));
    assert!(
        !world
            .fake
            .calls()
            .iter()
            .any(|c| c.contains("/daily-backup.sh"))
    );
    assert!(!marked(&world));
}

#[test]
fn a_failed_update_is_tried_once_more_after_a_start() {
    let world = own_world();
    let aio = Aio::new(&world);
    aio.update_fails.store(1, Ordering::SeqCst);
    run(&world, &aio).unwrap();
    let calls = world.fake.calls();
    let updates = calls
        .iter()
        .filter(|c| c.contains("AUTOMATIC_UPDATES=1"))
        .count();
    assert_eq!(updates, 2, "{calls:#?}");
    assert!(aio.running.load(Ordering::SeqCst));
}

#[test]
fn an_update_that_fails_twice_leaves_aio_running_and_keeps_the_archive() {
    let world = own_world();
    let aio = Aio::new(&world);
    aio.update_fails.store(2, Ordering::SeqCst);
    let failure = run(&world, &aio).unwrap_err();
    assert!(failure.safe);
    assert!(aio.running.load(Ordering::SeqCst));
    assert!(marked(&world), "the archive stands");
}

#[test]
fn the_trial_saves_only_aio_and_writes_no_marker_while_the_switch_is_off() {
    let world = World::new();
    let aio = Aio::new(&world);
    world
        .execute_with(&aio, |backup, proof, locks| {
            backup.run_aio_only(proof, locks)
        })
        .unwrap();
    let calls = world.fake.calls();
    let creates = calls.iter().filter(|c| c.starts_with("borg create"));
    assert_eq!(creates.count(), 1);
    assert!(
        !calls
            .iter()
            .any(|c| c.contains("down --timeout") || c.contains("borg delete"))
    );
    assert!(!marked(&world));
    assert!(world.marker().is_none());
}

/// The first run of `aio tests` against a real AIO (V-440): without
/// full-text search there is no volume for it.
#[test]
fn an_aio_without_full_text_search_is_backed_up() {
    let world = World::new();
    let mut aio = Aio::new(&world);
    aio.no_search = true;
    world
        .execute_with(&aio, |backup, proof, locks| {
            backup.run_aio_only(proof, locks)
        })
        .unwrap();
    let calls = world.fake.calls();
    let made = "docker volume create nextcloud_aio_elasticsearch";
    let made = calls.iter().position(|c| c == made).expect("the volume");
    let create = &calls[aio_create(&calls)];
    assert!(create.ends_with("nextcloud_aio_volumes"), "{create}");
    assert!(made < aio_create(&calls));
}

#[test]
fn a_noaiobackup_file_leaves_the_data_out_as_aio_does() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(own::excludes(dir.path()).len(), own::EXCLUDES.len());
    let preview = dir.path().join("appdata_abc/preview");
    std::fs::create_dir_all(&preview).unwrap();
    std::fs::write(preview.join(".noaiobackup"), "").unwrap();
    assert!(
        own::excludes(dir.path())
            .last()
            .unwrap()
            .contains("preview")
    );
    std::fs::write(dir.path().join(".noaiobackup"), "").unwrap();
    assert!(
        own::excludes(dir.path())
            .last()
            .unwrap()
            .ends_with("nextcloud_aio_nextcloud_data/?*/**")
    );
}

/// A root on Btrfs with one subvolume.
fn on_btrfs(world: &World) {
    let bench = &world.bench;
    bench.route(
        "findmnt -J -l -o TARGET,FSTYPE,UUID,FSROOT",
        r#"{"filesystems":[{"target":"/","fstype":"btrfs","uuid":"a","fsroot":"/@"}]}"#,
    );
    bench.route(
        "btrfs subvolume list -a /",
        "ID 256 gen 7 top level 5 path <FS_TREE>/@",
    );
}

/// The kept snapshot subvolume a run at `stamp` takes.
fn kept_folder(world: &World) -> String {
    let calls = world.fake.calls();
    let line = &calls[position(&calls, "btrfs subvolume snapshot")];
    line.rsplit(' ').next().unwrap().to_owned()
}

fn deletes(world: &World) -> usize {
    let calls = world.fake.calls();
    calls
        .iter()
        .filter(|c| c.starts_with("btrfs subvolume delete") && c.contains(snapshot::KEPT))
        .count()
}

#[test]
fn a_failed_borg_create_keeps_the_snapshot_until_the_next_archive() {
    let world = own_world();
    let aio = Aio::new(&world);
    on_btrfs(&world);
    world
        .fake
        .create_fails
        .lock()
        .unwrap()
        .push("-nextcloud-aio".to_owned());
    let failure = run(&world, &aio).unwrap_err();
    assert!(failure.error.message().contains("borg create failed"));
    let sets = crate::aio::kept::sets(&world.bench.paths);
    assert_eq!(sets.len(), 1);
    assert!(sets[0].clean);
    let snapshot = kept_folder(&world);
    assert!(snapshot.contains(snapshot::KEPT), "{snapshot}");
    assert_eq!(sets[0].folders, [snapshot]);
    assert_eq!(deletes(&world), 0);

    world.fake.create_fails.lock().unwrap().clear();
    run(&world, &aio).unwrap();
    assert!(crate::aio::kept::sets(&world.bench.paths).is_empty());
    assert!(deletes(&world) > 0);
}

#[test]
fn an_unclean_stop_is_snapshotted_before_aio_is_started_again() {
    let world = own_world();
    let mut aio = Aio::new(&world);
    aio.export_fails = true;
    on_btrfs(&world);
    let failure = run(&world, &aio).unwrap_err();
    assert!(failure.error.message().contains("snapshot of it is kept"));
    let calls = world.fake.calls();
    assert!(position(&calls, "STOP_CONTAINERS=1") < position(&calls, "START_CONTAINERS=1"));
    let sets = crate::aio::kept::sets(&world.bench.paths);
    assert_eq!(sets.len(), 1);
    assert!(!sets[0].clean);
    assert_eq!(deletes(&world), 0);
}

#[test]
fn of_repeated_failures_the_first_and_the_newest_stay() {
    let world = own_world();
    let aio = Aio::new(&world);
    on_btrfs(&world);
    world
        .fake
        .create_fails
        .lock()
        .unwrap()
        .push("-nextcloud-aio".to_owned());
    let mut times = Vec::new();
    for _ in 0..3 {
        run(&world, &aio).unwrap_err();
        let sets = crate::aio::kept::sets(&world.bench.paths);
        times.push(sets.iter().map(|s| s.at).collect::<Vec<_>>());
    }
    assert_eq!(times[2].len(), 2, "{times:?}");
    assert_eq!(times[2][0], times[0][0]);
    assert!(times[2][1] > times[1][1]);
}
