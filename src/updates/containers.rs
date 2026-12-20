//! Container updates in two phases (V-080), without a third-party updater.
//!
//! Phase 1, [`pull`] (`axiom updates pull`, before the backup): records the
//! image of every running container, holds it under the rollback tag
//! `candidate` and pulls all managed Compose projects that are not on the
//! exclusion list. A failed pull ends the phase; the containers keep their
//! images and nothing is restarted later.
//!
//! Phase 2, [`Updates::container_stage`] (in `axiom updates run`, after the
//! backup): `docker compose up -d` for the same projects, then the containers
//! and the endpoints are checked. A failed check puts the old images back.

use super::rollback::Changed;
use super::{Lists, Updates};
use crate::exec::{Command, LogOptions, NETWORK_PAUSES, Output, retry_network, run_or_stop};
use crate::job::{Env, RunFailure};
use crate::notify::Level;
use serde_json::Value;
use std::time::Duration;

const PULL_LIMIT: Duration = Duration::from_mins(30);
const UP_LIMIT: Duration = Duration::from_mins(30);
const PS_LIMIT: Duration = Duration::from_secs(30);
const SETTLE_ROUNDS: u32 = 12;
const SETTLE_DELAY: Duration = Duration::from_secs(15);
/// A pull older than this belongs to an earlier night.
const PENDING_MAX_AGE: i64 = 30 * 3600;
const CONFIG_FILES: &str = "com.docker.compose.project.config_files";

/// The managed Compose files the container updates handle: the list minus
/// the exclusions.
#[must_use]
pub fn updated_files(lists: &Lists) -> Vec<&String> {
    lists
        .compose
        .iter()
        .filter(|file| !lists.excluded.contains(file))
        .collect()
}

fn docker(env: &Env<'_>, limit: Duration, args: &[&str]) -> Output {
    let command = Command::new("docker", args, limit);
    run_or_stop(env.runner, env.logger, &command, LogOptions::default())
}

/// Right after the restart of a backup (V-136, 6): names the containers that
/// already run a pulled image and writes one `ctr` event each, with the real
/// time of the change. Read only: the record and the way back stay for
/// `axiom updates run`. Never fails.
pub fn observe_restart(env: &Env<'_>, now: i64) {
    let mut rollback = super::rollback::Rollback::new(env);
    let changed = rollback.observe(now, PENDING_MAX_AGE);
    if changed.is_empty() {
        return;
    }
    let names: Vec<&str> = changed.iter().map(|c| c.name.as_str()).collect();
    env.logger.info(&format!(
        "The restart after the backup started a new image for: {}.",
        names.join(", ")
    ));
    let Some(history) = env.history else {
        return;
    };
    for c in &changed {
        let mut fields = vec![
            ("n", Value::from(c.name.clone())),
            ("img", Value::from(c.reference.clone())),
            ("v", Value::from(c.id.clone())),
        ];
        if !c.old_version.is_empty() {
            fields.push(("ov", Value::from(c.old_version.clone())));
        }
        if !c.new_version.is_empty() {
            fields.push(("nv", Value::from(c.new_version.clone())));
        }
        history.record(env.logger, env.now, "ctr", None, &fields);
    }
}

