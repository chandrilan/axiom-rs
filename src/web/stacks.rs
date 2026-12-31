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
    pub(super) networks: Vec<String>,
    /// Another service of its project starts only after it ended well.
    pub awaited: bool,
}

impl Container {
    /// A database or cache, by a word of its image (also `aio-postgresql`).
    #[must_use]
    pub fn is_store(&self) -> bool {
        is_store_image(&self.image)
    }
}

/// Whether an image is one of a database or cache.
#[must_use]
pub fn is_store_image(image: &str) -> bool {
    let image = image.rsplit('/').next().unwrap_or(image);
    let image = image.split([':', '@']).next().unwrap_or(image);
    !image.contains("exporter")
        && image
            .split(['-', '_'])
            .any(|word| STORES.iter().any(|s| word.starts_with(s)))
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

/// What only `docker inspect` knows about a container.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detail {
    pub id: String,
    /// The first process; 0 if it does not run.
    pub pid: u32,
    /// How often Docker started it again by itself.
    pub restarts: u32,
    /// It ended because it ran out of memory.
    pub oom: bool,
    /// When it was started (epoch).
    pub started: Option<i64>,
    pub host_network: bool,
    pub addresses: Vec<String>,
    pub privileged: bool,
    /// Capabilities added to the usual ones.
    pub capabilities: Vec<String>,
    /// The user its processes run as; empty is what the image says, mostly root.
    pub user: String,
    /// What Docker does after it ended (`no`, `always`, …); empty if unknown.
    pub restart: String,
}

/// Only named fields: the full answer holds the environment and so secrets.
const DETAIL: &str = "{{.Name}}|{{.Id}}|{{.State.Pid}}|{{.RestartCount}}|{{.State.OOMKilled}}|{{.State.StartedAt}}|{{.HostConfig.NetworkMode}}|{{range .NetworkSettings.Networks}}{{.IPAddress}} {{.GlobalIPv6Address}} {{end}}|{{.HostConfig.Privileged}}|{{range .HostConfig.CapAdd}}{{.}} {{end}}|{{.Config.User}}|{{.HostConfig.RestartPolicy.Name}}";

/// Reads the lines of [`DETAIL`]; an unknown line is left out.
fn details(text: &str) -> BTreeMap<String, Detail> {
    text.lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split('|').collect();
            let [
                name,
                id,
                pid,
                restarts,
                oom,
                started,
                network,
                ips,
                rights @ ..,
            ] = parts.as_slice()
            else {
                return None;
            };
            Some((
                name.trim_start_matches('/').to_owned(),
                Detail {
                    id: (*id).to_owned(),
                    pid: pid.parse().ok()?,
                    restarts: restarts.parse().ok()?,
                    oom: *oom == "true",
                    started: started
                        .parse::<jiff::Timestamp>()
                        .ok()
                        .map(jiff::Timestamp::as_second)
                        .filter(|t| *t > 0),
                    host_network: *network == "host",
                    addresses: ips.split_whitespace().map(str::to_owned).collect(),
                    privileged: rights.first() == Some(&"true"),
                    capabilities: rights
                        .get(1)
                        .map(|c| c.split_whitespace().map(str::to_owned).collect())
                        .unwrap_or_default(),
                    user: rights.get(2).map_or("", |u| u.trim()).to_owned(),
                    restart: rights.get(3).map_or("", |p| p.trim()).to_owned(),
                },
            ))
        })
        .collect()
}

/// Everything about the containers.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub stacks: BTreeMap<String, Stack>,
    /// By name of the container; empty if Docker did not tell.
    pub details: BTreeMap<String, Detail>,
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

/// V-517: the services a container waits for until they ended well. The list
/// (`a:service_started:false,b:…`) has the comma that also parts the labels,
/// so every part of the labels is looked at.
fn awaited_services(labels: &str) -> impl Iterator<Item = &str> {
    labels.split(',').filter_map(|part| {
        let part = part
            .strip_prefix("com.docker.compose.depends_on=")
            .unwrap_or(part);
        let (service, rest) = part.split_once(':')?;
        rest.starts_with("service_completed_successfully:")
            .then_some(service)
    })
}

