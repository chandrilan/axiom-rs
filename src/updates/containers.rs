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
//!
//! Besides the managed projects (V-215) every other Compose project that
//! runs on the host is updated too, except those on `updates.exclude`: found
//! by the labels of the running containers, only their running services,
//! and never the AIO master container (AIO updates itself).

use super::rollback::Changed;
use super::{Lists, Updates};
use crate::exec::{
    Command, LogOptions, NETWORK_PAUSES, Output, Status, failure_reason, retry_network, run_or_stop,
};
use crate::job::{Env, RunFailure};
use crate::notify::{Level, Why};
use serde_json::Value;
use std::time::Duration;

const PULL_LIMIT: Duration = Duration::from_mins(30);
const UP_LIMIT: Duration = Duration::from_mins(30);
const PS_LIMIT: Duration = Duration::from_secs(30);
/// The pause before the one more try after a Docker Hub hiccup (V-221).
const HUB_PAUSE: Duration = Duration::from_mins(1);
const SETTLE_ROUNDS: u32 = 12;
const SETTLE_DELAY: Duration = Duration::from_secs(15);

/// The pause between two rounds. The scenarios with real programs
/// (`scripts/real-tests.sh`) shorten it through `AXIOM_SETTLE_SECONDS`: they
/// wait several times for images that are broken on purpose. It can only get
/// shorter; the rounds and what counts as working stay.
fn settle_delay(chosen: Option<&str>) -> Duration {
    chosen
        .and_then(|seconds| seconds.parse().ok())
        .filter(|seconds| (1..SETTLE_DELAY.as_secs()).contains(seconds))
        .map_or(SETTLE_DELAY, Duration::from_secs)
}

fn settle_pause() -> Duration {
    settle_delay(std::env::var("AXIOM_SETTLE_SECONDS").ok().as_deref())
}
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

/// A running Compose project the managed list does not name (V-215).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Extra {
    pub file: String,
    /// Its running services; only these are pulled and started again.
    pub services: Vec<String>,
}

/// What the running containers say about Compose projects outside the list.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Discovery {
    pub extras: Vec<Extra>,
    /// Projects that cannot be updated, with the reason (V-215, coverage).
    pub skipped: Vec<(String, String)>,
}

pub(super) const PROJECT_FORMAT: &str = "{{.Names}}|{{.Label \"com.docker.compose.project.config_files\"}}|{{.Label \"com.docker.compose.service\"}}";

