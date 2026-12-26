//! V-406: everything that reads foreign text (program output, logs,
//! configuration, state, web requests) takes any input without a panic; the
//! program is built with `panic = "abort"`. A few hundred cases here, many
//! more in the weekly workflow (`PROPTEST_CASES`).

use proptest::prelude::*;

/// Any text, and lines made of the pieces that the parsers look for, so that
/// they get past their first check.
fn foreign() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        Just(" "),
        Just("\n"),
        Just("\t"),
        Just(":"),
        Just("="),
        Just("["),
        Just("]"),
        Just("{"),
        Just("}"),
        Just("\""),
        Just("/"),
        Just("-"),
        Just("."),
        Just("%"),
        Just("0"),
        Just("7"),
        Just("999999999999999999999"),
        Just("Inst "),
        Just("Label: "),
        Just("devid "),
        Just("every "),
        Just("day "),
        Just("HTTP/1.1"),
        Just("error"),
        Just("ä€\u{1f980}"),
        Just("\u{0}"),
    ];
    prop_oneof![
        any::<String>(),
        proptest::collection::vec(piece, 0..40).prop_map(|p| p.concat()),
    ]
}

macro_rules! never_panics {
    ($($name:ident: |$text:ident| $call:expr;)+) => {
        proptest! {$(
            #[test]
            fn $name($text in foreign()) {
                let $text = $text.as_str();
                let _ = $call;
            }
        )+}
    };
}

never_panics! {
    failed_units: |t| crate::failedunits::parse(t);
    pending_apps: |t| crate::apps::parse_pending(t);
    key_value: |t| (crate::kv::pairs(t).count(), crate::kv::number(t, "a"));
    timeshift_pauses: |t| crate::timeshift::parse_pauses(t);
    timeshift_list: |t| crate::timeshift::parse_list(t);
    release: |t| crate::selfupdate::parse_release(t, "x86_64");
    smartctl: |t| crate::smartctl::parse(t);
    docker_ps: |t| crate::dockerps::parse(t);
    schedule: |t| crate::schedule::parse(t);
    btrfs_devices: |t| crate::btrfs::devices(t);
    btrfs_errors: |t| crate::btrfs::device_errors(t);
    df_output: |t| crate::nightly::measure::parse_df(t);
    config_table: |t| crate::config::parse::table(t);
    tick_config: |t| crate::tick::conf::Config::parse(t);
    stacks: |t| crate::web::stacks::parse(t);
    network: |t| crate::web::place::network(t);
    place: |t| crate::web::place::Places::parse(t);
    disk_smart: |t| crate::pi::disk::parse_smart(t);
    ports: |t| crate::pi::ports::list(t);
    snapshot_name: |t| crate::pi::pull::parse_name(t);
    scrub: |t| crate::pi::scrub::Status::parse(t);
    apt_simulation: |t| crate::updates::apt::parse_simulation(t);
    needrestart: |t| crate::updates::apt::parse_needrestart(t);
    log_findings: |t| crate::monitor::checks::logs::findings(t, &[]);
    version: |t| crate::versions::parse::parse(t, None);
    diagnose_redaction: |t| crate::record::redact_evidence(t);
    plain_numbers: |t| (crate::plain::positive(t, 20), crate::plain::split_last(t));
}
