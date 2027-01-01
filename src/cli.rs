//! Command line handling. The binary calls [`run`]; everything else is
//! testable with a temporary root and in-memory output.

use crate::fsutil::OwnerCheck;
use crate::paths::Paths;
use jiff::tz::TimeZone;
use std::io::Write;

mod completion;
mod dispatch;
mod help;
mod jobs;
mod ops;

use dispatch::{dispatch, require_root};
use jobs::{error_text, needs_alert};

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

/// Runs the command line `args` (without the program name) and returns the
/// process exit code: 0 success, 1 failure, 2 wrong usage, 3 configuration,
/// 75 another run is active (0 for a job of the tick, V-310).
///
/// Safety net (V-116): a job that runs unattended and fails without having
/// sent any alert gets one here, so that no failure passes unnoticed.
pub fn run(
    args: &[String],
    paths: &Paths,
    owner: OwnerCheck,
    clock: &Clock,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let alerts_before = crate::notify::reports_made();
    let received_before = crate::notify::reports_received();
    let mut tee = Tee {
        inner: err,
        seen: Vec::new(),
    };
    // By hand and not open before: refused as busy it leaves nothing behind.
    let mut opened = None;
    let code = if let Some((job, reason)) = waits(args, paths, owner) {
        let _ = writeln!(out, "{job}: not now, {reason}.");
        0
    } else {
        if owner == OwnerCheck::Root
            && let Some(job) = going_on(args)
        {
            if std::env::var_os("AXIOM_TICK_JOB").is_none()
                && crate::defer::pending(paths, &job).is_none()
            {
                opened = Some(job.clone());
            }
            crate::defer::begin(paths, &job, clock.now);
        }
        dispatch(args, paths, owner, clock, out, &mut tee)
    };
    let mut told = crate::notify::reports_received() > received_before;
    let scheduled = std::env::var_os("AXIOM_TICK_JOB");
    let in_vain = |seen: &[u8]| {
        let told = crate::notify::reports_made() > alerts_before;
        ops::cockpit_failure(paths, owner, clock, code, seen, told);
    };
    if code == crate::error::BUSY {
        in_vain(&tee.seen);
        // V-310: the run that holds the lock does the work. No result, no
        // alert; the last result of the job stays.
        if owner == OwnerCheck::Root
            && let Some(job) = &scheduled
        {
            settle_busy(paths, &job.to_string_lossy());
        } else if let Some(job) = &opened {
            crate::defer::clear(paths, job);
        }
        return if scheduled.is_some() { 0 } else { code };
    }
    let seen = String::from_utf8_lossy(&tee.seen).into_owned();
    let reason = (code != 0)
        .then(|| error_text(&seen).or_else(crate::log::last_error))
        .flatten();
    // V-315: a job that started while the file was being edited is no failed
    // job. Exit 3 has other reasons as well (a missing tool), so ask the file.
    let bad_config = code == 3
        && scheduled.is_some()
        && crate::config::Config::load(paths, owner, &crate::redact::Redactor::new()).is_err();
    if code != 0 && !bad_config && owner == OwnerCheck::Root {
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        let unattended = std::env::var_os("SUDO_USER").is_none()
            && !std::io::IsTerminal::is_terminal(&std::io::stdin())
            && std::env::var_os("AXIOM_NIGHTLY_RUN_ID").is_none();
        if needs_alert(
            &words,
            unattended,
            alerts_before,
            crate::notify::reports_made(),
        ) {
            told = ops::unreported_failure(
                paths,
                owner,
                clock,
                &words.join(" "),
                code,
                reason.as_deref(),
            );
        }
    }
    in_vain(&tee.seen);
    if owner == OwnerCheck::Root && !args.iter().any(|a| a == "--dry-run") {
        // A run by hand of what leaves its note also closes it.
        if scheduled.is_none()
            && let Some(job) = going_on(args)
        {
            crate::defer::end(paths, &job);
        }
        if let Some(job) = scheduled {
            let job = job.to_string_lossy();
            if bad_config {
                // V-316: the tick starts it again once the file is valid.
                let _ = crate::defer::mark(paths, &job, Some(&job), clock.now);
            } else {
                settle_deferral(paths, args, &job);
            }
            // A deferred run has no result yet.
            if code != 0 || crate::defer::pending(paths, &job).is_none() {
                let end = crate::jobresult::End {
                    code,
                    told,
                    bad_config,
                    reason: reason.as_deref(),
                };
                crate::jobresult::record(paths, &job, end, clock.now);
            }
        } else if code == 0 && std::env::var_os("AXIOM_NIGHTLY_RUN_ID").is_none() {
            for job in repaired_jobs(args, paths, clock.now) {
                crate::jobresult::clear_failure(paths, &job, clock.now);
            }
        }
    }
    code
}

