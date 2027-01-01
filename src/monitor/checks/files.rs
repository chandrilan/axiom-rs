//! Checks that read the marker files of the other AXIOM parts.

use super::{BORG_CHECK_MAX_DAYS, Ctx, REBOOT_PENDING_GRACE, STALE_RUN_SECONDS, TICK_MAX_AGE};
use crate::monitor::CheckResult;
use crate::monitor::state::state_file;
use crate::state::{RunState, RunStatus};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, SystemTime};

/// State of the run marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunKind {
    None,
    /// A live process is working.
    Active,
    /// Left over: dead process, other boot, or a failed/interrupted state.
    Stale,
}

/// The classified run marker.
#[derive(Clone, Debug)]
pub struct RunMarkerInfo {
    pub kind: RunKind,
    pub detail: String,
    /// Start of the run (0 if unknown).
    pub started: i64,
}

fn exists_or_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Classifies the run marker (`active-run`).
#[must_use]
pub fn inspect_run_marker(ctx: &Ctx) -> RunMarkerInfo {
    inspect_run_marker_at(&ctx.paths)
}

/// Classifies the run marker (`active-run`) below `paths`.
#[must_use]
pub fn inspect_run_marker_at(paths: &crate::paths::Paths) -> RunMarkerInfo {
    let none = |kind, detail: &str| RunMarkerInfo {
        kind,
        detail: detail.to_owned(),
        started: 0,
    };
    let state = RunState::new(paths.run_marker());
    let marker = match state.read() {
        Ok(None) => return none(RunKind::None, ""),
        Ok(Some(m)) => m,
        Err(_) => return none(RunKind::Stale, "the run marker is not a regular file"),
    };
    let detail = format!("status={}, phase={}", marker.describe(), marker.phase);
    let started = marker.started_at.max(0);
    if marker.status == RunStatus::Done {
        return RunMarkerInfo {
            kind: RunKind::None,
            detail,
            started,
        };
    }
    let alive = paths.proc_dir().join(marker.pid.to_string()).exists();
    if marker.status == RunStatus::Running && alive {
        let current = crate::reboot::boot_id(paths);
        let same_boot = current.is_none_or(|c| {
            marker.boot_id.is_empty() || marker.boot_id == c || marker.boot_id == "unknown"
        });
        if same_boot {
            return RunMarkerInfo {
                kind: RunKind::Active,
                detail,
                started,
            };
        }
    }
    RunMarkerInfo {
        kind: RunKind::Stale,
        detail,
        started,
    }
}

pub(super) fn run_marker(ctx: &Ctx) -> Vec<CheckResult> {
    let info = inspect_run_marker(ctx);
    let mut out = Vec::new();
    match info.kind {
        RunKind::None => {
            out.push(CheckResult::ok("run:unfinished"));
            out.push(CheckResult::ok("run:duration"));
        }
        RunKind::Active => {
            out.push(CheckResult::ok("run:unfinished"));
            let limit = ctx.options.long_run_limit;
            let warn_at = crate::timefmt::clock_today(ctx.now, &ctx.zone, &ctx.options.warn_at)
                .or_else(|| crate::timefmt::clock_today(ctx.now, &ctx.zone, "08:00"));
            if info.started > 0
                && ctx.now - info.started > limit
                && ctx.now - info.started <= HARD_RUN_LIMIT
                && borg_is_reading(ctx)
            {
                // V-165: long, but working (a one-off large change of the data).
                out.push(CheckResult::ok("run:duration"));
            } else if info.started > 0 && ctx.now - info.started > limit {
                out.push(CheckResult::fail_now(
                    "run:duration",
                    &format!(
                        "a run has been active for {} min (usual: {} min at most; {})",
                        (ctx.now - info.started) / 60,
                        limit / 60,
                        info.detail
                    ),
                ));
            } else if let Some(at) =
                warn_at.filter(|at| info.started > 0 && info.started < *at && ctx.now >= *at)
            {
                out.push(CheckResult::fail_now(
                    "run:duration",
                    &format!(
                        "a run that started at {} is still active after {} ({})",
                        crate::timefmt::format_epoch(info.started, &ctx.zone, "%H:%M"),
                        crate::timefmt::format_epoch(at, &ctx.zone, "%H:%M"),
                        info.detail
                    ),
                ));
            } else {
                out.push(CheckResult::ok("run:duration"));
            }
        }
        RunKind::Stale => {
            out.push(CheckResult::ok("run:duration"));
            let modified = file_epoch(&ctx.paths.run_marker()).unwrap_or(ctx.now);
            if ctx.now - modified > STALE_RUN_SECONDS {
                out.push(CheckResult::fail_now(
                    "run:unfinished",
                    &format!(
                        "an unfinished run is left over ({}); recovery has not resolved it",
                        info.detail
                    ),
                ));
            } else {
                out.push(CheckResult::ok("run:unfinished"));
            }
        }
    }
    out
}

/// Modification time of a file in epoch seconds.
pub(crate) fn file_epoch(path: &Path) -> Option<i64> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    match modified.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_secs()).ok(),
        Err(_) => None,
    }
}

/// `age` of a marker timestamp that must not lie in the future.
fn marker_age(now: i64, stamp: i64) -> Option<i64> {
    (stamp <= now).then_some(now - stamp)
}

