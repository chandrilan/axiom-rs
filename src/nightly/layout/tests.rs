//! The layout is compared with recorded output (`tests/fixtures/nightly-layout`:
//! `<case>.facts` and `<case>.meta` are the input, `<case>.text` and
//! `<case>.html` what the layout builds from them; the compact footer of
//! V-099 was recorded on 2026-12-19).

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
fn every_recorded_case_is_built_exactly_as_recorded() {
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
        "aio_backup\tconfirmed\nbackup_archive\th-1 (9 archives)\nbackup_count\t9\n\
         backup_size\t24.00 GB|200.00 MB\n\
         backup_bytes\t24000000000|200000000\nbackup_duration\t100\n\
         backup_repository\taio-borg\naio_backup_stats\t1000000000000|500000000|755|1\n",
    );
    assert!(
        text.contains("Backup: 1.02 TB (700.00 MB new) · 14m 15s · 10 archives"),
        "{text}"
    );
    assert!(!text.contains("AIO ✔"), "{text}");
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
fn the_second_copy_is_one_phrase_in_the_footer_and_a_deviation_has_its_own_line() {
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
    assert!(build("ok|79200").contains("Copies: Offsite ✔ 22 h ago"));
    let late = build("late|180000");
    assert!(late.contains("\n\nOffsite: no pull for 50 h\n"), "{late}");
    assert!(!late.contains("Copies:"), "{late}");
    assert!(build("failed|7200").contains("Offsite: the last session failed 2 h ago"));
}

#[test]
fn the_steps_are_one_short_line_and_odd_summaries_stay_as_they_are() {
    let steps = |summary: &str| steps_line(summary);
    assert_eq!(
        steps("Nightly run took 12m 35s. backup: ok, 1m 40s; updates: FAILED (exit status 3), 1s; timeshift: WARNING (exit status 1), 2s").line,
        "Steps: backup 1m 40s · ✖ updates failed (exit 3) 1s · ⚠ timeshift warning (exit 1) 2s"
    );
    assert_eq!(
        steps("Nightly run: backup: ok, 1h 02m 05s").line,
        "Steps: backup 1h 02m 05s"
    );
    let noted = steps("Nightly run took 5s. backup: ok, 1s The Pi runs an older version.");
    assert_eq!(noted.line, "Steps: backup 1s");
    assert_eq!(noted.note.as_deref(), Some("The Pi runs an older version."));
    for odd in [
        "S3",
        "ok",
        "Nightly run took 5s.",
        "Nightly run took 5s. no steps here",
    ] {
        assert_eq!(steps(odd).line, odd);
    }
}

#[test]
fn a_changed_installed_version_is_shown_with_the_new_one_highlighted() {
    let facts = "installed_version\tSynapse|1.2.0|1.3.0\ninstalled_version\tImmich|2.0|2.0\n";
    let c = collect(facts).unwrap();
    assert_eq!(c.installed.len(), 1);
    assert_eq!(c.installed[0].2, "1.3.0");
}

#[test]
fn a_failed_update_step_with_aio_updates_does_not_claim_nothing_changed() {
    // 2026-12-20: ten containers updated by AIO, the report said they "may
    // not have been updated" (V-169).
    let built = compose(&Input {
        facts: "aio_update\tnextcloud-aio-apache|x\naio_update\tnextcloud-aio-nextcloud|x\nnextcloud_version\t32.0.1|32.0.2\n",
        outcome: Outcome::Failed,
        summary: "S",
        duration_text: "took 1s",
        failed_steps: 2,
        note: None,
        hostname: "",
        stamp: "2026-12-20 02:30",
    })
    .unwrap();
    assert!(
        !built.text.contains("may not have been updated"),
        "{}",
        built.text
    );
    assert!(
        built.text.contains("Containers · no summary (the update step failed; AIO updated its containers, see below)"),
        "{}",
        built.text
    );
    assert!(
        built.text.contains("Nextcloud 32.0.1 → 32.0.2"),
        "{}",
        built.text
    );
}

#[test]
fn aio_updates_name_the_versions_or_else_the_image_ids() {
    // V-173: the report must show what changed, not only that it changed.
    let built = compose(&Input {
        facts: "aio_update\tnextcloud-aio-apache|bbbbbbbbbbbb2222|1.2.0|1.3.0|aaaaaaaaaaaa\naio_update\tnextcloud-aio-redis|cccccccccccc3333||| dddddddddddd\naio_update\tnextcloud-aio-talk|x\n",
        outcome: Outcome::Ok,
        summary: "S",
        duration_text: "took 1s",
        failed_steps: 0,
        note: None,
        hostname: "",
        stamp: "2026-12-20 03:04",
    })
    .unwrap();
    assert!(
        built
            .text
            .contains("■ nextcloud-aio-apache · 1.2.0 → 1.3.0"),
        "{}",
        built.text
    );
    assert!(
        built
            .text
            .contains("■ nextcloud-aio-redis · image dddddddddddd → cccccccccccc"),
        "{}",
        built.text
    );
    assert!(
        built.text.contains("■ nextcloud-aio-talk updated"),
        "{}",
        built.text
    );
}

#[test]
fn recoveries_of_the_monitor_stand_in_one_line_and_apps_with_their_version() {
    let text = night(
        "monitor_recovered\thttp Immich (1 h 20 min), backup timeshift (11 h 0 min)\n\
         monitor_open\tcontainer x (since 10.12.)\nalerts_suppressed\tA failed (2 times)\n\
         app_update\tcalendar|5.0.1\napp_update\tdeck|garbled version\n",
    );
    assert!(
        text.contains("Still open: container x (since 10.12.)")
            && text.contains("Alerts not repeated: A failed (2 times)"),
        "{text}"
    );
    assert!(
        text.contains("Monitoring recovered since the last report: http Immich (1 h 20 min), backup timeshift (11 h 0 min)"),
        "{text}"
    );
    assert!(text.contains("(calendar 5.0.1, deck)"), "{text}");
}