/// Reads `docker ps --format PROJECT_FORMAT` (V-215): the running projects
/// that are neither managed nor excluded. The AIO master container's
/// project is left to AIO.
pub(super) fn discover_text(text: &str, lists: &Lists, exists: &dyn Fn(&str) -> bool) -> Discovery {
    let mut found = Discovery::default();
    let mut aio: Vec<&str> = Vec::new();
    let mut rows: Vec<(&str, &str)> = Vec::new();
    for line in text.lines() {
        let mut f = line.splitn(3, '|');
        let (Some(name), Some(files), Some(service)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        if files.is_empty() {
            continue;
        }
        if name == "nextcloud-aio-mastercontainer" {
            aio.push(files);
        }
        rows.push((files, service));
    }
    for (files, service) in rows {
        if aio.contains(&files)
            || lists.compose.iter().any(|m| m == files)
            || lists.excluded.iter().any(|m| m == files)
        {
            continue;
        }
        let reason = if files.contains(',') {
            Some("it uses several Compose files")
        } else if !files.starts_with('/')
            || !(std::path::Path::new(files)
                .extension()
                .is_some_and(|ext| ext == "yml" || ext == "yaml"))
        {
            Some("its Compose file is not an absolute .yml path")
        } else if !exists(files) {
            Some("its Compose file no longer exists")
        } else if !crate::services::valid_service(service) {
            Some("a service has an unusable name")
        } else {
            None
        };
        if let Some(reason) = reason {
            if !found.skipped.iter().any(|(file, _)| file == files) {
                found.skipped.push((files.to_owned(), reason.to_owned()));
            }
            continue;
        }
        match found.extras.iter_mut().find(|e| e.file == files) {
            Some(extra) => {
                if !extra.services.iter().any(|s| s == service) {
                    extra.services.push(service.to_owned());
                }
            }
            None => found.extras.push(Extra {
                file: files.to_owned(),
                services: vec![service.to_owned()],
            }),
        }
    }
    found.extras.sort_by(|a, b| a.file.cmp(&b.file));
    found
}

/// The projects outside the managed list that run now; `None` if Docker could
/// not be asked.
fn discover(env: &Env<'_>, lists: &Lists) -> Option<Discovery> {
    let out = docker(env, PS_LIMIT, &["ps", "--format", PROJECT_FORMAT]);
    if !out.success() {
        env.logger
            .warn("docker ps failed; projects outside the managed list were not looked for.");
        return None;
    }
    Some(discover_text(&out.stdout, lists, &|file| {
        std::path::Path::new(file).is_file()
    }))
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

/// Whether an image was pulled for these files that they do not run yet.
#[must_use]
pub fn has_pulled(env: &Env<'_>, files: &[String], now: i64) -> bool {
    let mut rollback = super::rollback::Rollback::new(env);
    rollback.load_pending(now, PENDING_MAX_AGE).is_ok() && rollback.touches(files)
}

/// [`has_pulled`] for a dry run: it never removes an outdated record.
#[must_use]
pub fn would_update(env: &Env<'_>, files: &[String], now: i64) -> bool {
    let fresh = std::fs::read_to_string(env.paths.image_pending_file()).is_ok_and(|text| {
        text.lines()
            .next()
            .and_then(|l| l.strip_prefix("# pulled "))
            .and_then(|n| n.trim().parse::<i64>().ok())
            .is_some_and(|pulled| now - pulled <= PENDING_MAX_AGE)
    });
    fresh && has_pulled(env, files, now)
}

/// V-459, in the backup: a group starts right after its snapshot with the
/// images it ran before; the pulled ones come in the update stage, after the
/// confirmed archive. `start` runs with the old images. `false`: the images
/// cannot be held, `start` did not run.
pub fn start_with_old_images<T>(
    env: &Env<'_>,
    files: &[String],
    now: i64,
    start: impl FnOnce() -> T,
) -> Option<T> {
    let mut rollback = super::rollback::Rollback::new(env);
    rollback.load_pending(now, PENDING_MAX_AGE).ok()?;
    let pulled = rollback.hold_for_start(files)?;
    let started = start();
    rollback.release(&pulled);
    Some(started)
}

/// V-212, in the backup: a group whose archive failed must not start with the
/// image that was pulled for tonight. Before its services start again, the
/// image references of its containers point back to the old images (the
/// `candidate` tags), so `compose up` creates them from those. Without a
/// pulled update nothing happens. Never fails.
pub fn hold_old_images(env: &Env<'_>, files: &[String], now: i64) {
    let mut rollback = super::rollback::Rollback::new(env);
    if rollback.load_pending(now, PENDING_MAX_AGE).is_err() {
        return;
    }
    let held = rollback.hold_old(files);
    if held.is_empty() {
        return;
    }
    env.logger.warn(&format!(
        "The backup of these services failed, so they start with their old images: {}.",
        held.join(", ")
    ));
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
    let mut targets: Vec<(String, Vec<String>)> = updated_files(lists)
        .into_iter()
        .map(|file| (file.clone(), Vec::new()))
        .collect();
    if let Some(found) = discover(env, lists) {
        warn_skipped(env, &found.skipped);
        targets.extend(found.extras.into_iter().map(|e| (e.file, e.services)));
    }
    let mut rollback = super::rollback::Rollback::new(env);
    // A record that is still here belongs to a night that did not finish its
    // update stage (for example the AIO check failed): the restart after the
    // backup has probably started the pulled images already. Find out which,
    // keep their old images under `previous` and report them before the
    // record goes; else the update would stay unnamed and without a way back
    // (2026-12-18).
    if rollback.load_pending(now, PENDING_MAX_AGE).is_ok() {
        put_back_unjudged(env, &mut rollback);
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
                "AXIOM found containers updated after an unfinished night",
                &format!(
                    "The update stage of the night before did not finish. These containers run a different image than last recorded and are named in tonight's report: {text}. Their old images are kept for a way back (`axiom updates history` lists them)."
                ),
                None,
            );
        }
    }
    rollback.clear_pending();
    if targets.is_empty() {
        env.logger
            .info("No Compose project is open for container updates; nothing is pulled.");
        return Ok(());
    }
    let without = rollback
        .snapshot()
        .map_err(|why| format!("{why}. Without a way back no container is updated tonight."))?;
    let mut failed: Vec<String> = Vec::new();
    let mut pulled = 0usize;
    for (file, services) in &targets {
        if without.contains(file) {
            failed.push(format!(
                "{} (the running image could not be kept as a way back)",
                project_label(file)
            ));
            continue;
        }
        let mut pull = vec!["compose", "-f", file.as_str(), "pull", "--ignore-buildable"];
        pull.extend(services.iter().map(String::as_str));
        // A dropped connection is tried again; a refused or unknown image is
        // not (V-115).
        let attempt = || {
            retry_network(
                &NETWORK_PAUSES,
                sleep,
                |number, pause| {
                    env.logger.warn(&format!(
                        "Pulling the images of {file} failed (attempt {number}); trying again in {}s.",
                        pause.as_secs()
                    ));
                },
                || docker(env, PULL_LIMIT, &pull),
            )
        };
        let mut out = attempt();
        // V-221: Docker Hub sometimes refuses a public image for a moment
        // ("unauthorized", rate limit; 2026-12-21, beszel): one more try.
        if hub_hiccup(&out) {
            env.logger.warn(&format!(
                "Docker Hub refused the pull of {file}; trying once more in {}s.",
                HUB_PAUSE.as_secs()
            ));
            sleep(HUB_PAUSE);
            out = attempt();
        }
        if out.success() {
            pulled += 1;
        } else {
            let reason = failure_reason(&out)
                .unwrap_or_else(|| format!("exit status {}", out.status_number()));
            failed.push(format!("{} ({reason})", project_label(file)));
        }
    }
    report_pull_failures(env, &failed, pulled)?;
    if rollback.save_pending(now) {
        env.logger.info(&format!(
            "Pulled the images of {} project(s); the containers restart with them after the backup.",
            targets.len()
        ));
    }
    Ok(())
}

