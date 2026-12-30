//! The individual checks. Every check returns its results; none changes the
//! system. External programs go through the [`Runner`], files are read
//! below the injected [`Paths`] root, so tests can use real server output.

mod btrfs;
mod disk;
mod files;
pub mod logs;
mod standing;
pub(crate) mod system;
pub(crate) mod upstream;
mod versions;
pub use standing::standing;

use super::{CheckResult, MonitorList, Settings};
use crate::config::Config;
use crate::exec::Runner;
use crate::paths::Paths;
use jiff::tz::TimeZone;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

pub(crate) use disk::accept as accept_disk_values;
pub(crate) use files::{HARD_RUN_LIMIT, borg_is_reading};
pub use files::{RunKind, RunMarkerInfo, inspect_run_marker, inspect_run_marker_at};
pub(crate) use files::{expected_archives, file_epoch, wanted_ports};

/// Containers that must always run (Nextcloud AIO core), unless AIO is
/// switched off.
pub(crate) const AIO_CORE_CONTAINERS: [&str; 4] = [
    "nextcloud-aio-mastercontainer",
    "nextcloud-aio-apache",
    "nextcloud-aio-nextcloud",
    "nextcloud-aio-database",
];
/// Units that must always be active; a machine that only stores the second
/// copy needs no Docker (V-311).
fn default_services(options: &Options) -> &'static [&'static str] {
    if options.has_services() {
        &["docker", "cron", "ssh"]
    } else {
        &["cron", "ssh"]
    }
}

pub(crate) const TLS_MIN_DAYS: i64 = 14;
pub(crate) const BACKUP_MAX_HOURS: i64 = 36;
pub(crate) const BORG_CHECK_MAX_DAYS: i64 = 9;
pub(crate) const REBOOT_PENDING_GRACE: i64 = 3600;
pub(crate) const STALE_RUN_SECONDS: i64 = 1800;
pub(crate) const TICK_MAX_AGE: i64 = 300;
pub(crate) const LONG_RUN_SECONDS: i64 = 43_200;
pub(crate) const LOAD_FACTOR: f64 = 2.0;
pub(crate) const MEMORY_MIN_MB: u64 = 300;
pub(crate) const INODE_LIMIT: u64 = 90;

/// The limits of the checks that `config.toml` may change (V-119); the
/// defaults are the constants above.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// `MONITOR_BACKUP_MAX_HOURS`: age of the newest backup or snapshot.
    pub backup_max_hours: i64,
    /// `MONITOR_TLS_MIN_DAYS`: days a certificate must still be valid.
    pub tls_min_days: i64,
    /// `MONITOR_MEMORY_MIN_MB`: free memory below which the check fails.
    pub memory_min_mb: u64,
    /// `MONITOR_INODE_PERCENT`: inode use at which the check fails.
    pub inode_percent: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            backup_max_hours: BACKUP_MAX_HOURS,
            tls_min_days: TLS_MIN_DAYS,
            memory_min_mb: MEMORY_MIN_MB,
            inode_percent: INODE_LIMIT,
        }
    }
}

impl Limits {
    /// A value outside its range counts as unset.
    #[must_use]
    pub fn from_config(config: &Config) -> Self {
        let mut limits = Self::default();
        let pick = |key: &str| config.ranged(key).ok().flatten();
        let signed = |v: u64| i64::try_from(v).unwrap_or(i64::MAX);
        if let Some(v) = pick("MONITOR_BACKUP_MAX_HOURS") {
            limits.backup_max_hours = signed(v);
        }
        if let Some(v) = pick("MONITOR_TLS_MIN_DAYS") {
            limits.tls_min_days = signed(v);
        }
        if let Some(v) = pick("MONITOR_MEMORY_MIN_MB") {
            limits.memory_min_mb = v;
        }
        if let Some(v) = pick("MONITOR_INODE_PERCENT") {
            limits.inode_percent = v;
        }
        limits
    }
}

/// Settings that come from `config.toml` and are only read here.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub limits: Limits,
    /// `BORG_REPO`.
    pub borg_repo: Option<PathBuf>,
    /// `NIGHTLY_SKIP` names the snapshot step.
    pub snapshot_skipped: bool,
    /// `HOSTNAME`.
    pub hostname: String,
    /// Run time limit for a nightly run (seconds), from the archive.
    pub long_run_limit: i64,
    /// `NIGHTLY_WARN_AT`: a run that is still active after this time of day
    /// is reported (V-133).
    pub warn_at: String,
    /// The roles of this machine (V-085): they select the checks.
    pub roles: crate::roles::Roles,
    /// `STORAGE_MOUNT`: the backup disk of a storage-node.
    pub storage_mount: Option<PathBuf>,
    /// `BTRFS_MOUNTS`; `None` = every mounted Btrfs.
    pub btrfs_mounts: Option<String>,
    /// `AIO_ENABLED = false` (V-298): no AIO containers, no AIO backup and
    /// no Nextcloud apps to watch.
    pub without_aio: bool,
    /// `AIO_OWN_BACKUP`: AXIOM stops AIO only as long as its own services.
    pub aio_own: bool,
}

