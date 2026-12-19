#![allow(clippy::similar_names)]
use super::*;
use crate::exec::{Output, RoutedRunner, Runner};
use jiff::tz::TimeZone;
use std::sync::{Arc, Mutex};

/// 2026-12-12 10:00 UTC.
const NOW: i64 = 1_797_069_600;
const STATS: &str =
    "Number of regular files transferred: 1,204\nTotal transferred file size: 1,572,864 bytes\n";

fn snap(name: &str, stale: bool) -> Snapshot {
    Snapshot {
        name: name.to_owned(),
        stale,
    }
}

#[test]
fn snapshot_names_have_a_strict_shape() {
    assert!(parse_name("2026-12-12_1000").is_some());
    assert!(parse_name("2026-12-12_2400").is_none());
    assert!(parse_name("2026-02-30_1000").is_none());
    assert!(parse_name("2026-12-12-1000").is_none());
    assert!(parse_name("2026-12-12_100").is_none());
    assert!(parse_name("lost+found").is_none());
}

#[test]
fn retention_keeps_daily_weekly_and_monthly_snapshots() {
    let start = jiff::civil::date(2026, 12, 12);
    let all: Vec<Snapshot> = (0..40)
        .map(|back| {
            let d = start.checked_sub(jiff::Span::new().days(back)).unwrap();
            snap(&format!("{d}_0430"), false)
        })
        .collect();
    let plan = retention(&all, false);
    assert_eq!(plan.daily, 7);
    assert_eq!(plan.weekly, 4);
    assert!(plan.monthly >= 1);
    let kept = 40 - plan.delete.len();
    assert_eq!(kept, plan.daily + plan.weekly + plan.monthly);
    assert!(!plan.delete.contains(&"2026-12-12_0430".to_owned()));
    assert!(!plan.delete.contains(&"2026-12-06_0430".to_owned()));
    // 12-05 is the newest of its week and stays for the weekly rule.
    assert!(!plan.delete.contains(&"2026-12-05_0430".to_owned()));
    assert!(plan.delete.contains(&"2026-12-03_0430".to_owned()));
}

#[test]
fn a_stale_run_only_prunes_stale_snapshots() {
    let all = vec![
        snap("2026-12-01_0430", false),
        snap("2026-12-02_0430", true),
        snap("2026-12-03_0430", true),
        snap("2026-12-04_0430", true),
        snap("2026-12-05_0430", true),
        snap("2026-12-06_0430", true),
    ];
    let plan = retention(&all, true);
    assert_eq!(
        plan.delete,
        vec!["2026-12-02_0430".to_owned(), "2026-12-03_0430".to_owned()]
    );
}

#[test]
fn stale_snapshots_do_not_count_for_the_rules() {
    let all = vec![
        snap("2026-12-11_0430", true),
        snap("2026-12-10_0430", false),
    ];
    let plan = retention(&all, false);
    assert!(plan.delete.is_empty());
    assert_eq!(plan.daily, 1);
}

fn manifest(created: i64, aio: i64, manual: i64, extra: &str) -> String {
    format!(
        "format=1\nsession_id=abc\ncreated_at={created}\nhostname=srv\ngate=passed\nstale=no\nmax_age_seconds=129600\naio_backup_timestamp={aio}\naio_backup_run_id=A\nmanual_backup_timestamp={manual}\nmanual_backup_run_id=M\n{extra}"
    )
}

#[test]
fn a_good_manifest_passes_and_carries_the_server_times() {
    let text = manifest(
        NOW - 60,
        NOW - 7200,
        NOW - 3600,
        &format!("monitor_last_run={}\n", NOW - 600),
    );
    let m = verify_manifest(Some(&text), NOW, &TimeZone::UTC).unwrap();
    assert!(!m.stale);
    assert_eq!(m.note, None);
    assert_eq!(m.watchdog, None);
    assert_eq!(
        m.detail,
        "Server backups: manual 2026-12-12 09:00, AIO 2026-12-12 08:00"
    );
}

