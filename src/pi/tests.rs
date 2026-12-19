use super::*;

#[test]
fn spans_use_the_two_largest_units() {
    assert_eq!(span(45), "45 s");
    assert_eq!(span(125), "2 min 5 s");
    assert_eq!(span(3 * 3600 + 120), "3 h 2 min");
    assert_eq!(span(2 * 86_400 + 5 * 3600 + 99), "2 d 5 h");
    assert_eq!(span(-3), "0 s");
}

#[test]
fn sizes_are_shown_like_numfmt() {
    assert_eq!(iec(512), "512B");
    assert_eq!(iec(1024), "1.0KB");
    assert_eq!(iec(1_572_864), "1.5MB");
    assert_eq!(iec(913 * 1024 * 1024 * 1024), "913GB");
}

#[test]
fn the_environment_file_must_be_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("offsite-backup.env");
    std::fs::write(
        &file,
        "# c\nSHOUTRRR_URL=\"matrix://x\"\nexport OTHER='1'\n",
    )
    .unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        read_env(&file, "pull", false).unwrap_err(),
        format!(
            "offsite-pull: {} must not be accessible by group or others (use mode 0600).",
            file.display()
        )
    );
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let env = read_env(&file, "pull", false).unwrap();
    assert_eq!(env["SHOUTRRR_URL"], "matrix://x");
    assert_eq!(env["OTHER"], "1");
    assert!(read_env(&dir.path().join("none"), "scrub", false).is_err());
}

#[test]
fn evidence_prunes_the_oldest_by_time_and_never_the_new_file() {
    use std::cell::Cell;
    let dir = tempfile::tempdir().unwrap();
    let runner = crate::exec::FakeRunner::new();
    let now = Cell::new(1_800_000_000_i64);
    let clock = || now.get();
    let sleep = |_: Duration| {};
    let send = |_: &str| true;
    let say = |_: &str| {};
    let pi = Pi {
        mount: crate::pi::MOUNT,
        root: dir.path().to_path_buf(),
        runner: &runner,
        zone: jiff::tz::TimeZone::UTC,
        clock: &clock,
        sleep: &sleep,
        link: crate::pi::Link::default(),
        send: &send,
        say: &say,
    };
    // Ten "retention" files, then a "pull" file one minute later: the label
    // "pull" sorts before "retention", but the oldest file is a retention one.
    for _ in 0..10 {
        now.set(now.get() + 1);
        pi.keep_evidence("/var/lib/axiom", "retention", "r")
            .unwrap();
    }
    now.set(now.get() + 60);
    let fresh = pi.keep_evidence("/var/lib/axiom", "pull", "p").unwrap();
    assert!(fresh.exists(), "the file just written must survive");
    let folder = pi.at("/var/lib/axiom").join("evidence");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 10);
    // Two files of one label in the same second do not overwrite each other.
    let a = pi.keep_evidence("/var/lib/axiom", "pull", "one").unwrap();
    let b = pi.keep_evidence("/var/lib/axiom", "pull", "two").unwrap();
    assert_ne!(a, b);
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "one");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "two");
}

#[test]
fn the_link_defaults_hold_and_the_settings_are_checked() {
    use crate::config::{Config, Value as V};
    let none = Config::with_values(vec![]);
    assert_eq!(Link::from_config(&none).unwrap(), Link::default());
    assert_eq!(Link::default().limit, 20 * 3600);

    let set = Config::with_values(vec![
        ("OFFSITE_TARGET", V::Text("puller@example.org".into())),
        ("OFFSITE_PORT", V::Text("22".into())),
        ("PULL_LIMIT_HOURS", V::Integer(5)),
        ("PULL_IDLE_MINUTES", V::Integer(10)),
        ("PULL_KEEP_DAILY", V::Integer(14)),
    ]);
    let link = Link::from_config(&set).unwrap();
    assert_eq!(
        (
            link.target.as_str(),
            link.port.as_str(),
            link.limit,
            link.idle.as_str()
        ),
        ("puller@example.org", "22", 5 * 3600, "600")
    );
    assert_eq!((link.keep.daily, link.keep.weekly), (14, 4));

    for (key, value) in [
        ("OFFSITE_TARGET", V::Text("-oProxyCommand=x".into())),
        ("OFFSITE_TARGET", V::Text("a b".into())),
        ("OFFSITE_PORT", V::Text("http".into())),
        ("PULL_LIMIT_HOURS", V::Integer(0)),
        ("PULL_IDLE_MINUTES", V::Integer(61)),
    ] {
        let bad = Config::with_values(vec![(key, value)]);
        assert!(Link::from_config(&bad).is_err(), "{key}");
    }
}
