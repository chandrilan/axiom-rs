//! The backup disk of the storage node.

use super::*;

#[test]
fn a_healthy_backup_disk_is_silent_and_leaves_a_dump() {
    let (b, _) = pi_with_disk();
    let results = pi_results(&b, NOW);
    for key in ["pi:smart", "pi:smart-format", "pi:smart-counters"] {
        assert!(find(&results, key).ok, "{key}");
    }
    let dump =
        std::fs::read_to_string(b.dir.path().join("var/lib/offsite-disk-check/last-dump")).unwrap();
    assert!(dump.contains("disk=mounted\n"), "{dump}");
}

#[test]
fn a_failed_smart_health_and_an_unknown_format_are_reported() {
    let (b, _) = pi_with_disk();
    let failed = crate::testing::json_fixture("pi", "smartctl-j-h-a-d-sat-dev-sda.txt")
        .replace("\"passed\": true", "\"passed\": false")
        .replace("\"passed\":true", "\"passed\":false");
    b.runner.route(
        "smartctl -j -H -A -d sat /dev/sda",
        crate::exec::Output::exited(0, &failed, ""),
    );
    assert!(detail(&pi_results(&b, NOW), "pi:smart").contains("FAILED"));
    let (b, _) = pi_with_disk();
    b.runner.route(
        "smartctl -j -H -A -d sat /dev/sda",
        crate::exec::Output::exited(0, "garbage", ""),
    );
    assert!(detail(&pi_results(&b, NOW), "pi:smart-format").contains("unknown format"));
}
