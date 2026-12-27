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
    for folder in ["/", "/data/nested", "/home"] {
        ok(
            &format!("ionice -c3 btrfs filesystem defragment -r -t 32M {folder}"),
            "",
        );
    }
    r
}

fn run(r: &RoutedRunner, dry: bool, busy: Option<&str>) -> (Vec<String>, Vec<String>) {
    let said = RefCell::new(Vec::new());
    let say = |text: &str| said.borrow_mut().push(text.to_owned());
    let code = Defrag {
        runner: r,
        root: Path::new("/"),
        clock: &|| 0,
        say: &say,
        busy: &|| busy.map(str::to_owned),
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
    let (done, said) = run(&runner(71), false, None);
    assert!(done.is_empty());
    assert!(said[0].contains("less than 30 % free"), "{said:?}");
    let (done, said) = run(&runner(40), true, None);
    assert!(done.is_empty() && said.len() == 3, "{said:?}");
    let (done, _) = run(&runner(40), false, Some("a nightly run is active"));
    assert!(done.is_empty());
}
