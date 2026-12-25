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
struct Sim {
    mounted_again: AtomicBool,
    busy: bool,
    mount_fails: bool,
    calls: Mutex<Vec<String>>,
}

impl Sim {
    fn new() -> Self {
        Self {
            mounted_again: AtomicBool::new(false),
            busy: false,
            mount_fails: false,
            calls: Mutex::new(Vec::new()),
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
            l if l.starts_with("blkid") => ok("/dev/sda1\n/dev/sdc1\n"),
            l if l.starts_with("umount") && self.busy => {
                Ok(Output::exited(32, "", "target is busy"))
            }
            "mount -- /mnt/data" if self.mount_fails => Ok(Output::exited(32, "", "no")),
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
fn it_acts_only_after_the_device_stayed_for_ten_minutes_and_once_a_day() {
    let (rig, sim) = (Rig::new(), Sim::new());
    assert!(matches!(rig.step(&sim, NOW), Step::Wait(why) if why.contains("ten minutes")));
    assert!(matches!(rig.step(&sim, NOW + 599), Step::Wait(_)));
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
    assert!(matches!(rig.step(&sim, NOW + 700), Step::Wait(why) if why.contains("in a day")));
}

#[test]
fn a_rejoin_mounts_again_then_mirrors_scrubs_and_resets_the_counters() {
    let (rig, sim) = (Rig::new(), Sim::new());
    rig.step(&sim, NOW);
    rig.bench
        .write("var/lib/axiom/btrfs-accepted", &format!("{UUID}=3\n"));
    assert!(rig.run(&sim, NOW + 600).is_ok());
    assert_eq!(sim.called("umount -- /mnt/data"), 1);
    assert_eq!(sim.called("mount -- /mnt/data"), 1);
    assert_eq!(sim.called("umount -l"), 0);
    // What was written meanwhile stands on one device only.
    rig.bench
        .write(&format!("sys/fs/btrfs/{UUID}/allocation/data/single/x"), "");
    assert_eq!(rig.step(&sim, NOW + 700), Step::Check);
    let clean = |_: &str| 0;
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
