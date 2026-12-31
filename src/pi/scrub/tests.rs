#![allow(clippy::similar_names)]
use super::*;
use crate::exec::{Output, RoutedRunner};
use jiff::tz::TimeZone;
use std::path::Path;
use std::sync::{Arc, Mutex};

const FINISHED: &str = "UUID: x\nScrub started: Sat\nStatus: finished\nDuration: 1:00:00\n\tdata_bytes_scrubbed: 1073741824\n\ttree_bytes_scrubbed: 0\n\tread_errors: 0\n\tcsum_errors: 0\n\tverify_errors: 0\n\tsuper_errors: 0\n\tmalloc_errors: 0\n\tuncorrectable_errors: 0\n\tunverified_errors: 0\n\tcorrected_errors: 0\n";

struct Rig {
    dir: tempfile::TempDir,
    base: Arc<RoutedRunner>,
    sent: Arc<Mutex<Vec<String>>>,
    said: Arc<Mutex<Vec<String>>>,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let base = Arc::new(RoutedRunner::new());
    let mount = dir.path().join("mnt/backup");
    std::fs::create_dir_all(&mount).unwrap();
    let m = mount.display().to_string();
    base.route(&format!("mountpoint -q -- {m}"), Output::exited(0, "", ""));
    base.route(
        &format!("findmnt -no FSTYPE -- {m}"),
        Output::exited(0, "btrfs\n", ""),
    );
    base.route(
        &format!("btrfs scrub status -R {m}"),
        Output::exited(0, FINISHED, ""),
    );
    base.route(
        &format!("btrfs --format json device stats {m}"),
        Output::exited(
            0,
            &crate::testing::json_fixture("pi", "btrfs-format-json-device-stats.txt"),
            "",
        ),
    );
    base.route(
        &format!("ionice -c3 btrfs scrub start -B -R {m}"),
        Output::exited(0, "", ""),
    );
    base.route(
        &format!("df -P -B1 -- {m}"),
        Output::exited(
            0,
            "h 1\n/dev/sda1 1000000000000 400000000000 600000000000 40% /mnt/backup\n",
            "",
        ),
    );
    Rig {
        dir,
        base,
        sent: Arc::default(),
        said: Arc::default(),
    }
}

impl Rig {
    fn m(&self) -> String {
        self.dir.path().join("mnt/backup").display().to_string()
    }

    fn run(&self, args: &[&str]) -> i32 {
        self.call(1_797_069_600, |pi| pi.scrub(args))
    }

    /// The `btrfs device usage` of a disk of 1 TiB.
    fn unallocated(&self, bytes: u64) {
        self.base.route(
            &format!("btrfs device usage -b {}", self.m()),
            Output::exited(
                0,
                &format!(
                    "/dev/sda1, ID: 1\n   Device size: {}\n   Data,single: 1\n   Unallocated: {bytes}\n",
                    1_u64 << 40
                ),
                "",
            ),
        );
    }

    fn balances(&self) -> Vec<String> {
        self.base
            .calls()
            .iter()
            .filter(|c| c.args.iter().any(|a| a.starts_with("-dusage=")))
            .map(|c| c.args[c.args.len() - 2].clone())
            .collect()
    }

