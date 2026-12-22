use super::*;
use crate::notify::Level;
use crate::record::Facts;
use crate::testing::Bench;

const NOW: i64 = 1_796_868_000;

struct Rig {
    bench: &'static Bench,
    missing: Vec<&'static str>,
}

fn rig() -> Rig {
    let bench: &'static Bench = Box::leak(Box::new(Bench::new()));
    let r = Rig {
        bench,
        missing: Vec::new(),
    };
    r.versions("1.4.0");
    r
}

impl Rig {
    fn versions(&self, borg: &str) {
        let b = self.bench;
        b.route("borg --version", &format!("borg {borg}\n"));
        b.route("docker --version", "Docker version 28.1.1, build abc\n");
        b.route("docker compose version", "Docker Compose version v2.36.0\n");
        b.route("needrestart --version", "\nneedrestart 3.11\n");
        b.route("cscli version", "version: v1.6.8\n");
        b.route(
            "rsync --version",
            "rsync  version 3.4.1  protocol version 32\n",
        );
        b.route("btrfs --version", "btrfs-progs v6.14\n");
        b.route("smartctl --version", "smartctl 7.4 2023-08-01\n");
        b.route("smartd --version", "smartd 7.4\n");
        b.route("dpkg-query -W -f=${Version} rsync", "3.4.1-1");
        b.route("systemctl is-active smartmontools", "active\n");
    }

    fn check(&self) -> Result<()> {
        let facts = Facts::none();
        let env = Env {
            paths: &self.bench.paths,
            runner: self.bench.runner.as_ref(),
            logger: &self.bench.logger,
            notify: &self.bench.notify,
            history: None,
            facts: &facts,
            now: NOW,
            zone: TimeZone::UTC,
            nightly_run_id: None,
            aio: self.bench.aio(),
        };
        let missing = self.missing.clone();
        let has = move |name: &str| !missing.contains(&name);
        Tools {
            env: &env,
            has_tool: &has,
        }
        .check()
    }

    fn sent(&self) -> Vec<(Level, String, String)> {
        self.bench.notify.sent()
    }
}

#[test]
fn the_first_line_is_cleaned_and_cut() {
    assert_eq!(
        first_line("\n  \nborg 1.4\nmore"),
        Some("borg 1.4".to_owned())
    );
    assert_eq!(first_line("a\tb\x01c  "), Some("a b c".to_owned()));
    assert_eq!(first_line("\n\n"), None);
    let long = "x".repeat(200);
    assert_eq!(first_line(&long).unwrap().len(), 120);
}

#[test]
fn the_first_run_records_every_version_and_says_so() {
    let rig = rig();
    rig.check().unwrap();
    let sent = rig.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (sent[0].0, sent[0].1.as_str()),
        (Level::Info, "AXIOM tool versions recorded")
    );
    assert!(
        sent[0]
            .2
            .starts_with("borg: borg 1.4.0\ndocker: Docker version 28.1.1, build abc\n"),
        "{}",
        sent[0].2
    );
    assert!(sent[0].2.contains("needrestart: needrestart 3.11\n"));
    assert!(sent[0].2.contains("rrsync: missing\n") || sent[0].2.contains("rrsync: rrsync"));
    assert!(sent[0].2.ends_with("smartd service: active\n"));
    let snapshot = rig.bench.read("var/lib/axiom/tool-versions");
    assert!(
        snapshot.starts_with(&format!(
            "format=1\nchecked_at={NOW}\nsmartd=active\ntool.borg=borg 1.4.0\n"
        )),
        "{snapshot}"
    );
    assert_eq!(
        rig.bench.read("var/lib/axiom/tool-changes.log"),
        "2026-12-10 initial snapshot recorded\n"
    );
}

#[test]
fn an_unchanged_second_run_stays_quiet() {
    let rig = rig();
    rig.check().unwrap();
    rig.check().unwrap();
    assert_eq!(rig.sent().len(), 1, "only the first run speaks");
}

