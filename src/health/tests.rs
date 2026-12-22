use super::kernel::{Kind, classify};
use super::*;
use crate::history::Query;
use crate::testing::{Bench, fixture, json_fixture};
use serde_json::{Value, json};

const NOW: i64 = 1_796_868_241; // 2026-12-10 03:04:01 Europe/Berlin
const SINCE_DEFAULT: i64 = NOW - 26 * 3600;

fn berlin() -> TimeZone {
    TimeZone::get("Europe/Berlin").unwrap()
}

/// The open findings the monitor reports (not the notices) as
/// `severity key: detail`, sorted.
fn open(bench: &Bench) -> Vec<String> {
    let mut found: Vec<String> = open_findings(&bench.paths)
        .into_iter()
        .filter(|(severity, _, _)| severity != "notice")
        .map(|(severity, key, detail)| format!("{severity} {key}: {detail}"))
        .collect();
    found.sort();
    found
}

fn env(bench: &Bench, now: i64) -> Env<'_> {
    Env {
        paths: &bench.paths,
        runner: &bench.runner,
        logger: &bench.logger,
        history: Some(&bench.history),
        now,
        zone: berlin(),
    }
}

/// A `smartctl -j` output with one attribute changed: the raw value (also its
/// string) and/or the normalized value.
fn with_attribute(json: &str, id: u64, normalized: Option<i64>, raw: Option<i64>) -> String {
    let mut root: Value = serde_json::from_str(json).unwrap();
    let table = root["ata_smart_attributes"]["table"]
        .as_array_mut()
        .unwrap();
    let entry = table.iter_mut().find(|e| e["id"] == id).unwrap();
    if let Some(value) = normalized {
        entry["value"] = json!(value);
    }
    if let Some(value) = raw {
        entry["raw"]["value"] = json!(value);
        entry["raw"]["string"] = json!(value.to_string());
    }
    root.to_string()
}

/// The four disks of the server: SSD sda, HDDs sdb to sdd (sdd answers only
/// through the SAT pass-through). Returns the JSON that was read per disk.
fn server(bench: &Bench) -> std::collections::HashMap<&'static str, String> {
    bench.route("smartctl --version", "smartctl 7.4\n");
    bench.route(
        "lsblk -J -d -o NAME,TYPE,ROTA",
        &json_fixture("srv", "lsblk-j-d-o-name-type-rota.txt"),
    );
    let mut read = std::collections::HashMap::new();
    for disk in ["sda", "sdb", "sdc", "sdd"] {
        let plain = json_fixture("srv", &format!("smartctl-j-h-a-dev-{disk}.txt"));
        let code = i32::from(disk == "sdd");
        bench.route_exit(&format!("smartctl -j -H -A /dev/{disk}"), code, &plain);
        if disk == "sdd" {
            let sat = json_fixture("srv", "smartctl-j-h-a-d-sat-dev-sdd.txt");
            bench.route_exit("smartctl -j -H -A -d sat /dev/sdd", 32, &sat);
            read.insert(disk, sat);
        } else {
            read.insert(disk, plain);
        }
    }
    let by_id = bench.dir.path().join("dev/disk/by-id");
    std::fs::create_dir_all(&by_id).unwrap();
    for (name, target) in [
        ("ata-SAMSUNG_MZNTY128HDHP-00000_SERIAL0001", "../../sda"),
        (
            "ata-SAMSUNG_MZNTY128HDHP-00000_SERIAL0001-part1",
            "../../sda1",
        ),
        ("ata-ST2000DM008-2UB102_SERIAL0002", "../../sdd"),
        ("ata-ST4000DM004-2U9104_SERIAL0003", "../../sdc"),
        ("ata-TOSHIBA_MQ04UBD200_SERIAL0004", "../../sdb"),
        ("usb-IB-377U3_USB3.0_Device_SERIAL0005-0:0", "../../sdc"),
    ] {
        std::os::unix::fs::symlink(target, by_id.join(name)).unwrap();
    }
    read
}

/// Routes the kernel journal; the texts are `short-iso` lines that become
/// `-o json` entries.
fn journal(bench: &Bench, since: i64, warning: &str, info: &str) {
    bench.route(
        &format!("journalctl -k -b all -p warning --since @{since} --no-pager -o json"),
        &journal_json(warning),
    );
    bench.route(
        &format!("journalctl -k -b all -p info --since @{since} --no-pager -o json"),
        &journal_json(info),
    );
}

/// `<time> <host> kernel: <message>` lines as `journalctl -o json` entries.
fn journal_json(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let mut parts = line.splitn(4, ' ');
        let (time, host, _identifier, message) = (
            parts.next().unwrap(),
            parts.next().unwrap(),
            parts.next().unwrap(),
            parts.next().unwrap_or(""),
        );
        let stamp = jiff::fmt::strtime::parse("%Y-%m-%dT%H:%M:%S%z", time)
            .unwrap()
            .to_timestamp()
            .unwrap();
        out.push_str(
            &serde_json::json!({
                "SYSLOG_IDENTIFIER": "kernel",
                "_HOSTNAME": host,
                "MESSAGE": message,
                "PRIORITY": "4",
                "__REALTIME_TIMESTAMP": (stamp.as_microsecond()).to_string(),
            })
            .to_string(),
        );
        out.push('\n');
    }
    out
}

