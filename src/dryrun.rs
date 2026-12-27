//! `--dry-run` of the commands that change the system (V-015).
//!
//! A dry run checks what the real run needs (tools, private directories,
//! locks, run marker, lists, settings), prints the plan the real run would
//! follow and changes nothing. The caller gathers the facts from the
//! machine ([`Facts`]); this module only judges them and words the plan, so
//! tests can feed it any situation.

use crate::monitor::checks::RunKind;
use std::fmt::Write as _;
use std::io::Write;

/// The changing commands that understand `--dry-run`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// `axiom backup run`.
    Backup,
    /// `axiom updates run [--only|--skip KINDS]`.
    UpdatesRun { kinds: crate::updates::Kinds },
    /// `axiom reboot run [--test]`.
    RebootRun { test: bool },
    /// `axiom boot recover`.
    BootRecover,
    /// `axiom apps update [--now]`.
    AppsUpdate { now: bool },
    /// `axiom aio backup`.
    AioBackup,
    /// `axiom nightly` (V-042): the order of the steps and which are skipped.
    Nightly,
}

impl Command {
    /// The tools the real run requires, in the order the real run checks.
    /// The real commands read this list too (V-154): one list, so that the
    /// plan can never promise what the run does not check.
    #[must_use]
    pub fn tools(self) -> &'static [&'static str] {
        match self {
            Self::Backup => &["borg", "docker", "mountpoint", "df", "hostname", "sync"],
            Self::UpdatesRun { .. } => &["apt-get", "systemctl", "docker", "curl"],
            Self::RebootRun { .. } => &["docker", "needrestart", "systemctl"],
            Self::BootRecover => &["docker", "mountpoint", "timeout"],
            Self::AppsUpdate { .. } => &["docker", "timeout"],
            Self::AioBackup => &["docker"],
            Self::Nightly => &[
                "borg",
                "docker",
                "mountpoint",
                "df",
                "hostname",
                "sync",
                "apt-get",
                "systemctl",
                "curl",
                "needrestart",
                "timeout",
            ],
        }
    }

    /// The command line, for the heading.
    #[must_use]
    pub fn display(self) -> String {
        match self {
            Self::Backup => "backup run".to_owned(),
            Self::UpdatesRun { kinds } => match (kinds.system, kinds.containers) {
                (true, false) => "updates run --only system".to_owned(),
                (false, true) => "updates run --only containers".to_owned(),
                _ => "updates run".to_owned(),
            },
            Self::RebootRun { test: false } => "reboot run".to_owned(),
            Self::RebootRun { test: true } => "reboot run --test".to_owned(),
            Self::BootRecover => "boot recover".to_owned(),
            Self::AppsUpdate { now: false } => "apps update".to_owned(),
            Self::AppsUpdate { now: true } => "apps update --now".to_owned(),
            Self::AioBackup => "aio backup".to_owned(),
            Self::Nightly => "nightly".to_owned(),
        }
    }

    /// Whether an existing run marker stops the real run (a boot recovery
    /// exists for exactly that case; the app update does not use the marker).
    fn marker_blocks(self) -> bool {
        matches!(
            self,
            Self::Backup | Self::UpdatesRun { .. } | Self::RebootRun { .. } | Self::AioBackup
        )
    }

    /// Whether the real run takes the exclusive AIO Borg repository lock.
    fn needs_aio_borg(self) -> bool {
        matches!(
            self,
            Self::UpdatesRun {
                kinds: crate::updates::Kinds { system: true, .. }
            } | Self::RebootRun { .. }
                | Self::AppsUpdate { .. }
                | Self::AioBackup
                | Self::Nightly
        )
    }
}

/// A list as the caller could load it: the entries or the reason it failed.
pub type ListFact = std::result::Result<Vec<String>, String>;

