//! `axiom restart aio|services|all|NAME` (V-369): stop, apply the Compose
//! file again, start, as one command under one lock. A Compose file that
//! Docker does not accept is found before anything is stopped, and once
//! something was stopped it is started again whatever happened in between,
//! also after Ctrl+C.

use super::{
    Clock, Error, Locks, PRODUCTION_PATH, Paths, Result, Services, check_private_dirs, with_env,
};
use crate::aio::State;
use crate::aio::control::{Control, Held, MASTER};
use crate::exec::{Command, LogOptions, run_or_stop};
use crate::job::Env;
use crate::lists::{self, List};
use crate::lock::Mode;
use crate::services::{STOP_TIMEOUT, groups_of, note_moved, project_name, side_by_side};
use crate::signals::CleanupGuard;
use std::io::Write;
use std::time::Duration;

const LIMIT: Duration = Duration::from_mins(10);
/// Where Compose found the project of the master container.
const LABELS: &str = "{{index .Config.Labels \"com.docker.compose.project.config_files\"}}|{{index .Config.Labels \"com.docker.compose.project.working_dir\"}}|{{index .Config.Labels \"com.docker.compose.project\"}}";

/// What shall be restarted.
#[derive(Debug, PartialEq, Eq)]
struct Plan {
    aio: bool,
    /// Compose files in the order in which they are started.
    files: Vec<String>,
}

fn plan(what: &str, managed: Vec<String>, aio: bool) -> Result<Plan> {
    match what {
        "aio" if !aio => Err(Error::config(crate::aio::SWITCHED_OFF)),
        "aio" => Ok(Plan {
            aio,
            files: Vec::new(),
        }),
        "services" => Ok(Plan {
            aio: false,
            files: managed,
        }),
        "all" => Ok(Plan {
            aio,
            files: managed,
        }),
        name => {
            let names: Vec<String> = managed.iter().map(|f| project_name(f)).collect();
            let files: Vec<String> = managed
                .into_iter()
                .filter(|f| project_name(f) == name)
                .collect();
            if files.is_empty() {
                return Err(Error::usage(format!(
                    "There is no managed Compose project '{name}'. Usage: axiom restart aio|services|all|NAME; the names: {}.",
                    if names.is_empty() {
                        "none".to_owned()
                    } else {
                        names.join(", ")
                    }
                )));
            }
            Ok(Plan { aio: false, files })
        }
    }
}

/// The beginning of every `docker compose` call for the master container;
/// `None` if it was not made by Compose.
fn master_project(env: &Env<'_>) -> std::result::Result<Option<Vec<String>>, String> {
    let ask = Command::new(
        "docker",
        &["inspect", "--format", LABELS, MASTER],
        Duration::from_secs(15),
    );
    let out = env
        .runner
        .run(&ask)
        .ok()
        .filter(crate::exec::Output::success)
        .ok_or("the AIO master container cannot be inspected")?;
    let mut parts = out.stdout.trim().split('|');
    let mut next = || {
        parts
            .next()
            .filter(|p| !p.is_empty() && *p != "<no value>")
            .map(str::to_owned)
    };
    let (Some(files), folder, project) = (next(), next(), next()) else {
        return Ok(None);
    };
    let mut args = vec!["compose".to_owned()];
    for (option, value) in [("--project-directory", folder), ("-p", project)] {
        if let Some(value) = value {
            args.extend([option.to_owned(), value]);
        }
    }
    for file in files.split(',') {
        args.extend(["-f".to_owned(), file.to_owned()]);
    }
    Ok(Some(args))
}

fn compose(env: &Env<'_>, project: &[String], verb: &[&str]) -> std::result::Result<(), String> {
    let args: Vec<&str> = project
        .iter()
        .map(String::as_str)
        .chain(verb.iter().copied())
        .collect();
    let out = run_or_stop(
        env.runner,
        env.logger,
        &Command::new("docker", &args, LIMIT),
        LogOptions::default(),
    );
    if out.success() {
        return Ok(());
    }
    let said = out.combined();
    let last = said.lines().rev().find(|l| !l.trim().is_empty());
    Err(last.unwrap_or("no answer").trim().to_owned())
}

struct Restart<'a> {
    env: &'a Env<'a>,
    control: &'a Control<'a>,
    lines: Vec<String>,
    failed: bool,
}