#[test]
fn a_manifest_that_does_not_belong_to_this_transfer_is_rejected() {
    let reason = |text: Option<&str>| {
        verify_manifest(text, NOW, &TimeZone::UTC)
            .unwrap_err()
            .reason
    };
    assert_eq!(
        reason(None),
        "the server sent no offsite manifest; the transfer was not protected by the server-side gate."
    );
    assert!(
        reason(Some(&manifest(NOW - 50_000, NOW, NOW, "")))
            .contains("not from this transfer (age 50000s)")
    );
    assert!(reason(Some(&manifest(NOW + 3600, NOW, NOW, ""))).contains("not from this transfer"));
    let failed = manifest(NOW, NOW, NOW, "").replace("gate=passed", "gate=failed");
    assert!(reason(Some(&failed)).contains("not from a passed gate"));
    let bad_id = manifest(NOW, NOW, NOW, "").replace("session_id=abc", "session_id=a b");
    assert!(reason(Some(&bad_id)).contains("malformed"));
    let bad_stale = manifest(NOW, NOW, NOW, "").replace("stale=no", "stale=maybe");
    assert!(reason(Some(&bad_stale)).contains("malformed"));
    let bad_shared = manifest(NOW, NOW, NOW, "shared_repository=maybe\n");
    assert!(reason(Some(&bad_shared)).contains("malformed"));
}

#[test]
fn the_manifest_says_whether_the_server_has_one_shared_repository() {
    let shared = |extra: &str| {
        verify_manifest(
            Some(&manifest(NOW - 60, NOW - 60, NOW - 60, extra)),
            NOW,
            &TimeZone::UTC,
        )
        .unwrap()
        .shared
    };
    assert!(shared("shared_repository=yes\n"));
    assert!(!shared("shared_repository=no\n"));
    assert!(!shared("")); // an older server
}

#[test]
fn the_manifest_names_the_folder_of_the_aio_repository() {
    let folder = |extra: &str| {
        verify_manifest(
            Some(&manifest(NOW - 60, NOW - 60, NOW - 60, extra)),
            NOW,
            &TimeZone::UTC,
        )
        .map(|m| m.aio_folder)
    };
    assert_eq!(
        folder("aio_folder=server-backup\n").unwrap(),
        "server-backup"
    );
    assert_eq!(folder("").unwrap(), "nextcloud-aio"); // an older server
    for bad in [
        "aio_folder=\n",
        "aio_folder=..\n",
        "aio_folder=a/b\n",
        "aio_folder=a b\n",
    ] {
        assert!(folder(bad).is_err(), "{bad}");
    }
}

#[test]
fn old_server_backups_make_the_transfer_stale() {
    let text = manifest(
        NOW - 60,
        NOW - 200_000,
        NOW - 3600,
        "monitor_last_run=none\n",
    );
    let m = verify_manifest(Some(&text), NOW, &TimeZone::UTC).unwrap();
    assert!(m.stale);
    assert!(
        m.note
            .unwrap()
            .starts_with("the server backups are older than the limit of 1 d 12 h: manual ")
    );
    assert_eq!(
        m.watchdog.unwrap(),
        "the AXIOM monitor on the server has never recorded a run"
    );
}

#[test]
fn an_old_monitor_run_is_a_watchdog_warning() {
    let text = manifest(NOW, NOW, NOW, &format!("monitor_last_run={}\n", NOW - 9000));
    let m = verify_manifest(Some(&text), NOW, &TimeZone::UTC).unwrap();
    assert!(
        m.watchdog
            .unwrap()
            .contains("last ran 2026-12-12 07:30 (9000s ago; limit 7200s)")
    );
}

#[test]
fn rsync_statistics_are_read_with_thousands_separators() {
    assert_eq!(parse_stats(STATS), (Some(1_572_864), Some(1204)));
    assert_eq!(parse_stats("nothing"), (None, None));
}

// ---- a whole pull against a simulated disk and server ----

#[derive(Clone)]
struct Plan0 {
    rsync_exit: i32,
    /// Statuses of the first rsync calls (then `rsync_exit`).
    rsync_script: Vec<i32>,
    /// That many first rsync calls are refused by a still running session.
    busy: u32,
    paused: bool,
    state: Option<&'static str>,
    manifest: Option<String>,
    complete: bool,
    /// Leaves out `config` or `data` of the first repository.
    without: Option<&'static str>,
    /// The server exports only the AIO repository (V-121).
    shared: bool,
}

