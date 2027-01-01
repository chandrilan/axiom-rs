//! What shows the state.

use super::skip::forecast_skip;
use super::{
    Call, OwnerCheck, Write, fail, forecast_reset, help, history_show, history_status,
    monitor_command, ops, require_root, status_remark, wrong_usage,
};

/// status and watch.
pub(super) fn state(call: &Call<'_>, out: &mut dyn Write, err: &mut dyn Write) -> Option<u8> {
    let Call {
        words,
        paths,
        owner,
        debug,
        clock,
        ..
    } = *call;
    Some(match words {
        ["status", flags @ ..] if flags.contains(&"--state") => {
            if !flags.iter().all(|f| matches!(*f, "--state" | "--json")) {
                return Some(wrong_usage(err, "status", flags));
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
        ["watch", job] => match require_root(owner) {
            Ok(()) => {
                let services = ops::services(paths, owner, debug, clock).ok();
                let scrub = || match (&services, *job) {
                    (Some(services), "storage-scrub") => {
                        crate::pi::scrub::how_far(services.runner.as_ref())
                    }
                    _ => Vec::new(),
                };
                let found = crate::watch::follow_job(paths, job, out, &std::thread::sleep, &scrub);
                u8::from(!found)
            }
            Err(error) => fail(err, &error),
        },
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
        _ => return None,
    })
}

/// the timer and the versions.
pub(super) fn timer(call: &Call<'_>, out: &mut dyn Write, err: &mut dyn Write) -> Option<u8> {
    let Call {
        words,
        paths,
        owner,
        debug,
        clock,
        ..
    } = *call;
    Some(match words {
        ["tick", rest @ ..] => {
            if !matches!(rest, [] | ["--dry-run"]) {
                let _ = writeln!(
                    err,
                    "axiom: tick is for the systemd timer and takes only --dry-run; try \"axiom schedule check\"."
                );
                return Some(2);
            }
            if owner == OwnerCheck::Root && !rustix::process::geteuid().is_root() {
                let _ = writeln!(err, "axiom: {}", crate::tick::not_root().message());
                return Some(2);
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
        _ => return None,
    })
}

/// health, monitor, history and the job names.
pub(super) fn records(call: &Call<'_>, out: &mut dyn Write, err: &mut dyn Write) -> Option<u8> {
    let Call {
        words,
        paths,
        owner,
        debug,
        clock,
        ..
    } = *call;
    Some(match words {
        ["health"] | ["health", "status"] => match crate::health::show(paths, &clock.zone, out) {
            Ok(()) => 0,
            Err(error) => fail(err, &crate::error::Error::failure(error.to_string())),
        },
        ["monitor", rest @ ..] => monitor_command(rest, paths, owner, clock, debug, out, err),
        ["history", "forecast-reset", rest @ ..] => {
            forecast_reset(rest, paths, owner, clock, out, err)
        }
        ["history", "forecast-skip", rest @ ..] => {
            forecast_skip(rest, paths, owner, clock, out, err)
        }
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
        _ => return None,
    })
}
