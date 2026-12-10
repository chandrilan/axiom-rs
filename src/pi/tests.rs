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
