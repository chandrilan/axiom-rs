//! Tests of the rejoin, with a mirror whose second disk is back under a new
//! name (recorded from a real Btrfs on loop devices).

use super::*;
use crate::exec::{Output, Runner};
use crate::record::Facts;
use crate::testing::Bench;
use jiff::tz::TimeZone;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

const NOW: i64 = 1_796_000_000;
const UUID: &str = "11111111-2222-3333-4444-555555555555";
const STATS: &str = "btrfs --format json device stats /mnt/data";
const HEALTHY: &str = include_str!("../../tests/fixtures/btrfs/stats.json");
const MISSING: &str = include_str!("../../tests/fixtures/btrfs/stats-missing.json");

/// Mounting again brings the second disk back, unless it must fail.
#[allow(clippy::struct_excessive_bools)]
struct Sim {
    mounted_again: AtomicBool,
    busy: bool,
    mount_fails: bool,
    /// Only `-o degraded` works.
    degraded_only: bool,
    /// How `systemctl start` of the mount unit ends while mounting works.
    unit: i32,
    calls: Mutex<Vec<String>>,
    /// An unlisted container uses the file system.
    unlisted: bool,
}

impl Sim {
    fn new() -> Self {
        Self {
            mounted_again: AtomicBool::new(false),
            busy: false,
            mount_fails: false,
            degraded_only: false,
            unit: 0,
            calls: Mutex::new(Vec::new()),
            unlisted: false,
        }
    }

    fn called(&self, start: &str) -> usize {
        let calls = self.calls.lock().unwrap();
        calls.iter().filter(|c| c.starts_with(start)).count()
    }
}

impl Runner for Sim {
    fn run(&self, command: &crate::exec::Command) -> crate::error::Result<Output> {
        let line = command.display();
        self.calls.lock().unwrap().push(line.clone());
        let ok = |text: &str| Ok(Output::exited(0, text, ""));
        match line.as_str() {
            l if l.starts_with("findmnt -J") => {
                ok(include_str!("../../tests/fixtures/btrfs/findmnt.json"))
            }
            STATS if self.mounted_again.load(Ordering::SeqCst) => {
                ok(&HEALTHY.replace("/dev/sdb1", "/dev/sdc1"))
            }
            STATS => ok(MISSING),
            "docker ps -q" if self.unlisted => ok("c1\n"),
            l if self.unlisted && l.starts_with("docker inspect --format {{.Name}}|") => {
                ok("/tool|extra|/mnt/data/tool;/etc/localtime;\n")
            }
            l if l.starts_with("blkid") => ok("/dev/sda1\n/dev/sdc1\n"),
            l if l.starts_with("umount") && self.busy => {
                Ok(Output::exited(32, "", "target is busy"))
            }
            "systemctl start -- /mnt/data" if self.mount_fails || self.degraded_only => {
                Ok(Output::exited(1, "", "no"))
            }
            "systemctl start -- /mnt/data" => Ok(Output::exited(self.unit, "", "")),
            "mount -- /mnt/data" if self.mount_fails || self.degraded_only => {
                Ok(Output::exited(32, "", "no"))
            }
            "mount -o degraded -- /mnt/data" if self.mount_fails => {
                Ok(Output::exited(32, "", "no"))
            }
            "systemctl start --no-block -- /mnt/data"
                if !self.mount_fails && !self.degraded_only =>
            {
                self.mounted_again.store(true, Ordering::SeqCst);
                ok("")
            }
            "mountpoint -q -- /mnt/data" if self.mounted_again.load(Ordering::SeqCst) => ok(""),
            l if l.starts_with("mountpoint") => Ok(Output::exited(32, "", "")),
            l if l.starts_with("findmnt -n --fstab -t btrfs") => {
                ok("/mnt/data rw,nofail\n/mnt/old noauto\n/ defaults\n")
            }
            "mount -- /mnt/data" => {
                self.mounted_again.store(true, Ordering::SeqCst);
                ok("")
            }
            _ => ok(""),
        }
    }
}

struct Rig {
    bench: Bench,
    state: RunState,
    locks: Locks,
    facts: Facts,
}

impl Rig {
    fn new() -> Self {
        let bench = Bench::new();
        bench.without_aio();
        for file in ["dev/sda1", "dev/sdc1"] {
            bench.write(file, "");
        }
        std::fs::create_dir_all(bench.paths.state_dir()).unwrap();
        let locks = Locks::open(bench.paths.lock_dir()).unwrap();
        let state = RunState::new(bench.paths.run_marker());
        Self {
            bench,
            state,
            locks,
            facts: Facts::none(),
        }
    }