fn archive(bench: &Bench, kind: &str) -> Vec<serde_json::Map<String, serde_json::Value>> {
    bench
        .history
        .events(&Query {
            kind: Some(kind.to_owned()),
            ..Query::default()
        })
        .unwrap()
        .into_iter()
        .map(|event| event.data)
        .collect()
}

#[test]
fn lsblk_lists_only_disks_and_reads_rota_in_every_spelling() {
    let bench = Bench::new();
    server(&bench);
    bench.route(
        "lsblk -J -d -o NAME,TYPE,ROTA",
        r#"{"blockdevices":[{"name":"sda","type":"disk","rota":"0"},{"name":"sr0","type":"rom","rota":true},{"name":"loop0","type":"loop","rota":false},{"name":"sdb","type":"disk","rota":1}]}"#,
    );
    journal(&bench, SINCE_DEFAULT, "", "");
    let _ = run(&env(&bench, NOW));
    let events = archive(&bench, "smart");
    assert_eq!(events.len(), 2, "sr0 and loop0 are no disks");
    assert_eq!(events[0]["dev"], "SAMSUNG_MZNTY128HDHP-00000-0001");
}

#[test]
fn an_lsblk_output_of_an_unknown_shape_fails_loudly() {
    for broken in [
        "sda disk 0\n",
        r#"{"devices":[]}"#,
        r#"{"blockdevices":[{"name":"sda"}]}"#,
    ] {
        let bench = Bench::new();
        server(&bench);
        bench.route("lsblk -J -d -o NAME,TYPE,ROTA", broken);
        journal(&bench, SINCE_DEFAULT, "", "");
        assert_eq!(run(&env(&bench, NOW)), 1, "{broken}");
        let state = bench.read("var/lib/axiom/health-state.tsv");
        assert!(
            state.contains("smart:all:unchecked\twarning\t"),
            "{broken}: {state}"
        );
        assert!(state.contains("unknown format"), "{state}");
    }
}

#[test]
fn a_healthy_server_is_quiet_and_leaves_one_smart_event_per_disk() {
    let bench = Bench::new();
    server(&bench);
    journal(&bench, SINCE_DEFAULT, "", "");
    bench.write("proc/mdstat", &fixture("mdstat"));
    let alerts = run(&env(&bench, NOW));
    assert_eq!(alerts, 0);
    assert!(open(&bench).is_empty());
    assert_eq!(bench.read("var/lib/axiom/health-state.tsv"), "");
    let events = archive(&bench, "smart");
    assert_eq!(events.len(), 4);
    assert_eq!(
        events[0],
        json!({"dev": "SAMSUNG_MZNTY128HDHP-00000-0001", "tc": 36, "rs": 0, "pc": 0, "h": 14288})
            .as_object()
            .unwrap()
            .clone()
    );
    assert_eq!(events[1]["dev"], "TOSHIBA_MQ04UBD200-0004");
    assert_eq!(events[1]["rs"], 1);
    assert_eq!(events[1]["tc"], 23);
    // The model of a disk with ata and usb links comes from the ata link.
    assert_eq!(events[2]["dev"], "ST4000DM004-2U9104-0003");
    // The first sight is the baseline, pending and uncorrectable start at 0.
    let baseline = bench.read("var/lib/axiom/smart-baseline.tsv");
    assert!(
        baseline.contains("TOSHIBA_MQ04UBD200-0004\t5\t1\n"),
        "{baseline}"
    );
    assert!(baseline.contains("TOSHIBA_MQ04UBD200-0004\t197\t0\n"));
}

#[test]
fn a_growing_counter_alerts_once_and_is_closed_when_accepted() {
    let bench = Bench::new();
    let all = server(&bench);
    journal(&bench, SINCE_DEFAULT, "", "");
    assert_eq!(run(&env(&bench, NOW)), 0);

    // Pending sectors appear on the Toshiba disk.
    let sdb = with_attribute(&all["sdb"], 197, None, Some(8));
    bench.route("smartctl -j -H -A /dev/sdb", &sdb);
    let next = NOW + 86_400;
    journal(&bench, NOW, "", "");
    assert_eq!(run(&env(&bench, next)), 1);
    assert_eq!(
        open(&bench),
        [
            "critical smart:TOSHIBA_MQ04UBD200-0004:pending: Attribute 197 of TOSHIBA_MQ04UBD200-0004 (/dev/sdb) rose from 0 to 8."
        ]
    );
    let hlth = archive(&bench, "hlth");
    assert_eq!(hlth.len(), 1);
    assert_eq!(hlth[0]["st"], "new");

    // The same value the next night: still open, nothing new.
    journal(&bench, next, "", "");
    assert_eq!(run(&env(&bench, next + 86_400)), 0);
    assert_eq!(open(&bench).len(), 1);
    let state = bench.read("var/lib/axiom/health-state.tsv");
    assert!(
        state.starts_with("smart:TOSHIBA_MQ04UBD200-0004:pending\tcritical\t"),
        "{state}"
    );
    assert!(state.contains("\t2\tAttribute 197"), "seen twice: {state}");

    // After `health accept` the finding is closed and the value is the new base.
    let mut out = Vec::new();
    journal(&bench, next + 86_400, "", "");
    accept(&env(&bench, next + 2 * 86_400), &mut out).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "The SMART counters of today are the accepted values now.\n"
    );
    assert_eq!(bench.read("var/lib/axiom/health-state.tsv"), "");
    let last = archive(&bench, "hlth").pop().unwrap();
    assert_eq!(
        (last["s"].as_str(), last["st"].as_str()),
        (Some("ok"), Some("clear"))
    );
    assert!(
        bench
            .read("var/lib/axiom/smart-baseline.tsv")
            .contains("TOSHIBA_MQ04UBD200-0004\t197\t8\n")
    );
}

