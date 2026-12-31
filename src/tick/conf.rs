//! The job table and `schedule.conf`.
//!
//! The file holds one line per changed job, `<job> = <expression> [catchup
//! <duration>]`. A missing job uses its default. A file that cannot be read
//! or that has any error makes the tick use all defaults: a typo must never
//! stop the backups.

use crate::paths::Paths;
use crate::roles::{Role, Roles};
use crate::schedule::{self, Catchup, EXAMPLES, Expr};
use crate::scripts::{Definition, Problem};
use regex::Regex;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::sync::LazyLock;

/// A job the tick knows.
#[derive(Debug)]
pub struct Spec {
    pub name: &'static str,
    pub default_expr: &'static str,
    pub default_catchup: &'static str,
    /// The `axiom` arguments that run the job.
    pub command: &'static [&'static str],
    /// The roles for which the job runs by default. On a machine without
    /// any of them the job is off until `axiom schedule` sets a time.
    pub roles: &'static [Role],
}

const SERVICE: &[Role] = &[Role::Service];
const STORAGE: &[Role] = &[Role::Storage];
const BOTH: &[Role] = &[Role::Service, Role::Storage];

/// How a job stands to maintenance (V-738): the one declaration of each job,
/// for the built-in ones here, for own scripts in their header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Beside {
    /// Runs while maintenance runs.
    Runs,
    /// Waits for it; the tick starts it again.
    Waits,
    /// Waits, and keeps maintenance out while it runs.
    Excludes,
    /// Is maintenance, or decides for itself; the docs say how.
    Own,
}

impl Beside {
    /// The column `MAINTENANCE` of `axiom schedule` (V-744).
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Runs => "runs",
            Self::Waits => "waits",
            Self::Excludes => "blocks",
            Self::Own => "is it",
        }
    }
}

/// The exception of the start check: these wait, but look themselves. An
/// unfinished run counts as maintenance for everybody else and is exactly
/// what they have to repair.
#[must_use]
pub fn looks_itself(name: &str) -> bool {
    matches!(name, "recovery-check" | "btrfs-rejoin")
}

/// How a job of AXIOM stands to maintenance.
#[must_use]
pub fn beside(name: &str) -> Beside {
    match name {
        "web" | "web-space" | "storage-scrub" | "storage-balance" | "storage-pull"
        | "borg-check" => Beside::Runs,
        "storage-defrag" | "storage-tidy" | "storage-apt" | "recovery-check" | "btrfs-rejoin" => {
            Beside::Waits
        }
        _ => Beside::Own,
    }
}

/// The job of the web cockpit.
pub const WEB: &str = "web";
/// The job that takes up a returned Btrfs device (V-379).
pub const REJOIN: &str = "btrfs-rejoin";