    fn call(&self, at: i64, run: impl FnOnce(&Pi<'_>) -> i32) -> i32 {
        let (sent, said) = (self.sent.clone(), self.said.clone());
        let send = move |m: &str| {
            sent.lock().unwrap().push(m.to_owned());
            true
        };
        let say = move |m: &str| said.lock().unwrap().push(m.to_owned());
        let clock = || at;
        let sleep = |_: Duration| {};
        run(&Pi {
            mount: crate::pi::MOUNT,
            root: self.dir.path().to_path_buf(),
            runner: self.base.as_ref(),
            zone: TimeZone::UTC,
            clock: &clock,
            sleep: &sleep,
            link: crate::pi::Link::default(),
            knock: &|_, _, _| None,
            send: &send,
            say: &say,
        })
    }
}

#[test]
fn counters_are_judged_after_the_repairs() {
    let status = Status::parse(
        "Status: finished\nread_errors: 2\ncsum_errors: 3\ncorrected_errors: 5\nsuper_errors: 0\n",
    );
    assert_eq!(status.hard_errors(), 0);
    let bad = Status::parse(
        "Status: finished\nread_errors: 2\ncsum_errors: 3\ncorrected_errors: 1\nuncorrectable_errors: 1\n",
    );
    assert_eq!(bad.hard_errors(), 5);
    // Recorded after a disk was away for a while and every block was repaired.
    let back = Status::parse(
        "Status: finished\ncsum_errors: 6144\nverify_errors: 36\nsuper_errors: 1\ncorrected_errors: 6180\n",
    );
    assert_eq!(back.hard_errors(), 0);
    let real = crate::testing::json_fixture("pi", "btrfs-format-json-device-stats.txt");
    assert_eq!(device_errors(&real), Ok(0));
    let worse = real
        .replace("\"corruption_errs\": 0", "\"corruption_errs\": 4")
        .replace("\"read_io_errs\": 0", "\"read_io_errs\": 1");
    assert_eq!(device_errors(&worse), Ok(5));
    assert!(
        device_errors("[/dev/a].x 0\n")
            .unwrap_err()
            .starts_with("not JSON")
    );
    assert!(device_errors("{}").unwrap_err().contains("version"));
    let no_counter = real.replace("\"flush_io_errs\"", "\"flush\"");
    assert!(
        device_errors(&no_counter)
            .unwrap_err()
            .contains("flush_io_errs")
    );
}

#[test]
fn affected_files_come_from_the_kernel_log() {
    let log = "[1] BTRFS warning (device sda1): checksum error at logical 1 on dev /dev/sda1, physical 2, root 5, inode 6, offset 0, length 4096, links 1 (path: borg/data/0/12)\n[2] other line\n[3] BTRFS error (device sda1): bdev errs (path: borg/data/0/12)\n";
    assert_eq!(affected_files(log), vec!["borg/data/0/12".to_owned()]);
}

#[test]
fn a_clean_scrub_reports_success() {
    let rig = rig();
    assert_eq!(rig.run(&[]), 0);
    let sent = rig.sent.lock().unwrap().clone();
    assert_eq!(
        sent,
        vec![
            "✅ Offsite scrub OK\nChecked 1.0GB in 0 s · Disk 373GB of 932GB (40%) · 0 errors"
                .to_owned()
        ]
    );
}

#[test]
fn hard_errors_are_reported_with_the_affected_files_and_status_1() {
    let rig = rig();
    let bad = FINISHED.replace("uncorrectable_errors: 0", "uncorrectable_errors: 2");
    rig.base.route(
        &format!("btrfs scrub status -R {}", rig.m()),
        Output::exited(0, &bad, ""),
    );
    rig.base.route(
        &format!("ionice -c3 btrfs scrub start -B -R {}", rig.m()),
        Output::exited(3, "", ""),
    );
    rig.base.route(
        "dmesg",
        Output::exited(
            0,
            "BTRFS warning (device sda1): x (path: borg/data/1/3)\n",
            "",
        ),
    );
    assert_eq!(rig.run(&[]), 1);
    let message = rig.sent.lock().unwrap()[0].clone();
    assert!(
        message.starts_with("❌ Offsite scrub FOUND ERRORS: read_errors=0"),
        "{message}"
    );
    assert!(message.contains("uncorrectable_errors=2"));
    assert!(message.contains("• borg/data/1/3"));
    assert!(message.contains("Repair: delete the affected file in @backup"));
}

#[test]
fn exit_3_without_counters_is_an_error() {
    let rig = rig();
    rig.base.route(
        &format!("ionice -c3 btrfs scrub start -B -R {}", rig.m()),
        Output::exited(3, "", ""),
    );
    assert_eq!(rig.run(&[]), 1);
    assert!(
        rig.sent.lock().unwrap()[0]
            .contains("ended with status 3 (uncorrectable errors), but the counters show none.")
    );
}

#[test]
fn corrected_errors_and_device_counters_are_only_a_warning() {
    let rig = rig();
    let fixed = FINISHED
        .replace("csum_errors: 0", "csum_errors: 2")
        .replace("corrected_errors: 0", "corrected_errors: 2");
    rig.base.route(
        &format!("btrfs scrub status -R {}", rig.m()),
        Output::exited(0, &fixed, ""),
    );
    assert_eq!(rig.run(&[]), 0);
    let message = rig.sent.lock().unwrap()[0].clone();
    assert!(
        message.starts_with("⚠️ Offsite scrub OK, but 2 errors were corrected\n"),
        "{message}"
    );
}

#[test]
fn a_running_scrub_makes_the_start_do_nothing() {
    let rig = rig();
    rig.base.route(
        &format!("btrfs scrub status -R {}", rig.m()),
        Output::exited(0, "Status: running\n", ""),
    );
    assert_eq!(rig.run(&[]), EXIT_BUSY);
    assert!(rig.sent.lock().unwrap().is_empty());
}

#[test]
fn a_dry_run_sends_nothing_and_starts_nothing() {
    let rig = rig();
    assert_eq!(rig.run(&["--dry-run"]), 0);
    assert!(rig.sent.lock().unwrap().is_empty());
    assert!(rig.base.calls().iter().all(|c| c.program != "ionice"));
    let said = rig.said.lock().unwrap().clone();
    assert_eq!(
        said[0],
        "offsite-scrub: dry run, no scrub is started and no message is sent."
    );
    let text = said.join("\n");
    assert!(text.contains("Backup volume: "));
    assert!(text.contains(" (btrfs)\nLast scrub status:\n"));
    assert!(text.contains("Status:"));
    assert!(text.contains("Device error counters (sum): "));
}

#[test]
fn an_unknown_option_is_a_usage_error() {
    let rig = rig();
    assert_eq!(rig.run(&["--now"]), 2);
    assert_eq!(
        rig.said.lock().unwrap()[0],
        "offsite-scrub: unknown option --now (only --dry-run)."
    );
}

#[test]
fn a_status_is_complete_only_with_all_counters() {
    let full = "Status: finished\nread_errors: 0\ncsum_errors: 0\nverify_errors: 0\nsuper_errors: 0\nmalloc_errors: 0\nuncorrectable_errors: 0\nunverified_errors: 0\ncorrected_errors: 0\ndata_bytes_scrubbed: 5\ntree_bytes_scrubbed: 6\n";
    assert!(Status::parse(full).complete());
    for missing in ["read_errors", "corrected_errors", "tree_bytes_scrubbed"] {
        let cut = full
            .lines()
            .filter(|l| !l.starts_with(missing))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!Status::parse(&cut).complete(), "{missing}");
    }
    assert!(!Status::parse("Status: finished\n").complete());
}