#[test]
fn a_reallocated_sector_on_the_first_sight_is_not_an_alarm_but_growth_is() {
    let bench = Bench::new();
    let all = server(&bench);
    journal(&bench, SINCE_DEFAULT, "", "");
    assert_eq!(
        run(&env(&bench, NOW)),
        0,
        "the Toshiba disk has 1 from the start"
    );
    let grown = with_attribute(&all["sdb"], 5, None, Some(4));
    bench.route("smartctl -j -H -A /dev/sdb", &grown);
    journal(&bench, NOW, "", "");
    assert_eq!(run(&env(&bench, NOW + 86_400)), 1);
    assert!(
        open(&bench)[0].starts_with("warning smart:TOSHIBA_MQ04UBD200-0004:reallocated: "),
        "{:?}",
        open(&bench)
    );
}

#[test]
fn smartctl_exit_bits_map_to_findings() {
    for (code, key, severity, alerts) in [
        (8, "status", "critical", 1),
        (16, "status", "critical", 1),
        (128, "selftest", "warning", 1),
        (64, "errorlog", "notice", 0),
    ] {
        let bench = Bench::new();
        let all = server(&bench);
        bench.route_exit("smartctl -j -H -A /dev/sdc", code, &all["sdc"].clone());
        journal(&bench, SINCE_DEFAULT, "", "");
        assert_eq!(run(&env(&bench, NOW)), alerts, "exit {code}");
        let state = bench.read("var/lib/axiom/health-state.tsv");
        assert!(
            state.starts_with(&format!(
                "smart:ST4000DM004-2U9104-0003:{key}\t{severity}\t"
            )),
            "exit {code}: {state}"
        );
    }
}

#[test]
fn temperature_limits_differ_for_hdd_and_ssd() {
    let bench = Bench::new();
    let all = server(&bench);
    // sdc: raw temperature is rewritten to 56 (warning) / sda to 69 (fine for an SSD).
    bench.route(
        "smartctl -j -H -A /dev/sdc",
        &with_attribute(&all["sdc"], 194, None, Some(56)),
    );
    bench.route(
        "smartctl -j -H -A /dev/sda",
        &with_attribute(&all["sda"], 194, None, Some(69)),
    );
    journal(&bench, SINCE_DEFAULT, "", "");
    assert_eq!(
        run(&env(&bench, NOW)),
        1,
        "56 is too hot for an HDD, 69 is fine for an SSD"
    );
    assert_eq!(
        open(&bench),
        [
            "warning smart:ST4000DM004-2U9104-0003:temperature: ST4000DM004-2U9104-0003 (/dev/sdc) is at 56 °C."
        ]
    );
}

#[test]
fn ssd_wear_below_the_limits_alerts() {
    let bench = Bench::new();
    let all = server(&bench);
    let worn = with_attribute(&all["sda"], 233, Some(9), None);
    bench.route("smartctl -j -H -A /dev/sda", &worn);
    journal(&bench, SINCE_DEFAULT, "", "");
    assert_eq!(run(&env(&bench, NOW)), 1);
    assert_eq!(
        open(&bench),
        [
            "critical smart:SAMSUNG_MZNTY128HDHP-00000-0001:wear: SAMSUNG_MZNTY128HDHP-00000-0001 has 9 % of its life left."
        ]
    );
}

#[test]
fn a_usb_disk_is_read_again_through_the_sat_pass_through() {
    let bench = Bench::new();
    let all = server(&bench);
    bench.route_exit(
        "smartctl -j -H -A /dev/sdb",
        1,
        &json_fixture("srv", "smartctl-j-h-a-dev-sdd.txt"),
    );
    bench.route("smartctl -j -H -A -d sat /dev/sdb", &all["sdb"].clone());
    journal(&bench, SINCE_DEFAULT, "", "");
    assert_eq!(run(&env(&bench, NOW)), 0);
    assert_eq!(archive(&bench, "smart").len(), 4);
}

#[test]
fn an_unreadable_disk_is_unchecked_not_healthy_and_keeps_its_other_findings() {
    let bench = Bench::new();
    let all = server(&bench);
    bench.route_exit("smartctl -j -H -A /dev/sdb", 2, "");
    bench.route_exit("smartctl -j -H -A -d sat /dev/sdb", 2, "");
    journal(&bench, SINCE_DEFAULT, "", "");
    assert_eq!(run(&env(&bench, NOW)), 0, "a notice is not an alert");
    let state = bench.read("var/lib/axiom/health-state.tsv");
    assert!(
        state.contains("smart:TOSHIBA_MQ04UBD200-0004:unchecked\tnotice\t"),
        "{state}"
    );
    assert!(state.contains("(smartctl status 2); the disk is NOT confirmed healthy."));
    assert_eq!(archive(&bench, "smart").len(), 3);

    // The disk answers again: the notice is closed.
    bench.route("smartctl -j -H -A /dev/sdb", &all["sdb"].clone());
    journal(&bench, NOW, "", "");
    let _ = run(&env(&bench, NOW + 86_400));
    assert_eq!(bench.read("var/lib/axiom/health-state.tsv"), "");
}