/// Phase 1: `axiom updates pull`.
///
/// # Errors
/// The reason that no container is updated tonight (a failed pull); the
/// rollback images stay.
pub fn pull(
    env: &Env<'_>,
    lists: &Lists,
    now: i64,
    sleep: &dyn Fn(Duration),
) -> Result<(), String> {
    let files = updated_files(lists);
    let mut rollback = super::rollback::Rollback::new(env);
    // A record that is still here belongs to a night that did not finish its
    // update stage (for example the AIO check failed): the restart after the
    // backup has probably started the pulled images already. Find out which,
    // keep their old images under `previous` and report them before the
    // record goes; else the update would stay unnamed and without a way back
    // (2026-12-18).
    if rollback.load_pending(now, PENDING_MAX_AGE).is_ok() {
        let done = rollback.finish(now);
        if !done.changed.is_empty() {
            record_changed(env, &done.changed);
            let names: Vec<String> = done
                .changed
                .iter()
                .map(|c| {
                    if c.old_version.is_empty() || c.new_version.is_empty() {
                        c.name.clone()
                    } else {
                        format!("{} ({} -> {})", c.name, c.old_version, c.new_version)
                    }
                })
                .collect();
            let text = names.join(", ");
            env.logger.warn(&format!(
                "Containers with a new image from a night that did not finish its update stage: {text}."
            ));
            env.notify.notify(
                Level::Info,
                "AXIOM containers updated in a night that did not finish",
                &format!(
                    "The update stage of that night did not run, so these containers were only found now: {text}. Their old images are kept for a way back (`axiom updates rollback` lists them)."
                ),
                None,
            );
        }
    }
    rollback.clear_pending();
    if files.is_empty() {
        env.logger
            .info("No managed Compose project is open for container updates; nothing is pulled.");
        return Ok(());
    }
    rollback.snapshot();
    let mut failed = Vec::new();
    for file in &files {
        env.logger.info(&format!("Pulling the images of {file}."));
        let step = env.logger.live(&format!("Pulling images: {file}"));
        // A dropped connection is tried again; a refused or unknown image is
        // not (V-115).
        let out = retry_network(
            &NETWORK_PAUSES,
            sleep,
            |number, pause| {
                env.logger.warn(&format!(
                    "Pulling the images of {file} failed (attempt {number}); trying again in {}s.",
                    pause.as_secs()
                ));
            },
            || docker(env, PULL_LIMIT, &["compose", "-f", file, "pull"]),
        );
        if out.success() {
            step.done();
        } else {
            step.failed(&format!("exit status {}", out.status_number()));
            failed.push(format!("{file} (exit status {})", out.status_number()));
        }
    }
    if !failed.is_empty() {
        return Err(format!(
            "docker compose pull failed for {}. No container is updated tonight; the rollback images stay.",
            failed.join(", ")
        ));
    }
    if rollback.save_pending(now) {
        env.logger.info(&format!(
            "Pulled the images of {} project(s); the containers restart with them after the backup.",
            files.len()
        ));
    }
    Ok(())
}

/// What `docker ps` says about the containers of the updated projects.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Verdict {
    /// Restarting, dead, exited with an error or unhealthy.
    pub bad: Vec<String>,
    /// Still starting (health check not yet answered).
    pub starting: Vec<String>,
    /// Compose files of which no container was seen at all (V-188): such a
    /// project was not judged, which is not the same as healthy.
    pub unjudged: Vec<String>,
}

/// Judges `docker ps -a --format '{{.Names}}|{{.State}}|{{.Status}}|{{.Label ..}}'`
/// for the containers whose Compose file is one of `files`.
pub(super) fn judge(text: &str, files: &[&String]) -> Verdict {
    let mut verdict = Verdict::default();
    let mut seen: Vec<&str> = Vec::new();
    for line in text.lines() {
        let mut f = line.splitn(4, '|');
        let (Some(name), Some(state), Some(status), Some(labels)) =
            (f.next(), f.next(), f.next(), f.next())
        else {
            continue;
        };
        let mut mine = false;
        for label in labels.split(',') {
            if files.iter().any(|file| file.as_str() == label) {
                mine = true;
                seen.push(label);
            }
        }
        if !mine {
            continue;
        }
        let exited_badly = state == "exited"
            && status
                .strip_prefix("Exited (")
                .and_then(|rest| rest.split(')').next())
                .is_some_and(|code| code != "0");
        if matches!(state, "restarting" | "dead") || exited_badly || status.contains("(unhealthy)")
        {
            verdict.bad.push(name.to_owned());
        } else if status.contains("(health: starting)") || state == "created" {
            verdict.starting.push(name.to_owned());
        }
    }
    verdict.unjudged = files
        .iter()
        .filter(|file| !seen.contains(&file.as_str()))
        .map(|file| (*file).clone())
        .collect();
    verdict
}