/// What the caller read from the machine. Nothing here was changed to get
/// it; locks are only tried and released at once.
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)]
pub struct Facts {
    /// Required tools that are not installed.
    pub missing_tools: Vec<String>,
    /// `Err(reason)` if the state or log directory is missing or not private.
    pub private_dirs: std::result::Result<(), String>,
    /// The maintenance lock was free.
    pub maintenance_free: bool,
    /// The exclusive lock `aio-borg` was free (`None`: not probed).
    pub aio_borg_free: Option<bool>,
    /// State of the run marker and its detail.
    pub marker: (RunKind, String),
    /// A nightly run holds its lock.
    pub nightly_active: bool,
    /// Backup targets (existence checked for `backup run`).
    pub targets: Option<ListFact>,
    /// Managed Compose files in startup order.
    pub compose: Option<ListFact>,
    /// Endpoint URLs checked after the updates.
    pub healthchecks: Option<ListFact>,
    /// `[[service]]` entries of `services.toml` (V-155): with them the run
    /// stops, saves and starts group by group.
    pub services: Vec<crate::lists::ServiceDef>,
    /// `Err(reason)` if the settings the run needs are unusable.
    pub settings: std::result::Result<(), String>,
    /// For `apps update`: the configured ISO weekday (0 = off) and today's.
    pub weekday: Option<(u8, u8)>,
    /// For `nightly`: whether there are system snapshots.
    pub snapshot_root: Option<bool>,
    /// `AIO_ENABLED` (V-298).
    pub aio: bool,
    /// `AIO_OWN_BACKUP` (V-411).
    pub aio_own: bool,
    /// For `backup run`: what a snapshot can hold (V-418).
    pub snapshots: Option<crate::backup::SnapshotPlan>,
    /// For `nightly`: the steps `NIGHTLY_SKIP` switches off.
    pub skip: Vec<String>,
    /// The retention of the backup: daily and monthly states kept.
    pub keep: (u32, u32),
    /// The mount points of the RAID and of the backup disk.
    pub mounts: Vec<String>,
}

impl Facts {
    /// Facts of a quiet, complete machine (the starting point for tests).
    #[must_use]
    pub fn quiet() -> Self {
        Self {
            missing_tools: Vec::new(),
            private_dirs: Ok(()),
            maintenance_free: true,
            aio_borg_free: Some(true),
            marker: (RunKind::None, String::new()),
            nightly_active: false,
            targets: None,
            compose: None,
            healthchecks: None,
            services: Vec::new(),
            settings: Ok(()),
            weekday: None,
            snapshot_root: None,
            aio: true,
            aio_own: false,
            snapshots: None,
            skip: Vec::new(),
            keep: (crate::backup::KEEP_DAILY, crate::backup::KEEP_MONTHLY),
            mounts: vec!["/mnt/data-raid".to_owned(), "/mnt/data-backup".to_owned()],
        }
    }
}

/// One checked precondition: `Ok(detail)` or `Err(reason)`.
#[derive(Debug, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub result: std::result::Result<String, String>,
}

/// The result of a dry run.
#[derive(Debug, PartialEq, Eq)]
pub struct Report {
    pub command: String,
    pub checks: Vec<Check>,
    pub steps: Vec<String>,
}

impl Report {
    /// Whether the real run would start (no check failed).
    #[must_use]
    pub fn passed(&self) -> bool {
        self.checks.iter().all(|c| c.result.is_ok())
    }

    /// The text of the report.
    #[must_use]
    pub fn render(&self) -> String {
        let mut text = String::new();
        let _ = writeln!(
            text,
            "Dry run of 'axiom {}': nothing is changed.\n\nChecks:",
            self.command
        );
        for check in &self.checks {
            let line = match &check.result {
                Ok(detail) => crate::ui::mark_line(crate::ui::Mark::Ok, &check.name, detail),
                Err(reason) => crate::ui::mark_line(crate::ui::Mark::Fail, &check.name, reason),
            };
            let _ = writeln!(text, "  {line}");
        }
        let _ = writeln!(text, "\nPlan:");
        for (index, step) in self.steps.iter().enumerate() {
            let _ = writeln!(text, "  {}. {step}", index + 1);
        }
        let failed = self.checks.iter().filter(|c| c.result.is_err()).count();
        if failed == 0 {
            let _ = writeln!(text, "\nThe real run would start.");
        } else {
            let _ = writeln!(
                text,
                "\nThe real run would NOT start: {failed} check(s) failed."
            );
        }
        text
    }

    /// Writes the report; `true` if the real run would start.
    pub fn print(&self, out: &mut dyn Write) -> bool {
        let _ = out.write_all(self.render().as_bytes());
        let _ = out.flush();
        self.passed()
    }
}

fn check(name: &str, result: std::result::Result<String, String>) -> Check {
    Check {
        name: name.to_owned(),
        result,
    }
}