#[test]
fn the_message_of_the_program_explains_an_unreadable_disk() {
    let bench = Bench::new();
    server(&bench);
    let bridge = json_fixture("srv", "smartctl-j-h-a-dev-sdd.txt");
    bench.route_exit("smartctl -j -H -A /dev/sdb", 1, &bridge);
    bench.route_exit("smartctl -j -H -A -d sat /dev/sdb", 1, &bridge);
    journal(&bench, SINCE_DEFAULT, "", "");
    assert_eq!(run(&env(&bench, NOW)), 0);
    let state = bench.read("var/lib/axiom/health-state.tsv");
    assert!(
        state.contains("(smartctl status 1: /dev/sdd: Unknown USB bridge"),
        "{state}"
    );
}

#[test]
fn smartctl_output_in_an_unknown_format_is_a_warning_not_a_quiet_pass() {
    let bench = Bench::new();
    server(&bench);
    bench.route_exit(
        "smartctl -j -H -A /dev/sdb",
        0,
        "SMART overall-health: PASSED\n",
    );
    journal(&bench, SINCE_DEFAULT, "", "");
    assert_eq!(run(&env(&bench, NOW)), 1);
    let state = bench.read("var/lib/axiom/health-state.tsv");
    assert!(
        state.contains("smart:TOSHIBA_MQ04UBD200-0004:format\twarning\t"),
        "{state}"
    );
    assert!(state.contains("unknown format (not JSON"), "{state}");
}

#[test]
fn without_smartctl_or_disks_nothing_is_confirmed() {
    let bench = Bench::new();
    bench
        .runner
        .route_error("smartctl --version", "cannot start smartctl: not found");
    journal(&bench, SINCE_DEFAULT, "", "");
    let _ = run(&env(&bench, NOW));
    assert!(
        bench
            .read("var/lib/axiom/health-state.tsv")
            .contains("smart:all:unchecked\tnotice\t")
    );

    let bench = Bench::new();
    bench.route("smartctl --version", "x\n");
    bench.route(
        "lsblk -J -d -o NAME,TYPE,ROTA",
        r#"{"blockdevices":[{"name":"sr0","type":"rom","rota":true}]}"#,
    );
    journal(&bench, SINCE_DEFAULT, "", "");
    let _ = run(&env(&bench, NOW));
    assert!(
        bench
            .read("var/lib/axiom/health-state.tsv")
            .contains("No physical disk was found: nothing is checked.")
    );
}

#[test]
fn a_finding_keeps_its_worst_severity_and_escalates_once() {
    let bench = Bench::new();
    let env = env(&bench, NOW);
    let mut run = Run::new(&env, false);
    run.report("kernel:oom", Severity::Warning, "first");
    run.report("kernel:oom", Severity::Critical, "worse");
    run.report("kernel:oom", Severity::Notice, "better");
    run.report("kernel:oom", Severity::Notice, "again");
    assert_eq!(run.finish(), 2, "new warning and the escalation");
    let state = bench.read("var/lib/axiom/health-state.tsv");
    assert_eq!(
        state,
        format!("kernel:oom\tcritical\t{NOW}\t{NOW}\t4\tagain\n")
    );
    let events = archive(&bench, "hlth");
    let steps: Vec<&str> = events.iter().map(|e| e["st"].as_str().unwrap()).collect();
    assert_eq!(steps, ["new", "esc"]);
}

#[test]
fn details_are_single_line_and_at_most_300_characters() {
    let bench = Bench::new();
    let env = env(&bench, NOW);
    let mut run = Run::new(&env, false);
    let long = format!("a\tb\nc{}", "x".repeat(400));
    run.report("kernel:oom", Severity::Warning, &long);
    run.finish();
    let state = bench.read("var/lib/axiom/health-state.tsv");
    let detail = state.trim_end().rsplit('\t').next().unwrap();
    assert_eq!(detail.chars().count(), 300);
    assert!(detail.starts_with("a b cxxx"));
}

#[test]
fn an_unreadable_mdstat_is_a_finding_and_a_missing_one_is_silent() {
    let bench = Bench::new();
    journal(&bench, SINCE_DEFAULT, "", "");
    bench
        .runner
        .route_error("smartctl --version", "no smartctl");
    let _ = std::fs::remove_file(bench.dir.path().join("proc/mdstat"));
    let _ = run(&env(&bench, NOW));
    let quiet = std::fs::read_to_string(bench.dir.path().join("var/lib/axiom/health-state.tsv"))
        .unwrap_or_default();
    assert!(!quiet.contains("raid:mdstat"), "{quiet}");
    std::fs::create_dir_all(bench.dir.path().join("proc/mdstat")).unwrap();
    journal(&bench, NOW, "", "");
    let _ = run(&env(&bench, NOW + 86_400));
    let state = std::fs::read_to_string(bench.dir.path().join("var/lib/axiom/health-state.tsv"))
        .unwrap_or_default();
    assert!(state.contains("raid:mdstat"), "{state}");
}

