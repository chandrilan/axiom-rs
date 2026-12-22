//! The job table and `schedule.conf`.
//!
//! The file holds one line per changed job, `<job> = <expression> [catchup
//! <duration>]`. A missing job uses its default. A file that cannot be read
//! or that has any error makes the tick use all defaults: a typo must never
//! stop the backups.

use crate::paths::Paths;
use crate::roles::{Role, Roles};
use crate::schedule::{self, Catchup, EXAMPLES, Expr};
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
        name: "dyndns",
        default_expr: "every 5m",
        default_catchup: "0",
        command: &["dyndns", "update"],
        roles: SERVICE,
    },
    Spec {
        name: "previews",
        default_expr: "every 5m",
        default_catchup: "0",
        command: &["previews", "run"],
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
        name: "tools-check",
        default_expr: "day 1 07:00 jan,apr,jul,oct",
        default_catchup: "any",
        command: &["versions", "tools", "check"],
        roles: SERVICE,
    },
    Spec {
        name: "signups",
        default_expr: "off",
        default_catchup: "0",
        command: &["signups", "notify"],
        roles: SERVICE,
    },
    Spec {
        name: "signups-rebuild",
        default_expr: "off",
        default_catchup: "0",
        command: &["signups", "rebuild"],
        roles: SERVICE,
    },
    Spec {
        name: "storage-pull",
        // V-219: it asks the server first and ends at once when there is
        // nothing new, so a failed or early pull is made up within minutes.
        default_expr: "every 15m at :07",
        default_catchup: "0",
        command: &["storage", "pull"],
        roles: STORAGE,
    },
    Spec {
        name: "storage-scrub",
        default_expr: "day 1 06:00",
        default_catchup: "24h",
        command: &["storage", "scrub"],
        roles: STORAGE,
    },
    Spec {
        name: "storage-apt",
        default_expr: "06:00",
        default_catchup: "6h",
        command: &["updates", "run", "--only", "system"],
        roles: STORAGE,
    },
    Spec {
        name: "github-mirror",
        default_expr: "every 1h at :17",
        default_catchup: "0",
        command: &["github-mirror", "run"],
        roles: SERVICE,
    },
];

/// The job names for messages.
pub const JOB_LIST: &str = "nightly, recovery-check, dyndns, previews, borg-check, tools-check, signups, signups-rebuild, storage-pull, storage-scrub, storage-apt, github-mirror";

/// Finds a job by name.
#[must_use]
pub fn spec(name: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.name == name)
}

/// The schedule of one job as it is in force.
#[derive(Clone, Debug)]
pub struct Job {
    pub spec: &'static Spec,
    /// The expression the job has without a line in `schedule.conf`: the
    /// default of the spec, or `off` if no role of this machine runs it.
    pub default_expr: &'static str,
    /// True if a role of this machine runs the job by default.
    pub relevant: bool,
    /// The expression as written (lower case).
    pub expr_text: String,
    pub expr: Expr,
    pub catchup_text: String,
    pub catchup: Catchup,
}

impl Job {
    fn default_for(spec: &'static Spec, roles: Roles) -> Self {
        let relevant = roles.any_of(spec.roles);
        let default_expr = if relevant { spec.default_expr } else { "off" };
        Self {
            spec,
            default_expr,
            relevant,
            expr_text: default_expr.to_owned(),
            expr: schedule::parse(default_expr).expect("default schedule parses"),
            catchup_text: spec.default_catchup.to_owned(),
            catchup: Catchup::parse(spec.default_catchup).expect("default catch-up parses"),
        }
    }
}

/// The schedules in force, and why the file was not used, if it was not.
#[derive(Clone, Debug)]
pub struct Config {
    pub jobs: Vec<Job>,
    pub error: Option<String>,
}

static LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*([a-z-]+)\s*=\s*(.*\S)\s*$").expect("valid regex"));
static CATCHUP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.*\S)\s+catchup\s+(\S+)$").expect("valid regex"));

impl Config {
    /// All defaults of a machine with every role (what tests use).
    #[must_use]
    pub fn defaults() -> Self {
        Self::defaults_for(Roles::ALL)
    }

    /// All defaults of a machine with `roles`.
    #[must_use]
    pub fn defaults_for(roles: Roles) -> Self {
        Self {
            jobs: SPECS.iter().map(|s| Job::default_for(s, roles)).collect(),
            error: None,
        }
    }

    /// The file's path.
    #[must_use]
    pub fn file(paths: &Paths) -> PathBuf {
        paths.config_dir().join("schedule.conf")
    }

    /// Reads `schedule.conf`; any error gives all defaults and `error`.
    #[must_use]
    pub fn load(paths: &Paths) -> Self {
        let roles = Roles::read(paths);
        let file = Self::file(paths);
        let Ok(meta) = fs::symlink_metadata(&file) else {
            return Self::defaults_for(roles);
        };
        let text = if meta.file_type().is_file() {
            fs::read_to_string(&file).ok()
        } else {
            None
        };
        let Some(text) = text else {
            return Self {
                error: Some(format!("{} is not a readable regular file", file.display())),
                ..Self::defaults_for(roles)
            };
        };
        match Self::parse_for(&text, roles) {
            Ok(config) => config,
            Err(error) => Self {
                error: Some(error),
                ..Self::defaults_for(roles)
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
    #[allow(clippy::missing_panics_doc)]
    pub fn parse_for(text: &str, roles: Roles) -> Result<Self, String> {
        let mut config = Self::defaults_for(roles);
        let mut seen = BTreeSet::new();
        for (index, raw) in text.lines().enumerate() {
            let number = index + 1;
            let line = raw.split('#').next().unwrap_or("").to_lowercase();
            if line.trim().is_empty() {
                continue;
            }
            let spec = LINE
                .captures(&line)
                .and_then(|c| spec(&c[1]).map(|s| (s, c[2].to_owned())))
                .ok_or_else(|| {
                    format!(
                        "line {number}: expected '<job> = <schedule>' with a job of: {JOB_LIST}"
                    )
                })?;
            let (spec, mut rest) = spec;
            if !seen.insert(spec.name) {
                return Err(format!("line {number}: {} appears twice", spec.name));
            }
            let mut catchup = spec.default_catchup.to_owned();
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
            let job = config
                .jobs
                .iter_mut()
                .find(|j| j.spec.name == spec.name)
                .expect("every spec has a job");
            job.expr_text = rest;
            job.expr = expr;
            job.catchup_text = catchup;
            job.catchup = window;
        }
        Ok(config)
    }

    /// The job's schedule in force.
    ///
    /// # Panics
    /// Never for a name from [`SPECS`].
    #[must_use]
    pub fn job(&self, name: &str) -> &Job {
        self.jobs
            .iter()
            .find(|j| j.spec.name == name)
            .expect("known job")
    }

    /// The text of the file: only the lines that differ from the defaults.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::from(
            "# AXIOM schedule, written by 'axiom schedule'. Jobs not listed use their defaults.\n",
        );
        for job in &self.jobs {
            let same_expr = job.expr_text == job.default_expr;
            let same_catchup = job.catchup_text == job.spec.default_catchup;
            if same_expr && same_catchup {
                continue;
            }
            let _ = write!(out, "{} = {}", job.spec.name, job.expr_text);
            if !same_catchup {
                let _ = write!(out, " catchup {}", job.catchup_text);
            }
            out.push('\n');
        }
        out
    }
}
