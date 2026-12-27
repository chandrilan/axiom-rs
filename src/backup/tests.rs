mod aio;

use super::*;
use crate::exec::{RoutedRunner, Runner};
use crate::notify::RecordingNotify;
use crate::record::Facts;
use crate::snapshot;
use crate::testing::Bench;
use jiff::tz::TimeZone;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Mutex;

const NOW: i64 = 1_796_868_241;
const COMPOSE_A: &str = "/opt/docker/mariadb/compose.yml";
const COMPOSE_B: &str = "/opt/docker/matrix/compose.yml";
const STATS: &str = r#"{"archive":{"name":"srv-2026-12-10_03-10","stats":{"original_size":24310000000,"compressed_size":11200000000,"deduplicated_size":512000000,"nfiles":9}}}"#;

/// Plays Compose, Borg, `df` and `sync` with memory.
struct Fake {
    inner: std::sync::Arc<RoutedRunner>,
    /// Running services per Compose file.
    running: Mutex<BTreeMap<String, Vec<String>>>,
    /// Services that never come up.
    stuck: Mutex<HashSet<String>>,
    /// Files whose `down` fails.
    down_fails: Mutex<HashSet<String>>,
    /// Borg exit status per subcommand (default 0).
    borg: Mutex<HashMap<String, i32>>,
    /// What `borg list --short` prints.
    listing: Mutex<String>,
    /// Outputs of `df -P` for the use of the backup disk, one per call.
    use_of_disk: Mutex<VecDeque<String>>,
    /// Image ids by image name; `pull` replaces the id with the one in `pulls`.
    images: Mutex<HashMap<String, String>>,
    pulls: Mutex<HashMap<String, String>>,
    pull_fails: Mutex<HashSet<String>>,
    /// `borg create` fails critically when a word of its line contains one of these.
    create_fails: Mutex<Vec<String>>,
    /// After a failed create the repository no longer answers `borg info`.
    dies_with_create: Mutex<bool>,
    repository_dead: Mutex<bool>,
    calls: Mutex<Vec<String>>,
}

impl Fake {
    fn new(bench: &Bench) -> Self {
        let fake = Self {
            inner: bench.runner.clone(),
            running: Mutex::new(BTreeMap::from([
                (COMPOSE_A.to_owned(), vec!["db".to_owned()]),
                (
                    COMPOSE_B.to_owned(),
                    vec!["synapse".to_owned(), "nginx".to_owned()],
                ),
            ])),
            stuck: Mutex::default(),
            down_fails: Mutex::default(),
            borg: Mutex::default(),
            use_of_disk: Mutex::default(),
            listing: Mutex::default(),
            images: Mutex::default(),
            pulls: Mutex::default(),
            pull_fails: Mutex::default(),
            create_fails: Mutex::default(),
            dies_with_create: Mutex::default(),
            repository_dead: Mutex::default(),
            calls: Mutex::default(),
        };
        fake.set_use(&["60%"]);
        fake
    }

    fn set_use(&self, percents: &[&str]) {
        *self.use_of_disk.lock().unwrap() = percents
            .iter()
            .map(|p| {
                format!("Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sdc1 100 50 50 {p} /mnt/data-backup\n")
            })
            .collect();
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn borg_status(&self, sub: &str, code: i32) {
        self.borg.lock().unwrap().insert(sub.to_owned(), code);
    }

    fn running_of(&self, file: &str) -> Vec<String> {
        self.running
            .lock()
            .unwrap()
            .get(file)
            .cloned()
            .unwrap_or_default()
    }
}

impl Runner for Fake {
    #[allow(clippy::too_many_lines)]
    fn run(&self, command: &Command) -> Result<Output> {
        let line = command.display();
        self.calls.lock().unwrap().push(line.clone());
        let args = &command.args;
        match command.program.as_str() {
            "docker" if args.first().map(String::as_str) == Some("compose") => {
                let file = args[2].clone();
                let rest: Vec<&str> = args[3..].iter().map(String::as_str).collect();
                let mut running = self.running.lock().unwrap();
                match rest.as_slice() {
                    ["ps", ..] => {
                        let list = running.get(&file).cloned().unwrap_or_default();
                        return Ok(Output::exited(0, &list.join("\n"), "warning: stderr\n"));
                    }
                    ["down", "--timeout", "300"] => {
                        if self.down_fails.lock().unwrap().contains(&file) {
                            return Ok(Output::exited(1, "", "cannot stop"));
                        }
                        running.insert(file, Vec::new());
                        return Ok(Output::exited(0, "", ""));
                    }
                    ["up", "-d", names @ ..] => {
                        let stuck = self.stuck.lock().unwrap();
                        let entry = running.entry(file).or_default();
                        for name in names {
                            if !stuck.contains(*name) && !entry.iter().any(|n| n == name) {
                                entry.push((*name).to_owned());
                            }
                        }
                        let code = i32::from(names.iter().any(|n| stuck.contains(*n)));
                        return Ok(Output::exited(code, "", ""));
                    }
                    ["config", "--images"] => {
                        let out = if file.contains("mariadb") {
                            "mariadb:12.3\n"
                        } else {
                            ""
                        };
                        return Ok(Output::exited(0, out, ""));
                    }
                    _ => {}
                }
            }
            "docker" if args.first().map(String::as_str) == Some("image") => {
                let image = args.last().unwrap();
                return Ok(match self.images.lock().unwrap().get(image) {
                    Some(id) => Output::exited(0, &format!("{id}\n"), ""),
                    None => Output::exited(1, "", "No such image"),
                });
            }
            "docker" if args.first().map(String::as_str) == Some("pull") => {
                let image = args.last().unwrap().clone();
                if self.pull_fails.lock().unwrap().contains(&image) {
                    return Ok(Output::exited(1, "", "pull failed"));
                }
                if let Some(id) = self.pulls.lock().unwrap().get(&image) {
                    self.images.lock().unwrap().insert(image, id.clone());
                }
                return Ok(Output::exited(0, "id\n", ""));
            }
            "docker" if args.first().map(String::as_str) == Some("tag") => {
                return Ok(Output::exited(0, "", ""));
            }
            // V-096: the program behind the binds, as if it were called plainly.
            "unshare" => {
                let at = args.iter().position(|a| a == "borg").unwrap();
                let rest: Vec<&str> = args[at + 1..].iter().map(String::as_str).collect();
                return self.run(&Command::new("borg", &rest, command.timeout));
            }
            "borg" => {
                let sub = args[0].clone();
                let mut code = self.borg.lock().unwrap().get(&sub).copied().unwrap_or(0);
                if sub == "create"
                    && self
                        .create_fails
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|f| args.iter().any(|a| a.contains(f.as_str())))
                {
                    code = 2;
                    if *self.dies_with_create.lock().unwrap() {
                        *self.repository_dead.lock().unwrap() = true;
                    }
                }
                if sub == "info" && *self.repository_dead.lock().unwrap() {
                    code = 2;
                }
                if sub == "list" {
                    // Like Borg: checkpoint archives are listed only on request.
                    let all = args.iter().any(|a| a == "--consider-checkpoints");
                    let mut listing = self.listing.lock().unwrap().clone();
                    if !all {
                        let kept: Vec<&str> = listing
                            .lines()
                            .filter(|l| !l.contains(".checkpoint"))
                            .collect();
                        listing = kept.join("\n");
                    }
                    return Ok(Output::exited(code, &listing, ""));
                }
                let out = if sub == "create" && code < 2 {
                    STATS
                } else {
                    ""
                };
                return Ok(Output::exited(code, out, ""));
            }
            "df" if args.first().map(String::as_str) == Some("-P") => {
                let mut queue = self.use_of_disk.lock().unwrap();
                let out = if queue.len() > 1 {
                    queue.pop_front()
                } else {
                    queue.front().cloned()
                };
                return Ok(match out {
                    Some(text) if text.is_empty() => Output::exited(1, "", ""),
                    Some(text) => Output::exited(0, &text, ""),
                    None => Output::exited(1, "", ""),
                });
            }
            "hostname" => return Ok(Output::exited(0, "srv\n", "")),
            "sync" => return Ok(Output::exited(0, "", "")),
            _ => {}
        }
        self.inner.run(command)
    }
}

