use super::*;
use crate::history::Query;

#[test]
fn the_nextcloud_version_reaches_the_report_after_a_failed_aio_backup() {
    // 2026-12-20: the AIO backup failed, AIO updated its containers anyway;
    // the version was announced but missing from the night's message (V-169).
    let mut rig = Rig::new();
    let file = rig.bench.dir.path().join("facts");
    std::fs::create_dir_all(rig.bench.paths.state_dir()).unwrap();
    std::fs::write(&file, "").unwrap();
    rig.facts = Facts::at(file);
    let env = rig.env(rig.bench.runner.as_ref());
    let clock = || NOW;
    let sleep = |_: Duration| {};
    let has_tool = |_: &str| false;
    let updates = Updates::new(
        &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
    );
    updates.record_version_fact("32.0.1", "32.0.2");
    assert_eq!(rig.facts.read(), "nextcloud_version\t32.0.1|32.0.2\n");
}

const OLD: &str = "sha256:aaaaaaaaaaaa1111111111111111111111111111111111111111111111111111";
const NEW: &str = "sha256:bbbbbbbbbbbb2222222222222222222222222222222222222222222222222222";
const NC: &str = "nextcloud-aio-nextcloud";

fn snapshot(version: &str, image: &str) -> aio::Snapshot {
    aio::Snapshot {
        version: version.to_owned(),
        images: vec![(NC.to_owned(), image.to_owned())],
        labels: Vec::new(),
    }
}

fn reconcile(rig: &Rig, before: &aio::Snapshot, now: &aio::Snapshot) -> String {
    let env = rig.env(rig.bench.runner.as_ref());
    let clock = || NOW;
    let sleep = |_: Duration| {};
    let has_tool = |_: &str| false;
    let updates = Updates::new(
        &env, &rig.state, &rig.locks, &rig.lists, &clock, &sleep, &has_tool, "host",
    );
    updates.reconcile_aio(before, now)
}

fn updated(rig: &Rig) -> Vec<String> {
    let query = Query {
        kind: Some("ctu".to_owned()),
        since: None,
        until: None,
    };
    rig.bench
        .history
        .events(&query)
        .unwrap()
        .iter()
        .map(|e| {
            format!(
                "{} {}",
                e.data["n"].as_str().unwrap(),
                e.data["v"].as_str().unwrap()
            )
        })
        .collect()
}

/// 2026-12-18: AIO updated Nextcloud (35.0.3 to 35.0.4) in a run that
/// failed on the unhealthy state before its second snapshot. The next
/// run starts on 35.0.4, so only the record of the last run can show it.
#[test]
fn an_update_in_a_run_that_failed_is_found_by_the_next_run() {
    let rig = Rig::new();
    std::fs::write(
        rig.bench.paths.aio_record_file(),
        format!("nextcloud\t35.0.3\nimage\t{NC}\t{OLD}\n"),
    )
    .unwrap();
    let start = snapshot("35.0.4", NEW);
    assert_eq!(reconcile(&rig, &start, &start), "35.0.3");
    assert_eq!(updated(&rig), ["nextcloud-aio-nextcloud bbbbbbbbbbbb"]);
    let record = std::fs::read_to_string(rig.bench.paths.aio_record_file()).unwrap();
    assert_eq!(record, format!("nextcloud\t35.0.4\nimage\t{NC}\t{NEW}\n"));
    assert_eq!(reconcile(&rig, &start, &start), "35.0.4");
    assert_eq!(updated(&rig).len(), 1, "reported once");
}

#[test]
fn without_a_record_the_start_of_the_run_is_the_reference() {
    let rig = Rig::new();
    let unchanged = snapshot("35.0.3", OLD);
    assert_eq!(reconcile(&rig, &unchanged, &unchanged), "35.0.3");
    assert!(updated(&rig).is_empty(), "the first run only saves");
    std::fs::remove_file(rig.bench.paths.aio_record_file()).unwrap();
    assert_eq!(
        reconcile(&rig, &unchanged, &snapshot("35.0.4", NEW)),
        "35.0.3"
    );
    assert_eq!(updated(&rig).len(), 1);
}

#[test]
fn an_unreadable_version_keeps_the_recorded_one() {
    let rig = Rig::new();
    std::fs::write(
        rig.bench.paths.aio_record_file(),
        format!("nextcloud\t35.0.3\nimage\t{NC}\t{OLD}\n"),
    )
    .unwrap();
    let blind = snapshot("unknown", OLD);
    assert_eq!(reconcile(&rig, &blind, &blind), "35.0.3");
    let record = std::fs::read_to_string(rig.bench.paths.aio_record_file()).unwrap();
    assert!(record.starts_with("nextcloud\t35.0.3\n"), "{record}");
}