struct Sim {
    base: Arc<RoutedRunner>,
    root: PathBuf,
    plan: Mutex<Plan0>,
}

impl Sim {
    fn mount(&self) -> PathBuf {
        self.root.join("mnt/backup")
    }
}

impl Runner for Sim {
    fn run(&self, command: &Command) -> crate::error::Result<Output> {
        let args: Vec<&str> = command.args.iter().map(String::as_str).collect();
        match (command.program.as_str(), args.as_slice()) {
            ("rsync", _) => {
                {
                    let mut plan = self.plan.lock().unwrap();
                    if plan.paused {
                        return Ok(Output::exited(
                            12,
                            "",
                            "axiom: offsite session paused: the repository is needed elsewhere; the transfer continues with the next pull.\n",
                        ));
                    }
                    if plan.busy > 0 {
                        plan.busy -= 1;
                        return Ok(Output::exited(
                            12,
                            "",
                            "axiom: offsite transfer refused: another offsite session is already active.\n",
                        ));
                    }
                }
                let plan = {
                    let mut guard = self.plan.lock().unwrap();
                    let mut plan = guard.clone();
                    if !guard.rsync_script.is_empty() {
                        plan.rsync_exit = guard.rsync_script.remove(0);
                    }
                    plan
                };
                let backup = self.mount().join("@backup");
                if plan.complete {
                    for repo in ["manual-borg", "nextcloud-aio/borg"]
                        .iter()
                        .skip(usize::from(plan.shared))
                    {
                        std::fs::create_dir_all(backup.join(repo).join("data")).unwrap();
                        std::fs::write(backup.join(repo).join("config"), "x").unwrap();
                    }
                    match plan.without {
                        Some("config") => {
                            std::fs::remove_file(backup.join("manual-borg").join("config"))
                                .unwrap();
                        }
                        Some(_) => {
                            std::fs::remove_dir(backup.join("manual-borg").join("data")).unwrap();
                        }
                        None => {}
                    }
                }
                if let Some(text) = plan.manifest {
                    std::fs::write(backup.join(MANIFEST), text).unwrap();
                }
                Ok(Output::exited(plan.rsync_exit, STATS, ""))
            }
            ("ssh", args) if args.last() == Some(&"axiom-state") => {
                let state = self.plan.lock().unwrap().state;
                Ok(state.map_or_else(
                    || Output::exited(1, "", "refused"),
                    |text| Output::exited(0, text, ""),
                ))
            }
            ("btrfs", ["subvolume", "show", _] | ["filesystem", "sync", _]) => {
                Ok(Output::exited(0, "", ""))
            }
            ("btrfs", ["property", "get", "-ts", _, "ro"]) => {
                Ok(Output::exited(0, "ro=true\n", ""))
            }
            ("btrfs", ["subvolume", "snapshot", "-r", src, dst]) => {
                std::fs::create_dir_all(dst).unwrap();
                let _ = std::fs::copy(Path::new(src).join(MANIFEST), Path::new(dst).join(MANIFEST));
                Ok(Output::exited(0, "", ""))
            }
            ("btrfs", ["subvolume", "delete", path]) => {
                std::fs::remove_dir_all(path).unwrap();
                Ok(Output::exited(0, "", ""))
            }
            _ => self.base.run(command),
        }
    }
}