fn list_check(name: &str, fact: Option<&ListFact>) -> Option<Check> {
    fact.map(|list| match list {
        Ok(entries) => check(name, Ok(format!("{} entries", entries.len()))),
        Err(reason) => check(name, Err(reason.clone())),
    })
}

fn entries(fact: Option<&ListFact>) -> &[String] {
    match fact {
        Some(Ok(list)) => list,
        _ => &[],
    }
}

fn names(list: &[String]) -> String {
    if list.is_empty() {
        "(none)".to_owned()
    } else {
        list.join(", ")
    }
}

fn reversed(list: &[String]) -> Vec<String> {
    list.iter().rev().cloned().collect()
}

fn checks(command: Command, facts: &Facts) -> Vec<Check> {
    let mut found = Vec::new();
    found.push(check(
        "required tools",
        if facts.missing_tools.is_empty() {
            Ok(command.tools().join(", "))
        } else {
            Err(format!("not installed: {}", facts.missing_tools.join(", ")))
        },
    ));
    found.push(check(
        "private state and log directories",
        facts.private_dirs.clone().map(|()| String::new()),
    ));
    found.push(check(
        "maintenance lock",
        if facts.maintenance_free {
            Ok("free".to_owned())
        } else {
            Err("another maintenance run is active".to_owned())
        },
    ));
    if command.needs_aio_borg()
        && let Some(free) = facts.aio_borg_free
    {
        found.push(check(
            "AIO Borg repository lock",
            if free {
                Ok("free".to_owned())
            } else {
                Err("busy; the real run would be deferred".to_owned())
            },
        ));
    }
    let (kind, detail) = &facts.marker;
    if command.marker_blocks() {
        found.push(check(
            "run marker",
            match kind {
                RunKind::None => Ok("none".to_owned()),
                RunKind::Active => Err(format!("a run is active ({detail})")),
                RunKind::Stale => Err(format!(
                    "an unfinished run is left over ({detail}); 'axiom boot recover' resolves it"
                )),
            },
        ));
    }
    for (name, fact) in [
        ("backup targets", facts.targets.as_ref()),
        ("managed Compose list", facts.compose.as_ref()),
        ("endpoint list", facts.healthchecks.as_ref()),
    ] {
        found.extend(list_check(name, fact));
    }
    found.push(check(
        "settings",
        facts.settings.clone().map(|()| String::new()),
    ));
    if command == Command::Nightly {
        found.push(check(
            "nightly lock",
            if facts.nightly_active {
                Err("another nightly run is active".to_owned())
            } else {
                Ok("free".to_owned())
            },
        ));
    }
    if facts.nightly_active && command == Command::BootRecover {
        found.push(check(
            "nightly run",
            Ok("active; the recovery check is left to it unless this is its own step".to_owned()),
        ));
    }
    found
}

