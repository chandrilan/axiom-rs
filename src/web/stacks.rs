//! The map: which Compose projects run and how they hang together. Nothing
//! is configured for it. A project that is in the network of another one
//! uses that one; the reverse proxy brings the traffic; a database serves.

use super::Env;
use crate::exec::Command;
use crate::kv;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

const PROJECT: &str = "com.docker.compose.project";
const SERVICE: &str = "com.docker.compose.service";
const CONFIG: &str = "com.docker.compose.project.config_files";
const VERSION: &str = "org.opencontainers.image.version";

/// Parts of image names that say "a store for others".
const STORES: [&str; 7] = [
    "postgres",
    "mariadb",
    "mysql",
    "valkey",
    "redis",
    "mongo",
    "memcached",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container {
    pub name: String,
    pub image: String,
    pub version: Option<String>,
    /// `up`, `starting`, `sick` or `down`.
    pub state: &'static str,
    /// The words of Docker ("Up 2 hours (healthy)").
    pub status: String,
    /// Folders of the host and names of volumes.
    pub mounts: Vec<String>,
    networks: Vec<String>,
}

impl Container {
    /// A database or cache, by a word of its image (also `aio-postgresql`).
    #[must_use]
    pub fn is_store(&self) -> bool {
        let image = self.image.rsplit('/').next().unwrap_or(&self.image);
        let image = image.split([':', '@']).next().unwrap_or(image);
        !image.contains("exporter")
            && image
                .split(['-', '_'])
                .any(|word| STORES.iter().any(|s| word.starts_with(s)))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stack {
    pub containers: Vec<Container>,
    /// The Compose file, as the label names it.
    pub compose: Option<String>,
}

impl Stack {
    /// Only databases and caches.
    #[must_use]
    pub fn is_store(&self) -> bool {
        !self.containers.is_empty() && self.containers.iter().all(Container::is_store)
    }

    /// `up`, `part` (something is missing or sick) or `down`.
    #[must_use]
    pub fn state(&self) -> &'static str {
        if self.containers.iter().all(|c| c.state == "down") {
            "down"
        } else if self.containers.iter().all(|c| c.state == "up") {
            "up"
        } else {
            "part"
        }
    }
}

/// Everything about the containers.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub stacks: BTreeMap<String, Stack>,
    /// From, to, kind (`traffic` or `needs`).
    pub links: BTreeSet<(String, String, &'static str)>,
    /// Docker did not answer or in an unknown format.
    pub problem: Option<String>,
}

impl Found {
    /// The project a container belongs to.
    #[must_use]
    pub fn stack_of(&self, container: &str) -> Option<&str> {
        self.stacks
            .iter()
            .find(|(_, s)| s.containers.iter().any(|c| c.name == container))
            .map(|(id, _)| id.as_str())
    }
}

/// One label of the list `docker ps` prints; a value may hold commas itself.
fn label<'a>(labels: &'a str, key: &str) -> Option<&'a str> {
    labels
        .split(',')
        .find_map(|part| part.strip_prefix(key)?.strip_prefix('='))
        .filter(|v| !v.is_empty())
}

/// Reads `docker ps -a --format json`.
///
/// # Errors
/// A line is no JSON object with the expected fields.
pub fn parse(text: &str) -> Result<BTreeMap<String, Stack>, String> {
    let mut stacks: BTreeMap<String, Stack> = BTreeMap::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let value: Value =
            serde_json::from_str(line).map_err(|e| format!("line {}: {e}", index + 1))?;
        let field = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .ok_or_else(|| format!("line {} lacks {key}", index + 1))
        };
        let labels = field("Labels")?;
        let (name, status) = (field("Names")?, field("Status")?);
        let running = field("State")? == "running";
        // A helper that ended well (AIO starts some for a moment).
        if !running && label(labels, SERVICE).is_none() {
            continue;
        }
        let state = if !running {
            "down"
        } else if status.contains("(unhealthy)") {
            "sick"
        } else if status.contains("(health: starting)") {
            "starting"
        } else {
            "up"
        };
        let stack = stacks
            .entry(label(labels, PROJECT).unwrap_or(name).to_owned())
            .or_default();
        if stack.compose.is_none() {
            stack.compose = label(labels, CONFIG).map(str::to_owned);
        }
        stack.containers.push(Container {
            name: name.to_owned(),
            image: field("Image")?.to_owned(),
            version: label(labels, VERSION)
                .filter(|v| v.len() <= 40 && *v != "latest")
                .map(str::to_owned),
            state,
            status: status.to_owned(),
            mounts: value
                .get("Mounts")
                .and_then(Value::as_str)
                .unwrap_or("")
                .split(',')
                .filter(|m| !m.is_empty())
                .map(str::to_owned)
                .collect(),
            networks: field("Networks")?.split(',').map(str::to_owned).collect(),
        });
    }
    for stack in stacks.values_mut() {
        stack.containers.sort_by(|a, b| a.name.cmp(&b.name));
    }
    Ok(stacks)
}