    fn with<T>(&self, runner: &dyn Runner, now: i64, job: impl FnOnce(&Rejoin<'_>) -> T) -> T {
        let env = Env {
            paths: &self.bench.paths,
            runner,
            logger: &self.bench.logger,
            notify: &self.bench.notify,
            history: Some(&self.bench.history),
            facts: &self.facts,
            now,
            zone: TimeZone::UTC,
            nightly_run_id: None,
            aio: false,
        };
        let clock = || now;
        let sleep = |_: Duration| {};
        job(&Rejoin {
            env: &env,
            state: &self.state,
            locks: &self.locks,
            compose: &[],
            clock: &clock,
            sleep: &sleep,
        })
    }

    /// The step of a run at `now`.
    fn step(&self, sim: &Sim, now: i64) -> Step {
        self.with(sim, now, |r| r.look(None)).unwrap().remove(0).1
    }

    fn run(&self, sim: &Sim, now: i64) -> std::result::Result<(), RunFailure> {
        let proof = self.locks.maintenance().unwrap().unwrap();
        self.with(sim, now, |r| {
            let fs = r.look(None).unwrap().remove(0).0;
            r.rejoin(&proof, &fs)
        })
    }

    fn told(&self) -> Vec<String> {
        let sent = self.bench.notify.sent();
        sent.into_iter().map(|(_, title, _)| title).collect()
    }
}

#[test]
fn it_acts_after_a_minute_and_tries_again_an_hour_later_three_times_a_day() {
    let (rig, sim) = (Rig::new(), Sim::new());
    assert!(matches!(rig.step(&sim, NOW), Step::Wait(why) if why.contains("a minute")));
    assert!(matches!(rig.step(&sim, NOW + 59), Step::Wait(_)));
    assert_eq!(
        rig.step(&sim, NOW + 600),
        Step::Rejoin(vec!["/dev/sdc1".to_owned()])
    );
    let mut busy = Sim::new();
    busy.busy = true;
    assert!(rig.run(&busy, NOW + 600).is_err());
    // Nothing was mounted anew, the run is concluded, the user is told.
    assert_eq!(busy.called("mount --"), 0);
    assert!(!rig.bench.paths.run_marker().exists());
    assert_eq!(rig.told().last().unwrap(), "AXIOM Btrfs rejoin failed");
    assert!(matches!(rig.step(&sim, NOW + 700), Step::Wait(why) if why.contains("an hour")));
    assert!(rig.run(&busy, NOW + 600 + 3600).is_err());
    assert!(rig.run(&busy, NOW + 600 + 7200).is_err());
    assert!(
        matches!(rig.step(&sim, NOW + 600 + 10_800), Step::Wait(why) if why.contains("three tries"))
    );
    // A day after the first one there is room again.
    assert!(matches!(
        rig.step(&sim, NOW + 600 + 86_400),
        Step::Rejoin(_)
    ));
}

#[test]
fn a_rejoin_mounts_again_then_mirrors_scrubs_and_resets_the_counters() {
    let (rig, sim) = (Rig::new(), Sim::new());
    rig.step(&sim, NOW);
    rig.bench
        .write("var/lib/axiom/btrfs-accepted", &format!("{UUID}=3\n"));
    assert!(rig.run(&sim, NOW + 600).is_ok());
    assert_eq!(sim.called("umount -- /mnt/data"), 1);
    assert_eq!(sim.called("systemctl start --no-block -- /mnt/data"), 1);
    assert_eq!(sim.called("mount --"), 0);
    assert_eq!(sim.called("umount -l"), 0);
    // What was written meanwhile stands on one device only.
    rig.bench
        .write(&format!("sys/fs/btrfs/{UUID}/allocation/data/single/x"), "");
    assert_eq!(rig.step(&sim, NOW + 700), Step::Check);
    // The scrub skips what is not committed, so that comes first.
    let clean = |_: &str| i32::from(sim.called("btrfs filesystem sync /mnt/data") != 1);
    let fs = rig
        .with(&sim, NOW + 700, |r| r.look(None))
        .unwrap()
        .remove(0)
        .0;
    assert!(rig.with(&sim, NOW + 700, |r| r.check(&fs, &clean)));
    assert_eq!(sim.called("btrfs balance start -dconvert=raid1,soft"), 1);
    assert_eq!(sim.called("btrfs device stats -z"), 1);
    assert!(!rig.bench.paths.state_dir().join("btrfs-accepted").exists());
    assert_eq!(rig.step(&sim, NOW + 800), Step::Nothing);
}

#[test]
fn a_scrub_with_errors_keeps_the_counters_and_is_tried_again() {
    let (rig, sim) = (Rig::new(), Sim::new());
    rig.step(&sim, NOW);
    assert!(rig.run(&sim, NOW + 600).is_ok());
    let fs = rig
        .with(&sim, NOW + 700, |r| r.look(None))
        .unwrap()
        .remove(0)
        .0;
    let dirty = |_: &str| 1;
    assert!(!rig.with(&sim, NOW + 700, |r| r.check(&fs, &dirty)));
    assert_eq!(sim.called("btrfs device stats -z"), 0);
    assert_eq!(rig.step(&sim, NOW + 800), Step::Check);
    // 2026-12-28 (V-505): a scrub that already runs is no error.
    let busy = |_: &str| crate::pi::EXIT_BUSY;
    assert!(rig.with(&sim, NOW + 900, |r| r.check(&fs, &busy)));
    assert_eq!(sim.called("btrfs device stats -z"), 0);
    assert_eq!(rig.step(&sim, NOW + 1000), Step::Check);
}

#[test]
fn services_stay_stopped_when_the_mount_does_not_come_back() {
    let (rig, mut sim) = (Rig::new(), Sim::new());
    sim.mount_fails = true;
    rig.step(&sim, NOW);
    let failure = rig.run(&sim, NOW + 600).unwrap_err();
    assert!(!failure.safe);
    assert!(failure.error.message().contains("stay stopped"));
    // The marker stays: the boot recovery takes over once the mount is there.
    assert!(rig.bench.paths.run_marker().exists());
}

#[test]
fn a_mirror_with_a_missing_disk_is_mounted_degraded_and_the_services_run() {
    let (rig, mut sim) = (Rig::new(), Sim::new());
    sim.degraded_only = true;
    rig.step(&sim, NOW);
    assert!(rig.run(&sim, NOW + 600).is_err());
    // The unit is asked again and again, mount only once at the end.
    assert_eq!(sim.called("systemctl start --no-block -- /mnt/data"), 6);
    assert_eq!(sim.called("mount -- /mnt/data"), 1);
    assert_eq!(sim.called("mount -o degraded -- /mnt/data"), 1);
    // The run is concluded: the services were started again.
    assert!(!rig.bench.paths.run_marker().exists());
}

#[test]
fn at_boot_a_missing_mount_is_made_degraded_and_told() {
    let (rig, mut sim) = (Rig::new(), Sim::new());
    sim.degraded_only = true;
    let all = rig
        .with(&sim, NOW, |r| mount_missing(r.env, &|_| {}))
        .unwrap();
    assert!(all);
    assert_eq!(sim.called("mount -o degraded"), 1);
    // V-416: Docker may have failed to start without the mount.
    assert_eq!(
        sim.called("systemctl start --no-block -- docker.service"),
        1
    );
    assert_eq!(rig.told(), ["AXIOM Btrfs runs with a device missing"]);
    // V-484: 60 s of tries by default, or as set.
    let tries = "systemctl start --no-block -- /mnt/data";
    assert_eq!(sim.called(tries), 6);
    rig.bench.write(
        "etc/axiom/config.toml",
        "BTRFS_DEGRADED_AFTER_SECONDS = 20\n",
    );
    let mut again = Sim::new();
    again.degraded_only = true;
    rig.with(&again, NOW, |r| mount_missing(r.env, &|_| {}))
        .unwrap();
    assert_eq!(again.called(tries), 2);
    let mut gone = Sim::new();
    gone.mount_fails = true;
    assert!(
        !rig.with(&gone, NOW, |r| mount_missing(r.env, &|_| {}))
            .unwrap()
    );
}

/// The excerpt of a boot (V-395): AXIOM scanned and mounted the raw disks
/// while multipathd had no mappings yet, which then found them busy.
#[test]
fn at_boot_systemd_mounts_first_so_that_the_mappings_are_waited_for() {
    let (rig, sim) = (Rig::new(), Sim::new());
    assert!(
        rig.with(&sim, NOW, |r| mount_missing(r.env, &|_| {}))
            .unwrap()
    );
    assert_eq!(sim.called("systemctl start -- /mnt/data"), 1);
    // Nothing came late: Docker starts as the boot has it.
    assert_eq!(sim.called("systemctl start --no-block"), 0);
    assert_eq!(sim.called("btrfs device scan"), 0);
    assert_eq!(sim.called("mount -- /mnt/data"), 0);
}

#[test]
fn the_system_disk_is_left_to_a_restart() {
    let rig = Rig::new();
    let sim = Sim::new();
    let fs = FileSystem {
        uuid: UUID.to_owned(),
        mount: "/mnt/data".to_owned(),
        mounts: vec!["/".to_owned(), "/mnt/data".to_owned()],
    };
    let mut memory = Memory {
        devices: "/dev/sdc1".to_owned(),
        since: Some(NOW - SETTLE),
        ..Memory::default()
    };
    let step = rig
        .with(&sim, NOW, |r| decide(r.env, &fs, &mut memory))
        .unwrap();
    assert!(matches!(step, Step::Wait(why) if why.contains("restart")));
}

/// The second member is a mapping; `disk` is what is behind it.
fn mapped(rig: &Rig, disk: Option<&str>) {
    rig.bench.write("dev/mapper/two", "");
    rig.bench.write("sys/block/dm-1/dm/name", "two\n");
    rig.bench.write("sys/block/dm-1/dm/uuid", "mpath-two\n");
    let slaves = rig.bench.dir.path().join("sys/block/dm-1/slaves");
    let _ = std::fs::remove_dir_all(&slaves);
    std::fs::create_dir_all(&slaves).unwrap();
    if let Some(disk) = disk {
        std::fs::write(slaves.join(disk), "").unwrap();
    }
}

/// A mirror over a mapping, with writes that did not reach the second disk.
struct Mapped {
    lost: u64,
    calls: Mutex<Vec<String>>,
}

impl Runner for Mapped {
    fn run(&self, command: &crate::exec::Command) -> crate::error::Result<Output> {
        let line = command.display();
        self.calls.lock().unwrap().push(line.clone());
        let text = match line.as_str() {
            l if l.starts_with("findmnt -J") => {
                include_str!("../../tests/fixtures/btrfs/findmnt.json").to_owned()
            }
            STATS => {
                let (one, two) = HEALTHY.split_once("/dev/sdb1").unwrap();
                let lost = format!("\"write_io_errs\": {}", self.lost);
                format!(
                    "{one}/dev/mapper/two{}",
                    two.replacen("\"write_io_errs\": 0", &lost, 1)
                )
            }
            // The disk below the mapping carries the file system, too, and
            // blkid still lists a mapping from its cache without a disk.
            l if l.starts_with("blkid") => "/dev/sda1\n/dev/sdc\n/dev/mapper/two\n".to_owned(),
            _ => String::new(),
        };
        Ok(Output::exited(0, &text, ""))
    }
}

#[test]
fn behind_a_mapping_only_the_scrub_is_left_and_once_a_day() {
    let rig = Rig::new();
    let sim = |lost| Mapped {
        lost,
        calls: Mutex::new(Vec::new()),
    };
    let look = |sim: &Mapped, now| rig.with(sim, now, |r| r.look(None)).unwrap().remove(0);
    // The device file is still there, the disk is not.
    mapped(&rig, None);
    assert!(matches!(look(&sim(105), NOW).1, Step::Wait(_)));
    // Back in time: nothing was lost, nothing to do.
    mapped(&rig, Some("sdc"));
    rig.bench.write("sys/class/block/sdc/holders/dm-1", "");
    assert_eq!(look(&sim(0), NOW + 60).1, Step::Nothing);
    // Away for longer: no unmount, but a scrub.
    let (fs, step) = look(&sim(105), NOW + 60);
    assert_eq!(step, Step::Check);
    assert!(rig.with(&sim(105), NOW + 60, |r| r.check(&fs, &|_| 0)));
    assert_eq!(look(&sim(3), NOW + 600).1, Step::Nothing);
    assert_eq!(look(&sim(3), NOW + 60 + PAUSE).1, Step::Check);
}

#[test]
fn a_disk_below_a_mapping_is_not_a_returned_one() {
    let rig = Rig::new();
    mapped(&rig, None);
    let sim = Mapped {
        lost: 0,
        calls: Mutex::new(Vec::new()),
    };
    // It is held by the mapping of the healthy member.
    rig.bench.write("sys/class/block/sdc/holders/dm-0", "");
    let step = rig.with(&sim, NOW, |r| r.look(None)).unwrap().remove(0).1;
    assert!(matches!(step, Step::Wait(why) if why.contains("0 are back")));
}

/// From the long run of the disk tests: the disk was away, `dry-run` said
/// "/dev/mapper/… is back" and after ten minutes would have stopped all.
#[test]
fn a_mapping_without_a_disk_is_not_back_although_blkid_lists_it() {
    let rig = Rig::new();
    mapped(&rig, None);
    let sim = Mapped {
        lost: 0,
        calls: Mutex::new(Vec::new()),
    };
    rig.bench.write("sys/class/block/sdc/holders/dm-0", "");
    let step = rig.with(&sim, NOW, |r| r.look(None)).unwrap().remove(0).1;
    assert_eq!(
        step,
        Step::Wait("1 device(s) are gone and 0 are back".to_owned())
    );
}

#[test]
fn mounting_names_the_mappings_last() {
    let rig = Rig::new();
    mapped(&rig, Some("sdc"));
    let mut sim = Sim::new();
    sim.degraded_only = true;
    assert!(
        rig.with(&sim, NOW, |r| mount_missing(r.env, &|_| {}))
            .unwrap()
    );
    let calls = sim.calls.lock().unwrap();
    let at = |line: &str| calls.iter().position(|c| c == line).unwrap();
    assert!(at("btrfs device scan") < at("btrfs device scan /dev/mapper/two"));
    assert!(at("btrfs device scan /dev/mapper/two") < at("mount -- /mnt/data"));
}

#[test]
fn a_disk_that_appears_after_a_degraded_mount_is_not_taken_for_whole() {
    let (rig, sim) = (Rig::new(), Sim::new());
    sim.mounted_again.store(true, Ordering::SeqCst);
    assert_eq!(rig.step(&sim, NOW), Step::Nothing);
    // Recorded on Linux 6.12: no longer missing, and not written to.
    let info = format!("sys/fs/btrfs/{UUID}/devinfo/2");
    rig.bench.write(&format!("{info}/missing"), "0\n");
    rig.bench.write(&format!("{info}/writeable"), "0\n");
    rig.step(&sim, NOW);
    assert_eq!(
        rig.step(&sim, NOW + 600),
        Step::Rejoin(vec!["/dev/sdc1".to_owned()])
    );
}

#[test]
fn files_without_a_checksum_are_counted_and_the_first_named() {
    let bench = crate::testing::Bench::new();
    for i in 0..7 {
        bench.write(&format!("data/db/f{i}.ibd"), "x");
    }
    bench.write("data/db/empty.ibd", "");
    bench.write("data/plain.txt", "x");
    let root = bench.paths.root().join("data");
    let found = unchecked_files(&root, &|file| file.extension().is_some_and(|e| e == "ibd"));
    assert_eq!(found.count, 7);
    assert_eq!(found.named.len(), 5);
    let note = unchecked_note(&found);
    assert!(
        note.contains("7 file(s)") && note.contains("db/f0.ibd"),
        "{note}"
    );
    assert_eq!(unchecked_note(&unchecked_files(&root, &|_| false)), "");
}

#[test]
fn a_container_outside_the_list_is_stopped_and_started_again() {
    let (rig, mut sim) = (Rig::new(), Sim::new());
    sim.unlisted = true;
    rig.step(&sim, NOW);
    assert!(rig.run(&sim, NOW + 600).is_ok());
    let calls = sim.calls.lock().unwrap().clone();
    let at = |start: &str| calls.iter().position(|c| c.starts_with(start)).unwrap();
    assert!(at("docker stop --timeout 300 tool") < at("umount -- /mnt/data"));
    assert!(at("umount -- /mnt/data") < at("docker start tool"));
    assert!(!rig.bench.paths.state_dir().join(STOPPED).exists());
    let warnings = unlisted_warnings(&sim, None, &[]);
    assert!(
        warnings.iter().any(|w| w.contains("\"extra\"")),
        "{warnings:?}"
    );
    assert!(unlisted_warnings(&sim, None, &["/opt/extra/compose.yaml".to_owned()]).is_empty());
}

#[test]
fn a_file_system_the_kernel_still_holds_is_reported_with_its_holder() {
    let (rig, sim) = (Rig::new(), Sim::new());
    rig.step(&sim, NOW);
    rig.bench.write(&format!("sys/fs/btrfs/{UUID}/label"), "");
    rig.bench.write(
        "proc/77/mountinfo",
        "99 1 0:40 / /x rw shared:1 - btrfs /dev/sda1 rw\n",
    );
    rig.bench.write("proc/77/comm", "smbd\n");
    let failed = rig.run(&sim, NOW + 600).unwrap_err();
    assert!(
        failed.error.message().contains("smbd (77)"),
        "{}",
        failed.error.message()
    );
}

/// 2026-12-28 (V-505): the tick started balance and scrub while a rejoin by
/// hand still restored the services.
#[test]
fn only_one_run_works_on_a_file_system_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let locks = Locks::open(dir.path().join("locks")).unwrap();
    let first = claim(&locks, UUID).unwrap();
    assert!(first.is_some());
    assert!(claim(&locks, UUID).unwrap().is_none());
    drop(first);
    assert!(claim(&locks, UUID).unwrap().is_some());
}