/// The plan of `backup run`: with `[[service]]` entries the run goes group
/// by group exactly as `Lists::groups` forms them (V-155), else all at once.
#[allow(clippy::too_many_lines)] // one plan, in the order of the run
fn backup_steps(facts: &Facts, compose: &[String]) -> Vec<String> {
    let mut steps = vec![
        "take the maintenance lock and the exclusive lock of the Borg repository".to_owned(),
        format!(
            "check both mounts, the repository path and the free space of the backup disk (prune first at {} % use)",
            crate::backup::DISK_MAX_PERCENT
        ),
        format!(
            "record the running services of the managed Compose files ({})",
            names(compose)
        ),
    ];
    let lists = crate::backup::Lists {
        targets: entries(facts.targets.as_ref()).to_vec(),
        compose: compose.to_vec(),
        services: facts.services.clone(),
    };
    let snapshots = facts.snapshots.clone().unwrap_or_default();
    if snapshots.system {
        steps.push(
            "snapshot of / and borg create archive 'system-disk' from it (nothing is stopped)"
                .to_owned(),
        );
    }
    if facts.aio_own {
        steps.push(
            "AIO: fetch the new images, STOP_CONTAINERS, snapshot its volumes, update and start at once (AUTOMATIC_UPDATES), then borg create '<stamp>-nextcloud-aio'; a snapshot stays until an archive is there"
                .to_owned(),
        );
    }
    let groups = lists.groups();
    let total = groups.len();
    // V-458: all stop, all snapshots are taken, all start; Borg reads after.
    let plain = facts.services.is_empty();
    let place = |n: usize| {
        if plain {
            String::new()
        } else {
            format!("group {}/{total}: ", n + 1)
        }
    };
    let taken = |n: usize| snapshots.groups.get(n);
    let held = |n: usize| matches!(taken(n), Some(Ok(())));
    let starts = |group: &crate::backup::Group| !group.compose.is_empty() || plain;
    let start = |n: usize, group: &crate::backup::Group| {
        if plain {
            "restore the services in list order and wait until they run".to_owned()
        } else {
            format!(
                "{}start in list order ({}) and wait until they run",
                place(n),
                names(&group.compose)
            )
        }
    };
    for (n, group) in groups.iter().enumerate() {
        if !group.compose.is_empty() {
            steps.push(if plain {
                format!("stop them in reverse order ({})", names(&reversed(compose)))
            } else {
                format!(
                    "{}stop in reverse order ({})",
                    place(n),
                    names(&reversed(&group.compose))
                )
            });
        } else if !plain {
            steps.push(format!("{}nothing is stopped", place(n)));
        }
    }
    for n in (0..total).filter(|&n| held(n)) {
        steps.push(format!("{}take the snapshot", place(n)));
    }
    for (n, group) in groups.iter().enumerate() {
        if held(n) && starts(group) {
            steps.push(format!("{}; Borg reads afterwards", start(n, group)));
        }
    }
    let mut order: Vec<usize> = (0..total).collect();
    order.sort_by_key(|&n| held(n));
    for n in order {
        let group = &groups[n];
        let waits = match taken(n) {
            Some(Err(reason)) if starts(group) => {
                format!(" (the services wait for Borg: {reason})")
            }
            _ => String::new(),
        };
        let from = if held(n) { " from the snapshot" } else { "" };
        if plain {
            steps.push(format!(
                "borg create for the targets ({}){from}{waits}",
                names(entries(facts.targets.as_ref()))
            ));
        } else {
            for archive in &group.archives {
                let left_out = if archive.excludes.is_empty() {
                    String::new()
                } else {
                    format!(", without {}", archive.excludes.join(", "))
                };
                let name = if archive.name.is_empty() {
                    "(whole)"
                } else {
                    &archive.name
                };
                steps.push(format!(
                    "{}borg create archive '{name}' for {}{left_out}{from}{waits}",
                    place(n),
                    names(&archive.paths)
                ));
            }
        }
        if starts(group) && !held(n) {
            steps.push(start(n, group));
        }
    }
    let (daily, monthly) = facts.keep;
    steps.push(format!(
        "borg prune ({daily} daily, {monthly} monthly), compact, sync; write the freshness marker"
    ));
    steps
}