/// Is the job paused by the operator (V-105)? A paused job owes no run, so
/// what is old because of the pause is no alarm; a real failure still is.
fn paused(ctx: &Ctx, job: &str) -> bool {
    // V-150: a running full repository check holds back the backups the
    // same way; the time it takes is no age.
    (job == "nightly" && crate::repohold::active(&ctx.paths).is_some())
        || crate::tick::state::State::load(&ctx.paths)
            .job(job)
            .paused
            .is_some_and(|until| until > ctx.now)
}

/// When the last pause of the job ended (0: never). What is old counts from
/// then on, so that after `resume` the next regular run is awaited and no
/// alarm comes for the time of the pause.
fn pause_end(ctx: &Ctx, job: &str) -> i64 {
    let entry = crate::tick::state::State::load(&ctx.paths).job(job);
    let pause = entry
        .paused
        .filter(|until| *until <= ctx.now && entry.pause_since.is_some())
        .unwrap_or(0);
    if job == "nightly" {
        pause.max(crate::repohold::last_end(&ctx.paths))
    } else {
        pause
    }
}

pub(super) fn backups(ctx: &Ctx) -> Vec<CheckResult> {
    let on_hold = paused(ctx, "nightly");
    let floor = pause_end(ctx, "nightly");
    let mut out = Vec::new();
    let now = ctx.now;
    let limit_hours = ctx.settings.missed_run_hours;
    let limit_seconds = i64::try_from(limit_hours * 3600).unwrap_or(i64::MAX);
    let nightly = state_file(&ctx.paths, "last-nightly");
    let success = state_file(&ctx.paths, "last-successful-backup");
    let aio_success = state_file(&ctx.paths, "last-successful-aio-backup");
    let nightly_present = fs::symlink_metadata(&nightly).is_ok_and(|m| m.file_type().is_file());
    if nightly_present {
        let status = crate::kv::value(&nightly, "status").unwrap_or_else(|| "unknown".to_owned());
        let finished = crate::kv::epoch(&nightly, "finished_at").unwrap_or(0);
        let reboot_marker = state_file(&ctx.paths, "planned-reboot");
        match marker_age(now, finished.max(floor))
            .filter(|_| finished > 0 || crate::kv::epoch(&nightly, "finished_at").is_some())
        {
            None => out.push(CheckResult::fail_now(
                "run:missed",
                "the nightly run marker has an invalid or future timestamp",
            )),
            Some(age) => {
                if status != "ok" && status != "reboot-pending" {
                    out.push(CheckResult::fail_now(
                        "run:missed",
                        &format!(
                            "the last nightly run ended with status {status} {} h ago; no successful run since",
                            age / 3600
                        ),
                    )
                    // V-228: the report of that night was the alert, until
                    // the next night is overdue as well.
                    .told_if(status == "failed" && age <= limit_seconds));
                } else if status == "reboot-pending"
                    && age > REBOOT_PENDING_GRACE
                    && exists_or_link(&reboot_marker)
                {
                    out.push(CheckResult::fail_now(
                        "run:missed",
                        &format!(
                            "the nightly run requested a reboot {} min ago and the planned-reboot marker is still there; boot recovery has not confirmed the restart",
                            age / 60
                        ),
                    ));
                } else if age > limit_seconds && !on_hold {
                    out.push(CheckResult::fail_now(
                        "run:missed",
                        &format!(
                            "no successful nightly run for {} h (limit {limit_hours} h)",
                            age / 3600
                        ),
                    ));
                } else {
                    out.push(CheckResult::ok("run:missed"));
                }
            }
        }
        out.push(backup_marker(
            ctx,
            crate::kv::epoch(&success, "timestamp").map(|s| s.max(floor)),
            "backup:manual-borg",
            "the local backup marker is dated in the future",
            "no confirmed local backup for",
            "no confirmed local backup is recorded",
            on_hold,
        ));
    } else if let Some(stamp) = crate::kv::epoch(&success, "timestamp") {
        match marker_age(now, stamp.max(floor)) {
            None => out.push(CheckResult::fail_now(
                "run:missed",
                "the local backup marker is dated in the future",
            )),
            Some(age) if age > limit_seconds && !on_hold => out.push(CheckResult::fail_now(
                "run:missed",
                &format!(
                    "no successful backup run was confirmed for {} h (limit {limit_hours} h)",
                    age / 3600
                ),
            )),
            Some(_) => out.push(CheckResult::ok("run:missed")),
        }
    } else {
        out.push(CheckResult::not_yet(
            "run:missed",
            "no confirmed successful backup run is recorded",
        ));
    }
    if !ctx.options.without_aio {
        out.push(aio_backup(ctx, &aio_success));
        out.push(apps_deferred(ctx));
    }
    out.extend(archives_saved(ctx));
    out.extend(long_waits(ctx));
    out.push(restore_mount(ctx));
    out
}