struct Rig {
    dir: tempfile::TempDir,
    sim: Arc<Sim>,
    sent: Arc<Mutex<Vec<String>>>,
    said: Arc<Mutex<Vec<String>>>,
    deliver: bool,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let base = Arc::new(RoutedRunner::new());
    let mount = dir.path().join("mnt/backup");
    std::fs::create_dir_all(mount.join("@backup")).unwrap();
    std::fs::create_dir_all(mount.join("@snapshots")).unwrap();
    let shown = mount.display().to_string();
    base.route(
        &format!("mountpoint -q -- {shown}"),
        Output::exited(0, "", ""),
    );
    base.route(
        &format!("findmnt -no FSTYPE -- {shown}"),
        Output::exited(0, "btrfs\n", ""),
    );
    base.route(
        &format!("df -P -B1 -- {shown}"),
        Output::exited(
            0,
            "Filesystem 1-blocks Used Available Capacity Mounted on\n/dev/sda1 1000000000000 400000000000 600000000000 40% /mnt/backup\n",
            "",
        ),
    );
    let plan = Plan0 {
        rsync_exit: 0,
        rsync_script: Vec::new(),
        busy: 0,
        paused: false,
        state: None,
        manifest: Some(manifest(
            NOW - 30,
            NOW - 3600,
            NOW - 7200,
            &format!("monitor_last_run={}\n", NOW - 300),
        )),
        complete: true,
        without: None,
        shared: false,
    };
    Rig {
        sim: Arc::new(Sim {
            base,
            root: dir.path().to_path_buf(),
            plan: Mutex::new(plan),
        }),
        dir,
        sent: Arc::default(),
        said: Arc::default(),
        deliver: true,
    }
}

impl Rig {
    fn pull(&self) -> i32 {
        let sent = self.sent.clone();
        let said = self.said.clone();
        let deliver = self.deliver;
        let send = move |m: &str| {
            sent.lock().unwrap().push(m.to_owned());
            deliver
        };
        let say = move |m: &str| said.lock().unwrap().push(m.to_owned());
        let clock = || NOW + 90;
        let sleep = |_: Duration| {};
        // The manifest is checked against the clock at the end of the transfer.
        let pi = Pi {
            mount: crate::pi::MOUNT,
            root: self.dir.path().to_path_buf(),
            runner: self.sim.as_ref(),
            zone: TimeZone::UTC,
            clock: &clock,
            sleep: &sleep,
            link: crate::pi::Link::default(),
            send: &send,
            say: &say,
        };
        pi.pull()
    }

    fn snapshots(&self) -> Vec<String> {
        let mut names: Vec<String> =
            std::fs::read_dir(self.dir.path().join("mnt/backup/@snapshots"))
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
        names.sort();
        names
    }

    fn add_snapshot(&self, name: &str, stale: bool) {
        let path = self.dir.path().join("mnt/backup/@snapshots").join(name);
        std::fs::create_dir_all(&path).unwrap();
        if stale {
            std::fs::write(path.join(MANIFEST), "format=1\nstale=yes\n").unwrap();
        }
    }
}

#[test]
fn a_good_pull_snapshots_prunes_and_reports_success() {
    let rig = rig();
    for day in 1..=11 {
        rig.add_snapshot(&format!("2026-12-{day:02}_0430"), false);
    }
    assert_eq!(rig.pull(), 0);
    let names = rig.snapshots();
    assert!(names.contains(&"2026-12-12_1001".to_owned()), "{names:?}");
    assert!(!names.contains(&"2026-12-01_0430".to_owned()), "{names:?}");
    let sent = rig.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    let message = &sent[0];
    assert!(
        message.starts_with("✅ Offsite backup OK\nSnapshot 2026-12-12_1001 · 0 s · "),
        "{message}"
    );
    assert!(
        message.contains("Server backups: manual 2026-12-12 08:00, AIO 2026-12-12 09:00"),
        "{message}"
    );
    assert!(message.contains("Removed "), "{message}");
    assert!(
        message.contains("Transferred 1.5MB in 1204 file(s) · Disk 373GB of 932GB (40%)"),
        "{message}"
    );
}

const PROBE: &str = "ssh -p 2222 -i /home/pi/.ssh/offsite-backup -o BatchMode=yes -o ConnectTimeout=30 -o PreferredAuthentications=none -o PubkeyAuthentication=no backup-puller@example.org true";

impl Rig {
    fn pull_dry(&self) -> i32 {
        let said = self.said.clone();
        let sent = self.sent.clone();
        let say = move |m: &str| said.lock().unwrap().push(m.to_owned());
        let send = move |m: &str| {
            sent.lock().unwrap().push(m.to_owned());
            true
        };
        let clock = || NOW;
        let sleep = |_: Duration| {};
        let pi = Pi {
            mount: crate::pi::MOUNT,
            root: self.dir.path().to_path_buf(),
            runner: self.sim.as_ref(),
            zone: TimeZone::UTC,
            clock: &clock,
            sleep: &sleep,
            link: crate::pi::Link::default(),
            send: &send,
            say: &say,
        };
        pi.pull_dry()
    }
}