/// V-743: a job whose declared rule says to wait does not even start.
fn waits(args: &[String], paths: &Paths, owner: OwnerCheck) -> Option<(String, String)> {
    if owner != OwnerCheck::Root || args.iter().any(|a| a == "--dry-run") {
        return None;
    }
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|w| *w != "--debug")
        .collect();
    crate::defer::gate_command(paths, &words)
}

/// The job of this run, if a restart in its middle starts it anew (V-751):
/// the one the tick started it for, or a defragmentation or scrub by hand.
fn going_on(args: &[String]) -> Option<String> {
    if args.iter().any(|a| a == "--dry-run") {
        return None;
    }
    let tick = std::env::var("AXIOM_TICK_JOB").ok();
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|w| *w != "--debug")
        .collect();
    let job = match (tick, words.as_slice()) {
        (Some(job), _) => job,
        (None, ["storage", "defrag"]) => "storage-defrag".to_owned(),
        (None, ["storage", "scrub"]) => "storage-scrub".to_owned(),
        _ => return None,
    };
    crate::defer::goes_on(&job).then_some(job)
}

/// The process of a scheduled job ended. An own script keeps its note
/// itself.
fn settle_deferral(paths: &Paths, args: &[String], job: &str) {
    if args.first().is_some_and(|word| word == "script") {
    } else if crate::defer::goes_on(job) {
        crate::defer::end(paths, job);
    } else {
        crate::defer::clear(paths, job);
    }
}

/// Another run holds the lock and does the work. What may only wait for it
/// (tidy beside a defragmentation, apt) stays noted; a second scrub or check
/// right after the first would be one too many.
fn settle_busy(paths: &Paths, job: &str) {
    if matches!(job, "storage-defrag" | "storage-tidy" | "storage-apt") {
        let _ = crate::defer::mark(paths, job, Some(job), 0);
    } else {
        crate::defer::clear(paths, job);
    }
}

/// The jobs whose command was just run by hand and succeeded (V-223).
fn repaired_jobs(args: &[String], paths: &Paths, started: i64) -> Vec<String> {
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|w| *w != "--debug")
        .collect();
    let mut names: Vec<String> = crate::tick::conf::Config::load(paths)
        .jobs
        .into_iter()
        .filter(|job| job.command == words)
        .map(|job| job.name)
        .collect();
    // V-514: the first tick after a boot runs it too, under a name that is
    // no schedule entry.
    if words == ["boot", "recover"] {
        names.push("boot-recovery".to_owned());
    }
    // "Not started." at the question of the night is a success as well, but
    // no night ran.
    names.retain(|name| {
        name != "nightly"
            || crate::nightly::state::read(paths)
                .and_then(|last| last.finished_at)
                .is_some_and(|at| at >= started)
    });
    names
}

/// How much of the end of the error output is kept at least.
const SEEN_MAX: usize = 16_384;

/// Copies what is written to the error output, so that the safety net can
/// quote the message.
struct Tee<'a> {
    inner: &'a mut dyn Write,
    seen: Vec<u8>,
}

