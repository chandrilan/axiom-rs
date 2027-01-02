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
        "Server backups: AXIOM 2026-12-12 09:00, AIO 2026-12-12 08:00"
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
            .starts_with("the server backups are older than the limit of 1 d 12 h: AXIOM ")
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
#[allow(clippy::struct_excessive_bools)]
struct Plan0 {
    rsync_exit: i32,
    /// What the server says instead of serving.
    refusal: Option<&'static str>,
    paused: bool,
    state: Option<&'static str>,
    manifest: Option<String>,
    complete: bool,
    /// Leaves out `config` or `data` of the first repository.
    without: Option<&'static str>,
    /// Up to 0.15.0: takes the version, answers nothing.
    old_server: bool,
    /// The update of this machine does not get through.
    update_fails: bool,
}

struct Sim {
    base: Arc<RoutedRunner>,
    root: PathBuf,
    plan: Mutex<Plan0>,
    /// The results the server heard.
    told: Mutex<Vec<String>>,
    /// The open ports it heard.
    ports: Mutex<Vec<String>>,
    /// How often it was asked.
    asked: Mutex<Vec<String>>,
    updated: std::sync::atomic::AtomicUsize,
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
                    let plan = self.plan.lock().unwrap();
                    if plan.paused {
                        return Ok(Output::exited(
                            12,
                            "",
                            "axiom: offsite session paused: the repository is needed elsewhere; the transfer continues with the next pull.\n",
                        ));
                    }
                    if let Some(text) = plan.refusal {
                        return Ok(Output::exited(12, "", text));
                    }
                }
                let plan = self.plan.lock().unwrap().clone();
                let backup = self.mount().join("@backup");
                if plan.complete {
                    {
                        let repo = "nextcloud-aio/borg";
                        std::fs::create_dir_all(backup.join(repo).join("data")).unwrap();
                        std::fs::write(backup.join(repo).join("config"), "x").unwrap();
                    }
                    match plan.without {
                        Some("config") => {
                            std::fs::remove_file(backup.join("nextcloud-aio/borg").join("config"))
                                .unwrap();
                        }
                        Some(_) => {
                            std::fs::remove_dir(backup.join("nextcloud-aio/borg").join("data"))
                                .unwrap();
                        }
                        None => {}
                    }
                }
                if let Some(text) = plan.manifest {
                    std::fs::write(backup.join(MANIFEST), text).unwrap();
                }
                Ok(Output::exited(plan.rsync_exit, STATS, ""))
            }
            ("axiom", ["self-update", "--version", _] | ["setup"]) => {
                self.updated
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let fails = self.plan.lock().unwrap().update_fails;
                let why = if fails { UPDATE_REFUSED } else { "" };
                Ok(Output::exited(i32::from(fails), "", why))
            }
            ("ssh", args)
                if args
                    .last()
                    .is_some_and(|r| *r == "axiom-state" || r.starts_with("axiom-hello ")) =>
            {
                let request = args.last().unwrap().to_string();
                self.asked.lock().unwrap().push(request.clone());
                let plan = self.plan.lock().unwrap();
                if plan.old_server && request != "axiom-state" {
                    return Ok(Output::exited(0, "", ""));
                }
                let state = plan.state;
                Ok(state.map_or_else(
                    || Output::exited(1, "", "refused"),
                    |text| Output::exited(0, text, ""),
                ))
            }
            ("ssh", args) if args.last().is_some_and(|r| r.starts_with("axiom-ports ")) => {
                let told = args.last().unwrap().to_string();
                self.ports.lock().unwrap().push(told);
                Ok(Output::exited(0, "", ""))
            }
            ("ssh", args) if args.last().is_some_and(|r| r.starts_with("axiom-result ")) => {
                let told = args.last().unwrap().to_string();
                self.told.lock().unwrap().push(told);
                Ok(Output::exited(0, "", ""))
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

/// SSH and HTTPS are open; there is no IPv6.
fn knock(host: &str, port: u16, six: bool) -> Option<bool> {
    assert_eq!(host, "example.org");
    (!six).then_some([443, 2222].contains(&port))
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
        refusal: None,
        paused: false,
        update_fails: false,
        state: None,
        old_server: false,
        manifest: Some(manifest(
            NOW - 30,
            NOW - 3600,
            NOW - 7200,
            &format!("monitor_last_run={}\n", NOW - 300),
        )),
        complete: true,
        without: None,
    };
    Rig {
        sim: Arc::new(Sim {
            base,
            root: dir.path().to_path_buf(),
            plan: Mutex::new(plan),
            told: Mutex::default(),
            ports: Mutex::default(),
            asked: Mutex::default(),
            updated: std::sync::atomic::AtomicUsize::default(),
        }),
        dir,
        sent: Arc::default(),
        said: Arc::default(),
        deliver: true,
    }
}