#[test]
fn a_dry_pull_checks_and_shows_the_plan_and_changes_nothing() {
    let rig = rig();
    for day in 1..=11 {
        rig.add_snapshot(&format!("2026-12-{day:02}_0430"), false);
    }
    let key = rig.dir.path().join("home/pi/.ssh/offsite-backup");
    std::fs::create_dir_all(key.parent().unwrap()).unwrap();
    std::fs::write(&key, "key").unwrap();
    rig.sim.base.route(
        PROBE,
        Output::exited(
            255,
            "",
            "backup-puller@example.org: Permission denied (publickey).\n",
        ),
    );
    let before = rig.snapshots();
    assert_eq!(rig.pull_dry(), 0);
    let said = rig.said.lock().unwrap().join("\n");
    assert!(said.contains("A pull could start now."), "{said}");
    assert!(said.contains("would remove 2026-12-01_0430"), "{said}");
    assert_eq!(rig.snapshots(), before, "no snapshot, none removed");
    assert!(rig.sent.lock().unwrap().is_empty(), "nothing reported");
    assert!(
        !rig.dir
            .path()
            .join("mnt/backup/@backup")
            .join(MANIFEST)
            .exists()
    );
}

#[test]
fn a_dry_pull_names_what_is_missing() {
    let rig = rig();
    // no key, and the server does not answer
    rig.sim.base.route(
        PROBE,
        Output::exited(
            255,
            "",
            "ssh: connect to host example.org port 2222: Connection timed out\n",
        ),
    );
    assert_eq!(rig.pull_dry(), 1);
    let said = rig.said.lock().unwrap().join("\n");
    assert!(said.contains("FAILED  the SSH key"), "{said}");
    assert!(
        said.contains("FAILED  backup-puller@example.org does not answer"),
        "{said}"
    );
    assert!(said.contains("2 check(s) failed"), "{said}");
}

#[test]
fn a_failed_rsync_creates_no_snapshot_and_reports_the_reason() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().rsync_exit = 23;
    assert_eq!(rig.pull(), 1);
    assert!(rig.snapshots().is_empty());
    let sent = rig.sent.lock().unwrap().clone();
    assert!(
        sent[0].starts_with(
            "⚠️ Offsite backup FAILED: rsync exit status 23. No snapshot was created."
        ),
        "{}",
        sent[0]
    );
    let evidence = rig.dir.path().join("var/lib/offsite-pull/evidence");
    assert_eq!(std::fs::read_dir(evidence).unwrap().count(), 1);
}

#[test]
fn vanished_source_files_have_their_own_reason() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().rsync_exit = 24;
    assert_eq!(rig.pull(), 1);
    assert!(rig.sent.lock().unwrap()[0].contains("vanished source files (status 24)"));
}

#[test]
fn a_transfer_without_a_manifest_is_not_accepted() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().manifest = None;
    assert_eq!(rig.pull(), 1);
    assert!(rig.snapshots().is_empty());
    assert!(rig.sent.lock().unwrap()[0].contains("the server sent no offsite manifest"));
}

#[test]
fn an_incomplete_or_locked_repository_is_not_snapshotted() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().complete = false;
    assert_eq!(rig.pull(), 1);
    assert!(rig.sent.lock().unwrap()[0].contains("is incomplete"));

    let locked = self::rig();
    let lock = locked
        .dir
        .path()
        .join("mnt/backup/@backup/manual-borg/lock.exclusive");
    std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
    std::fs::write(&lock, "").unwrap();
    // the simulated rsync leaves the lock file in place
    assert_eq!(locked.pull(), 1);
    assert!(locked.sent.lock().unwrap()[0].contains("contains a Borg exclusive lock"));
    assert!(locked.snapshots().is_empty());
}

#[test]
fn a_repository_missing_only_config_or_only_data_is_not_snapshotted() {
    for missing in ["config", "data"] {
        let rig = rig();
        rig.sim.plan.lock().unwrap().without = Some(missing);
        assert_eq!(rig.pull(), 1, "{missing}");
        assert!(
            rig.sent.lock().unwrap()[0].contains("is incomplete"),
            "{missing}"
        );
        assert!(rig.snapshots().is_empty(), "{missing}");
    }
}