impl Options {
    /// True unless this machine only keeps the second copy: then there are
    /// no containers, stacks, backups or AIO to watch.
    #[must_use]
    pub fn has_services(&self) -> bool {
        !self.roles.has(crate::roles::Role::Storage) || self.roles.has(crate::roles::Role::Service)
    }
}

impl Options {
    /// Reads the options from the configuration.
    #[must_use]
    pub fn from_config(config: &Config) -> Self {
        Self {
            limits: Limits::from_config(config),
            borg_repo: config
                .text("BORG_REPO")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            snapshot_skipped: crate::nightly::skipped_steps(config.text("NIGHTLY_SKIP"))
                .iter()
                .any(|step| step == "snapshot"),
            hostname: config.text("HOSTNAME").unwrap_or_default().to_owned(),
            long_run_limit: LONG_RUN_SECONDS,
            warn_at: config
                .text("NIGHTLY_WARN_AT")
                .filter(|v| !v.is_empty())
                .unwrap_or("08:00")
                .to_owned(),
            roles: config.roles(),
            storage_mount: config.text("STORAGE_MOUNT").map(PathBuf::from),
            btrfs_mounts: config
                .text("BTRFS_MOUNTS")
                .filter(|v| !v.is_empty())
                .map(str::to_owned),
            without_aio: !config.aio_enabled(),
            aio_own: config.aio_own_backup(),
        }
    }
}

/// Everything a check may look at. Owned, so that checks can run on their
/// own threads and a blocked one can be abandoned.
pub struct Ctx {
    pub paths: Paths,
    pub runner: Arc<dyn Runner>,
    pub settings: Settings,
    pub list: MonitorList,
    pub options: Options,
    pub zone: TimeZone,
    pub now: i64,
    /// `axiom monitor run` was started by the tick, not by its timer.
    pub started_by_tick: bool,
    /// All checks together must be done by then.
    pub deadline: Duration,
    /// What [`system::running_services`] was told in this run.
    pub asked: Asked,
}

/// Per Compose file the answer of `ps`, `None` if it could not be had.
pub type Asked = std::sync::Mutex<std::collections::HashMap<String, Option<String>>>;

/// Time for all checks together.
pub const JOB_DEADLINE: Duration = Duration::from_mins(2);

type Job = Box<dyn FnOnce(&Ctx) -> Vec<CheckResult> + Send>;

fn jobs(ctx: &Ctx) -> Vec<(String, Job)> {
    if !ctx.options.has_services() {
        // The second copy (V-085): what a Pi has to watch.
        return vec![
            ("systemd".into(), Box::new(system::systemd) as Job),
            ("storage".into(), Box::new(system::pi_storage)),
            ("resources".into(), Box::new(system::resources)),
            ("tick".into(), Box::new(files::tick)),
            ("unanswered".into(), Box::new(files::unanswered)),
            ("pi".into(), Box::new(files::pi)),
            ("disk".into(), Box::new(disk::disk)),
            ("btrfs".into(), Box::new(btrfs::btrfs)),
            ("undelivered".into(), Box::new(files::undelivered)),
            ("jobs".into(), Box::new(files::job_results)),
            ("health".into(), Box::new(files::health)),
        ];
    }
    let mut jobs: Vec<(String, Job)> = vec![
        ("docker".into(), Box::new(system::docker)),
        ("stacks".into(), Box::new(system::stacks)),
        ("systemd".into(), Box::new(system::systemd)),
        ("storage".into(), Box::new(system::storage)),
        ("btrfs".into(), Box::new(btrfs::btrfs)),
        ("resources".into(), Box::new(system::resources)),
        ("backups".into(), Box::new(files::backups)),
        ("coverage".into(), Box::new(files::coverage)),
        ("borg-results".into(), Box::new(files::borg_results)),
        ("undelivered".into(), Box::new(files::undelivered)),
        ("tick".into(), Box::new(files::tick)),
        ("unanswered".into(), Box::new(files::unanswered)),
        ("offsite-pull".into(), Box::new(files::offsite_pull)),
        ("ports".into(), Box::new(files::open_ports)),
        ("mishaps".into(), Box::new(system::mishaps)),
        ("snapshot".into(), Box::new(files::snapshot)),
        ("jobs".into(), Box::new(files::job_results)),
        ("health".into(), Box::new(files::health)),
    ];
    if !ctx.list.upstream.is_empty() {
        jobs.push(("upstream".into(), Box::new(upstream::upstream)));
    }
    if ctx.paths.versions_dir().is_dir() {
        jobs.push(("versions".into(), Box::new(versions::versions)));
    }
    if !ctx.list.log_containers.is_empty() {
        jobs.push(("logs".into(), Box::new(logs::logs)));
    }
    let mut hosts: Vec<String> = Vec::new();
    for entry in &ctx.list.http {
        if let Some(rest) = entry.url.strip_prefix("https://") {
            hosts.push(rest.split(['/', ':']).next().unwrap_or("").to_owned());
        }
        let entry = entry.clone();
        jobs.push((
            format!("{}{}", system::HTTP, entry.name),
            Box::new(move |c: &Ctx| vec![system::http(c, &entry)]),
        ));
    }
    hosts.sort();
    hosts.dedup();
    for host in hosts {
        jobs.push((
            format!("tls:{host}"),
            Box::new(move |c: &Ctx| vec![system::tls(c, &host)]),
        ));
    }
    jobs
}