/// All jobs, in the order the tick looks at them.
pub const SPECS: [Spec; 12] = [
    Spec {
        name: "nightly",
        default_expr: "03:00",
        default_catchup: "2h",
        command: &["nightly"],
        roles: SERVICE,
    },
    Spec {
        name: "recovery-check",
        default_expr: "every 10m at :03",
        default_catchup: "0",
        command: &["boot", "recover"],
        roles: SERVICE,
    },
    Spec {
        name: "borg-check",
        default_expr: "sun 06:00",
        default_catchup: "24h",
        command: &["backup", "check"],
        roles: SERVICE,
    },
    Spec {
        // V-332: only with `[web] enabled`, see `Job::built_in`.
        name: WEB,
        default_expr: "every 1m",
        default_catchup: "0",
        command: &["web", "update"],
        roles: SERVICE,
    },
    Spec {
        // V-341: after the night and its backup. Like `web` only with the cockpit.
        name: "web-space",
        default_expr: "05:30",
        default_catchup: "6h",
        command: &["web", "space"],
        roles: SERVICE,
    },
    Spec {
        name: "storage-pull",
        // V-219: it asks the server first and ends at once when there is
        // nothing new, so a failed or early pull is made up within minutes.
        default_expr: "every 5m at :02",
        default_catchup: "0",
        command: &["storage", "pull"],
        roles: STORAGE,
    },
    Spec {
        name: "storage-scrub",
        default_expr: "day 1 06:00",
        default_catchup: "24h",
        command: &["storage", "scrub"],
        // V-378: a server checks its own Btrfs; without one it does nothing.
        roles: BOTH,
    },
    Spec {
        // V-462: after the night. Once a year where only the second copy is
        // kept: its snapshots hold the old blocks for weeks, and a repository
        // has little to win (V-689). A server every quarter, see `built_in`
        // (V-687).
        name: "storage-defrag",
        default_expr: "day 15 04:30 apr",
        default_catchup: "7d",
        command: &["storage", "defrag"],
        roles: BOTH,
    },
    Spec {
        // V-654: before the night of Sunday, whose message tells the result.
        name: "storage-tidy",
        default_expr: "sun 01:30",
        default_catchup: "24h",
        command: &["storage", "tidy"],
        roles: SERVICE,
    },
    Spec {
        // V-474: does nothing until a Btrfs can make no new chunk.
        name: "storage-balance",
        default_expr: "every 10m at :04",
        default_catchup: "0",
        command: &["storage", "balance"],
        roles: BOTH,
    },
    Spec {
        // V-379: only with `BTRFS_REJOIN`, see `Config::load`.
        name: REJOIN,
        default_expr: "every 3m",
        default_catchup: "0",
        command: &["storage", "rejoin"],
        roles: SERVICE,
    },
    Spec {
        name: "storage-apt",
        default_expr: "06:00",
        default_catchup: "6h",
        command: &["updates", "run", "--only", "system"],
        roles: STORAGE,
    },
];

/// Finds a job by name.
#[must_use]
pub fn spec(name: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.name == name)
}

/// The schedule of one job as it is in force.
#[derive(Clone, Debug)]
pub struct Job {
    pub name: String,
    /// The `axiom` arguments that run the job.
    pub command: Vec<String>,
    /// The expression the job has without a line in `schedule.conf`: the
    /// default of the spec or of the header of the script, or `off` if no role of
    /// this machine runs it.
    pub default_expr: String,
    pub default_catchup: String,
    /// How it stands to maintenance (V-738).
    pub beside: Beside,
    /// The file of an own script; `None` for a job of AXIOM.
    pub script: Option<PathBuf>,
    /// True if a role of this machine runs the job by default.
    pub relevant: bool,
    /// The expression as written (lower case).
    pub expr_text: String,
    pub expr: Expr,
    pub catchup_text: String,
    pub catchup: Catchup,
}

impl Job {
    fn new(
        name: String,
        command: Vec<String>,
        default_expr: String,
        default_catchup: String,
        relevant: bool,
    ) -> Self {
        Self {
            beside: beside(&name),
            name,
            command,
            relevant,
            expr_text: default_expr.clone(),
            expr: schedule::parse(&default_expr).expect("default schedule parses"),
            default_expr,
            catchup_text: default_catchup.clone(),
            catchup: Catchup::parse(&default_catchup).expect("default catch-up parses"),
            default_catchup,
            script: None,
        }
    }

    fn built_in(spec: &Spec, roles: Roles, web: bool) -> Self {
        let relevant =
            roles.any_of(spec.roles) && (web || spec.command[0] != "web") && spec.name != REJOIN;
        let default_expr = match spec.name {
            _ if !relevant => "off",
            // Its daily snapshots are gone after a night (V-687).
            "storage-defrag" if roles.has(Role::Service) => "day 15 04:30 jan,apr,jul,oct",
            _ => spec.default_expr,
        };
        Self::new(
            spec.name.to_owned(),
            spec.command.iter().map(|w| (*w).to_owned()).collect(),
            default_expr.to_owned(),
            spec.default_catchup.to_owned(),
            relevant,
        )
    }

    fn own(definition: &Definition) -> Self {
        Self {
            script: Some(definition.file.clone()),
            beside: definition.beside(),
            ..Self::new(
                definition.name.clone(),
                ["script", &definition.name].map(str::to_owned).to_vec(),
                definition.time.clone(),
                definition.catchup.clone(),
                true,
            )
        }
    }
}

