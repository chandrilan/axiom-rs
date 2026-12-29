//! Tests of the system snapshots: `btrfs` and `cp` are stood in for on real
//! folders, where the top of the file system would be mounted.

use super::*;
use crate::exec::{Output, Runner};
use crate::lock::Locks;
use crate::record::Facts;
use crate::testing::Bench;
use jiff::tz::TimeZone;
use std::sync::Mutex;

/// 2026-12-10 03:00:00 UTC.
const NOW: i64 = 1_796_871_600;

struct Fake {
    top: PathBuf,
    /// Paths of the subvolumes below the top, as `btrfs subvolume list` names
    /// them.
    nested: Vec<&'static str>,
    fstab: &'static str,
    docker_runs: bool,
    calls: Mutex<Vec<String>>,
}

impl Fake {
    fn new(bench: &Bench) -> Self {
        let top = bench.paths.run_dir().join("top");
        fs::create_dir_all(top.join("@")).unwrap();
        Self {
            top,
            nested: Vec::new(),
            fstab: "defaults,subvol=@\n",
            docker_runs: false,
            calls: Mutex::new(Vec::new()),
        }
    }

    fn write(&self, path: &str, text: &str) {
        let full = self.top.join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.top.join(path)).unwrap_or_default()
    }
}

fn copy(from: &Path, to: &Path) {
    if from.is_dir() {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap().flatten() {
            copy(&entry.path(), &to.join(entry.file_name()));
        }
    } else {
        fs::copy(from, to).unwrap();
    }
}

impl Runner for Fake {
    fn run(&self, command: &Command) -> Result<Output> {
        let line = command.display();
        self.calls.lock().unwrap().push(line.clone());
        let args: Vec<&str> = command.args.iter().map(String::as_str).collect();
        let text = match (command.program.as_str(), args.as_slice()) {
            ("btrfs", ["subvolume", "snapshot", rest @ ..]) => {
                let [from, to] = rest[rest.len() - 2..] else {
                    unreachable!()
                };
                copy(Path::new(from), Path::new(to));
                String::new()
            }
            ("btrfs", ["subvolume", "delete", path]) => {
                fs::remove_dir_all(path).unwrap();
                String::new()
            }
            ("btrfs", ["property", "get", .., path, "ro"]) => {
                format!("ro={}\n", path.ends_with("machines"))
            }
            ("btrfs", ["subvolume", "list", _]) => {
                let mut table = String::new();
                for path in &self.nested {
                    let _ = writeln!(table, "ID 300 gen 9 top level 256 path {path}");
                }
                table
            }
            ("cp", [.., from, to]) => {
                copy(Path::new(from), Path::new(to));
                String::new()
            }
            ("findmnt", ["-n", "--fstab", ..]) => self.fstab.to_owned(),
            ("systemctl", ["is-active", ..]) => {
                return Ok(Output::exited(i32::from(!self.docker_runs) * 3, "", ""));
            }
            ("mountpoint", _) => return Ok(Output::exited(32, "", "")),
            _ => String::new(),
        };
        Ok(Output::exited(0, &text, ""))
    }
}

fn root() -> Root {
    Root {
        uuid: "sys-uuid".to_owned(),
        device: "/dev/sda2".to_owned(),
        home: false,
    }
}