struct World {
    bench: Bench,
    fake: Fake,
    notify: RecordingNotify,
    facts: Facts,
    state: RunState,
    settings: Settings,
    lists: Lists,
    clock: Mutex<i64>,
    sleeps: Mutex<Vec<Duration>>,
}

impl World {
    fn new() -> Self {
        let bench = Bench::new();
        let mount = bench.paths.backup_mount();
        let raid = bench.paths.data_mount().unwrap();
        for dir in [&mount, &raid] {
            bench.route(&format!("mountpoint -q -- {}", dir.display()), "");
        }
        bench.route(
            &format!("df -Pk -- {}", mount.display()),
            "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sdc1 100 1 99 1% /m\n",
        );
        bench.route(
            &format!("df -Pi -- {}", mount.display()),
            "Filesystem Inodes IUsed IFree IUse% Mounted on\n/dev/sdc1 100 1 99 1% /m\n",
        );
        std::fs::create_dir_all(mount.join("nextcloud-aio/borg")).unwrap();
        let repository = mount.join("nextcloud-aio/borg").canonicalize().unwrap();
        // the paths of the bench must be the canonical ones
        let fake = Fake::new(&bench);
        let state = RunState::new(bench.paths.run_marker());
        let notify = RecordingNotify::new(crate::notify::Channel::Matrix);
        Self {
            bench,
            fake,
            notify,
            facts: Facts::none(),
            state,
            settings: Settings {
                aio_own: false,
                way_back: true,
                hostname: "srv".to_owned(),
                repository: repository.display().to_string(),
                passphrase: "secret-pass".to_owned(),
                keep_daily: 30,
                keep_monthly: 6,
                create_limit: Duration::from_hours(6),
                prune_limit: Duration::from_hours(2),
                compact_limit: Duration::from_hours(6),
                snapshot: true,
            },
            lists: Lists {
                targets: vec!["/etc".to_owned(), "/home".to_owned()],
                compose: vec![COMPOSE_A.to_owned(), COMPOSE_B.to_owned()],
                services: Vec::new(),
            },
            clock: Mutex::new(NOW),
            sleeps: Mutex::default(),
        }
    }

    fn execute(&self) -> std::result::Result<(), RunFailure> {
        self.execute_with(&self.fake, |backup, proof, locks| {
            #[allow(clippy::redundant_closure_for_method_calls)]
            backup.run(proof, locks)
        })
    }

    fn execute_with<R>(
        &self,
        runner: &dyn Runner,
        job: impl FnOnce(&mut Backup<'_>, &MaintenanceLock, &Locks) -> R,
    ) -> R {
        let env = Env {
            paths: &self.bench.paths,
            runner,
            logger: &self.bench.logger,
            notify: &self.notify,
            history: Some(&self.bench.history),
            facts: &self.facts,
            now: NOW,
            zone: TimeZone::get("Europe/Berlin").unwrap(),
            nightly_run_id: None,
            aio: self.bench.aio(),
        };
        let clock = || {
            let mut now = self.clock.lock().unwrap();
            *now += 30;
            *now
        };
        let sleep = |d: Duration| self.sleeps.lock().unwrap().push(d);
        let locks = Locks::open(self.bench.paths.lock_dir()).unwrap();
        let proof = locks.maintenance().unwrap().unwrap();
        let mut backup = Backup::new(
            &env,
            &self.settings,
            &self.lists,
            &self.state,
            &clock,
            &sleep,
        );
        job(&mut backup, &proof, &locks)
    }

    fn marker(&self) -> Option<crate::state::Marker> {
        self.state.read().unwrap()
    }

    fn plan_file(&self) -> std::path::PathBuf {
        self.bench.paths.backup_services_file()
    }

    fn subjects(&self) -> Vec<String> {
        self.notify.sent().into_iter().map(|(_, s, _)| s).collect()
    }
}

fn raw_borg_calls(world: &World) -> Vec<String> {
    world
        .fake
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("borg "))
        .collect()
}

/// The Borg calls without the lock wait every call carries (the repository
/// is shared with AIO).
fn borg_calls(world: &World) -> Vec<String> {
    raw_borg_calls(world)
        .into_iter()
        .map(|c| c.replacen(" --lock-wait 3600", "", 1))
        .collect()
}