#[test]
fn the_raid_status_is_judged_and_closed_only_when_readable() {
    let bench = Bench::new();
    journal(&bench, SINCE_DEFAULT, "", "");
    bench
        .runner
        .route_error("smartctl --version", "no smartctl");
    bench.write(
        "proc/mdstat",
        "Personalities : [raid1]\nmd127 : active raid1 sdb1[1]\n      1953381376 blocks super 1.2 [2/1] [U_]\n\nmd1 : inactive sdc1[0](S)\n      100 blocks\n\nunused devices: <none>\n",
    );
    assert_eq!(run(&env(&bench, NOW)), 2);
    assert_eq!(
        open(&bench),
        [
            "critical raid:md127: The RAID md127 is degraded (U_); a member is missing.",
            "critical raid:md1: The RAID md1 is inactive (it is not running)."
        ]
    );

    // Unreadable mdstat: nothing is judged, nothing is closed.
    std::fs::remove_file(bench.dir.path().join("proc/mdstat")).unwrap();
    journal(&bench, NOW, "", "");
    let _ = run(&env(&bench, NOW + 86_400));
    assert!(
        bench
            .read("var/lib/axiom/health-state.tsv")
            .contains("raid:md127")
    );

    // Healthy again: closed.
    bench.write("proc/mdstat", &fixture("mdstat"));
    journal(&bench, NOW + 86_400, "", "");
    let _ = run(&env(&bench, NOW + 2 * 86_400));
    assert!(
        !bench
            .read("var/lib/axiom/health-state.tsv")
            .contains("raid:")
    );
}

#[test]
fn a_running_sync_is_only_a_notice() {
    let bench = Bench::new();
    bench
        .runner
        .route_error("smartctl --version", "no smartctl");
    journal(&bench, SINCE_DEFAULT, "", "");
    bench.write(
        "proc/mdstat",
        "md127 : active raid1 sdb1[1] sdd1[0]\n      1953381376 blocks super 1.2 [2/2] [UU]\n      [=>...................]  resync = 12.6% (246/1953) finish=1.0min\n",
    );
    assert_eq!(run(&env(&bench, NOW)), 0);
    let state = bench.read("var/lib/axiom/health-state.tsv");
    assert!(state.contains("raid:md127-sync\tnotice\t"), "{state}");
    assert!(state.contains("The RAID md127 is resyncing (12.6 %)."));
}

#[test]
fn a_running_recovery_reads_recovering() {
    let bench = Bench::new();
    bench
        .runner
        .route_error("smartctl --version", "no smartctl");
    journal(&bench, SINCE_DEFAULT, "", "");
    bench.write(
        "proc/mdstat",
        "md127 : active raid1 sdb1[1] sdd1[0]\n      1953381376 blocks super 1.2 [2/1] [U_]\n      [=>...................]  recovery = 3.0% (60/1953) finish=1.0min\n",
    );
    // A rebuilding array is degraded, so this run also alerts; only the text counts here.
    let _ = run(&env(&bench, NOW));
    let state = bench.read("var/lib/axiom/health-state.tsv");
    assert!(
        state.contains("The RAID md127 is recovering (3.0 %)."),
        "{state}"
    );
}

#[test]
fn kernel_lines_are_classified_by_the_first_matching_rule() {
    let cases = [
        (
            "blk_update_request: I/O error, dev sdb",
            Kind::Rule("io-error", Severity::Critical),
        ),
        (
            "EXT4-fs error (device md127): ext4_find_entry",
            Kind::Rule("fs-error", Severity::Critical),
        ),
        (
            "md/raid1:md127: Disk failure on sdb1, disabling device.",
            Kind::Rule("raid", Severity::Critical),
        ),
        (
            "mce: [Hardware Error]: Machine check events logged",
            Kind::Rule("hardware", Severity::Critical),
        ),
        (
            "Oops: 0000 [#1] SMP",
            Kind::Rule("kernel-bug", Severity::Critical),
        ),
        (
            "ata2.00: exception Emask 0x10 SAct 0x0 SErr 0x0",
            Kind::Rule("ata-reset", Severity::Warning),
        ),
        (
            "usb 2-1: reset SuperSpeed USB device number 3 using xhci_hcd",
            Kind::Rule("usb-reset", Severity::Warning),
        ),
        (
            "usb 2-1: USB disconnect, device number 3",
            Kind::Rule("usb-reset", Severity::Warning),
        ),
        (
            "CPU0: Core temperature above threshold, cpu clock throttled",
            Kind::Rule("overheat", Severity::Warning),
        ),
        (
            "Out of memory: Killed process 123 (java)",
            Kind::Rule("oom", Severity::Warning),
        ),
        (
            "INFO: task jbd2/md127-8:1234 blocked for more than 120 seconds.",
            Kind::Rule("hung-task", Severity::Warning),
        ),
        ("ata3: SATA link down (SStatus 0 SControl 300)", Kind::Noise),
        (
            "br-1a2b3c4d5e6f: port 1(veth1a2b3c4) entered blocking state",
            Kind::Noise,
        ),
        ("ACPI: Power Button [PWRF]", Kind::Noise),
        ("something entirely new happened", Kind::Unknown),
        (
            "buffer i/o error on dev sdb1 (lower case)",
            Kind::Rule("io-error", Severity::Critical),
        ),
    ];
    for (line, expected) in cases {
        assert_eq!(classify(line), expected, "{line}");
    }
}