/// V-738: a job that was put off and has not run for a day.
fn long_waits(ctx: &Ctx) -> Vec<CheckResult> {
    const TOO_LONG: i64 = 24 * 3600;
    let schedule = crate::tick::conf::Config::load(&ctx.paths);
    let locks = crate::lock::Locks::open(ctx.paths.lock_dir()).ok();
    let runs = |job: &str| {
        locks
            .as_ref()
            .is_some_and(|locks| locks.is_held(&format!("job-{job}")))
    };
    schedule
        .jobs
        .iter()
        .filter(|job| {
            let note = ctx.paths.state_dir().join(format!("defer-{}", job.name));
            note.exists()
        })
        .map(|job| {
            let key = format!("wait:{}", job.name);
            let since = crate::defer::pending(&ctx.paths, &job.name).filter(|at| *at > 0);
            // V-752: a job that is at work does not wait.
            if since.is_some_and(|at| ctx.now - at > TOO_LONG) && !runs(&job.name) {
                CheckResult::fail(
                    &key,
                    &format!(
                        "job {} has been waiting for more than a day to run; 'axiom watch' shows what holds the maintenance",
                        job.name
                    ),
                )
            } else {
                CheckResult::ok(&key)
            }
        })
        .collect()
}

/// V-116: a job the tick started ended with an error the last time. A later
/// success replaces the entry. V-316: the failure of a planned job stays open
/// until its next run, however rare it is; entries of jobs that no longer run
/// are forgotten after a week. A run that met an invalid configuration is no
/// failed job (V-315) while the tick will make it up or its next slot is near;
/// a slot that is lost is reported.
pub fn job_results(ctx: &Ctx) -> Vec<CheckResult> {
    use crate::schedule::Expr;
    const FORGET_AFTER: i64 = 7 * 24 * 3600;
    const FORGET_UNPLANNED: i64 = 24 * 3600;
    let schedule = crate::tick::conf::Config::load(&ctx.paths);
    let planned = |job: &str| {
        schedule
            .find(job)
            .map(|j| &j.expr)
            .filter(|expr| !matches!(expr, Expr::Off))
    };
    crate::jobresult::all(&ctx.paths)
        .into_iter()
        .filter(|r| {
            // V-526: what no schedule runs again goes after a day without news.
            let after = if r.code != 0 && planned(&r.job).is_none() {
                FORGET_UNPLANNED
            } else {
                FORGET_AFTER
            };
            ctx.now - r.when < after || (r.code != 0 && planned(&r.job).is_some())
        })
        .map(|r| {
            let key = format!("job:{}", r.job);
            let lost = planned(&r.job).is_some_and(|expr| !expr.is_every())
                && crate::defer::pending(&ctx.paths, &r.job).is_none();
            if r.code == 0 || (r.bad_config && !lost) {
                return CheckResult::ok(&key);
            }
            let why = match (&r.reason, r.bad_config) {
                (Some(reason), true) => format!(
                    ": {reason}; it is not made up, start it with 'axiom schedule run {}'",
                    r.job
                ),
                (Some(reason), false) => format!(": {reason}"),
                (None, _) => "; `axiom history` and the incident folder show why".to_owned(),
            };
            CheckResult::fail(
                &key,
                &format!(
                    "job {} ended with exit code {} on {}{why}",
                    r.job,
                    r.code,
                    crate::timefmt::format_epoch(r.when, &ctx.zone, "%F %H:%M")
                ),
            )
            .told_if(r.told)
        })
        .collect()
}

/// The open findings of `health run` (V-133) as checks: `health:<key>`,
/// failing at once (the finding is already deduplicated by its own state),
/// with the severity in front of the detail. Notices stay in the archive. A
/// finding that ended is no longer listed; [`super::close_ended`] turns it into a
/// passing result so that the monitor announces the recovery.
pub fn health(ctx: &Ctx) -> Vec<CheckResult> {
    crate::health::open_findings(&ctx.paths)
        .into_iter()
        .filter(|(severity, _, _)| severity != "notice")
        .map(|(severity, key, detail)| {
            CheckResult::fail_now(&format!("health:{key}"), &format!("{severity}: {detail}"))
        })
        .collect()
}

/// Seconds before the nightly run in which a Borg mount is in the way.
const MOUNT_WARN_AHEAD: i64 = 2 * 3600;
/// Seconds after which a Borg mount is forgotten rather than in use.
const MOUNT_FORGOTTEN: i64 = 24 * 3600;

/// Whether the nightly run starts within the next `seconds`.
fn nightly_within(ctx: &Ctx, seconds: i64) -> bool {
    let local = |at: i64| {
        jiff::Timestamp::from_second(at)
            .ok()
            .map(|t| ctx.zone.to_datetime(t))
    };
    let (Some(now), Some(end)) = (local(ctx.now), local(ctx.now + seconds)) else {
        return false;
    };
    let conf = crate::tick::conf::Config::load(&ctx.paths);
    crate::schedule::next_slot(&conf.job("nightly").expr, now).is_some_and(|slot| slot <= end)
}

