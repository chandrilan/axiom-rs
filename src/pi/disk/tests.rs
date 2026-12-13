#![allow(clippy::similar_names)]
use super::*;
use crate::exec::{Output, RoutedRunner};
use jiff::tz::TimeZone;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

const T0: i64 = 1_797_069_600;
const STATS: &str = "{\"__header\":{\"version\":\"1\"},\"device-stats\":[{\"device\":\"/dev/sda1\",\"devid\":1,\"write_io_errs\":0,\"read_io_errs\":0,\"flush_io_errs\":0,\"corruption_errs\":0,\"generation_errs\":0}]}";

/// The real `smartctl -j -H -A -d sat` output of the offsite disk.
fn smart() -> String {
    crate::testing::json_fixture("pi", "smartctl-j-h-a-d-sat-dev-sda.txt")
}

/// The same output with the raw value of one attribute changed.
fn smart_with(id: u64, raw: i64) -> String {
    let mut root: serde_json::Value = serde_json::from_str(&smart()).unwrap();
    let table = root["ata_smart_attributes"]["table"]
        .as_array_mut()
        .unwrap();
    let entry = table.iter_mut().find(|e| e["id"] == id).unwrap();
    entry["raw"]["value"] = serde_json::json!(raw);
    entry["raw"]["string"] = serde_json::json!(raw.to_string());
    root.to_string()
}

struct Rig {
    dir: tempfile::TempDir,
    base: Arc<RoutedRunner>,
    sent: Arc<Mutex<Vec<String>>>,
    deliver: Arc<AtomicBool>,
    now: Arc<AtomicI64>,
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
        &format!("findmnt -no SOURCE -- {m}"),
        Output::exited(0, "/dev/sda1\n", ""),
    );
    base.route("lsblk -no PKNAME /dev/sda1", Output::exited(0, "sda\n", ""));
    base.route(
        "smartctl -j -H -A -d sat /dev/sda",
        Output::exited(0, &smart(), ""),
    );
    base.route(
        &format!("btrfs --format json device stats {m}"),
        Output::exited(0, STATS, ""),
    );
    base.route(
        "dmesg",
        Output::exited(0, "[1] usb 1-1: reset\n[2] unrelated\n[3] BTRFS info\n", ""),
    );
    base.route(
        "vcgencmd get_throttled",
        Output::exited(0, "throttled=0x0\n", ""),
    );
    base.route("uptime -p", Output::exited(0, "up 3 hours\n", ""));
    Rig {
        dir,
        base,
        sent: Arc::default(),
        deliver: Arc::new(AtomicBool::new(true)),
        now: Arc::new(AtomicI64::new(T0)),
    }
}

impl Rig {
    fn m(&self) -> String {
        self.dir.path().join("mnt/backup").display().to_string()
    }

    fn run(&self, boot: bool) -> i32 {
        let (sent, deliver, now) = (self.sent.clone(), self.deliver.clone(), self.now.clone());
        let send = move |m: &str| {
            sent.lock().unwrap().push(m.to_owned());
            deliver.load(Ordering::SeqCst)
        };
        let say = |_: &str| {};
        let clock = move || now.load(Ordering::SeqCst);
        let sleep = |_: Duration| {};
        Pi {
            mount: crate::pi::MOUNT,
            root: self.dir.path().to_path_buf(),
            runner: self.base.as_ref(),
            zone: TimeZone::UTC,
            clock: &clock,
            sleep: &sleep,
            send: &send,
            say: &say,
        }
        .disk_check(boot)
    }

    fn state(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.dir.path().join(STATE).join(name)).ok()
    }

    fn messages(&self) -> Vec<String> {
        self.sent.lock().unwrap().clone()
    }

    fn unmount(&self) {
        self.base.route(
            &format!("mountpoint -q -- {}", self.m()),
            Output::exited(1, "", ""),
        );
        self.base
            .route(&format!("mount {}", self.m()), Output::exited(32, "", ""));
    }
}

#[test]
fn smartctl_output_is_read_for_health_and_the_five_counters() {
    let (health, counters) = parse_smart(&smart()).unwrap();
    assert_eq!(health.as_deref(), Some("PASSED"));
    assert_eq!(
        counters,
        vec![
            ("5".to_owned(), 0),
            ("187".to_owned(), 0),
            ("197".to_owned(), 0),
            ("198".to_owned(), 0),
            ("199".to_owned(), 0)
        ]
    );
    assert!(parse_smart("garbage").unwrap_err().starts_with("not JSON"));
}

