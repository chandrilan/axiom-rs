use super::*;
use crate::exec::{Output, RoutedRunner};

const FINDMNT: &str = "findmnt -J -l -o TARGET,FSTYPE,UUID,FSROOT";

/// `findmnt` for these mounts: target, type, uuid, fsroot.
fn mounts(list: &[(&str, &str, &str, &str)]) -> String {
    let entries: Vec<String> = list
        .iter()
        .map(|(target, fstype, uuid, root)| {
            format!(
                r#"{{"target":"{target}","fstype":"{fstype}","uuid":"{uuid}","fsroot":"{root}"}}"#
            )
        })
        .collect();
    format!(r#"{{"filesystems":[{}]}}"#, entries.join(","))
}

fn routed(found: &[(&str, &str, &str, &str)], lists: &[(&str, &str)]) -> RoutedRunner {
    let runner = RoutedRunner::default();
    runner.route(FINDMNT, Output::exited(0, &mounts(found), ""));
    for (mount, list) in lists {
        runner.route(
            &format!("btrfs subvolume list -a {mount}"),
            Output::exited(0, list, ""),
        );
    }
    runner
}

fn piece(subvolume: &str, inner: &str, at: &str) -> Piece {
    Piece {
        subvolume: PathBuf::from(subvolume),
        inner: PathBuf::from(inner),
        at: PathBuf::from(at),
    }
}

/// Recorded on a loop device with `@`, `@home` and a subvolume inside `@`.
const SYSTEM_LIST: &str = "ID 256 gen 7 top level 5 path <FS_TREE>/@
ID 257 gen 7 top level 5 path <FS_TREE>/@home
ID 258 gen 7 top level 256 path @/data/nested
ID 259 gen 7 top level 256 path @/var/lib/docker
ID 260 gen 7 top level 256 path @/.axiom-snapshot/run-0
ID 261 gen 7 top level 5 path <FS_TREE>/timeshift-btrfs/snapshots/2026-12-25_00-00-00/@
";

#[test]
fn the_system_is_the_root_subvolume_with_every_part_that_belongs_to_it() {
    let found = [
        ("/", "btrfs", "a", "/@"),
        ("/home", "btrfs", "a", "/@home"),
        ("/boot/efi", "vfat", "e", "/"),
        ("/mnt/data", "btrfs", "b", "/"),
    ];
    let runner = routed(&found, &[("/", SYSTEM_LIST), ("/home", SYSTEM_LIST)]);
    let layout = Layout::read(&runner, Path::new("/")).unwrap();
    assert_eq!(
        layout.system().unwrap(),
        [
            piece("/", "", "/"),
            piece("/home", "", "/home"),
            piece("/data/nested", "", "/data/nested"),
        ]
    );
}

#[test]
fn a_subvolume_with_an_active_swap_file_stays_out_of_the_system() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("proc")).unwrap();
    std::fs::write(
        dir.path().join("proc/swaps"),
        "Filename Type Size Used Priority\n/data/nested/swapfile file 1 0 -2\n",
    )
    .unwrap();
    let found = [("/", "btrfs", "a", "/@"), ("/home", "btrfs", "a", "/@home")];
    let runner = routed(&found, &[("/", SYSTEM_LIST), ("/home", SYSTEM_LIST)]);
    let layout = Layout::read(&runner, dir.path()).unwrap();
    assert_eq!(
        layout.system().unwrap(),
        [piece("/", "", "/"), piece("/home", "", "/home")]
    );
}

#[test]
fn a_path_is_shown_with_what_lies_below_it_or_not_at_all() {
    let found = [
        ("/", "btrfs", "a", "/@"),
        ("/mnt/data", "btrfs", "b", "/"),
        ("/mnt/data/media", "ext4", "c", "/"),
    ];
    let list = "ID 256 gen 7 top level 5 path app
ID 257 gen 7 top level 256 path <FS_TREE>/app/db
";
    let runner = routed(&found, &[("/mnt/data", list), ("/", SYSTEM_LIST)]);
    let layout = Layout::read(&runner, Path::new("/")).unwrap();
    // a folder inside a subvolume: snapshot the subvolume, show the folder
    assert_eq!(
        layout
            .parts(Path::new("/mnt/data/app/files"))
            .unwrap()
            .pieces,
        [piece("/mnt/data/app", "files", "/mnt/data/app/files")]
    );
    // a subvolume inside needs its own snapshot
    assert_eq!(
        layout.parts(Path::new("/mnt/data/app")).unwrap().pieces,
        [
            piece("/mnt/data/app", "", "/mnt/data/app"),
            piece("/mnt/data/app/db", "", "/mnt/data/app/db"),
        ]
    );
    // another disk without Btrfs can be shown by neither way
    let refused = layout.parts(Path::new("/mnt/data")).unwrap_err();
    assert!(refused.contains("/mnt/data/media"), "{refused}");
    let refused = layout.parts(Path::new("/mnt/data/media/x")).unwrap_err();
    assert!(refused.contains("neither on Btrfs"), "{refused}");
}