impl Updates<'_> {
    fn docker_call(&self, limit: Duration, args: &[&str]) -> Output {
        docker(self.env, limit, args)
    }

    /// V-188: a Compose file without any matching container was not checked;
    /// that is said aloud instead of passing as healthy.
    fn warn_unjudged(&self, files: &[String]) {
        if files.is_empty() {
            return;
        }
        let list = files.join(" ");
        self.env.logger.warn(&format!(
            "No container of these Compose files was found by its label, so they were not checked: {list}."
        ));
        self.env.notify.notify(
            Level::Alert,
            "AXIOM container check saw no container",
            &format!(
                "After the update no container carrying the label of these Compose files was found, so their health was not checked: {list}. Check the path spelling of the file (symlink, different -f path) or the stack by hand."
            ),
            None,
        );
    }

    /// Containers of the updated projects, in rounds: recreated containers
    /// need time before they answer.
    fn containers_settle(&self, files: &[&String]) -> Result<(), String> {
        let format = format!(
            "{{{{.Names}}}}|{{{{.State}}}}|{{{{.Status}}}}|{{{{.Label \"{CONFIG_FILES}\"}}}}"
        );
        let mut last = Verdict::default();
        for round in 1..=SETTLE_ROUNDS {
            let out = self.docker_call(PS_LIMIT, &["ps", "-a", "--format", &format]);
            if !out.success() {
                return Err("docker ps failed; the containers could not be checked".to_owned());
            }
            last = judge(&out.stdout, files);
            if last.bad.is_empty() && last.starting.is_empty() {
                self.warn_unjudged(&last.unjudged);
                return Ok(());
            }
            if round < SETTLE_ROUNDS {
                self.env.logger.info(&format!(
                    "{} container(s) not ready yet (round {round} of {SETTLE_ROUNDS}); checking again in {}s.",
                    last.bad.len() + last.starting.len(),
                    SETTLE_DELAY.as_secs()
                ));
                (self.sleep)(SETTLE_DELAY);
            }
        }
        let mut names = last.bad;
        names.extend(last.starting);
        Err(format!(
            "These containers are not healthy after the restart: {}",
            names.join(" ")
        ))
    }

    /// Phase 2: the restart with the pulled images, the checks and, if they
    /// fail, the rollback of the images.
    pub(super) fn container_stage(&mut self) -> Result<(), RunFailure> {
        let now = (self.clock)();
        if let Err(reason) = self.rollback.load_pending(now, PENDING_MAX_AGE) {
            self.env
                .logger
                .info(&format!("Container update skipped: {reason}."));
            return Ok(());
        }
        // V-147: a night without a confirmed backup changes no container. The
        // restart after a failed backup may already have started the pulled
        // images; they go back to the old ones.
        if !self.backup_today() {
            let reverted = self.rollback.revert();
            self.rollback.clear_pending();
            let outcome = format!(
                "Put back the old image of: {}. Could not put back: {}.",
                or_none(&reverted.done),
                or_none(&reverted.failed)
            );
            self.env.logger.warn(&format!(
                "No confirmed backup from today: the container update is skipped. {outcome}"
            ));
            self.env.notify.notify(
                if reverted.failed.is_empty() {
                    Level::Info
                } else {
                    Level::Alert
                },
                "AXIOM container update skipped: no backup from today",
                &format!(
                    "The pulled images are not used without a confirmed backup of today; the next night pulls again. {outcome}"
                ),
                None,
            );
            return Ok(());
        }
        self.phase("containers-up");
        let files = updated_files(self.lists);
        let mut problems = Vec::new();
        for file in &files {
            let out = self.docker_call(UP_LIMIT, &["compose", "-f", file, "up", "-d"]);
            if !out.success() {
                problems.push(format!(
                    "docker compose up -d failed for {file} (exit status {})",
                    out.status_number()
                ));
            }
        }
        self.phase("containers-check");
        if problems.is_empty()
            && let Err(reason) = self.containers_settle(&files)
        {
            problems.push(reason);
        }
        if problems.is_empty()
            && let Err(reason) = self.healthchecks()
        {
            problems.push(reason);
        }
        if problems.is_empty() {
            let done = self.rollback.finish(now);
            self.container_facts(&done);
            return Ok(());
        }
        let reason = problems.join("; ");
        self.phase("containers-rollback");
        let reverted = self.rollback.revert();
        let settled = self.containers_settle(&files).is_ok() && self.healthchecks().is_ok();
        self.rollback.finish(now);
        let outcome = format!(
            "Rolled back: {}. Not rolled back: {}. After the rollback everything is {}.",
            or_none(&reverted.done),
            or_none(&reverted.failed),
            if settled { "healthy" } else { "NOT healthy" }
        );
        Err(self.abort(
            "AXIOM container update rolled back",
            &format!("{} {outcome}", crate::error::sentence(&reason)),
            &format!("The container update failed its checks: {reason}. {outcome}"),
            settled && reverted.failed.is_empty(),
        ))
    }

    fn container_facts(&mut self, done: &super::rollback::Finished) {
        let env = self.env;
        self.containers_updated = u32::try_from(done.changed.len()).unwrap_or(u32::MAX);
        env.facts.add(
            env.logger,
            "container_counts",
            &format!("{}|{}|0|{}", done.scanned, done.changed.len(), done.kept),
        );
        record_changed(env, &done.changed);
        env.logger.info(&format!(
            "Container update: {} of {} container(s) run a new image.",
            done.changed.len(),
            done.scanned
        ));
    }
}