/// Reads `docker ps -a --format json`.
///
/// # Errors
/// A line is no JSON object with the expected fields.
pub fn parse(text: &str) -> Result<BTreeMap<String, Stack>, String> {
    let mut stacks: BTreeMap<String, Stack> = BTreeMap::new();
    // Project and service that something waits for, and what each container is.
    let mut waited = BTreeSet::new();
    let mut services = BTreeMap::new();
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
        let project = label(labels, PROJECT).unwrap_or(name);
        waited.extend(awaited_services(labels).map(|s| (project.to_owned(), s.to_owned())));
        if let Some(service) = label(labels, SERVICE) {
            services.insert(name.to_owned(), service.to_owned());
        }
        let stack = stacks.entry(project.to_owned()).or_default();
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
            awaited: false,
        });
    }
    for (project, stack) in &mut stacks {
        for container in &mut stack.containers {
            container.awaited = services
                .get(&container.name)
                .is_some_and(|s| waited.contains(&(project.clone(), s.clone())));
        }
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

fn inspect(env: &Env<'_>, stacks: &BTreeMap<String, Stack>) -> BTreeMap<String, Detail> {
    let mut args = vec!["inspect", "--type", "container", "--format", DETAIL];
    let names = stacks.values().flat_map(|s| &s.containers);
    args.extend(names.map(|c| c.name.as_str()));
    if args.len() == 5 {
        return BTreeMap::new();
    }
    // A container that is gone by now makes the status 1; the rest counts.
    env.runner
        .run(&Command::new("docker", &args, Duration::from_secs(20)))
        .map(|out| details(&out.stdout))
        .unwrap_or_default()
}

/// V-516, V-517: a one-shot that something waited for, that ended with status 0
/// and is not to be started again, has done its work and is not missing. A stack of nothing else stays, so
/// that it does not turn into one that was taken down.
fn leave_out_finished(stacks: &mut BTreeMap<String, Stack>, details: &BTreeMap<String, Detail>) {
    let finished = |c: &Container| {
        c.awaited
            && c.state == "down"
            && c.status.starts_with("Exited (0)")
            && details.get(&c.name).is_some_and(|d| d.restart == "no")
    };
    for stack in stacks.values_mut() {
        if !stack.containers.iter().all(finished) {
            stack.containers.retain(|c| !finished(c));
        }
    }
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
    found.details = inspect(env, &found.stacks);
    leave_out_finished(&mut found.stacks, &found.details);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_details_of_a_container_are_read_by_field() {
        let all = details(
            "/app|abc|4711|3|false|2026-12-23T02:10:11.123456789Z|app_default|172.20.0.5  172.21.0.2 2001:db8::5 \n\
             /old|def|0|0|true|0001-01-01T00:00:00Z|host| \nError: no such container\n",
        );
        let app = &all["app"];
        assert_eq!((app.pid, app.restarts, app.oom), (4711, 3, false));
        assert_eq!(app.started, Some(1_797_991_811));
        assert_eq!(app.addresses, ["172.20.0.5", "172.21.0.2", "2001:db8::5"]);
        let old = &all["old"];
        assert_eq!((old.started, old.oom, old.host_network), (None, true, true));
        assert_eq!(all.len(), 2);
    }

    #[test]
    fn a_finished_one_shot_is_not_missing() {
        let line = |name: &str, status: &str| {
            let state = if status.starts_with("Up") {
                "running"
            } else {
                "exited"
            };
            serde_json::json!({"Names": name, "State": state, "Status": status, "Image": "x/y",
                "Networks": "a",
                "Labels": format!("com.docker.compose.depends_on={},com.docker.compose.project=a,com.docker.compose.service={name}",
                    if name == "app" { "db:service_healthy:false,setup:service_completed_successfully:false" } else { "" })})
            .to_string()
                + "\n"
        };
        let restart = |name: &str, policy: &str| {
            format!("/{name}|id|0|0|false|0001-01-01T00:00:00Z|a| |false||1000|{policy}\n")
        };
        let left = |ps: &str, inspect: &str| {
            let mut stacks = parse(ps).unwrap();
            leave_out_finished(&mut stacks, &details(inspect));
            (stacks["a"].containers.len(), stacks["a"].state())
        };
        let ps = line("app", "Up 2 hours") + &line("setup", "Exited (0) 2 hours ago");
        assert_eq!(left(&ps, &restart("setup", "no")), (1, "up"));
        assert_eq!(left(&ps, &restart("setup", "unless-stopped")), (2, "part"));
        // Docker did not tell: every doubt counts.
        assert_eq!(left(&ps, ""), (2, "part"));
        let failed = line("app", "Up 2 hours") + &line("setup", "Exited (1) 2 hours ago");
        assert_eq!(left(&failed, &restart("setup", "no")), (2, "part"));
        let alone = line("setup", "Exited (0) 2 hours ago");
        assert_eq!(left(&alone, &restart("setup", "no")), (1, "down"));
        // Stopped by hand, nothing waits for it: it is missing.
        let stopped = line("app", "Up 2 hours") + &line("web", "Exited (0) 2 hours ago");
        assert_eq!(left(&stopped, &restart("web", "no")), (2, "part"));
    }
}