/// The schedules in force, and why the file was not used, if it was not.
#[derive(Clone, Debug)]
pub struct Config {
    /// The built-in jobs, then the own scripts.
    pub jobs: Vec<Job>,
    /// The roles the jobs were made for.
    pub roles: Roles,
    pub error: Option<String>,
    /// Why the script folders are not known (`config.toml` is bad).
    pub job_error: Option<String>,
    /// The script folders.
    pub folders: Vec<PathBuf>,
    /// Scripts and folders that cannot be used.
    pub problems: Vec<Problem>,
    /// Lines of the file for jobs that are not there (name, line). They are
    /// kept: a script may be missing for a moment only.
    pub unknown: Vec<(String, String)>,
    /// Scripts that ran or were planned and are gone.
    pub missing: Vec<String>,
}

static LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*([a-z0-9-]+)\s*=\s*(.*\S)\s*$").expect("valid regex"));
static CATCHUP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.*\S)\s+catchup\s+(\S+)$").expect("valid regex"));

impl Config {
    /// All defaults of a machine with every role (what tests use).
    #[must_use]
    pub fn defaults() -> Self {
        Self::defaults_for(Roles::ALL, true)
    }

    /// All defaults of a machine with `roles`, without own jobs.
    #[must_use]
    pub fn defaults_for(roles: Roles, web: bool) -> Self {
        Self {
            jobs: SPECS.iter().map(|s| Job::built_in(s, roles, web)).collect(),
            roles,
            error: None,
            job_error: None,
            folders: Vec::new(),
            problems: Vec::new(),
            unknown: Vec::new(),
            missing: Vec::new(),
        }
    }

    /// Gives a job that its setting switched on the schedule of its spec.
    fn switch_on(&mut self, name: &str) {
        if let (Some(spec), Some(job)) = (spec(name), self.jobs.iter_mut().find(|j| j.name == name))
        {
            *job = Job::new(
                job.name.clone(),
                job.command.clone(),
                spec.default_expr.to_owned(),
                job.default_catchup.clone(),
                true,
            );
        }
    }

    /// Adds the own scripts.
    #[must_use]
    pub fn with_jobs(mut self, definitions: &[Definition]) -> Self {
        self.jobs.extend(definitions.iter().map(Job::own));
        self
    }

    /// The file's path.
    #[must_use]
    pub fn file(paths: &Paths) -> PathBuf {
        paths.config_dir().join("schedule.conf")
    }

    /// Reads the script folders and `schedule.conf`; any error in the latter
    /// gives all defaults and `error`.
    #[must_use]
    pub fn load(paths: &Paths) -> Self {
        let roles = Roles::read(paths);
        let (found, job_error) = match crate::scripts::load(paths) {
            Ok(found) => (found, None),
            Err(error) => (
                crate::scripts::Found::default(),
                Some(error.message().to_owned()),
            ),
        };
        let known = job_error.is_none() && !found.incomplete;
        let mut defaults = Self {
            job_error,
            folders: found.folders,
            problems: found.problems,
            ..Self::defaults_for(roles, crate::web::enabled(paths)).with_jobs(&found.jobs)
        };
        if roles.has(Role::Service) && crate::rejoin::enabled(paths) {
            defaults.switch_on(REJOIN);
        }
        let mut config = Self::read(paths, defaults);
        // Where a folder cannot be read, nobody knows what is missing.
        if known {
            let mut names = crate::scripts::ever_run(paths);
            for (name, line) in &config.unknown {
                if line.ends_with("= off") {
                    names.remove(name);
                } else {
                    names.insert(name.clone());
                }
            }
            config.missing = names
                .into_iter()
                .filter(|name| {
                    config.find(name).is_none()
                        && !found.ignored.contains(name)
                        && !config.problems.iter().any(|p| &p.name == name)
                })
                .collect();
        }
        config
    }

