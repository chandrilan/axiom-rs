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
    let storage_node = roles.has(crate::roles::Role::Storage);
    if !matches!(
        command,
        "disk-check" | "scrub" | "rejoin" | "mount" | "defrag" | "tidy" | "balance"
    ) && !storage_node
    {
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
        link: link.clone(),
        knock: &crate::pi::ports::knock,
        send: &send,
        say: &say,
    };
    // Every other Btrfs gets the same scrub, under its own name (V-378).
    let scrub_rest = |args: &[&str], done: &str| {
        let chosen = services
            .config
            .text("BTRFS_MOUNTS")
            .filter(|v| !v.is_empty());
        let list = match crate::btrfs::file_systems(services.runner.as_ref(), chosen) {
            Ok(list) => list,
            Err(reason) => {
                let text = format!("⚠️ Btrfs scrub FAILED: {reason}");
                say(&text);
                send(&text);
                return 1;
            }
        };
        let mut worst = 0;
        for fs in list.iter().filter(|fs| fs.mount != done) {
            let named = |raw: &str| send(&named_scrub(raw, &fs.mount));
            let other = crate::pi::Pi {
                root: paths.root().to_path_buf(),
                mount: &fs.mount,
                runner: services.runner.as_ref(),
                zone: clock.zone.clone(),
                clock: &now,
                sleep: &sleep,
                link: link.clone(),
                knock: &crate::pi::ports::knock,
                send: &named,
                say: &say,
            };
            worst = worst.max(other.scrub_in_round(args));
        }
        worst
    };
    // The scrub of one file system, with its report (V-379).
    let scrub_mount = |mount: &str| {
        let named = |raw: &str| send(&named_scrub(raw, mount));
        crate::pi::Pi {
            root: paths.root().to_path_buf(),
            mount,
            runner: services.runner.as_ref(),
            zone: clock.zone.clone(),
            clock: &now,
            sleep: &sleep,
            link: link.clone(),
            knock: &crate::pi::ports::knock,
            send: &named,
            say: &say,
        }
        .scrub(&[])
    };
    let scrub = |args: &[&str]| {
        if !storage_node {
            let code = scrub_rest(args, "");
            pi.end_round();
            return code;
        }
        let own = pi.scrub_in_round(args);
        // A wrong option is said once.
        if own == 2 {
            return own;
        }
        let code = own.max(scrub_rest(args, &mount));
        pi.end_round();
        code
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
        "scrub" if rest.is_empty() && storage_node => note("scrub", scrub(rest)),
        "scrub" if rest.is_empty() || rest == ["--dry-run"] => scrub(rest),
        "scrub" => {
            let _ = writeln!(err, "axiom: ERROR: storage scrub takes only --dry-run.");
            2
        }
        "rejoin" if rest.is_empty() || rest == ["--dry-run"] => rejoin(
            &services,
            paths,
            clock,
            !rest.is_empty(),
            &scrub_mount,
            &say,
        ),
        "rejoin" => {
            let _ = writeln!(err, "axiom: ERROR: storage rejoin takes only --dry-run.");
            2
        }
        "defrag" if rest.is_empty() || rest == ["--dry-run"] => {
            defrag(&services, paths, !rest.is_empty(), &say)
        }
        "defrag" => {
            let _ = writeln!(err, "axiom: ERROR: storage defrag takes only --dry-run.");
            2
        }
        "tidy" if rest.is_empty() || rest == ["--dry-run"] => {
            tidy(&services, paths, clock, !rest.is_empty(), &say)
        }
        "tidy" => {
            let _ = writeln!(err, "axiom: ERROR: storage tidy takes only --dry-run.");
            2
        }
        "mount" if rest.is_empty() => mount_missing(&services, paths, clock, &say),
        "balance" if rest.is_empty() || rest == ["--dry-run"] => {
            // Every Btrfs of this machine; none, none to do.
            let chosen = services
                .config
                .text("BTRFS_MOUNTS")
                .filter(|v| !v.is_empty());
            match crate::btrfs::file_systems(services.runner.as_ref(), chosen) {
                Ok(list) => {
                    for fs in &list {
                        crate::pi::Pi {
                            root: paths.root().to_path_buf(),
                            mount: &fs.mount,
                            runner: services.runner.as_ref(),
                            zone: clock.zone.clone(),
                            clock: &now,
                            sleep: &sleep,
                            link: link.clone(),
                            knock: &crate::pi::ports::knock,
                            send: &send,
                            say: &say,
                        }
                        .balance_exhausted(!rest.is_empty());
                    }
                    0
                }
                Err(reason) => {
                    say(&format!("storage balance: {reason}"));
                    1
                }
            }
        }
        "balance" => {
            let _ = writeln!(err, "axiom: ERROR: storage balance takes only --dry-run.");
            2
        }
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

/// Asks the tick to start `job` again; it tries every minute.
fn later(paths: &Paths, job: &str) {
    let tick = std::env::var("AXIOM_TICK_JOB").ok();
    let new_slot = std::env::var_os("AXIOM_TICK_NEW_SLOT").is_some();
    let now = Timestamp::now().as_second();
    let _ = crate::defer::mark(paths, job, tick.as_deref(), new_slot, now);
}

/// `axiom storage tidy [--dry-run]` (V-654). It never runs beside a
/// defragmentation; what maintenance puts off the tick starts again (V-739).
fn tidy(
    services: &super::Services,
    paths: &Paths,
    clock: &Clock,
    dry: bool,
    say: &dyn Fn(&str),
) -> i32 {
    let locks = match Locks::open(paths.lock_dir()) {
        Ok(locks) => locks,
        Err(error) => {
            say(error.message());
            return i32::from(error.exit_code());
        }
    };
    let Ok(Some(_own)) = locks.acquire(
        "storage-defrag",
        crate::lock::Mode::Exclusive,
        std::time::Duration::ZERO,
    ) else {
        say("storage tidy: a defragmentation is running; this start does nothing.");
        return crate::pi::EXIT_BUSY;
    };
    let busy = || crate::defer::maintenance_wait_reason(paths, &locks);
    if !dry && let Some(reason) = busy() {
        later(paths, "storage-tidy");
        say(&format!("storage tidy: not now, {reason}."));
        return 0;
    }
    if !dry {
        crate::defer::clear(paths, "storage-tidy");
    }
    let words = |text: &str| {
        text.split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let named = words(services.config.text("DEFRAG_FOLDERS").unwrap_or_default());
    let skipped =
        std::fs::read_to_string(paths.state_dir().join(crate::tidy::SKIPPED)).unwrap_or_default();
    let skipped: Vec<String> = skipped.lines().map(str::to_owned).collect();
    let stopped = std::cell::Cell::new(false);
    let stop = || {
        let reason = busy();
        stopped.set(stopped.get() || reason.is_some());
        reason
    };
    let run = crate::tidy::Tidy {
        runner: services.runner.as_ref(),
        say,
        busy: &stop,
    };
    let (lines, code) = match run.run(&named, &skipped, dry) {
        Ok(lines) => (lines, 0),
        Err(reason) => (vec![format!("Tidy FAILED: {reason}")], 1),
    };
    for line in &lines {
        say(line);
    }
    let now = clock.now;
    if stopped.get() {
        later(paths, "storage-tidy");
    }
    // A run that was put off midway keeps what it had rewritten.
    let mut lines = lines;
    for line in crate::tidy::fresh(paths, now) {
        if line.starts_with("Tidy: rewrote") && !lines.contains(&line) {
            lines.push(line);
        }
    }
    if !dry && crate::tidy::keep(paths, &lines, now).is_err() {
        say("storage tidy: the report cannot be kept.");
    }
    code
}

/// `axiom storage defrag [--dry-run]` (V-462). It waits for maintenance to
/// end; the tick tries a deferred run again.
fn defrag(services: &super::Services, paths: &Paths, dry: bool, say: &dyn Fn(&str)) -> i32 {
    let locks = match Locks::open(paths.lock_dir()) {
        Ok(locks) => locks,
        Err(error) => {
            say(error.message());
            return i32::from(error.exit_code());
        }
    };
    let Ok(Some(_own)) = locks.acquire(
        "storage-defrag",
        crate::lock::Mode::Exclusive,
        std::time::Duration::ZERO,
    ) else {
        say("storage defrag: another run is still active; this start does nothing.");
        return crate::pi::EXIT_BUSY;
    };
    let busy = || crate::defer::maintenance_wait_reason(paths, &locks);
    if !dry && let Some(reason) = busy() {
        later(paths, "storage-defrag");
        say(&format!("storage defrag: not now, {reason}."));
        return 0;
    }
    if !dry {
        crate::defer::clear(paths, "storage-defrag");
    }
    let chosen = services
        .config
        .text("BTRFS_MOUNTS")
        .filter(|v| !v.is_empty());
    let record = paths.state_dir().join(crate::defrag::RECORD);
    let code = crate::defrag::Defrag {
        runner: services.runner.as_ref(),
        root: paths.root(),
        record: &record,
        say,
        busy: &busy,
    }
    .run(chosen, dry);
    // Still noted: maintenance cut the pass off.
    if !dry && record.exists() {
        later(paths, "storage-defrag");
    }
    code
}

/// `axiom storage mount`: run by `axiom-mount.service` before Docker.
fn mount_missing(
    services: &super::Services,
    paths: &Paths,
    clock: &Clock,
    say: &dyn Fn(&str),
) -> i32 {
    let run = super::with_env(services, paths, clock, |env| {
        let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
        crate::rejoin::mount_missing(env, &sleep)
    });
    match run.and_then(|inner| inner) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(error) => {
            say(error.message());
            i32::from(error.exit_code())
        }
    }
}

/// `axiom storage rejoin [--dry-run]` (V-379).
#[allow(clippy::too_many_lines)]
fn rejoin(
    services: &super::Services,
    paths: &Paths,
    clock: &Clock,
    dry: bool,
    scrub: &dyn Fn(&str) -> i32,
    say: &dyn Fn(&str),
) -> i32 {
    use crate::rejoin::{Rejoin, Step};
    if !dry && services.config.flag("BTRFS_REJOIN") != Some(true) {
        say("storage rejoin: BTRFS_REJOIN is not set; nothing is done.");
        return 0;
    }
    let chosen = services
        .config
        .text("BTRFS_MOUNTS")
        .filter(|v| !v.is_empty());
    let run = || -> crate::error::Result<i32> {
        let compose = crate::lists::entries(
            paths,
            &services.logger,
            crate::lists::List::ManagedCompose,
            true,
        )?;
        let locks = crate::lock::Locks::open(paths.lock_dir())?;
        let state = crate::state::RunState::new(paths.run_marker());
        super::with_env(services, paths, clock, |env| {
            let now = || Timestamp::now().as_second();
            let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
            let job = Rejoin {
                env,
                state: &state,
                locks: &locks,
                compose: &compose,
                clock: &now,
                sleep: &sleep,
            };
            if dry {
                for line in job.plan(chosen)? {
                    say(&line);
                }
                return Ok(0);
            }
            // V-498: what a run that died left stopped.
            if let Some(_proof) = locks.maintenance()?
                && !job.resume_stopped()
            {
                say("Containers that a rejoin stopped could not be started yet.");
            }
            let mut code = 0;
            for (fs, mut step) in job.look(chosen)? {
                // Held to the end of this file system's turn.
                let _claimed = if matches!(step, Step::Rejoin(_) | Step::Check) {
                    let Some(claim) = crate::rejoin::claim(&locks, &fs.uuid)? else {
                        say(&format!(
                            "{}: another rejoin run is at work on it; nothing to do here.",
                            fs.mount
                        ));
                        continue;
                    };
                    // The other one may just have finished.
                    step = job
                        .look(chosen)?
                        .into_iter()
                        .find(|(f, _)| *f == fs)
                        .map_or(Step::Nothing, |(_, s)| s);
                    Some(claim)
                } else {
                    None
                };
                let ready = match step {
                    Step::Nothing => false,
                    Step::Wait(why) => {
                        say(&format!("{}: {why}.", fs.mount));
                        false
                    }
                    Step::Check => true,
                    Step::Rejoin(_) => {
                        let Some(proof) =
                            locks.maintenance()?.filter(|_| !locks.is_held("nightly"))
                        else {
                            say("Another maintenance run is active; the rejoin waits.");
                            continue;
                        };
                        match job.rejoin(&proof, &fs) {
                            Ok(()) => true,
                            Err(failure) => {
                                let run_id = services.logger.run_id().as_str().to_owned();
                                if let Err(error) = state.conclude(&run_id, failure.ending()) {
                                    services.logger.warn(error.message());
                                }
                                say(failure.error.message());
                                code = 1;
                                false
                            }
                        }
                    }
                };
                // Also after a rejoin that waited for the Borg repository
                // nothing is left to check yet.
                if ready
                    && job
                        .look(chosen)?
                        .iter()
                        .any(|(f, s)| *f == fs && *s == Step::Check)
                {
                    code = code.max(i32::from(!job.check(&fs, scrub)));
                }
            }
            Ok(code)
        })?
    };
    run().unwrap_or_else(|error| {
        say(error.message());
        i32::from(error.exit_code())
    })
}

/// A message of the scrub about another Btrfs than the backup disk of a Pi.
fn named_scrub(raw: &str, mount: &str) -> String {
    raw.replace("Offsite scrub", &format!("Btrfs scrub of {mount}"))
        .lines()
        .map(|line| {
            if line.starts_with("Repair:") {
                "Repair: restore the named files from the backup (\"axiom restore files\")."
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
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