#[test]
fn old_server_backups_give_a_stale_snapshot_that_keeps_the_good_ones() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().manifest = Some(manifest(
        NOW - 30,
        NOW - 300_000,
        NOW - 7200,
        &format!("monitor_last_run={}\n", NOW - 300),
    ));
    rig.add_snapshot("2026-12-10_0430", false);
    assert_eq!(rig.pull(), 0);
    let sent = rig.sent.lock().unwrap().clone();
    assert!(
        sent[0].starts_with("⚠️ Offsite backup STALE: the server backups are older than the limit"),
        "{}",
        sent[0]
    );
    assert!(sent[0].contains("The snapshot is marked stale; the good snapshots were kept."));
    assert!(rig.snapshots().contains(&"2026-12-10_0430".to_owned()));
    let manifest = std::fs::read_to_string(
        rig.dir
            .path()
            .join("mnt/backup/@snapshots/2026-12-12_1001")
            .join(MANIFEST),
    )
    .unwrap();
    assert!(manifest.contains("stale=yes"));
}

#[test]
fn a_silent_monitor_only_adds_a_warning() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().manifest = Some(manifest(
        NOW - 30,
        NOW - 3600,
        NOW - 7200,
        "monitor_last_run=none\n",
    ));
    assert_eq!(rig.pull(), 0);
    assert!(rig.sent.lock().unwrap()[0].starts_with(
        "⚠️ Offsite backup OK, but the AXIOM monitor on the server has never recorded a run\n"
    ));
}

#[test]
fn an_undeliverable_report_ends_with_status_4_and_evidence() {
    let mut rig = rig();
    rig.deliver = false;
    assert_eq!(rig.pull(), 4);
    let evidence = rig.dir.path().join("var/lib/offsite-pull/evidence");
    let file = std::fs::read_dir(evidence)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let text = std::fs::read_to_string(file).unwrap();
    assert!(text.contains("the report could not be delivered (result status 4)"));
}

#[test]
fn a_second_start_does_nothing_and_ends_with_status_3() {
    let rig = rig();
    let pi_lock = {
        let locks = crate::lock::Locks::open(rig.dir.path().join("run")).unwrap();
        locks
            .acquire("offsite-pull", crate::lock::Mode::Exclusive, Duration::ZERO)
            .unwrap()
    };
    assert!(pi_lock.is_some());
    assert_eq!(rig.pull(), 3);
    assert_eq!(
        rig.said.lock().unwrap()[0],
        "offsite-pull: another run is still active; this start does nothing."
    );
    assert!(rig.sent.lock().unwrap().is_empty());
}

#[test]
fn a_missing_disk_is_reported_with_the_block_devices() {
    let rig = rig();
    let shown = rig.dir.path().join("mnt/backup").display().to_string();
    rig.sim.base.route(
        &format!("mountpoint -q -- {shown}"),
        Output::exited(1, "", ""),
    );
    rig.sim
        .base
        .route(&format!("mount {shown}"), Output::exited(32, "", ""));
    rig.sim
        .base
        .route("lsblk", Output::exited(0, "sda 931G\n", ""));
    assert_eq!(rig.pull(), 1);
    assert!(rig.sent.lock().unwrap()[0].starts_with(&format!(
        "⚠️ Offsite backup FAILED: the backup disk is not mounted at {}. sda 931G",
        crate::pi::MOUNT
    )));
}

#[test]
fn a_second_start_within_a_minute_does_not_overwrite_a_snapshot() {
    let rig = rig();
    rig.add_snapshot("2026-12-12_1001", false);
    assert_eq!(rig.pull(), 1);
    assert!(rig.sent.lock().unwrap()[0].contains("already exists (second start within a minute?)"));
}