impl Rig {
    fn pull(&self) -> i32 {
        self.pull_at(NOW + 90)
    }

    /// The single failure of this rig: kept as evidence, no message.
    fn fails_with(&self, reason: &str) {
        assert_eq!(self.pull(), EXIT_RETRY);
        assert!(self.sent.lock().unwrap().is_empty(), "too early to alert");
        let said = self.said.lock().unwrap().join("\n");
        assert!(said.contains(reason), "{said}");
    }

    fn pull_at(&self, now: i64) -> i32 {
        let sent = self.sent.clone();
        let said = self.said.clone();
        let deliver = self.deliver;
        let send = move |m: &str| {
            sent.lock().unwrap().push(m.to_owned());
            deliver
        };
        let say = move |m: &str| said.lock().unwrap().push(m.to_owned());
        let clock = || now;
        let sleep = |_: Duration| {};
        // The manifest is checked against the clock at the end of the transfer.
        let pi = Pi {
            mount: crate::pi::MOUNT,
            root: self.dir.path().to_path_buf(),
            runner: self.sim.as_ref(),
            zone: TimeZone::UTC,
            clock: &clock,
            sleep: &sleep,
            link: link(),
            knock: &knock,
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
    assert_eq!(
        rig.sim.told.lock().unwrap().as_slice(),
        [
            "axiom-result status=ok snapshot=2026-12-12_1001 seconds=0 kept=9 bytes=1572864 disk=40 used=400000000000 free=600000000000"
        ]
    );
    // Good news is a line in the nightly message of the server (V-189).
    assert!(rig.sent.lock().unwrap().is_empty());
    let names = rig.snapshots();
    assert!(names.contains(&"2026-12-12_1001".to_owned()), "{names:?}");
    assert!(!names.contains(&"2026-12-01_0430".to_owned()), "{names:?}");
    let said = rig.said.lock().unwrap().join("\n");
    for part in [
        "✅ Offsite backup OK\nNew copy: 2026-12-12 10:01, 9 kept (",
        "Server backups: AXIOM 2026-12-12 08:00, AIO 2026-12-12 09:00",
        "Transferred: 1.5MB in 1204 file(s) in 0 s\nDisk 373GB of 932GB (40%)",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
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
            link: link(),
            knock: &knock,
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
    assert!(said.contains("[fail] the SSH key"), "{said}");
    assert!(
        said.contains("[fail] backup-puller@example.org does not answer"),
        "{said}"
    );
    assert!(said.contains("2 check(s) failed"), "{said}");
}

#[test]
fn a_failed_rsync_creates_no_snapshot_and_reports_the_reason() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().rsync_exit = 23;
    rig.fails_with("⚠️ Offsite backup FAILED\nReason: rsync ended with status 23.\nFailing: 1 pull failed, since 2026-12-12 10:01");
    assert!(rig.snapshots().is_empty());
    assert_eq!(
        rig.sim.told.lock().unwrap().as_slice(),
        ["axiom-result status=failed count=1 reason=rsync ended with status 23."]
    );
    let evidence = rig.dir.path().join("var/lib/offsite-pull/evidence");
    assert_eq!(std::fs::read_dir(evidence).unwrap().count(), 1);
}

#[test]
fn vanished_source_files_have_their_own_reason() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().rsync_exit = 24;
    rig.fails_with("the files on the server changed during the transfer (rsync status 24)");
}

#[test]
fn a_transfer_without_a_manifest_is_not_accepted() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().manifest = None;
    rig.fails_with("the server sent no offsite manifest");
    assert!(rig.snapshots().is_empty());
}

#[test]
fn an_incomplete_or_locked_repository_is_not_snapshotted() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().complete = false;
    rig.fails_with("is incomplete");

    let locked = self::rig();
    let lock = locked
        .dir
        .path()
        .join("mnt/backup/@backup/nextcloud-aio/borg/lock.exclusive");
    std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
    std::fs::write(&lock, "").unwrap();
    // the simulated rsync leaves the lock file in place
    locked.fails_with("contains a Borg exclusive lock");
    assert!(locked.snapshots().is_empty());
}