fn steps(command: Command, facts: &Facts) -> Vec<String> {
    let compose = entries(facts.compose.as_ref());
    match command {
        Command::Backup => backup_steps(facts, compose),
        Command::UpdatesRun { kinds } => update_steps(kinds, facts),
        Command::RebootRun { test } => vec![
                "read the reboot reasons (needrestart) and the critical errors that block a reboot".to_owned(),
                if test {
                    "--test: a reboot without a reason is forced; blockers still apply".to_owned()
                } else {
                    "without a reason: 'No reboot is required.' and nothing else happens".to_owned()
                },
                "take the exclusive lock 'aio-borg' (busy: alert and retry next run)".to_owned(),
                "announce the restart before anything stops".to_owned(),
                if facts.aio {
                    "stop AIO, then the managed services".to_owned()
                } else {
                    "stop the managed services".to_owned()
                },
                format!("managed services stopped in reverse order ({})", names(&reversed(compose))),
                "write the 'planned-reboot' marker and run 'systemctl reboot'; boot recovery starts everything again".to_owned(),
            ],
        Command::BootRecover => vec![
            format!(
                "at most {} attempts per boot; then one alert and stop",
                crate::recovery::MAX_ATTEMPTS
            ),
            "archive the old run marker, classify the boot (first start, planned or unplanned reboot)".to_owned(),
            format!(
                "wait for Docker ({} times {} s)",
                crate::recovery::DOCKER_ATTEMPTS,
                crate::recovery::DOCKER_DELAY.as_secs()
            ),
            format!(
                "check {}; nothing is ever mounted automatically",
                facts.mounts.join(" and ")
            ),
            format!(
                "start the recorded service plan, or all managed services ({})",
                names(compose)
            ),
            if facts.aio {
                "make sure AIO runs; never act on an unverified state".to_owned()
            } else {
                "Nextcloud AIO: skipped (AIO_ENABLED = false)".to_owned()
            },
            format!(
                "verify mounts{} services ({} times {} s); record the boot",
                if facts.aio { ", AIO and" } else { " and" },
                crate::recovery::VERIFY_ATTEMPTS,
                crate::recovery::VERIFY_DELAY.as_secs()
            ),
        ],
        Command::AppsUpdate { now } => {
            if !facts.aio {
                return vec!["AIO_ENABLED = false: there is no Nextcloud of AIO, nothing happens".to_owned()];
            }
            let mut plan = Vec::new();
            match (now, facts.weekday) {
                (false, Some((0, _))) => plan.push(
                    "NEXTCLOUD_APP_UPDATE_WEEKDAY=0: the app update is switched off, nothing happens".to_owned(),
                ),
                (false, Some((set, today))) if set != today => plan.push(format!(
                    "today is ISO weekday {today}, the update runs on {set}: nothing happens"
                )),
                _ => {}
            }
            plan.extend([
                "take the maintenance lock and the exclusive lock 'aio-borg'".to_owned(),
                "the AIO backup of today must exist (marker 'last-successful-aio-backup'), else an alert and stop".to_owned(),
                format!(
                    "wait until AIO is idle ({} times {} s)",
                    crate::apps::WAIT_ATTEMPTS,
                    crate::apps::WAIT_DELAY.as_secs()
                ),
                "occ app:update --all --showonly; only apps with a new version count".to_owned(),
                "occ app:update --all, then occ status; end maintenance mode and upgrade if needed".to_owned(),
                "report the apps that are no longer listed as updated".to_owned(),
            ]);
            plan
        }
        Command::Nightly => nightly_steps(facts),
        Command::AioBackup => vec![
            "take the maintenance lock and the exclusive lock 'aio-borg'".to_owned(),
            format!(
                "run /daily-backup.sh in the AIO master container (AIO may update itself; up to {} attempts)",
                crate::aio::control::ATTEMPTS
            ),
            "verify the script output, the Borg container and the Borg log, and the return to idle".to_owned(),
            "write the marker 'last-successful-aio-backup'; record the 'aio' event".to_owned(),
        ],
    }
}

/// The plan of `updates run`: only the stages the selected kinds have.
fn update_steps(kinds: crate::updates::Kinds, facts: &Facts) -> Vec<String> {
    let mut steps = vec!["take the maintenance lock; the safety gate must be green".to_owned()];
    if kinds.system && facts.aio {
        steps.push(
            "try the AIO daily backup (exclusive lock 'aio-borg'; a busy repository skips Docker updates)".to_owned(),
        );
    }
    if kinds.system {
        steps.extend([
            "apt-get update and a simulated dist-upgrade; removals are allowed only for packages that the same plan replaces (V-089)".to_owned(),
            if facts.aio {
                "Docker and containerd updates only with a confirmed AIO backup and a local backup today".to_owned()
            } else {
                "Docker and containerd updates only with a local backup today".to_owned()
            },
            "apt dist-upgrade, autoremove, clean".to_owned(),
        ]);
    }
    if kinds.containers {
        steps.push("restart the containers with the images pulled before the backup (docker compose up -d), check containers and endpoints, roll the images back on a failure, finish the rollback records".to_owned());
    }
    let hub = if kinds.system { "CrowdSec hub, " } else { "" };
    steps.push(format!(
        "final stages: {hub}image care, {} endpoint(s), WordPress",
        entries(facts.healthchecks.as_ref()).len()
    ));
    steps.push(if facts.aio {
        "wait until Nextcloud AIO is idle; record the 'upd' event".to_owned()
    } else {
        "record the 'upd' event".to_owned()
    });
    steps
}

