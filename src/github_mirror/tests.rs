use super::*;
use crate::exec::{Command, Output, Runner};
use crate::record::Facts;
use crate::testing::Bench;
use jiff::tz::TimeZone;
use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;

const NOW: i64 = 1_796_900_000;

struct Pages(RefCell<Vec<String>>);

impl Fetch for Pages {
    fn get(&self, url: &str, _: &str, _: u64) -> std::result::Result<Vec<u8>, String> {
        let page: usize = url.rsplit('=').next().unwrap().parse().unwrap();
        self.0
            .borrow()
            .get(page - 1)
            .cloned()
            .map(String::into_bytes)
            .ok_or_else(|| "HTTP status 404".to_owned())
    }
}

fn pages(list: &[&str]) -> Pages {
    let mut all: Vec<String> = list.iter().map(|p| (*p).to_owned()).collect();
    all.push("[]".to_owned());
    Pages(RefCell::new(all))
}

/// Answers `mountpoint` from `mounted`, `git` with 0 unless the line holds
/// one of `broken`; remembers every `git` line.
struct Script {
    mounted: bool,
    broken: Vec<&'static str>,
    git: Mutex<Vec<String>>,
}

impl Runner for Script {
    fn run(&self, command: &Command) -> crate::error::Result<Output> {
        let line = command.display();
        if command.program == "mountpoint" {
            return Ok(Output::exited(if self.mounted { 0 } else { 32 }, "", ""));
        }
        self.git.lock().unwrap().push(line.clone());
        if self.broken.iter().any(|b| line.contains(b)) {
            return Ok(Output::exited(128, "", "fatal: unable to access"));
        }
        Ok(Output::exited(0, "", ""))
    }
}

struct Rig {
    bench: Bench,
    settings: Settings,
    script: Script,
}

impl Rig {
    fn new() -> Self {
        let bench = Bench::new();
        let root = bench.dir.path();
        let settings = Settings {
            dir: root.join("raid/github-mirror"),
            mount: root.join("raid"),
            token_file: root.join("token"),
        };
        std::fs::create_dir_all(&settings.mount).unwrap();
        std::fs::write(&settings.token_file, "ghp_secret\n").unwrap();
        std::fs::set_permissions(&settings.token_file, std::fs::Permissions::from_mode(0o600))
            .unwrap();
        let script = Script {
            mounted: true,
            broken: Vec::new(),
            git: Mutex::new(Vec::new()),
        };
        Self {
            bench,
            settings,
            script,
        }
    }

    fn run(&self, fetch: &Pages) -> bool {
        let facts = Facts::none();
        let env = Env {
            paths: &self.bench.paths,
            runner: &self.script,
            logger: &self.bench.logger,
            notify: &self.bench.notify,
            history: Some(&self.bench.history),
            facts: &facts,
            now: NOW,
            zone: TimeZone::get("Europe/Berlin").unwrap(),
            nightly_run_id: None,
            aio: self.bench.aio(),
        };
        Mirror::new(&env, &self.settings, fetch).run().unwrap()
    }

    fn state(&self) -> String {
        std::fs::read_to_string(self.bench.paths.state_dir().join("github-mirror-state"))
            .unwrap_or_default()
    }

    fn git_calls(&self) -> Vec<String> {
        self.script.git.lock().unwrap().clone()
    }
}

const TWO: &str = r#"[{"full_name":"chandrilan/axiom-rs"},{"full_name":"chandrilan/syncline"},{"full_name":"bad/../x"}]"#;

#[test]
fn new_repositories_are_cloned_and_known_ones_updated_without_the_token_in_the_command() {
    let rig = Rig::new();
    let known = rig.settings.dir.join("chandrilan/axiom-rs.git");
    std::fs::create_dir_all(&known).unwrap();
    assert!(rig.run(&pages(&[TWO])));
    let calls = rig.git_calls();
    let network: Vec<&String> = calls
        .iter()
        .filter(|c| c.contains("remote update") || c.contains("clone"))
        .collect();
    assert_eq!(network.len(), 2, "{calls:?}");
    assert!(network[0].contains("remote update --prune"), "{calls:?}");
    assert!(
        network[1].contains("clone --mirror --quiet https://github.com/chandrilan/syncline.git")
    );
    assert!(calls.iter().all(|c| !c.contains("ghp_secret")), "{calls:?}");
    assert!(rig.state().contains("status=ok"));
    assert!(rig.state().contains("repositories=2"));
    assert!(rig.bench.notify.sent().is_empty());
}

#[test]
fn a_failing_repository_does_not_stop_the_others_and_alerts_on_the_third_day() {
    let mut rig = Rig::new();
    rig.script.broken = vec!["chandrilan/axiom-rs.git"];
    assert!(!rig.run(&pages(&[TWO])));
    assert!(rig.git_calls().iter().any(|c| c.contains("syncline")));
    assert!(rig.state().contains("status=failed"));
    assert!(
        rig.state()
            .contains("1 of 2 repositories failed: chandrilan/axiom-rs")
    );
    assert!(rig.bench.notify.sent().is_empty(), "V-230: not at once");
    let file = rig.bench.paths.state_dir().join("streaks");
    let line = std::fs::read_to_string(&file).unwrap();
    let mut fields = line.split('\t');
    let day: i64 = fields.nth(1).unwrap().parse().unwrap();
    std::fs::write(&file, format!("2\t{}\tgithub-mirror\n", day - 1)).unwrap();
    assert!(!rig.run(&pages(&[TWO])));
    assert_eq!(rig.bench.notify.sent().len(), 1, "third day");
    rig.script.broken.clear();
    assert!(rig.run(&pages(&[TWO])));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "");
}

