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
            link: crate::pi::Link::default(),
            send: &send,
            say: &say,
        }
        .disk_check(boot)
    }

    fn messages(&self) -> Vec<String> {
        self.sent.lock().unwrap().clone()
    }

    fn write_dump(&self) {
        let dir = self.dir.path().join(STATE);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("last-dump"),
            format!("dumped_at={T0}\nuptime=up 3 hours\ndisk=mounted\npower=throttled=0x0\n"),
        )
        .unwrap();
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
fn the_boot_message_carries_the_last_dump_or_says_there_is_none() {
    let rig = rig();
    assert_eq!(rig.run(true), 0);
    assert!(
        rig.messages()[0]
            .starts_with("ℹ️ The Pi started. There is no dump from before the restart")
    );
    rig.write_dump();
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
fn an_undelivered_boot_message_is_tried_again_and_then_reported() {
    let rig = rig();
    rig.deliver.store(false, Ordering::SeqCst);
    assert_eq!(rig.run(true), 4);
    assert_eq!(rig.messages().len(), 10);
}

#[test]
fn the_hourly_call_without_a_flag_points_to_the_monitor() {
    let rig = rig();
    assert_eq!(rig.run(false), 2);
    assert!(rig.messages().is_empty());
}