impl Restart<'_> {
    fn note(&mut self, result: std::result::Result<String, String>) -> bool {
        let good = result.is_ok();
        self.failed |= !good;
        self.lines.push(match result {
            Ok(text) => format!("ok:     {text}"),
            Err(text) => format!("FAILED: {text}"),
        });
        good
    }

    fn compose(&self, project: &[String], verb: &[&str]) -> std::result::Result<(), String> {
        compose(self.env, project, verb)
    }

    fn run(&mut self, plan: &Plan, held: Option<Held<'_>>) {
        let of = |file: &String| vec!["compose".to_owned(), "-f".to_owned(), file.clone()];
        let master = if plan.aio {
            match master_project(self.env) {
                Ok(found) => found,
                Err(reason) => {
                    self.note(Err(format!("{reason}; nothing was stopped.")));
                    return;
                }
            }
        } else {
            None
        };
        // Before anything goes down: would it come up again?
        let mut projects: Vec<Vec<String>> = plan.files.iter().map(of).collect();
        projects.extend(master.clone());
        for project in &projects {
            if let Err(reason) = self.compose(project, &["config", "--quiet"]) {
                let file = project.last().cloned().unwrap_or_default();
                self.note(Err(format!("{file} is not usable: {reason}")));
            }
        }
        if self.failed {
            self.lines.push("Nothing was stopped.".to_owned());
            return;
        }
        // V-546: AIO and the service groups stop side by side. A busy AIO is
        // waited for before anything goes down.
        let control = self.control;
        let ready = held.map(|held| control.ready_to_stop().map(|()| held));
        let mut lanes = groups_of(self.env, &plan.files);
        for lane in &mut lanes {
            lane.reverse();
        }
        for file in lanes.iter().flatten() {
            note_moved(self.env, self.now(), &project_name(file), "stop");
        }
        let env = self.env;
        let (down, stopped) = std::thread::scope(|scope| {
            let down = scope.spawn(|| {
                side_by_side(&lanes, |lane| {
                    lane.iter()
                        .map(|file| {
                            let verb = ["down", "--timeout", STOP_TIMEOUT];
                            (file.clone(), compose(env, &of(file), &verb).is_ok())
                        })
                        .collect()
                })
            });
            let stopped = ready.map(|held| held.and_then(|held| control.stop(held)));
            (down.join().unwrap_or_default(), stopped)
        });
        if let Some(Err(reason)) = &stopped {
            self.note(Err(reason.clone()));
        }
        for (file, ok) in down {
            if !ok {
                self.note(Err(format!(
                    "stop {file}: see 'docker compose -f {file} ps'."
                )));
            }
        }
        // From here on also after a signal.
        let _cleanup = CleanupGuard::begin();
        for file in &plan.files {
            let up = self
                .compose(&of(file), &["up", "-d"])
                .map(|()| format!("{file} runs again."))
                .map_err(|reason| format!("start {file}: {reason}"));
            if self.note(up) {
                note_moved(self.env, self.now(), &project_name(file), "start");
            }
        }
        let Some(stopped) = stopped else {
            return;
        };
        // Under a running AIO the master container is left alone.
        if stopped.is_ok() {
            match master {
                Some(project) => {
                    let up = self
                        .compose(&project, &["up", "-d"])
                        .map(|()| {
                            "The Compose file of the AIO master container is applied.".to_owned()
                        })
                        .map_err(|reason| {
                            format!("The Compose file of the AIO master container was not applied: {reason}")
                        });
                    self.note(up);
                }
                None => self.lines.push(
                    "note:   The AIO master container was not made by Compose; there is no file to apply."
                        .to_owned(),
                ),
            }
        }
        // Waits until the master container answers; starts only what is
        // confirmed stopped.
        let (running, state) = self.control.restore_aio(held);
        self.note(if running && state.state != State::Off {
            Ok("Nextcloud AIO runs again.".to_owned())
        } else {
            Err(format!(
                "Nextcloud AIO does not run again (state: {}); see 'axiom aio status'.",
                state.state
            ))
        });
    }

    fn now(&self) -> i64 {
        (self.control.clock)()
    }
}