/// V-407: every way a scrub cannot be done is said, never "OK".
#[test]
fn a_scrub_that_cannot_run_or_be_read_is_a_failure() {
    let start = |m: &str| format!("ionice -c3 btrfs scrub start -B -R {m}");
    let status = |m: &str| format!("btrfs scrub status -R {m}");
    #[allow(clippy::type_complexity)]
    let cases: [(&dyn Fn(&Rig), &str); 6] = [
        (
            &|r| {
                r.base.route(
                    &format!("findmnt -no FSTYPE -- {}", r.m()),
                    Output::exited(0, "ext4\n", ""),
                );
            },
            "is not a Btrfs file system.",
        ),
        (
            &|r| r.base.route_error(&start(&r.m()), "no ionice"),
            "btrfs scrub could not be started.",
        ),
        (
            &|r| {
                r.base
                    .route(&start(&r.m()), Output::exited(1, "", "ERROR: busy"));
            },
            "btrfs scrub start ended with status 1.",
        ),
        (
            &|r| {
                r.base
                    .route(&status(&r.m()), Output::exited(0, "Status: aborted\n", ""));
            },
            "btrfs scrub status does not report a finished scrub.",
        ),
        (
            &|r| {
                r.base
                    .route(&status(&r.m()), Output::exited(0, "Status: finished\n", ""));
            },
            "lacks error counters",
        ),
        (
            &|r| {
                r.base.route(
                    &format!("mountpoint -q -- {}", r.m()),
                    Output::exited(32, "", ""),
                );
            },
            "the backup disk is not mounted at",
        ),
    ];
    for (prepare, said) in cases {
        let rig = rig();
        prepare(&rig);
        assert_eq!(rig.run(&[]), 1, "{said}");
        let sent = rig.sent.lock().unwrap().clone();
        assert!(
            sent[0].starts_with("⚠️ Offsite scrub FAILED: ") && sent[0].contains(said),
            "{sent:?}"
        );
    }
}