/// V-237: the images of a night that ended before anyone judged them. If a
/// container of these projects is broken now, the old images come back.
fn put_back_unjudged(env: &Env<'_>, rollback: &mut super::rollback::Rollback) {
    let files = rollback.files();
    let out = docker(env, PS_LIMIT, &["ps", "-a", "--format", &ps_format()]);
    if !out.success() {
        return;
    }
    let bad = judge(&out.stdout, &files.iter().collect::<Vec<_>>()).bad;
    if bad.is_empty() {
        return;
    }
    let reverted = rollback.revert();
    let text = format!(
        "These containers are not healthy, and the night before ended before their new images were checked: {}. Put back the old image of: {}. Could not put back: {}.",
        bad.join(" "),
        or_none(&reverted.done),
        or_none(&reverted.failed)
    );
    env.logger.warn(&text);
    env.notify.notify(
        Level::Alert(if reverted.failed.is_empty() {
            Why::ActionNeeded("docker compose ls")
        } else {
            Why::ServiceDown
        }),
        "AXIOM put back images of an unfinished night",
        &text,
        None,
    );
}

/// The format of `docker ps` that [`judge`] reads.
fn ps_format() -> String {
    format!("{{{{.Names}}}}|{{{{.State}}}}|{{{{.Status}}}}|{{{{.Label \"{CONFIG_FILES}\"}}}}")
}

