//! What a backup saves and how it is grouped.

use super::*;

/// The three versioned lists a backup uses.
#[derive(Clone, Debug, Default)]
pub struct Lists {
    /// What Borg saves.
    pub targets: Vec<String>,
    /// Managed Compose files in startup order.
    pub compose: Vec<String>,
    /// `[[service]]` entries (V-134); none = everything is one unit.
    pub services: Vec<crate::lists::ServiceDef>,
}

/// One service of the configuration and what it keeps; all of them lie in
/// the one archive of a night (V-461).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    /// Name in the manifest; empty for a setup without services.
    pub name: String,
    pub paths: Vec<String>,
}

/// What is stopped and started together (V-134).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    /// Compose files to stop and start, in startup order.
    pub compose: Vec<String>,
    pub saved: Vec<Saved>,
}

fn find_root(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

impl Lists {
    /// The names this setup expects in every night's archive (the manifest);
    /// none without `[[service]]`.
    #[must_use]
    pub fn expected_archives(&self) -> Vec<String> {
        self.groups()
            .into_iter()
            .flat_map(|g| g.saved)
            .map(|a| a.name)
            .filter(|n| !n.is_empty())
            .collect()
    }

    /// Everything one night saves: the paths of all groups, without those
    /// that lie inside another one.
    #[must_use]
    pub fn paths(&self) -> Vec<String> {
        outermost(
            &self
                .groups()
                .into_iter()
                .flat_map(|g| g.saved)
                .flat_map(|s| s.paths)
                .collect::<Vec<_>>(),
        )
    }

    /// The groups of one run. Without `[[service]]`: one group with all
    /// targets and all files. Otherwise services joined by `needs` (both
    /// directions) are stopped together, so that dependent data stays
    /// consistent; a service that several others need is stopped once. What
    /// no service owns is `rest`, which stops nothing.
    #[must_use]
    pub fn groups(&self) -> Vec<Group> {
        if self.services.is_empty() {
            return vec![Group {
                compose: self.compose.clone(),
                saved: vec![Saved {
                    name: String::new(),
                    paths: self.targets.clone(),
                }],
            }];
        }
        let count = self.services.len();
        let mut parent: Vec<usize> = (0..count).collect();
        for (i, def) in self.services.iter().enumerate() {
            for need in &def.needs {
                if let Some(j) = self.services.iter().position(|d| &d.name == need) {
                    let (a, b) = (find_root(&mut parent, i), find_root(&mut parent, j));
                    parent[a.max(b)] = a.min(b);
                }
            }
        }
        let mut members: Vec<Vec<usize>> = Vec::new();
        let mut seen: Vec<usize> = Vec::new();
        for i in 0..count {
            let r = find_root(&mut parent, i);
            if let Some(at) = seen.iter().position(|x| *x == r) {
                members[at].push(i);
            } else {
                seen.push(r);
                members.push(vec![i]);
            }
        }
        let mut groups: Vec<Group> = members
            .iter()
            .map(|ids| Group {
                // Startup order of the managed list, not of the services.
                compose: self
                    .compose
                    .iter()
                    .filter(|file| {
                        ids.iter()
                            .any(|i| self.services[*i].compose.as_ref() == Some(*file))
                    })
                    .cloned()
                    .collect(),
                saved: ids
                    .iter()
                    .map(|i| Saved {
                        name: self.services[*i].name.clone(),
                        paths: self.services[*i].paths.clone(),
                    })
                    .collect(),
            })
            .collect();
        let owned: Vec<String> = self
            .services
            .iter()
            .flat_map(|d| d.paths.iter().cloned())
            .collect();
        let rest: Vec<String> = self
            .targets
            .iter()
            .filter(|t| !owned.contains(t))
            .cloned()
            .collect();
        if !rest.is_empty() {
            // A service of the operator may be called `rest` itself: what no
            // service owns joins it, so that the manifest names it once.
            let taken = groups
                .iter_mut()
                .flat_map(|g| g.saved.iter_mut())
                .find(|a| a.name == "rest");
            if let Some(saved) = taken {
                saved.paths.extend(rest);
            } else {
                groups.push(Group {
                    compose: Vec::new(),
                    saved: vec![Saved {
                        name: "rest".to_owned(),
                        paths: rest,
                    }],
                });
            }
        }
        groups
    }
}

/// `paths` without repetitions and without what lies inside another of them.
pub(super) fn outermost(paths: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for path in paths {
        let inside = paths
            .iter()
            .any(|other| other != path && Path::new(path).starts_with(other));
        if !inside && !out.contains(path) {
            out.push(path.clone());
        }
    }
    out
}

/// Whether there is anything but folders at or below `path`; what cannot be
/// looked into counts as something.
pub(crate) fn holds_files(path: &Path) -> bool {
    let Ok(found) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !found.is_dir() {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return true;
    };
    entries.flatten().any(|entry| holds_files(&entry.path()))
}

/// The exclude rules of the archive with the system: the general ones, then
/// the targets, which stay whole, then what the system leaves out. A folder
/// with a target inside is only left out itself, Borg still looks into it
/// (`-pp:`; `--exclude` would not).
pub(super) fn system_rules(targets: &[String]) -> Vec<String> {
    let targets: Vec<&str> = targets.iter().map(|t| t.trim_start_matches('/')).collect();
    EXCLUDES
        .iter()
        .map(|e| (*e).to_owned())
        .chain(targets.iter().map(|t| format!("+pp:{t}")))
        .chain(snapshot::SYSTEM_EXCLUDES.iter().map(|e| {
            if targets.iter().any(|t| Path::new(t).starts_with(e)) {
                format!("-pp:{e}")
            } else {
                (*e).to_owned()
            }
        }))
        .collect()
}

/// V-461: the series of the time with an archive per service (and one of the
/// system) end with the first night archive that holds their data; their
/// newest state then expires like the others. The system's only ends with an
/// archive that holds the system.
pub(super) fn ended(keys: &[String], series: &[Vec<String>]) -> Vec<bool> {
    let newest = |key: &str| {
        keys.iter()
            .position(|k| k == key)
            .and_then(|i| series[i].iter().max())
    };
    let full = format!("host{}", retention::FULL);
    keys.iter()
        .zip(series)
        .map(|(key, stamps)| {
            let Some(suffix) = key.strip_prefix("host") else {
                return false;
            };
            let last = stamps.iter().max();
            suffix != retention::FULL
                && (newest(&full) > last
                    || (!suffix.is_empty() && suffix != "-system-disk" && newest("host") > last))
        })
        .collect()
}

/// What a snapshot of a group is made of, or why Borg has to read the live
/// data while the services stand.
pub(super) fn group_parts(
    layout: &snapshot::Layout<'_>,
    group: &Group,
) -> std::result::Result<snapshot::Parts, String> {
    let mut parts = snapshot::Parts::default();
    for saved in &group.saved {
        for path in &saved.paths {
            if !Path::new(path).exists() {
                return Err(format!("{path} does not exist"));
            }
            let found = layout.parts(Path::new(path))?;
            parts.pieces.extend(found.pieces);
        }
    }
    snapshot::sort(&mut parts.pieces);
    parts.pieces.dedup();
    Ok(parts)
}

/// What the next run will do with snapshots, for the dry run (V-418).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnapshotPlan {
    /// The system disk is saved from a snapshot of `/`.
    pub system: bool,
    /// Per group of [`Lists::groups`]: whether a snapshot holds it, or why the
    /// services stand while Borg reads.
    pub groups: Vec<std::result::Result<(), String>>,
}

/// Looks only: which groups a snapshot can hold at this moment.
#[must_use]
pub fn snapshot_plan(env: &Env<'_>, lists: &Lists) -> SnapshotPlan {
    let layout = snapshot::Layout::read(env.runner, env.paths.root());
    let system = crate::btrfs::root_layout(env.runner).is_some()
        && layout.as_ref().is_ok_and(|l| l.system().is_ok());
    let groups = lists
        .groups()
        .iter()
        .map(|group| match &layout {
            Ok(layout) => group_parts(layout, group).map(drop),
            Err(reason) => Err(reason.clone()),
        })
        .collect();
    SnapshotPlan { system, groups }
}