#[test]
fn a_changed_version_is_reported_and_logged() {
    let rig = rig();
    rig.check().unwrap();
    rig.versions("1.4.1");
    rig.check().unwrap();
    let sent = rig.sent();
    assert_eq!(
        sent[1].1,
        "AXIOM tool versions changed - read the release notes"
    );
    assert_eq!(
        sent[1].2,
        "borg changed: borg 1.4.0 -> borg 1.4.1\n\nNothing was upgraded by AXIOM."
    );
    assert!(
        rig.bench
            .read("var/lib/axiom/tool-changes.log")
            .ends_with("2026-12-10 borg changed: borg 1.4.0 -> borg 1.4.1\n")
    );
}

#[test]
fn a_required_tool_that_is_missing_is_an_alert_and_a_failure() {
    let mut rig = rig();
    rig.missing.push("needrestart");
    let error = rig.check().unwrap_err();
    assert_eq!(error.message(), "The tool check found problems.");
    let sent = rig.sent();
    let alert = sent.last().unwrap();
    assert_eq!(
        (
            alert.0,
            alert.1.as_str(),
            crate::testing::headline(&alert.2)
        ),
        (
            Level::Alert(crate::notify::Why::ActionNeeded("axiom versions tools")),
            "AXIOM tool check found a problem",
            "required tool needrestart is not usable (missing)\n"
        )
    );
    assert!(alert.2.contains("\nEvidence: ") && alert.2.contains("\nIncident: "));
    // the snapshot is written all the same
    assert!(
        rig.bench
            .read("var/lib/axiom/tool-versions")
            .contains("tool.needrestart=missing\n")
    );
}

#[test]
fn an_optional_tool_matters_only_after_it_was_usable() {
    let mut rig = rig();
    rig.missing.push("cscli");
    rig.check().unwrap(); // first run: nothing to compare
    let mut again = rig;
    again.missing.clear();
    again.check().unwrap();
    again.missing.push("cscli");
    let error = again.check().unwrap_err();
    assert_eq!(error.message(), "The tool check found problems.");
    let sent = again.sent();
    assert!(
        sent.iter()
            .any(|s| s.2.contains("cscli disappeared (was: version: v1.6.8)")),
        "{sent:?}"
    );
    assert!(
        sent.last()
            .unwrap()
            .2
            .contains("tool cscli was usable before and is not now (missing)")
    );
}

#[test]
fn an_inactive_smartd_is_a_problem_and_systemctl_may_be_absent() {
    let rig = rig();
    crate::aio::tests::answer(
        &rig.bench.runner,
        "systemctl is-active smartmontools",
        3,
        "inactive\n",
    );
    crate::aio::tests::answer(
        &rig.bench.runner,
        "systemctl is-active smartd",
        3,
        "inactive\n",
    );
    rig.check().unwrap_err();
    assert!(
        rig.sent()
            .last()
            .unwrap()
            .2
            .contains("the smartd service is not active; disk warnings would not be sent")
    );
    let mut quiet = self::rig();
    quiet.missing.push("systemctl");
    quiet.check().unwrap();
    assert!(
        quiet
            .bench
            .read("var/lib/axiom/tool-versions")
            .contains("smartd=unknown\n")
    );
}

#[test]
fn a_failing_version_command_is_unreadable() {
    let rig = rig();
    crate::aio::tests::answer(&rig.bench.runner, "btrfs --version", 1, "");
    crate::aio::tests::answer(&rig.bench.runner, "smartctl --version", 0, "");
    rig.check().unwrap();
    let snapshot = rig.bench.read("var/lib/axiom/tool-versions");
    assert!(snapshot.contains("tool.btrfs=unreadable (the version command failed)\n"));
    assert!(snapshot.contains("tool.smartctl=unreadable (no output)\n"));
}

#[test]
fn the_status_lists_the_snapshot() {
    let rig = rig();
    assert_eq!(
        status(&rig.bench.paths.state_dir(), NOW),
        "tools: no review recorded yet\n"
    );
    rig.check().unwrap();
    let text = status(&rig.bench.paths.state_dir(), NOW + 3 * 86_400 + 5);
    assert!(
        text.starts_with(
            "tools: reviewed 3 days ago\n  smartd service: active\n  borg: borg 1.4.0\n"
        ),
        "{text}"
    );
}