#[test]
fn a_backup_stops_the_services_runs_borg_and_puts_everything_back() {
    let w = World::new();
    w.execute().unwrap();
    let calls = w.fake.calls();
    let position = |needle: &str| {
        calls
            .iter()
            .position(|c| c.contains(needle))
            .unwrap_or_else(|| panic!("{needle}: {calls:#?}"))
    };
    // stop in reverse order (with the long stop timeout of V-191, so a
    // database is not killed after 10 s), then Borg, then restore in list order
    assert!(
        position(&format!("-f {COMPOSE_B} down --timeout 300"))
            < position(&format!("-f {COMPOSE_A} down --timeout 300"))
    );
    assert!(position(&format!("-f {COMPOSE_A} down --timeout 300")) < position("borg create"));
    assert!(position("borg create") < position(&format!("-f {COMPOSE_A} up -d db")));
    assert!(
        position(&format!("-f {COMPOSE_A} up -d db"))
            < position(&format!("-f {COMPOSE_B} up -d synapse nginx"))
    );
    assert!(position(&format!("-f {COMPOSE_B} up -d synapse nginx")) < position("borg list"));
    let borg = borg_calls(&w);
    assert_eq!(borg[0], "borg info");
    assert_eq!(
        borg[1],
        "borg create --json --compression zstd,3 --exclude */.cache/tealdeer --exclude */.local/share/tldr --exclude /home/backup-puller/backup --exclude sh:/opt/docker/*/log --exclude /opt/docker/caddy/not-cs-log --exclude */.axiom-system --exclude */.axiom-kept ::20261210_020431-srv /etc /home"
    );
    // the backup states are pruned as units (V-141), then compacted
    assert_eq!(borg[2], "borg list --short");
    assert_eq!(borg[3], "borg list --short --consider-checkpoints");
    assert_eq!(borg[4], "borg compact");
    assert_eq!(w.fake.running_of(COMPOSE_A), ["db"]);
    assert_eq!(w.fake.running_of(COMPOSE_B), ["synapse", "nginx"]);
    assert!(
        !w.plan_file().exists(),
        "the plan is gone after a verified restoration"
    );
    assert!(w.marker().is_none(), "the run marker is removed");
    let marker = w.bench.read("var/lib/axiom/last-successful-backup");
    assert!(marker.starts_with("format=1\ntimestamp="), "{marker}");
    assert!(marker.contains("hostname=srv\n"));
    let sent = w.notify.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (sent[0].0, sent[0].1.as_str()),
        (Level::Info, "AXIOM backup completed")
    );
    assert!(sent[0].2.starts_with("create=0, prune=0, compact=0, sync=0, final-sync=0, services=restored, freshness-marker=1; duration="), "{}", sent[0].2);
}

#[test]
fn the_passphrase_only_reaches_borg_and_never_a_log_or_an_argument() {
    let w = World::new();
    w.execute().unwrap();
    for call in w.fake.calls() {
        assert!(!call.contains("secret-pass"), "{call}");
    }
    assert!(!w.bench.log.text().contains("secret-pass"));
}

#[test]
fn the_plan_file_lists_every_file_with_its_services_while_they_are_down() {
    let w = World::new();
    w.fake.borg_status("create", 2);
    let _ = w.execute();
    // after the failure everything is restored and the plan is gone; the
    // content is checked through a failed restoration below
    assert!(!w.plan_file().exists());
    let w = World::new();
    w.fake.stuck.lock().unwrap().insert("nginx".to_owned());
    let _ = w.execute();
    assert_eq!(
        std::fs::read_to_string(w.plan_file()).unwrap(),
        format!("{COMPOSE_A}\tdb\tstarted\n{COMPOSE_B}\tsynapse nginx\tstarting\n")
    );
}

#[test]
fn archive_name_and_sizes_become_nightly_facts() {
    let mut w = World::new();
    let file = w.bench.paths.run_dir().join(".axiom.AbC123xy");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "").unwrap();
    w.facts = Facts::at(file.clone());
    w.execute().unwrap();
    let facts = std::fs::read_to_string(file).unwrap();
    assert!(
        facts.contains("backup_archive\tsrv-2026-12-10_03-10\n"),
        "{facts}"
    );
    assert!(
        facts.contains("backup_size\t24.31 GB|512.00 MB\n"),
        "{facts}"
    );
    assert!(facts.contains("backup_duration\t"), "{facts}");
}