/// The connections that follow from the networks.
#[must_use]
pub fn links(
    stacks: &BTreeMap<String, Stack>,
    proxy: &str,
) -> BTreeSet<(String, String, &'static str)> {
    let mut links = BTreeSet::new();
    for (id, stack) in stacks {
        for container in &stack.containers {
            for network in &container.networks {
                if network == id || !stacks.contains_key(network) {
                    continue;
                }
                let (id, network) = (id.clone(), network.clone());
                links.insert(if id == proxy {
                    (id, network, "traffic")
                } else if container.is_store() {
                    // A database that joins the network of its user.
                    (network, id, "needs")
                } else {
                    (id, network, "needs")
                });
            }
        }
    }
    links
}

/// Reads the containers; adds what the configuration knows and Docker does
/// not show (a project that was taken down).
#[must_use]
pub fn read(env: &Env<'_>) -> Found {
    let command = Command::new(
        "docker",
        &["ps", "-a", "--no-trunc", "--format", "json"],
        Duration::from_secs(20),
    );
    let answer = match env.runner.run(&command) {
        Ok(out) if out.success() => parse(&out.stdout),
        Ok(_) => Err("docker ps failed".to_owned()),
        Err(error) => Err(error.message().to_owned()),
    };
    let mut found = Found::default();
    match answer {
        Ok(stacks) => found.stacks = stacks,
        Err(problem) => {
            found.problem = Some(problem);
            return found;
        }
    }
    let services = crate::lists::service_defs_of(env.paths).unwrap_or_default();
    for service in &services {
        let Some(file) = &service.compose else {
            continue;
        };
        let known = found
            .stacks
            .values()
            .any(|s| s.compose.as_deref() == Some(file));
        let folder = Path::new(file)
            .parent()
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned());
        if let (false, Some(folder)) = (known, folder) {
            found.stacks.entry(folder).or_insert_with(|| Stack {
                containers: Vec::new(),
                compose: Some(file.clone()),
            });
        }
    }
    found.links = links(&found.stacks, &env.settings.proxy);
    // What the service list knows and no network shows.
    let stack = |name: &str| {
        let file = services.iter().find(|s| s.name == name)?.compose.as_ref()?;
        let (id, _) = found
            .stacks
            .iter()
            .find(|(_, s)| s.compose.as_ref() == Some(file))?;
        Some(id.clone())
    };
    let known: Vec<(String, String, &'static str)> = services
        .iter()
        .flat_map(|s| s.needs.iter().map(move |n| (&s.name, n)))
        .filter_map(|(from, to)| Some((stack(from)?, stack(to)?, "needs")))
        .filter(|(from, to, _)| from != to && *from != env.settings.proxy)
        .collect();
    found.links.extend(known);
    found
}

/// What a disk of the map shows: used and all bytes, from `df`.
#[must_use]
pub fn disk(env: &Env<'_>, mount: &Path) -> Option<(u64, u64)> {
    if mount != Path::new("/") {
        crate::storage::require_mountpoint(env.runner, mount).ok()?;
    }
    let shown = mount.display().to_string();
    let command = Command::new("df", &["-P", "-B1", "--", &shown], Duration::from_secs(15));
    let out = env
        .runner
        .run(&command)
        .ok()
        .filter(crate::exec::Output::success)?;
    let (used, free) = crate::nightly::measure::parse_df(&out.stdout)?;
    Some((used, used + free))
}

/// When the Pi last fetched the backup, and how that ended.
#[must_use]
pub fn second_copy(env: &Env<'_>) -> (Option<i64>, Option<String>) {
    (
        kv::epoch(&env.paths.offsite_pull_file(), "served_at"),
        kv::value(
            &env.paths.state_dir().join("last-offsite-session"),
            "status",
        ),
    )
}