/// The steps of a night in the order the run takes them, with the skipped
/// ones named (the run starts each as its own `axiom` command).
fn nightly_steps(facts: &Facts) -> Vec<String> {
    use crate::nightly::{Condition, STEPS};
    let mut plan = vec!["take the lock 'nightly'; a second night never starts".to_owned()];
    for def in STEPS {
        let command = format!("{} ('{}')", def.name, def.args.join(" "));
        let skipped = match def.condition {
            _ if facts.skip.iter().any(|name| name == def.name) => {
                Some("switched off by NIGHTLY_SKIP".to_owned())
            }
            Condition::RunMarkerPresent if facts.marker.0 == RunKind::None => {
                Some("no run marker is left over".to_owned())
            }
            Condition::SnapshotRoot if facts.snapshot_root != Some(true) => {
                Some("/ is not on Btrfs".to_owned())
            }
            Condition::AioEnabled if !facts.aio => Some("AIO_ENABLED = false".to_owned()),
            Condition::AioEnabled if facts.aio_own => {
                Some("AIO_OWN_BACKUP: part of the backup step".to_owned())
            }
            _ => None,
        };
        if let Some(reason) = skipped {
            plan.push(format!("{}: skipped ({reason})", def.name));
            continue;
        }
        plan.push(match def.name {
            "recovery" => format!(
                "{command}: runs first because a run marker exists ({})",
                facts.marker.1
            ),
            "backup" => format!("{command}: a failure does not skip the later steps"),
            "snapshot" => format!("{command}: runs; a failure only warns"),
            "updates" => match facts.weekday {
                _ if !facts.aio => format!("{command}: runs"),
                Some((0, _)) => format!(
                    "{command}: runs; the Nextcloud app update is off (NEXTCLOUD_APP_UPDATE_WEEKDAY=0)"
                ),
                Some((set, today)) if set != today => format!(
                    "{command}: runs; the Nextcloud apps follow on ISO weekday {set} (today {today}), and on the days after if it did not work"
                ),
                _ => format!("{command}: runs, then the Nextcloud app update"),
            },
            "reboot" => format!(
                "{command}: only with a reason; the summary is sent after the verified restart"
            ),
            _ => command,
        });
    }
    plan.push("send the summary of the night; record the 'nightly' event".to_owned());
    plan
}

