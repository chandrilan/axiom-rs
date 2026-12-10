//! The individual checks. Every check returns its results; none changes the
//! system. External programs go through the [`Runner`], files are read
//! below the injected [`Paths`] root, so tests can use real server output.

mod files;
mod system;

use super::{CheckResult, MonitorList, Settings};
use crate::config::Config;
use crate::exec::Runner;
use crate::paths::Paths;
use jiff::tz::TimeZone;
use std::path::PathBuf;

pub(crate) use files::file_epoch;
pub use files::{RunKind, RunMarkerInfo, inspect_run_marker};

/// Containers that must always run (Nextcloud AIO core).
pub(crate) const AIO_CORE_CONTAINERS: [&str; 4] = [
    "nextcloud-aio-mastercontainer",
    "nextcloud-aio-apache",
    "nextcloud-aio-nextcloud",
    "nextcloud-aio-database",
];
/// Units that must always be active.
pub(crate) const DEFAULT_SERVICES: [&str; 3] = ["docker", "cron", "ssh"];

pub(crate) const TLS_MIN_DAYS: i64 = 14;
pub(crate) const BACKUP_MAX_HOURS: i64 = 36;
pub(crate) const TOOLS_MAX_DAYS: i64 = 100;
pub(crate) const BORG_CHECK_MAX_DAYS: i64 = 9;
pub(crate) const REBOOT_PENDING_GRACE: i64 = 3600;
pub(crate) const STALE_RUN_SECONDS: i64 = 1800;
pub(crate) const TICK_MAX_AGE: i64 = 300;
pub(crate) const LONG_RUN_SECONDS: i64 = 43_200;
pub(crate) const LOAD_FACTOR: f64 = 2.0;
pub(crate) const MEMORY_MIN_MB: u64 = 300;
pub(crate) const INODE_LIMIT: u64 = 90;

/// Settings that come from `config.toml` and are only read here.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub aio_borg_repo: Option<PathBuf>,
    /// `TIMESHIFT_ENABLED`; `None` = on if Timeshift is installed and configured.
    pub timeshift_enabled: Option<bool>,
    pub timeshift_snapshot_dir: Option<PathBuf>,
    /// `HOSTNAME`.
    pub hostname: String,
    /// Run time limit for a nightly run (seconds), from the archive.
    pub long_run_limit: i64,
}

impl Options {
    /// Reads the options from the configuration.
    #[must_use]
    pub fn from_config(config: &Config) -> Self {
        Self {
            aio_borg_repo: config.text("AIO_BORG_REPO").map(PathBuf::from),
            timeshift_enabled: config.flag("TIMESHIFT_ENABLED"),
            timeshift_snapshot_dir: config.text("TIMESHIFT_SNAPSHOT_DIR").map(PathBuf::from),
            hostname: config.text("HOSTNAME").unwrap_or_default().to_owned(),
            long_run_limit: LONG_RUN_SECONDS,
        }
    }
}

/// Everything a check may look at.
pub struct Ctx<'a> {
    pub paths: &'a Paths,
    pub runner: &'a dyn Runner,
    pub settings: &'a Settings,
    pub list: &'a MonitorList,
    pub options: &'a Options,
    pub zone: &'a TimeZone,
    pub now: i64,
    /// `axiom monitor run` was started by the tick, not by cron.
    pub started_by_tick: bool,
}

impl Ctx<'_> {
    pub(crate) fn compose_list(&self) -> PathBuf {
        self.paths.config_dir().join("managed-compose.list")
    }
}

/// Runs all checks (in parallel) and returns every result, unsorted.
#[must_use]
pub fn collect(ctx: &Ctx<'_>) -> Vec<CheckResult> {
    let mut out = Vec::new();
    if let Some(problem) = &ctx.list.problem {
        let path = ctx.paths.config_dir().join("monitor.list");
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
            "monitor:cron",
            "no monitor run for 30 minutes; the tick started this one (is the cron line 'axiom monitor run' in place?)",
        )
    } else {
        CheckResult::ok("monitor:cron")
    });
    let mut hosts: Vec<String> = ctx
        .list
        .http
        .iter()
        .filter_map(|e| e.url.strip_prefix("https://"))
        .map(|rest| rest.split(['/', ':']).next().unwrap_or("").to_owned())
        .collect();
    hosts.sort();
    hosts.dedup();
    let jobs: Vec<Box<dyn Fn() -> Vec<CheckResult> + Send + Sync + '_>> = {
        let mut jobs: Vec<Box<dyn Fn() -> Vec<CheckResult> + Send + Sync + '_>> = vec![
            Box::new(|| system::docker(ctx)),
            Box::new(|| system::stacks(ctx)),
            Box::new(|| system::systemd(ctx)),
            Box::new(|| system::storage(ctx)),
            Box::new(|| system::raid(ctx)),
            Box::new(|| system::resources(ctx)),
            Box::new(|| files::backups(ctx)),
            Box::new(|| files::borg_results(ctx)),
            Box::new(|| files::tools_review(ctx)),
            Box::new(|| files::tick(ctx)),
            Box::new(|| files::offsite_pull(ctx)),
            Box::new(|| files::timeshift(ctx)),
        ];
        for entry in &ctx.list.http {
            jobs.push(Box::new(move || vec![system::http(ctx, entry)]));
        }
        for host in &hosts {
            jobs.push(Box::new(move || vec![system::tls(ctx, host)]));
        }
        jobs
    };
    std::thread::scope(|scope| {
        let handles: Vec<_> = jobs.iter().map(|job| scope.spawn(job)).collect();
        for handle in handles {
            if let Ok(results) = handle.join() {
                out.extend(results);
            }
        }
    });
    out
}

/// The dry-run listing: `%-4s %-40s %s`, sorted.
#[must_use]
pub fn dry_run_lines(results: &[CheckResult]) -> Vec<String> {
    let mut lines: Vec<String> = results
        .iter()
        .map(|r| {
            format!(
                "{:<4} {:<40} {}",
                if r.ok { "OK" } else { "FAIL" },
                r.key,
                r.detail
            )
        })
        .collect();
    lines.sort();
    lines
}