/// The jobs that stay active while maintenance stops services on purpose
/// (V-189): they do not depend on containers, Docker, the backup or the load
/// of the run. Reachability (`http:`, `tls:`) is not among them: Caddy and
/// Nextcloud are the very services a backup stops.
const INDEPENDENT_JOBS: [&str; 8] = [
    "btrfs",
    "systemd",
    "storage",
    "tick",
    "pi",
    "disk",
    "undelivered",
    "health",
];

/// Like [`collect`], but only the jobs that maintenance does not explain.
#[must_use]
pub fn collect_independent(ctx: &Arc<Ctx>) -> Vec<CheckResult> {
    collect_jobs(ctx, true)
}

/// Runs all checks in parallel and returns every result, unsorted. A check
/// that has not finished within the deadline is reported as `hang:<label>`.
#[must_use]
pub fn collect(ctx: &Arc<Ctx>) -> Vec<CheckResult> {
    collect_jobs(ctx, false)
}

fn collect_jobs(ctx: &Arc<Ctx>, independent_only: bool) -> Vec<CheckResult> {
    let mut out = Vec::new();
    let problem = ctx.list.problem.clone().or_else(|| {
        let error = crate::scripts::load(&ctx.paths).err()?;
        Some(error.message().to_owned())
    });
    if let Some(problem) = problem {
        let path = crate::lists::config_file(&ctx.paths);
        out.push(CheckResult::fail_now(
            "monitor:list",
            &format!("{}: {problem}", path.display()),
        ));
    } else {
        out.push(CheckResult::ok("monitor:list"));
    }
    out.extend(files::run_marker(ctx));
    out.push(if ctx.started_by_tick {
        CheckResult::fail_now(
            "monitor:timer",
            "no monitor run for 30 minutes; the tick started this one (is axiom-monitor.timer enabled? 'systemctl status axiom-monitor.timer')",
        )
    } else {
        CheckResult::ok("monitor:timer")
    });
    let (sender, receiver) = mpsc::channel();
    let mut pending: Vec<String> = Vec::new();
    let chosen = jobs(ctx)
        .into_iter()
        .filter(|(label, _)| !independent_only || INDEPENDENT_JOBS.contains(&label.as_str()));
    for (index, (label, job)) in chosen.enumerate() {
        pending.push(label);
        let (sender, ctx) = (sender.clone(), Arc::clone(ctx));
        std::thread::spawn(move || {
            let _ = sender.send((index, job(&ctx)));
        });
    }
    drop(sender);
    let end = Instant::now() + ctx.deadline;
    let mut done = vec![false; pending.len()];
    while done.iter().any(|d| !d) {
        let wait = end.saturating_duration_since(Instant::now());
        match receiver.recv_timeout(wait) {
            Ok((index, results)) => {
                done[index] = true;
                out.extend(results);
            }
            Err(_) => break,
        }
    }
    for (label, finished) in pending.iter().zip(&done) {
        if !finished {
            out.push(CheckResult::fail_now(
                &format!("hang:{label}"),
                &format!(
                    "the check did not finish within {}s (blocked file system or Docker?)",
                    ctx.deadline.as_secs()
                ),
            ));
        }
    }
    out
}

/// Findings that are only listed while they exist: one that failed before and
/// is gone now has ended, so it gets a passing result and the recovery is
/// announced like any other. Each is `(key prefix, name of the job that
/// reports them)`.
const LISTED_WHILE_OPEN: [(&str, &str); 4] = [
    ("health:", "health"),
    ("script:", "tick"),
    (system::RESTARTS, "mishaps"),
    (system::OOM, "mishaps"),
];