/// V-139: a Borg mount that stays keeps the repository locked for writers
/// and the next backup waits for it. V-233: it was made on purpose
/// (`axiom restore mount`), so it is an alert only when it gets in the way.
fn restore_mount(ctx: &Ctx) -> CheckResult {
    let key = "backup:restore-mount";
    let mounts = fs::read_to_string(ctx.paths.proc_dir().join("mounts")).unwrap_or_default();
    let found: Vec<&str> = mounts
        .lines()
        .filter(|l| l.split_whitespace().next() == Some("borgfs"))
        .filter_map(|l| l.split_whitespace().nth(1))
        .collect();
    if found.is_empty() {
        CheckResult::ok(key)
    } else {
        CheckResult::fail(
            key,
            &format!(
                "a Borg mount is still in place ({}); it blocks the backup: axiom restore umount",
                found.join(", ")
            ),
        )
        .quiet_for(if nightly_within(ctx, MOUNT_WARN_AHEAD) {
            0
        } else {
            MOUNT_FORGOTTEN
        })
    }
}

/// V-186: Nextcloud app updates deferred in several weekly runs in a row.
/// Silent otherwise: a deferral that resolves itself is not a problem.
fn apps_deferred(ctx: &Ctx) -> CheckResult {
    let key = "apps:deferred";
    let weeks = crate::streak::current(&ctx.paths, "apps-deferred", ctx.now);
    if weeks < crate::streak::ALERT_AFTER {
        return CheckResult::ok(key);
    }
    CheckResult::fail(
        key,
        &format!(
            "the Nextcloud app updates were deferred {weeks} weeks in a row; run 'axiom aio backup' and check 'axiom aio status'"
        ),
    )
}

/// The names of the archives that a backup of this configuration makes;
/// `None` if the configuration cannot be read.
pub(crate) fn expected_archives(paths: &crate::paths::Paths) -> Option<Vec<String>> {
    use crate::lists::{self, List};
    let lists = crate::backup::Lists {
        targets: lists::entries_quiet(paths, List::BackupTargets, false).ok()?,
        compose: Vec::new(),
        services: lists::service_defs_of(paths).ok()?,
    };
    Some(lists.expected_archives())
}

/// When the newest good backup began, by the id of its run.
fn backup_began(ctx: &Ctx) -> Option<i64> {
    let text = crate::kv::read(&ctx.paths.backup_success_file())?;
    let stamp = crate::kv::field(&text, "run_id")?.split('-').next()?;
    let local = jiff::civil::DateTime::strptime("%Y%m%dT%H%M%S", stamp).ok()?;
    Some(
        local
            .to_zoned_datetime(ctx.zone.clone())
            .ok()?
            .timestamp()
            .as_second(),
    )
}

/// The ports `[web] ports` allows; `None` without the list or the cockpit.
pub(crate) fn wanted_ports(paths: &crate::paths::Paths) -> Option<Vec<u16>> {
    crate::web::settings_of(paths)
        .ok()
        .filter(|s| s.enabled)?
        .ports
}

/// So old the look of the Pi may be; it looks once a day.
const PORTS_MAX_DAYS: i64 = 3;

/// V-357: from outside no port is open that `[web] ports` does not name.
pub fn open_ports(ctx: &Ctx) -> Vec<CheckResult> {
    let key = "ports:open";
    let Some(wanted) = wanted_ports(&ctx.paths) else {
        return Vec::new();
    };
    let limit = PORTS_MAX_DAYS * 86_400;
    let Some(seen) = crate::offsite::OpenPorts::read(&ctx.paths) else {
        let since =
            crate::monitor::awaited::since(&ctx.paths, crate::monitor::awaited::PORTS, ctx.now);
        return vec![if ctx.now - since <= limit {
            CheckResult::ok(key)
        } else {
            CheckResult::fail_now(
                key,
                "the Pi never looked which ports are open from outside (web.ports is set)",
            )
        }];
    };
    let mut open: Vec<String> = Vec::new();
    for (family, ports) in [("IPv4", &seen.v4), ("IPv6", &seen.v6)] {
        for port in ports.iter().flatten().filter(|p| !wanted.contains(p)) {
            open.push(format!("{port} ({family})"));
        }
    }
    let age = ctx.now - seen.at;
    vec![if !open.is_empty() {
        CheckResult::fail_now(
            key,
            &format!(
                "open from outside, but not in web.ports: TCP {}",
                open.join(", ")
            ),
        )
    } else if age > limit {
        CheckResult::fail_now(
            key,
            &format!(
                "the Pi looked at the open ports {} days ago for the last time",
                age / 86_400
            ),
        )
    } else {
        CheckResult::ok(key)
    }]
}

/// V-140: every archive the configuration expects was saved recently.
fn archives_saved(ctx: &Ctx) -> Option<CheckResult> {
    let key = "backup:archives";
    let expected = expected_archives(&ctx.paths)?;
    if expected.is_empty() {
        return None;
    }
    let Some(times) = crate::backup::manifest::read(&ctx.paths.backup_archives_file()) else {
        return Some(CheckResult::not_yet(
            key,
            "no archive manifest is recorded yet",
        ));
    };
    // V-163: like the other backup ages, what is old because the nightly run
    // is paused (or just was) is no alarm; a missing archive still is.
    let on_hold = paused(ctx, "nightly");
    let floor = pause_end(ctx, "nightly");
    let began = backup_began(ctx);
    let late: Vec<String> = expected
        .iter()
        .filter_map(|name| match times.get(name) {
            // V-370: a new service waits for its first backup.
            None => {
                let since = crate::monitor::awaited::archive_since(&ctx.paths, name, ctx.now);
                let left_out = began.is_some_and(|b| b > since);
                let waited = ctx.now - since.max(floor);
                let limit = ctx.options.limits.backup_max_hours * 3600;
                (left_out || (!on_hold && waited > limit)).then(|| format!("{name} (never)"))
            }
            Some(at) => match marker_age(ctx.now, (*at).max(floor)) {
                Some(_) if on_hold => None,
                Some(age) if age <= ctx.options.limits.backup_max_hours * 3600 => None,
                Some(age) => Some(format!("{name} ({} h)", age / 3600)),
                None => Some(format!("{name} (dated in the future)")),
            },
        })
        .collect();
    Some(if late.is_empty() {
        CheckResult::ok(key)
    } else {
        CheckResult::fail_now(
            key,
            &format!(
                "configured archives not saved recently: {}",
                late.join(", ")
            ),
        )
    })
}

