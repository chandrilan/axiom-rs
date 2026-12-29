//! The program itself and its setup.

use super::{
    Call, Write, check_config, config_validate, dry_run_command, fail, finish, help, ops,
    parse_setup, require_root, with_root, wrong_usage,
};

/// help, version and dry runs.
pub(super) fn manage(call: &Call<'_>, out: &mut dyn Write, err: &mut dyn Write) -> Option<u8> {
    let Call {
        words,
        paths,
        owner,
        debug,
        clock,
        ..
    } = *call;
    Some(match words {
        [] | ["help" | "--help" | "-h"] => {
            let _ = write!(out, "{}", help::overview(crate::roles::Roles::read(paths)));
            0
        }
        ["completion", "bash"] => crate::cli::completion::print(paths, out),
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
        _ => return None,
    })
}

/// update, setup, checks and the health run.
pub(super) fn install(call: &Call<'_>, out: &mut dyn Write, err: &mut dyn Write) -> Option<u8> {
    let Call {
        words,
        paths,
        owner,
        debug,
        clock,
        ..
    } = *call;
    Some(match words {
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
                return Some(wrong_usage(err, "self-update", rest));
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
        _ => return None,
    })
}
