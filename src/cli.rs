//! Command line handling. The binary calls [`run`]; everything else is
//! testable with a temporary root and in-memory output.

use crate::config::Config;
use crate::fsutil::OwnerCheck;
use crate::paths::Paths;
use crate::redact::Redactor;
use jiff::tz::TimeZone;
use std::io::Write;

mod help;
mod ops;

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
/// process exit code: 0 success, 1 failure, 2 wrong usage, 3 configuration.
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
    let mut tee = Tee {
        inner: err,
        seen: Vec::new(),
    };
    let code = dispatch(args, paths, owner, clock, out, &mut tee);
    if owner == OwnerCheck::Root
        && !args.iter().any(|a| a == "--dry-run")
        && let Some(job) = std::env::var_os("AXIOM_TICK_JOB")
    {
        crate::jobresult::record(paths, &job.to_string_lossy(), code, clock.now);
    }
    if code != 0 && owner == OwnerCheck::Root {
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
            let text = String::from_utf8_lossy(&tee.seen).into_owned();
            ops::unreported_failure(paths, owner, clock, &words.join(" "), code, &text);
        }
    }
    code
}

/// Copies what is written to the error output, so that the safety net can
/// quote the message.
struct Tee<'a> {
    inner: &'a mut dyn Write,
    seen: Vec<u8>,
}

impl Write for Tee<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.seen.len() < 16_384 {
            self.seen.extend_from_slice(buf);
        }
        self.inner.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Whether a failed command needs the alert of the safety net: it is a job
/// (not a question or a rehearsal), it ran unattended (a person at a
/// terminal sees the error, a nightly step is reported by the night) and
/// nobody sent an alert in the meantime.
fn needs_alert(words: &[&str], unattended: bool, before: u32, now: u32) -> bool {
    if !unattended || now != before || words.contains(&"--dry-run") {
        return false;
    }
    let job = match words {
        [only] => matches!(*only, "nightly" | "disk-check"),
        [first, rest @ ..] => match *first {
            "backup" | "dyndns" | "health" | "previews" | "github-mirror" | "borg"
            | "timeshift" | "storage" | "signups" => true,
            "apt" => rest.first() == Some(&"run"),
            "aio" | "reboot" | "tools" | "monitor" | "boot" | "updates" | "apps" => {
                let wanted: &[&str] = match *first {
                    "aio" => &["backup"],
                    "reboot" | "monitor" => &["run"],
                    "tools" => &["check"],
                    "boot" => &["recover"],
                    "apps" => &["update"],
                    _ => &["run", "pull"],
                };
                rest.first().is_some_and(|word| wanted.contains(word))
            }
            _ => false,
        },
        [] => false,
    };
    job && !matches!(
        words,
        ["dyndns" | "previews" | "github-mirror" | "borg", "status"]
            | ["timeshift", "status" | "setup"]
    )
}