fn backup_marker(
    ctx: &Ctx,
    stamp: Option<i64>,
    key: &str,
    future: &str,
    old_prefix: &str,
    missing: &str,
    on_hold: bool,
) -> CheckResult {
    match stamp {
        None => CheckResult::not_yet(key, missing),
        Some(s) => match marker_age(ctx.now, s) {
            None => CheckResult::fail_now(key, future),
            Some(age) if age > ctx.options.limits.backup_max_hours * 3600 && !on_hold => {
                CheckResult::fail_now(key, &format!("{old_prefix} {} h", age / 3600))
            }
            Some(_) => CheckResult::ok(key),
        },
    }
}

fn aio_backup(ctx: &Ctx, marker: &Path) -> CheckResult {
    let key = "backup:aio-borg";
    if exists_or_link(marker) {
        return match crate::kv::epoch(marker, "timestamp") {
            None => CheckResult::fail_now(key, "the AIO backup marker is malformed or unreadable"),
            Some(_) => backup_marker(
                ctx,
                crate::kv::epoch(marker, "timestamp").map(|s| s.max(pause_end(ctx, "nightly"))),
                key,
                "the AIO backup marker is dated in the future",
                "no confirmed AIO backup for",
                "",
                paused(ctx, "nightly"),
            ),
        };
    }
    let repo = ctx
        .options
        .borg_repo
        .clone()
        .unwrap_or_else(|| ctx.paths.backup_mount().join("nextcloud-aio/borg"));
    let repo = if repo.starts_with(ctx.paths.root()) {
        repo
    } else {
        ctx.paths
            .root()
            .join(repo.strip_prefix("/").unwrap_or(&repo))
    };
    if !repo.is_dir() {
        return CheckResult::fail_now(key, "the AIO repository path is missing");
    }
    let window =
        Duration::from_secs(u64::try_from(ctx.options.limits.backup_max_hours * 3600).unwrap_or(0));
    // V-163: after a pause the next run is awaited, counted from its end.
    let pause_floor = pause_end(ctx, "nightly");
    if recent_file(&repo, 1, window)
        || paused(ctx, "nightly")
        || (pause_floor > 0 && ctx.now - pause_floor <= ctx.options.limits.backup_max_hours * 3600)
    {
        CheckResult::ok(key)
    } else {
        CheckResult::fail_now(
            key,
            &format!(
                "no file in the AIO repository changed for more than {} h (file time only; no confirmed marker exists yet)",
                ctx.options.limits.backup_max_hours
            ),
        )
    }
}

/// Is there a regular file (name without `lock`) below `dir`, at most two
/// levels deep, changed within `window`?
fn recent_file(dir: &Path, depth: u32, window: Duration) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.filter_map(Result::ok) {
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_file() {
            let fresh = meta
                .modified()
                .ok()
                .and_then(|m| m.elapsed().ok())
                .is_some_and(|age| age < window);
            if fresh && !entry.file_name().to_string_lossy().contains("lock") {
                return true;
            }
        } else if meta.is_dir() && depth < 2 && recent_file(&entry.path(), depth + 1, window) {
            return true;
        }
    }
    false
}

/// With Btrfs on `/` AXIOM takes the snapshots itself (V-397); they lie beside
/// `@`, which is not mounted: the marker of the last one stands in.
fn btrfs_snapshot_age(ctx: &Ctx, key: &str) -> CheckResult {
    let file = state_file(&ctx.paths, crate::systemsnap::MARKER);
    let Some(at) = crate::kv::epoch(&file, "finished_at") else {
        return CheckResult::not_yet(key, "no system snapshot has been recorded yet");
    };
    let age = ctx.now - at.max(pause_end(ctx, "nightly"));
    if age > ctx.options.limits.backup_max_hours * 3600 && !paused(ctx, "nightly") {
        CheckResult::fail_now(
            key,
            &format!(
                "the newest system snapshot is {} h old (limit {} h)",
                age / 3600,
                ctx.options.limits.backup_max_hours
            ),
        )
    } else {
        CheckResult::ok(key)
    }
}

pub(super) fn snapshot(ctx: &Ctx) -> Vec<CheckResult> {
    if ctx.options.snapshot_skipped || crate::btrfs::root_layout(ctx.runner.as_ref()).is_none() {
        return Vec::new();
    }
    vec![btrfs_snapshot_age(ctx, "backup:snapshot")]
}

