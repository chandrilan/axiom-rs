use super::copy;
use super::layout::{self, DataMount, Disk, Layout, Partition, Subvolume};
use super::restore::{self, archives, fstab, node, parse, table};
use crate::testing::Bench;
use std::collections::BTreeMap;

const ESP: &str = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B";
const LINUX: &str = "0FC63DAF-8483-4772-8E79-3D69D8477DE4";

fn partition(number: u32, start: u64, size: u64, fs: &str, mount: &str) -> Partition {
    Partition {
        number,
        start,
        size,
        kind: if fs == "vfat" { ESP } else { LINUX }.to_owned(),
        uuid: format!("PART-{number}"),
        fs: fs.to_owned(),
        fs_uuid: if fs == "vfat" {
            "ABCD-1234".to_owned()
        } else {
            format!("fs-{number}")
        },
        mount: mount.to_owned(),
        ..Partition::default()
    }
}

fn record() -> Layout {
    Layout {
        format: 1,
        uefi: true,
        disk: Disk {
            label: "gpt".to_owned(),
            sector: 512,
            partitions: vec![
                partition(1, 2048, 1_048_576, "vfat", "/boot/efi"),
                partition(2, 1_050_624, 10_000_000, "btrfs", "/"),
            ],
        },
        mounts: vec![Subvolume {
            target: "/".to_owned(),
            subvolume: "@".to_owned(),
        }],
        data: vec![DataMount {
            target: "/mnt/data".to_owned(),
            uuid: "data-uuid".to_owned(),
            fstype: "btrfs".to_owned(),
            options: "defaults,nofail".to_owned(),
        }],
        ..Layout::default()
    }
}

#[test]
fn the_words_of_the_command() {
    let request = parse(&[
        "--disk",
        "/dev/sda",
        "--repo",
        "/r",
        "--data",
        "/mnt/data=/dev/sdb",
        "--without",
        "/mnt/x",
    ])
    .unwrap();
    assert_eq!(
        request.source,
        restore::Source::Repository {
            repository: "/r".to_owned(),
            state: "latest".to_owned()
        }
    );
    let copy = parse(&["--disk", "/dev/sda", "--copy", "/mnt/x"]).unwrap();
    assert_eq!(copy.source, restore::Source::Copy("/mnt/x".into()));
    assert!(parse(&["--disk", "/dev/sda", "--copy", "/x", "--state", "latest"]).is_err());
    assert!(parse(&["--disk", "/dev/sda", "--copy", "/x", "--repo", "/r"]).is_err());
    assert_eq!(request.data["/mnt/data"], "/dev/sdb");
    assert_eq!(request.without, ["/mnt/x"]);
    assert!(!request.yes);
    for wrong in [
        &["--repo", "/r"][..],
        &["--disk", "sda", "--repo", "/r"],
        &["--disk", "/dev/sda"],
        &["--disk", "/dev/sda", "--repo"],
        &["--disk", "/dev/sda", "--repo", "/r", "--data", "/mnt/data"],
    ] {
        assert!(parse(wrong).is_err(), "{wrong:?}");
    }
}

#[test]
fn the_table_keeps_the_partitions_and_gives_the_system_the_rest() {
    assert_eq!(node("/dev/sda", 2), "/dev/sda2");
    assert_eq!(node("/dev/nvme0n1", 2), "/dev/nvme0n1p2");
    let script = table(&record(), "/dev/sdx", 40 << 30, 512).unwrap();
    assert_eq!(
        script,
        format!(
            "label: gpt\n/dev/sdx1 : size=1048576, type={ESP}, uuid=PART-1\n/dev/sdx2 : type={LINUX}, uuid=PART-2\n"
        )
    );
    // Sectors of 4096 bytes: the same bytes.
    let large = table(&record(), "/dev/sdx", 40 << 30, 4096).unwrap();
    assert!(large.contains("size=131072,"), "{large}");
    // A partition behind the system: the system ends before it.
    let mut swap = record();
    swap.disk
        .partitions
        .push(partition(3, 11_050_624, 2_097_152, "swap", ""));
    let script = table(&swap, "/dev/sdx", 40 << 30, 512).unwrap();
    assert!(script.contains("/dev/sdx2 : size=80732160,"), "{script}");
    assert!(script.contains("/dev/sdx3 : size=2097152,"), "{script}");
}