#[test]
fn the_real_borg_create_json_gives_name_and_sizes() {
    let real = crate::testing::json_fixture("srv", "borg-create-json.txt");
    assert_eq!(
        parse_create(&real),
        Ok(Created {
            name: "t1".to_owned(),
            sizes: "508 B|482 B".to_owned(),
            bytes: "508|482".to_owned(),
            original: 508,
            packed: Some(482),
            new: 482,
            files: Some(1),
        })
    );
    assert_eq!(borg_size(24_310_000_000), "24.31 GB");
    assert_eq!(borg_size(999_999), "1000.00 kB");
    assert!(
        parse_create("Archive name: x")
            .unwrap_err()
            .starts_with("not JSON")
    );
    assert_eq!(parse_create("{}"), Err("no archive object".to_owned()));
    assert_eq!(
        parse_create(r#"{"archive":{"name":"a","stats":{}}}"#),
        Err("no original_size".to_owned())
    );
}

#[test]
fn history_gets_one_bkp_event_with_status_and_duration() {
    let w = World::new();
    w.execute().unwrap();
    let events = w
        .bench
        .history
        .events(&crate::history::Query::default())
        .unwrap();
    let bkp: Vec<_> = events.iter().filter(|e| e.kind == "bkp").collect();
    assert_eq!(bkp.len(), 1);
    // One archive, and both projects gone and back (V-345).
    let said = |kind: &str, keys: [&str; 2]| -> Vec<String> {
        events
            .iter()
            .filter(|e| e.kind == kind)
            .map(|e| {
                keys.map(|k| e.data[k].to_string().replace('"', ""))
                    .join(" ")
            })
            .collect()
    };
    assert_eq!(said("arc", ["o", "c"]), ["24310000000 11200000000"]);
    assert_eq!(
        said("svc", ["n", "st"]),
        [
            "matrix stop",
            "mariadb stop",
            "mariadb start",
            "matrix start"
        ]
    );
}

#[test]
fn a_service_that_cannot_be_stopped_aborts_after_restoring_everything() {
    let w = World::new();
    w.fake
        .down_fails
        .lock()
        .unwrap()
        .insert(COMPOSE_A.to_owned());
    let failure = w.execute().unwrap_err();
    assert_eq!(
        failure.error.message(),
        "Backup aborted because a managed service could not be stopped."
    );
    assert!(failure.safe);
    assert!(borg_calls(&w).iter().all(|c| !c.starts_with("borg create")));
    assert_eq!(
        w.fake.running_of(COMPOSE_B),
        ["synapse", "nginx"],
        "matrix went down first and is back"
    );
    assert_eq!(w.subjects(), ["AXIOM backup aborted"]);
    assert!(!w.plan_file().exists());
}

#[test]
fn an_unrestored_plan_of_an_earlier_run_blocks_everything() {
    let w = World::new();
    w.bench.write("var/lib/axiom/backup-services", "x\ty\n");
    let failure = w.execute().unwrap_err();
    assert!(failure.safe);
    assert!(
        failure
            .error
            .message()
            .starts_with("Managed services have an unrestored service plan ("),
        "{}",
        failure.error.message()
    );
    assert!(failure.error.message().ends_with("nothing was stopped. As root, run 'axiom boot recover': it starts what that run left stopped."));
    assert!(w.fake.calls().iter().all(|c| !c.contains(" down")));
    assert_eq!(w.fake.running_of(COMPOSE_A), ["db"]);
}

#[test]
fn compose_answers_are_checked_before_anything_is_stopped() {
    let w = World::new();
    w.fake
        .running
        .lock()
        .unwrap()
        .insert(COMPOSE_B.to_owned(), vec!["bad name!".to_owned()]);
    let failure = w.execute().unwrap_err();
    assert_eq!(
        failure.error.message(),
        format!("Compose returned an invalid service name for {COMPOSE_B}.")
    );
    assert!(failure.safe);
    assert!(w.fake.calls().iter().all(|c| !c.contains(" down")));
}

#[test]
fn a_critical_borg_create_restores_the_services_and_skips_prune_and_compact() {
    let w = World::new();
    w.fake.borg_status("create", 2);
    let failure = w.execute().unwrap_err();
    assert_eq!(
        failure.error.message(),
        "Borg create failed with critical exit status 2."
    );
    assert!(failure.safe);
    let borg = borg_calls(&w);
    assert!(
        borg.iter()
            .all(|c| !c.starts_with("borg prune") && !c.starts_with("borg compact"))
    );
    assert_eq!(w.fake.running_of(COMPOSE_A), ["db"]);
    let sent = w.notify.sent();
    assert_eq!(sent[0].1, "AXIOM Borg backup failed");
    assert_eq!(
        sent[0].2,
        "borg create exited with status 2. Prune and compact were not run; updates are not part of this package."
    );
    assert!(w.bench.paths.state_dir().join("evidence").is_dir());
}

#[test]
fn borg_warnings_finish_the_run_with_a_report_and_an_alert_only_when_they_repeat() {
    let w = World::new();
    w.fake.borg_status("create", 1);
    w.execute().unwrap();
    let sent = w.notify.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (sent[0].0, sent[0].1.as_str()),
        (Level::Info, "AXIOM backup completed with warnings")
    );
    assert!(sent[0].2.starts_with("create=1, prune=0,"));
    assert!(
        sent[0]
            .2
            .ends_with("The backup archive was created, but review the Borg output.")
    );
    assert!(
        w.bench
            .read("var/lib/axiom/last-successful-backup")
            .contains("timestamp="),
        "the archive exists, the marker too"
    );
    assert!(w.marker().is_none());
}

#[test]
fn a_failed_prune_or_compact_is_a_warning_not_a_failure() {
    let w = World::new();
    w.fake.borg_status("list", 2);
    w.execute().unwrap();
    assert_eq!(w.subjects(), ["AXIOM backup completed with warnings"]);
    assert!(
        w.notify.sent()[0]
            .2
            .starts_with("create=0, prune=2, compact=0,")
    );
}

#[test]
fn services_that_do_not_come_back_fail_the_run_and_stay_in_the_plan() {
    let w = World::new();
    w.fake.stuck.lock().unwrap().insert("nginx".to_owned());
    let failure = w.execute().unwrap_err();
    assert_eq!(
        failure.error.message(),
        "Borg create finished, but service restoration was incomplete."
    );
    assert!(!failure.safe, "the system is not in the state it had");
    assert!(w.plan_file().exists());
    // V-194: stopped for the alert, but not for the rest of the process
    assert!(w.notify.matrix_was_stopped());
    assert!(!w.notify.matrix_stopped());
    let alerts: Vec<String> = w.subjects();
    assert_eq!(
        alerts
            .iter()
            .filter(|s| s.as_str() == "AXIOM could not restore managed services")
            .count(),
        1,
        "alerted once: {alerts:?}"
    );
    // one wait of 6 x 10 s for the file, and the exit hook tries again
    assert!(
        w.sleeps
            .lock()
            .unwrap()
            .iter()
            .all(|d| *d == Duration::from_secs(10))
    );
    assert!(w.sleeps.lock().unwrap().len() >= 6);
    // nothing was pruned: the run stopped before housekeeping
    assert!(borg_calls(&w).iter().all(|c| !c.starts_with("borg prune")));
    assert_eq!(
        w.marker().unwrap().status,
        crate::state::RunStatus::Running,
        "the caller concludes it"
    );
}

#[test]
fn the_exit_hook_restores_when_a_later_step_fails() {
    let w = World::new();
    // the hook runs on every error path: simulate a failure after the stop
    w.fake.borg_status("create", 2);
    w.fake.stuck.lock().unwrap().insert("db".to_owned());
    let failure = w.execute().unwrap_err();
    assert!(!failure.safe);
    assert!(
        w.fake
            .calls()
            .iter()
            .filter(|c| c.contains("up -d db"))
            .count()
            >= 2,
        "restored in the step and again by the hook"
    );
}

#[test]
fn a_disk_over_the_limit_is_pruned_first_and_the_backup_continues() {
    let w = World::new();
    w.fake.set_use(&["98%", "90%"]);
    w.execute().unwrap();
    let borg = borg_calls(&w);
    assert_eq!(borg[1], "borg list --short");
    assert_eq!(borg[2], "borg compact");
    assert!(borg[3].starts_with("borg create"));
    let subjects = w.subjects();
    assert_eq!(subjects[0], "AXIOM backup disk was full: space freed");
    let text = &w.notify.sent()[0].2;
    assert!(text.starts_with(&format!("{} is 98% full (limit 97%); prune and compact with the normal retention freed enough space. The backup continues.", w.bench.paths.backup_mount().display())), "{text}");
}

#[test]
fn a_disk_that_stays_full_gets_the_emergency_retention() {
    let w = World::new();
    w.fake.set_use(&["98%", "98%", "90%"]);
    w.execute().unwrap();
    let borg = borg_calls(&w);
    assert_eq!(borg[3], "borg list --short");
    assert_eq!(borg[4], "borg compact");
    assert!(
        w.notify.sent()[0]
            .2
            .contains("the emergency retention (15 daily, 3 monthly) freed enough space")
    );
}

