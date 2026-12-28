use super::*;
use crate::exec::{Output, RoutedRunner};
use jiff::tz::TimeZone;
use std::cell::RefCell;

/// 2026-12-27 02:40 UTC.
const NOW: i64 = 1_798_339_200;

struct Rig {
    dir: tempfile::TempDir,
    runner: RoutedRunner,
}

/// A data disk mounted at `/data` with the subvolumes `photos` and `a/docs`.
fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let runner = RoutedRunner::new();
    let ok = |line: &str, out: &str| runner.route(line, Output::exited(0, out, ""));
    ok(
        "findmnt -J -l -o TARGET,FSTYPE,UUID,FSROOT",
        r#"{"filesystems":[{"target":"/data","fstype":"btrfs","uuid":"b","fsroot":"/"}]}"#,
    );
    ok(
        "btrfs subvolume list -a /data",
        "ID 256 gen 1 top level 5 path photos\nID 257 gen 1 top level 5 path a/docs\n",
    );
    Rig { dir, runner }
}

impl Rig {
    fn daily(&self) -> PathBuf {
        self.dir.path().join("data").join(FOLDER)
    }

    fn allow(&self, from: &str, name: &str) {
        let to = self.daily().join("2026-12-27").join(name);
        self.runner.route(
            &format!("btrfs subvolume snapshot -r {from} {}", to.display()),
            Output::exited(0, "", ""),
        );
    }

    fn run(&self, paths: &[&str], keep: u64) -> (bool, Vec<String>) {
        let said = RefCell::new(Vec::new());
        let say = |text: &str| said.borrow_mut().push(text.to_owned());
        let paths: Vec<String> = paths.iter().map(|p| (*p).to_owned()).collect();
        let code = Snapshots {
            runner: &self.runner,
            root: self.dir.path(),
            zone: &TimeZone::UTC,
            now: NOW,
            say: &say,
        }
        .keep(&[], &paths, keep);
        (code, said.into_inner())
    }

    fn btrfs_calls(&self, what: &str) -> Vec<String> {
        self.runner
            .calls()
            .iter()
            .filter(|c| c.args.get(1).is_some_and(|a| a == what))
            .filter_map(|c| c.args.last().cloned())
            .collect()
    }
}

#[test]
fn each_chosen_subvolume_gets_a_snapshot_at_the_top_of_its_mount() {
    let rig = rig();
    rig.allow("/data/photos", "photos");
    rig.allow("/data/a/docs", "a+docs");
    let (code, said) = rig.run(&["/data/photos", "/data/a/docs"], KEEP);
    assert!(code, "{said:?}");
    assert_eq!(rig.btrfs_calls("snapshot").len(), 2);
}

#[test]
fn the_mount_itself_is_named_after_its_folder() {
    let mount = Path::new("/home");
    assert_eq!(name(mount, mount), "home");
    assert_eq!(name(Path::new("/"), Path::new("/")), "root");
    assert_eq!(name(mount, Path::new("/home/home")), "home+home");
}

#[test]
fn a_plain_folder_is_named_and_the_others_are_still_saved() {
    let rig = rig();
    rig.allow("/data/photos", "photos");
    let (code, said) = rig.run(&["/data/a", "/data/photos"], KEEP);
    assert!(!code);
    assert!(said[0].contains("/data/a is not a subvolume"), "{said:?}");
    assert_eq!(rig.btrfs_calls("snapshot").len(), 1);
}

#[test]
fn days_older_than_the_kept_nights_are_removed_even_with_an_empty_list() {
    let rig = rig();
    for day in ["2026-12-24", "2026-12-25", "2026-12-26", "notes"] {
        std::fs::create_dir_all(rig.daily().join(day)).unwrap();
    }
    let old = rig.daily().join("2026-12-25/photos");
    std::fs::create_dir(&old).unwrap();
    // The stand-in deletes nothing, so the day stays and that is said.
    rig.runner.route(
        &format!("btrfs subvolume delete {}", old.display()),
        Output::exited(0, "", ""),
    );
    let (complete, said) = rig.run(&[], 2);
    assert!(!complete, "{said:?}");
    assert_eq!(rig.btrfs_calls("delete"), [old.display().to_string()]);
    assert!(!rig.daily().join("2026-12-24").exists());
    assert!(rig.daily().join("2026-12-26").exists() && rig.daily().join("notes").exists());
}

#[test]
fn the_snapshot_of_the_backup_is_kept_under_the_name_of_its_subvolume() {
    let rig = rig();
    rig.allow("/data/.axiom-snapshot/run-0", "photos");
    let said = RefCell::new(Vec::new());
    let say = |text: &str| said.borrow_mut().push(text.to_owned());
    let taken = [(
        PathBuf::from("/data/photos"),
        PathBuf::from("/data/.axiom-snapshot/run-0"),
    )];
    let complete = Snapshots {
        runner: &rig.runner,
        root: rig.dir.path(),
        zone: &TimeZone::UTC,
        now: NOW,
        say: &say,
    }
    .keep(&taken, &[], KEEP);
    assert!(complete, "{:?}", said.borrow());
    assert_eq!(rig.btrfs_calls("snapshot").len(), 1);
}