#[test]
fn the_file_systems_get_their_old_uuids() {
    let made = |p: &Partition| restore::format(p, "/dev/x").unwrap().unwrap();
    let record = record();
    assert_eq!(
        made(&record.disk.partitions[0]),
        (
            "mkfs.vfat",
            vec!["-i".into(), "ABCD1234".into(), "/dev/x".into()]
        )
    );
    let (program, args) = made(&record.disk.partitions[1]);
    assert_eq!(program, "mkfs.btrfs");
    assert_eq!(args, ["-f", "-q", "-U", "fs-2", "/dev/x"]);
    assert!(
        restore::format(&partition(3, 0, 1, "", ""), "/dev/x")
            .unwrap()
            .is_none()
    );
    assert!(restore::format(&partition(3, 0, 1, "crypto_LUKS", ""), "/dev/x").is_err());
}

#[test]
fn fstab_gets_new_uuids_and_loses_what_stays_away() {
    let text = "# /etc/fstab\nUUID=a / btrfs subvol=@ 0 0\nUUID=b /mnt/data btrfs nofail 0 0\nUUID=c /mnt/x ext4 defaults 0 2\n";
    let renamed = BTreeMap::from([("/mnt/data".to_owned(), "new".to_owned())]);
    assert_eq!(
        fstab(text, &renamed, &["/mnt/x".to_owned()]),
        "# /etc/fstab\nUUID=a / btrfs subvol=@ 0 0\nUUID=new /mnt/data btrfs nofail 0 0\n# left out by axiom restore system: UUID=c /mnt/x ext4 defaults 0 2\n"
    );
}

#[test]
fn the_system_comes_first_and_aio_is_left_to_aio() {
    let listed = "20261201_020000-srv-system-disk\n20261226_020000-srv-db\n20261226_020000-srv-system-disk\n20261226_020000-srv-web\n20261226_021500-nextcloud-aio\n20261226_030000-other-web\n";
    assert_eq!(
        archives(listed, "latest").unwrap(),
        [
            "20261226_020000-srv-system-disk",
            "20261226_020000-srv-db",
            "20261226_020000-srv-web"
        ]
    );
    assert!(archives("20261226_020000-srv-web\n", "latest").is_err());
}

#[test]
fn archives_of_the_time_before_one_a_night_stay_restorable() {
    // V-461: a repository holds both forms for as long as the retention says.
    let listed = "\
20261201_020000-srv-system-disk
20261201_020000-srv-db
20261201_020000-srv-rest
20261201_021500-nextcloud-aio
20261202_020000-srv-system-disk
20261202_020000-srv-db
20261202_090000-srv-full
20261203_020000-srv-full
20261203_021500-nextcloud-aio
";
    assert_eq!(
        archives(listed, "2026-12-01").unwrap(),
        [
            "20261201_020000-srv-system-disk",
            "20261201_020000-srv-db",
            "20261201_020000-srv-rest"
        ]
    );
    // The day of the change: the newer one holds everything.
    assert_eq!(
        archives(listed, "2026-12-02").unwrap(),
        ["20261202_090000-srv-full"]
    );
    assert_eq!(
        archives(listed, "latest").unwrap(),
        ["20261203_020000-srv-full"]
    );
    // Old states are mounted and listed like before.
    assert_eq!(
        crate::restore::state_archives(listed, "2026-12-01")
            .unwrap()
            .len(),
        4
    );
    // A service of that name, saved with the system of the same run.
    let named = "20261201_020000-srv-system-disk\n20261201_020000-srv-full\n";
    assert_eq!(
        archives(named, "latest").unwrap()[0],
        "20261201_020000-srv-system-disk"
    );
}

#[test]
fn the_one_archive_brings_the_data_disks_after_the_system() {
    let mut record = record();
    record.targets = vec![
        "/opt/docker".to_owned(),
        "/mnt/data/photos".to_owned(),
        "/mnt/data/files".to_owned(),
    ];
    assert_eq!(restore::held_back(&record), ["mnt/data/*"]);
    assert_eq!(
        restore::brought_later(&record, &["/mnt/data/files".to_owned()]),
        ["mnt/data/photos"]
    );
}

#[test]
fn a_target_belongs_to_a_data_disk_unless_the_system_mounts_closer() {
    let record = record();
    let of = |path: &str| restore::data_mount_of(&record, path).map(|d| d.target.as_str());
    assert_eq!(of("/mnt/data/photos"), Some("/mnt/data"));
    assert_eq!(of("/opt/docker"), None);
    assert_eq!(of("/mnt/database"), None);
}

fn machine(bench: &Bench, root: &str) {
    for args in [
        "-J -o FSTYPE,UUID,FSROOT,SOURCE -M /",
        "-J -o FSTYPE,UUID,FSROOT,SOURCE -M /home",
    ] {
        bench.route(&format!("findmnt {args}"), root);
    }
}