/// Judges the facts and words the plan of `command`.
#[must_use]
pub fn build(command: Command, facts: &Facts) -> Report {
    Report {
        command: command.display(),
        checks: checks(command, facts),
        steps: steps(command, facts),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_nightly_plan_needs_every_tool_of_its_steps() {
        use super::Command::{AppsUpdate, Backup, Nightly, RebootRun, UpdatesRun};
        let all = crate::updates::Kinds::ALL;
        let nightly = Nightly.tools();
        for step in [
            Backup,
            UpdatesRun { kinds: all },
            RebootRun { test: false },
            AppsUpdate { now: false },
        ] {
            for tool in step.tools() {
                assert!(nightly.contains(tool), "{tool} of {}", step.display());
            }
        }
    }

    use super::*;

    fn updates(kinds: crate::updates::Kinds) -> Command {
        Command::UpdatesRun { kinds }
    }

    #[test]
    fn the_update_plan_follows_only_and_skip() {
        // V-256: `--only containers` must not show apt and AIO.
        let facts = Facts::quiet();
        let plan = |words: &[&str]| {
            let kinds = crate::updates::Kinds::parse(words).unwrap();
            build(updates(kinds), &facts).render()
        };
        let containers = plan(&["--only", "containers"]);
        assert!(containers.starts_with("Dry run of 'axiom updates run --only containers'"));
        for absent in ["apt", "AIO daily backup", "CrowdSec"] {
            let steps = containers.split("Plan:").nth(1).unwrap_or_default();
            assert!(!steps.contains(absent), "{absent}: {containers}");
        }
        assert!(containers.contains("docker compose up -d"));
        let system = plan(&["--skip", "containers"]);
        assert!(system.contains("apt dist-upgrade") && system.contains("CrowdSec"));
        assert!(!system.contains("docker compose up -d"), "{system}");
    }

    #[test]
    fn the_numbers_of_the_backup_plan_come_from_the_settings() {
        let mut facts = Facts::quiet();
        facts.keep = (14, 3);
        let text = build(Command::Backup, &facts).render();
        assert!(text.contains("borg prune (14 daily, 3 monthly)"), "{text}");
    }

    #[allow(clippy::unnecessary_wraps)]
    fn listed(items: &[&str]) -> ListFact {
        Ok(items.iter().map(|s| (*s).to_owned()).collect())
    }

    #[test]
    fn the_nightly_plan_names_skipped_steps_and_a_running_night_blocks() {
        let mut facts = Facts::quiet();
        facts.snapshot_root = Some(false);
        facts.weekday = Some((3, 5));
        facts.marker = (RunKind::Stale, "status=failed".to_owned());
        let report = build(Command::Nightly, &facts);
        let text = report.render();
        assert!(report.passed());
        assert!(text.contains("recovery ('boot recover'): runs first because a run marker exists"));
        assert!(text.contains("snapshot: skipped (/ is not on Btrfs)"));
        assert!(
            text.contains("the Nextcloud apps follow on ISO weekday 3 (today 5)"),
            "{text}"
        );
        facts.nightly_active = true;
        let report = build(Command::Nightly, &facts);
        assert!(!report.passed());
        assert!(
            report
                .render()
                .contains("[fail] nightly lock: another nightly run is active")
        );
    }

    #[test]
    fn the_nightly_plan_names_every_step_of_the_list() {
        let mut facts = Facts::quiet();
        facts.snapshot_root = Some(true);
        facts.weekday = Some((3, 3));
        let text = build(Command::Nightly, &facts).render();
        for step in crate::nightly::STEPS {
            assert!(
                text.contains(step.name),
                "{} missing in:\n{text}",
                step.name
            );
        }
    }

    #[test]
    fn a_quiet_machine_lets_the_backup_start_and_the_plan_names_the_lists() {
        let mut facts = Facts::quiet();
        facts.targets = Some(listed(&["/etc", "/opt/docker"]));
        facts.compose = Some(listed(&[
            "/opt/docker/a/compose.yml",
            "/opt/docker/b/compose.yml",
        ]));
        let report = build(Command::Backup, &facts);
        assert!(report.passed());
        let text = report.render();
        assert!(text.contains(
            "stop them in reverse order (/opt/docker/b/compose.yml, /opt/docker/a/compose.yml)"
        ));
        assert!(text.ends_with("The real run would start.\n"));
    }

    #[test]
    fn with_services_the_backup_plan_names_the_groups_and_archives_of_the_real_run() {
        // V-155: the rehearsal shows what the run does, group by group.
        let service = |name: &str, compose: Option<&str>, paths: &[&str], needs: &[&str]| {
            crate::lists::ServiceDef {
                name: name.to_owned(),
                compose: compose.map(str::to_owned),
                paths: paths.iter().map(|p| (*p).to_owned()).collect(),
                needs: needs.iter().map(|n| (*n).to_owned()).collect(),
            }
        };
        let mut facts = Facts::quiet();
        facts.targets = Some(listed(&["/srv/a", "/srv/b", "/etc"]));
        facts.compose = Some(listed(&["/opt/docker/a/c.yml", "/opt/docker/b/c.yml"]));
        facts.services = vec![
            service("a", Some("/opt/docker/a/c.yml"), &["/srv/a"], &[]),
            service("b", Some("/opt/docker/b/c.yml"), &["/srv/b"], &["a"]),
        ];
        let text = build(Command::Backup, &facts).render();
        assert!(
            text.contains(
                "group 1/2: stop in reverse order (/opt/docker/b/c.yml, /opt/docker/a/c.yml)"
            ),
            "{text}"
        );
        assert!(
            text.contains("group 1/2: borg create archive 'a' for /srv/a"),
            "{text}"
        );
        assert!(
            text.contains("group 1/2: borg create archive 'b' for /srv/b"),
            "{text}"
        );
        assert!(text.contains("group 2/2: nothing is stopped"), "{text}");
        assert!(
            text.contains("group 2/2: borg create archive 'rest' for /etc"),
            "{text}"
        );
        assert!(
            !text.contains("borg create for the targets"),
            "not the old plan: {text}"
        );
    }

    #[test]
    fn a_snapshot_starts_the_services_before_borg_and_a_waiting_group_says_why() {
        // V-418: the plan read as if the services stood while Borg reads.
        let service = |name: &str| crate::lists::ServiceDef {
            name: name.to_owned(),
            compose: Some(format!("/opt/docker/{name}/c.yml")),
            paths: vec![format!("/srv/{name}")],
            needs: Vec::new(),
        };
        let mut facts = Facts::quiet();
        facts.targets = Some(listed(&["/srv/a", "/srv/b"]));
        facts.compose = Some(listed(&["/opt/docker/a/c.yml", "/opt/docker/b/c.yml"]));
        facts.services = vec![service("a"), service("b")];
        facts.snapshots = Some(crate::backup::SnapshotPlan {
            system: true,
            groups: vec![Ok(()), Err("/srv/b is not on Btrfs".to_owned())],
        });
        let text = build(Command::Backup, &facts).render();
        let at = |what: &str| {
            text.find(what)
                .unwrap_or_else(|| panic!("{what} in:\n{text}"))
        };
        assert!(at("archive 'system-disk'") < at("group 1/2: stop"));
        let taken = at("group 1/2: take the snapshot");
        let start = at("group 1/2: start in list order (/opt/docker/a/c.yml)");
        let read = at("group 1/2: borg create archive 'a' for /srv/a from the snapshot");
        assert!(taken < start && start < read, "{text}");
        let read =
            at("group 2/2: borg create archive 'b' for /srv/b (the services wait for Borg: /srv/b");
        assert!(read < at("group 2/2: start in list order"), "{text}");
    }

    #[test]
    fn every_failed_precondition_is_listed_and_stops_the_real_run() {
        let mut facts = Facts::quiet();
        facts.missing_tools = vec!["borg".to_owned()];
        facts.maintenance_free = false;
        facts.marker = (RunKind::Stale, "status=failed".to_owned());
        facts.targets = Some(Err("/mnt/x does not exist".to_owned()));
        let report = build(Command::Backup, &facts);
        assert!(!report.passed());
        let text = report.render();
        assert!(text.contains("[fail] required tools: not installed: borg"));
        assert!(text.contains("[fail] maintenance lock: another maintenance run is active"));
        assert!(text.contains("[fail] run marker: an unfinished run is left over"));
        assert!(text.contains("[fail] backup targets: /mnt/x does not exist"));
        assert!(text.ends_with("The real run would NOT start: 4 check(s) failed.\n"));
    }

    #[test]
    fn boot_recovery_accepts_a_leftover_run_marker_and_apps_update_ignores_it() {
        let mut facts = Facts::quiet();
        facts.marker = (RunKind::Stale, "status=interrupted".to_owned());
        facts.compose = Some(listed(&["/opt/docker/a/compose.yml"]));
        assert!(build(Command::BootRecover, &facts).passed());
        assert!(build(Command::AppsUpdate { now: true }, &facts).passed());
        assert!(!build(updates(crate::updates::Kinds::ALL), &facts).passed());
    }

    #[test]
    fn a_busy_aio_repository_stops_only_the_commands_that_take_it() {
        let mut facts = Facts::quiet();
        facts.aio_borg_free = Some(false);
        facts.compose = Some(listed(&["/opt/docker/a/compose.yml"]));
        assert!(build(Command::Backup, &facts).passed());
        assert!(!build(Command::AioBackup, &facts).passed());
        assert!(!build(Command::RebootRun { test: false }, &facts).passed());
    }

    #[test]
    fn the_app_update_says_when_the_weekday_does_not_fit() {
        let mut facts = Facts::quiet();
        facts.weekday = Some((6, 2));
        let text = build(Command::AppsUpdate { now: false }, &facts).render();
        assert!(text.contains("today is ISO weekday 2, the update runs on 6: nothing happens"));
        let forced = build(Command::AppsUpdate { now: true }, &facts).render();
        assert!(!forced.contains("nothing happens"));
        facts.weekday = Some((0, 2));
        let off = build(Command::AppsUpdate { now: false }, &facts).render();
        assert!(off.contains("switched off"));
    }

    #[test]
    fn the_reboot_test_flag_changes_the_plan() {
        let facts = Facts::quiet();
        assert!(
            build(Command::RebootRun { test: false }, &facts)
                .render()
                .contains("'No reboot is required.'")
        );
        assert!(
            build(Command::RebootRun { test: true }, &facts)
                .render()
                .contains("--test: a reboot without a reason is forced")
        );
    }

    #[test]
    fn without_aio_no_plan_promises_an_aio_step() {
        // V-298
        let mut facts = Facts::quiet();
        facts.aio = false;
        facts.weekday = Some((6, 6));
        let text = |command| build(command, &facts).render();
        let night = text(Command::Nightly);
        assert!(
            night.contains("aio-backup: skipped (AIO_ENABLED = false)"),
            "{night}"
        );
        assert!(!night.contains("Nextcloud app update"), "{night}");
        let updates = text(updates(crate::updates::Kinds::ALL));
        assert!(
            updates.contains("only with a local backup today")
                && !updates.contains("AIO daily backup"),
            "{updates}"
        );
        assert!(!text(Command::RebootRun { test: false }).contains("stop AIO"));
        assert!(text(Command::BootRecover).contains("verify mounts and services"));
    }
}