impl Write for Tee<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        // The end counts: the error is the last thing a command says.
        self.seen.extend_from_slice(buf);
        if self.seen.len() > 2 * SEEN_MAX {
            self.seen.drain(..self.seen.len() - SEEN_MAX);
        }
        self.inner.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::dispatch::*;
    use super::*;

    #[test]
    fn a_job_that_put_itself_off_keeps_its_note_and_one_that_ran_does_not() {
        // V-739, V-751.
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(dir.path());
        let args = ["updates".to_owned(), "run".to_owned()];
        crate::defer::begin(&paths, "storage-apt", 100);
        assert!(!crate::defer::mark(
            &paths,
            "storage-apt",
            Some("storage-apt"),
            200
        ));
        settle_deferral(&paths, &args, "storage-apt");
        assert_eq!(crate::defer::pending(&paths, "storage-apt"), Some(100));
        // Deferred once, it ran at last: the note is gone.
        crate::defer::begin(&paths, "storage-apt", 300);
        settle_deferral(&paths, &args, "storage-apt");
        assert_eq!(crate::defer::pending(&paths, "storage-apt"), None);
    }

    #[test]
    fn debug_never_changes_which_command_runs() {
        // V-246: `--debug storage pull` ran the disk check, and
        // `--debug status --json` answered with text.
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(dir.path());
        let put = |name: &str, text: &str| {
            let file = paths.config_dir().join(name);
            std::fs::create_dir_all(paths.config_dir()).unwrap();
            std::fs::write(&file, text).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        };
        put(
            "config.toml",
            "CONFIG_VERSION = 1\nROLES = [\"service-node\", \"storage-node\"]\nHOSTNAME = \"h\"\nMATRIX_URL = \"https://127.0.0.1:1\"\nMATRIX_ROOM_INFO = \"!a:b\"\nMATRIX_ROOM_ALERT = \"!a:b\"\nEMAIL_ADDRESS = \"a@b.de\"\nBORG_REPO = \"/none/borg\"\nSTORAGE_MOUNT = \"/none/disk\"\n",
        );
        put(
            "secrets.toml",
            "MATRIX_TOKEN = \"token-123\"\nBORG_PASSPHRASE = \"passphrase-1\"\n",
        );
        let run = |words: &[&str]| {
            let args: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
            let clock = Clock {
                now: 1_796_000_000,
                zone: jiff::tz::TimeZone::UTC,
            };
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = dispatch(
                &args,
                &paths,
                OwnerCheck::Ignore,
                &clock,
                &mut out,
                &mut err,
            );
            (code, String::from_utf8_lossy(&out).into_owned())
        };
        for words in [
            &["status", "--json"][..],
            &["status", "--state", "--json"],
            &["storage", "pull", "--dry-run"],
            &["disk-check", "--boot"],
        ] {
            let plain = run(words);
            let debug = run(&[&["--debug"], words].concat());
            assert_eq!(plain.0, debug.0, "{words:?}");
            assert_eq!(
                plain.1.starts_with('{'),
                debug.1.starts_with('{'),
                "{words:?}"
            );
        }
    }

    #[test]
    fn the_safety_net_alerts_only_for_unattended_silent_job_failures() {
        let job = ["backup", "run"];
        assert!(needs_alert(&job, true, 0, 0), "a silent unattended failure");
        assert!(!needs_alert(&job, true, 0, 1), "it already sent an alert");
        assert!(!needs_alert(&job, false, 0, 0), "a person sees the error");
        assert!(!needs_alert(&["backup", "run", "--dry-run"], true, 0, 0));
        assert!(!needs_alert(&["status"], true, 0, 0), "not a job");
        assert!(!needs_alert(&["snapshot", "list"], true, 0, 0));
        assert!(!needs_alert(&["help"], true, 0, 0));
        for words in [
            vec!["nightly"],
            vec!["storage", "pull"],
            vec!["disk-check", "--boot"],
            vec!["monitor", "run"],
            vec!["updates", "run"],
            vec!["backup", "check"],
        ] {
            assert!(needs_alert(&words, true, 3, 3), "{words:?}");
        }
    }

    #[test]
    fn a_successful_run_by_hand_names_the_job_it_repairs() {
        // V-223: the night of 2026-12-21 failed at 03:00, later runs by hand
        // were fine, and the failure stayed open until the next night.
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(root.path());
        std::fs::create_dir_all(paths.state_dir()).unwrap();
        let job = |words: &[&str]| {
            let args: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
            repaired_jobs(&args, &paths, 1000)
        };
        assert_eq!(job(&["backup", "check"]), ["borg-check"]);
        assert_eq!(job(&["--debug", "backup", "check"]), ["borg-check"]);
        assert_eq!(job(&["backup", "check", "--quick"]), [""; 0]);
        assert_eq!(job(&["status"]), [""; 0]);
        assert_eq!(
            job(&["nightly"]),
            [""; 0],
            "the question was answered with no"
        );
        crate::nightly::state::write(&paths, 900, "ok", 5, "x").unwrap();
        assert_eq!(job(&["nightly"]), [""; 0], "an older night");
        crate::nightly::state::write(&paths, 1500, "ok", 5, "x").unwrap();
        assert_eq!(job(&["nightly"]), ["nightly"]);
        // V-514
        assert!(job(&["boot", "recover"]).contains(&"boot-recovery".to_owned()));
    }

    #[test]
    fn the_schedule_can_be_shown_as_json() {
        let (code, out, err) = run_args_with(
            &["schedule", "show", "--json"],
            "ROLES = [\"service-node\"]\n",
        );
        assert_eq!(code, 0, "{err}");
        assert!(
            out.trim_start().starts_with('{') || out.trim_start().starts_with('['),
            "{out}"
        );
        assert!(out.contains("nightly"), "{out}");
    }

    #[test]
    fn the_state_and_log_directories_must_be_real_private_directories() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(root.path());
        let check = || ops::check_private_dirs(&paths).map_err(|e| e.message().to_owned());
        assert!(check().unwrap_err().contains("is missing"));
        for dir in [paths.state_dir(), paths.log_dir()] {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        assert_eq!(check(), Ok(()));
        std::fs::set_permissions(paths.log_dir(), std::fs::Permissions::from_mode(0o750)).unwrap();
        assert!(check().unwrap_err().contains("must not be accessible"));
        std::fs::remove_dir(paths.log_dir()).unwrap();
        symlink(paths.state_dir(), paths.log_dir()).unwrap();
        assert!(check().unwrap_err().contains("must not be a symlink"));
    }

    fn run_args(args: &[&str]) -> (u8, String, String) {
        run_args_with(args, "")
    }

    /// The same with the text of `config.toml` (the roles are in it).
    fn run_args_with(args: &[&str], config: &str) -> (u8, String, String) {
        let root = tempfile::tempdir().unwrap();
        if !config.is_empty() {
            let dir = root.path().join("etc/axiom");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("config.toml"), config).unwrap();
        }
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
    fn the_overview_is_readable_and_the_details_come_per_command() {
        let (_, out, _) = run_args(&["help"]);
        assert!(out.lines().all(|l| l.len() <= 80), "{out}");
        assert!(!out.contains("tick"), "internal commands stay hidden");
        let (_, all, _) = run_args(&["help", "--all"]);
        assert!(all.contains("tick") && all.contains("offsite serve"));
        let (code, text, _) = run_args(&["help", "monitor"]);
        assert_eq!(code, 0);
        assert!(text.contains("monitor hold [MINUTES]") && !text.contains("backup run"));
        let (code, _, err) = run_args(&["help", "nope"]);
        assert_eq!(code, 2);
        assert!(err.contains("Unknown command 'nope'"));
    }

    #[test]
    fn every_command_of_the_table_is_listed_and_has_help() {
        let (_, all, _) = run_args(&["help", "--all"]);
        assert!(all.lines().all(|l| l.len() <= 80), "{all}");
        for command in help::COMMANDS {
            assert!(
                all.contains(&format!("\n  {}", command.name)),
                "{}",
                command.name
            );
            let (code, page, err) = run_args(&[command.name, "--help"]);
            assert_eq!((code, err.as_str()), (0, ""), "{}", command.name);
            assert!(page.lines().all(|l| l.len() <= 80), "{page}");
        }
    }

    #[test]
    fn a_command_of_the_other_machine_says_so_and_the_help_follows_the_role() {
        let storage = "ROLES = [\"storage-node\"]\n";
        let (code, _, err) = run_args_with(&["snapshot", "list"], storage);
        assert_eq!(code, 2);
        assert!(
            err.contains("storage-node") && err.contains("does not exist"),
            "{err}"
        );
        let (code, _, err) = run_args_with(&["backup", "run"], storage);
        assert_eq!(code, 2, "{err}");
        let (_, out, _) = run_args_with(&["help"], storage);
        assert!(
            out.contains("storage") && !out.contains("snapshot list"),
            "{out}"
        );
        let (_, all, _) = run_args_with(&["help", "--all"], storage);
        assert!(all.contains("snapshot") && all.contains("backup check"));
    }

    #[test]
    fn debug_never_changes_what_a_command_of_the_help_does() {
        // V-251: these three act without any installation; all others stop at
        // the missing configuration or only show something.
        let acting = ["setup", "self-update", "diagnose"];
        for command in help::COMMANDS {
            if acting.contains(&command.name) {
                continue;
            }
            let plain = run_args(&[command.name]);
            let debug = run_args(&["--debug", command.name]);
            assert_eq!(
                plain.0, debug.0,
                "{}: {} {}",
                command.name, plain.2, debug.2
            );
        }
    }

    #[test]
    fn the_pi_updates_apt_alone_under_the_same_name() {
        let storage = "ROLES = [\"storage-node\"]\n";
        for words in [&["updates", "history"][..], &["updates", "pull"]] {
            let (code, _, err) = run_args_with(words, storage);
            assert_eq!(code, 2, "{words:?}: {err}");
            assert!(
                err.contains("'updates run' and 'updates simulate'"),
                "{err}"
            );
        }
        let (code, _, err) = run_args_with(&["updates", "run", "--only", "containers"], storage);
        assert_eq!(code, 2);
        assert!(err.contains("no containers"), "{err}");
    }

    #[test]
    fn every_command_named_in_a_message_exists() {
        // Messages tell the operator what to type; after V-255 three of them
        // named commands that were gone.
        fn sources(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    sources(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs")
                    && !path.ends_with("tests.rs")
                    && !path.ends_with("cli.rs")
                    && !path.ends_with("egg.rs")
                {
                    found.push(path);
                }
            }
        }
        let mut files = Vec::new();
        sources(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        let mut seen = 0;
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            let code = text.split("#[cfg(test)]\nmod tests {").next().unwrap();
            for quote in ["'", "`", "ActionNeeded(\""] {
                for part in code.split(&format!("{quote}axiom ")).skip(1) {
                    let end = part.find(['\'', '`', '"', '\n']).unwrap_or(0);
                    let words: Vec<&str> = part[..end].split_whitespace().collect();
                    let Some(name) = words.first() else { continue };
                    // Placeholders in a text are not commands.
                    if *name == "help"
                        || name.starts_with('-')
                        || name.contains(['{', '<', '|'])
                        || name.starts_with(char::is_uppercase)
                    {
                        continue;
                    }
                    seen += 1;
                    let at = format!("{}: axiom {}", file.display(), words.join(" "));
                    let command = help::find(name).unwrap_or_else(|| panic!("{at}"));
                    let Some(word) = words.get(1) else { continue };
                    // `schedule` takes job names; `offsite serve` is listed apart.
                    if *name == "schedule"
                        || words == ["offsite", "serve"]
                        || word.contains(['{', '<', '|', '['])
                        || word.chars().all(|c| !c.is_lowercase() && c != '-')
                    {
                        continue;
                    }
                    assert!(
                        command
                            .usage
                            .iter()
                            .any(|(usage, _)| usage.split(' ').next() == Some(word)),
                        "{at}"
                    );
                }
            }
        }
        assert!(seen > 40, "{seen}");
    }

    #[test]
    fn a_bare_group_answers_without_an_error() {
        for name in ["apps", "backup", "boot", "notify", "storage"] {
            let (code, out, err) = run_args(&[name]);
            assert_eq!((code, err.as_str()), (0, ""), "{name}");
            assert!(
                out.starts_with(&format!("Usage: axiom {name} ...")),
                "{out}"
            );
        }
    }

    #[test]
    fn a_wrong_subcommand_shows_the_page_of_its_command() {
        for command in help::COMMANDS {
            // These take free words or have messages of their own.
            if [
                "schedule", "tick", "script", "restart", "start", "stop", "watch",
            ]
            .contains(&command.name)
            {
                continue;
            }
            let (code, _, err) = run_args(&[command.name, "frobnicate"]);
            assert_eq!(code, 2, "{}: {err}", command.name);
            assert!(
                err.contains(&format!("Usage: axiom {} ...", command.name)),
                "{}: {err}",
                command.name
            );
        }
    }

    #[test]
    fn every_word_of_the_overview_is_a_known_command() {
        // Whatever the overview names must never answer "Unknown command".
        let (_, overview, _) = run_args(&["help"]);
        let words: Vec<&str> = overview
            .lines()
            .filter(|line| line.starts_with("  ") && !line.starts_with("   "))
            .flat_map(|line| {
                let head = line.trim_start();
                let end = head.find("  ").unwrap_or(head.len());
                head[..end].split(", ")
            })
            .collect();
        assert!(words.len() >= 25, "{words:?}");
        for word in words {
            let (_, _, err) = run_args(&[word]);
            assert!(!err.contains("Unknown command"), "{word}: {err}");
        }
    }

    #[test]
    fn a_job_name_of_the_schedule_points_to_its_command() {
        for (job, command) in [
            ("storage-pull", "storage pull"),
            ("storage-scrub", "storage scrub"),
        ] {
            let (code, out, err) = run_args(&[job]);
            assert_eq!((code, out.as_str()), (2, ""), "{job}");
            assert!(
                err.contains(&format!("Did you mean 'axiom {command}'?")),
                "{err}"
            );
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
        for args in [
            &["frobnicate"][..],
            &["version", "extra"],
            &["config", "nope"],
        ] {
            let (code, out, err) = run_args(args);
            assert_eq!(code, 2, "{args:?}");
            assert_eq!(out, "");
            assert!(err.contains("Unknown"), "{err}");
            if args[0] == "frobnicate" {
                // The word and the way on, not the whole overview (V-099).
                assert_eq!(
                    err.lines().collect::<Vec<_>>(),
                    [
                        "axiom: ERROR: Unknown command 'frobnicate'. 'axiom help' lists the commands."
                    ]
                );
            } else {
                assert!(err.contains("Usage: axiom"), "{err}");
            }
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
    fn history_show_reads_the_archive_and_reports_bad_options() {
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
        let (code, out, _) = go(&["history", "show"]);
        assert_eq!(
            (code, out.as_str()),
            (0, "The archive is empty (nothing written yet).\n")
        );

        let history = crate::history::History::open(&paths.history_db()).unwrap();
        history
            .try_record(
                1_796_868_000,
                "bkp",
                None,
                &[
                    ("st", serde_json::json!("ok")),
                    ("d", serde_json::json!(233)),
                ],
            )
            .unwrap();
        drop(history);
        let (code, out, err) = go(&["history", "show", "--days", "1"]);
        assert_eq!((code, err.as_str()), (0, ""));
        assert_eq!(out, "2026-12-10 02:00  backup    ok after 233s\n");

        let (code, out, err) = go(&["history", "show", "--days", "x"]);
        assert_eq!((code, out.as_str()), (2, ""));
        assert_eq!(err, "axiom: ERROR: history show: --days needs a number.\n");

        let (code, _, err) = go(&["history", "frobnicate"]);
        assert_eq!(code, 2);
        assert!(err.contains("Usage: axiom history ..."), "{err}");
        let (code, out, err) = go(&["history", "status"]);
        assert_eq!((code, err.as_str()), (0, ""));
        assert!(out.contains("  Events:  1\n"), "{out}");
        assert!(out.contains("  Newest:  2026-12-10 02:00\n"), "{out}");
        let (code, _, _) = go(&["history", "pack"]);
        assert_eq!(code, 2, "pack was removed (V-008)");
    }

    #[test]
    fn monitor_status_hold_release_and_usage() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(root.path());
        let clock = Clock {
            now: 1_796_899_100,
            zone: TimeZone::get("Europe/Berlin").unwrap(),
        };
        let go = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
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
        let (code, out, _) = go(&["monitor", "status"]);
        assert_eq!(code, 0);
        assert!(out.starts_with("monitor-last-run: never\nmonitor-hold: none\n"));
        let (code, out, _) = go(&["monitor", "hold", "30"]);
        assert_eq!(
            (code, out.as_str()),
            (0, "Monitor alerts are on hold until 2026-12-10 12:08:20.\n")
        );
        let (code, out, _) = go(&["monitor", "status"]);
        assert_eq!(code, 0);
        assert!(out.contains("monitor-hold: until 2026-12-10 12:08:20"));
        let (code, out, _) = go(&["monitor", "release"]);
        assert_eq!((code, out.as_str()), (0, "The monitor hold was removed.\n"));
        let (code, _, err) = go(&["monitor", "hold", "0"]);
        assert_eq!(code, 2);
        assert!(err.contains("MINUTES must be between 1 and 1440."));
        let (code, _, err) = go(&["monitor", "frobnicate"]);
        assert_eq!(code, 2);
        assert!(err.contains("Usage: axiom monitor"));
        let (code, _, err) = go(&["monitor", "run", "--dry-run"]);
        assert_eq!(code, 3, "{err}");
    }

    #[test]
    fn aio_status_without_an_installation_exits_with_3() {
        let (code, out, err) = run_args(&["aio", "status"]);
        assert_eq!((code, out.as_str()), (3, ""));
        assert!(err.contains("axiom setup"), "{err}");
        let (code, _, err) = run_args(&["aio", "frobnicate"]);
        assert_eq!(code, 2);
        assert!(err.contains("Unknown or incomplete: 'axiom aio frobnicate'"));
    }

    #[test]
    fn updates_and_aio_backup_without_an_installation_exit_with_3() {
        for args in [
            &["updates", "run"][..],
            &["updates", "simulate"],
            &["updates", "history"],
            &["updates", "check"],
            &["aio", "backup"],
            &["start", "aio"],
            &["stop", "all"],
            &["restart", "aio"],
        ] {
            let (code, out, err) = run_args(args);
            assert_eq!((code, out.as_str()), (3, ""), "{args:?}: {err}");
        }
        for args in [
            &["reboot", "evaluate"][..],
            &["reboot", "run"],
            &["reboot", "run", "--test"],
            &["script", "demo"],
        ] {
            let (code, out, err) = run_args(args);
            assert_eq!((code, out.as_str()), (3, ""), "{args:?}: {err}");
        }
        let (code, _, err) = run_args(&["reboot", "frobnicate"]);
        assert_eq!(code, 2, "{err}");
        let (code, _, err) = run_args(&["updates", "frobnicate"]);
        assert_eq!(code, 2);
        assert!(err.contains("Unknown or incomplete: 'axiom updates frobnicate'"));
    }

    #[test]
    fn backup_run_without_an_installation_exits_with_3() {
        let (code, out, err) = run_args(&["backup", "run"]);
        assert_eq!((code, out.as_str()), (3, ""), "{err}");
        let (code, out, _) = run_args(&["backup"]);
        assert_eq!(code, 0);
        assert!(out.starts_with("Usage: axiom backup ..."), "{out}");
    }

    #[test]
    fn dry_run_without_an_installation_exits_with_3_and_unknown_forms_with_2() {
        for words in [
            &["backup", "run", "--dry-run"][..],
            &["updates", "run", "--dry-run"],
            &["reboot", "run", "--test", "--dry-run"],
            &["boot", "recover", "--dry-run"],
            &["apps", "update", "--now", "--dry-run"],
            &["aio", "backup", "--dry-run"],
        ] {
            let (code, out, err) = run_args(words);
            assert_eq!((code, out.as_str()), (3, ""), "{words:?}: {err}");
        }
        for words in [&["status", "--dry-run"][..], &["backup", "--dry-run"]] {
            let (code, _, _) = run_args(words);
            assert_eq!(code, 2, "{words:?}");
        }
    }

    #[test]
    fn self_update_checks_its_arguments_and_rolls_back_only_with_a_previous_binary() {
        let (code, _, err) = run_args(&["self-update", "--now"]);
        assert_eq!(code, 2, "{err}");
        assert!(err.contains("Usage: axiom self-update"), "{err}");
        let (code, _, err) = run_args(&["self-update", "--rollback"]);
        assert_eq!(code, 1, "{err}");
        assert!(err.contains("nothing to go back to"), "{err}");
    }

    #[test]
    fn diagnose_takes_only_print_and_needs_an_installation() {
        for words in [&["diagnose", "now"][..], &["diagnose", "--print", "x"]] {
            let (code, _, err) = run_args(words);
            assert_eq!(code, 2, "{words:?}");
            assert!(err.contains("Usage: axiom diagnose ..."), "{err}");
        }
        for words in [&["diagnose"][..], &["diagnose", "--print"]] {
            let (code, out, err) = run_args(words);
            assert_eq!((code, out.as_str()), (3, ""), "{words:?}: {err}");
        }
    }

    #[test]
    fn notify_test_and_check_config_check_their_words_and_need_an_installation() {
        for words in [
            &["notify", "test", "info", "a", "b"][..],
            &["notify", "test", "x", "y"],
            &["check", "--all"],
        ] {
            let (code, _, _) = run_args(words);
            assert_eq!(code, 2, "{words:?}");
        }
        for words in [
            &["notify", "test"][..],
            &["notify", "test", "alert", "hello"],
            &["check", "--config"],
        ] {
            let (code, out, err) = run_args(words);
            assert_eq!((code, out.as_str()), (3, ""), "{words:?}: {err}");
        }
    }

    #[test]
    fn config_validate_names_a_number_outside_its_range() {
        // V-260: it said "valid", and the backup failed at night.
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(dir.path());
        std::fs::create_dir_all(paths.config_dir()).unwrap();
        for (name, text) in [
            (
                "config.toml",
                "CONFIG_VERSION = 1\nROLES = [\"storage-node\"]\nHOSTNAME = \"h\"\nMATRIX_URL = \"https://m\"\nMATRIX_ROOM_INFO = \"!a:b\"\nMATRIX_ROOM_ALERT = \"!a:b\"\nPULL_KEEP_DAILY = 999\nOFFSITE_TARGET = \"a@b\"\n",
            ),
            ("secrets.toml", "MATRIX_TOKEN = \"token-123\"\n"),
        ] {
            let file = paths.config_dir().join(name);
            std::fs::write(&file, text).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = config_validate(&paths, OwnerCheck::Ignore, &mut out, &mut err);
        assert_eq!(code, 3);
        let err = String::from_utf8_lossy(&err);
        assert!(
            err.contains("PULL_KEEP_DAILY must be between 1 and 365."),
            "{err}"
        );
        assert!(out.is_empty());
    }

    #[test]
    fn config_validate_without_an_installation_exits_with_3() {
        let (code, _, err) = run_args(&["check", "--config"]);
        assert_eq!(code, 3);
        assert!(err.contains("axiom setup"));
    }

    #[test]
    fn only_manual_changing_commands_are_recorded_by_their_joined_words() {
        for (words, expected) in [
            (&["backup", "run"][..], Some("backup-run")),
            (&["updates", "run", "--only", "system"], Some("updates-run")),
            (&["updates", "run", "--dry-run"], None),
            (&["nightly", "--x"], Some("nightly")),
            (&["setup"], Some("setup")),
            (&["nightly", "--dry-run"], None),
            (&["snapshot", "list"], None),
            (&["schedule", "pause", "x"], Some("schedule-pause")),
            (&["schedule"], None),
            (&["reboot", "run", "--test"], None),
            (&["reboot", "run"], Some("reboot-run")),
            (&["web", "enroll", "--new"], Some("web-enroll")),
            (&["web", "update"], None),
            (&["self-update", "--check"], None),
            (&["monitor", "hold", "30"], Some("monitor-hold")),
            (&["status"], None),
        ] {
            assert_eq!(recorded_command(words).as_deref(), expected, "{words:?}");
        }
    }
}