fn pull_with_sleeps(rig: &Rig, sleeps: &Mutex<Vec<Duration>>) -> i32 {
    let sent = rig.sent.clone();
    let send = move |m: &str| {
        sent.lock().unwrap().push(m.to_owned());
        true
    };
    let said = rig.said.clone();
    let say = move |m: &str| said.lock().unwrap().push(m.to_owned());
    let clock = || NOW + 90;
    let sleep = |d: Duration| sleeps.lock().unwrap().push(d);
    let pi = Pi {
        mount: crate::pi::MOUNT,
        root: rig.dir.path().to_path_buf(),
        runner: rig.sim.as_ref(),
        zone: TimeZone::UTC,
        clock: &clock,
        sleep: &sleep,
        link: crate::pi::Link::default(),
        send: &send,
        say: &say,
    };
    pi.pull()
}

#[test]
fn a_broken_connection_is_resumed_and_only_a_warning() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().rsync_script = vec![255, 12];
    let sleeps = Mutex::new(Vec::new());
    assert_eq!(pull_with_sleeps(&rig, &sleeps), 0);
    assert_eq!(
        *sleeps.lock().unwrap(),
        [TRANSFER_PAUSES[0], TRANSFER_PAUSES[1]]
    );
    assert_eq!(
        rig.snapshots().len(),
        1,
        "the snapshot exists after the resume"
    );
    let sent = rig.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0].starts_with("⚠️ Offsite backup OK, but the connection broke (10:01 (status 255), 10:01 (status 12)); the transfer was resumed and finished with attempt 3"),
        "{}",
        sent[0]
    );
}

#[test]
fn a_busy_server_or_nothing_new_ends_the_unattended_pull_quietly() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().state = Some("busy=yes backup=1000\n");
    let sleeps = Mutex::new(Vec::new());
    assert_eq!(pull_with_sleeps(&rig, &sleeps), 0);
    assert!(rig.snapshots().is_empty());
    assert!(
        rig.said
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("server is busy"))
    );
    // A pull that went through remembers the backup it fetched.
    rig.sim.plan.lock().unwrap().state = Some("busy=no backup=1000\n");
    assert_eq!(
        pull_with_sleeps(&rig, &sleeps),
        0,
        "{:?}",
        rig.said.lock().unwrap()
    );
    assert_eq!(rig.snapshots().len(), 1);
    // The same backup again: nothing to fetch.
    assert_eq!(pull_with_sleeps(&rig, &sleeps), 0);
    assert_eq!(rig.snapshots().len(), 1);
    assert!(
        rig.said
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("no new backup"))
    );
    // A newer one is fetched.
    rig.sim.plan.lock().unwrap().state = Some("busy=no backup=2000\n");
    let _ = std::fs::remove_dir_all(rig.dir.path().join("mnt/backup/@snapshots"));
    std::fs::create_dir_all(rig.dir.path().join("mnt/backup/@snapshots")).unwrap();
    assert_eq!(pull_with_sleeps(&rig, &sleeps), 0);
    assert_eq!(rig.snapshots().len(), 1);
}

#[test]
fn a_session_paused_by_the_server_ends_quietly_without_a_snapshot() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().paused = true;
    let sleeps = Mutex::new(Vec::new());
    assert_eq!(pull_with_sleeps(&rig, &sleeps), 0);
    assert!(sleeps.lock().unwrap().is_empty());
    assert!(rig.snapshots().is_empty());
    assert!(rig.sent.lock().unwrap().is_empty());
}

#[test]
fn a_server_busy_with_an_old_session_is_not_a_broken_connection() {
    let rig = rig();
    // More refusals than there are attempts: they must not use any up.
    rig.sim.plan.lock().unwrap().busy = 8;
    let sleeps = Mutex::new(Vec::new());
    assert_eq!(pull_with_sleeps(&rig, &sleeps), 0);
    assert_eq!(*sleeps.lock().unwrap(), [BUSY_PAUSE; 8]);
    assert_eq!(rig.snapshots().len(), 1);
    let sent = rig.sent.lock().unwrap().clone();
    assert!(!sent[0].contains("broke"), "{}", sent[0]);
}