/// A dry run says why it cannot look and sends nothing.
#[test]
fn a_dry_run_without_the_disk_is_an_error_without_a_message() {
    for (command, reply) in [
        ("findmnt -no FSTYPE -- ", Output::exited(0, "ext4\n", "")),
        ("mountpoint -q -- ", Output::exited(32, "", "")),
    ] {
        let rig = rig();
        rig.base.route(&format!("{command}{}", rig.m()), reply);
        assert_eq!(rig.run(&["--dry-run"]), 2);
        assert!(rig.sent.lock().unwrap().is_empty());
    }
}

#[test]
fn counters_of_the_devices_that_cannot_be_read_are_a_warning() {
    let rig = rig();
    rig.base.route(
        &format!("btrfs --format json device stats {}", rig.m()),
        Output::exited(1, "", ""),
    );
    assert_eq!(rig.run(&[]), 0);
    let sent = rig.sent.lock().unwrap().clone();
    assert!(
        sent[0].contains("the device error counters cannot be read"),
        "{sent:?}"
    );
}

const DECEMBER: i64 = 1_797_069_600;
const JANUARY: i64 = 1_798_970_400;

fn balancing(rig: &Rig, at: i64, free: u64) -> i32 {
    let m = rig.m();
    rig.unallocated(free);
    rig.base.route(
        &format!("btrfs balance status {m}"),
        Output::exited(0, "No balance found\n", ""),
    );
    for usage in [50, 75] {
        rig.base.route(
            &format!("ionice -c3 btrfs balance start -dusage={usage} {m}"),
            Output::exited(0, "Done\n", ""),
        );
    }
    rig.call(at, |pi| pi.scrub_and_balance(&[]))
}

#[test]
fn a_balance_follows_the_scrub_when_space_is_short_or_a_quarter_begins() {
    let rig_ = rig();
    assert_eq!(balancing(&rig_, DECEMBER, 500 << 30), 0);
    assert!(rig_.balances().is_empty());

    let rig_ = rig();
    assert_eq!(balancing(&rig_, JANUARY, 500 << 30), 0);
    assert_eq!(rig_.balances(), ["-dusage=50"]);
    assert!(
        !rig_
            .sent
            .lock()
            .unwrap()
            .iter()
            .any(|m| m.contains("balance"))
    );

    // Still short afterwards: the only case with a message.
    let rig_ = rig();
    assert_eq!(balancing(&rig_, DECEMBER, 1 << 30), 0);
    assert_eq!(rig_.balances(), ["-dusage=75"]);
    let sent = rig_.sent.lock().unwrap();
    assert!(
        sent.last().unwrap().contains("also after a balance"),
        "{sent:?}"
    );
}

#[test]
fn no_balance_in_a_dry_run_or_with_one_already_there() {
    let dry = rig();
    dry.unallocated(1 << 30);
    assert_eq!(
        dry.call(DECEMBER, |pi| pi.scrub_and_balance(&["--dry-run"])),
        0
    );
    assert!(dry.balances().is_empty());

    let busy = rig();
    busy.unallocated(1 << 30);
    busy.base.route(
        &format!("btrfs balance status {}", busy.m()),
        Output::exited(1, "Balance is paused\n", ""),
    );
    assert_eq!(busy.call(DECEMBER, |pi| pi.scrub_and_balance(&[])), 0);
    assert!(busy.balances().is_empty());
}

// --- a Btrfs that can make no new chunk (V-474) ----------------------------

fn exhausted(rig: &Rig, at: i64, free: u64) {
    let m = rig.m();
    rig.unallocated(free);
    rig.base.route(
        &format!("btrfs balance status {m}"),
        Output::exited(0, "No balance found\n", ""),
    );
    for usage in [0, 10, 25, 50] {
        rig.base.route(
            &format!("ionice -c3 btrfs balance start -dusage={usage} {m}"),
            Output::exited(0, "Done\n", ""),
        );
    }
    rig.call(at, |pi| {
        pi.balance_exhausted(false);
        0
    });
}

#[test]
fn a_btrfs_with_no_room_for_a_chunk_is_balanced_in_steps_and_says_so() {
    let rig_ = rig();
    exhausted(&rig_, DECEMBER, 36 << 20);
    assert_eq!(
        rig_.balances(),
        ["-dusage=0", "-dusage=10", "-dusage=25", "-dusage=50"]
    );
    {
        let sent = rig_.sent.lock().unwrap();
        assert!(
            sent.last().unwrap().contains("delete data or add space"),
            "{sent:?}"
        );
    }
    // It could not help: not again every ten minutes, but a day later.
    exhausted(&rig_, DECEMBER + 600, 36 << 20);
    assert_eq!(rig_.balances().len(), 4);
    exhausted(&rig_, DECEMBER + 90_000, 36 << 20);
    assert_eq!(rig_.balances().len(), 8);

    // With room it does nothing.
    let rig_ = rig();
    exhausted(&rig_, DECEMBER, 500 << 30);
    assert!(rig_.balances().is_empty());
    assert!(rig_.sent.lock().unwrap().is_empty());
}