#[test]
fn a_root_without_btrfs_is_not_recorded() {
    let bench = Bench::new();
    machine(
        &bench,
        r#"{"filesystems":[{"fstype":"ext4","uuid":"a","fsroot":"/","source":"/dev/sda2"}]}"#,
    );
    let found = layout::read(bench.runner.as_ref(), bench.paths.root(), &[]).unwrap();
    assert_eq!(found, None);
}

#[test]
fn the_record_describes_the_system_disk_and_the_other_disks() {
    let bench = Bench::new();
    machine(
        &bench,
        r#"{"filesystems":[{"fstype":"btrfs","uuid":"root","fsroot":"/@","source":"/dev/sda2[/@]"}]}"#,
    );
    bench.route(
        "lsblk -J -l -p -o NAME,TYPE,FSTYPE,UUID,LABEL,PKNAME,LOG-SEC",
        r#"{"blockdevices":[
          {"name":"/dev/sda","type":"disk","fstype":null,"uuid":null,"label":null,"pkname":null,"log-sec":512},
          {"name":"/dev/sda1","type":"part","fstype":"vfat","uuid":"ABCD-1234","label":null,"pkname":"/dev/sda","log-sec":512},
          {"name":"/dev/sda2","type":"part","fstype":"btrfs","uuid":"root","label":null,"pkname":"/dev/sda","log-sec":512},
          {"name":"/dev/sdb","type":"disk","fstype":"btrfs","uuid":"data","label":null,"pkname":null,"log-sec":512}]}"#,
    );
    bench.route(
        "sfdisk --json /dev/sda",
        r#"{"partitiontable":{"label":"gpt","partitions":[
          {"node":"/dev/sda1","start":2048,"size":1048576,"type":"E","uuid":"P1"},
          {"node":"/dev/sda2","start":1050624,"size":9000,"type":"L","uuid":"P2","name":"root"}]}}"#,
    );
    bench.route(
        "findmnt -J -l -o TARGET,FSTYPE,UUID,FSROOT,SOURCE",
        r#"{"filesystems":[
          {"target":"/","fstype":"btrfs","uuid":"root","fsroot":"/@","source":"/dev/sda2[/@]"},
          {"target":"/home","fstype":"btrfs","uuid":"root","fsroot":"/@home","source":"/dev/sda2[/@home]"},
          {"target":"/boot/efi","fstype":"vfat","uuid":"ABCD-1234","fsroot":"/","source":"/dev/sda1"}]}"#,
    );
    bench.route(
        "findmnt -J -l -o TARGET,FSTYPE,UUID,FSROOT",
        r#"{"filesystems":[
          {"target":"/","fstype":"btrfs","uuid":"root","fsroot":"/@"},
          {"target":"/home","fstype":"btrfs","uuid":"root","fsroot":"/@home"}]}"#,
    );
    bench.route("btrfs subvolume list -a /", "ID 256 gen 1 top level 5 path <FS_TREE>/@\nID 257 gen 1 top level 5 path <FS_TREE>/@home\nID 258 gen 1 top level 256 path @/var/lib/machines\nID 259 gen 1 top level 256 path @/var/lib/docker/btrfs/x\nID 260 gen 1 top level 256 path @/.axiom-snapshot/r1-0\n");
    bench.route("btrfs subvolume list -a /home", "ID 256 gen 1 top level 5 path <FS_TREE>/@\nID 257 gen 1 top level 5 path <FS_TREE>/@home\n");
    bench.route("df -B1 --output=used /", "Used\n123456\n");
    bench.route(
        "findmnt -J -l --fstab -o TARGET,SOURCE,FSTYPE,OPTIONS",
        r#"{"filesystems":[
          {"target":"/","source":"UUID=root","fstype":"btrfs","options":"subvol=@"},
          {"target":"/boot/efi","source":"UUID=ABCD-1234","fstype":"vfat","options":"umask=0077"},
          {"target":"/mnt/data","source":"UUID=data","fstype":"btrfs","options":"nofail"},
          {"target":"/mnt/gone","source":"UUID=gone","fstype":"ext4","options":"nofail"},
          {"target":"none","source":"/swapfile","fstype":"swap","options":"sw"}]}"#,
    );
    bench.write(
        "proc/swaps",
        "Filename Type Size Used Priority\n/swapfile file 1020 0 -2\n/dev/sda3 partition 9 0 -3\n",
    );
    bench.write("var/log/apt/history.log", "x");
    let targets = vec!["/opt/docker".to_owned()];
    let found = layout::read(bench.runner.as_ref(), bench.paths.root(), &targets)
        .unwrap()
        .unwrap();
    assert_eq!(found.disk.partitions.len(), 2);
    assert_eq!(found.disk.partitions[0].mount, "/boot/efi");
    assert_eq!(found.disk.partitions[1].mount, "/");
    assert_eq!(found.disk.partitions[1].fs_uuid, "root");
    let subvolumes: Vec<_> = found.mounts.iter().map(|m| m.subvolume.as_str()).collect();
    assert_eq!(subvolumes, ["@", "@home"]);
    assert_eq!(found.nested, ["/var/lib/machines"]);
    let data: Vec<_> = found
        .data
        .iter()
        .map(|d| (d.target.as_str(), d.uuid.as_str()))
        .collect();
    assert_eq!(data, [("/mnt/data", "data"), ("/mnt/gone", "gone")]);
    assert_eq!(found.swapfiles[0].bytes, 1024 * 1024);
    assert_eq!(found.used, 123_456);
    assert_eq!(found.log_dirs[0].path, "var/log/apt");
    let text = serde_json::to_string(&found).unwrap();
    assert_eq!(Layout::parse(&text).unwrap(), found);
}