#[test]
fn a_server_that_stays_busy_ends_with_the_time_limit() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().busy = u32::MAX;
    let now = Mutex::new(NOW + 90);
    let sent = rig.sent.clone();
    let send = move |m: &str| {
        sent.lock().unwrap().push(m.to_owned());
        true
    };
    let say = |_: &str| {};
    let clock = || *now.lock().unwrap();
    let sleep = |d: Duration| *now.lock().unwrap() += i64::try_from(d.as_secs()).unwrap();
    let pi = Pi {
        mount: crate::pi::MOUNT,
        root: rig.dir.path().to_path_buf(),
        runner: rig.sim.as_ref(),
        zone: TimeZone::UTC,
        clock: &clock,
        sleep: &sleep,
        link: crate::pi::Link::default(),
        send: &send,
        say: &say,
    };
    assert_eq!(pi.pull(), 1);
    assert!(rig.snapshots().is_empty());
    let sent = rig.sent.lock().unwrap().clone();
    assert!(sent[0].contains("stayed busy"), "{}", sent[0]);
}

#[test]
fn a_connection_that_keeps_breaking_ends_after_all_attempts() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().rsync_exit = 255;
    let sleeps = Mutex::new(Vec::new());
    assert_eq!(pull_with_sleeps(&rig, &sleeps), 1);
    assert_eq!(sleeps.lock().unwrap().len(), TRANSFER_PAUSES.len());
    assert!(rig.snapshots().is_empty());
    let sent = rig.sent.lock().unwrap().clone();
    assert!(
        sent[0].starts_with(
            "⚠️ Offsite backup FAILED: the connection kept breaking: 6 attempt(s) failed"
        ),
        "{}",
        sent[0]
    );
}

#[test]
fn other_rsync_failures_are_not_repeated() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().rsync_exit = 23;
    let sleeps = Mutex::new(Vec::new());
    assert_eq!(pull_with_sleeps(&rig, &sleeps), 1);
    assert!(sleeps.lock().unwrap().is_empty());
}

#[test]
fn a_server_with_one_shared_repository_needs_no_manual_one() {
    // absent, or only the empty mount point folder of the export
    for empty_folder in [false, true] {
        let rig = rig();
        {
            let mut plan = rig.sim.plan.lock().unwrap();
            plan.shared = true;
            plan.manifest = plan
                .manifest
                .take()
                .map(|m| format!("{m}shared_repository=yes\n"));
        }
        if empty_folder {
            std::fs::create_dir_all(rig.dir.path().join("mnt/backup/@backup/manual-borg")).unwrap();
        }
        assert_eq!(rig.pull(), 0, "{empty_folder}");
        assert_eq!(rig.snapshots().len(), 1, "{empty_folder}");
    }
}

#[test]
fn without_the_shared_flag_an_empty_manual_repository_is_still_incomplete() {
    // an older server, or a server with two repositories whose export failed
    let rig = rig();
    rig.sim.plan.lock().unwrap().shared = true;
    std::fs::create_dir_all(rig.dir.path().join("mnt/backup/@backup/manual-borg")).unwrap();
    assert_eq!(rig.pull(), 1);
    assert!(rig.sent.lock().unwrap()[0].contains("is incomplete"));
    assert!(rig.snapshots().is_empty());
}

#[test]
fn a_long_transfer_does_not_make_the_server_monitor_look_stale() {
    let text = manifest(
        NOW - 8400,
        NOW - 9000,
        NOW - 9000,
        &format!("monitor_last_run={}\n", NOW - 8960),
    );
    let m = verify_manifest(Some(&text), NOW, &TimeZone::UTC).unwrap();
    assert_eq!(m.watchdog, None);
}

#[test]
fn a_pull_says_each_step_while_it_runs() {
    let rig = rig();
    assert_eq!(rig.pull(), 0);
    let said = rig.said.lock().unwrap().join("\n");
    let mut at = 0;
    for step in [
        "no other pull is running",
        "backup disk ready",
        "transfer from the server started",
        "transfer finished: 1.5MB in 1204 file(s)",
        "manifest of the server checked",
        "backup complete",
        "created, retention follows",
        "✅ Offsite backup OK",
    ] {
        let found = said[at..].find(step);
        assert!(found.is_some(), "{step} (in this order): {said}");
        at += found.unwrap();
    }
    assert!(
        said.lines().next().unwrap().starts_with("10:01:30 "),
        "{said}"
    );
}