#[test]
fn a_disk_that_cannot_be_freed_refuses_the_backup_without_touching_services() {
    let w = World::new();
    w.fake.set_use(&["99%"]);
    let failure = w.execute().unwrap_err();
    let mount = w.bench.paths.backup_mount().display().to_string();
    assert_eq!(
        failure.error.message(),
        format!(
            "Backup not started: {mount} is 99% full (limit 97%); still {mount} is 99% full (limit 97%) after the emergency retention (15 daily, 3 monthly)."
        )
    );
    assert!(failure.safe);
    assert!(w.fake.calls().iter().all(|c| !c.contains("compose")));
    assert_eq!(w.subjects(), ["AXIOM backup not started: backup disk full"]);
    assert!(w.notify.sent()[0].2.ends_with("No services were stopped and no archive was created. Free space on the backup disk; the AIO backup is held back as well."));
    assert!(w.marker().is_none(), "the marker was removed");
}

#[test]
fn an_unreadable_disk_use_prunes_nothing() {
    let w = World::new();
    w.fake.set_use(&[""]);
    let failure = w.execute().unwrap_err();
    let mount = w.bench.paths.backup_mount().display().to_string();
    assert_eq!(
        failure.error.message(),
        format!("Backup not started: the use of {mount} cannot be read. Nothing was pruned.")
    );
    assert!(borg_calls(&w).iter().all(|c| c == "borg info"));
}

#[test]
fn a_repository_that_fails_its_access_check_stops_before_anything_happens() {
    let w = World::new();
    w.fake.borg_status("info", 2);
    let failure = w.execute().unwrap_err();
    assert_eq!(
        failure.error.message(),
        "The Borg repository failed its read-only access check; no services were stopped."
    );
    assert!(failure.safe);
    assert!(w.marker().is_none(), "no run began");
    assert!(w.fake.calls().iter().all(|c| !c.contains("compose")));
}

#[test]
fn hostname_repository_and_lock_are_checked_first() {
    let mut w = World::new();
    w.settings.hostname = "other".to_owned();
    let failure = w.execute().unwrap_err();
    assert_eq!(failure.error.exit_code(), 3);
    assert!(
        failure
            .error
            .message()
            .ends_with("refusing to create or prune archives under a different name.")
    );

    let mut w = World::new();
    w.settings.repository = "/mnt/elsewhere/manual-borg".to_owned();
    let failure = w.execute().unwrap_err();
    assert_eq!(failure.error.exit_code(), 3);
    assert!(
        failure
            .error
            .message()
            .starts_with("BORG_REPO must point to the Borg repository at ")
    );

    let w = World::new();
    std::fs::remove_dir_all(w.bench.paths.backup_mount().join("nextcloud-aio/borg")).unwrap();
    let failure = w.execute().unwrap_err();
    assert!(
        failure
            .error
            .message()
            .starts_with("The configured Borg repository is missing or is not a real directory: ")
    );

    let w = World::new();
    let locks = Locks::open(w.bench.paths.lock_dir()).unwrap();
    let _held = locks.repository("aio-borg", Mode::Shared).unwrap().unwrap();
    drop(locks);
    let failure = w.execute().unwrap_err();
    assert_eq!(
        failure.error.message(),
        "The Borg repository is busy; backup was deferred."
    );
}

#[test]
fn a_running_full_check_postpones_the_backup_without_a_failure_and_a_foreign_borg_waits() {
    // V-150
    let w = World::new();
    let pid = std::process::id();
    std::fs::create_dir_all(w.bench.paths.proc_dir().join(pid.to_string())).unwrap();
    let now = || NOW;
    let hold = crate::repohold::begin(&w.bench.paths, &now, 36_000).unwrap();
    w.execute().unwrap();
    assert!(
        borg_calls(&w).is_empty(),
        "no borg call while the check runs"
    );
    assert!(w.notify.sent().is_empty(), "{:?}", w.notify.sent());
    drop(hold);

    // A borg that AXIOM did not start: Borg's lock and a running process.
    let w = World::new();
    let repository = w.bench.paths.backup_mount().join("nextcloud-aio/borg");
    std::fs::create_dir_all(repository.join("lock.exclusive")).unwrap();
    w.fake.inner.route(
        "pgrep -a -x borg",
        Output::exited(0, "4242 borg check --verify-data /x\n", ""),
    );
    w.execute().unwrap();
    let sent = w.notify.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, Level::Info);
    assert!(sent[0].2.contains("did not start"), "{}", sent[0].2);
    w.execute().unwrap();
    assert_eq!(w.notify.sent().len(), 1, "said once");
}

#[test]
fn an_unfinished_earlier_run_blocks_the_start() {
    let w = World::new();
    w.bench.write(
        "var/lib/axiom/active-run",
        "format = 1\nrun_id = \"old\"\nboot_id = \"b\"\npid = 1\nstarted_at = 1\nphase = \"borg-create\"\nstatus = \"failed\"\n",
    );
    let failure = w.execute().unwrap_err();
    assert!(
        failure
            .error
            .message()
            .starts_with("An unfinished AXIOM run exists"),
        "{}",
        failure.error.message()
    );
    assert!(w.fake.calls().iter().all(|c| !c.contains("compose")));
}

#[test]
fn settings_need_hostname_repository_and_passphrase() {
    use crate::config::Value as V;
    let config = Config::with_values(vec![
        ("HOSTNAME", V::Text("srv".into())),
        ("BORG_REPO", V::Text("/r".into())),
        ("BORG_PASSPHRASE", V::Text("p".into())),
    ]);
    let settings = Settings::from_config(&config).unwrap();
    assert_eq!(
        (settings.hostname.as_str(), settings.repository.as_str()),
        ("srv", "/r")
    );
    let missing = Config::with_values(vec![("HOSTNAME", V::Text("srv".into()))]);
    assert_eq!(
        Settings::from_config(&missing).unwrap_err().message(),
        "BORG_REPO is not set."
    );
}

#[test]
fn a_shared_repository_waits_for_the_borg_lock_and_prunes_only_its_own_archives() {
    let w = World::new();
    w.execute().unwrap();
    let borg = raw_borg_calls(&w);
    assert_eq!(borg[0], "borg info --lock-wait 3600");
    assert!(
        borg[1].starts_with("borg create --lock-wait 3600 --json"),
        "{borg:?}"
    );
    // AIO's archives share the repository: the backup states are pruned as units.
    assert_eq!(borg[2], "borg list --lock-wait 3600 --short");
}

