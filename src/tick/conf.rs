//! The job table and `schedule.conf`.
//!
//! The file holds one line per changed job, `<job> = <expression> [catchup
//! <duration>]`. A missing job uses its default. A file that cannot be read
//! or that has any error makes the tick use all defaults: a typo must never
//! stop the backups.

use crate::paths::Paths;
use crate::roles::{Role, Roles};
use crate::schedule::{self, Catchup, EXAMPLES, Expr};
use crate::scripts::Definition;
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
pub const SPECS: [Spec; 9] = [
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

/// Jobs that moved into scripts (V-268). A line that still names one does not
/// make the file invalid while no `[[job]]` of that name exists.
const MOVED: [&str; 3] = ["previews", "signups", "signups-rebuild"];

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
    /// default of the spec or of its `[[job]]` table, or `off` if no role of
    /// this machine runs it.
    pub default_expr: String,
    pub default_catchup: &'static str,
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
        default_catchup: &'static str,
        relevant: bool,
    ) -> Self {
        Self {
            name,
            command,
            relevant,
            expr_text: default_expr.clone(),
            expr: schedule::parse(&default_expr).expect("default schedule parses"),
            default_expr,
            default_catchup,
            catchup_text: default_catchup.to_owned(),
            catchup: Catchup::parse(default_catchup).expect("default catch-up parses"),
        }
    }

    fn built_in(spec: &Spec, roles: Roles) -> Self {
        let relevant = roles.any_of(spec.roles);
        let default_expr = if relevant { spec.default_expr } else { "off" };
        Self::new(
            spec.name.to_owned(),
            spec.command.iter().map(|w| (*w).to_owned()).collect(),
            default_expr.to_owned(),
            spec.default_catchup,
            relevant,
        )
    }

    fn own(definition: &Definition) -> Self {
        Self::new(
            definition.name.clone(),
            ["job", "run", &definition.name].map(str::to_owned).to_vec(),
            definition.time.clone(),
            "0",
            true,
        )
    }
}

/// The schedules in force, and why the file was not used, if it was not.
#[derive(Clone, Debug)]
pub struct Config {
    /// The built-in jobs, then those of `config.toml`.
    pub jobs: Vec<Job>,
    pub error: Option<String>,
    /// Why the `[[job]]` tables of `config.toml` were not used.
    pub job_error: Option<String>,
}

static LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*([a-z0-9-]+)\s*=\s*(.*\S)\s*$").expect("valid regex"));
static CATCHUP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.*\S)\s+catchup\s+(\S+)$").expect("valid regex"));

impl Config {
    /// All defaults of a machine with every role (what tests use).
    #[must_use]
    pub fn defaults() -> Self {
        Self::defaults_for(Roles::ALL)
    }

    /// All defaults of a machine with `roles`, without own jobs.
    #[must_use]
    pub fn defaults_for(roles: Roles) -> Self {
        Self {
            jobs: SPECS.iter().map(|s| Job::built_in(s, roles)).collect(),
            error: None,
            job_error: None,
        }
    }

    /// Adds the jobs of `config.toml`.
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

    /// Reads `config.toml`'s jobs and `schedule.conf`; any error in the
    /// latter gives all defaults and `error`.
    #[must_use]
    pub fn load(paths: &Paths) -> Self {
        let roles = Roles::read(paths);
        let (definitions, job_error) = match crate::scripts::load(paths) {
            Ok(definitions) => (definitions, None),
            Err(error) => (Vec::new(), Some(error.message().to_owned())),
        };
        let defaults = Self {
            job_error,
            ..Self::defaults_for(roles).with_jobs(&definitions)
        };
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
        Self::defaults_for(roles).apply(text)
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
                // A moved job, or an own job whose table cannot be read.
                if MOVED.contains(&name.as_str()) || self.job_error.is_some() {
                    continue;
                }
                return Err(expected());
            };
            if !seen.insert(name.clone()) {
                return Err(format!("line {number}: {name} appears twice"));
            }
            let mut catchup = self.jobs[position].default_catchup.to_owned();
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

    /// The text of the file: only the lines that differ from the defaults.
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
        out
    }
}
