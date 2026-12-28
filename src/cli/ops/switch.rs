//! `axiom start|stop aio|services|all` (V-178): the plainest way to switch
//! things on and off by hand. It only calls the blocks that already exist
//! (the AIO start and stop of `Control`, `docker compose up -d` and `down`
//! of the managed projects) under the maintenance lock, and sets or removes
//! the monitor hold so that a stop by hand is no alarm.

use super::{
    Clock, Error, Locks, PRODUCTION_PATH, Paths, Result, Services, check_private_dirs, with_env,
};
use crate::aio::control::{Control, Held, PROJECT};
use crate::exec::Command;
use crate::lists::{self, List};
use crate::lock::Mode;
use crate::maintenance::By;
use crate::services::{COMPOSE_LIMIT, STOP_TIMEOUT, project_name};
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
#[allow(clippy::too_many_lines)]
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
                if ok && start {
                    crate::maintenance::uncover(env, &[project_name(file)]);
                }
                lines.push(format!("{} {file}", if ok { "ok:    " } else { "FAILED:" }));
                bad |= !ok;
            }
            bad
        };
        if start {
            if target.services() {
                failed |= projects(&compose, &mut lines);
            }
            if aio {
                start_aio(env, &control, &proof, &mut lines, &mut failed);
            }
        } else {
            let mut reversed: Vec<String> = Vec::new();
            if target.services() {
                reversed = compose.iter().rev().cloned().collect();
                // V-415: the proxy stays to say that the services are stopped.
                if let Some(proxy) = crate::maintenance::proxy_project(env)
                    && crate::maintenance::possible(env)
                {
                    reversed.retain(|file| project_name(file) != proxy);
                    let names: Vec<String> = reversed.iter().map(|f| project_name(f)).collect();
                    crate::maintenance::cover_stopping(env, now(), By::Hand, &names);
                    lines.push(format!(
                        "ok:     {proxy} keeps running and serves the maintenance page."
                    ));
                }
            }
            // V-546: AIO and the service groups stop side by side.
            let mut groups = crate::services::groups_of(env, &compose);
            for lane in &mut groups {
                lane.reverse();
                lane.retain(|file| reversed.contains(file));
            }
            let (down, stopped) = std::thread::scope(|scope| {
                let down = scope.spawn(|| {
                    crate::services::side_by_side(&groups, |lane| {
                        lane.iter()
                            .map(|file| {
                                let ok = env
                                    .runner
                                    .run(&project(false, file))
                                    .is_ok_and(|o| o.success());
                                (file.clone(), ok)
                            })
                            .collect()
                    })
                });
                let stopped = aio.then(|| {
                    let lock = locks
                        .repository("aio-borg", Mode::Exclusive)
                        .map_err(|e| e.message().to_owned())?
                        .ok_or_else(|| {
                            "The AIO Borg repository is busy (a backup or check runs); AIO was not stopped."
                                .to_owned()
                        })?;
                    let held = Held::new(&proof, &lock).map_err(|e| e.message().to_owned())?;
                    control.stop(held)
                });
                (down.join().unwrap_or_default(), stopped)
            });
            match stopped {
                Some(Ok(text)) => {
                    crate::maintenance::keep(env, &[PROJECT.to_owned()]);
                    lines.push(format!("ok:     {text}"));
                }
                Some(Err(reason)) => {
                    failed = true;
                    lines.push(format!("FAILED: {reason}"));
                }
                None => {}
            }
            for (file, ok) in down {
                lines.push(format!("{} {file}", if ok { "ok:    " } else { "FAILED:" }));
                failed |= !ok;
            }
        }
        crate::maintenance::end_run(env);
    })?;
    for line in &lines {
        let _ = writeln!(out, "{line}");
    }
    after(paths, clock, (start, failed), target, out)?;
    if start {
        note_by_hand(paths, out);
    }
    if failed {
        return Err(Error::failure(if start {
            "Not everything could be started; see the lines above."
        } else {
            "Not everything could be stopped; see the lines above."
        }));
    }
    Ok(())
}