    fn read(paths: &Paths, defaults: Self) -> Self {
        let file = Self::file(paths);
        let Ok(meta) = fs::symlink_metadata(&file) else {
            return defaults;
        };
        let text = if meta.file_type().is_file() {
            fs::read_to_string(&file).ok()
        } else {
            None
        };
        let Some(text) = text else {
            return Self {
                error: Some(format!("{} is not a readable regular file", file.display())),
                ..defaults
            };
        };
        match defaults.clone().apply(&text) {
            Ok(config) => config,
            Err(error) => Self {
                error: Some(error),
                ..defaults
            },
        }
    }

    /// Parses the text of the file.
    ///
    /// # Errors
    /// Names the first bad line.
    #[allow(clippy::missing_panics_doc)]
    pub fn parse(text: &str) -> Result<Self, String> {
        Self::parse_for(text, Roles::ALL)
    }

    /// Parses the text of the file on a machine with `roles`.
    ///
    /// # Errors
    /// Names the first bad line.
    pub fn parse_for(text: &str, roles: Roles) -> Result<Self, String> {
        Self::defaults_for(roles, true).apply(text)
    }

    /// The names of the jobs, for messages.
    #[must_use]
    pub fn job_list(&self) -> String {
        self.jobs
            .iter()
            .map(|j| j.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Sets what the lines of the file say.
    ///
    /// # Errors
    /// Names the first bad line.
    pub fn apply(mut self, text: &str) -> Result<Self, String> {
        let mut seen = BTreeSet::new();
        for (index, raw) in text.lines().enumerate() {
            let number = index + 1;
            let line = raw.split('#').next().unwrap_or("").to_lowercase();
            if line.trim().is_empty() {
                continue;
            }
            let expected = || {
                format!(
                    "line {number}: expected '<job> = <schedule>' with a job of: {}",
                    self.job_list()
                )
            };
            let captures = LINE.captures(&line).ok_or_else(expected)?;
            let (name, mut rest) = (captures[1].to_owned(), captures[2].to_owned());
            let Some(position) = self.jobs.iter().position(|j| j.name == name) else {
                self.unknown
                    .push((name.clone(), format!("{name} = {rest}")));
                continue;
            };
            if !seen.insert(name.clone()) {
                return Err(format!("line {number}: {name} appears twice"));
            }
            let mut catchup = self.jobs[position].default_catchup.clone();
            if let Some(c) = CATCHUP.captures(&rest) {
                let (expr, window) = (c[1].to_owned(), c[2].to_owned());
                rest = expr;
                catchup = window;
            }
            let window = Catchup::parse(&catchup)
                .map_err(|_| format!("line {number}: catchup must be 0, <N>h, <N>d or any"))?;
            let expr = schedule::parse(&rest).map_err(|e| {
                let e = e
                    .split_once(". Allowed: ")
                    .map_or(e.clone(), |(what, _)| format!("{what}; forms: {EXAMPLES}"));
                format!("line {number}: {e}")
            })?;
            let job = &mut self.jobs[position];
            job.expr_text = rest;
            job.expr = expr;
            job.catchup_text = catchup;
            job.catchup = window;
        }
        Ok(self)
    }

    /// A job by name.
    #[must_use]
    pub fn find(&self, name: &str) -> Option<&Job> {
        self.jobs.iter().find(|j| j.name == name)
    }

    /// The schedule in force of a job that exists.
    ///
    /// # Panics
    /// For a name that is no job.
    #[must_use]
    pub fn job(&self, name: &str) -> &Job {
        self.find(name).expect("known job")
    }

    /// The text of the file: only the lines that differ from the
    /// defaults, and those of scripts that are not there.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::from(
            "# AXIOM schedule, written by 'axiom schedule'. Jobs not listed use their defaults.\n",
        );
        for job in &self.jobs {
            let same_expr = job.expr_text == job.default_expr;
            let same_catchup = job.catchup_text == job.default_catchup;
            if same_expr && same_catchup {
                continue;
            }
            let _ = write!(out, "{} = {}", job.name, job.expr_text);
            if !same_catchup {
                let _ = write!(out, " catchup {}", job.catchup_text);
            }
            out.push('\n');
        }
        for (_, line) in &self.unknown {
            out.push_str(line);
            out.push('\n');
        }
        out
    }
}