/// `axiom restart ...`.
pub(in crate::cli) fn restart(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    what: &str,
    out: &mut dyn Write,
) -> Result<()> {
    crate::exec::require_tools(PRODUCTION_PATH, &["docker"])?;
    let managed = lists::entries(paths, &services.logger, List::ManagedCompose, false)?;
    let plan = plan(what, managed, services.config.aio_enabled())?;
    let locks = Locks::open(paths.lock_dir())?;
    let proof = super::stop_proof(&locks, "restarted")?;
    check_private_dirs(paths)?;
    let repository = if plan.aio {
        let lock = locks
            .repository("aio-borg", Mode::Exclusive)?
            .ok_or_else(|| {
                crate::notify::note_known_failure();
                Error::failure(
                    "The AIO Borg repository is busy (a backup or check runs); nothing was restarted.",
                )
            })?;
        Some(lock)
    } else {
        None
    };
    let held = repository
        .as_ref()
        .map(|lock| Held::new(&proof, lock))
        .transpose()?;
    // What is restarted is not stopped on purpose any more (V-325).
    for file in &plan.files {
        crate::monitor::stopped::set(paths, Some(&project_name(file)), false)?;
    }
    // A hold of the operator, or of an 'axiom stop' before, is not ours.
    let mine = !crate::monitor::on_hold(paths, clock.now);
    if mine {
        let _ = crate::monitor::hold_for_switch(paths, &clock.zone, clock.now);
    }
    // A power cut in the middle leaves the marker, and the recovery at the
    // boot starts what is down. An older marker stays as it is: a restart is
    // also how somebody puts things right after it.
    let state = crate::state::RunState::new(paths.run_marker());
    let run_id = services.logger.run_id().as_str().to_owned();
    let boot = crate::reboot::boot_id(paths).unwrap_or_else(|| "unknown".to_owned());
    let marked = state
        .begin(&proof, &run_id, &boot, std::process::id(), clock.now)
        .is_ok();
    let done = with_env(services, paths, clock, |env| {
        let sleep = |pause: Duration| std::thread::sleep(pause);
        let now = || jiff::Timestamp::now().as_second();
        let control = Control::new(env, "", &sleep, &now);
        let mut run = Restart {
            env,
            control: &control,
            lines: Vec::new(),
            failed: false,
        };
        run.run(&plan, held);
        // Whatever was not started again is no longer being worked on.
        crate::maintenance::end_run(env);
        (run.lines, run.failed)
    });
    if marked && let Err(error) = state.finish(&run_id) {
        services.logger.warn(error.message());
    }
    // Also after a failure: then the monitor has something to say.
    if mine {
        let _ = crate::monitor::release_switch(paths);
    }
    let (lines, failed) = done?;
    for line in &lines {
        let _ = writeln!(out, "{line}");
    }
    if failed {
        return Err(Error::failure(
            "Not everything was restarted; see the lines above.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aio::tests::{answer, idle_routes};
    use crate::exec::{Output, RoutedRunner, Runner};
    use crate::record::Facts;
    use crate::testing::Bench;
    use std::sync::Mutex;

    const BLOG: &str = "/opt/docker/blog/compose.yml";
    const CHAT: &str = "/opt/docker/chat/compose.yml";
    const AIO: &str = "docker compose --project-directory /opt/docker/aio -p nextcloud-aio -f /opt/docker/aio/compose.yml";

    /// AIO that follows the stop and start scripts.
    struct Aio {
        idle: RoutedRunner,
        stopped: RoutedRunner,
        down: Mutex<bool>,
        calls: Mutex<Vec<String>>,
    }

    impl Aio {
        fn new() -> Self {
            let (idle, stopped) = (RoutedRunner::new(), RoutedRunner::new());
            for runner in [&idle, &stopped] {
                idle_routes(runner);
                for mode in ["STOP", "START"] {
                    answer(
                        runner,
                        &script(mode),
                        0,
                        "Daily backup script has finished\n",
                    );
                }
                answer(
                    runner,
                    &format!("docker inspect --format {LABELS} {MASTER}"),
                    0,
                    "/opt/docker/aio/compose.yml|/opt/docker/aio|nextcloud-aio\n",
                );
                for project in [
                    AIO,
                    &format!("docker compose -f {BLOG}"),
                    &format!("docker compose -f {CHAT}"),
                ] {
                    for verb in ["config --quiet", "down --timeout 300", "up -d"] {
                        answer(runner, &format!("{project} {verb}"), 0, "");
                    }
                }
            }
            crate::aio::tests::stopped_routes(&stopped);
            Self {
                idle,
                stopped,
                down: Mutex::new(false),
                calls: Mutex::default(),
            }
        }

        fn both(&self, line: &str, code: i32, text: &str) {
            answer(&self.idle, line, code, text);
            answer(&self.stopped, line, code, text);
        }

        /// What changed something, in short.
        fn changes(&self) -> Vec<String> {
            let calls = self.calls.lock().unwrap();
            calls
                .iter()
                .filter(|c| {
                    c.contains(" up -d") || c.contains(" down ") || c.contains("_CONTAINERS=1")
                })
                .cloned()
                .collect()
        }
    }

    impl Runner for Aio {
        fn run(&self, command: &Command) -> Result<Output> {
            let line = command.display();
            self.calls.lock().unwrap().push(line.clone());
            let mut down = self.down.lock().unwrap();
            let out = if *down { &self.stopped } else { &self.idle }.run(command);
            if line == script("STOP") {
                *down = true;
            } else if line == script("START") {
                *down = false;
            }
            out
        }
    }

    fn script(mode: &str) -> String {
        format!("docker exec --env {mode}_CONTAINERS=1 {MASTER} /daily-backup.sh")
    }

    fn go(runner: &Aio, plan: &Plan) -> (Vec<String>, bool) {
        let b = Bench::new();
        let locks = Locks::open(b.paths.lock_dir()).unwrap();
        let proof = locks.maintenance().unwrap().unwrap();
        let lock = locks
            .repository("aio-borg", Mode::Exclusive)
            .unwrap()
            .unwrap();
        let facts = Facts::none();
        let env = Env {
            paths: &b.paths,
            runner,
            logger: &b.logger,
            notify: &b.notify,
            history: Some(&b.history),
            facts: &facts,
            now: 0,
            zone: jiff::tz::TimeZone::UTC,
            nightly_run_id: None,
            aio: true,
        };
        let control = Control::new(&env, "", &|_| {}, &|| 0);
        let mut run = Restart {
            env: &env,
            control: &control,
            lines: Vec::new(),
            failed: false,
        };
        let held = plan.aio.then(|| Held::new(&proof, &lock).unwrap());
        run.run(plan, held);
        (run.lines, run.failed)
    }

    fn all() -> Plan {
        plan("all", vec![BLOG.to_owned(), CHAT.to_owned()], true).unwrap()
    }

    #[test]
    fn everything_goes_down_and_comes_back_in_order() {
        let aio = Aio::new();
        let (lines, failed) = go(&aio, &all());
        assert!(!failed, "{lines:?}");
        // V-546: AIO stops beside the services, at no fixed place among them.
        let mut calls = aio.changes();
        let at = calls.iter().position(|c| *c == script("STOP")).unwrap();
        assert!(at < 3, "{calls:?}");
        calls.remove(at);
        assert_eq!(
            calls,
            [
                format!("docker compose -f {CHAT} down --timeout 300"),
                format!("docker compose -f {BLOG} down --timeout 300"),
                format!("docker compose -f {BLOG} up -d"),
                format!("docker compose -f {CHAT} up -d"),
                format!("{AIO} up -d"),
                script("START"),
            ]
        );
    }

    #[test]
    fn a_broken_file_is_found_before_anything_stops() {
        let aio = Aio::new();
        aio.both(
            &format!("docker compose -f {CHAT} config --quiet"),
            15,
            "yaml: line 3: mapping values are not allowed\n",
        );
        let (lines, failed) = go(&aio, &all());
        assert!(failed);
        assert!(
            lines[0].contains(CHAT) && lines[0].contains("line 3"),
            "{lines:?}"
        );
        assert!(aio.changes().is_empty());
    }

    #[test]
    fn aio_is_started_again_although_its_file_was_not_applied() {
        let aio = Aio::new();
        aio.both(&format!("{AIO} up -d"), 1, "port is already allocated\n");
        let (lines, failed) = go(&aio, &plan("aio", Vec::new(), true).unwrap());
        assert!(failed);
        assert!(lines[0].contains("already allocated"), "{lines:?}");
        assert_eq!(lines[1], "ok:     Nextcloud AIO runs again.");
        assert_eq!(aio.changes().last(), Some(&script("START")));
    }

    #[test]
    fn a_name_is_one_managed_project() {
        let files = || vec![BLOG.to_owned(), CHAT.to_owned()];
        let one = plan("chat", files(), true).unwrap();
        assert_eq!((one.aio, one.files), (false, vec![CHAT.to_owned()]));
        let error = plan("shop", files(), true).unwrap_err();
        assert_eq!(error.exit_code(), 2);
        assert!(error.message().contains("blog, chat"));
        assert_eq!(plan("aio", files(), false).unwrap_err().exit_code(), 3);
        assert!(!plan("all", files(), false).unwrap().aio);
        assert!(!plan("services", files(), true).unwrap().aio);
    }
}