/// The system disk is not Btrfs yet: what lies on it is copied, the data
/// mounted below it comes from a snapshot.
#[test]
fn what_lies_on_a_system_disk_without_btrfs_is_copied() {
    let found = [
        ("/", "ext4", "s", "/"),
        ("/srv/app/data", "btrfs", "b", "/"),
    ];
    let runner = routed(&found, &[("/srv/app/data", "")]);
    let layout = Layout::read(&runner, Path::new("/")).unwrap();
    let parts = layout.parts(Path::new("/srv/app")).unwrap();
    assert_eq!(parts.copies, [PathBuf::from("/srv/app")]);
    assert_eq!(parts.pieces, [piece("/srv/app/data", "", "/srv/app/data")]);
}

#[test]
fn a_copy_keeps_what_did_not_change_and_needs_room_only_when_new() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("app");
    std::fs::create_dir_all(&source).unwrap();
    let stage = dir.path().join(STAGE);
    let kept = stage.join(source.strip_prefix("/").unwrap());
    let (from, to) = (source.display().to_string(), kept.display().to_string());
    let runner = RoutedRunner::default();
    runner.route(
        &format!("du -sxB1 -- {from}"),
        Output::exited(0, "1000\t/x\n", ""),
    );
    let df = format!(
        "df -B1 --output=avail -- {}",
        kept.parent().unwrap().display()
    );
    runner.route(&df, Output::exited(0, "Avail\n500\n", ""));
    let refused = copy(&runner, &stage, &source).unwrap_err();
    assert!(refused.contains("no room"), "{refused}");
    // With the copy there, only what changed is written.
    std::fs::create_dir_all(&kept).unwrap();
    let rsync = format!("rsync -aHAXx --numeric-ids --delete --sparse -- {from}/ {to}/");
    runner.route(&rsync, Output::exited(0, "", ""));
    assert_eq!(
        copy(&runner, &stage, &source).unwrap(),
        (kept.clone(), source.clone())
    );
    runner.route(&rsync, Output::exited(23, "", "boom"));
    assert!(copy(&runner, &stage, &source).is_err());
    assert!(!kept.exists(), "a half copy is not kept");
}

#[test]
fn snapshots_are_taken_bound_removed_and_leftovers_swept() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    let found = [("/srv", "btrfs", "a", "/")];
    let runner = routed(&found, &[("/srv", "")]);
    let layout = Layout::read(&runner, base).unwrap();
    let pieces = layout.parts(Path::new("/srv/app")).unwrap().pieces;
    let folder = base.join("srv").join(FOLDER);
    let at = folder.join("run-0").display().to_string();
    let take = format!("btrfs subvolume snapshot -r /srv {at}");
    runner.route(&take, Output::exited(0, "", ""));
    runner.route(
        &format!("btrfs subvolume delete {at}"),
        Output::exited(0, "", ""),
    );
    let mut view = View::take(&layout, &pieces, "run").unwrap();
    assert_eq!(
        view.binds,
        [(folder.join("run-0/app"), PathBuf::from("/srv/app"))]
    );
    assert!(view.drop_all(&runner).is_empty());
    // what an interrupted run left behind
    std::fs::create_dir_all(folder.join("run-0")).unwrap();
    assert!(sweep(&layout).is_empty());
    let deletes = runner
        .calls()
        .iter()
        .filter(|c| c.display().starts_with("btrfs subvolume delete"))
        .count();
    assert_eq!(deletes, 2);
}

#[test]
fn the_program_runs_behind_the_binds_with_every_value_as_an_argument() {
    let args = wrapped(
        &[(PathBuf::from("/s/0"), PathBuf::from("/srv/a b"))],
        Path::new("/"),
        "borg",
        &["create", "::x", "/srv/a b"],
    );
    assert_eq!(
        args[..5],
        ["--mount", "--propagation", "private", "--", "sh"]
    );
    assert_eq!(
        args[8..],
        [
            "/s/0", "/srv/a b", "--", "/", "borg", "create", "::x", "/srv/a b"
        ]
    );
}