#[test]
fn a_repository_missing_only_config_or_only_data_is_not_snapshotted() {
    for missing in ["config", "data"] {
        let rig = rig();
        rig.sim.plan.lock().unwrap().without = Some(missing);
        rig.fails_with("is incomplete");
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
        sent[0].starts_with(
            "⚠️ Offsite backup is outdated\nReason: the server backups are older than the limit"
        ),
        "{}",
        sent[0]
    );
    assert!(sent[0].contains("marked as stale; the good ones were kept"));
    assert!(rig.sim.told.lock().unwrap()[0].starts_with("axiom-result status=stale "));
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
        "⚠️ The monitor of the server is silent\nReason: the AXIOM monitor on the server has never recorded a run\nOffsite backup: OK, new copy 2026-12-12 10:01\n"
    ));
}

#[test]
fn an_undeliverable_report_ends_with_status_4_and_evidence() {
    let mut rig = rig();
    rig.deliver = false;
    rig.sim.plan.lock().unwrap().rsync_exit = 255;
    assert_eq!(rig.pull(), EXIT_RETRY);
    assert_eq!(rig.pull(), EXIT_RETRY);
    assert_eq!(rig.pull_at(NOW + 90 + 1800), 4);
    let evidence = rig.dir.path().join("var/lib/offsite-pull/evidence");
    assert!(std::fs::read_dir(evidence).unwrap().any(|file| {
        std::fs::read_to_string(file.unwrap().path())
            .unwrap()
            .contains("the report could not be delivered (result status 4)")
    }));
    // Not delivered, so the next failure tries again.
    assert_eq!(rig.pull_at(NOW + 90 + 1800), 4);
    assert_eq!(rig.sent.lock().unwrap().len(), 2);
}

#[test]
fn a_second_start_does_nothing_and_is_busy_but_a_broken_lock_is_a_failure() {
    let rig = rig();
    let pi_lock = {
        let locks = crate::lock::Locks::open(rig.dir.path().join("run")).unwrap();
        locks
            .acquire("offsite-pull", crate::lock::Mode::Exclusive, Duration::ZERO)
            .unwrap()
    };
    assert!(pi_lock.is_some());
    assert_eq!(rig.pull(), EXIT_BUSY);
    assert_eq!(
        rig.said.lock().unwrap()[0],
        "offsite-pull: another run is still active; this start does nothing."
    );
    assert!(rig.sent.lock().unwrap().is_empty());
    drop(pi_lock);
    // The lock directory cannot be used: that must not pass as "busy".
    let run = rig.dir.path().join("run");
    std::fs::remove_dir_all(&run).unwrap();
    std::fs::write(&run, "").unwrap();
    assert_eq!(rig.pull(), EXIT_RETRY);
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
    rig.fails_with(&format!(
        "Reason: the backup disk is not mounted at {}.",
        crate::pi::MOUNT
    ));
}

#[test]
fn a_second_start_within_a_minute_gets_its_seconds_in_the_name() {
    let rig = rig();
    rig.add_snapshot("2026-12-12_1001", false);
    assert_eq!(rig.pull(), 0);
    let names = rig.snapshots();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(names[1].starts_with("2026-12-12_1001") && names[1].len() == 17);
    assert!(parse_name(&names[1]).is_some());
}

#[test]
fn a_broken_connection_is_left_to_the_next_start_and_half_an_hour_of_them_alerts() {
    let rig = rig();
    let config = rig.dir.path().join("etc/axiom");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("config.toml"), "ROLES = [\"storage-node\"]\n").unwrap();
    rig.add_snapshot("2026-12-11_0430", false);
    rig.sim.plan.lock().unwrap().rsync_exit = 12;
    let quarter = 900;
    let first = NOW + 90;
    assert_eq!(rig.pull_at(first), EXIT_RETRY);
    assert_eq!(rig.pull_at(first + quarter), EXIT_RETRY);
    assert!(rig.sent.lock().unwrap().is_empty());
    assert_eq!(rig.pull_at(first + 2 * quarter), 1);
    let sent = rig.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    let file = "\nEvidence: ";
    let (message, evidence) = sent[0].split_once(file).unwrap();
    assert_eq!(
        message,
        "⚠️ Offsite backup FAILED\nReason: the connection broke (rsync status 12).\nFailing: 3 pulls in a row failed, since 2026-12-12 10:01\nLast good copy: 2026-12-11 04:30\nNext: tried again with the next start (every 5m at :02)"
    );
    assert!(!evidence.contains('\n'), "no raw output: {evidence}");
    // Reminded once a day, not at every start.
    assert_eq!(rig.pull_at(first + 3 * quarter), 1);
    assert_eq!(rig.sent.lock().unwrap().len(), 1);
    assert_eq!(rig.pull_at(first + 2 * quarter + REMIND_AFTER), 1);
    assert_eq!(rig.sent.lock().unwrap().len(), 2);
    // Over: an all-clear, and the count starts anew.
    rig.sim.plan.lock().unwrap().rsync_exit = 0;
    assert_eq!(rig.pull(), 0);
    let sent = rig.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 3);
    assert!(
        sent[2].starts_with(
            "🟢 Offsite backup works again\nNew copy: 2026-12-12 10:01\nFailed before: 5 pulls in a row, since 2026-12-12 10:01"
        ),
        "{}",
        sent[2]
    );
    rig.sim.plan.lock().unwrap().rsync_exit = 12;
    assert_eq!(rig.pull_at(first + 90 * quarter), EXIT_RETRY);
    assert_eq!(rig.sent.lock().unwrap().len(), 3);
}