#[test]
fn a_copy_is_complete_only_with_its_list() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join(copy::FOLDER);
    for name in ["20261201_020000", "20261202_020000", "20261203_020000"] {
        std::fs::create_dir_all(folder.join(name)).unwrap();
    }
    assert!(restore::copy_set(dir.path()).is_err());
    let list = r#"[{"name":"root","at":"/"}]"#;
    for name in ["20261201_020000", "20261202_020000"] {
        std::fs::write(folder.join(name).join("manifest.json"), list).unwrap();
    }
    let newest = folder.join("20261202_020000");
    assert_eq!(restore::copy_set(dir.path()).unwrap(), newest);
    assert_eq!(restore::copy_set(&folder).unwrap(), newest);
    assert_eq!(copy::Part::read(&newest).unwrap()[0].at, "/");
}

#[test]
fn a_file_of_a_copy_is_read_from_the_part_of_its_subvolume() {
    let dir = tempfile::tempdir().unwrap();
    let write = |list: &str| std::fs::write(dir.path().join("manifest.json"), list).unwrap();
    write(r#"[{"name":"root","at":"/"}]"#);
    assert_eq!(
        restore::in_copy(dir.path(), layout::FILE).unwrap(),
        dir.path().join("root").join(layout::FILE)
    );
    write(
        r#"[{"name":"root","at":"/"},{"name":"s1","at":"/var"},{"name":"s2","at":"/var/lib/axiom"}]"#,
    );
    assert_eq!(
        restore::in_copy(dir.path(), layout::FILE).unwrap(),
        dir.path().join("s2/system-layout.json")
    );
}

#[test]
fn without_btrfs_below_the_system_no_copy_is_made() {
    let bench = Bench::new();
    machine(
        &bench,
        r#"{"filesystems":[{"fstype":"ext4","uuid":"a","fsroot":"/","source":"/dev/sda2"}]}"#,
    );
    let facts = crate::record::Facts::none();
    let env = crate::job::Env {
        paths: &bench.paths,
        runner: bench.runner.as_ref(),
        logger: &bench.logger,
        notify: &bench.notify,
        history: None,
        facts: &facts,
        now: 0,
        zone: jiff::tz::TimeZone::UTC,
        nightly_run_id: None,
        aio: false,
    };
    copy::run(&env, None);
    assert!(!bench.paths.root().join(copy::SOURCE).exists());
}

#[test]
fn the_program_lies_beside_the_backup() {
    // V-429
    let b = Bench::new();
    let dir = b.paths.root().join("backup");
    std::fs::create_dir_all(&dir).unwrap();
    let facts = crate::record::Facts::from_env(&b.paths);
    let env = crate::job::Env {
        paths: &b.paths,
        runner: &b.runner,
        logger: &b.logger,
        notify: &b.notify,
        history: None,
        facts: &facts,
        now: 0,
        zone: jiff::tz::TimeZone::UTC,
        nightly_run_id: None,
        aio: false,
    };
    crate::systemdisk::copy::keep_binary(&env, &dir);
    assert!(!dir.join("axiom-binary").exists(), "nothing installed");
    for version in ["one", "two"] {
        b.write("usr/local/bin/axiom", version);
        crate::systemdisk::copy::keep_binary(&env, &dir);
        assert_eq!(
            std::fs::read_to_string(dir.join("axiom-binary")).unwrap(),
            version
        );
    }
}