pub(super) fn borg_results(ctx: &Ctx) -> Vec<CheckResult> {
    vec![borg_result(ctx)]
}

fn borg_result(ctx: &Ctx) -> CheckResult {
    let id = crate::borgcheck::REPOSITORY;
    let key = format!("borgcheck:{id}");
    let file = state_file(&ctx.paths, &format!("borg-check-{id}"));
    let Ok(meta) = fs::symlink_metadata(&file) else {
        return CheckResult::not_yet(&key, "no repository check result has ever been recorded");
    };
    if !meta.file_type().is_file() || fs::File::open(&file).is_err() {
        return CheckResult::fail_now(
            &key,
            "the repository check result file is unsafe or unreadable",
        );
    }
    let status = crate::kv::value(&file, "status").unwrap_or_else(|| "unknown".to_owned());
    let Some(age) = crate::kv::epoch(&file, "finished_at").and_then(|f| marker_age(ctx.now, f))
    else {
        return CheckResult::fail_now(
            &key,
            "the repository check result has an invalid or future timestamp",
        );
    };
    match status.as_str() {
        "ok" if age > BORG_CHECK_MAX_DAYS * 86_400 => CheckResult::fail_now(
            &key,
            &format!("the last successful check is {} days old", age / 86_400),
        ),
        // V-230: the check itself reports "deferred" when it repeats.
        "ok" | "deferred" => CheckResult::ok(&key),
        "failed" => CheckResult::fail_now(
            &key,
            &format!(
                "the last repository check failed {} h ago; run 'axiom backup check' after fixing it",
                age / 3600
            ),
        )
        // V-228: the check itself has alerted; the daily reminder follows.
        .told_if(age < 86_400),
        _ => CheckResult::fail_now(&key, "the result file of the last check is unreadable"),
    }
}

/// The Pi asks every five minutes; so long without a question is a fault
/// (V-547).
const PI_SILENT: i64 = 12 * 3600;

/// Whether the Pi still asks at all: it may be off, or its job does not run.
fn offsite_silent(ctx: &Ctx) -> Option<CheckResult> {
    let key = "offsite:silent";
    let (_, asked) = crate::offsite::pi_version(&ctx.paths)?;
    let age = ctx.now - asked;
    Some(if age > PI_SILENT {
        CheckResult::fail_now(
            key,
            &format!(
                "the Pi has not asked for {} h (it asks every 5 minutes); no new backup copy is fetched. Check the Pi, then there 'sudo axiom schedule' and /var/log/axiom/cron.log",
                age / 3600
            ),
        )
    } else {
        CheckResult::ok(key)
    })
}

pub(super) fn offsite_pull(ctx: &Ctx) -> Vec<CheckResult> {
    let mut out: Vec<CheckResult> = offsite_silent(ctx).into_iter().collect();
    out.extend(offsite_served(ctx));
    out
}

fn offsite_served(ctx: &Ctx) -> Vec<CheckResult> {
    let key = "offsite:pull";
    let file = state_file(&ctx.paths, "last-offsite-pull");
    let Ok(meta) = fs::symlink_metadata(&file) else {
        return Vec::new();
    };
    if !meta.file_type().is_file() || fs::File::open(&file).is_err() {
        return vec![CheckResult::fail_now(
            key,
            "the offsite pull record is unsafe or unreadable",
        )];
    }
    let Some(served) = crate::kv::epoch(&file, "served_at") else {
        return vec![CheckResult::fail_now(
            key,
            "the offsite pull record is malformed",
        )];
    };
    if served > ctx.now + 3600 {
        return vec![CheckResult::fail_now(
            key,
            "the offsite pull record is dated in the future",
        )];
    }
    let age = ctx.now - served;
    let limit = i64::try_from(ctx.settings.offsite_pull_overdue).unwrap_or(i64::MAX);
    vec![if age > limit {
        CheckResult::fail_now(
            key,
            &format!(
                "the Pi has not pulled for {} h (limit {} h); check the Pi, its power and the Tor connection",
                age / 3600,
                limit / 3600
            ),
        )
    } else {
        CheckResult::ok(key)
    }]
}

/// What the Pi keeps itself (V-085): the result of its last pull, the
/// disk recorded by the disk check, a restart that is due.
pub(super) fn pi(ctx: &Ctx) -> Vec<CheckResult> {
    let mut out = Vec::new();
    let pull = state_file(&ctx.paths, "last-pi-pull");
    if let (Some(status), Some(finished)) = (
        crate::kv::value(&pull, "status"),
        crate::kv::epoch(&pull, "finished_at"),
    ) {
        let age = ctx.now - finished.max(pause_end(ctx, "storage-pull"));
        let limit = i64::try_from(ctx.settings.offsite_pull_overdue).unwrap_or(i64::MAX);
        out.push(if status != "ok" {
            CheckResult::fail(
                "pi:pull",
                &format!(
                    "the last pull failed {} h ago (the message has the reason)",
                    age / 3600
                ),
            )
            // The pull alerts from the third failure on and reminds daily
            // (V-188); one that stopped running is overdue below.
            .told_if(age <= limit)
        } else if age > limit && !paused(ctx, "storage-pull") {
            CheckResult::fail_now(
                "pi:pull",
                &format!(
                    "the last successful pull is {} h old (limit {} h)",
                    age / 3600,
                    limit / 3600
                ),
            )
        } else {
            CheckResult::ok("pi:pull")
        });
    }
    if let Some(text) = super::system::succeeded_text(ctx, "vcgencmd", &["measure_temp"], 10) {
        let degrees: Option<f64> = text
            .trim()
            .strip_prefix("temp=")
            .and_then(|t| t.trim_end_matches("'C").parse().ok());
        if let Some(degrees) = degrees {
            out.push(if degrees >= 80.0 {
                CheckResult::fail("pi:temperature", &format!("{degrees} °C (limit 80 °C)"))
            } else {
                CheckResult::ok("pi:temperature")
            });
        }
    }
    out
}