#[test]
fn an_all_clear_that_comes_later_counts_no_pulls() {
    let mut rig = rig();
    rig.sim.plan.lock().unwrap().rsync_exit = 12;
    for quarter in 0..3 {
        rig.pull_at(NOW + 90 + quarter * 900);
    }
    rig.sim.plan.lock().unwrap().rsync_exit = 0;
    rig.deliver = false;
    rig.pull();
    rig.deliver = true;
    rig.pull();
    let sent = rig.sent.lock().unwrap();
    let last = sent.last().unwrap();
    assert!(
        last.contains("works again") && last.contains("\nFailed before: since 2026-12-12 10:01"),
        "{last}"
    );
}

#[test]
fn failures_within_minutes_do_not_alert_and_do_not_add_up_over_days() {
    let rig = rig();
    let fails = |status| rig.sim.plan.lock().unwrap().rsync_exit = status;
    let state = |text| rig.sim.plan.lock().unwrap().state = text;
    state(Some("busy=no backup=1000\n"));
    assert_eq!(rig.pull_at(NOW + 90), 0);
    // The router is away for a quarter of an hour.
    let away = |from: i64, starts: i64| {
        state(None);
        fails(255);
        (0..starts)
            .map(|n| rig.pull_at(from + n * 300))
            .collect::<Vec<_>>()
    };
    assert_eq!(away(NOW + 3600, 4), [EXIT_RETRY; 4]);
    state(Some("busy=no backup=1000\n"));
    assert_eq!(rig.pull_at(NOW + 5400), 0);
    assert_eq!(away(NOW + 90_000, 4), [EXIT_RETRY; 4]);
    assert!(rig.sent.lock().unwrap().is_empty());
    // It stays away: one alert after half an hour, and an all-clear without
    // a new copy.
    assert_eq!(rig.pull_at(NOW + 90_000 + 1800), 1);
    state(Some("busy=no backup=1000\n"));
    assert_eq!(rig.pull_at(NOW + 92_100), 0);
    let sent = rig.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 2);
    assert!(sent[1].contains("nothing new to fetch"), "{}", sent[1]);
}

#[test]
fn one_connection_is_enough_unless_the_server_is_older() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().state = Some("busy=yes backup=1000\n");
    assert_eq!(rig.pull(), 0);
    let hello = format!("axiom-hello {}", env!("CARGO_PKG_VERSION"));
    assert_eq!(*rig.sim.asked.lock().unwrap(), std::slice::from_ref(&hello));
    rig.sim.plan.lock().unwrap().old_server = true;
    assert_eq!(rig.pull(), 0);
    assert_eq!(
        *rig.sim.asked.lock().unwrap(),
        [hello.clone(), hello, "axiom-state".to_owned()]
    );
    assert!(rig.snapshots().is_empty(), "busy in both cases");
}

#[test]
fn a_single_drop_leaves_no_trace_after_the_next_good_pull() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().rsync_exit = 255;
    assert_eq!(rig.pull(), EXIT_RETRY);
    rig.sim.plan.lock().unwrap().rsync_exit = 0;
    assert_eq!(rig.pull(), 0);
    assert!(rig.sent.lock().unwrap().is_empty());
    assert!(
        !rig.dir
            .path()
            .join("var/lib/offsite-pull/failures")
            .exists()
    );
}

