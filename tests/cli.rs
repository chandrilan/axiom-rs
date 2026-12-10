//! The real binary: usage, version and exit codes.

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
fn an_unknown_command_prints_usage_on_stderr_and_exits_with_2() {
    let out = axiom(&["no-such-command"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("Unknown command."), "{err}");
}
