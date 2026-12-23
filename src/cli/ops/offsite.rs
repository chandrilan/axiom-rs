//! Offsite pull and Pi runs.

use super::{
    Clock, Locks, OwnerCheck, PRODUCTION_PATH, Paths, Result, Services, Timestamp, Write,
    check_private_dirs, eprintln_line, has_tool, with_env,
};

/// `axiom offsite serve` (the forced command of `backup-puller`) and
/// `axiom offsite check`.
pub(in crate::cli) fn offsite(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    owner: OwnerCheck,
    serve: bool,
    out: &mut dyn Write,
) -> Result<()> {
    let mut tools = vec!["mountpoint", "timeout"];
    if serve {
        tools.extend(["mount", "umount", "rrsync"]);
    }
    crate::exec::require_tools(PRODUCTION_PATH, &tools)?;
    check_private_dirs(paths)?;
    let settings = crate::offsite::Settings::from_config(&services.config, paths)?;
    let hostname = services
        .config
        .text("HOSTNAME")
        .unwrap_or_default()
        .to_owned();
    let locks = Locks::open(paths.lock_dir())?;
    with_env(services, paths, clock, |env| {
        let now = || Timestamp::now().as_second();
        let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
        let offsite = crate::offsite::Offsite {
            env,
            locks: &locks,
            settings,
            hostname: &hostname,
            owner,
            sleep: &sleep,
            clock: &now,
        };
        if serve {
            let sudo_user = std::env::var("SUDO_USER").ok();
            let request = std::env::var("SSH_ORIGINAL_COMMAND").ok();
            if let Some(answer) = offsite.state_answer(sudo_user.as_deref(), request.as_deref()) {
                writeln!(out, "{answer}")
                    .map_err(|e| crate::error::Error::failure(e.to_string()))?;
                return Ok(());
            }
            offsite.serve(
                std::env::var("SUDO_USER").ok().as_deref(),
                std::env::var("SSH_ORIGINAL_COMMAND").ok().as_deref(),
                &crate::offsite::monitor_last_run(paths),
            )
        } else {
            offsite.check(has_tool("rrsync"), out)
        }
    })?
}