#[test]
fn a_healthy_disk_is_silent_and_leaves_a_dump() {
    let rig = rig();
    assert_eq!(rig.run(false), 0);
    assert!(rig.messages().is_empty());
    let dump = rig.state("last-dump").unwrap();
    assert!(dump.contains("disk=mounted\n"), "{dump}");
    assert!(dump.contains("power=throttled=0x0"), "{dump}");
}

#[test]
fn a_missing_disk_is_reported_once_reminded_after_half_a_day_and_announced_when_back() {
    let rig = rig();
    rig.unmount();
    assert_eq!(rig.run(false), 1);
    let first = rig.messages();
    assert_eq!(first.len(), 1);
    assert!(
        first[0].starts_with("⚠️ Offsite disk missing: /mnt/backup is not mounted"),
        "{}",
        first[0]
    );
    assert!(first[0].contains("[1] usb 1-1: reset"));
    assert!(!first[0].contains("unrelated"));
    // an hour later: nothing new
    rig.now.store(T0 + 3600, Ordering::SeqCst);
    assert_eq!(rig.run(false), 1);
    assert_eq!(rig.messages().len(), 1);
    // after 12 h: reminder
    rig.now.store(T0 + 43_200, Ordering::SeqCst);
    assert_eq!(rig.run(false), 1);
    assert!(
        rig.messages()[1].starts_with("⚠️ Offsite disk still missing for 12 h 0 min:"),
        "{}",
        rig.messages()[1]
    );
    // the disk returns
    rig.base.route(
        &format!("mountpoint -q -- {}", rig.m()),
        Output::exited(0, "", ""),
    );
    rig.now.store(T0 + 50_000, Ordering::SeqCst);
    assert_eq!(rig.run(false), 0);
    assert_eq!(
        rig.messages()[2],
        "✅ Offsite disk is back: /mnt/backup is mounted again (missing for 13 h 53 min)."
    );
    assert!(rig.state("disk-state").is_none());
}

#[test]
fn an_undelivered_missing_message_is_repeated_and_ends_with_status_4() {
    let rig = rig();
    rig.unmount();
    rig.deliver.store(false, Ordering::SeqCst);
    assert_eq!(rig.run(false), 4);
    assert!(rig.state("disk-state").is_none());
    rig.deliver.store(true, Ordering::SeqCst);
    assert_eq!(rig.run(false), 1);
    assert!(rig.state("disk-state").is_some());
}

#[test]
fn a_rising_smart_counter_is_reported_once() {
    let rig = rig();
    assert_eq!(rig.run(false), 0);
    rig.base.route(
        "smartctl -j -H -A -d sat /dev/sda",
        Output::exited(0, &smart_with(199, 4), ""),
    );
    rig.now.store(T0 + 90_000, Ordering::SeqCst);
    assert_eq!(rig.run(false), 0);
    assert_eq!(rig.messages().len(), 1);
    assert!(
        rig.messages()[0].contains("UDMA CRC errors (cable or adapter) 0 -> 4"),
        "{}",
        rig.messages()[0]
    );
    rig.now.store(T0 + 180_000, Ordering::SeqCst);
    assert_eq!(rig.run(false), 0);
    assert_eq!(rig.messages().len(), 1);
}

#[test]
fn smart_is_checked_at_most_once_a_day() {
    let rig = rig();
    assert_eq!(rig.run(false), 0);
    rig.base.route(
        "smartctl -j -H -A -d sat /dev/sda",
        Output::exited(0, &smart_with(5, 9), ""),
    );
    rig.now.store(T0 + 3600, Ordering::SeqCst);
    assert_eq!(rig.run(false), 0);
    assert!(rig.messages().is_empty());
}

#[test]
fn an_unreadable_smart_report_is_mentioned_only_once() {
    let rig = rig();
    rig.base.route(
        "smartctl -j -H -A -d sat /dev/sda",
        Output::exited(2, "", ""),
    );
    assert_eq!(rig.run(false), 0);
    rig.now.store(T0 + 90_000, Ordering::SeqCst);
    assert_eq!(rig.run(false), 0);
    assert_eq!(rig.messages().len(), 1);
    assert!(rig.messages()[0].starts_with("ℹ️ SMART of the offsite disk cannot be read"));
}

