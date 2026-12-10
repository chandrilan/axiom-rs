//! Command line handling. The binary calls [`run`]; everything else is
//! testable with a temporary root and in-memory output.

use crate::config::Config;
use crate::fsutil::OwnerCheck;
use crate::paths::Paths;
use crate::redact::Redactor;
use jiff::tz::TimeZone;
use std::io::Write;

/// The time as the commands see it: the current second and the zone for
/// dates in the output (local time in production, fixed in tests).
#[derive(Clone, Debug)]
pub struct Clock {
    /// Seconds since the Unix epoch.
    pub now: i64,
    pub zone: TimeZone,
}

impl Clock {
    /// The real clock and the system's time zone.
    #[must_use]
    pub fn system() -> Self {
        Self {
            now: jiff::Timestamp::now().as_second(),
            zone: TimeZone::system(),
        }
    }
}

const USAGE: &str = "\
Usage: axiom [--debug] COMMAND

Commands:
  config validate   Check the configuration files (syntax, rights, values)
  health [status]   Show the open health findings
  version           Show the installed version
  help              Show this help
";

/// Runs the command line `args` (without the program name) and returns the
/// process exit code: 0 success, 1 failure, 2 wrong usage, 3 configuration.
pub fn run(
    args: &[String],
    paths: &Paths,
    owner: OwnerCheck,
    clock: &Clock,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let mut words: Vec<&str> = args.iter().map(String::as_str).collect();
    // `--debug` must come first; it only affects diagnostics, which the
    // commands available so far do not produce.
    if words.first() == Some(&"--debug") {
        words.remove(0);
    }
    match words.as_slice() {
        [] | ["help" | "--help" | "-h"] => {
            let _ = write!(out, "{USAGE}");
            0
        }
        ["version" | "--version" | "-V"] => {
            let _ = writeln!(out, "axiom {}", crate::version());
            0
        }
        ["config", "validate"] => config_validate(paths, owner, out, err),
        ["health"] | ["health", "status"] => match crate::health::show(paths, &clock.zone, out) {
            Ok(()) => 0,
            Err(error) => {
                let _ = writeln!(err, "axiom: ERROR: {error}");
                1
            }
        },
        _ => {
            let _ = write!(err, "{USAGE}");
            let _ = writeln!(err, "axiom: ERROR: Unknown command.");
            2
        }
    }
}

fn config_validate(
    paths: &Paths,
    owner: OwnerCheck,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    match Config::load(paths, owner, &Redactor::new()) {
        Ok(config) => {
            for (_, key) in config.unknown_keys() {
                let _ = writeln!(
                    err,
                    "axiom: WARN: Unknown setting {key} is ignored; remove the line if it is obsolete."
                );
            }
            let _ = writeln!(out, "The configuration is valid.");
            0
        }
        Err(error) => {
            let _ = writeln!(err, "axiom: ERROR: {error}");
            error.exit_code()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_args(args: &[&str]) -> (u8, String, String) {
        let root = tempfile::tempdir().unwrap();
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(
            &args,
            &Paths::with_root(root.path()),
            OwnerCheck::Ignore,
            &Clock {
                now: 1_796_868_241,
                zone: TimeZone::UTC,
            },
            &mut out,
            &mut err,
        );
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    #[test]
    fn no_arguments_and_help_print_the_usage_on_stdout() {
        for args in [
            &[][..],
            &["help"],
            &["--help"],
            &["-h"],
            &["--debug", "help"],
        ] {
            let (code, out, err) = run_args(args);
            assert_eq!((code, err.as_str()), (0, ""), "{args:?}");
            assert!(out.starts_with("Usage: axiom"), "{args:?}");
        }
    }

    #[test]
    fn version_prints_name_and_version() {
        for args in [&["version"][..], &["--version"], &["-V"]] {
            let (code, out, _) = run_args(args);
            assert_eq!(code, 0);
            assert_eq!(out, format!("axiom {}\n", crate::version()));
        }
    }

    #[test]
    fn unknown_commands_and_extra_arguments_exit_with_2() {
        for args in [&["frobnicate"][..], &["version", "extra"], &["config"]] {
            let (code, out, err) = run_args(args);
            assert_eq!(code, 2, "{args:?}");
            assert_eq!(out, "");
            assert!(err.contains("Usage: axiom"));
            assert!(err.contains("Unknown command."));
        }
    }

    #[test]
    fn health_status_prints_the_hint_without_findings_and_the_findings_otherwise() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(root.path());
        let clock = Clock {
            now: 1_796_868_241,
            zone: TimeZone::UTC,
        };
        let go = |words: &[&str]| {
            let args: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = run(
                &args,
                &paths,
                OwnerCheck::Ignore,
                &clock,
                &mut out,
                &mut err,
            );
            (
                code,
                String::from_utf8(out).unwrap(),
                String::from_utf8(err).unwrap(),
            )
        };
        let (code, out, err) = go(&["health"]);
        assert_eq!((code, err.as_str()), (0, ""));
        assert!(out.starts_with("No open finding."), "{out}");
        std::fs::create_dir_all(paths.state_dir()).unwrap();
        std::fs::write(
            paths.health_state(),
            "raid:md127\tcritical\t1796868241\t1796868241\t2\tdegraded\n",
        )
        .unwrap();
        let (code, out, _) = go(&["health", "status"]);
        assert_eq!(code, 0);
        assert_eq!(
            out,
            "critical  raid:md127 (since 2026-12-10, seen 2 times)\n          degraded\n"
        );
    }

    #[test]
    fn config_validate_without_an_installation_exits_with_3() {
        let (code, _, err) = run_args(&["config", "validate"]);
        assert_eq!(code, 3);
        assert!(err.contains("axiom setup"));
    }
}