/// V-276: "compose ps says running" includes a restart loop. Once everything
/// is started again, the containers are judged like after an update, and one
/// message names those that do not stay up. It only reports.
pub(crate) fn report_not_staying_up(env: &Env<'_>, files: &[String], sleep: &dyn Fn(Duration)) {
    let files: Vec<&String> = files.iter().collect();
    if files.is_empty() {
        return;
    }
    let format = ps_format();
    let mut names = Vec::new();
    for round in 1..=SETTLE_ROUNDS {
        let out = docker(env, PS_LIMIT, &["ps", "-a", "--format", &format]);
        if !out.success() {
            env.logger
                .warn("docker ps failed; whether the services stay up was not checked.");
            return;
        }
        // Exited containers may have been stopped before; a service that
        // should run and does not has failed the restore already.
        let running: String = out
            .stdout
            .lines()
            .filter(|l| l.split('|').nth(1) != Some("exited"))
            .collect::<Vec<_>>()
            .join("\n");
        let verdict = judge(&running, &files);
        if verdict.bad.is_empty() && verdict.starting.is_empty() {
            return;
        }
        names = verdict.bad;
        names.extend(verdict.starting);
        if round < SETTLE_ROUNDS {
            sleep(settle_pause());
        }
    }
    let list = names.join(" ");
    env.logger
        .warn(&format!("These containers do not stay up: {list}"));
    env.notify.notify(
        Level::Alert(Why::ServiceDown),
        "AXIOM a service does not stay up",
        &format!("Started again, but not healthy: {list}. Look at 'docker logs'."),
        None,
    );
}

/// V-220/V-221: names the projects that could not be pulled in the night
/// report, in the log and as an alert. Only when nothing at all could be
/// pulled is the night without container updates (an error); otherwise the
/// others are updated as usual.
fn report_pull_failures(env: &Env<'_>, failed: &[String], pulled: usize) -> Result<(), String> {
    if failed.is_empty() {
        return Ok(());
    }
    let named = failed.join(", ");
    env.facts
        .add(env.logger, "pull_failed", &named.replace(['\t', '\n'], " "));
    if pulled == 0 {
        return Err(format!(
            "docker compose pull failed for {named}. No container is updated tonight; the rollback images stay."
        ));
    }
    env.logger.warn(&format!(
        "Not pulled: {named}. The other {pulled} project(s) are updated; these stay on their old images."
    ));
    // V-230: the next night pulls again; the report of this one names it.
    let (level, text) = crate::streak::level(
        env.paths,
        "pull-failed",
        env.now,
        &format!(
            "Not pulled: {named}. The other {pulled} project(s) are updated as usual; the listed ones stay on their old images until the next night."
        ),
        Why::ActionNeeded("docker compose ls"),
    );
    if level.is_alert() || !env.facts.active() {
        env.notify
            .notify(level, "AXIOM could not pull some images", &text, None);
    }
    Ok(())
}

/// A Docker Hub answer that a second try may fix: "unauthorized" for a public
/// image and the pull rate limit. A refused image of a private repository
/// fails again, which costs one minute.
fn hub_hiccup(out: &Output) -> bool {
    if !matches!(out.status, Status::Exited(_)) || out.success() {
        return false;
    }
    let text = out.combined().to_lowercase();
    text.contains("unauthorized: authentication required") || text.contains("toomanyrequests")
}

/// The name of a Compose project for messages: the folder of its file.
fn project_label(file: &str) -> &str {
    std::path::Path::new(file)
        .parent()
        .and_then(|dir| dir.file_name())
        .and_then(|name| name.to_str())
        .unwrap_or(file)
}