/// Adds a passing result for every tracked finding of
/// [`LISTED_WHILE_OPEN`] that this run no longer reports.
pub fn close_ended(results: &mut Vec<CheckResult>, tracked: impl Iterator<Item = String>) {
    // A job that did not finish said nothing: that is no recovery.
    let hung = |job: &str| {
        let key = format!("hang:{job}");
        results.iter().any(|r| r.key == key)
    };
    let gone: Vec<String> = tracked
        .filter(|key| {
            LISTED_WHILE_OPEN
                .iter()
                .any(|(prefix, job)| key.starts_with(prefix) && !hung(job))
        })
        .filter(|key| !results.iter().any(|r| &r.key == key))
        .collect();
    results.extend(gone.iter().map(|key| CheckResult::ok(key)));
}

/// A failing check and the keys (prefixes) that are missing only because of
/// it: nothing is known about them then, so they are not gone.
const HIDES: [(&str, &[&str]); 7] = [
    ("docker:", &["docker:", system::CONTAINER]),
    ("stack:list", &[system::STACK, "backup:archives"]),
    ("versions:files", &["versions:"]),
    ("tick:heartbeat", &["tick:", "schedule:", "script:"]),
    ("mount:", &["pi:"]),
    ("btrfs:list", &["btrfs:"]),
    // Without its list the monitor does not know what to look at.
    ("monitor:list", &[""]),
];

/// The tracked keys whose check no longer exists, because an update or the
/// configuration removed it (V-314): a full run reported nothing about them
/// and no other failure explains that.
#[must_use]
pub fn vanished(results: &[CheckResult], tracked: impl Iterator<Item = String>) -> Vec<String> {
    let failed: Vec<&str> = results
        .iter()
        .filter(|r| !r.ok)
        .map(|r| r.key.as_str())
        .collect();
    // Which keys a check that hangs would have reported is not known.
    if failed.iter().any(|key| key.starts_with("hang:")) {
        return Vec::new();
    }
    let hidden = |key: &str| {
        HIDES.iter().any(|(cause, keys)| {
            keys.iter().any(|prefix| key.starts_with(prefix))
                && failed.iter().any(|f| f.starts_with(cause))
        })
    };
    tracked
        .filter(|key| !hidden(key) && !results.iter().any(|r| &r.key == key))
        .collect()
}

/// Days after the first monitor run during which "has never run yet" is not a
/// problem (V-101): a fresh installation has no backup, no check result and no
/// review before its first night.
pub const FRESH_GRACE: i64 = 2 * 86_400;

/// Lets the "never ran" failures pass while the monitor is younger than
/// [`FRESH_GRACE`]; returns how many it let pass.
pub fn apply_fresh_grace(results: &mut [CheckResult], first_run: i64, now: i64) -> usize {
    if now - first_run >= FRESH_GRACE {
        return 0;
    }
    let mut passed = 0;
    for result in results.iter_mut().filter(|r| r.never_ran && !r.ok) {
        result.ok = true;
        result.detail.clear();
        passed += 1;
    }
    passed
}

/// The dry-run listing: `%-4s %-40s %s`, sorted.
#[must_use]
pub fn dry_run_lines(results: &[CheckResult]) -> Vec<String> {
    // Failures first, each group by key.
    let mut sorted: Vec<&CheckResult> = results.iter().collect();
    sorted.sort_by(|a, b| (a.ok, &a.key).cmp(&(b.ok, &b.key)));
    sorted
        .into_iter()
        .map(|r| {
            let mark = if r.ok {
                crate::ui::Mark::Ok
            } else if super::state::is_new_version(&r.key) {
                crate::ui::Mark::Note
            } else {
                crate::ui::Mark::Fail
            };
            format!("{} {:<36} {}", mark.tag(), r.key, r.detail)
                .trim_end()
                .to_owned()
        })
        .collect()
}

#[cfg(test)]
mod option_tests {
    use super::Options;
    use crate::config::{Config, Value};

    #[test]
    fn empty_repository_settings_count_as_unset() {
        let text = |v: &str| Value::Text(v.to_owned());
        let config = Config::with_values(vec![("BORG_REPO", text(""))]);
        let options = Options::from_config(&config);
        assert_eq!(options.borg_repo, None);

        let config = Config::with_values(vec![("BORG_REPO", text("/mnt/aio/borg"))]);
        let options = Options::from_config(&config);
        assert_eq!(options.borg_repo.as_deref(), Some("/mnt/aio/borg".as_ref()));
    }
}