#[test]
fn a_repeated_failure_is_known_to_the_safety_net() {
    // V-159, V-230: a failing run below the threshold exits 1 without an alert
    // of its own; the safety net of `cli::run` must see it as already reported.
    let mut rig = Rig::new();
    rig.script.broken = vec!["chandrilan/axiom-rs.git"];
    let start = crate::notify::reports_made();
    assert!(!rig.run(&pages(&[TWO])));
    assert!(crate::notify::reports_made() > start);
}

#[test]
fn nothing_runs_without_the_mount_and_a_token_that_only_the_owner_can_read() {
    let mut rig = Rig::new();
    rig.script.mounted = false;
    assert!(rig.run(&pages(&[TWO])));
    assert!(rig.git_calls().is_empty());
    assert!(!rig.settings.dir.exists());
    assert!(rig.state().is_empty());
    let rig = Rig::new();
    std::fs::set_permissions(
        &rig.settings.token_file,
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(!rig.run(&pages(&[TWO])));
    assert!(rig.state().contains("chmod 600"), "{}", rig.state());
    assert!(rig.git_calls().is_empty());
}

#[test]
fn names_are_checked_and_the_status_tells_the_last_run() {
    assert!(full_name_ok("chandrilan/axiom-rs"));
    assert!(!full_name_ok("a/../b"));
    assert!(!full_name_ok("a/b;rm"));
    assert!(!full_name_ok("noslash"));
    let rig = Rig::new();
    let mut out = Vec::new();
    status(&rig.bench.paths, NOW, &mut out);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "No GitHub mirror run is recorded.\n"
    );
}

#[test]
fn the_mirror_folder_joins_the_backup_unless_a_target_covers_it() {
    use crate::config::{Config, Value};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().display().to_string();
    let config = Config::with_values(vec![("GITHUB_MIRROR_DIR", Value::Text(path.clone()))]);
    assert_eq!(extra_backup_target(&config, &[]), Some(path.clone()));
    assert_eq!(
        extra_backup_target(&config, std::slice::from_ref(&path)),
        None
    );
    let parent = dir.path().parent().unwrap().display().to_string();
    assert_eq!(extra_backup_target(&config, &[parent]), None);
    let missing = Config::with_values(vec![(
        "GITHUB_MIRROR_DIR",
        Value::Text("/nonexistent/mirror".to_owned()),
    )]);
    assert_eq!(extra_backup_target(&missing, &[]), None);
}

/// V-265 with the real git: a merged and deleted branch is nothing lost, a
/// force push and a deleted unmerged branch stay.
#[test]
fn rewritten_and_deleted_history_stays_in_the_mirror() {
    let dir = tempfile::tempdir().unwrap();
    let runner = crate::exec::SystemRunner::default();
    let git = |repo: &str, args: &[&str]| {
        let at = dir.path().join(repo).display().to_string();
        let mut all = vec![
            "-C",
            at.as_str(),
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ];
        all.extend_from_slice(args);
        let out = runner
            .run(&Command::new(
                "git",
                &all,
                std::time::Duration::from_mins(1),
            ))
            .unwrap();
        assert!(out.success(), "{args:?}: {}", out.stderr);
        out.stdout.trim().to_owned()
    };
    std::fs::create_dir(dir.path().join("work")).unwrap();
    git("work", &["init", "-q"]);
    let commit = |text: &str| git("work", &["commit", "-q", "--allow-empty", "-m", text]);
    commit("first");
    git("work", &["branch", "merged"]);
    git("work", &["checkout", "-q", "-b", "dropped"]);
    commit("only here");
    let dropped = git("work", &["rev-parse", "HEAD"]);
    git("work", &["checkout", "-q", "main"]);
    commit("second");
    let rewritten = git("work", &["rev-parse", "HEAD"]);
    git("", &["clone", "-q", "--mirror", "work", "mirror.git"]);
    let mirror = dir.path().join("mirror.git");

    git("work", &["reset", "-q", "--hard", "HEAD~1"]);
    commit("second, again");
    git("work", &["branch", "-D", "merged", "dropped"]);
    previous::remember(&runner, &mirror).unwrap();
    git("mirror.git", &["remote", "update", "--prune"]);
    let lost = previous::keep_lost(&runner, &mirror, "s1").unwrap();
    assert_eq!(lost, ["heads/dropped", "heads/main"]);
    let kept = |name: &str| {
        git(
            "mirror.git",
            &["rev-parse", &format!("refs/axiom/previous/s1/heads/{name}")],
        )
    };
    assert_eq!(kept("dropped"), dropped);
    assert_eq!(kept("main"), rewritten);

    // The next prune leaves them alone.
    previous::remember(&runner, &mirror).unwrap();
    git("mirror.git", &["remote", "update", "--prune"]);
    assert!(
        previous::keep_lost(&runner, &mirror, "s2")
            .unwrap()
            .is_empty()
    );
    assert_eq!(kept("main"), rewritten);
}
