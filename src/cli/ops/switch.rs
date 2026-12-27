//! `axiom start|stop aio|services|all` (V-178): the plainest way to switch
//! things on and off by hand. It only calls the blocks that already exist
//! (the AIO start and stop of `Control`, `docker compose up -d` and `down`
//! of the managed projects) under the maintenance lock, and sets or removes
//! the monitor hold so that a stop by hand is no alarm.

use super::{
    Clock, Error, Locks, PRODUCTION_PATH, Paths, Result, Services, check_private_dirs, with_env,
};
use crate::aio::control::{Control, Held};
use crate::exec::Command;
use crate::lists::{self, List};
use crate::lock::Mode;
use crate::services::{COMPOSE_LIMIT, STOP_TIMEOUT};
use std::io::Write;
use std::time::Duration;

/// What a hand switch touches.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::cli) enum Target {
    Aio,
    Services,
    All,
}

impl Target {
    pub(in crate::cli) fn parse(word: &str) -> Option<Self> {
        match word {
            "aio" => Some(Self::Aio),
            "services" => Some(Self::Services),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    /// Whether AIO is part of the switch: with `AIO_ENABLED = false` `all`
    /// leaves it out and `aio` alone is an error (V-298).
    fn with_aio(self, enabled: bool) -> Result<bool> {
        if self == Self::Aio && !enabled {
            return Err(Error::config(crate::aio::SWITCHED_OFF));
        }
        Ok(enabled && self != Self::Services)
    }

    fn services(self) -> bool {
        self != Self::Aio
    }
}

/// `axiom start ...` and `axiom stop ...`.
pub(in crate::cli) fn switch(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    start: bool,
    target: Target,
    out: &mut dyn Write,
) -> Result<()> {
    // V-298: `all` means the services where AIO is switched off.
    let aio = target.with_aio(services.config.aio_enabled())?;
    crate::exec::require_tools(PRODUCTION_PATH, &["docker"])?;
    let locks = Locks::open(paths.lock_dir())?;
    let proof = locks.maintenance()?.ok_or_else(|| {
        crate::notify::note_known_failure();
        Error::failure("Another AXIOM maintenance run is active; nothing was switched.")
    })?;
    // V-257: between two steps of the night the maintenance lock is free.
    if locks.is_held("nightly") {
        crate::notify::note_known_failure();
        return Err(Error::failure(
            "The nightly run is active; nothing was switched. Try again when it has ended.",
        ));
    }
    check_private_dirs(paths)?;
    let compose = lists::entries(paths, &services.logger, List::ManagedCompose, false)?;
    let mut lines: Vec<String> = Vec::new();
    let mut failed = false;
    with_env(services, paths, clock, |env| {
        let sleep = |pause: Duration| std::thread::sleep(pause);
        let now = || jiff::Timestamp::now().as_second();
        let control = Control::new(env, "", &sleep, &now);
        let projects = |files: &[String], lines: &mut Vec<String>| {
            let mut bad = false;
            for file in files {
                let ok = env
                    .runner
                    .run(&project(start, file))
                    .is_ok_and(|o| o.success());
                lines.push(format!("{} {file}", if ok { "ok:    " } else { "FAILED:" }));
                bad |= !ok;
            }
            bad
        };
        if start {
            crate::maintenance::off(env);
            if target.services() {
                failed |= projects(&compose, &mut lines);
            }
            if aio {
                if control.inspect().state.ready() {
                    lines.push("ok:     AIO is already running.".to_owned());
                } else {
                    match control.start(&proof) {
                        Ok(text) => lines.push(format!("ok:     {text}")),
                        Err(reason) => {
                            failed = true;
                            lines.push(format!("FAILED: {reason}"));
                        }
                    }
                }
            }
        } else {
            if aio {
                let stopped = (|| {
                    let lock = locks
                        .repository("aio-borg", Mode::Exclusive)
                        .map_err(|e| e.message().to_owned())?
                        .ok_or_else(|| {
                            "The AIO Borg repository is busy (a backup or check runs); AIO was not stopped."
                                .to_owned()
                        })?;
                    let held = Held::new(&proof, &lock).map_err(|e| e.message().to_owned())?;
                    control.stop(held)
                })();
                match stopped {
                    Ok(text) => lines.push(format!("ok:     {text}")),
                    Err(reason) => {
                        failed = true;
                        lines.push(format!("FAILED: {reason}"));
                    }
                }
            }
            if target.services() {
                let mut reversed: Vec<String> = compose.iter().rev().cloned().collect();
                // V-415: the proxy stays to say that the server is stopped.
                if let Some(proxy) = crate::maintenance::proxy_project(env)
                    && crate::maintenance::on(env, now(), false, None)
                {
                    reversed.retain(|file| crate::services::project_name(file) != proxy);
                    lines.push(format!(
                        "ok:     {proxy} keeps running and serves the maintenance page."
                    ));
                }
                failed |= projects(&reversed, &mut lines);
            }
        }
    })?;
    for line in &lines {
        let _ = writeln!(out, "{line}");
    }
    after(paths, clock, (start, failed), target, out)?;
    if failed {
        return Err(Error::failure(if start {
            "Not everything could be started; see the lines above."
        } else {
            "Not everything could be stopped; see the lines above."
        }));
    }
    Ok(())
}

/// The monitor hold of the switch; after a start of all services none is
/// stopped on purpose any more.
fn after(
    paths: &Paths,
    clock: &Clock,
    (start, failed): (bool, bool),
    target: Target,
    out: &mut dyn Write,
) -> Result<()> {
    hold_or_release(paths, clock, start, target, out);
    if start && !failed && target.services() {
        crate::monitor::stopped::set(paths, None, false)?;
    }
    Ok(())
}

/// `axiom start NAME` and `axiom stop NAME` (V-325): one managed stack. The
/// monitor stays on for everything else; the stopped stack is noted.
pub(in crate::cli) fn switch_one(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    start: bool,
    name: &str,
    out: &mut dyn Write,
) -> Result<()> {
    crate::exec::require_tools(PRODUCTION_PATH, &["docker"])?;
    let compose = lists::entries(paths, &services.logger, List::ManagedCompose, false)?;
    let names: Vec<String> = compose
        .iter()
        .map(|f| crate::services::project_name(f))
        .collect();
    let Some(file) = compose
        .iter()
        .find(|f| crate::services::project_name(f) == name)
    else {
        return Err(Error::usage(format!(
            "There is no managed Compose project '{name}'. Usage: axiom start|stop aio|services|all|NAME; the names: {}.",
            if names.is_empty() {
                "none".to_owned()
            } else {
                names.join(", ")
            }
        )));
    };
    let locks = Locks::open(paths.lock_dir())?;
    let _proof = locks.maintenance()?.ok_or_else(|| {
        crate::notify::note_known_failure();
        Error::failure("Another AXIOM maintenance run is active; nothing was switched.")
    })?;
    if locks.is_held("nightly") {
        crate::notify::note_known_failure();
        return Err(Error::failure(
            "The nightly run is active; nothing was switched. Try again when it has ended.",
        ));
    }
    check_private_dirs(paths)?;
    let mut needed = false;
    let mut done = false;
    with_env(services, paths, clock, |env| {
        // Without the proxy or the login nobody gets back into the cockpit.
        needed = !start
            && (crate::maintenance::proxy_project(env).as_deref() == Some(name)
                || crate::maintenance::login_projects(env)
                    .iter()
                    .any(|p| p == name));
        if !needed {
            // Noted first: the monitor must not report what is being stopped.
            if !start {
                let _ = crate::monitor::stopped::set(paths, Some(name), true);
            }
            done = env
                .runner
                .run(&project(start, file))
                .is_ok_and(|o| o.success());
        }
    })?;
    if needed {
        return Err(Error::failure(format!(
            "{name} serves the cockpit or its login and is not stopped on its own; 'axiom restart {name}' restarts it."
        )));
    }
    if !done {
        let _ = crate::monitor::stopped::set(paths, Some(name), false);
        return Err(Error::failure(format!(
            "{file} could not be {}; see 'docker compose -f {file} ps'.",
            if start { "started" } else { "stopped" }
        )));
    }
    if start {
        crate::monitor::stopped::set(paths, Some(name), false)?;
        let _ = writeln!(out, "ok:     {file} runs.");
    } else {
        let _ = writeln!(
            out,
            "ok:     {file} is stopped. Start again with 'axiom start {name}'."
        );
    }
    Ok(())
}

/// The switch of one project; a stop gives a database as much time as the
/// backup does (V-191, V-375).
fn project(start: bool, file: &str) -> Command {
    let mut args = vec!["compose", "-f", file];
    if start {
        args.extend(["up", "-d"]);
    } else {
        args.extend(["down", "--timeout", STOP_TIMEOUT]);
    }
    Command::new("docker", &args, COMPOSE_LIMIT)
}

/// The monitor hold that belongs to a switch by hand (V-257).
fn hold_or_release(paths: &Paths, clock: &Clock, start: bool, target: Target, out: &mut dyn Write) {
    if start {
        if let Some(text) = crate::monitor::release_switch(paths) {
            let _ = writeln!(out, "{text}");
        }
    } else if let Ok(text) = crate::monitor::hold_for_switch(paths, &clock.zone, clock.now) {
        let _ = writeln!(
            out,
            "{text} Start again with 'axiom start {}'.",
            match target {
                Target::Aio => "aio",
                Target::Services => "services",
                Target::All => "all",
            }
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{COMPOSE_LIMIT, Target, project};

    #[test]
    fn a_stop_by_hand_waits_as_long_as_the_backup() {
        // V-375
        let stop = project(false, "/opt/docker/db/compose.yaml");
        assert_eq!(
            stop.display(),
            "docker compose -f /opt/docker/db/compose.yaml down --timeout 300"
        );
        assert!(
            COMPOSE_LIMIT.as_secs() > 300,
            "Compose must outlive the wait"
        );
        assert!(project(true, "/x.yaml").display().ends_with(" up -d"));
    }

    #[test]
    fn without_aio_all_means_the_services_and_aio_alone_is_an_error() {
        // V-298
        assert!(Target::All.with_aio(true).unwrap());
        assert!(Target::Aio.with_aio(true).unwrap());
        assert!(!Target::Services.with_aio(true).unwrap());
        assert!(!Target::All.with_aio(false).unwrap());
        assert!(!Target::Services.with_aio(false).unwrap());
        assert_eq!(Target::Aio.with_aio(false).unwrap_err().exit_code(), 3);
    }
}