fn service(
    name: &str,
    compose: Option<&str>,
    paths: &[&str],
    needs: &[&str],
) -> crate::lists::ServiceDef {
    crate::lists::ServiceDef {
        name: name.to_owned(),
        compose: compose.map(str::to_owned),
        paths: paths.iter().map(|p| (*p).to_owned()).collect(),
        needs: needs.iter().map(|n| (*n).to_owned()).collect(),
    }
}

#[test]
fn services_that_need_each_other_stand_together_but_keep_their_own_archives() {
    let lists = Lists {
        targets: vec!["/etc".to_owned(), "/opt/docker".to_owned()],
        compose: vec![
            "/a.yml".to_owned(),
            "/b.yml".to_owned(),
            "/c.yml".to_owned(),
        ],
        services: vec![
            service("web", Some("/b.yml"), &["/opt/docker/web"], &["db"]),
            service("db", Some("/a.yml"), &["/opt/docker/db"], &[]),
            service("chat", Some("/c.yml"), &["/opt/docker/chat"], &[]),
        ],
    };
    let groups = lists.groups();
    assert_eq!(groups.len(), 3);
    assert_eq!(groups[0].compose, ["/a.yml", "/b.yml"]);
    let names: Vec<&str> = groups[0].archives.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["web", "db"]);
    assert_eq!(groups[1].compose, ["/c.yml"]);
    assert!(groups[2].compose.is_empty());
    let rest = &groups[2].archives[0];
    assert_eq!(rest.paths, ["/etc", "/opt/docker"]);
    assert_eq!(
        rest.excludes,
        ["/opt/docker/web", "/opt/docker/db", "/opt/docker/chat"]
    );
    let plain = Lists {
        services: Vec::new(),
        ..lists
    };
    assert_eq!(plain.groups().len(), 1);
    assert!(plain.groups()[0].archives[0].name.is_empty());
}

#[test]
fn a_critical_failure_of_one_service_does_not_stop_the_other_groups() {
    let mut w = World::new();
    w.lists.targets = vec!["/etc".to_owned(), "/home".to_owned()];
    w.lists.services = vec![
        service("db", Some(COMPOSE_A), &["/home/db"], &[]),
        service("chat", Some(COMPOSE_B), &["/home/chat"], &[]),
    ];
    w.fake
        .create_fails
        .lock()
        .unwrap()
        .push("-srv-db".to_owned());
    let failure = w.execute().unwrap_err();
    assert_eq!(
        failure.error.message(),
        "Borg create failed with critical exit status 2."
    );
    assert!(failure.safe);
    let creates: Vec<String> = w
        .fake
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("borg create"))
        .collect();
    assert_eq!(
        creates.len(),
        3,
        "the other groups were still saved: {creates:?}"
    );
    let borg = borg_calls(&w);
    assert!(
        borg.iter()
            .all(|c| !c.starts_with("borg prune") && !c.starts_with("borg compact"))
    );
    assert_eq!(w.fake.running_of(COMPOSE_A), ["db"]);
    assert_eq!(w.fake.running_of(COMPOSE_B), ["synapse", "nginx"]);
    let sent = w.notify.sent();
    assert!(
        sent[0]
            .2
            .starts_with("borg create exited with status 2 for db."),
        "{sent:?}"
    );
}

#[test]
fn a_repository_that_stops_answering_after_a_failure_ends_the_night_at_once() {
    let mut w = World::new();
    w.lists.targets = vec!["/etc".to_owned(), "/home".to_owned()];
    w.lists.services = vec![
        service("db", Some(COMPOSE_A), &["/home/db"], &[]),
        service("chat", Some(COMPOSE_B), &["/home/chat"], &[]),
    ];
    w.fake
        .create_fails
        .lock()
        .unwrap()
        .push("-srv-db".to_owned());
    *w.fake.dies_with_create.lock().unwrap() = true;
    let failure = w.execute().unwrap_err();
    assert_eq!(
        failure.error.message(),
        "Borg create failed with critical exit status 2."
    );
    let creates = w
        .fake
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("borg create"))
        .count();
    assert_eq!(creates, 1, "no further group is stopped for nothing");
    assert_eq!(w.fake.running_of(COMPOSE_A), ["db"]);
}

#[test]
fn each_group_is_stopped_saved_and_started_on_its_own_with_its_own_archive_series() {
    let mut w = World::new();
    w.lists.targets = vec!["/etc".to_owned(), "/home".to_owned()];
    w.lists.services = vec![
        service("db", Some(COMPOSE_A), &["/home/db"], &[]),
        service("chat", Some(COMPOSE_B), &["/home/chat"], &[]),
    ];
    w.execute().unwrap();
    let calls = w.fake.calls.lock().unwrap().clone();
    let at = |needle: &str| {
        calls
            .iter()
            .position(|c| c.contains(needle))
            .unwrap_or_else(|| panic!("{needle}: {calls:?}"))
    };
    let creates: Vec<&String> = calls
        .iter()
        .filter(|c| c.starts_with("borg create"))
        .collect();
    assert_eq!(creates.len(), 3, "{creates:?}");
    assert!(
        creates[0].contains("::20261210_020431-srv-db /home/db"),
        "{creates:?}"
    );
    assert!(creates[1].contains("-chat /home/chat"), "{creates:?}");
    assert!(creates[2].contains("-rest /etc /home"), "{creates:?}");
    assert!(creates[2].contains("--exclude pp:/home/db"), "{creates:?}");
    // The second project keeps running while the first one is saved.
    let first_create = calls
        .iter()
        .position(|c| c.starts_with("borg create"))
        .unwrap();
    assert!(at(&format!("-f {COMPOSE_A} down --timeout 300")) < first_create);
    assert!(
        calls[..first_create]
            .iter()
            .all(|c| !c.contains(&format!("-f {COMPOSE_B} down --timeout 300")))
    );
    // With services the retention works per backup state (V-141).
    assert!(
        calls.iter().all(|c| !c.starts_with("borg prune")),
        "{calls:?}"
    );
    assert!(calls.iter().any(|c| c.starts_with("borg list")));
    assert_eq!(w.fake.running_of(COMPOSE_A), ["db"]);
}