#[allow(clippy::too_many_lines)]
fn dispatch(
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
    let debug = words.first() == Some(&"--debug");
    if debug {
        words.remove(0);
    }
    // Hidden commands answer only a person at an interactive terminal.
    if let [word] = words.as_slice()
        && let Some(text) = crate::egg::hidden(
            word,
            crate::ui::Style::stdout(),
            clock.now.div_euclid(86_400),
        )
    {
        let _ = write!(out, "{text}");
        return 0;
    }
    // `axiom COMMAND --help` shows the page of the command and starts nothing.
    if let [name, rest @ ..] = words.as_slice()
        && (rest.iter().any(|w| matches!(*w, "--help" | "-h"))
            || (rest == ["help"] && *name != "schedule"))
        && let Some(text) = help::command(name)
    {
        let _ = write!(out, "{text}");
        return 0;
    }
    // V-091: the regrouped forms (`backup check|aio`, `storage check`) run as
    // the older names, which the rest of the code knows.
    let mut words = canonical_words(&words);
    // V-086: a command of the other machine says so instead of running.
    if let Some(first) = words.first()
        && let Some(text) = help::refusal(first, crate::roles::Roles::read(paths))
    {
        let _ = writeln!(err, "axiom: ERROR: {text}");
        return 2;
    }
    // A bare command with a read-only answer gives it.
    if let [name] = words.as_slice()
        && let Some(sub) = match *name {
            "aio" | "dyndns" | "previews" | "github-mirror" | "tools" | "timeshift" => {
                Some("status")
            }
            "reboot" => Some("evaluate"),
            "updates" => Some("check"),
            "config" | "lists" => Some("validate"),
            _ => None,
        }
    {
        words.push(sub);
    }
    if words == ["apt"] {
        words = vec!["apt", "run", "--dry-run"];
    }
    if !matches!(
        words.as_slice(),
        [] | [
            "help" | "--help" | "-h" | "version" | "--version" | "-V" | "tick",
            ..
        ]
    ) {
        // A state from a newer AXIOM is never touched (V-030). Only the
        // commands that bring the right program back stay available.
        let privileged = owner != OwnerCheck::Root || rustix::process::geteuid().is_root();
        if privileged
            && !matches!(
                words.as_slice(),
                ["self-update" | "diagnose", ..] | ["check"]
            )
            && let Err(error) = crate::stateformat::ensure(paths)
        {
            return fail(err, &error);
        }
        let _ = crate::logrotate::rotate(
            paths,
            std::time::UNIX_EPOCH
                + std::time::Duration::from_secs(u64::try_from(clock.now).unwrap_or(0)),
        );
        record_command(&words, paths, owner, clock);
    }
    match words.as_slice() {
        [] | ["help" | "--help" | "-h"] => {
            let _ = write!(out, "{}", help::overview(crate::roles::Roles::read(paths)));
            0
        }
        ["help", "--all"] => {
            let _ = write!(out, "{}", help::all());
            0
        }
        ["help", name] => {
            if let Some(text) = help::command(name) {
                let _ = write!(out, "{text}");
                0
            } else {
                let _ = writeln!(
                    err,
                    "axiom: ERROR: Unknown command '{name}'. See 'axiom help'."
                );
                2
            }
        }
        ["upgrade-notes", rest @ ..] if rest.len() <= 1 => {
            match crate::upgrade_notes::text(rest.first().copied()) {
                Ok(text) => {
                    let _ = write!(out, "{text}");
                    0
                }
                Err(message) => {
                    let _ = writeln!(err, "axiom: ERROR: {message}");
                    2
                }
            }
        }
        ["version" | "--version" | "-V"] => {
            let _ = writeln!(out, "axiom {}", crate::version());
            0
        }
        [rest @ .., "--dry-run"] if dry_run_command(rest).is_some() => {
            let command = dry_run_command(rest).unwrap_or(crate::dryrun::Command::AioBackup);
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::dry_run(&services, paths, clock, command, out)
            })();
            match result {
                Ok(true) => 0,
                Ok(false) => 1,
                Err(error) => fail(err, &error),
            }
        }
        ["self-update", rest @ ..] if rest.len() <= 1 => {
            use crate::selfupdate::Mode;
            let mode = match rest {
                [] => Some(Mode::Update),
                ["--check"] => Some(Mode::Check),
                ["--build"] => Some(Mode::Build),
                ["--rollback"] => Some(Mode::Rollback),
                _ => None,
            };
            let Some(mode) = mode else {
                return wrong_usage(err, "self-update", rest);
            };
            let result = require_root(owner)
                .and_then(|()| ops::self_update(paths, owner, debug, clock, mode, out));
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["signups", sub @ ("notify" | "rebuild")] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::signups(&services, paths, clock, *sub == "rebuild")
            })();
            match result {
                Ok(true) => 0,
                Ok(false) => 1,
                Err(error) => fail(err, &error),
            }
        }
        ["diagnose", rest @ ..] if rest.is_empty() || rest == ["--print"] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::diagnose(&services, paths, owner, clock, !rest.is_empty(), out)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["setup", flags @ ..] if parse_setup(flags).is_some() => {
            let (enable, role) = parse_setup(flags).unwrap_or_default();
            match ops::setup(paths, owner, debug, clock, enable, role) {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["config", "sync"] => match ops::config_sync(paths, owner, debug, clock) {
            Ok(()) => 0,
            Err(error) => fail(err, &error),
        },
        ["config", "migrate"] => match ops::config_migrate(paths, owner, debug, clock) {
            Ok(()) => 0,
            Err(error) => fail(err, &error),
        },
        ["check"] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::check(&services, paths, out)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["config", "validate"] => config_validate(paths, owner, out, err),
        ["health", sub @ ("run" | "accept")] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::health_run(&services, paths, clock, *sub == "accept", out)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["aio", "status" | "backup"]
        | ["start" | "stop", "aio" | "services" | "all"]
        | [
            "updates",
            "run" | "pull" | "simulate" | "rollback" | "check",
        ]
        | ["updates", "run", "--only" | "--skip", _]
        | ["reboot", "evaluate" | "run"]
        | ["reboot", "run", "--test"]
        | ["dyndns", "update" | "status"]
        | ["dyndns", "update", "--force"]
        | ["previews" | "github-mirror", "run" | "status"] => {
            root_command(&words, paths, owner, debug, clock, out, err)
        }
        ["backup", "coverage"] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                let report = crate::coverage::scan(services.runner.as_ref(), paths)?;
                let _ = write!(out, "{}", crate::coverage::render(&report));
                Ok::<bool, crate::error::Error>(report.findings.is_empty())
            })();
            match result {
                Ok(true) => 0,
                Ok(false) => 1,
                Err(error) => fail(err, &error),
            }
        }
        ["backup", "run"] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::backup_run(&services, paths, clock)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["apps", "update"] | ["apps", "update", "--now"] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::apps_update(&services, paths, clock, words.len() == 3)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["restore", rest @ ..] if crate::restore::parse(rest).is_err() => {
            wrong_usage(err, "restore", rest)
        }
        ["restore", rest @ ..] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::restore(&services, paths, rest, out)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["borg", "check", rest @ ..] if rest.len() <= 1 => {
            let depth = match rest {
                [] => Ok(None),
                ["--full"] => Ok(Some(crate::borgcheck::Depth::Full)),
                ["--quick"] => Ok(Some(crate::borgcheck::Depth::Quick)),
                [other, ..] => Err(*other),
            };
            match depth {
                Err(other) => wrong_usage(err, "borg", &["check", other]),
                Ok(depth) => {
                    let result = (|| {
                        require_root(owner)?;
                        let services = ops::services(paths, owner, debug, clock)?;
                        ops::borg_check(&services, paths, clock, depth)
                    })();
                    match result {
                        Ok(()) => 0,
                        Err(error) => fail(err, &error),
                    }
                }
            }
        }
        ["offsite"] | ["offsite", "serve" | "check"] => {
            // Bare `offsite` is the read-only rehearsal, as the help says.
            let serve = args.get(1).map(String::as_str) == Some("serve");
            let result = (|| {
                require_root(owner)?;
                // The gate belongs to the machine that owns the repositories.
                if !crate::roles::Roles::read(paths).has(crate::roles::Role::Service) {
                    return Err(crate::error::Error::usage(
                        "offsite check/serve runs on the server (role service-node); this machine has no such role. On the storage node use 'axiom storage pull'.",
                    ));
                }
                let services = ops::services(paths, owner, debug, clock)?;
                ops::offsite(&services, paths, clock, owner, serve, out)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["tools", "check"] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::tools_check(&services, paths, clock)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["tools", "status"] => match require_root(owner) {
            Ok(()) => {
                let _ = write!(
                    out,
                    "{}",
                    crate::tools::status(&paths.state_dir(), clock.now)
                );
                0
            }
            Err(error) => fail(err, &error),
        },
        ["nightly"] => {
            let result = (|| {
                require_root(owner)?;
                if owner == OwnerCheck::Root && !confirm_nightly(out) {
                    writeln!(out, "Not started.")?;
                    return Ok(true);
                }
                let services = ops::services(paths, owner, debug, clock)?;
                ops::nightly_run(&services, paths, clock, debug)
            })();
            match result {
                Ok(true) => 0,
                // A failed night has sent its messages already.
                Ok(false) => 1,
                Err(error) => fail(err, &error),
            }
        }
        ["notify", "test", rest @ ..] => {
            let (level, text) = match rest {
                [] => (Some(crate::notify::Level::Info), None),
                ["info", text @ ..] => (Some(crate::notify::Level::Info), text.first()),
                ["alert", text @ ..] => (Some(crate::notify::Level::Alert), text.first()),
                [text] => (Some(crate::notify::Level::Info), Some(text)),
                _ => (None, None),
            };
            let too_many = matches!(rest, ["info" | "alert", _, _, ..]);
            let Some(level) = level.filter(|_| !too_many) else {
                return wrong_usage(err, "notify", &words[1..]);
            };
            let text = text.map_or("This is a test message. No action is required.", |t| *t);
            let result = (|| {
                let services = ops::services(paths, owner, debug, clock)?;
                ops::notify_test(&services, paths, level, text)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["lists", "validate", rest @ ..] if rest.is_empty() || rest == ["--syntax-only"] => {
            let result = (|| {
                let services = ops::services(paths, owner, debug, clock)?;
                ops::lists_validate(&services, paths, owner, !rest.is_empty())
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["notify", "nightly-sample"] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::nightly_sample(&services, paths, clock)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["boot", "recover"] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::boot_recover(&services, paths, clock)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["status"] | ["status", "--json"] => {
            let json = args.len() == 2;
            let mut buffer = Vec::new();
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                let target: &mut dyn Write = if json { &mut buffer } else { out };
                ops::status(&services, paths, owner, clock, target)
            })();
            match result {
                Ok(code) => {
                    if json {
                        let text = String::from_utf8_lossy(&buffer).into_owned();
                        let _ = out.write_all(crate::stateview::report_json(&text).as_bytes());
                    } else if code == 0 {
                        status_remark(clock, out);
                    }
                    code
                }
                Err(error) => fail(err, &error),
            }
        }
        ["storage", "pull" | "scrub" | "accept"]
        | ["storage", "pull" | "scrub", "--dry-run"]
        | ["disk-check"]
        | ["disk-check", "--boot"] => {
            if owner == OwnerCheck::Root && !rustix::process::geteuid().is_root() {
                let _ = writeln!(err, "axiom: ERROR: This operation must be run as root.");
                return 2;
            }
            // `storage <job> [flags]` or `disk-check [flags]`.
            let (command, rest) = if args[0] == "storage" {
                (args[1].as_str(), &args[2..])
            } else {
                ("disk-check", &args[1..])
            };
            let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
            let code = ops::storage(paths, clock, owner, debug, command, &rest, err);
            u8::try_from(code).unwrap_or(1)
        }
        ["state"] | ["state", "show"] | ["state", "show", "--json"] => match require_root(owner) {
            Ok(()) => {
                let text = crate::stateview::show(
                    paths,
                    args.last().map(String::as_str) == Some("--json"),
                );
                let _ = out.write_all(text.as_bytes());
                0
            }
            Err(error) => fail(err, &error),
        },
        ["tick", rest @ ..] => {
            if !matches!(rest, [] | ["--dry-run"]) {
                let _ = writeln!(
                    err,
                    "axiom: tick is for the systemd timer and takes only --dry-run; try \"axiom schedule check\"."
                );
                return 2;
            }
            if owner == OwnerCheck::Root && !rustix::process::geteuid().is_root() {
                let _ = writeln!(err, "axiom: {}", crate::tick::not_root().message());
                return 2;
            }
            // Silent by design: the timer would fill the journal with every word.
            u8::from(ops::tick(paths, clock, !rest.is_empty()).is_err())
        }
        ["schedule", rest @ ..] => {
            let json = rest == ["show", "--json"];
            let rest = if json { &rest[..1] } else { rest };
            let mut buffer = Vec::new();
            let result = (|| {
                require_root(owner)?;
                let target: &mut dyn Write = if json { &mut buffer } else { out };
                ops::schedule(paths, owner, debug, clock, rest, target)
            })();
            match result {
                Ok(()) => {
                    if json {
                        let text = String::from_utf8_lossy(&buffer).into_owned();
                        let _ = out.write_all(crate::stateview::report_json(&text).as_bytes());
                    }
                    0
                }
                Err(error) => fail(err, &error),
            }
        }
        ["apt", rest @ ..] if !matches!(rest, ["run"] | ["run", "--dry-run"]) => {
            wrong_usage(err, "apt", rest)
        }
        ["apt", rest @ ..] => {
            let dry = rest.len() == 2;
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::apt_command(&services, paths, clock, dry, out)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["versions", rest @ ..] if !matches!(rest, [] | ["--refresh"]) => {
            wrong_usage(err, "versions", rest)
        }
        ["versions", rest @ ..] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::versions_command(&services, paths, clock, !rest.is_empty(), out);
                Ok(())
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["timeshift", rest @ ..]
            if !matches!(
                rest,
                ["snapshot" | "status" | "setup"]
                    | ["remove-incomplete", _]
                    | ["setup", "--dry-run"]
                    | ["setup", "--restore", _]
            ) =>
        {
            wrong_usage(err, "timeshift", rest)
        }
        ["timeshift", rest @ ..] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::timeshift_command(&services, paths, clock, rest, out)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["health"] | ["health", "status"] => match crate::health::show(paths, &clock.zone, out) {
            Ok(()) => 0,
            Err(error) => fail(err, &crate::error::Error::failure(error.to_string())),
        },
        ["monitor", rest @ ..] => monitor_command(rest, paths, owner, clock, debug, out, err),
        ["history", "show", rest @ ..] => history_show(rest, paths, owner, clock, out, err),
        ["history", "import"] => history_import(None, paths, owner, out, err),
        ["history", "import", dir] => history_import(Some(dir), paths, owner, out, err),
        ["history"] | ["history", "status"] => history_status(paths, owner, clock, out, err),
        // The job names of `axiom schedule` are no commands; say what is meant.
        [job @ ("storage-pull" | "storage-scrub")] => {
            let command = job.replacen('-', " ", 1);
            let _ = writeln!(
                err,
                "axiom: ERROR: '{job}' is a job name of 'axiom schedule', not a command. Did you mean 'axiom {command}'?"
            );
            2
        }
        // A group without a harmless default: show its page, start nothing.
        [name] if help::find(name).is_some() => {
            let _ = write!(out, "{}", help::command(name).unwrap_or_default());
            0
        }
        [name, rest @ ..] if help::find(name).is_some() => wrong_usage(err, name, rest),
        _ => {
            // One line that names the word and the way on, not the whole
            // overview with the error at its far end (V-099).
            let named = args
                .iter()
                .find(|a| !a.starts_with("--"))
                .map_or_else(String::new, |word| format!(" '{word}'"));
            let _ = writeln!(
                err,
                "axiom: ERROR: Unknown command{named}. 'axiom help' lists the commands."
            );
            // A dry remark, only for a person at an interactive terminal.
            if let Some(remark) = crate::egg::unknown_command(
                crate::ui::Style::stderr(),
                clock.now.div_euclid(86_400),
            ) {
                let _ = writeln!(err, "{remark}");
            }
            2
        }
    }
}

/// The regrouped commands (V-091) as the forms the dispatch knows.
fn canonical_words<'a>(words: &[&'a str]) -> Vec<&'a str> {
    match words {
        ["backup", "check", rest @ ..] => [&["borg", "check"][..], rest].concat(),
        ["backup", "aio"] | ["backup", "aio", "status"] => vec!["aio", "status"],
        ["aio", verb @ ("start" | "stop")] => vec![*verb, "aio"],
        ["backup", "aio", "run", rest @ ..] => [&["aio", "backup"][..], rest].concat(),
        ["storage", "check", rest @ ..] => [&["disk-check"][..], rest].concat(),
        _ => words.to_vec(),
    }
}

/// The page of the command, then what was wrong.
fn wrong_usage(err: &mut dyn Write, name: &str, rest: &[&str]) -> u8 {
    let _ = writeln!(err, "{}", help::command(name).unwrap_or_default());
    let _ = writeln!(
        err,
        "axiom: ERROR: Unknown or incomplete: 'axiom {name} {}'.",
        rest.join(" ")
    );
    2
}

/// A line after `axiom status` on a special day, only on an interactive
/// terminal (see `egg`).
fn status_remark(clock: &Clock, out: &mut dyn Write) {
    let style = crate::ui::Style::stdout();
    let Ok(at) = jiff::Timestamp::from_second(clock.now) else {
        return;
    };
    let now = at.to_zoned_datetime(clock.zone.clone());
    let weekday = now.weekday().to_monday_one_offset();
    if let Some(line) = crate::egg::status_line(style, now.month(), now.day(), weekday, now.hour())
    {
        let _ = writeln!(out, "\n{}", style.dim(line));
    }
}

/// The changing command a `--dry-run` belongs to (V-015).
fn dry_run_command(words: &[&str]) -> Option<crate::dryrun::Command> {
    use crate::dryrun::Command;
    match words {
        ["backup", "run"] => Some(Command::Backup),
        ["updates", "run", ..] => Some(Command::UpdatesRun),
        ["reboot", "run"] => Some(Command::RebootRun { test: false }),
        ["reboot", "run", "--test"] => Some(Command::RebootRun { test: true }),
        ["boot", "recover"] => Some(Command::BootRecover),
        ["apps", "update"] => Some(Command::AppsUpdate { now: false }),
        ["apps", "update", "--now"] => Some(Command::AppsUpdate { now: true }),
        ["aio", "backup"] => Some(Command::AioBackup),
        ["nightly"] => Some(Command::Nightly),
        _ => None,
    }
}

/// `aio status|backup` and `updates run|simulate|rollback`: the commands
/// that need root and the production services.
fn root_command(
    words: &[&str],
    paths: &Paths,
    owner: OwnerCheck,
    debug: bool,
    clock: &Clock,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let result = (|| {
        require_root(owner)?;
        let services = ops::services(paths, owner, debug, clock)?;
        match words {
            ["aio", "status"] => ops::aio_status(&services, out),
            ["aio", "backup"] => ops::aio_backup(&services, paths, clock).map(|()| true),
            [verb @ ("start" | "stop"), what] => {
                let target = ops::Target::parse(what).ok_or_else(|| {
                    crate::error::Error::usage("Usage: axiom start|stop aio|services|all")
                })?;
                ops::switch(&services, paths, clock, *verb == "start", target, out).map(|()| true)
            }
            ["updates", "run", rest @ ..] => {
                let kinds =
                    crate::updates::Kinds::parse(rest).map_err(crate::error::Error::usage)?;
                ops::updates_run(&services, paths, clock, kinds).map(|()| true)
            }
            ["updates", "pull"] => ops::updates_pull(&services, paths, clock).map(|()| true),
            ["previews", "run"] => ops::previews_run(&services, paths, clock),
            ["previews", "status"] => {
                crate::previews::status(paths, clock.now, out);
                Ok(true)
            }
            ["github-mirror", "run"] => ops::github_mirror_run(&services, paths, clock),
            ["github-mirror", "status"] => {
                crate::github_mirror::status(paths, clock.now, out);
                Ok(true)
            }
            ["dyndns", "update"] => ops::dyndns_update(&services, paths, clock, false),
            ["dyndns", "update", "--force"] => ops::dyndns_update(&services, paths, clock, true),
            ["dyndns", "status"] => {
                ops::dyndns_status(&services, paths, clock, out);
                Ok(true)
            }
            ["reboot", "evaluate"] => {
                ops::reboot_evaluate(&services, paths, clock, out).map(|()| true)
            }
            ["reboot", "run"] => {
                ops::reboot_run(&services, paths, clock, false, out).map(|()| true)
            }
            ["reboot", "run", "--test"] => {
                ops::reboot_run(&services, paths, clock, true, out).map(|()| true)
            }
            ["updates", sub] => {
                ops::updates_read_only(&services, paths, clock, sub, out).map(|()| true)
            }
            _ => Ok(true),
        }
    })();
    match result {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(error) => fail(err, &error),
    }
}

/// Exit code and message of a failed command.
fn fail(err: &mut dyn Write, error: &crate::error::Error) -> u8 {
    let _ = writeln!(err, "axiom: ERROR: {error}");
    error.exit_code()
}

/// The words of a command that the archive records as `cmd` (manual
/// runs only), joined as `<word1>-<word2>`; `nightly` and `setup` count
/// with their first word.
fn recorded_command(words: &[&str]) -> Option<String> {
    if words.contains(&"--dry-run") {
        return None;
    }
    let name = match words {
        ["nightly", ..] => "nightly".to_owned(),
        ["setup", ..] => "setup".to_owned(),
        ["backup", "run"] => "backup-run".to_owned(),
        ["updates", "run"] => "updates-run".to_owned(),
        ["reboot", "run", ..] if !words.contains(&"--test") => "reboot-run".to_owned(),
        ["aio", "backup"] => "aio-backup".to_owned(),
        [verb @ ("start" | "stop"), what] => format!("{verb}-{what}"),
        ["apps", "update", ..] => "apps-update".to_owned(),
        ["boot", "recover"] => "boot-recover".to_owned(),
        ["timeshift", sub @ ("snapshot" | "setup"), ..] => format!("timeshift-{sub}"),
        ["config", "sync"] => "config-sync".to_owned(),
        ["borg", "check", ..] => "borg-check".to_owned(),
        ["schedule", sub @ ("pause" | "resume" | "run" | "reset"), ..] => {
            format!("schedule-{sub}")
        }
        _ => return None,
    };
    Some(name)
}

/// The flags of `setup`: `--enable-timers` and `--role ROLE` (several times
/// or `a,b`). `None` for anything else; the role part is `None` if no
/// `--role` was given.
fn parse_setup(flags: &[&str]) -> Option<(bool, Option<crate::roles::Roles>)> {
    use crate::roles::{Role, Roles};
    let mut enable = false;
    let mut roles: Vec<Role> = Vec::new();
    let mut rest = flags.iter();
    while let Some(flag) = rest.next() {
        match *flag {
            "--enable-timers" => enable = true,
            "--role" => {
                for name in rest.next()?.split(',') {
                    roles.push(Role::parse(name.trim())?);
                }
            }
            _ => return None,
        }
    }
    Some((enable, (!roles.is_empty()).then(|| Roles::of(&roles))))
}

/// A person at a terminal confirms the whole night first (V-098); the
/// schedule and pipes start at once.
fn confirm_nightly(out: &mut dyn Write) -> bool {
    use std::io::{BufRead, IsTerminal};
    let stdin = std::io::stdin();
    if !stdin.is_terminal() || std::env::var_os("AXIOM_TICK_JOB").is_some() {
        return true;
    }
    if write!(
        out,
        "Start the whole nightly run now (backup, updates, reboot decision)? [y/N] "
    )
    .and_then(|()| out.flush())
    .is_err()
    {
        return false;
    }
    let mut answer = String::new();
    stdin.lock().read_line(&mut answer).is_ok() && is_yes(&answer)
}

fn is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// Records a manual command in the history archive: as root, from a
/// terminal or `sudo`, never inside the nightly run.
fn record_command(words: &[&str], paths: &Paths, owner: OwnerCheck, clock: &Clock) {
    use std::io::IsTerminal;
    let Some(command) = recorded_command(words) else {
        return;
    };
    let manual = std::env::var_os("SUDO_USER").is_some() || std::io::stdin().is_terminal();
    let root = owner == OwnerCheck::Ignore || rustix::process::geteuid().is_root();
    if !root || !manual || std::env::var_os("AXIOM_NIGHTLY_RUN_ID").is_some() {
        return;
    }
    let user = std::env::var("SUDO_USER").unwrap_or_else(|_| "root".to_owned());
    if !paths.history_db().is_file() {
        return;
    }
    if let Ok(history) = crate::history::History::open(&paths.history_db()) {
        let _ = history.try_record(
            clock.now,
            "cmd",
            None,
            &[
                ("c", serde_json::Value::from(command)),
                ("u", serde_json::Value::from(user)),
            ],
        );
    }
}

fn require_root(owner: OwnerCheck) -> crate::error::Result<()> {
    if owner == OwnerCheck::Root && !rustix::process::geteuid().is_root() {
        return Err(crate::error::Error::usage(
            "This operation must be run as root.",
        ));
    }
    Ok(())
}

fn history_status(
    paths: &Paths,
    owner: OwnerCheck,
    clock: &Clock,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let result = (|| {
        require_root(owner)?;
        crate::history::status(&paths.history_db(), &clock.zone, out)
    })();
    match result {
        Ok(()) => 0,
        Err(error) => fail(err, &error),
    }
}

fn history_import(
    dir: Option<&str>,
    paths: &Paths,
    owner: OwnerCheck,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let result = (|| {
        require_root(owner)?;
        let dir = dir.map_or_else(
            || paths.state_dir().join("history"),
            std::path::PathBuf::from,
        );
        let history = crate::history::History::open(&paths.history_db())?;
        let done = crate::history::import_dir(&history, &dir)?;
        let _ = writeln!(
            out,
            "Imported {} event(s) from {} file(s) of {} ({} already there, {} unreadable line(s) skipped).",
            done.added,
            done.files,
            dir.display(),
            done.present,
            done.bad
        );
        Ok(())
    })();
    match result {
        Ok(()) => 0,
        Err(error) => fail(err, &error),
    }
}

fn history_show(
    args: &[&str],
    paths: &Paths,
    owner: OwnerCheck,
    clock: &Clock,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let result = (|| {
        let options = crate::history::ShowOptions::parse(args)?;
        require_root(owner)?;
        let database = paths.history_db();
        if !std::fs::symlink_metadata(&database).is_ok_and(|m| m.is_file()) {
            let _ = writeln!(out, "The archive is empty (nothing written yet).");
            return Ok(());
        }
        let history = crate::history::History::open(&database)?;
        crate::history::show(&history, &options, clock.now, &clock.zone, out)
    })();
    match result {
        Ok(()) => 0,
        Err(error) => fail(err, &error),
    }
}

fn monitor_command(
    args: &[&str],
    paths: &Paths,
    owner: OwnerCheck,
    clock: &Clock,
    debug: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    if !matches!(
        args,
        [] | ["status" | "release" | "hold" | "run" | "log-sample"]
            | ["hold" | "log-sample" | "expect-load", _]
            | ["expect-load", _, "--reason", _]
            | ["run", "--dry-run"]
    ) {
        return wrong_usage(err, "monitor", args);
    }
    let result = (|| -> crate::error::Result<()> {
        match args {
            [] | ["status"] => {
                require_root(owner)?;
                let _ = write!(
                    out,
                    "{}",
                    crate::monitor::status(paths, &clock.zone, clock.now)
                );
            }
            ["hold"] | ["hold", _] => {
                require_root(owner)?;
                let minutes = args.get(1).copied();
                let text = crate::monitor::hold(paths, &clock.zone, clock.now, minutes)?;
                let _ = writeln!(out, "{text}");
            }
            ["expect-load", "off"] => {
                require_root(owner)?;
                let _ = writeln!(out, "{}", crate::monitor::expect::clear(paths)?);
            }
            ["expect-load", duration, rest @ ..] => {
                require_root(owner)?;
                let reason = rest.get(1).copied().unwrap_or("");
                let text =
                    crate::monitor::expect::set(paths, &clock.zone, clock.now, duration, reason)?;
                let _ = writeln!(out, "{text}");
            }
            ["release"] => {
                require_root(owner)?;
                let _ = writeln!(out, "{}", crate::monitor::release(paths)?);
            }
            ["run"] | ["run", "--dry-run"] => {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::monitor_run(&services, paths, clock, args.len() == 2, out)?;
            }
            ["log-sample"] | ["log-sample", _] => {
                require_root(owner)?;
                let since = args.get(1).copied().unwrap_or("7d");
                if !(since.is_ascii()
                    && since.ends_with(['s', 'm', 'h', 'd'])
                    && since.len() >= 2
                    && crate::plain::positive(&since[..since.len() - 1], 5).is_some())
                {
                    return Err(crate::error::Error::usage(
                        "Usage: axiom monitor log-sample [SINCE]  (SINCE like 24h or 7d)",
                    ));
                }
                crate::exec::require_tools(crate::exec::PRODUCTION_PATH, &["docker"])?;
                let _ = write!(out, "{}", ops::log_sample(paths, since));
            }
            _ => {}
        }
        Ok(())
    })();
    match result {
        Ok(()) => 0,
        Err(error) => fail(err, &error),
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

    #[test]
    fn the_safety_net_alerts_only_for_unattended_silent_job_failures() {
        let job = ["backup", "run"];
        assert!(needs_alert(&job, true, 0, 0), "a silent unattended failure");
        assert!(!needs_alert(&job, true, 0, 1), "it already sent an alert");
        assert!(!needs_alert(&job, false, 0, 0), "a person sees the error");
        assert!(!needs_alert(&["backup", "run", "--dry-run"], true, 0, 0));
        assert!(!needs_alert(&["status"], true, 0, 0), "not a job");
        assert!(!needs_alert(&["timeshift", "status"], true, 0, 0));
        assert!(!needs_alert(&["help"], true, 0, 0));
        for words in [
            vec!["nightly"],
            vec!["storage", "pull"],
            vec!["disk-check"],
            vec!["monitor", "run"],
            vec!["updates", "run"],
            vec!["dyndns", "update"],
        ] {
            assert!(needs_alert(&words, true, 3, 3), "{words:?}");
        }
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
                command.is_older() || all.contains(&format!("\n  {}", command.name)),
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
        let (code, _, err) = run_args_with(&["timeshift", "status"], storage);
        assert_eq!(code, 2);
        assert!(
            err.contains("storage-node") && err.contains("does not exist"),
            "{err}"
        );
        let (code, _, err) = run_args_with(&["backup", "run"], storage);
        assert_eq!(code, 2, "{err}");
        let (_, out, _) = run_args_with(&["help"], storage);
        assert!(
            out.contains("storage") && !out.contains("timeshift"),
            "{out}"
        );
        let (_, all, _) = run_args_with(&["help", "--all"], storage);
        assert!(all.contains("timeshift") && all.contains("backup check"));
    }

    #[test]
    fn the_regrouped_forms_run_as_the_older_names() {
        let words = |w: &[&'static str]| canonical_words(w);
        assert_eq!(
            words(&["backup", "check", "--quick"]),
            ["borg", "check", "--quick"]
        );
        assert_eq!(words(&["backup", "aio"]), ["aio", "status"]);
        assert_eq!(
            words(&["backup", "aio", "run", "--dry-run"]),
            ["aio", "backup", "--dry-run"]
        );
        assert_eq!(
            words(&["storage", "check", "--boot"]),
            ["disk-check", "--boot"]
        );
        assert_eq!(words(&["backup", "run"]), ["backup", "run"]);
    }

    #[test]
    fn a_bare_group_answers_without_an_error() {
        for name in [
            "apps", "backup", "borg", "boot", "notify", "signups", "storage",
        ] {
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
            if ["schedule", "upgrade-notes", "tick"].contains(&command.name) {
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
            &["updates", "rollback"],
            &["updates", "check"],
            &["aio", "backup"],
            &["start", "aio"],
            &["stop", "all"],
            &["aio", "start"],
        ] {
            let (code, out, err) = run_args(args);
            assert_eq!((code, out.as_str()), (3, ""), "{args:?}: {err}");
        }
        for args in [
            &["reboot", "evaluate"][..],
            &["reboot", "run"],
            &["reboot", "run", "--test"],
            &["dyndns", "update"],
            &["dyndns", "update", "--force"],
            &["dyndns", "status"],
            &["previews", "run"],
            &["previews", "status"],
            &["github-mirror", "run"],
            &["github-mirror", "status"],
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
    fn signups_takes_exactly_notify_or_rebuild_and_needs_an_installation() {
        for words in [&["signups", "other"][..], &["signups", "notify", "now"]] {
            let (code, _, err) = run_args(words);
            assert_eq!(code, 2, "{words:?}");
            assert!(err.contains("Usage: axiom signups ..."), "{err}");
        }
        for sub in ["notify", "rebuild"] {
            let (code, out, err) = run_args(&["signups", sub]);
            assert_eq!((code, out.as_str()), (3, ""), "{sub}: {err}");
        }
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
    fn notify_test_and_lists_validate_check_their_words_and_need_an_installation() {
        for words in [
            &["notify", "test", "info", "a", "b"][..],
            &["notify", "test", "x", "y"],
            &["lists", "validate", "--all"],
        ] {
            let (code, _, _) = run_args(words);
            assert_eq!(code, 2, "{words:?}");
        }
        for words in [
            &["notify", "test"][..],
            &["notify", "test", "alert", "hello"],
            &["lists", "validate"],
            &["lists", "validate", "--syntax-only"],
        ] {
            let (code, out, err) = run_args(words);
            assert_eq!((code, out.as_str()), (3, ""), "{words:?}: {err}");
        }
    }

    #[test]
    fn timeshift_checks_its_words_before_anything_else() {
        for words in [
            &["timeshift", "frobnicate"][..],
            &["timeshift", "setup", "--restore"],
            &["timeshift", "setup", "--dry-run", "x"],
        ] {
            let (code, out, err) = run_args(words);
            assert_eq!((code, out.as_str()), (2, ""), "{words:?}");
            assert!(err.contains("Usage: axiom timeshift ..."), "{err}");
        }
        let (code, _, err) = run_args(&["timeshift", "status"]);
        assert_eq!(code, 3, "{err}");
    }

    #[test]
    fn config_validate_without_an_installation_exits_with_3() {
        let (code, _, err) = run_args(&["config", "validate"]);
        assert_eq!(code, 3);
        assert!(err.contains("axiom setup"));
    }

    #[test]
    fn only_manual_changing_commands_are_recorded_by_their_joined_words() {
        for (words, expected) in [
            (&["backup", "run"][..], Some("backup-run")),
            (&["nightly", "--x"], Some("nightly")),
            (&["setup"], Some("setup")),
            (&["timeshift", "setup", "--dry-run"], None),
            (&["nightly", "--dry-run"], None),
            (&["timeshift", "status"], None),
            (&["schedule", "pause", "x"], Some("schedule-pause")),
            (&["schedule"], None),
            (&["reboot", "run", "--test"], None),
            (&["reboot", "run"], Some("reboot-run")),
            (&["status"], None),
        ] {
            assert_eq!(recorded_command(words).as_deref(), expected, "{words:?}");
        }
    }
}