fn with<T>(
    bench: &Bench,
    fake: &Fake,
    now: i64,
    job: impl FnOnce(&Env<'_>, &MaintenanceLock) -> T,
) -> T {
    let facts = Facts::none();
    let env = Env {
        paths: &bench.paths,
        runner: fake,
        logger: &bench.logger,
        notify: &bench.notify,
        history: Some(&bench.history),
        facts: &facts,
        now,
        zone: TimeZone::UTC,
        nightly_run_id: None,
        aio: false,
    };
    let locks = Locks::open(bench.paths.lock_dir()).unwrap();
    job(&env, &locks.maintenance().unwrap().unwrap())
}

fn go(bench: &Bench, fake: &Fake, now: i64, name: &str, answer: &str) -> (Result<()>, String) {
    let mut out = Vec::new();
    let mut input = answer.as_bytes();
    let result = with(bench, fake, now, |env, lock| {
        rollback(env, &root(), name, false, &mut input, &mut out, lock)
    });
    (result, String::from_utf8(out).unwrap())
}

#[test]
fn three_snapshots_are_kept_and_the_last_one_is_recorded() {
    let bench = Bench::new();
    let fake = Fake::new(&bench);
    fake.write("@/etc/marker", "one");
    for day in 0..5 {
        with(&bench, &fake, NOW + day * 86_400, |env, lock| {
            snapshot(env, &root(), lock, 3).unwrap()
        });
    }
    let (snapshots, _) = names(&fake.top.join(FOLDER));
    assert_eq!(
        snapshots,
        [
            "2026-12-12_03-00-00",
            "2026-12-13_03-00-00",
            "2026-12-14_03-00-00"
        ]
    );
    assert!(
        bench
            .read("var/lib/axiom/last-successful-snapshot")
            .contains("name=2026-12-14_03-00-00")
    );
}

#[test]
fn going_back_turns_the_system_back_and_keeps_the_data() {
    let bench = Bench::new();
    bench.write(
        "etc/axiom/config.toml",
        "[backup]\ntargets = [\"/srv/data\", \"/etc\"]\n",
    );
    let mut fake = Fake::new(&bench);
    fake.write("@/etc/marker", "old");
    fake.write("@/opt/docker/web/db", "old");
    fake.write("@/srv/data/photo", "old");
    let name = with(&bench, &fake, NOW, |env, lock| {
        snapshot(env, &root(), lock, 3).unwrap()
    });
    fake.write("@/etc/marker", "new");
    fake.write("@/opt/docker/web/db", "new");
    fake.write("@/srv/data/photo", "new");
    fake.write("@/var/lib/machines/c", "nested");
    fake.nested = vec!["@/var/lib/machines"];

    let (result, _) = go(&bench, &fake, NOW + 100, &name, "no\n");
    assert!(result.is_err());
    assert_eq!(fake.read("@/etc/marker"), "new");

    let (result, out) = go(&bench, &fake, NOW + 100, &name, &format!("{name}\n"));
    result.unwrap();
    assert!(
        out.contains("/srv/data") && !out.contains("  /etc"),
        "{out}"
    );
    assert_eq!(fake.read("@/etc/marker"), "old");
    assert_eq!(fake.read("@/opt/docker/web/db"), "new");
    assert_eq!(fake.read("@/srv/data/photo"), "new");
    assert_eq!(fake.read("@/var/lib/machines/c"), "nested");
    // Read-only, so writable for the moment of the move.
    let set: Vec<String> = fake
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|c| c.contains("property set"))
        .cloned()
        .collect();
    assert!(set[0].ends_with("@/var/lib/machines ro false"), "{set:?}");
    assert!(
        set[1].ends_with("@axiom-new/var/lib/machines ro true"),
        "{set:?}"
    );
    let replaced = format!("{FOLDER}/replaced-2026-12-10_03-01-40");
    assert_eq!(fake.read(&format!("{replaced}/etc/marker")), "new");
}

#[test]
fn nothing_is_changed_while_it_cannot_be_done_completely() {
    let bench = Bench::new();
    bench.write("etc/axiom/config.toml", "[backup]\ntargets = [\"/srv\"]\n");
    let mut fake = Fake::new(&bench);
    fake.write("@/etc/marker", "now");
    let name = with(&bench, &fake, NOW, |env, lock| {
        snapshot(env, &root(), lock, 3).unwrap()
    });
    let (result, _) = go(&bench, &fake, NOW, "2026-01-01_00-00-00", "");
    assert!(result.unwrap_err().message().contains("no snapshot"));
    fake.docker_runs = true;
    let (result, _) = go(&bench, &fake, NOW, &name, &format!("{name}\n"));
    assert!(result.unwrap_err().message().contains("Docker"));
    // What was stopped is started again.
    assert!(
        fake.calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c == "systemctl start docker.service")
    );
    fake.fstab = "defaults,subvolid=256\n";
    let (result, _) = go(&bench, &fake, NOW, &name, &format!("{name}\n"));
    assert!(result.unwrap_err().message().contains("subvolid"));
    assert_eq!(fake.read("@/etc/marker"), "now");
}

#[test]
fn what_is_kept_does_not_reach_into_the_system() {
    let extra: Vec<String> = [
        "/opt/docker/web",
        "/srv/data/**",
        "/etc",
        "/var/lib",
        "/var/lib/mysql/",
        "/var/log/*.gz",
        "relative/path",
        "/srv/../etc",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    let found = kept(&extra);
    assert!(found.contains(&"srv/data".to_owned()));
    assert!(found.contains(&"var/lib/mysql".to_owned()));
    assert!(found.contains(&"opt/docker".to_owned()));
    assert!(
        !found
            .iter()
            .any(|p| p.starts_with("etc") || p == "var/lib" || p.contains(".."))
    );
    assert!(!found.contains(&"opt/docker/web".to_owned()));
}

#[test]
fn the_backup_keeps_its_snapshot_once_a_day() {
    let bench = Bench::new();
    let fake = Fake::new(&bench);
    fake.write("@/etc/marker", "one");
    let of = fake.top.join("@");
    let keep_at = |at: i64| {
        with(&bench, &fake, at, |env, lock| {
            keep(env, &root(), &of, lock, 3).unwrap()
        })
    };
    assert!(keep_at(NOW).is_some());
    assert!(kept_by_backup(&bench.paths, NOW - 60));
    assert!(!kept_by_backup(&bench.paths, NOW + 60));
    assert!(keep_at(NOW + 3600).is_none());
    with(&bench, &fake, NOW + 86_400, |env, lock| {
        snapshot(env, &root(), lock, 3).unwrap()
    });
    assert!(!kept_by_backup(&bench.paths, NOW));
}