/// V-215: a running project that cannot be updated is said aloud, not
/// passed over; the way out is `updates.exclude` or a usable Compose file.
fn warn_skipped(env: &Env<'_>, skipped: &[(String, String)]) {
    if skipped.is_empty() {
        return;
    }
    let list: Vec<String> = skipped
        .iter()
        .map(|(file, reason)| format!("{file} ({reason})"))
        .collect();
    let list = list.join("; ");
    env.logger.warn(&format!(
        "Running Compose projects that cannot be updated: {list}."
    ));
    env.notify.notify(
        Level::Alert(Why::ActionNeeded("docker compose ls")),
        "AXIOM container update skipped projects",
        &format!(
            "These running Compose projects are not updated: {list}. Fix the file, or put the file on `updates.exclude` in config.toml."
        ),
        None,
    );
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

/// A container that runs for less than this has not shown that it stays up:
/// right after `compose up` a crashing one reads "running" (V-274). It must be
/// shorter than [`SETTLE_DELAY`].
const MIN_UPTIME_SECONDS: u32 = 10;

/// V-282: a new image that Docker restarted this often does not work, even
/// while it happens to run. Fewer restarts stay allowed: a service may wait
/// for its database at the start.
const RESTART_LIMIT: u32 = 3;

/// Whether the status of `docker ps` says "started a moment ago" and no health
/// check has vouched for the container yet.
fn just_started(state: &str, status: &str) -> bool {
    let Some(up) = status.strip_prefix("Up ") else {
        return false;
    };
    if state != "running" || status.contains("(healthy)") {
        return false;
    }
    up.starts_with("Less than a second")
        || up
            .split_once(" second")
            .and_then(|(number, _)| number.parse::<u32>().ok())
            .is_some_and(|seconds| seconds < MIN_UPTIME_SECONDS)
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
        } else if status.contains("(health: starting)")
            || state == "created"
            || just_started(state, status)
        {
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
            Level::Alert(Why::ActionNeeded("docker compose ls")),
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
        let format = ps_format();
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
                    settle_pause().as_secs()
                ));
                (self.sleep)(settle_pause());
            }
        }
        let mut names = last.bad;
        names.extend(last.starting);
        Err(format!(
            "These containers are not healthy after the restart: {}",
            names.join(" ")
        ))
    }

    /// Whether the restarted containers work: settled, the URLs answer, and
    /// Docker did not restart a new image again and again (V-282).
    fn judge_restart(&self, files: &[&String]) -> Result<(), String> {
        self.containers_settle(files)?;
        self.healthchecks()?;
        let looping = self.rollback.restarting(RESTART_LIMIT);
        if looping.is_empty() {
            return Ok(());
        }
        Err(format!(
            "These containers with a new image were restarted {RESTART_LIMIT} times or more: {}",
            looping.join(" ")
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
                    Level::Alert(Why::ActionNeeded("docker compose ls"))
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
        let mut all: Vec<String> = updated_files(self.lists).into_iter().cloned().collect();
        let mut problems = Vec::new();
        for file in &all {
            let out = self.docker_call(UP_LIMIT, &["compose", "-f", file, "up", "-d"]);
            if !out.success() {
                problems.push(format!(
                    "docker compose up -d failed for {file} (exit status {})",
                    out.status_number()
                ));
            }
        }
        // V-215: the other running projects; only what runs now is started
        // again, and nothing it depends on that was stopped on purpose.
        if let Some(found) = discover(self.env, self.lists) {
            for extra in found.extras {
                let mut up = vec![
                    "compose",
                    "-f",
                    extra.file.as_str(),
                    "up",
                    "-d",
                    "--no-deps",
                ];
                up.extend(extra.services.iter().map(String::as_str));
                if !self.docker_call(UP_LIMIT, &up).success() {
                    problems.push(format!("docker compose up -d failed for {}", extra.file));
                }
                all.push(extra.file);
            }
        }
        let files: Vec<&String> = all.iter().collect();
        self.phase("containers-check");
        if problems.is_empty()
            && let Err(reason) = self.judge_restart(&files)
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
            if reverted.failed.is_empty() {
                Why::ActionNeeded("docker compose ls")
            } else {
                Why::ServiceDown
            },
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
    #[test]
    fn the_pause_between_rounds_can_only_get_shorter() {
        use std::time::Duration;
        let of = |chosen| super::settle_delay(chosen);
        assert_eq!(of(Some("3")), Duration::from_secs(3));
        for other in [None, Some("0"), Some("15"), Some("600"), Some("x")] {
            assert_eq!(of(other), super::SETTLE_DELAY);
        }
    }

    use super::*;

    fn files(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    fn lists_of(compose: &[&str], excluded: &[&str]) -> Lists {
        Lists {
            compose: files(compose),
            excluded: files(excluded),
            healthchecks: Vec::new(),
        }
    }

    /// The running containers of the server on 2026-12-21 (names and Compose
    /// files from `docker ps`, V-215).
    const SERVER: &str = include_str!("../../tests/fixtures/srv/docker-ps-projects.txt");

    /// Real `docker ps` lines of a container that exits at once, right after
    /// `compose up -d` started it again (V-274).
    #[test]
    fn a_container_that_just_started_is_not_judged_healthy_yet() {
        let file = "/opt/docker/web/compose.yml".to_owned();
        let starting = |status: &str| {
            let line = format!("web|running|{status}|{file}\n");
            !judge(&line, &[&file]).starting.is_empty()
        };
        assert!(starting("Up Less than a second"));
        assert!(starting("Up 1 second"));
        assert!(starting("Up 9 seconds"));
        assert!(!starting("Up 10 seconds"));
        assert!(!starting("Up About a minute"));
        assert!(!starting("Up 3 seconds (healthy)"));
    }

    #[test]
    fn projects_outside_the_managed_list_are_found_by_their_labels() {
        let managed = [
            "/opt/docker/mariadb/compose.yml",
            "/opt/docker/postgres/compose.yml",
            "/opt/docker/matrix/compose.yml",
            "/opt/docker/wordpress-alpha/compose.yml",
            "/opt/docker/wordpress-beta/compose.yml",
            "/opt/docker/authelia/compose.yml",
            "/opt/docker/vaultwarden/compose.yml",
            "/opt/docker/immich/compose.yml",
        ];
        let found = discover_text(SERVER, &lists_of(&managed, &[]), &|_| true);
        let names: Vec<&str> = found.extras.iter().map(|e| e.file.as_str()).collect();
        assert_eq!(
            names,
            [
                "/opt/docker/authelia/signup/compose.yml",
                "/opt/docker/beszel/compose.yml",
                "/opt/docker/caddy/compose.yml",
                "/opt/docker/searxng/compose.yml",
                "/opt/docker/website-gamma/compose.yml",
            ]
        );
        // Only what runs is named; AIO's master container is left to AIO.
        let searxng = &found.extras[3];
        assert_eq!(searxng.services, ["searxng", "searxng-valkey"]);
        assert!(found.skipped.is_empty());
    }

    #[test]
    fn excluded_and_unusable_projects_are_told_apart() {
        let text = "\
a|/opt/a/compose.yml|a
b|/opt/b/compose.yml|b
c|rel/compose.yml|c
d|/opt/d/one.yml,/opt/d/two.yml|d
e|/opt/e/compose.yml|e
f|/opt/f/compose.yml|bad name
";
        let lists = lists_of(&[], &["/opt/b/compose.yml"]);
        let found = discover_text(text, &lists, &|file| file != "/opt/e/compose.yml");
        let extras: Vec<&str> = found.extras.iter().map(|e| e.file.as_str()).collect();
        assert_eq!(extras, ["/opt/a/compose.yml"]);
        let skipped: Vec<&str> = found.skipped.iter().map(|(f, _)| f.as_str()).collect();
        assert_eq!(
            skipped,
            [
                "rel/compose.yml",
                "/opt/d/one.yml,/opt/d/two.yml",
                "/opt/e/compose.yml",
                "/opt/f/compose.yml"
            ]
        );
    }

    #[test]
    fn excluded_projects_are_left_out() {
        let lists = Lists {
            compose: files(&["/a/c.yml", "/b/c.yml"]),
            excluded: files(&["/b/c.yml"]),
            healthchecks: Vec::new(),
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