/// V-694: after a clean scrub the repository of the newest good copy is
/// checked, once a quarter; damage raises the alert.
#[test]
fn the_repository_of_the_copy_is_checked_once_a_quarter() {
    let rig = rig();
    let m = rig.m();
    let snapshot = format!("{m}/@snapshots/2026-12-12_0400");
    std::fs::create_dir_all(&snapshot).unwrap();
    let repository = format!("{m}/@repo-check/server-backup/borg");
    std::fs::create_dir_all(&repository).unwrap();
    std::fs::write(format!("{repository}/config"), "").unwrap();
    std::fs::write(format!("{repository}/lock.roster"), "").unwrap();
    let ok = || Output::exited(0, "", "");
    rig.base
        .route(&format!("btrfs subvolume show {snapshot}"), ok());
    rig.base.route(
        &format!("btrfs property get -ts {snapshot} ro"),
        Output::exited(0, "ro=true\n", ""),
    );
    rig.base.route(
        &format!("btrfs subvolume snapshot {snapshot} {m}/@repo-check"),
        ok(),
    );
    rig.base
        .route(&format!("btrfs subvolume delete {m}/@repo-check"), ok());
    let check = format!("ionice -c3 borg check --repository-only {repository}");
    rig.base.route(&check, ok());
    let checks = || {
        rig.base
            .calls()
            .iter()
            .filter(|c| c.args.iter().any(|a| a == "--repository-only"))
            .count()
    };
    assert_eq!(rig.run(&[]), 0);
    assert_eq!(rig.run(&[]), 0);
    assert_eq!(checks(), 1);
    assert!(!Path::new(&format!("{repository}/lock.roster")).exists());
    let sent = rig.sent.lock().unwrap().clone();
    assert!(sent[0].ends_with("The Borg repository of the copy is sound."));
    assert!(!sent[1].contains("repository"));
    // A quarter later the repository is damaged.
    rig.base
        .route(&check, Output::exited(1, "", "Data integrity error\n"));
    let later = 1_797_069_600 + 91 * 86_400;
    assert_eq!(rig.call(later, |pi| pi.scrub(&[])), 1);
    let alert = rig.sent.lock().unwrap().last().unwrap().clone();
    assert!(
        alert.starts_with("❌ Offsite repository check FAILED"),
        "{alert}"
    );
    assert!(alert.contains("Data integrity error"), "{alert}");
}

#[test]
fn a_scrub_that_a_restart_cut_off_goes_on() {
    // V-737: the mark of the round is still there after the boot.
    let rig = rig();
    let m = rig.m();
    let round = rig.dir.path().join(ROUND);
    std::fs::create_dir_all(round.parent().unwrap()).unwrap();
    std::fs::write(&round, format!("running {m}\n")).unwrap();
    rig.base.route(
        &format!("btrfs scrub status -R {m}"),
        Output::exited(0, &FINISHED.replace("finished", "interrupted"), ""),
    );
    // The status stays "interrupted" here, so the run ends with a failure.
    rig.base.route(
        &format!("ionice -c3 btrfs scrub resume -B -R {m}"),
        Output::exited(0, "", ""),
    );
    let _ = rig.call(1_797_069_600, |pi| pi.scrub_in_round(&[]));
    let verbs: Vec<String> = rig
        .base
        .calls()
        .iter()
        .filter(|c| c.program == "ionice")
        .map(|c| c.args[3].clone())
        .collect();
    assert_eq!(verbs, ["resume"]);
    assert_eq!(
        std::fs::read_to_string(&round).unwrap(),
        format!("done {m}\n")
    );
    // What the round had finished is left out, and the round ends.
    assert_eq!(rig.call(1_797_069_600, |pi| pi.scrub_in_round(&[])), 0);
    let _ = rig.call(1_797_069_600, |pi| {
        pi.end_round();
        0
    });
    assert!(!round.exists());
}