#[test]
fn a_container_without_a_version_label_shows_the_build_dates() {
    let text = night(
        "container_counts\t5|3|0|0\n\
         container_update\tvalkey|valkey/valkey:alpine|aaaaaaaaaaaa|||2026-12-18|2026-12-20\n\
         container_update\tfresh|x/y:latest|bbbbbbbbbbbb|||2026-12-20|2026-12-20\n\
         container_update\tlabelled|x/z:latest|cccccccccccc|1.0|1.1|2026-12-01|2026-12-20\n",
    );
    assert!(
        text.contains("■ valkey · valkey/valkey:alpine · built 2026-12-18 → 2026-12-20"),
        "{text}"
    );
    assert!(
        text.contains("■ fresh · x/y:latest · built 2026-12-20"),
        "{text}"
    );
    assert!(
        text.contains("■ labelled · x/z:latest · 1.0 → 1.1"),
        "{text}"
    );
}

#[test]
fn the_report_names_why_the_docker_updates_were_postponed() {
    // V-172: not only "no summary" when the AIO gate stopped the update step.
    let built = compose(&Input {
        facts: "docker_postponed\tthe AIO backup is not confirmed\n",
        outcome: Outcome::Failed,
        summary: "S",
        duration_text: "took 1s",
        failed_steps: 1,
        note: None,
        hostname: "",
        stamp: "2026-12-21 02:30",
    })
    .unwrap();
    assert!(
        built
            .text
            .contains("Containers · Docker updates postponed: the AIO backup is not confirmed"),
        "{}",
        built.text
    );
    assert!(!built.text.contains("no report"), "{}", built.text);
}

#[test]
fn the_postponed_note_also_stands_beside_a_container_summary() {
    let built = compose(&Input {
        facts: "container_counts\t5|0|0|1\ndocker_postponed\tthe AIO repository is busy, backup skipped\n",
        outcome: Outcome::Ok,
        summary: "S",
        duration_text: "took 1s",
        failed_steps: 0,
        note: None,
        hostname: "",
        stamp: "2026-12-21 02:30",
    })
    .unwrap();
    assert!(built.text.contains("all 5 up to date"), "{}", built.text);
    assert!(
        built
            .text
            .contains("Docker updates postponed: the AIO repository is busy, backup skipped"),
        "{}",
        built.text
    );
}

#[test]
#[ignore = "rewrites the recorded cases; run by hand after a deliberate layout change"]
fn regenerate_the_recorded_cases() {
    let cases = fixture("cases.txt");
    for case in cases.lines() {
        let built = compose_case(case).unwrap();
        let dir = format!(
            "{}/tests/fixtures/nightly-layout",
            env!("CARGO_MANIFEST_DIR")
        );
        fs::write(format!("{dir}/{case}.text"), built.text).unwrap();
        fs::write(format!("{dir}/{case}.html"), built.html).unwrap();
    }
}

#[test]
fn the_container_number_counts_what_the_lines_list() {
    // One update of the night and two found from an unfinished night.
    let text = night(
        "container_counts\t30|1|0|1\n\
         container_update\tsignup-receiver|signup-receiver:local|a|||2026-12-19|2026-12-20\n\
         container_update\tsignup-writer|signup-writer:local|b|||2026-12-19|2026-12-20\n\
         container_update\tvaultwarden|ghcr.io/x/vaultwarden:alpine|c|1.37.5|1.38.0||\n",
    );
    assert!(text.contains("3 of 30 updated"), "{text}");
}

#[test]
fn an_empty_duration_is_left_out_of_the_last_line() {
    let text = compose(&Input {
        facts: "",
        outcome: Outcome::Reboot,
        summary: "x",
        duration_text: "",
        failed_steps: 0,
        note: None,
        hostname: "debian-server",
        stamp: "2026-12-21 01:37",
    })
    .unwrap()
    .text;
    assert!(text.ends_with("debian-server · 2026-12-21 01:37"), "{text}");
}

#[test]
fn the_report_names_the_project_and_reason_of_a_failed_pull() {
    // V-220, 2026-12-21: `pull: FAILED (exit status 1)` named no cause.
    let built = compose(&Input {
        facts: "pull_failed\tbeszel (unauthorized: authentication required)\n",
        outcome: Outcome::Failed,
        summary: "S",
        duration_text: "took 1s",
        failed_steps: 1,
        note: None,
        hostname: "",
        stamp: "2026-12-21 03:21",
    })
    .unwrap();
    assert!(
        built.text.contains(
            "Containers · pull failed: beszel (unauthorized: authentication required); no container was updated"
        ),
        "{}",
        built.text
    );
    assert!(!built.text.contains("no report"), "{}", built.text);
}

#[test]
fn a_partial_pull_stands_beside_the_container_summary() {
    // V-221: the other projects were updated.
    let built = compose(&Input {
        facts: "container_counts\t5|0|0|1\npull_failed\tbeszel (unauthorized: authentication required)\n",
        outcome: Outcome::Ok,
        summary: "S",
        duration_text: "took 1s",
        failed_steps: 0,
        note: None,
        hostname: "",
        stamp: "2026-12-21 03:21",
    })
    .unwrap();
    assert!(
        built.text.contains(
            "Not pulled, left as they were: beszel (unauthorized: authentication required)"
        ),
        "{}",
        built.text
    );
}
