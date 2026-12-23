//! Which failing check explains which others (V-101, V-163, V-347): one
//! message names the cause, and its consequences stand below it.
//!
//! Two connections are always the same (Docker, the nightly run); the others
//! follow from `services.toml`: what a service `needs`, where its data lie,
//! and that every web address goes through the reverse proxy.

use super::checks::{logs, system};
use crate::paths::Paths;
use crate::services::project_name;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const MOUNT: &str = "mount:";
const TLS: &str = "tls:";

/// With Docker down, every container, stack and endpoint fails too; without
/// a successful nightly run, the age of every backup does. Prefixes or whole
/// keys of the consequences.
const FIXED: [(&str, &[&str]); 2] = [
    (
        "docker:daemon",
        &[
            "docker:",
            system::CONTAINER,
            system::STACK,
            system::HTTP,
            logs::LOG,
        ],
    ),
    ("run:missed", &BACKUPS),
];

const BACKUPS: [&str; 5] = [
    "backup:manual-borg",
    "backup:aio-borg",
    "backup:timeshift",
    "backup:archives",
    "borgcheck:",
];

/// One service with everything it needs, directly or through another one.
#[derive(Debug, Default)]
struct Service {
    /// Its Compose project, if it has one.
    project: Option<String>,
    names: BTreeSet<String>,
    paths: Vec<PathBuf>,
    needs: BTreeSet<usize>,
}

/// The connections between the checks of this machine.
#[derive(Debug, Default)]
pub struct Causes {
    services: Vec<Service>,
    proxy: String,
    backup: PathBuf,
}

/// What a key of a running thing is about, from the outside in: a stack that
/// is down takes its containers with it, a container its web address.
fn running(key: &str) -> Option<(u8, &str)> {
    [system::STACK, system::CONTAINER, system::HTTP, TLS]
        .iter()
        .zip(0..)
        .find_map(|(prefix, rank)| Some((rank, key.strip_prefix(prefix)?)))
}

impl Causes {
    /// Reads them from the configuration; what cannot be read is missing.
    #[must_use]
    pub fn of(paths: &Paths) -> Self {
        let list = crate::lists::service_defs_of(paths).unwrap_or_default();
        let index: BTreeMap<&str, usize> = list.iter().map(|s| &*s.name).zip(0..).collect();
        let services = (0..list.len())
            .map(|at| {
                let mut needs = BTreeSet::new();
                let mut open = vec![at];
                while let Some(next) = open.pop() {
                    for need in list[next].needs.iter().filter_map(|n| index.get(&**n)) {
                        if needs.insert(*need) {
                            open.push(*need);
                        }
                    }
                }
                let one = &list[at];
                let folder = one.compose.as_deref().map(project_name);
                Service {
                    names: folder.iter().cloned().chain([one.name.clone()]).collect(),
                    paths: one.paths.iter().map(PathBuf::from).collect(),
                    needs,
                    project: folder,
                }
            })
            .collect();
        let backup = paths.backup_mount();
        Self {
            services,
            proxy: crate::web::settings_of(paths)
                .map(|s| s.proxy)
                .ok()
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| "caddy".to_owned()),
            backup: Path::new("/").join(backup.strip_prefix(paths.root()).unwrap_or(&backup)),
        }
    }

    /// The service a stack, a container or a web address belongs to:
    /// `immich_server` belongs to `immich`. The longest name wins.
    fn owner(&self, thing: &str) -> Option<usize> {
        let fits = |name: &str| {
            thing
                .strip_prefix(name)
                .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric()))
        };
        self.services
            .iter()
            .enumerate()
            .flat_map(|(at, s)| s.names.iter().map(move |n| (n, at)))
            .filter(|(name, _)| fits(name))
            .max_by_key(|(name, _)| name.len())
            .map(|(_, at)| at)
    }

    /// The Compose project a key is about, for a link into the cockpit.
    #[must_use]
    pub fn project(&self, key: &str) -> Option<&str> {
        let at = self.owner(running(key)?.1)?;
        self.services[at].project.as_deref()
    }

    fn mount(&self, point: &Path, key: &str) -> bool {
        if ["disk:", "inodes:"]
            .iter()
            .any(|p| key.strip_prefix(p).is_some_and(|d| Path::new(d) == point))
        {
            return true;
        }
        if point == self.backup
            && (key == "run:missed" || BACKUPS.iter().any(|p| key.starts_with(p)))
        {
            return true;
        }
        let below = |at: usize| self.services[at].paths.iter().any(|p| p.starts_with(point));
        running(key)
            .and_then(|(_, thing)| self.owner(thing))
            .is_some_and(|at| below(at) || self.services[at].needs.iter().any(|n| below(*n)))
    }

    fn reaches(&self, root: &str, key: &str) -> bool {
        if let Some((_, follow)) = FIXED.iter().find(|(r, _)| *r == root) {
            return follow.iter().any(|p| key.starts_with(p));
        }
        if let Some(point) = root.strip_prefix(MOUNT) {
            return self.mount(Path::new(point), key);
        }
        let (Some((above, cause)), Some((below, thing))) = (running(root), running(key)) else {
            return false;
        };
        // A web address that does not answer explains nothing.
        if above > 1 {
            return false;
        }
        let owner = self.owner(cause);
        let proxy = cause == self.proxy
            || owner.is_some_and(|at| self.services[at].names.contains(&self.proxy));
        if proxy && below > 1 {
            return true;
        }
        match (owner, self.owner(thing)) {
            (Some(a), Some(b)) if a == b => above < below,
            (Some(a), Some(b)) => self.services[b].needs.contains(&a),
            _ => false,
        }
    }

    /// Whether `key` fails because `root` does. Two checks that would explain
    /// each other (services that need each other) both stand on their own.
    #[must_use]
    pub fn explains(&self, root: &str, key: &str) -> bool {
        root != key && self.reaches(root, key) && !self.reaches(key, root)
    }

    /// Splits `keys` into the ones to report on their own and the
    /// consequences of a failure that is itself among them or in `open`
    /// (already reported and still failing).
    #[must_use]
    pub fn split<'a>(
        &self,
        keys: &'a [String],
        open: &[String],
    ) -> (Vec<&'a String>, Vec<&'a String>) {
        keys.iter()
            .partition(|k| !keys.iter().chain(open).any(|root| self.explains(root, k)))
    }
}