#[test]
fn smartctl_output_in_an_unknown_format_is_reported_once() {
    let rig = rig();
    rig.base.route(
        "smartctl -j -H -A -d sat /dev/sda",
        Output::exited(
            0,
            "SMART overall-health self-assessment test result: PASSED\n",
            "",
        ),
    );
    assert_eq!(rig.run(false), 0);
    rig.now.store(T0 + 90_000, Ordering::SeqCst);
    assert_eq!(rig.run(false), 0);
    assert_eq!(rig.messages().len(), 1);
    assert!(
        rig.messages()[0].starts_with(
            "⚠️ The smartctl output for the offsite disk has an unknown format (not JSON"
        ),
        "{}",
        rig.messages()[0]
    );
}

#[test]
fn a_failed_smart_health_is_reported() {
    let rig = rig();
    let failed = smart().replace("\"passed\": true", "\"passed\": false");
    rig.base.route(
        "smartctl -j -H -A -d sat /dev/sda",
        Output::exited(8, &failed, ""),
    );
    assert_eq!(rig.run(false), 0);
    assert!(
        rig.messages()[0].contains("SMART health of the offsite disk is \"FAILED\""),
        "{}",
        rig.messages()[0]
    );
}

#[test]
fn btrfs_output_in_an_unknown_format_is_reported_once() {
    let rig = rig();
    rig.base.route(
        &format!("btrfs --format json device stats {}", rig.m()),
        Output::exited(0, "[/dev/sda1].write_io_errs 0\n", ""),
    );
    assert_eq!(rig.run(false), 0);
    assert_eq!(rig.run(false), 0);
    assert_eq!(rig.messages().len(), 1);
    assert!(
        rig.messages()[0].contains("unknown format (not JSON"),
        "{}",
        rig.messages()[0]
    );
}

#[test]
fn rising_btrfs_counters_are_reported() {
    let rig = rig();
    assert_eq!(rig.run(false), 0);
    rig.base.route(
        &format!("btrfs --format json device stats {}", rig.m()),
        Output::exited(
            0,
            &STATS.replace("\"corruption_errs\":0", "\"corruption_errs\":3"),
            "",
        ),
    );
    assert_eq!(rig.run(false), 0);
    assert!(
        rig.messages()[0].contains("rose from 0 to 3"),
        "{}",
        rig.messages()[0]
    );
}

#[test]
fn the_boot_message_carries_the_last_dump_or_says_there_is_none() {
    let rig = rig();
    assert_eq!(rig.run(true), 0);
    assert!(
        rig.messages()[0]
            .starts_with("ℹ️ The Pi started. There is no dump from before the restart")
    );
    assert_eq!(rig.run(false), 0);
    assert_eq!(rig.run(true), 0);
    let message = rig.messages()[1].clone();
    assert!(
        message.starts_with(
            "ℹ️ The Pi started. Last state before the restart, dumped 2026-12-12 10:00:\n"
        ),
        "{message}"
    );
    assert!(message.contains("disk=mounted"));
}

#[test]
fn an_undelivered_boot_message_is_kept_for_the_next_run() {
    let rig = rig();
    rig.deliver.store(false, Ordering::SeqCst);
    assert_eq!(rig.run(true), 4);
    assert!(rig.state("boot-pending").is_some());
    rig.deliver.store(true, Ordering::SeqCst);
    assert_eq!(rig.run(false), 0);
    assert!(rig.state("boot-pending").is_none());
    assert!(
        rig.messages()
            .last()
            .unwrap()
            .starts_with("ℹ️ The Pi started.")
    );
}

#[test]
fn a_pending_reboot_is_mentioned_after_90_days_and_then_monthly() {
    let rig = rig();
    std::fs::create_dir_all(rig.dir.path().join("run")).unwrap();
    std::fs::write(rig.dir.path().join("run/reboot-required"), "").unwrap();
    assert_eq!(rig.run(false), 0);
    assert!(rig.messages().is_empty());
    rig.now.store(T0 + 91 * 86_400, Ordering::SeqCst);
    assert_eq!(rig.run(false), 0);
    assert!(
        rig.messages()[0].starts_with("ℹ️ The Pi has waited 91 d 0 h for a reboot"),
        "{}",
        rig.messages()[0]
    );
    rig.now.store(T0 + 100 * 86_400, Ordering::SeqCst);
    assert_eq!(rig.run(false), 0);
    assert_eq!(rig.messages().len(), 1);
    rig.now.store(T0 + 122 * 86_400, Ordering::SeqCst);
    assert_eq!(rig.run(false), 0);
    assert_eq!(rig.messages().len(), 2);
    std::fs::remove_file(rig.dir.path().join("run/reboot-required")).unwrap();
    assert_eq!(rig.run(false), 0);
    assert!(rig.state("reboot-first-seen").is_none());
}
