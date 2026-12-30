use super::*;
use crate::exec::{Output, RoutedRunner};
use std::cell::RefCell;

fn runner(used: u32) -> RoutedRunner {
    let r = RoutedRunner::new();
    let ok = |line: &str, out: &str| r.route(line, Output::exited(0, out, ""));
    ok(
        "findmnt -J -l -t btrfs -o TARGET,UUID",
        r#"{"filesystems":[{"target":"/","uuid":"a"},{"target":"/home","uuid":"a"}]}"#,
    );
    ok(
        "findmnt -J -l -o TARGET,FSTYPE,UUID,FSROOT",
        r#"{"filesystems":[{"target":"/","fstype":"btrfs","uuid":"a","fsroot":"/@"},{"target":"/home","fstype":"btrfs","uuid":"a","fsroot":"/@home"}]}"#,
    );
    let list = "ID 256 gen 7 top level 5 path <FS_TREE>/@
ID 257 gen 7 top level 5 path <FS_TREE>/@home
ID 258 gen 7 top level 256 path @/data/nested
ID 259 gen 7 top level 256 path @/data/nightly/2026-12-27
";
    for mount in ["/", "/home"] {
        ok(&format!("btrfs subvolume list -a {mount}"), list);
        ok(
            &format!("btrfs subvolume list -a -s {mount}"),
            "ID 259 gen 7 cgen 7 top level 256 otime 2026-12-27 03:00:00 path @/data/nightly/2026-12-27\n",
        );
    }
    ok(
        "df -P -- /",
        &format!("h\n/dev/sda2 100 {used} 1 {used}% /\n"),
    );
    ok("df -Pk -- /", "h\n/dev/sda2 100 1 30000000 1% /\n");
    ok("df -Pi -- /", "h\n/dev/sda2 0 0 0 - /\n");
    ok("btrfs filesystem sync /", "");
    ok("df -P -B1 -- /", "h\n/dev/sda2 100 9000000000 1 1% /\n");
    for folder in ["/", "/data/nested", "/home"] {
        ok(&format!("du -sx --block-size=1 -- {folder}"), "1000\t/\n");
        ok(
            &format!("ionice -c3 btrfs filesystem defragment -r -czstd {folder}"),
            "",
        );
    }
    r
}

fn run(r: &RoutedRunner, dry: bool, busy: Option<&str>) -> (Vec<String>, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let busy = || busy.map(str::to_owned);
    pass(r, &dir.path().join(RECORD), dry, &busy)
}

fn pass(
    r: &RoutedRunner,
    record: &Path,
    dry: bool,
    busy: &dyn Fn() -> Option<String>,
) -> (Vec<String>, Vec<String>) {
    let said = RefCell::new(Vec::new());
    let say = |text: &str| said.borrow_mut().push(text.to_owned());
    let code = Defrag {
        runner: r,
        root: Path::new("/"),
        record,
        say: &say,
        busy,
    }
    .run(None, dry);
    assert_eq!(code, 0);
    let done = r
        .calls()
        .iter()
        .filter(|c| c.program == "ionice")
        .filter_map(|c| c.args.last().cloned())
        .collect();
    (done, said.into_inner())
}

#[test]
fn every_subvolume_once_and_no_snapshot() {
    let (done, _) = run(&runner(40), false, None);
    assert_eq!(done, ["/", "/data/nested", "/home"]);
}

#[test]
fn nothing_without_room_in_a_dry_run_or_during_maintenance() {
    let (done, said) = run(&runner(86), false, None);
    assert!(done.is_empty());
    assert!(said[0].contains("less than 15 % or 20 GiB"), "{said:?}");
    // Enough percent, but too few GiB.
    let small = runner(40);
    small.route(
        "df -Pk -- /",
        Output::exited(0, "h\n/dev/sda2 100 1 9000000 1% /\n", ""),
    );
    assert!(run(&small, false, None).0.is_empty());
    let (done, said) = run(&runner(40), true, None);
    assert!(done.is_empty() && said.len() == 3, "{said:?}");
    let (done, _) = run(&runner(40), false, Some("a nightly run is active"));
    assert!(done.is_empty());
}

#[test]
fn a_pass_cut_off_goes_on_where_it_stood() {
    let dir = tempfile::tempdir().unwrap();
    let record = dir.path().join(RECORD);
    let asked = std::cell::Cell::new(0);
    // Maintenance starts after the first folder.
    let busy = || {
        asked.set(asked.get() + 1);
        (asked.get() > 1).then(|| "a nightly run is active".to_owned())
    };
    let (done, _) = pass(&runner(40), &record, false, &busy);
    assert_eq!(done, ["/"]);
    assert_eq!(fs::read_to_string(&record).unwrap(), "/\n");
    let (done, _) = pass(&runner(40), &record, false, &|| None);
    assert_eq!(done, ["/data/nested", "/home"]);
    assert!(!record.exists());
}

/// V-651: what does not fit beside itself is left, and the pass says how much
/// it freed.
#[test]
fn a_folder_too_large_is_left_and_the_gain_is_said() {
    let r = runner(40);
    r.route(
        "du -sx --block-size=1 -- /home",
        Output::exited(0, "99000000000\t/home\n", ""),
    );
    let (done, said) = run(&r, false, None);
    assert_eq!(done, ["/", "/data/nested"]);
    assert!(
        said.iter().any(|s| s.contains("/home holds 99.00 GB")),
        "{said:?}"
    );
    assert!(said.last().unwrap().contains("/: 0 B freed"), "{said:?}");
}
