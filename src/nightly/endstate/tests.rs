use super::*;
use crate::testing::Bench;

const STARTED: i64 = 1_000_000;
const NOW: i64 = STARTED + 3600;

fn ok(name: &str) -> StepResult {
    StepResult {
        name: name.to_owned(),
        status: 0,
        seconds: 1,
        postponed: 0,
    }
}

fn confirmed(bench: &Bench, backup: i64, aio: i64) {
    bench.write(
        "var/lib/axiom/last-successful-backup",
        &format!("format=1\ntimestamp={backup}\n"),
    );
    bench.write(
        "var/lib/axiom/last-successful-aio-backup",
        &format!("timestamp={aio}\n"),
    );
}

fn texts(found: &[Finding]) -> Vec<&str> {
    found.iter().map(|f| f.text.as_str()).collect()
}

#[test]
fn a_clean_night_has_no_findings() {
    let bench = Bench::new();
    confirmed(&bench, STARTED + 100, STARTED + 200);
    let results = [ok("backup"), ok("aio-backup"), ok("updates")];
    assert!(findings(&bench.paths, NOW, STARTED, &results, false).is_empty());
}

#[test]
fn a_marker_that_stayed_is_a_finding_although_every_step_ended_with_zero() {
    // V-203: only the message of a failed night used to say so.
    let bench = Bench::new();
    confirmed(&bench, STARTED + 100, STARTED + 200);
    bench.write(
        "var/lib/axiom/active-run",
        "format = 1\nrun_id = \"r\"\nboot_id = \"b\"\npid = 1\nstarted_at = 5\nphase = \"apt-install\"\nstatus = \"needs-recovery\"\ncause = \"incomplete\"\n",
    );
    let results = [ok("backup"), ok("aio-backup"), ok("updates")];
    let found = findings(&bench.paths, NOW, STARTED, &results, false);
    assert_eq!(found.len(), 1);
    assert!(
        found[0]
            .text
            .contains("(status incomplete, phase apt-install)"),
        "{found:?}"
    );
    // a `done` marker is a failure that left nothing to recover
    bench.write(
        "var/lib/axiom/active-run",
        "format = 1\nrun_id = \"r\"\nboot_id = \"b\"\npid = 1\nstarted_at = 5\nphase = \"x\"\nstatus = \"done\"\ncause = \"failed\"\n",
    );
    assert!(findings(&bench.paths, NOW, STARTED, &results, false).is_empty());
}

#[test]
fn a_restoration_record_is_a_finding_unless_the_night_ends_with_a_reboot() {
    let bench = Bench::new();
    confirmed(&bench, STARTED + 100, STARTED + 200);
    bench.write("var/lib/axiom/backup-services", "x");
    let results = [ok("backup"), ok("aio-backup")];
    let found = findings(&bench.paths, NOW, STARTED, &results, false);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(findings(&bench.paths, NOW, STARTED, &results, true).is_empty());
}

#[test]
fn a_backup_step_that_ended_well_without_a_confirmed_backup_is_a_finding() {
    let bench = Bench::new();
    // the local backup is from yesterday, the AIO backup too old
    confirmed(&bench, STARTED - 86_400, NOW - 30 * 3600);
    let results = [ok("backup"), ok("aio-backup")];
    let found = findings(&bench.paths, NOW, STARTED, &results, false);
    assert_eq!(
        texts(&found),
        [
            "The backup step ended well, but no backup of this night is confirmed.",
            "The AIO backup step ended well, but the last confirmed AIO backup is older than a day."
        ]
    );
}

#[test]
fn a_step_that_failed_or_was_postponed_is_not_asked_again() {
    // those steps have told on themselves (failed step, V-204 counter)
    let bench = Bench::new();
    confirmed(&bench, STARTED - 86_400, STARTED - 86_400);
    let failed = StepResult {
        status: 3,
        ..ok("backup")
    };
    let postponed = StepResult {
        postponed: 1,
        ..ok("aio-backup")
    };
    assert!(findings(&bench.paths, NOW, STARTED, &[failed, postponed], false).is_empty());
}