#[test]
fn the_manifest_remembers_what_each_run_saved_and_names_what_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("last-backup-archives");
    assert!(manifest::read(&file).is_none());
    manifest::record(&file, &["db".to_owned(), "chat".to_owned()], 100).unwrap();
    manifest::record(&file, &["db".to_owned()], 200).unwrap();
    let times = manifest::read(&file).unwrap();
    assert_eq!(times.get("db"), Some(&200));
    assert_eq!(times.get("chat"), Some(&100));
    let made = ["20261218_030000-srv-db".to_owned()];
    let expected = ["db".to_owned(), "chat".to_owned()];
    assert_eq!(manifest::missing("srv", &expected, &made), ["chat"]);
    let lookalike = ["20261218_030000-srv-old-chat".to_owned()];
    assert_eq!(
        manifest::missing("srv", &expected, &lookalike),
        ["db", "chat"]
    );
}

#[test]
fn old_backup_states_go_together_with_aios_archives_and_foreign_archives_stay() {
    let mut w = World::new();
    w.settings.keep_daily = 2;
    w.settings.keep_monthly = 0;
    *w.fake.listing.lock().unwrap() = [
        "borg-benchmark-crud2",
        "20261201_020000-nextcloud-aio",
        "srv-2026-12-01_03-00",
        "20261202_020000-nextcloud-aio",
        "20261202_030000-srv",
        "20261203_020000-nextcloud-aio",
        "20261203_030000-srv",
    ]
    .join("\n");
    w.execute().unwrap();
    let deleted: Vec<String> = borg_calls(&w)
        .into_iter()
        .filter(|c| c.starts_with("borg delete"))
        .collect();
    assert_eq!(
        deleted,
        [
            "borg delete --list ::20261201_020000-nextcloud-aio",
            "borg delete --list ::srv-2026-12-01_03-00",
        ]
    );
}

#[test]
fn service_archives_of_one_night_with_different_stamps_all_survive() {
    let mut w = World::new();
    w.settings.keep_daily = 1;
    w.settings.keep_monthly = 0;
    *w.fake.listing.lock().unwrap() = [
        "20261202_020001-srv-db",
        "20261202_020030-srv-chat",
        "20261202_020100-srv-rest",
        "20261203_020001-srv-db",
        "20261203_020030-srv-chat",
        "20261203_020100-srv-rest",
    ]
    .join("\n");
    w.execute().unwrap();
    let deleted: Vec<String> = borg_calls(&w)
        .into_iter()
        .filter(|c| c.starts_with("borg delete"))
        .collect();
    assert_eq!(
        deleted,
        [
            "borg delete --list ::20261202_020001-srv-db",
            "borg delete --list ::20261202_020030-srv-chat",
            "borg delete --list ::20261202_020100-srv-rest",
        ]
    );
}

#[test]
fn the_additional_archives_of_aio_are_pruned_with_their_own_stand() {
    let mut w = World::new();
    w.settings.keep_daily = 1;
    w.settings.keep_monthly = 0;
    *w.fake.listing.lock().unwrap() = [
        "20261202_020000-nextcloud-aio",
        "20261202_020000-additional-docker-volumes",
        "20261202_020000-additional-host-mounts",
        "20261203_020000-nextcloud-aio",
        "20261203_020000-additional-docker-volumes",
        "20261203_020000-additional-host-mounts",
    ]
    .join("\n");
    w.execute().unwrap();
    let deleted: Vec<String> = borg_calls(&w)
        .into_iter()
        .filter(|c| c.starts_with("borg delete"))
        .collect();
    assert_eq!(
        deleted,
        [
            "borg delete --list ::20261202_020000-nextcloud-aio",
            "borg delete --list ::20261202_020000-additional-docker-volumes",
            "borg delete --list ::20261202_020000-additional-host-mounts",
        ]
    );
}