/// Messages that no channel accepted and that are still kept (V-116).
pub(super) fn undelivered(ctx: &Ctx) -> Vec<CheckResult> {
    vec![
        match crate::monitor::undelivered::waiting(&ctx.paths, ctx.now) {
            Some((count, hours)) => CheckResult::fail_now(
                "notify:undelivered",
                &format!(
                    "{count} message(s) could not be delivered and wait in the undelivered directory (the oldest {hours} h); they are sent again with every run"
                ),
            ),
            None => CheckResult::ok("notify:undelivered"),
        },
    ]
}

/// How long a started job may take to say that it runs.
const ANSWER_SECONDS: i64 = 300;

/// V-548: the tick started a job and no program ever ran.
fn never_ran(ctx: &Ctx, job: &str) -> CheckResult {
    let key = format!("unanswered:{job}");
    let Some(since) = crate::tick::unanswered::since(&ctx.paths, job)
        .filter(|since| ctx.now - since > ANSWER_SECONDS)
    else {
        return CheckResult::ok(&key);
    };
    let log = ctx.paths.log_dir().join("cron.log");
    let last = last_line(&log).map_or_else(
        || format!("see {}", log.display()),
        |line| format!("last line of cron.log: {line}"),
    );
    CheckResult::fail_now(
        &key,
        &format!(
            "the tick started {job} at {}, but it never ran; {last}",
            crate::timefmt::format_epoch(since, &ctx.zone, "%F %H:%M")
        ),
    )
}

/// The last line with text in the end of a file.
fn last_line(file: &Path) -> Option<String> {
    let mut log = fs::File::open(file).ok()?;
    let length = log.metadata().ok()?.len();
    log.seek(SeekFrom::Start(length.saturating_sub(4096)))
        .ok()?;
    let mut end = Vec::new();
    log.read_to_end(&mut end).ok()?;
    String::from_utf8_lossy(&end)
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.chars().take(160).collect())
}

pub(super) fn unanswered(ctx: &Ctx) -> Vec<CheckResult> {
    let jobs = crate::tick::conf::Config::load(&ctx.paths).jobs;
    jobs.iter().map(|job| never_ran(ctx, &job.name)).collect()
}

pub(super) fn tick(ctx: &Ctx) -> Vec<CheckResult> {
    let schedule = state_file(&ctx.paths, "schedule-state");
    if !fs::symlink_metadata(&schedule).is_ok_and(|m| m.file_type().is_file()) {
        return Vec::new();
    }
    let status = ctx.paths.run_dir().join("tick-status");
    if !fs::symlink_metadata(&status).is_ok_and(|m| m.file_type().is_file()) {
        return vec![CheckResult::fail_now(
            "tick:heartbeat",
            "the tick has not run since the boot (is axiom-tick.timer enabled and running?)",
        )];
    }
    let mut out = Vec::new();
    let last = crate::kv::epoch(&status, "last_tick");
    out.push(match last {
        None => CheckResult::fail_now("tick:heartbeat", "the tick status file is unreadable"),
        Some(t) if ctx.now - t > TICK_MAX_AGE => CheckResult::fail_now(
            "tick:heartbeat",
            &format!(
                "the tick last ran {} min ago (axiom-tick.timer stopped or disabled?)",
                (ctx.now - t) / 60
            ),
        ),
        Some(_) => CheckResult::ok("tick:heartbeat"),
    });
    let state = crate::kv::value(&status, "state").unwrap_or_default();
    out.push(match state.as_str() {
        "ok" => CheckResult::ok("tick:state"),
        "config-invalid" => CheckResult::fail(
            "tick:state",
            "schedule.conf is invalid; the tick uses the default schedules ('axiom schedule check')",
        ),
        "clock-backwards" => CheckResult::fail(
            "tick:state",
            "the clock is behind a recorded start; the affected jobs start nothing until it has caught up ('axiom schedule check' names them, 'axiom schedule reset JOB' starts anew)",
        ),
        "overrun" => CheckResult::fail(
            "tick:state",
            &crate::kv::value(&status, "overrun")
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| "ticks took longer than their time limit".to_owned()),
        ),
        other => CheckResult::fail(
            "tick:state",
            &format!(
                "the tick reports state '{}' (see {})",
                if other.is_empty() { "unknown" } else { other },
                ctx.paths.log_file().display()
            ),
        ),
    });
    let text = fs::read_to_string(&schedule).unwrap_or_default();
    let jobs = crate::tick::conf::Config::load(&ctx.paths);
    // V-304: a script that should run and cannot; gone from here is repaired.
    for problem in jobs.problems.iter().filter(|p| p.alert) {
        out.push(CheckResult::fail(
            &format!("script:{}", problem.name),
            &problem.text,
        ));
    }
    for name in &jobs.missing {
        out.push(CheckResult::fail(
            &format!("script:{name}"),
            &crate::tick::command::gone_text(name),
        ));
    }
    for line in text.lines() {
        let f: Vec<&str> = line.split('|').collect();
        let job = f.first().copied().unwrap_or("");
        let valid = !job.is_empty()
            && job.len() <= 32
            && job.starts_with(|c: char| c.is_ascii_lowercase())
            && job
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !valid {
            continue;
        }
        let slot = f.get(1).copied().unwrap_or("");
        let key = format!("schedule:{job}");
        // A job that no longer exists cannot be late.
        if jobs.find(job).is_none() && jobs.job_error.is_none() {
            out.push(CheckResult::ok(&key));
            continue;
        }
        out.push(match f.get(3).copied().unwrap_or("") {
            "missed" if paused(ctx, job) => CheckResult::ok(&key),
            "missed" => CheckResult::fail(
                &key,
                &format!("the slot {slot} of {job} was missed (outside its catch-up window); 'axiom schedule {job}' shows the next run"),
            ),
            "start-failed" => CheckResult::fail(
                &key,
                &format!("the tick could not start {job} for the slot {slot}"),
            ),
            "clock-reset" => CheckResult::fail(
                &key,
                &format!("the record of {job} lay more than a day in the future (wrong clock); the tick started counting anew from {slot}"),
            ),
            _ => CheckResult::ok(&key),
        });
    }
    out
}

