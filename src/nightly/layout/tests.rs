//! The layout is compared with recorded output of the Bash version
//! (`tests/fixtures/nightly-layout`: `<case>.facts` and `<case>.meta` are
//! the input, `<case>.text` and `<case>.html` what Bash built from them).

use super::*;
use std::fs;

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/nightly-layout/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn compose_case(case: &str) -> Result<Message, LayoutError> {
    let facts = fixture(&format!("{case}.facts"));
    let meta = fixture(&format!("{case}.meta"));
    let lines: Vec<&str> = meta.lines().collect();
    let outcome = match lines[0] {
        "ok" => Outcome::Ok,
        "warning" => Outcome::Warning,
        "failed" => Outcome::Failed,
        "reboot" => Outcome::Reboot,
        other => panic!("unknown outcome {other}"),
    };
    let note = lines.get(4).copied().filter(|n| !n.is_empty());
    compose(&Input {
        facts: &facts,
        outcome,
        summary: lines[1],
        duration_text: lines[2],
        failed_steps: lines[3].parse().unwrap(),
        note,
        hostname: "debian-server",
        stamp: "2026-12-10 03:04",
    })
}

#[test]
fn every_recorded_case_is_built_exactly_like_bash() {
    let cases = fixture("cases.txt");
    let names: Vec<&str> = cases.lines().collect();
    assert!(names.len() >= 14, "{names:?}");
    for case in names {
        let built = compose_case(case).unwrap();
        assert_eq!(built.text, fixture(&format!("{case}.text")), "{case}: text");
        assert_eq!(built.html, fixture(&format!("{case}.html")), "{case}: html");
    }
}

#[test]
fn durations_are_written_like_bash() {
    for (seconds, text) in [
        (0, "0s"),
        (59, "59s"),
        (60, "1m 00s"),
        (755, "12m 35s"),
        (3599, "59m 59s"),
        (3600, "1h 00m 00s"),
        (3725, "1h 02m 05s"),
        (90_000, "25h 00m 00s"),
    ] {
        assert_eq!(format_duration(seconds), text);
    }
}

#[test]
fn a_malformed_container_count_is_a_layout_error_not_a_panic() {
    let error = compose(&Input {
        facts: "container_counts\t12|x|0|0\n",
        outcome: Outcome::Ok,
        summary: "S",
        duration_text: "took 1s",
        failed_steps: 0,
        note: None,
        hostname: "h",
        stamp: "2026-12-10 03:04",
    })
    .unwrap_err();
    assert!(error.0.contains("'x' is not a number"), "{error:?}");
}

#[test]
fn changed_containers_without_a_summary_are_never_called_no_report() {
    let built = compose(&Input {
        facts: "container_update\tsearxng|searxng/searxng:latest|abc123||\n",
        outcome: Outcome::Failed,
        summary: "S",
        duration_text: "took 1s",
        failed_steps: 1,
        note: None,
        hostname: "",
        stamp: "2026-12-10 03:04",
    })
    .unwrap();
    assert!(
        built.text.contains(
            "Containers · changed (no summary reported)\n■ searxng · searxng/searxng:latest"
        ),
        "{}",
        built.text
    );
    assert!(!built.text.contains("no report"), "{}", built.text);
}

#[test]
fn a_count_line_with_the_wrong_number_of_fields_counts_as_no_report() {
    let built = compose(&Input {
        facts: "container_counts\t12|1|0\n",
        outcome: Outcome::Ok,
        summary: "S",
        duration_text: "took 1s",
        failed_steps: 0,
        note: None,
        hostname: "",
        stamp: "2026-12-10 03:04",
    })
    .unwrap();
    assert!(
        built.text.contains("Containers · no report"),
        "{}",
        built.text
    );
    // Without a host name the last line starts with the stamp.
    assert!(
        built.text.ends_with("\n2026-12-10 03:04 · took 1s"),
        "{}",
        built.text
    );
}

#[test]
fn only_a_real_version_counts() {
    for good in ["35.0.3", "1", "6.9.0+dfsg-1~deb13u1"] {
        assert!(is_version(good), "{good}");
    }
    for bad in ["", "unknown", "v1", ".1", &format!("1{}", "0".repeat(41))] {
        assert!(!is_version(bad), "{bad}");
    }
}

fn night(facts: &str) -> String {
    compose(&Input {
        facts,
        outcome: Outcome::Ok,
        summary: "7 steps ok",
        duration_text: "20m 00s",
        failed_steps: 0,
        note: None,
        hostname: "debian-server",
        stamp: "2026-12-17 03:04",
    })
    .unwrap()
    .text
}

#[test]
fn the_borg_line_adds_up_the_archives_of_axiom_and_aio() {
    let text = night(
        "aio_backup\tconfirmed\nbackup_archive\th-1\nbackup_size\t24.00 GB|200.00 MB\n\
         backup_bytes\t24000000000|200000000\nbackup_duration\t100\n\
         backup_repository\taio-borg\naio_backup_stats\t1000000000000|500000000|755|1\n",
    );
    assert!(
        text.contains("Borg backup (aio-borg): 1.02 TB (700.00 MB new) · 14m 15s · 2 archives"),
        "{text}"
    );
}

#[test]
fn a_missing_aio_statistic_is_said_and_not_counted_as_zero() {
    let text = night(
        "aio_backup\tconfirmed\nbackup_archive\th-1\nbackup_size\t24.00 GB|200.00 MB\n\
         backup_bytes\t24000000000|200000000\nbackup_duration\t100\n\
         backup_repository\taio-borg\n",
    );
    assert!(
        text.contains("24.00 GB (200.00 MB new) · 1m 40s · without the AIO archive"),
        "{text}"
    );
}

#[test]
fn the_state_of_the_second_copy_is_one_phrase_in_the_backup_line() {
    let base = fixture("apt_one.facts");
    let build = |state: &str| {
        compose(&Input {
            facts: &format!("{base}offsite_state\t{state}\n"),
            outcome: Outcome::Ok,
            summary: "ok",
            duration_text: "1 min",
            failed_steps: 0,
            note: None,
            hostname: "srv",
            stamp: "2026-12-10 03:04",
        })
        .unwrap()
        .text
    };
    assert!(build("ok|79200").contains("Offsite ✔ (pull served 22 h ago)"));
    assert!(build("late|180000").contains("Offsite ⚠ no pull for 50 h"));
    assert!(build("failed|7200").contains("Offsite ✖ last session failed 2 h ago"));
}