/// `axiom storage pull|scrub` and `axiom disk-check` (V-078): the jobs of a
/// storage-node. They read the common configuration; the messages go out
/// through the notifier like every other message of AXIOM. Returns the exit
/// status of the job.
#[allow(clippy::too_many_lines)]
pub(in crate::cli) fn storage(
    paths: &Paths,
    clock: &Clock,
    owner: OwnerCheck,
    debug: bool,
    command: &str,
    rest: &[&str],
    err: &mut dyn Write,
) -> i32 {
    let services = match super::services(paths, owner, debug, clock) {
        Ok(services) => services,
        Err(error) => {
            let _ = writeln!(err, "axiom: ERROR: {}", error.message());
            return i32::from(error.exit_code());
        }
    };
    let roles = services.config.roles();
    if command != "disk-check" && !roles.has(crate::roles::Role::Storage) {
        let _ = writeln!(
            err,
            "axiom: ERROR: storage {command} needs the role storage-node; this machine has: {roles}."
        );
        return 2;
    }
    let http = crate::notify::UreqHttp::new();
    let facts = crate::record::Facts::from_env(paths);
    let notifier = match super::notifier(&services, paths, &http, &facts) {
        Ok(notifier) => notifier,
        Err(error) => {
            let _ = writeln!(err, "axiom: ERROR: {}", error.message());
            return i32::from(error.exit_code());
        }
    };
    let hostname = services.config.text("HOSTNAME").unwrap_or_default();
    // Warnings go to the alert room, an all-clear to the info room; good news
    // is no message of the Pi, the server's nightly message says it (V-189).
    let send = |raw: &str| {
        let stamp = crate::timefmt::format_epoch(
            Timestamp::now().as_second(),
            &clock.zone,
            "%Y-%m-%d %H:%M",
        );
        let Some(message) = crate::pi::message::layout(raw, hostname, &stamp) else {
            eprintln_line(raw.lines().next().unwrap_or_default());
            return true;
        };
        crate::notify::Notify::notify_direct(
            &notifier,
            message.level,
            &message.subject,
            &message.text,
            Some(&message.html),
        ) != crate::notify::Channel::None
    };
    let reason = std::cell::RefCell::new(String::new());
    let say = |text: &str| {
        eprintln_line(text);
        keep_reason(&mut reason.borrow_mut(), text);
    };
    let now = || Timestamp::now().as_second();
    let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
    let mount = services
        .config
        .text("STORAGE_MOUNT")
        .unwrap_or(crate::pi::MOUNT)
        .to_owned();
    let link = match crate::pi::Link::from_config(&services.config) {
        Ok(link) => link,
        Err(error) => {
            let _ = writeln!(err, "axiom: ERROR: {}", error.message());
            return i32::from(error.exit_code());
        }
    };
    let pi = crate::pi::Pi {
        root: paths.root().to_path_buf(),
        mount: &mount,
        runner: services.runner.as_ref(),
        zone: clock.zone.clone(),
        clock: &now,
        sleep: &sleep,
        link,
        knock: &crate::pi::ports::knock,
        send: &send,
        say: &say,
    };
    // The end of a real pull or scrub is noted for `axiom status`.
    let note = |kind: &str, code: i32| {
        if code != crate::pi::EXIT_BUSY {
            crate::recovery::status::extras::record_pi_run(paths, kind, code, now());
        }
        code
    };
    let code = match command {
        "pull" if rest == ["--dry-run"] => pi.pull_dry(),
        "pull" if rest.is_empty() => {
            let code = note("pull", pi.pull());
            pull_exit(code, std::env::var_os("AXIOM_TICK_JOB").is_some())
        }
        "pull" => {
            let _ = writeln!(err, "axiom: ERROR: storage pull takes only --dry-run.");
            2
        }
        "scrub" if rest.is_empty() => note("scrub", pi.scrub(rest)),
        "scrub" => pi.scrub(rest),
        "accept" => {
            crate::monitor::checks::accept_disk_values(paths);
            eprintln_line(
                "The SMART and Btrfs readings of the backup disk are the accepted values now.",
            );
            0
        }
        _ => pi.boot_report(),
    };
    if code != 0 {
        crate::log::note_error(&crate::redact::Redactor::new().apply(&reason.borrow()));
    }
    code
}

/// V-312: keeps the line that says why a job failed; a word about the evidence
/// or the delivery after it does not replace it.
fn keep_reason(reason: &mut String, text: &str) {
    let failed = text.lines().find(|line| line.contains("FAILED"));
    let first = text.lines().next().filter(|_| !reason.contains("FAILED"));
    if let Some(line) = failed.or(first) {
        line.clone_into(reason);
    }
}

/// The exit status of a pull. It counts its failures and alerts by itself from
/// the third in a row on (V-188), so for the schedule a failed pull is a
/// finished job: neither the monitor (`job:storage-pull`) nor the safety net
/// may alert earlier or a second time. `axiom status` still says "failed".
fn pull_exit(code: i32, scheduled: bool) -> i32 {
    match code {
        1 | crate::pi::EXIT_RETRY if scheduled => 0,
        crate::pi::EXIT_RETRY => {
            crate::notify::note_known_failure();
            1
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::{keep_reason, pull_exit};

    #[test]
    fn the_reason_of_a_failure_survives_what_is_said_after_it() {
        let mut reason = String::new();
        for text in [
            "10:01:30 scrub started",
            "⚠️ Offsite scrub FAILED: no Btrfs.\nEvidence: /x",
            "offsite-scrub: the report could not be delivered.",
        ] {
            keep_reason(&mut reason, text);
        }
        assert_eq!(reason, "⚠️ Offsite scrub FAILED: no Btrfs.");
    }

    #[test]
    fn a_scheduled_pull_leaves_the_alert_to_its_own_count() {
        assert_eq!(pull_exit(crate::pi::EXIT_RETRY, true), 0);
        assert_eq!(pull_exit(1, true), 0);
        assert_eq!(pull_exit(crate::pi::EXIT_UNDELIVERED, true), 4);
        assert_eq!(pull_exit(crate::pi::EXIT_RETRY, false), 1);
        assert_eq!(pull_exit(0, false), 0);
    }
}