/// How often the coverage of the backup is looked at when it was fine (V-162).
const COVERAGE_EVERY: i64 = 7 * 86_400;

/// `backup:coverage`: running services whose data is in no backup target.
/// Weekly while fine, at every run while it is not, so a fix shows at once.
pub(super) fn coverage(ctx: &Ctx) -> Vec<CheckResult> {
    let key = "backup:coverage";
    let stamp = state_file(&ctx.paths, "coverage-checked");
    if crate::kv::epoch(&stamp, "checked")
        .is_some_and(|t| ctx.now - t < COVERAGE_EVERY && t <= ctx.now)
    {
        return vec![CheckResult::ok(key)];
    }
    // A broken list is the business of monitor:list, not of a second alarm.
    if crate::lists::entries_quiet(&ctx.paths, crate::lists::List::BackupTargets, false).is_err() {
        return vec![CheckResult::ok(key)];
    }
    match crate::coverage::scan(ctx.runner.as_ref(), &ctx.paths) {
        // Docker is the business of docker:daemon; not a second alarm.
        Err(error) if error.message().contains("Docker daemon") => vec![CheckResult::ok(key)],
        Err(error) => vec![CheckResult::fail(key, error.message())],
        Ok(report) if report.findings.is_empty() => {
            let _ = crate::fsutil::write_atomic(
                &stamp,
                format!("checked={}\n", ctx.now).as_bytes(),
                0o600,
            );
            vec![CheckResult::ok(key)]
        }
        Ok(report) => vec![CheckResult::fail_after(
            key,
            &crate::coverage::summary(&report),
            2,
        )],
    }
}

/// A run is never fine for longer than this, however much it reads (V-165).
pub(crate) const HARD_RUN_LIMIT: i64 = 43_200;

/// How long the read counter of `borg` may stand still before the run counts as hanging.
const STALL_SECONDS: i64 = 30 * 60;

/// V-165: whether a `borg` process is alive and has read more since the
/// last look (or less than `STALL_SECONDS` ago). The sample is kept in
/// `run-progress`: `rchar=<bytes>` and `moved=<epoch of the last growth>`.
pub(crate) fn borg_is_reading(ctx: &Ctx) -> bool {
    let mut total: u64 = 0;
    let mut alive = false;
    let Ok(entries) = fs::read_dir(ctx.paths.proc_dir()) else {
        return false;
    };
    for entry in entries.filter_map(std::result::Result::ok) {
        let dir = entry.path();
        let is_borg = fs::read_to_string(dir.join("comm")).is_ok_and(|c| c.trim() == "borg");
        if !is_borg {
            continue;
        }
        alive = true;
        total += fs::read_to_string(dir.join("io"))
            .ok()
            .and_then(|io| {
                io.lines()
                    .find_map(|l| {
                        l.strip_prefix("rchar:")
                            .map(|v| v.trim().parse::<u64>().ok())
                    })
                    .flatten()
            })
            .unwrap_or(0);
    }
    if !alive {
        return false;
    }
    let file = state_file(&ctx.paths, "run-progress");
    let before = crate::kv::value(&file, "rchar").and_then(|v| v.parse::<u64>().ok());
    let moved_before = crate::kv::epoch(&file, "moved");
    let moved = match (before, moved_before) {
        (Some(old), Some(at)) if total <= old => at,
        _ => ctx.now,
    };
    let _ = crate::fsutil::write_atomic(
        &file,
        format!("rchar={total}\nmoved={moved}\n").as_bytes(),
        0o600,
    );
    ctx.now - moved <= STALL_SECONDS
}
