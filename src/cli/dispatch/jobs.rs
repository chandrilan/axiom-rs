//! The jobs that work on the machine.

use super::{
    Call, OwnerCheck, Write, confirm_nightly, fail, finish, ops, require_root, root_command,
    with_root, with_root_text, wrong_usage,
};

/// containers, power, the night and the storage node.
pub(super) fn jobs(call: &Call<'_>, out: &mut dyn Write, err: &mut dyn Write) -> Option<u8> {
    let Call {
        words,
        paths,
        owner,
        debug,
        clock,
        ..
    } = *call;
    Some(match words {
        ["aio", "status" | "backup"]
        | ["aio", "backup", "--own"]
        | ["updates", "run" | "pull" | "simulate" | "history" | "check"]
        | ["updates", "run", "--only" | "--skip", _]
        | ["reboot", "evaluate" | "run" | "now"]
        | ["reboot", "run", "--test"]
        | ["start" | "stop" | "restart" | "script", _]
        | ["poweroff" | "maintenance"]
        | ["maintenance", "on" | "off", ..] => {
            root_command(words, paths, owner, debug, clock, out, err)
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
        ["boot", "recover"] => finish(
            err,
            with_root(paths, owner, debug, clock, |services| {
                ops::boot_recover(services, paths, clock)
            }),
        ),
        // From udev, before anything is mounted: no configuration, no log.
        ["storage", "superblocks", uuid] => {
            if owner == OwnerCheck::Root && !rustix::process::geteuid().is_root() {
                let _ = writeln!(err, "axiom: ERROR: This operation must be run as root.");
                return Some(2);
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
            "pull" | "scrub" | "rejoin" | "mount" | "defrag" | "tidy" | "balance",
        ]
        | [
            "storage",
            "pull" | "scrub" | "rejoin" | "defrag" | "tidy" | "balance",
            "--dry-run",
        ]
        | ["disk-check", "--boot"] => {
            if owner == OwnerCheck::Root && !rustix::process::geteuid().is_root() {
                let _ = writeln!(err, "axiom: ERROR: This operation must be run as root.");
                return Some(2);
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
        _ => return None,
    })
}

/// backups, offsite and snapshots.
pub(super) fn data(call: &Call<'_>, out: &mut dyn Write, err: &mut dyn Write) -> Option<u8> {
    let Call {
        words,
        paths,
        owner,
        debug,
        clock,
        ..
    } = *call;
    Some(match words {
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
        _ => return None,
    })
}

/// what brings data back.
pub(super) fn restore(call: &Call<'_>, out: &mut dyn Write, err: &mut dyn Write) -> Option<u8> {
    let Call {
        words,
        paths,
        owner,
        debug,
        clock,
        ..
    } = *call;
    Some(match words {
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
        _ => return None,
    })
}
