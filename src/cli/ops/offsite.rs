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
            let _ = writeln!(err, "axiom: {}", error.message());
            return i32::from(error.exit_code());
        }
    };
    let roles = services.config.roles();
    if command != "disk-check" && !roles.has(crate::roles::Role::Storage) {
        let _ = writeln!(
            err,
            "axiom: storage {command} needs the role storage-node; this machine has: {roles}."
        );
        return 2;
    }
    let http = crate::notify::UreqHttp::new();
    let facts = crate::record::Facts::from_env(paths);
    let notifier = match super::notifier(&services, paths, &http, &facts) {
        Ok(notifier) => notifier,
        Err(error) => {
            let _ = writeln!(err, "axiom: {}", error.message());
            return i32::from(error.exit_code());
        }
    };
    let send = |message: &str| {
        // The headline is the first line; good news goes to the info room,
        // everything else to the alert room.
        let (subject, text) = message.split_once('\n').unwrap_or((message, ""));
        // Good news is no message of the Pi (V-082): the nightly message of the
        // server says "Offsite ✔" when the pull was served.
        if message.starts_with("✅") || message.starts_with("ℹ") {
            eprintln_line(subject);
            return true;
        }
        let level = crate::notify::Level::Alert;
        crate::notify::Notify::notify_direct(&notifier, level, subject, text, None)
            != crate::notify::Channel::None
    };
    let say = |line: &str| eprintln_line(line);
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
            let _ = writeln!(err, "axiom: {}", error.message());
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
    match command {
        "pull" if rest == ["--dry-run"] => pi.pull_dry(),
        "pull" if rest.is_empty() => note("pull", pi.pull()),
        "pull" => {
            let _ = writeln!(err, "axiom: storage pull takes only --dry-run.");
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
        _ => pi.disk_check(rest == ["--boot"]),
    }
}