fn start_aio(
    env: &crate::job::Env<'_>,
    control: &Control<'_>,
    proof: &crate::lock::MaintenanceLock,
    lines: &mut Vec<String>,
    failed: &mut bool,
) {
    if control.inspect().state.ready() {
        crate::maintenance::uncover(env, &[PROJECT.to_owned()]);
        lines.push("ok:     AIO is already running.".to_owned());
        return;
    }
    match control.start(proof) {
        Ok(text) => lines.push(format!("ok:     {text}")),
        Err(reason) => {
            *failed = true;
            lines.push(format!("FAILED: {reason}"));
        }
    }
}

/// A page set by hand is not taken down by a start.
fn note_by_hand(paths: &Paths, out: &mut dyn Write) {
    let set = crate::maintenance::by_hand(paths);
    if !set.is_empty() {
        let _ = writeln!(
            out,
            "note:   The maintenance page set by hand for {} stays; take it down with 'axiom maintenance off'.",
            set.join(", ")
        );
    }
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
    let names: Vec<String> = compose.iter().map(|f| project_name(f)).collect();
    let Some(file) = compose.iter().find(|f| project_name(f) == name) else {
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
            let projects = [name.to_owned()];
            if !start {
                let _ = crate::monitor::stopped::set(paths, Some(name), true);
                crate::maintenance::cover_stopping(env, clock.now, By::Hand, &projects);
            }
            done = env
                .runner
                .run(&project(start, file))
                .is_ok_and(|o| o.success());
            if done == start {
                // Started, or not stopped after all.
                crate::maintenance::uncover(env, &projects);
            }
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
        note_by_hand(paths, out);
    } else {
        let _ = writeln!(
            out,
            "ok:     {file} is stopped. Start again with 'axiom start {name}'."
        );
    }
    Ok(())
}

/// `axiom maintenance`, `axiom maintenance on|off NAME...` (V-415): the page
/// by hand, the one case in which it may stand in front of a running service.
pub(in crate::cli) fn maintenance(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    words: &[&str],
    out: &mut dyn Write,
) -> Result<()> {
    let Some((verb, names)) = words.split_first() else {
        let set = crate::maintenance::by_hand(paths);
        let _ = writeln!(
            out,
            "{}",
            if set.is_empty() {
                "No maintenance page is set by hand.".to_owned()
            } else {
                format!("Maintenance page set by hand for: {}.", set.join(", "))
            }
        );
        return Ok(());
    };
    let on = *verb == "on";
    if on && names.is_empty() {
        return Err(Error::usage(
            "Usage: axiom maintenance on all|NAME|HOST ...",
        ));
    }
    crate::exec::require_tools(PRODUCTION_PATH, &["docker"])?;
    let locks = Locks::open(paths.lock_dir())?;
    let _proof = locks.maintenance()?.ok_or_else(|| {
        crate::notify::note_known_failure();
        Error::failure("Another AXIOM maintenance run is active; nothing was changed.")
    })?;
    check_private_dirs(paths)?;
    let names: Vec<String> = names
        .iter()
        .map(|n| if *n == "aio" { PROJECT } else { n }.to_owned())
        .collect();
    with_env(services, paths, clock, |env| {
        if on {
            crate::maintenance::set_by_hand(env, &names)
        } else {
            crate::maintenance::lift_by_hand(env, &names)
        }
    })??;
    let set = crate::maintenance::by_hand(paths);
    let _ = writeln!(
        out,
        "ok:     {}",
        if set.is_empty() {
            "No maintenance page is set by hand any more.".to_owned()
        } else {
            format!(
                "Maintenance page set for {}. It stays until 'axiom maintenance off'.",
                set.join(", ")
            )
        }
    );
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