/// The facts for the night's message and one history event `ctu` per
/// container that runs a new image.
fn record_changed(env: &Env<'_>, changed: &[Changed]) {
    for c in changed {
        env.facts.add(
            env.logger,
            "container_update",
            &format!(
                "{}|{}|{}|{}|{}|{}|{}",
                c.name, c.reference, c.id, c.old_version, c.new_version, c.old_built, c.new_built
            ),
        );
        if let Some(history) = env.history {
            let mut fields = vec![
                ("n", Value::from(c.name.clone())),
                ("img", Value::from(c.reference.clone())),
                ("v", Value::from(c.id.clone())),
            ];
            if !c.old_version.is_empty() {
                fields.push(("ov", Value::from(c.old_version.clone())));
            }
            if !c.new_version.is_empty() {
                fields.push(("nv", Value::from(c.new_version.clone())));
            }
            history.record(env.logger, env.now, "ctu", None, &fields);
        }
    }
}

fn or_none(names: &[String]) -> String {
    if names.is_empty() {
        "none".to_owned()
    } else {
        names.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn excluded_projects_are_left_out() {
        let lists = Lists {
            compose: files(&["/a/c.yml", "/b/c.yml"]),
            excluded: files(&["/b/c.yml"]),
            healthchecks: Vec::new(),
            ignored_units: Vec::new(),
        };
        assert_eq!(updated_files(&lists), vec![&"/a/c.yml".to_owned()]);
    }

    #[test]
    fn only_the_containers_of_the_updated_projects_are_judged() {
        let mine = "/a/c.yml".to_owned();
        let text = "\
ok|running|Up 2 minutes (healthy)|/a/c.yml
loop|restarting|Restarting (1) 3 seconds ago|/a/c.yml
sick|running|Up 1 minute (unhealthy)|/a/c.yml
slow|running|Up 5 seconds (health: starting)|/a/c.yml
failed|exited|Exited (1) 1 minute ago|/a/c.yml
job|exited|Exited (0) 1 minute ago|/a/c.yml
other|restarting|Restarting (1) 3 seconds ago|/b/c.yml
manual|exited|Exited (2) 1 hour ago|
";
        let verdict = judge(text, &[&mine]);
        assert_eq!(verdict.bad, ["loop", "sick", "failed"]);
        assert_eq!(verdict.starting, ["slow"]);
        assert!(verdict.unjudged.is_empty());
    }

    #[test]
    fn a_file_without_any_container_is_unjudged_not_healthy() {
        let a = "/a/c.yml".to_owned();
        let b = "/b/c.yml".to_owned();
        let text =
            "ok|running|Up 2 minutes (healthy)|/a/c.yml\nx|running|Up 1 minute|/link/c.yml\n";
        let verdict = judge(text, &[&a, &b]);
        assert!(verdict.bad.is_empty() && verdict.starting.is_empty());
        assert_eq!(verdict.unjudged, ["/b/c.yml"]);
    }
}
