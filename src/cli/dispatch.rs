//! The command words and the way each one runs (V-208: split from `cli.rs`).

use super::{Clock, help, ops};
use crate::config::Config;
use crate::fsutil::OwnerCheck;
use crate::paths::Paths;
use crate::redact::Redactor;
use std::io::Write;

#[allow(clippy::too_many_lines)]
pub(super) fn dispatch(
    args: &[String],
    paths: &Paths,
    owner: OwnerCheck,
    clock: &Clock,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let mut words: Vec<&str> = args.iter().map(String::as_str).collect();
    // `--debug` must come first. It adds diagnostics and never changes what
    // runs: from here on only `words` counts, never `args` (V-246).
    let debug = words.first() == Some(&"--debug");
    if debug {
        words.remove(0);
    }
    crate::lock::name_job(&words.join(" "));
    crate::watch::remember(paths);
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
    let roles = crate::roles::Roles::read(paths);
    // The Pi has no AIO and no containers: there `updates` is apt alone.
    let pi_only = roles.has(crate::roles::Role::Storage) && !roles.has(crate::roles::Role::Service);
    // V-086: a command of the other machine says so instead of running.
    if let Some(text) = help::refusal(&words, roles) {
        let _ = writeln!(err, "axiom: ERROR: {text}");
        return 2;
    }
    // A bare command with a read-only answer gives it.
    if let [name] = words.as_slice()
        && let Some(sub) = match *name {
            "aio" => Some("status"),
            "snapshot" => Some("list"),
            "reboot" => Some("evaluate"),
            "updates" => Some(if pi_only { "simulate" } else { "check" }),
            _ => None,
        }
    {
        words.push(sub);
    }
    if words == ["config"] {
        words = vec!["check", "--config"];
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
    if pi_only && words.first() == Some(&"updates") {
        return pi_updates(&words, paths, owner, debug, clock, out, err);
    }
    match words.as_slice() {
        [] | ["help" | "--help" | "-h"] => {
            let _ = write!(out, "{}", help::overview(crate::roles::Roles::read(paths)));
            0
        }
        ["completion", "bash"] => super::completion::print(paths, out),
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
        ["versions", "notes", rest @ ..] if rest.len() <= 1 => {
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
        ["self-update", rest @ ..] if rest.len() <= 2 => {
            use crate::selfupdate::Mode;
            let mode = match rest {
                [] => Some(Mode::Update),
                ["--check"] => Some(Mode::Check),
                ["--build"] => Some(Mode::Build),
                ["--rollback"] => Some(Mode::Rollback),
                ["--version", version] => crate::selfupdate::Version::parse(version).map(Mode::To),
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
        ["diagnose", rest @ ..] if rest.is_empty() || rest == ["--print"] => finish(
            err,
            with_root(paths, owner, debug, clock, |services| {
                ops::diagnose(services, paths, owner, clock, !rest.is_empty(), out)
            }),
        ),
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
        ["check"] => finish(
            err,
            with_root(paths, owner, debug, clock, |services| {
                ops::check(services, paths, out)
            }),
        ),
        ["check", "--config"] => check_config(paths, owner, debug, clock, out, err),
        // `self-update` asks the new program this, also a much older one does.
        ["config", "validate"] => {
            let _ = writeln!(err, "axiom: 'config validate' is now 'check --config'.");
            config_validate(paths, owner, out, err)
        }
        ["health", sub @ ("run" | "accept")] => finish(
            err,
            with_root(paths, owner, debug, clock, |services| {
                ops::health_run(services, paths, clock, *sub == "accept", out)
            }),
        ),
        ["aio", "status" | "backup"]
        | ["aio", "backup", "--own"]
        | ["updates", "run" | "pull" | "simulate" | "history" | "check"]
        | ["updates", "run", "--only" | "--skip", _]
        | ["reboot", "evaluate" | "run" | "now"]
        | ["reboot", "run", "--test"]
        | ["start" | "stop" | "restart" | "script", _]
        | ["poweroff" | "maintenance"]
        | ["maintenance", "on" | "off", ..] => {
            root_command(&words, paths, owner, debug, clock, out, err)
        }
        ["backup", "coverage", "--ignore", path, reason] => finish(
            err,
            with_root_text(paths, owner, out, || {
                crate::coverage::add_ignore(paths, path, reason)
            }),
        ),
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
        ["backup", "run"] => finish(
            err,
            with_root(paths, owner, debug, clock, |services| {
                ops::backup_run(services, paths, clock)
            }),
        ),
        ["apps", "update"] | ["apps", "update", "--now"] => finish(
            err,
            with_root(paths, owner, debug, clock, |services| {
                ops::apps_update(services, paths, clock, words.len() == 3)
            }),
        ),
        // V-398: from a live system, so without a configuration.
        ["restore", "system", rest @ ..] => finish(
            err,
            require_root(owner).and_then(|()| ops::restore_system(rest, out)),
        ),
        ["restore", "nextcloud"] | ["restore", "nextcloud", _] => finish(
            err,
            with_root(paths, owner, debug, clock, |services| {
                ops::restore_nextcloud(
                    services,
                    paths,
                    clock,
                    words.get(2).copied().unwrap_or("latest"),
                    &mut std::io::stdin().lock(),
                    out,
                )
            }),
        ),
        ["restore", rest @ ..] if crate::restore::parse(rest).is_err() => {
            wrong_usage(err, "restore", rest)
        }
        ["restore", rest @ ..] => finish(
            err,
            with_root(paths, owner, debug, clock, |services| {
                ops::restore(services, paths, rest, out)
            }),
        ),
        ["backup", "check", rest @ ..] if rest.len() <= 1 => {
            let depth = match rest {
                [] => Ok(None),
                ["--full"] => Ok(Some(crate::borgcheck::Depth::Full)),
                ["--quick"] => Ok(Some(crate::borgcheck::Depth::Quick)),
                [other, ..] => Err(*other),
            };
            match depth {
                Err(other) => wrong_usage(err, "backup", &["check", other]),
                Ok(depth) => finish(
                    err,
                    with_root(paths, owner, debug, clock, |services| {
                        ops::borg_check(services, paths, clock, depth)
                    }),
                ),
            }
        }
        ["offsite"] | ["offsite", "serve" | "check"] => {
            // Bare `offsite` is the read-only rehearsal, as the help says.
            let serve = words.get(1) == Some(&"serve");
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
                ["alert", text @ ..] => (
                    Some(crate::notify::Level::Alert(crate::notify::Why::ServiceDown)),
                    text.first(),
                ),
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
        [
            "notify",
            "send",
            level @ ("info" | "both" | "alert"),
            subject,
            text @ ..,
        ] if text.len() <= 1 => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                let text = text.first().copied().unwrap_or("");
                ops::notify_send(&services, paths, clock, level, subject, text)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["notify", "history", rest @ ..] => {
            let days = match rest {
                [] => Some(7),
                [word] => crate::sent::days(word),
                _ => None,
            };
            let Some(days) = days else {
                return wrong_usage(err, "notify", &words[1..]);
            };
            let result = crate::history::History::open(&paths.history_db())
                .and_then(|history| crate::sent::report(&history, &clock.zone, clock.now, days))
                .and_then(|text| Ok(write!(out, "{text}")?));
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["notify", "nightly-sample"] => finish(
            err,
            with_root(paths, owner, debug, clock, |services| {
                ops::nightly_sample(services, paths, clock)
            }),
        ),
        ["web", "update"] => finish(
            err,
            with_root(paths, owner, debug, clock, |services| {
                ops::web_update(services, paths, clock)
            }),
        ),
        ["web", "space"] => finish(
            err,
            with_root(paths, owner, debug, clock, |services| {
                ops::web_space(services, paths, clock)
            }),
        ),
        ["web", "enroll", rest @ ..] if matches!(rest, [] | ["--new"]) => finish(
            err,
            with_root(paths, owner, debug, clock, |services| {
                ops::web_enroll(services, paths, !rest.is_empty(), out)
            }),
        ),
        ["web", "feed"] => finish(
            err,
            require_root(owner).and_then(|()| ops::web_feed(paths, clock)),
        ),
        ["web", "gate"] => finish(err, crate::web::gate::run()),
        ["boot", "recover"] => finish(
            err,
            with_root(paths, owner, debug, clock, |services| {
                ops::boot_recover(services, paths, clock)
            }),
        ),
        ["status", flags @ ..] if flags.contains(&"--state") => {
            if !flags.iter().all(|f| matches!(*f, "--state" | "--json")) {
                return wrong_usage(err, "status", flags);
            }
            match require_root(owner) {
                Ok(()) => {
                    let text = crate::stateview::show(paths, flags.contains(&"--json"));
                    let _ = out.write_all(text.as_bytes());
                    0
                }
                Err(error) => fail(err, &error),
            }
        }
        ["watch"] => match require_root(owner) {
            Ok(()) => {
                crate::watch::follow(
                    paths,
                    out,
                    &|| jiff::Timestamp::now().as_second(),
                    &std::thread::sleep,
                );
                0
            }
            Err(error) => fail(err, &error),
        },
        ["status"] | ["status", "--json"] => {
            let json = words.len() == 2;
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
        // From udev, before anything is mounted: no configuration, no log.
        ["storage", "superblocks", uuid] => {
            if owner == OwnerCheck::Root && !rustix::process::geteuid().is_root() {
                let _ = writeln!(err, "axiom: ERROR: This operation must be run as root.");
                return 2;
            }
            match crate::superblocks::record(paths, uuid) {
                Ok(()) => 0,
                Err(error) => {
                    let _ = writeln!(err, "axiom: ERROR: {error}.");
                    1
                }
            }
        }
        [
            "storage",
            "pull" | "scrub" | "rejoin" | "mount" | "defrag" | "balance",
        ]
        | [
            "storage",
            "pull" | "scrub" | "rejoin" | "defrag" | "balance",
            "--dry-run",
        ]
        | ["disk-check", "--boot"] => {
            if owner == OwnerCheck::Root && !rustix::process::geteuid().is_root() {
                let _ = writeln!(err, "axiom: ERROR: This operation must be run as root.");
                return 2;
            }
            // `storage <job> [flags]` or `disk-check --boot`.
            let (command, rest) = if words[0] == "storage" {
                (words[1], &words[2..])
            } else {
                ("disk-check", &words[1..])
            };
            let code = ops::storage(paths, clock, owner, debug, command, rest, err);
            u8::try_from(code).unwrap_or(1)
        }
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
                let style = if json {
                    crate::ui::Style::PLAIN
                } else {
                    crate::ui::Style::stdout()
                };
                ops::schedule(paths, owner, debug, clock, rest, style, target)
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
        ["snapshot", rest @ ..]
            if !matches!(
                rest,
                [] | ["list" | "create"] | ["rollback", _] | ["rollback", _, "--yes"]
            ) =>
        {
            wrong_usage(err, "snapshot", rest)
        }
        ["snapshot", rest @ ..] => finish(
            err,
            with_root(paths, owner, debug, clock, |services| {
                ops::snapshot_command(services, paths, clock, rest, out)
            }),
        ),
        ["health"] | ["health", "status"] => match crate::health::show(paths, &clock.zone, out) {
            Ok(()) => 0,
            Err(error) => fail(err, &crate::error::Error::failure(error.to_string())),
        },
        ["monitor", rest @ ..] => monitor_command(rest, paths, owner, clock, debug, out, err),
        ["history", "show", rest @ ..] => history_show(rest, paths, owner, clock, out, err),
        ["history"] | ["history", "status"] => history_status(paths, owner, clock, out, err),
        // The job names of `axiom schedule` are no commands; say what is meant.
        [job @ ("storage-pull" | "storage-scrub" | "storage-defrag" | "storage-balance")] => {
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
            let named = words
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

/// `updates` on a machine without the server role: the apt block alone.
fn pi_updates(
    words: &[&str],
    paths: &Paths,
    owner: OwnerCheck,
    debug: bool,
    clock: &Clock,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let dry = match words {
        ["updates", "simulate"] => true,
        ["updates", "run", rest @ ..] => {
            let dry = rest.last() == Some(&"--dry-run");
            let kinds = &rest[..rest.len() - usize::from(dry)];
            match crate::updates::Kinds::parse(kinds) {
                Ok(kinds) if kinds.system => dry,
                Ok(_) => {
                    let _ = writeln!(err, "axiom: ERROR: This machine has no containers.");
                    return 2;
                }
                Err(usage) => return wrong_usage(err, "updates", &[usage.as_str()]),
            }
        }
        _ => {
            let _ = writeln!(
                err,
                "axiom: ERROR: On this machine there are only 'updates run' and 'updates simulate'."
            );
            return 2;
        }
    };
    finish(
        err,
        with_root(paths, owner, debug, clock, |services| {
            ops::apt_command(services, paths, clock, dry, out)
        }),
    )
}

/// `check --config`: the configuration and the lists (V-255).
fn check_config(
    paths: &Paths,
    owner: OwnerCheck,
    debug: bool,
    clock: &Clock,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let code = config_validate(paths, owner, out, err);
    if code != 0 {
        return code;
    }
    finish(
        err,
        ops::services(paths, owner, debug, clock)
            .and_then(|services| ops::lists_validate(&services, paths, owner, false)),
    )
}

/// The page of the command, then what was wrong.
pub(super) fn wrong_usage(err: &mut dyn Write, name: &str, rest: &[&str]) -> u8 {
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
pub(super) fn status_remark(clock: &Clock, out: &mut dyn Write) {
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
pub(super) fn dry_run_command(words: &[&str]) -> Option<crate::dryrun::Command> {
    use crate::dryrun::Command;
    match words {
        ["backup", "run"] => Some(Command::Backup),
        ["updates", "run", rest @ ..] => crate::updates::Kinds::parse(rest)
            .ok()
            .map(|kinds| Command::UpdatesRun { kinds }),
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

/// `aio status|backup` and `updates run|simulate|history`: the commands
/// that need root and the production services.
pub(super) fn root_command(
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
            ["aio", "backup", "--own"] => {
                ops::aio_own_backup(&services, paths, clock).map(|()| true)
            }
            [verb @ ("start" | "stop"), what] => match ops::Target::parse(what) {
                Some(target) => ops::switch(&services, paths, clock, *verb == "start", target, out)
                    .map(|()| true),
                None => ops::switch_one(&services, paths, clock, *verb == "start", what, out)
                    .map(|()| true),
            },
            ["maintenance", rest @ ..] => {
                ops::maintenance(&services, paths, clock, rest, out).map(|()| true)
            }
            ["restart", what] => ops::restart(&services, paths, clock, what, out).map(|()| true),
            ["updates", "run", rest @ ..] => {
                let kinds =
                    crate::updates::Kinds::parse(rest).map_err(crate::error::Error::usage)?;
                ops::updates_run(&services, paths, clock, kinds).map(|()| true)
            }
            ["updates", "pull"] => ops::updates_pull(&services, paths, clock).map(|()| true),
            ["script", name] => ops::script_run(&services, paths, clock, owner, name),
            ["reboot", "now"] => {
                ops::power(&services, paths, clock, crate::reboot::Power::Restart, out)
                    .map(|()| true)
            }
            ["poweroff"] => {
                ops::power(&services, paths, clock, crate::reboot::Power::Off, out).map(|()| true)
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
                let sub = if *sub == "history" { "rollback" } else { sub };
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
pub(super) fn fail(err: &mut dyn Write, error: &crate::error::Error) -> u8 {
    let _ = writeln!(err, "axiom: ERROR: {error}");
    // V-501: "another run is active" says which one.
    if error.to_string().contains("run is active")
        && let Some(job) = crate::watch::running_here()
    {
        let _ = writeln!(
            err,
            "axiom: Running now: {job}. Look into it: sudo axiom watch"
        );
    }
    error.exit_code()
}

/// The words of a command that the archive records as `cmd` (manual
/// runs only), joined as `<word1>-<word2>`; `nightly` and `setup` count
/// with their first word.
pub(super) fn recorded_command(words: &[&str]) -> Option<String> {
    if words.contains(&"--dry-run") {
        return None;
    }
    let name = match words {
        ["nightly", ..] => "nightly".to_owned(),
        ["setup", ..] => "setup".to_owned(),
        ["backup", "run"] => "backup-run".to_owned(),
        ["updates", "run"] => "updates-run".to_owned(),
        ["reboot", "run", ..] if !words.contains(&"--test") => "reboot-run".to_owned(),
        ["reboot", "now"] => "reboot-now".to_owned(),
        ["poweroff"] => "poweroff".to_owned(),
        ["restore", "nextcloud", ..] => "restore-nextcloud".to_owned(),
        ["aio", "backup"] | ["aio", "backup", "--own"] => "aio-backup".to_owned(),
        [verb @ ("start" | "stop" | "restart"), what] => format!("{verb}-{what}"),
        ["apps", "update", ..] => "apps-update".to_owned(),
        ["boot", "recover"] => "boot-recover".to_owned(),
        ["snapshot", sub @ ("create" | "rollback"), ..] => format!("snapshot-{sub}"),
        ["config", "sync"] => "config-sync".to_owned(),
        ["backup", "check", ..] => "borg-check".to_owned(),
        ["web", "enroll", ..] => "web-enroll".to_owned(),
        ["health", "accept"] => "health-accept".to_owned(),
        ["monitor", sub @ ("hold" | "release"), ..] => format!("monitor-{sub}"),
        ["self-update"] => "self-update".to_owned(),
        ["self-update", "--rollback"] => "self-update-rollback".to_owned(),
        ["schedule", _, "once", ..] => "schedule-once".to_owned(),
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
pub(super) fn parse_setup(flags: &[&str]) -> Option<(bool, Option<crate::roles::Roles>)> {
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
pub(super) fn confirm_nightly(out: &mut dyn Write) -> bool {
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

pub(super) fn is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// Records a manual command in the history archive: as root, from a
/// terminal or `sudo`, never inside the nightly run.
pub(super) fn record_command(words: &[&str], paths: &Paths, owner: OwnerCheck, clock: &Clock) {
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

pub(super) fn require_root(owner: OwnerCheck) -> crate::error::Result<()> {
    if owner == OwnerCheck::Root && !rustix::process::geteuid().is_root() {
        return Err(crate::error::Error::usage(
            "This operation must be run as root.",
        ));
    }
    Ok(())
}

pub(super) fn history_status(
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

pub(super) fn history_show(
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

pub(super) fn monitor_command(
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
    ) && !matches!(args, ["mute" | "unmute" | "dismiss", _, ..])
    {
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
            [verb @ ("mute" | "unmute" | "dismiss"), words @ ..] => {
                require_root(owner)?;
                // As `monitor status` prints a key, with spaces, or as one.
                let key = words.join(":");
                let text = crate::monitor::muted::command(paths, verb, &key, clock.now)?;
                let _ = writeln!(out, "{text}");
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
                let services = ops::services(paths, owner, debug, clock).inspect_err(|error| {
                    if args.len() == 1 {
                        ops::invalid_config(paths, clock, debug, error);
                    }
                })?;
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

pub(super) fn config_validate(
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
            for key in config.plain_urls() {
                let _ = writeln!(
                    err,
                    "axiom: WARN: {key} uses http:// to another machine: the token goes in clear text."
                );
            }
            let bad = config.out_of_range();
            if !bad.is_empty() {
                let _ = writeln!(
                    err,
                    "axiom: ERROR: Configuration is invalid ({} problem(s)):\n  {}",
                    bad.len(),
                    bad.join("\n  ")
                );
                return 3;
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

/// Runs `job` as root with the production services (V-208: the wrapper that
/// most commands repeated).
fn with_root<T>(
    paths: &Paths,
    owner: OwnerCheck,
    debug: bool,
    clock: &Clock,
    job: impl FnOnce(&ops::Services) -> crate::error::Result<T>,
) -> crate::error::Result<T> {
    require_root(owner)?;
    let services = ops::services(paths, owner, debug, clock)?;
    job(&services)
}

/// The exit code of a command that has nothing to say but its error.
fn finish(err: &mut dyn Write, result: crate::error::Result<()>) -> u8 {
    match result {
        Ok(()) => 0,
        Err(error) => fail(err, &error),
    }
}

/// Runs `job` as root and prints the line it returns (no services needed).
fn with_root_text(
    _paths: &Paths,
    owner: OwnerCheck,
    out: &mut dyn Write,
    job: impl FnOnce() -> crate::error::Result<String>,
) -> crate::error::Result<()> {
    require_root(owner)?;
    let line = job()?;
    let _ = writeln!(out, "{line}");
    Ok(())
}
