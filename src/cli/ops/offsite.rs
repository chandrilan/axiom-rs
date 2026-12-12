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
    let settings = crate::offsite::Settings::from_config(&services.config)?;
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

/// `axiom offsite-pi pull|scrub|disk-check` on the Raspberry Pi; returns the
/// exit status of the script.
pub(in crate::cli) fn offsite_pi(
    paths: &Paths,
    clock: &Clock,
    owner: OwnerCheck,
    command: &str,
    rest: &[&str],
    err: &mut dyn Write,
) -> i32 {
    let who = match command {
        "pull" => "pull",
        "scrub" => "scrub",
        _ => "disk-check",
    };
    let env = match crate::pi::read_env(
        &paths.root().join("etc/offsite-backup.env"),
        who,
        owner == OwnerCheck::Root,
    ) {
        Ok(env) => env,
        Err(hint) => {
            let _ = writeln!(err, "{hint}");
            return 2;
        }
    };
    let url = env.get("SHOUTRRR_URL").cloned().unwrap_or_default();
    if url.is_empty() {
        let _ = writeln!(
            err,
            "offsite-{who}: SHOUTRRR_URL is not set in /etc/offsite-backup.env."
        );
        return 2;
    }
    let runner = crate::exec::SystemRunner::default();
    let send = crate::pi::shoutrrr_sender(&runner, &url);
    let say = |line: &str| eprintln_line(line);
    let now = || Timestamp::now().as_second();
    let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
    let pi = crate::pi::Pi {
        root: paths.root().to_path_buf(),
        runner: &runner,
        zone: clock.zone.clone(),
        clock: &now,
        sleep: &sleep,
        send: &send,
        say: &say,
    };
    match command {
        "pull" => pi.pull(),
        "scrub" => pi.scrub(rest),
        _ => pi.disk_check(rest == ["--boot"]),
    }
}
