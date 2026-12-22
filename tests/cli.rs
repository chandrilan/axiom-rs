//! The real binary: usage, version and exit codes.

#![allow(unknown_lints, clippy::assert_is_empty)]
use std::process::Command;

fn axiom(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_axiom"))
        .args(args)
        .output()
        .expect("the axiom binary runs")
}

#[test]
fn version_prints_name_and_version() {
    let out = axiom(&["--version"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("axiom {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn help_goes_to_stdout_with_exit_0() {
    let out = axiom(&["help"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("Usage: axiom"));
    assert!(out.stderr.is_empty());
}

#[test]
fn an_unknown_command_names_the_word_on_stderr_and_exits_with_2() {
    let out = axiom(&["no-such-command"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("Unknown command 'no-such-command'."), "{err}");
}

#[test]
fn the_tick_takes_only_a_dry_run_flag() {
    let out = axiom(&["tick", "--bogus"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "axiom: tick is for the systemd timer and takes only --dry-run; try \"axiom schedule check\".\n"
    );
}

#[test]
fn the_help_lists_the_night_the_tick_and_the_recovery() {
    let out = axiom(&["help", "--all"]);
    let text = String::from_utf8_lossy(&out.stdout);
    for command in [
        "  nightly ",
        "  tick ",
        "  schedule ",
        "  boot recover ",
        "  status ",
    ] {
        assert!(text.contains(command), "{command}: {text}");
    }
}

#[test]
fn the_new_commands_are_listed_in_the_help() {
    for (command, line) in [
        ("status", "status --state [--json]"),
        ("status", "status --json"),
        ("storage", "storage scrub --dry-run"),
        ("disk-check", "disk-check --boot"),
    ] {
        let out = axiom(&["help", command]);
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains(line),
            "{line} missing in the help of {command}"
        );
    }
}

#[test]
fn storage_without_root_or_configuration_gives_a_hint_and_fails() {
    // Not root: exit 2. Root without a configuration: exit 3.
    let out = axiom(&["storage", "pull"]);
    assert!(matches!(out.status.code(), Some(2 | 3)), "{:?}", out.status);
    assert!(!out.stderr.is_empty());
}

#[test]
fn the_jokes_never_appear_when_the_output_is_not_a_terminal() {
    // Here stdout and stderr are pipes: the hidden commands are unknown
    // commands and the version is the single plain line.
    for word in ["crab", "hausmeister", "nap"] {
        let out = axiom(&[word]);
        assert_eq!(out.status.code(), Some(2), "{word}");
        assert!(out.stdout.is_empty(), "{word}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(&format!("Unknown command '{word}'.")), "{err}");
        assert!(!err.contains("server keeps"), "{err}");
    }
    let out = axiom(&["frobnicate"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        err.lines().last(),
        Some("axiom: ERROR: Unknown command 'frobnicate'. 'axiom help' lists the commands."),
        "{err}"
    );
    let out = axiom(&["--version"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout).lines().count(), 1);
}