#[test]
fn the_kernel_log_is_counted_per_rule_and_the_cursor_moves() {
    let bench = Bench::new();
    bench
        .runner
        .route_error("smartctl --version", "no smartctl");
    let warning = "\
2026-12-10T02:00:01+0100 srv kernel: ata2.00: exception Emask 0x10 SAct 0x0 SErr 0x0 action 0x6 frozen
2026-12-10T02:00:02+0100 srv kernel: ata2: hard resetting link
2026-12-10T02:00:03+0100 srv kernel: [UFW BLOCK] IN=enp0s31f6 OUT= SRC=192.168.178.1
2026-12-10T02:00:04+0100 srv kernel: some unknown warning
2026-12-10T02:00:05+0100 srv kernel: some other unknown warning
2026-12-10T02:00:06+0100 srv kernel: veth12ab34: renamed from eth0
";
    let info = "\
2026-12-10T02:10:00+0100 srv kernel: usb 2-1: USB disconnect, device number 3
2026-12-10T02:10:01+0100 srv kernel: random info line that must not count
";
    journal(&bench, SINCE_DEFAULT, warning, info);
    assert_eq!(run(&env(&bench, NOW)), 2);
    let found = open(&bench);
    assert!(
        found[0].starts_with("warning kernel:ata-reset: 2 kernel message(s) of the kind ata-reset since 2026-12-09 01:04; first: srv kernel: ata2.00: exception"),
        "{found:?}"
    );
    assert!(
        found[1].starts_with("warning kernel:usb-reset: "),
        "{found:?}"
    );
    let counts: Vec<(String, i64)> = archive(&bench, "kern")
        .iter()
        .map(|e| {
            (
                e["r"].as_str().unwrap().to_owned(),
                e["n"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        counts,
        [
            ("ata-reset".to_owned(), 2),
            ("unknown".to_owned(), 2),
            ("usb-reset".to_owned(), 1)
        ]
    );
    assert_eq!(
        bench.read("var/lib/axiom/health-kernel-cursor"),
        format!("{NOW}\n")
    );
}

#[test]
fn a_valid_cursor_is_the_start_and_an_invalid_one_falls_back() {
    let bench = Bench::new();
    bench
        .runner
        .route_error("smartctl --version", "no smartctl");
    bench.write(
        "var/lib/axiom/health-kernel-cursor",
        &format!("{}\n", NOW - 600),
    );
    journal(&bench, NOW - 600, "", "");
    let _ = run(&env(&bench, NOW));
    assert_eq!(
        bench.read("var/lib/axiom/health-kernel-cursor"),
        format!("{NOW}\n")
    );

    for bad in ["garbage\n", &format!("{}\n", NOW + 1000), "123\n"] {
        let bench = Bench::new();
        bench
            .runner
            .route_error("smartctl --version", "no smartctl");
        bench.write("var/lib/axiom/health-kernel-cursor", bad);
        journal(&bench, SINCE_DEFAULT, "", "");
        let _ = run(&env(&bench, NOW));
        assert_eq!(
            bench.read("var/lib/axiom/health-kernel-cursor"),
            format!("{NOW}\n"),
            "{bad:?} must fall back to the last 26 hours"
        );
    }
}

#[test]
fn the_real_firewall_noise_of_the_server_is_filtered() {
    let bench = Bench::new();
    bench
        .runner
        .route_error("smartctl --version", "no smartctl");
    let real = crate::testing::json_fixture("srv", "journalctl-k-p-warning-o-json.txt");
    bench.route(
        &format!("journalctl -k -b all -p warning --since @{SINCE_DEFAULT} --no-pager -o json"),
        &real,
    );
    bench.route(
        &format!("journalctl -k -b all -p info --since @{SINCE_DEFAULT} --no-pager -o json"),
        "",
    );
    assert_eq!(run(&env(&bench, NOW)), 0);
    assert!(
        archive(&bench, "kern").is_empty(),
        "UFW lines are dropped before counting"
    );
}

#[test]
fn a_journal_in_an_unknown_format_is_a_notice_and_the_cursor_stays() {
    let bench = Bench::new();
    bench
        .runner
        .route_error("smartctl --version", "no smartctl");
    bench.route(
        &format!("journalctl -k -b all -p warning --since @{SINCE_DEFAULT} --no-pager -o json"),
        "2026-12-10T02:00:01+0100 srv kernel: ata2: hard resetting link\n",
    );
    bench.route(
        &format!("journalctl -k -b all -p info --since @{SINCE_DEFAULT} --no-pager -o json"),
        "",
    );
    assert_eq!(run(&env(&bench, NOW)), 0);
    assert!(
        bench
            .read("var/lib/axiom/health-state.tsv")
            .contains("kernel:unchecked\tnotice\t"),
        "{}",
        bench.read("var/lib/axiom/health-state.tsv")
    );
    assert_eq!(bench.read("var/lib/axiom/health-kernel-cursor"), "");
}

#[test]
fn a_failed_journal_run_is_unreadable_not_empty() {
    for failing in ["warning", "info"] {
        let bench = Bench::new();
        bench
            .runner
            .route_error("smartctl --version", "no smartctl");
        journal(&bench, SINCE_DEFAULT, "", "");
        bench.route_exit(
            &format!(
                "journalctl -k -b all -p {failing} --since @{SINCE_DEFAULT} --no-pager -o json"
            ),
            1,
            "",
        );
        assert_eq!(run(&env(&bench, NOW)), 0);
        assert!(
            bench
                .read("var/lib/axiom/health-state.tsv")
                .contains("kernel:unchecked\tnotice\t"),
            "{failing}"
        );
        assert_eq!(bench.read("var/lib/axiom/health-kernel-cursor"), "");
    }
}

#[test]
fn a_journal_message_that_is_null_does_not_block_the_check() {
    let bench = Bench::new();
    bench
        .runner
        .route_error("smartctl --version", "no smartctl");
    bench.route(
        &format!("journalctl -k -b all -p warning --since @{SINCE_DEFAULT} --no-pager -o json"),
        "{\"MESSAGE\":null,\"_HOSTNAME\":\"srv\",\"SYSLOG_IDENTIFIER\":\"kernel\",\"__REALTIME_TIMESTAMP\":\"1797036057851091\"}\n",
    );
    bench.route(
        &format!("journalctl -k -b all -p info --since @{SINCE_DEFAULT} --no-pager -o json"),
        "",
    );
    assert_eq!(run(&env(&bench, NOW)), 0);
    assert!(
        !bench
            .read("var/lib/axiom/health-state.tsv")
            .contains("kernel:unchecked"),
    );
    assert_ne!(bench.read("var/lib/axiom/health-kernel-cursor"), "");
}

#[test]
fn an_unreadable_kernel_log_is_a_notice_and_the_cursor_stays() {
    let bench = Bench::new();
    bench
        .runner
        .route_error("smartctl --version", "no smartctl");
    bench.runner.route_error(
        &format!("journalctl -k -b all -p warning --since @{SINCE_DEFAULT} --no-pager -o json"),
        "cannot start journalctl",
    );
    assert_eq!(run(&env(&bench, NOW)), 0);
    assert!(
        bench
            .read("var/lib/axiom/health-state.tsv")
            .contains("kernel:unchecked\tnotice\t")
    );
    assert_eq!(bench.read("var/lib/axiom/health-kernel-cursor"), "");
}

#[test]
fn show_prints_two_lines_per_finding_or_the_hint() {
    let bench = Bench::new();
    let mut out = Vec::new();
    show(&bench.paths, &berlin(), &mut out).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "No open finding. (Checks run once a night; \"axiom health run\" runs them now.)\n"
    );
    bench.write(
        "var/lib/axiom/health-state.tsv",
        &format!("kernel:io-error\tcritical\t{NOW}\t{NOW}\t3\t2 kernel message(s) of the kind io-error\nraid:md127\twarning\t{NOW}\t{NOW}\t1\tdegraded\n"),
    );
    let mut out = Vec::new();
    show(&bench.paths, &berlin(), &mut out).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "critical  kernel:io-error (since 2026-12-10, seen 3 times)\n          2 kernel message(s) of the kind io-error\nwarning   raid:md127 (since 2026-12-10, seen 1 times)\n          degraded\n"
    );
}

#[test]
fn the_state_file_ignores_invalid_keys_and_is_written_sorted() {
    let bench = Bench::new();
    bench
        .runner
        .route_error("smartctl --version", "no smartctl");
    journal(&bench, SINCE_DEFAULT, "", "");
    bench.write(
        "var/lib/axiom/health-state.tsv",
        "bad key\tcritical\t1\t1\t1\tx\nraid:md9\twarning\t5\t6\t7\tkeep me\n",
    );
    // raid domain did not run (no mdstat), so the valid finding stays untouched.
    let _ = run(&env(&bench, NOW));
    let state = bench.read("var/lib/axiom/health-state.tsv");
    assert!(
        state.starts_with("raid:md9\twarning\t5\t6\t7\tkeep me\n"),
        "{state}"
    );
    assert!(!state.contains("bad key"));
}

/// The `NVMe` layout that smartctl documents; no `NVMe` disk is available to
/// record (DECISIONS.md, V-057).
fn nvme_json(warning: i64, spare: i64, used: i64, media: i64, temp: i64) -> String {
    json!({
        "json_format_version": [1, 0],
        "smart_status": {"passed": true},
        "temperature": {"current": temp},
        "nvme_smart_health_information_log": {
            "critical_warning": warning,
            "available_spare": spare,
            "available_spare_threshold": 10,
            "percentage_used": used,
            "media_errors": media,
        }
    })
    .to_string()
}

#[test]
fn an_nvme_disk_is_judged_by_its_health_log_and_its_temperature() {
    let bench = Bench::new();
    server(&bench);
    bench.route_exit(
        "smartctl -j -H -A /dev/sdb",
        0,
        &nvme_json(0, 100, 3, 0, 85),
    );
    journal(&bench, SINCE_DEFAULT, "", "");
    let _ = run(&env(&bench, NOW));
    let state = bench.read("var/lib/axiom/health-state.tsv");
    assert!(
        state.contains("smart:TOSHIBA_MQ04UBD200-0004:temperature\tcritical\t"),
        "{state}"
    );
    assert!(!state.contains("kernel:unchecked"), "{state}");

    // Warnings of the disk, a used-up life and growing media errors.
    bench.route_exit("smartctl -j -H -A /dev/sdb", 0, &nvme_json(4, 5, 95, 3, 30));
    let _ = run(&env(&bench, NOW + 86_400));
    let state = bench.read("var/lib/axiom/health-state.tsv");
    for key in ["status", "spare", "wear", "media-errors"] {
        assert!(
            state.contains(&format!("smart:TOSHIBA_MQ04UBD200-0004:{key}\t")),
            "{key}: {state}"
        );
    }
}

#[test]
fn the_failing_exit_bit_counts_even_without_a_table() {
    let bench = Bench::new();
    server(&bench);
    let bridge = json_fixture("srv", "smartctl-j-h-a-dev-sdd.txt");
    bench.route_exit("smartctl -j -H -A /dev/sdb", 8, &bridge);
    bench.route_exit("smartctl -j -H -A -d sat /dev/sdb", 8, &bridge);
    journal(&bench, SINCE_DEFAULT, "", "");
    let _ = run(&env(&bench, NOW));
    let state = bench.read("var/lib/axiom/health-state.tsv");
    assert!(
        state.contains("smart:TOSHIBA_MQ04UBD200-0004:status\tcritical\t"),
        "{state}"
    );
    assert!(
        state.contains("smart:TOSHIBA_MQ04UBD200-0004:unchecked\t"),
        "{state}"
    );
}

#[test]
fn an_old_cursor_reads_only_the_last_three_days() {
    let bench = Bench::new();
    bench
        .runner
        .route_error("smartctl --version", "no smartctl");
    bench.write(
        "var/lib/axiom/health-kernel-cursor",
        &format!("{}\n", NOW - 30 * 86_400),
    );
    journal(&bench, NOW - 3 * 86_400, "", "");
    assert_eq!(run(&env(&bench, NOW)), 0);
    assert_eq!(
        bench.read("var/lib/axiom/health-kernel-cursor"),
        format!("{NOW}\n")
    );
}

#[test]
fn a_cut_journal_is_judged_at_both_ends_and_the_cursor_moves_on() {
    // V-261: the broken lines at the cut must not make the whole log
    // unreadable, else the period grows every night.
    let bench = Bench::new();
    bench
        .runner
        .route_error("smartctl --version", "no smartctl");
    let head = journal_json("2026-12-10T02:00:01+0100 srv kernel: ata2: hard resetting link\n");
    let tail = journal_json(
        "2026-12-10T02:10:00+0100 srv kernel: usb 2-1: USB disconnect, device number 3\n",
    );
    let cut = format!(
        "{head}{{\"MESSAGE\":\"broken\n{} 99 bytes in the middle dropped, the beginning and the end are kept]\nken\"}}\n{tail}",
        crate::exec::CUT_MARK
    );
    bench.route(
        &format!("journalctl -k -b all -p warning --since @{SINCE_DEFAULT} --no-pager -o json"),
        &cut,
    );
    bench.route(
        &format!("journalctl -k -b all -p info --since @{SINCE_DEFAULT} --no-pager -o json"),
        "",
    );
    assert_eq!(run(&env(&bench, NOW)), 2);
    let found = open(&bench).join("\n");
    for kind in ["kernel:ata-reset", "kernel:usb-reset"] {
        assert!(found.contains(kind), "{kind}: {found}");
    }
    let state = bench.read("var/lib/axiom/health-state.tsv");
    assert!(state.contains("kernel:truncated\tnotice\t"), "{state}");
    assert!(!state.contains("kernel:unchecked"), "{state}");
    assert_eq!(
        bench.read("var/lib/axiom/health-kernel-cursor"),
        format!("{NOW}\n")
    );
}

/// V-264, the incident of 2026-12-22: folders in the trash of a group folder
/// belonged to root and could not be deleted.
#[test]
fn foreign_owners_in_the_nextcloud_data_are_found_weekly_and_while_open() {
    let bench = Bench::new();
    let find = "docker exec -u root nextcloud-aio-nextcloud find /mnt/ncdata -path /mnt/ncdata/lost+found -prune -o ! -user www-data -prune -print";
    let key = |bench: &Bench| {
        open_findings(&bench.paths)
            .into_iter()
            .find(|(_, key, _)| key == "nextcloud:owner")
    };
    let calls = |bench: &Bench| {
        bench
            .runner
            .calls()
            .iter()
            .filter(|c| c.args.contains(&"find".to_owned()))
            .count()
    };
    let day = 86_400;
    bench.route(
        find,
        "/mnt/ncdata/__groupfolders/trash/2/Ordner.d1766400000\n",
    );
    let _ = run(&env(&bench, NOW));
    let (severity, _, detail) = key(&bench).unwrap();
    assert_eq!(severity, "warning");
    assert!(
        detail.contains("trash/2/Ordner") && detail.contains("chown"),
        "{detail}"
    );

    // Fixed: the open finding is looked at again the next day and closes.
    let fixed = Bench::new();
    fixed.route(find, "");
    std::fs::create_dir_all(fixed.paths.state_dir()).unwrap();
    std::fs::copy(bench.paths.health_state(), fixed.paths.health_state()).unwrap();
    let _ = run(&env(&fixed, NOW + day));
    assert!(key(&fixed).is_none());
    // While green, once a week only.
    let _ = run(&env(&fixed, NOW + 2 * day));
    assert_eq!(calls(&fixed), 1);
    let _ = run(&env(&fixed, NOW + 8 * day));
    assert_eq!(calls(&fixed), 2);
}

#[test]
fn a_stopped_nextcloud_is_not_checked_and_stays_due() {
    let bench = Bench::new();
    let find = "docker exec -u root nextcloud-aio-nextcloud find /mnt/ncdata -path /mnt/ncdata/lost+found -prune -o ! -user www-data -prune -print";
    bench.route_exit(find, 1, "");
    let _ = run(&env(&bench, NOW));
    assert!(
        !bench
            .paths
            .state_dir()
            .join("health-nextcloud-checked")
            .exists()
    );
    assert!(
        !open_findings(&bench.paths)
            .iter()
            .any(|f| f.1 == "nextcloud:owner")
    );
}