#[test]
fn a_busy_server_or_nothing_new_ends_the_unattended_pull_quietly() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().state = Some("busy=yes backup=1000\n");
    assert_eq!(rig.pull(), 0);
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
    assert_eq!(rig.pull(), 0, "{:?}", rig.said.lock().unwrap());
    assert_eq!(rig.snapshots().len(), 1);
    // The same backup again: nothing to fetch.
    assert_eq!(rig.pull(), 0);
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
    assert_eq!(rig.pull(), 0);
    assert_eq!(rig.snapshots().len(), 1);
}

#[test]
fn a_session_paused_by_the_server_ends_quietly_without_a_snapshot() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().paused = true;
    assert_eq!(rig.pull(), 0);
    assert!(rig.snapshots().is_empty());
    assert!(rig.sent.lock().unwrap().is_empty());
}

#[test]
fn what_a_paused_session_brought_counts_too() {
    // I-7: rsync names only its own session.
    let rig = rig();
    assert_eq!(rig.pull(), 0);
    // Brought by a session that was paused: rsync says nothing of it.
    let data = rig.sim.mount().join("@backup/nextcloud-aio/borg/data");
    std::fs::write(data.join("1"), vec![0_u8; 3_000_000]).unwrap();
    assert_eq!(rig.pull(), 0);
    let told = rig.sim.told.lock().unwrap().clone();
    let last = told.last().unwrap();
    assert!(!last.contains("bytes=1572864"), "{last}");
}

#[test]
fn a_server_that_is_occupied_ends_the_pull_quietly_and_counts_nothing() {
    for text in [
        "axiom: offsite transfer refused: another offsite session is already active.\n",
        "axiom: offsite transfer postponed: a full repository check runs.\n",
    ] {
        let rig = rig();
        rig.sim.plan.lock().unwrap().refusal = Some(text);
        for _ in 0..4 {
            assert_eq!(rig.pull(), 0, "{text}");
        }
        assert!(rig.sent.lock().unwrap().is_empty());
        assert!(rig.sim.told.lock().unwrap().is_empty());
        assert!(rig.snapshots().is_empty());
    }
}

#[test]
fn a_refusal_names_the_reason_of_the_server() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().refusal =
        Some("axiom: offsite transfer refused: No confirmed backup is recorded.\n");
    rig.fails_with("Reason: the server refused the transfer. No confirmed backup is recorded.");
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

#[test]
fn the_age_limit_of_the_manifest_follows_the_session_limit_of_the_server() {
    // V-248: a session limit above 12 h must not fail a long transfer.
    let accepts = |age: i64, extra: &str| {
        let text = manifest(NOW - age, NOW - age, NOW - age, extra);
        verify_manifest(Some(&text), NOW, &TimeZone::UTC).is_ok()
    };
    assert!(accepts(50_000, "max_session_seconds=72000\n"));
    assert!(accepts(75_000, "max_session_seconds=72000\n"));
    assert!(!accepts(76_000, "max_session_seconds=72000\n"));
    // A short limit, or an older server without the field: 12 h as before.
    assert!(accepts(43_000, "max_session_seconds=600\n"));
    assert!(!accepts(50_000, "max_session_seconds=600\n"));
    assert!(!accepts(50_000, ""));
    assert!(!accepts(60, "max_session_seconds=x\n"));
}

/// The link of a configured Pi.
fn link() -> crate::pi::Link {
    crate::pi::Link {
        target: "backup-puller@example.org".to_owned(),
        port: "2222".to_owned(),
        ..crate::pi::Link::default()
    }
}

#[test]
fn a_server_without_aio_sends_no_time_of_it() {
    // V-298: only the explicit `aio=off` replaces the time.
    let text = |created: i64, manual: i64| {
        manifest(created, 0, manual, "")
            .replace("aio_backup_timestamp=0\naio_backup_run_id=A\n", "aio=off\n")
    };
    let judge = |text: &str| verify_manifest(Some(text), NOW, &TimeZone::UTC);
    let good = judge(&text(NOW - 60, NOW - 3600)).unwrap();
    assert!(!good.stale);
    assert_eq!(good.detail, "Server backups: AXIOM 2026-12-12 09:00");
    let old = judge(&text(NOW - 60, NOW - 200_000)).unwrap();
    assert!(old.stale);
    assert!(!old.note.unwrap().contains("AIO"));
    let missing = text(NOW - 60, NOW - 3600).replace("aio=off\n", "");
    assert!(judge(&missing).is_err());
}