#[test]
fn the_file_count_of_an_archive_is_read_from_the_statistics() {
    let count = |nfiles: &str| {
        parse_create(&format!(
            r#"{{"archive":{{"name":"x","stats":{{"original_size":1,"compressed_size":1,"deduplicated_size":1{nfiles}}}}}}}"#
        ))
        .unwrap()
        .files
    };
    assert_eq!(count(r#","nfiles":0"#), Some(0));
    assert_eq!(count(r#","nfiles":9"#), Some(9));
    assert_eq!(count(""), None);
}

#[test]
fn a_service_called_rest_takes_the_leftover_paths_instead_of_a_second_archive() {
    // 2026-12-20: a target that no service owned; the second archive `...-rest` was refused by Borg
    // ("Archive already exists", status 2) and the night's backup failed.
    let lists = Lists {
        targets: vec![
            "/etc".to_owned(),
            "/var/lib/axiom".to_owned(),
            "/mnt/data-raid/extra".to_owned(),
        ],
        compose: Vec::new(),
        services: vec![service("rest", None, &["/etc", "/var/lib/axiom"], &[])],
    };
    let names: Vec<(String, Vec<String>)> = lists
        .groups()
        .iter()
        .flat_map(|g| g.archives.iter())
        .map(|a| (a.name.clone(), a.paths.clone()))
        .collect();
    assert_eq!(
        names,
        vec![(
            "rest".to_owned(),
            vec![
                "/etc".to_owned(),
                "/var/lib/axiom".to_owned(),
                "/mnt/data-raid/extra".to_owned()
            ]
        )]
    );
    // Without such a service the leftovers still form their own `rest`.
    let lists = Lists {
        services: vec![service("web", None, &["/etc"], &[])],
        ..lists
    };
    let names: Vec<String> = lists
        .groups()
        .iter()
        .flat_map(|g| g.archives.iter())
        .map(|a| a.name.clone())
        .collect();
    assert_eq!(names, ["web", "rest"]);
}

#[test]
fn old_checkpoints_of_the_own_series_are_removed_after_a_good_run() {
    // V-247: names as Borg 1.4 leaves them after SIGINT and SIGKILL. The run
    // is at 2026-12-10 02:04 UTC.
    let w = World::new();
    *w.fake.listing.lock().unwrap() = [
        "20261208_030000-srv-db.checkpoint",
        "20261208_030000-srv.checkpoint.1",
        // younger than a day: it may still be resumed
        "20261209_030000-srv-db.checkpoint",
        // not ours
        "20261201_020000-nextcloud-aio.checkpoint",
        "20261201_030000-other-db.checkpoint",
    ]
    .join("\n");
    w.execute().unwrap();
    let deleted: Vec<String> = borg_calls(&w)
        .into_iter()
        .filter(|c| c.starts_with("borg delete"))
        .collect();
    assert_eq!(
        deleted,
        [
            "borg delete --list ::20261208_030000-srv-db.checkpoint",
            "borg delete --list ::20261208_030000-srv.checkpoint.1",
        ]
    );
}

#[test]
fn a_failed_run_keeps_its_checkpoints() {
    let w = World::new();
    *w.fake.listing.lock().unwrap() = "20261201_030000-srv.checkpoint\n".to_owned();
    w.fake.borg_status("create", 2);
    assert!(w.execute().is_err());
    assert!(!borg_calls(&w).iter().any(|c| c.starts_with("borg delete")));
}

#[test]
fn a_missing_data_disk_stops_the_backup_unless_it_is_switched_off() {
    // V-303.
    let w = World::new();
    w.bench.runner.route(
        &format!("mountpoint -q -- {}", data_of(&w).display()),
        Output::exited(1, "", ""),
    );
    assert!(w.execute().is_err());
    assert!(borg_calls(&w).is_empty());

    let mut w = World::new();
    w.bench.runner.route(
        &format!("mountpoint -q -- {}", data_of(&w).display()),
        Output::exited(1, "", ""),
    );
    w.bench
        .write("etc/axiom/config.toml", "DATA_MOUNT = \"off\"\n");
    w.bench.paths = w.bench.paths.clone().with_configured_mounts();
    w.execute().unwrap();
    assert!(!borg_calls(&w).is_empty());
}

fn data_of(w: &World) -> std::path::PathBuf {
    w.bench.paths.data_mount().unwrap()
}

/// V-096: with the data on Btrfs the services go on as soon as the snapshot
/// is there, Borg reads behind the binds, and `/` on `@` gets its archive.
#[test]
fn on_btrfs_borg_reads_a_snapshot_while_the_services_run_again() {
    let mut world = World::new();
    let data = world.bench.paths.root().join("srv");
    std::fs::create_dir_all(data.join("app")).unwrap();
    let data = data.display().to_string();
    let app = format!("{data}/app");
    world.lists.targets = vec![app.clone()];
    let bench = &world.bench;
    bench.route(
        "findmnt -J -l -o TARGET,FSTYPE,UUID,FSROOT",
        &format!(
            r#"{{"filesystems":[{{"target":"/","fstype":"btrfs","uuid":"a","fsroot":"/@"}},{{"target":"{data}","fstype":"btrfs","uuid":"b","fsroot":"/"}}]}}"#
        ),
    );
    bench.route(
        "findmnt -J -o FSTYPE,UUID,FSROOT,SOURCE -M /",
        r#"{"filesystems":[{"fstype":"btrfs","uuid":"a","fsroot":"/@","source":"/dev/sda2[/@]"}]}"#,
    );
    bench.route_exit("findmnt -J -o FSTYPE,UUID,FSROOT,SOURCE -M /home", 1, "");
    for mount in ["/", data.as_str()] {
        let list = if mount == "/" {
            "ID 256 gen 7 top level 5 path <FS_TREE>/@"
        } else {
            ""
        };
        bench.route(&format!("btrfs subvolume list -a {mount}"), list);
    }
    let root = bench.paths.root();
    let system = root.join(snapshot::FOLDER).join("run-0");
    let service = std::path::Path::new(&data)
        .strip_prefix("/")
        .map(|d| root.join(d).join(snapshot::FOLDER).join("run-0"))
        .unwrap();
    for (from, to, run) in [("/", &system, "-system-0"), (data.as_str(), &service, "-0")] {
        let to = to
            .display()
            .to_string()
            .replace("run-0", &format!("{}{run}", bench.logger.run_id().as_str()));
        bench.route(&format!("btrfs subvolume snapshot -r {from} {to}"), "");
        bench.route(&format!("btrfs subvolume delete {to}"), "");
    }
    world.execute().unwrap();
    let calls = world.fake.calls();
    let at = |wanted: &str| {
        calls
            .iter()
            .position(|c| c.contains(wanted))
            .unwrap_or_else(|| panic!("{wanted} in {calls:#?}"))
    };
    let created: Vec<&String> = calls.iter().filter(|c| c.starts_with("unshare ")).collect();
    assert_eq!(created.len(), 2, "{calls:#?}");
    assert!(created[0].contains("-srv-system-disk") && created[0].contains("pp:var/lib/docker"));
    assert!(created[1].contains(&app));
    // the system first, then stop, snapshot, start, and only then Borg
    assert!(at("-srv-system-disk") < at("down --timeout"));
    let snapshot = at(&format!("btrfs subvolume snapshot -r {data} "));
    let started = at("up -d");
    let read = calls
        .iter()
        .rposition(|c| c.starts_with("unshare "))
        .unwrap();
    assert!(
        at("down --timeout") < snapshot && snapshot < started && started < read,
        "{calls:#?}"
    );
    assert_eq!(
        calls
            .iter()
            .filter(|c| c.starts_with("btrfs subvolume delete"))
            .count(),
        2
    );
}

/// V-096: a system disk without Btrfs is copied while the services stand;
/// Borg reads the copy at the original path after they are back.
#[test]
fn on_an_ext4_system_disk_the_services_stand_only_for_the_copy() {
    let mut world = World::new();
    let app = world.bench.paths.root().join("opt/app");
    std::fs::create_dir_all(&app).unwrap();
    let app = app.display().to_string();
    world.lists.targets = vec![app.clone()];
    let bench = &world.bench;
    bench.route(
        "findmnt -J -l -o TARGET,FSTYPE,UUID,FSROOT",
        r#"{"filesystems":[{"target":"/","fstype":"ext4","uuid":"a","fsroot":"/"}]}"#,
    );
    bench.route_exit("findmnt -J -o FSTYPE,UUID,FSROOT,SOURCE -M /", 1, "");
    let stage = bench.paths.backup_mount().join(snapshot::STAGE);
    let kept = stage.join(app.trim_start_matches('/'));
    bench.route(&format!("du -sxB1 -- {app}"), "4096\t/app\n");
    bench.route(
        &format!(
            "df -B1 --output=avail -- {}",
            kept.parent().unwrap().display()
        ),
        "Avail\n1000000\n",
    );
    let rsync = format!(
        "rsync -aHAXx --numeric-ids --delete --sparse -- {app}/ {}/",
        kept.display()
    );
    bench.route(&rsync, "");
    world.execute().unwrap();
    let calls = world.fake.calls();
    let at = |wanted: &str| {
        calls
            .iter()
            .position(|c| c.contains(wanted))
            .unwrap_or_else(|| panic!("{wanted} in {calls:#?}"))
    };
    let read = at("unshare ");
    assert!(calls[read].contains(&format!("{} {app}", kept.display())));
    let copied = at("rsync -aHAXx");
    assert!(
        at("down --timeout") < copied && copied < at("up -d") && at("up -d") < read,
        "{calls:#?}"
    );
}