#[test]
fn the_ports_of_the_server_are_tried_once_a_day_when_there_is_nothing_to_fetch() {
    let rig = rig();
    let state = |text| rig.sim.plan.lock().unwrap().state = Some(text);
    state("busy=no backup=1000 ports=443,8448\n");
    assert_eq!(rig.pull(), 0);
    // The fetch comes first; the check waits for a quiet start.
    assert!(rig.sim.ports.lock().unwrap().is_empty());
    assert_eq!(rig.pull(), 0);
    assert_eq!(rig.pull(), 0);
    let told = rig.sim.ports.lock().unwrap().clone();
    assert_eq!(told, ["axiom-ports checked=30 v4=443,2222"]);
    assert_eq!(rig.pull_at(NOW + 86_400), 0);
    assert_eq!(rig.sim.ports.lock().unwrap().len(), 2);
    // A server that does not name its ports does not want the answer.
    state("busy=no backup=1000\n");
    assert_eq!(rig.pull_at(NOW + 3 * 86_400), 0);
    assert_eq!(rig.sim.ports.lock().unwrap().len(), 2);
}

#[test]
fn a_newer_server_makes_the_pi_update_itself_once() {
    let rig = rig();
    rig.sim.plan.lock().unwrap().state = Some("busy=yes backup=1000 version=999.0.0\n");
    let updates = || rig.sim.updated.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(rig.pull(), 0);
    assert_eq!(rig.pull(), 0);
    assert_eq!(updates(), 1, "once, not at every start");
    let asked = rig.sim.asked.lock().unwrap().clone();
    assert_eq!(
        asked[1], "axiom-hello 999.0.0",
        "told right after the update"
    );
    // The same or an older version changes nothing.
    rig.sim.plan.lock().unwrap().state = Some("busy=yes backup=1000 version=0.1.0\n");
    assert_eq!(rig.pull(), 0);
    assert_eq!(updates(), 1);
}

/// What `self-update` says when it refuses, on stderr.
const UPDATE_REFUSED: &str =
    "axiom: ERROR: A nightly run is active; the binary is not replaced during the night.\n";

#[test]
fn a_failed_update_is_tried_hourly_reported_and_its_setup_finished_later() {
    let rig = rig();
    {
        let mut plan = rig.sim.plan.lock().unwrap();
        plan.state = Some("busy=yes backup=1000 version=999.0.0\n");
        plan.update_fails = true;
    }
    let updates = || rig.sim.updated.load(std::sync::atomic::Ordering::SeqCst);
    let alerts = || rig.sent.lock().unwrap().len();
    for hour in 0..3 {
        assert_eq!(rig.pull_at(NOW + hour * 3600), 0);
        assert_eq!(rig.pull_at(NOW + hour * 3600 + 300), 0);
    }
    assert_eq!(
        (updates(), alerts()),
        (3, 1),
        "reported from the third try on"
    );
    let told = format!("{:?}", rig.sent.lock().unwrap()[0]);
    assert!(
        told.contains("It said: axiom: ERROR: A nightly run"),
        "{told}"
    );
    // The new version is there, but its setup did not get through.
    let note = rig.sim.root.join("var/lib/offsite-pull/self-update");
    std::fs::write(&note, format!("{} {NOW} 1\n", env!("CARGO_PKG_VERSION"))).unwrap();
    {
        let mut plan = rig.sim.plan.lock().unwrap();
        plan.state = Some("busy=yes backup=1000 version=0.1.0\n");
        plan.update_fails = false;
    }
    assert_eq!(rig.pull_at(NOW + 4 * 3600), 0);
    assert_eq!(updates(), 4);
    assert!(std::fs::read_to_string(&note).unwrap().ends_with("done\n"));
    assert_eq!(rig.pull_at(NOW + 9 * 3600), 0);
    assert_eq!(updates(), 4, "a finished update is left alone");
}

#[test]
fn a_full_disk_costs_one_old_snapshot_and_never_the_last_seven() {
    let full = "rsync: [receiver] write failed: No space left on device (28)\n";
    let rig = rig();
    rig.sim.plan.lock().unwrap().refusal = Some(full);
    for day in 1..=8 {
        rig.add_snapshot(&format!("2026-12-{day:02}_0430"), false);
    }
    rig.fails_with("the oldest snapshot 2026-12-01_0430 was removed");
    assert_eq!(rig.snapshots().len(), 7);
    rig.fails_with("The backup disk is full.");
    assert_eq!(rig.snapshots().len(), 7);
}
