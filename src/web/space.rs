//! Who uses the space (V-341). Once a night `axiom web space` walks over the
//! disks and adds up every folder that belongs to a service: volumes, bind
//! mounts, the folder of the Compose file, paths of `[[service]]`; images and
//! what a container wrote itself come from Docker. The folders of every night
//! are kept packed, so a jump can name the one that grew.
//!
//! On the data disk only the main folder of a service has a name here, nothing
//! below it (V-359): there stand names of users and albums. The system disk
//! (without `/home` and `/root`), the shared folders and the top of the backup
//! disk are named a few levels deep (V-447).

use super::stacks::{self, Found};
use super::store::{Store, failed};
use super::view::rows;
use super::{Env, dir, pack, write_public};
use crate::error::{Error, Result};
use crate::exec::Command;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

const DAY: i64 = 86_400;
/// The result for `data.json`, in the key-value table.
const KEPT: &str = "space";
/// Volumes and images nobody uses, in the same table.
const IDLE: &str = "unused";
/// Where the space of each Btrfs went (V-649), in the same table.
const USE: &str = "use";
/// The kind of a night in the table `pack`.
const PACK: &str = "space";
/// Set once the names below the main folders are gone from older nights.
const CLEAN: &str = "space-names";
/// A folder that only the opened rules name is listed from this size on.
const LISTED: u64 = 50_000_000;
/// Below this a change is not explained.
const JUMP: i64 = 100_000_000;
/// The first comparison over a month needs this much time.
const WEEK: i64 = 13 * DAY / 2;

/// Folders of everybody: a container that mounts one does not own it.
const COMMON: [&str; 17] = [
    "/",
    "/home",
    "/media",
    "/mnt",
    "/opt",
    "/opt/docker",
    "/root",
    "/srv",
    "/tmp",
    "/var",
    "/var/lib",
    "/var/lib/containerd",
    "/var/lib/docker",
    "/var/lib/docker/containers",
    "/var/lib/docker/image",
    "/var/lib/docker/overlay2",
    "/var/lib/docker/volumes",
];
/// The same for everything below.
const SYSTEM: [&str; 11] = [
    "/bin", "/boot", "/dev", "/etc", "/lib", "/proc", "/run", "/sys", "/usr", "/var/log",
    "/var/run",
];
/// How sure it is that a folder belongs to a service; the lowest wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Tie {
    /// A container writes there, or `[[service]]` names it.
    Writes,
    /// The folder of its Compose file.
    Project,
    /// A container only reads it.
    Reads,
}

#[derive(Clone, Debug)]
struct Claim {
    path: PathBuf,
    stack: String,
    tie: Tie,
    /// A database or cache writes it.
    store: bool,
}

/// What Docker knows about one container.
struct Known {
    name: String,
    image: String,
    written: u64,
    log: PathBuf,
    mounts: Vec<(PathBuf, bool)>,
}

const INSPECT: &str = "{{.Name}}\t{{.Image}}\t{{.SizeRw}}\t{{.LogPath}}\t{{json .Mounts}}";

fn known(text: &str) -> Vec<Known> {
    text.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.splitn(5, '\t').collect();
            let [name, image, written, log, mounts] = fields.as_slice() else {
                return None;
            };
            let mounts: Value = serde_json::from_str(mounts).unwrap_or_default();
            let mounts = mounts
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| {
                    let source = m.get("Source")?.as_str().filter(|s| s.starts_with('/'))?;
                    let writes = m.get("RW").and_then(Value::as_bool).unwrap_or(true);
                    Some((PathBuf::from(source), writes))
                })
                .collect();
            Some(Known {
                name: name.trim_start_matches('/').to_owned(),
                image: (*image).to_owned(),
                written: written.parse().unwrap_or(0),
                log: PathBuf::from(log),
                mounts,
            })
        })
        .collect()
}

/// A path of the machine below the root (the root differs in tests only).
fn under(root: &Path, path: &Path) -> PathBuf {
    root.join(path.strip_prefix("/").unwrap_or(path))
}

fn shown(root: &Path, path: &Path) -> PathBuf {
    path.strip_prefix(root)
        .map_or_else(|_| path.to_owned(), |rest| Path::new("/").join(rest))
}

fn common(path: &Path) -> bool {
    COMMON.iter().any(|c| Path::new(c) == path) || SYSTEM.iter().any(|s| path.starts_with(s))
}

/// Which service claims which folder.
fn claims(env: &Env<'_>, found: &Found, containers: &[Known]) -> Vec<Claim> {
    let root = fs::canonicalize(env.paths.root()).unwrap_or_else(|_| env.paths.root().to_owned());
    // I-8: what lies on the backup disk is a copy, not the space of a
    // service; a helper that mounts it for a while does not own it.
    let copies = shown(&root, &env.paths.backup_mount());
    let mut list: Vec<Claim> = Vec::new();
    let mut claim = |path: &Path, stack: &str, tie: Tie, store: bool| {
        // Links are followed, so that one folder has one name.
        let Ok(path) = fs::canonicalize(under(&root, path)) else {
            return;
        };
        let real = shown(&root, &path);
        if path.is_dir() && !common(&real) && !real.starts_with(&copies) {
            list.push(Claim {
                path: real,
                stack: stack.to_owned(),
                tie,
                store,
            });
        }
    };
    for (id, stack) in &found.stacks {
        for container in &stack.containers {
            let Some(known) = containers.iter().find(|k| k.name == container.name) else {
                continue;
            };
            for (source, writes) in &known.mounts {
                let tie = if *writes { Tie::Writes } else { Tie::Reads };
                claim(source, id, tie, container.is_store());
            }
        }
    }
    let services = crate::lists::service_defs_of(env.paths).unwrap_or_default();
    for service in &services {
        let owner = found.stacks.iter().find(|(_, s)| {
            s.compose.is_some() && s.compose.as_deref() == service.compose.as_deref()
        });
        for path in owner.map(|_| &service.paths).into_iter().flatten() {
            claim(
                Path::new(path),
                owner.map_or("", |o| o.0),
                Tie::Writes,
                false,
            );
        }
    }
    let folder = |stack: &stacks::Stack| {
        let file = stack.compose.as_deref()?.split(',').next()?;
        Some(Path::new(file).parent()?.to_owned())
    };
    for (id, stack) in &found.stacks {
        // A folder with the files of several projects belongs to none.
        if let Some(own) = folder(stack)
            && !found
                .stacks
                .iter()
                .any(|(other, s)| other != id && folder(s).as_ref() == Some(&own))
        {
            claim(&own, id, Tie::Project, false);
        }
    }
    let disks: Vec<PathBuf> = env
        .paths
        .required_mounts()
        .iter()
        .map(|m| shown(env.paths.root(), m))
        .collect();
    list.retain(|c| !disks.contains(&c.path));
    list
}

/// A folder on the data disk that several services use and that is named
/// after none of them is a row of its own (V-446): counted for the one that
/// writes, `samba` would hide inside another service. Gives name, users and
/// path of each, and takes their claims away.
fn shares(
    claims: &mut Vec<Claim>,
    data: Option<&Path>,
    before: &BTreeSet<PathBuf>,
) -> Vec<(String, Vec<String>, PathBuf)> {
    let Some(data) = data else {
        return Vec::new();
    };
    let paths: BTreeSet<PathBuf> = claims
        .iter()
        .filter(|c| c.path.starts_with(data) && c.path != data)
        .map(|c| c.path.clone())
        // I-8: a container may be gone while the space is measured; what
        // was a shared folder stays one while somebody still uses it.
        .chain(
            before
                .iter()
                .filter(|p| claims.iter().any(|c| c.path.starts_with(p)))
                .cloned(),
        )
        .collect();
    let mut found: Vec<(String, Vec<String>, PathBuf)> = Vec::new();
    // A parent comes before its folders.
    for path in paths {
        if found.iter().any(|(_, _, top)| path.starts_with(top)) {
            continue;
        }
        let users: BTreeSet<&str> = claims
            .iter()
            .filter(|c| c.path.starts_with(&path))
            .map(|c| c.stack.as_str())
            .collect();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_lowercase();
        let own = users.iter().any(|u| {
            let u = u.to_lowercase();
            lower.contains(&u) || u.contains(&lower)
        });
        if own || users.len() < 2 && !before.contains(&path) {
            continue;
        }
        let users = users.into_iter().map(str::to_owned).collect();
        found.push((name.to_owned(), users, path.clone()));
    }
    for (name, _, top) in &found {
        claims.retain(|c| !c.path.starts_with(top));
        claims.push(Claim {
            path: top.clone(),
            stack: name.clone(),
            tie: Tie::Writes,
            store: false,
        });
    }
    found
}

/// Where folders are named beside the main folders: disk, path and how many
/// levels below it (V-447).
type Open = (String, String, usize);

fn opened(open: &[Open], disk: &str, path: &Path) -> bool {
    if disk == "system" && (path.starts_with("/home") || path.starts_with("/root")) {
        return false;
    }
    open.iter().any(|(of, top, levels)| {
        of == disk
            && path
                .strip_prefix(top)
                .is_ok_and(|rest| (1..=*levels).contains(&rest.components().count()))
    })
}

/// One folder that belongs to one service, or to several together.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Area {
    path: PathBuf,
    stacks: BTreeSet<String>,
    store: bool,
}

fn areas(claims: &[Claim]) -> Vec<Area> {
    let paths: BTreeSet<&PathBuf> = claims.iter().map(|c| &c.path).collect();
    paths
        .into_iter()
        .map(|path| {
            let over: Vec<&Claim> = claims
                .iter()
                .filter(|c| path.starts_with(&c.path))
                .collect();
            let best = over.iter().map(|c| c.tie).min();
            let over: Vec<&&Claim> = over.iter().filter(|c| Some(c.tie) == best).collect();
            Area {
                path: path.clone(),
                stacks: over.iter().map(|c| c.stack.clone()).collect(),
                store: over.iter().all(|c| c.store),
            }
        })
        .collect()
}

/// One walk over one file system.
struct Walk<'a> {
    /// Also into the subvolumes of this Btrfs.
    btrfs: bool,
    /// Other file systems, and folders mounted a second time.
    closed: &'a HashSet<PathBuf>,
    wanted: &'a HashSet<PathBuf>,
    /// Folders the rules name, from [`LISTED`] on.
    open: &'a dyn Fn(&Path) -> bool,
    sizes: BTreeMap<PathBuf, u64>,
    /// Files with several names count once.
    links: HashSet<(u64, u64)>,
}

/// The inode of the top of every subvolume of a Btrfs.
const SUBVOLUME: u64 = 256;

impl Walk<'_> {
    /// Adds up a folder; what vanishes or cannot be read counts nothing.
    fn folder(&mut self, path: &Path, top: &fs::Metadata) -> Result<u64> {
        if crate::signals::stopping().is_some() {
            return Err(Error::failure("The measurement was stopped."));
        }
        let mut sum = top.blocks() * 512;
        for entry in fs::read_dir(path).into_iter().flatten().flatten() {
            // Never follows a link.
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                let below = entry.path();
                // V-777: every subvolume has a device number of its own.
                let same = meta.dev() == top.dev() || (self.btrfs && meta.ino() == SUBVOLUME);
                if same && !self.closed.contains(&below) {
                    sum += self.folder(&below, &meta)?;
                }
            } else if meta.nlink() < 2 || self.links.insert((meta.dev(), meta.ino())) {
                sum += meta.blocks() * 512;
            }
        }
        if self.wanted.contains(path) || (sum >= LISTED && (self.open)(path)) {
            self.sizes.insert(path.to_owned(), sum);
        }
        Ok(sum)
    }
}

/// Something that is mounted.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Mount {
    /// What of its file system is shown, and where.
    part: PathBuf,
    at: PathBuf,
    /// The device, if it is a Btrfs.
    btrfs: Option<String>,
}

fn mounted(root: &Path) -> Vec<Mount> {
    let plain = |p: &str| PathBuf::from(p.replace("\\040", " "));
    fs::read_to_string(root.join("proc/self/mountinfo"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (place, system) = line.split_once(" - ")?;
            let mut place = place.split(' ').skip(3);
            let mut system = system.split(' ');
            Some(Mount {
                part: plain(place.next()?),
                at: plain(place.next()?),
                btrfs: (system.next()? == "btrfs").then(|| system.next().map(str::to_owned))?,
            })
        })
        .collect()
}

/// V-777: the mounts that show a part of the Btrfs at `disk` that is seen
/// nowhere else, such as `/home` as `@home`.
fn parts<'a>(mounts: &'a [Mount], disk: &Mount) -> Vec<&'a Mount> {
    let mut seen = vec![&disk.part];
    let mut found: Vec<&Mount> = mounts
        .iter()
        .filter(|m| m.btrfs.is_some() && m.btrfs == disk.btrfs && m.at.starts_with(&disk.at))
        .collect();
    // An outer part comes before what lies in it.
    found.sort_by_key(|m| (m.part.components().count(), m.at.components().count()));
    found.retain(|m| {
        let new = !disk.part.starts_with(&m.part) && !seen.iter().any(|s| m.part.starts_with(s));
        if new {
            seen.push(&m.part);
        }
        new
    });
    found
}

/// The places where the snapshots among the subvolumes at `mount` are seen.
fn snapshots(env: &Env<'_>, mount: &Mount) -> Result<Vec<PathBuf>> {
    let at = mount.at.display().to_string();
    let args = ["subvolume", "list", "-a", "-s", &at];
    let out = env
        .runner
        .run(&Command::new("btrfs", &args, Duration::from_mins(5)))?;
    if !out.success() || out.is_truncated() {
        return Err(Error::failure(format!(
            "btrfs does not name the snapshots of {at}"
        )));
    }
    let part = mount.part.strip_prefix("/").unwrap_or(&mount.part);
    Ok(crate::btrfsuse::paths_of(&out.stdout)
        .iter()
        .filter_map(|p| Some(mount.at.join(p.strip_prefix(part).ok()?)))
        .collect())
}

/// Opens what belongs to the Btrfs at `disk` and closes its snapshots.
/// Whether the walk may go into subvolumes: not where the snapshots are
/// unknown, which would count everything once more for each of them.
fn open_btrfs(env: &Env<'_>, mounts: &[Mount], disk: &Path, closed: &mut HashSet<PathBuf>) -> bool {
    let root = env.paths.root();
    // The newest mount at a place hides the ones before.
    let Some(top) = mounts
        .iter()
        .rev()
        .find(|m| m.at == disk)
        .filter(|m| m.btrfs.is_some())
    else {
        return false;
    };
    let parts = parts(mounts, top);
    let mut kept = Vec::new();
    for mount in std::iter::once(top).chain(parts.iter().copied()) {
        match snapshots(env, mount) {
            Ok(found) => kept.extend(found),
            Err(error) => {
                env.logger.warn(&format!(
                    "{}; its subvolumes are left out of the space of the services.",
                    error.message()
                ));
                return false;
            }
        }
    }
    for part in parts {
        // Not a snapshot, and not a place that something else hides.
        let newest = mounts.iter().rev().find(|m| m.at == part.at) == Some(part);
        if newest && !kept.contains(&part.at) && !crate::btrfsuse::old(&part.part) {
            closed.remove(&under(root, &part.at));
        }
    }
    closed.extend(kept.iter().map(|p| under(root, p)));
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Disk {
    id: String,
    root: String,
    used: u64,
    all: u64,
    /// Path and bytes; a parent stands before its folders.
    folders: Vec<(String, u64)>,
}

/// One night, as it is kept.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Night {
    at: i64,
    disks: Vec<Disk>,
    /// Path, services, kind, bytes without the areas inside.
    areas: Vec<(String, Vec<String>, String, u64)>,
    /// Shared folders: name and the services that use it.
    #[serde(default)]
    shares: BTreeMap<String, Vec<String>>,
    /// Service → disk → bytes.
    #[serde(default)]
    on: BTreeMap<String, BTreeMap<String, u64>>,
    #[serde(default)]
    open: Vec<Open>,
    /// V-753: what belongs to no service on the system disk: `snapshots`,
    /// `images` nobody runs, `rest`.
    #[serde(default)]
    other: BTreeMap<String, u64>,
}

/// The areas that are the main folder of a service: it owns nothing above.
fn mains<'a>(areas: &[(&'a Path, BTreeSet<&'a str>)]) -> BTreeSet<&'a Path> {
    areas
        .iter()
        .filter(|(path, stacks)| {
            stacks.iter().any(|stack| {
                !areas
                    .iter()
                    .any(|(up, of)| up != path && path.starts_with(up) && of.contains(stack))
            })
        })
        .map(|(path, _)| *path)
        .collect()
}

/// Whether a folder may be named: a main folder, or on the way to one. What
/// lies below a main folder is not, unless it is one itself.
fn named(path: &Path, mains: &BTreeSet<&Path>) -> bool {
    mains.contains(path)
        || (mains.iter().any(|m| m.starts_with(path)) && !mains.iter().any(|m| path.starts_with(m)))
}

impl Night {
    fn folders(&self) -> BTreeMap<&str, u64> {
        self.disks
            .iter()
            .flat_map(|d| d.folders.iter().map(|(p, b)| (p.as_str(), *b)))
            .collect()
    }

    /// Drops every name that must not be kept.
    fn clean(&mut self) {
        let areas = std::mem::take(&mut self.areas);
        let list: Vec<(&Path, BTreeSet<&str>)> = areas
            .iter()
            .map(|(p, s, ..)| (Path::new(p), s.iter().map(String::as_str).collect()))
            .collect();
        let mains = mains(&list);
        for disk in &mut self.disks {
            let root = disk.root.clone();
            disk.folders.retain(|(p, _)| {
                *p == root
                    || named(Path::new(p), &mains)
                    || opened(&self.open, &disk.id, Path::new(p))
            });
        }
        self.areas = areas
            .iter()
            .filter(|a| mains.contains(Path::new(&a.0)))
            .cloned()
            .collect();
    }
}

fn signed(bytes: u64) -> i64 {
    i64::try_from(bytes).unwrap_or(i64::MAX)
}

/// Walks over the disks.
fn walk(
    env: &Env<'_>,
    areas: &[Area],
    open: &[Open],
) -> Result<(Vec<Disk>, BTreeMap<PathBuf, u64>)> {
    let root = env.paths.root();
    let mut mounts = vec![("system", PathBuf::from("/"))];
    let data = env.paths.data_mount().map(|m| shown(root, &m));
    mounts.extend(data.map(|m| ("data", m)));
    mounts.push(("backup", shown(root, &env.paths.backup_mount())));
    let places = mounted(root);
    let taken: HashSet<PathBuf> = places.iter().map(|m| under(root, &m.at)).collect();
    let tops: Vec<PathBuf> = mounts.iter().map(|(_, m)| under(root, m)).collect();
    // With the folders above, which lead to them on the page.
    let wanted = areas
        .iter()
        .flat_map(|a| a.path.ancestors())
        .chain(mounts.iter().map(|(_, m)| m.as_path()))
        .map(|p| under(root, p))
        .collect();
    let (mut disks, mut sizes) = (Vec::new(), BTreeMap::new());
    for (id, mount) in mounts {
        let top = under(root, &mount);
        let asked = if id == "system" { &mount } else { &top };
        let Some((used, all)) = stacks::disk(env, asked) else {
            continue;
        };
        let Ok(meta) = fs::metadata(&top) else {
            continue;
        };
        let mut closed = taken.clone();
        let btrfs = open_btrfs(env, &places, &mount, &mut closed);
        closed.extend(tops.iter().cloned());
        let named = |path: &Path| opened(open, id, &shown(root, path));
        let mut walk = Walk {
            open: &named,
            btrfs,
            closed: &closed,
            wanted: &wanted,
            sizes: BTreeMap::new(),
            links: HashSet::new(),
        };
        walk.folder(&top, &meta)?;
        let seen: BTreeMap<PathBuf, u64> = walk
            .sizes
            .into_iter()
            .map(|(p, b)| (shown(root, &p), b))
            .collect();
        disks.push(Disk {
            id: id.to_owned(),
            root: mount.display().to_string(),
            used,
            all,
            folders: seen
                .iter()
                .map(|(p, b)| (p.display().to_string(), *b))
                .collect(),
        });
        sizes.extend(seen);
    }
    Ok((disks, sizes))
}

fn docker(env: &Env<'_>, args: &[&str]) -> Result<String> {
    let out = env
        .runner
        .run(&Command::new("docker", args, Duration::from_mins(5)))?;
    if out.success() {
        Ok(out.stdout)
    } else {
        Err(Error::failure(
            "Docker gives no answer; the space was not measured.",
        ))
    }
}

/// The folders that were rows of their own the last time (I-8).
fn shared_before(store: &Store) -> BTreeSet<PathBuf> {
    night(store, 0, i64::MAX, true).map_or_else(BTreeSet::new, |n| {
        n.areas
            .iter()
            .filter(|(_, users, _, _)| users.len() == 1 && n.shares.contains_key(&users[0]))
            .map(|(path, _, _, _)| PathBuf::from(path))
            .collect()
    })
}

/// Service and kind → bytes: images (shared ones in equal parts) and what the
/// containers wrote themselves, with their logs.
fn own(
    env: &Env<'_>,
    found: &Found,
    containers: &[Known],
) -> Result<BTreeMap<(String, &'static str), u64>> {
    let mut users: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut sums = BTreeMap::new();
    for known in containers {
        let Some(stack) = found.stack_of(&known.name) else {
            continue;
        };
        users.entry(&known.image).or_default().insert(stack);
        // The log with its older parts lies alone in a folder of its own.
        let logs: u64 = known
            .log
            .parent()
            .filter(|p| p.components().count() > 2)
            .and_then(|p| fs::read_dir(under(env.paths.root(), p)).ok())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.metadata().ok())
            .filter(fs::Metadata::is_file)
            .map(|m| m.blocks() * 512)
            .sum();
        *sums.entry((stack.to_owned(), "own")).or_insert(0) += known.written + logs;
    }
    let mut args = vec!["image", "inspect", "--format", "{{.Id}} {{.Size}}"];
    args.extend(users.keys().copied());
    if args.len() > 4 {
        for line in docker(env, &args)?.lines() {
            let Some((id, size)) = line.split_once(' ') else {
                continue;
            };
            let (Some(stacks), Ok(size)) = (users.get(id), size.parse::<u64>()) else {
                continue;
            };
            for stack in stacks {
                *sums.entry(((*stack).to_owned(), "image")).or_insert(0) +=
                    size / stacks.len().max(1) as u64;
            }
        }
    }
    Ok(sums)
}

/// The bytes of a folder; what cannot be read counts for nothing.
fn weight(folder: &Path) -> u64 {
    let Ok(list) = fs::read_dir(folder) else {
        return 0;
    };
    list.flatten()
        .filter_map(|e| Some((e.metadata().ok()?, e.path())))
        .map(|(m, path)| {
            m.blocks() * 512
                + if m.is_dir() && crate::signals::pending().is_none() {
                    weight(&path)
                } else {
                    0
                }
        })
        .sum()
}

/// Volumes and images that no container names, also no stopped one (V-356):
/// `[name, project, bytes]` and `[names, id, bytes]`, the largest first.
/// The images AXIOM keeps for the way back are not among them.
fn idle(env: &Env<'_>, containers: &[Known]) -> Result<Value> {
    const VOLUMES: &str = "{{.Name}}\t{{.Mountpoint}}\t{{.Label \"com.docker.compose.project\"}}";
    let mut volumes: Vec<(String, String, u64)> = docker(
        env,
        &[
            "volume",
            "ls",
            "--filter",
            "dangling=true",
            "--format",
            VOLUMES,
        ],
    )?
    .lines()
    .filter_map(|line| {
        let mut fields = line.split('\t');
        let (name, place, project) = (fields.next()?, fields.next()?, fields.next()?);
        let bytes = weight(&under(env.paths.root(), Path::new(place)));
        Some((name.to_owned(), project.to_owned(), bytes))
    })
    .collect();
    volumes.sort_by_key(|v| std::cmp::Reverse(v.2));
    let ids = docker(env, &["image", "ls", "--no-trunc", "--quiet"])?;
    let ids: BTreeSet<&str> = ids
        .lines()
        .filter(|id| !id.is_empty() && !containers.iter().any(|c| c.image == *id))
        .collect();
    let mut images: Vec<(Vec<String>, String, u64)> = Vec::new();
    if !ids.is_empty() {
        let mut args = vec![
            "image",
            "inspect",
            "--format",
            "{{.Id}}\t{{.Size}}\t{{json .RepoTags}}",
        ];
        args.extend(&ids);
        for line in docker(env, &args)?.lines() {
            let mut fields = line.splitn(3, '\t');
            let (Some(id), Some(Ok(size)), Some(tags)) = (
                fields.next(),
                fields.next().map(str::parse::<u64>),
                fields.next(),
            ) else {
                continue;
            };
            let tags: Vec<String> = serde_json::from_str(tags).unwrap_or_default();
            if tags
                .iter()
                .any(|t| t.starts_with(crate::updates::rollback::REPOSITORY))
            {
                continue;
            }
            images.push((tags, id.to_owned(), size));
        }
    }
    images.sort_by_key(|i| std::cmp::Reverse(i.2));
    Ok(json!({"at": env.now, "volumes": volumes, "images": images}))
}

/// What [`idle`] found in the last night; `null` before the first one.
#[must_use]
pub fn unused(store: &Store) -> Value {
    store
        .get(IDLE)
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null)
}

/// The folders that are named beside the main folders.
fn rules(env: &Env<'_>, root: &Path, shared: &[(String, Vec<String>, PathBuf)]) -> Vec<Open> {
    let backup = shown(root, &env.paths.backup_mount()).display().to_string();
    let mut open: Vec<Open> = vec![
        ("system".to_owned(), "/".to_owned(), 4),
        ("backup".to_owned(), backup, 1),
    ];
    for (_, _, path) in shared {
        open.push(("data".to_owned(), path.display().to_string(), 2));
    }
    open
}

/// Images and what containers wrote lie where Docker keeps its logs.
fn docker_bytes(
    night: &mut Night,
    containers: &[Known],
    sums: &BTreeMap<(String, &'static str), u64>,
) {
    let disk = containers
        .iter()
        .find(|k| k.log.components().count() > 2)
        .and_then(|k| disk_of(&night.disks, &k.log))
        .unwrap_or("system")
        .to_owned();
    for ((stack, kind), bytes) in sums {
        if matches!(*kind, "image" | "own") {
            let on = night.on.entry(stack.clone()).or_default();
            *on.entry(disk.clone()).or_insert(0) += bytes;
        }
    }
}

/// Measures everything and keeps it.
///
/// # Errors
/// Docker gives no answer, the run was stopped, or the database or the file
/// cannot be written.
pub fn measure(env: &Env<'_>, store: &Store) -> Result<()> {
    let found = stacks::read(env);
    if let Some(problem) = &found.problem {
        return Err(Error::failure(format!(
            "The space was not measured: {problem}"
        )));
    }
    let names: Vec<&str> = found
        .stacks
        .values()
        .flat_map(|s| s.containers.iter().map(|c| c.name.as_str()))
        .collect();
    // V-761: the measurement is long; it says how far it is.
    env.logger
        .info("Space 1 of 3: containers, images and volumes.");
    let mut containers = Vec::new();
    if !names.is_empty() {
        let mut args = vec![
            "inspect",
            "--type",
            "container",
            "--size",
            "--format",
            INSPECT,
        ];
        args.extend(&names);
        containers = known(&docker(env, &args)?);
    }
    let mut sums = own(env, &found, &containers)?;
    let mut claimed = claims(env, &found, &containers);
    let root = env.paths.root();
    let data = env.paths.data_mount().map(|m| shown(root, &m));
    let shared = shares(&mut claimed, data.as_deref(), &shared_before(store));
    let areas = areas(&claimed);
    let open = rules(env, root, &shared);
    env.logger.info("Space 2 of 3: the folders of every disk.");
    let (disks, sizes) = walk(env, &areas, &open)?;
    let mut night = Night {
        at: env.now,
        disks,
        areas: Vec::new(),
        shares: shared
            .into_iter()
            .map(|(name, users, _)| (name, users))
            .collect(),
        on: BTreeMap::new(),
        open,
        other: BTreeMap::new(),
    };
    for area in &areas {
        let Some(whole) = sizes.get(&area.path) else {
            continue;
        };
        // Without the areas directly inside, which count for themselves.
        let inside: Vec<&Area> = areas
            .iter()
            .filter(|a| a.path != area.path && a.path.starts_with(&area.path))
            .collect();
        let nested: u64 = inside
            .iter()
            .filter(|a| {
                !inside
                    .iter()
                    .any(|b| b.path != a.path && a.path.starts_with(&b.path))
            })
            .filter_map(|a| sizes.get(&a.path))
            .sum();
        let bytes = whole.saturating_sub(nested);
        let kind = if area.stacks.len() > 1 {
            "shared"
        } else if area.store {
            "db"
        } else if disk_of(&night.disks, &area.path) == Some("system") {
            "folders"
        } else {
            "data"
        };
        for stack in &area.stacks {
            *sums.entry((stack.clone(), kind)).or_insert(0) += bytes;
            if let Some(disk) = disk_of(&night.disks, &area.path) {
                let on = night.on.entry(stack.clone()).or_default();
                *on.entry(disk.to_owned()).or_insert(0) += bytes;
            }
        }
        night.areas.push((
            area.path.display().to_string(),
            area.stacks.iter().cloned().collect(),
            kind.to_owned(),
            bytes,
        ));
    }
    docker_bytes(&mut night, &containers, &sums);
    night.clean();
    keep(env, store, &night, &sums)?;
    publish(env, store, &night)?;
    // Only a list for the page: without it the measurement is good all the same.
    let idle = idle(env, &containers).unwrap_or(Value::Null);
    store.put(IDLE, &idle.to_string())?;
    let uses = uses(env);
    store.put(USE, &uses.to_string())?;
    // Last, as this walk is the longest: the night is kept either way.
    night.other = unclaimed(&night, &idle, &uses);
    keep(env, store, &night, &sums)?;
    publish(env, store, &night)
}

/// V-753: the used bytes of the system disk that no service has, apart into
/// what only snapshots hold, images nobody runs and the rest.
fn unclaimed(night: &Night, idle: &Value, uses: &Value) -> BTreeMap<String, u64> {
    let Some(disk) = night.disks.iter().find(|d| d.id == "system") else {
        return BTreeMap::new();
    };
    let snapshots = uses
        .as_array()
        .into_iter()
        .flatten()
        .find(|u| u["mount"] == "/")
        .and_then(|u| u["snapshots"].as_u64());
    let images = idle["images"]
        .as_array()
        .map(|list| list.iter().filter_map(|i| i[2].as_u64()).sum::<u64>());
    // A shared folder counts for each that uses it, but lies there once.
    let twice: u64 = night
        .areas
        .iter()
        .filter(|(path, users, ..)| {
            users.len() > 1 && disk_of(&night.disks, Path::new(path)) == Some("system")
        })
        .map(|(_, users, _, bytes)| bytes * (users.len() as u64 - 1))
        .sum();
    let services: u64 = night.on.values().filter_map(|on| on.get("system")).sum();
    let rest = disk
        .used
        .saturating_sub(services.saturating_sub(twice))
        .saturating_sub(snapshots.unwrap_or(0))
        .saturating_sub(images.unwrap_or(0));
    [
        ("snapshots", snapshots),
        ("images", images),
        ("rest", Some(rest)),
    ]
    .into_iter()
    .filter_map(|(key, bytes)| Some((key.to_owned(), bytes?)))
    .collect()
}

/// So many nights can be looked into on the page.
const NIGHTS: i64 = 30;
/// A smaller change of a service is not worth a line.
const WORTH: i64 = 10_000_000;

/// V-747: what was added or freed in each of the last nights against the one
/// before: per service with the folder that moved most, and on the system
/// disk what belongs to none.
fn per_night(store: &Store, today: i64) -> Result<Vec<Value>> {
    let mut kept = Vec::new();
    for back in (0..=NIGHTS).rev() {
        let day = today - back * DAY;
        if let Some(found) = night(store, day, day + DAY, true) {
            let sums = sums(store, found.at)?;
            kept.push((found, sums));
        }
    }
    Ok(kept
        .windows(2)
        .map(|pair| {
            let ((old, was), (new, now)) = (&pair[0], &pair[1]);
            let (folders, before) = (new.folders(), old.folders());
            let moved = |bytes: &BTreeMap<String, u64>, key: &String| {
                bytes.get(key).map_or(0, |b| signed(*b))
            };
            let services: Vec<Value> = now
                .keys()
                .chain(was.keys().filter(|k| !now.contains_key(*k)))
                .filter_map(|id| {
                    let by = now.get(id).copied().unwrap_or(0) - was.get(id).copied().unwrap_or(0);
                    let folder = new
                        .areas
                        .iter()
                        .filter(|(_, users, kind, _)| kind != "shared" && users.contains(id))
                        .filter_map(|(path, ..)| {
                            let path = path.as_str();
                            let by = signed(*folders.get(path)?) - signed(*before.get(path)?);
                            Some((path, by))
                        })
                        .max_by_key(|(_, by)| by.abs())
                        .filter(|(_, by)| by.abs() >= WORTH);
                    (by.abs() >= WORTH).then(|| json!([id, by, folder]))
                })
                .collect();
            let other: BTreeMap<&String, i64> = new
                .other
                .keys()
                .filter(|k| old.other.contains_key(*k))
                .map(|k| (k, moved(&new.other, k) - moved(&old.other, k)))
                .collect();
            json!({"at": new.at, "since": old.at, "services": services, "other": other})
        })
        .collect())
}

/// The split of one Btrfs, saying how far it is (V-761).
fn split_told(
    env: &Env<'_>,
    fs: &crate::btrfs::FileSystem,
    at: usize,
    all: usize,
) -> std::result::Result<crate::btrfsuse::Split, String> {
    env.logger
        .info(&format!("Btrfs {} of {all}: {}.", at + 1, fs.mount));
    crate::btrfsuse::split_saying(env.runner, &env.paths.run_dir(), fs, &|text| {
        env.logger.info(text);
    })
}

/// Where the space of each Btrfs went. A subvolume counts with its first
/// folder: what lies deeper on the data disk has no name here (V-359).
fn uses(env: &Env<'_>) -> Value {
    env.logger
        .info("Space 3 of 3: where the space of each Btrfs went; this is the longest part.");
    let mut found = Vec::new();
    let systems = crate::btrfs::file_systems(env.runner, None).unwrap_or_default();
    for (at, fs) in systems.iter().enumerate() {
        match split_told(env, fs, at, systems.len()) {
            Ok(mut split) => {
                let mut first: BTreeMap<String, u64> = BTreeMap::new();
                for (name, bytes) in &split.live {
                    let name = name.split('/').find(|p| !p.is_empty()).unwrap_or("/");
                    *first.entry(name.to_owned()).or_default() += bytes;
                }
                split.live = first.into_iter().collect();
                split
                    .live
                    .sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
                let mut value = json!(split);
                value["mount"] = json!(fs.mount);
                found.push(value);
            }
            Err(reason) => env.logger.warn(&format!(
                "The use of the Btrfs at {} was not measured: {reason}",
                fs.mount
            )),
        }
    }
    Value::Array(found)
}

/// What [`uses`] found in the last night.
#[must_use]
pub fn used_up(store: &Store) -> Value {
    store
        .get(USE)
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null)
}

/// Writes what the page shows of the newest night.
fn publish(env: &Env<'_>, store: &Store, night: &Night) -> Result<()> {
    let (summary, mut map) = compare(store, night)?;
    map["nights"] = json!(per_night(store, night.at - night.at.rem_euclid(DAY))?);
    store.put(KEPT, &summary.to_string())?;
    fs::create_dir_all(dir(env.paths))?;
    write_public(
        &dir(env.paths).join("space.json"),
        map.to_string().as_bytes(),
    )
}

/// Takes the names below the main folders out of what 0.15.0 kept (V-359),
/// once; what the page got is written anew.
///
/// # Errors
/// The database or the file cannot be written.
pub fn forget_names(env: &Env<'_>, store: &Store) -> Result<()> {
    if store.get(CLEAN).is_some() {
        return Ok(());
    }
    // What is replaced is also overwritten in the file.
    store
        .db
        .pragma_update(None, "secure_delete", "ON")
        .map_err(failed)?;
    let kept = rows(
        store,
        "SELECT day FROM pack WHERE kind = ?1 ORDER BY day",
        &[&PACK],
        1,
    )?;
    let step = store.db.unchecked_transaction().map_err(failed)?;
    let mut newest = None;
    for day in kept.iter().filter_map(|r| r[0].as_i64()) {
        if let Some(mut old) = night(store, day, day + 1, true) {
            old.clean();
            let text = serde_json::to_vec(&old).map_err(|e| Error::failure(e.to_string()))?;
            step.execute(
                "UPDATE pack SET data = ?3 WHERE kind = ?1 AND day = ?2",
                params![PACK, day, pack::press(&text)?],
            )
            .map_err(failed)?;
            newest = Some(old);
        } else {
            // Nobody can read it, but names may be in it.
            step.execute(
                "DELETE FROM pack WHERE kind = ?1 AND day = ?2",
                params![PACK, day],
            )
            .map_err(failed)?;
        }
    }
    step.commit().map_err(failed)?;
    if let Some(newest) = &newest {
        publish(env, store, newest)?;
    }
    store.put(CLEAN, "1")?;
    // The log of the database still holds the old pages.
    store
        .db
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .map_err(failed)
}

fn disk_of<'a>(disks: &'a [Disk], path: &Path) -> Option<&'a str> {
    disks
        .iter()
        .filter(|d| path.starts_with(&d.root))
        .max_by_key(|d| d.root.len())
        .map(|d| d.id.as_str())
}

/// A second measurement on the same day takes the place of the first.
fn keep(
    env: &Env<'_>,
    store: &Store,
    night: &Night,
    sums: &BTreeMap<(String, &'static str), u64>,
) -> Result<()> {
    let day = env.now - env.now.rem_euclid(DAY);
    let text = serde_json::to_vec(night).map_err(|e| Error::failure(e.to_string()))?;
    let step = store.db.unchecked_transaction().map_err(failed)?;
    step.execute("DELETE FROM space WHERE t >= ?1", [day])
        .map_err(failed)?;
    for ((stack, kind), bytes) in sums {
        step.execute(
            "INSERT INTO space VALUES (?1,?2,?3,?4)",
            params![env.now, stack, kind, signed(*bytes)],
        )
        .map_err(failed)?;
    }
    step.execute(
        "INSERT OR REPLACE INTO pack VALUES (?1,?2,?3)",
        params![PACK, day, pack::press(&text)?],
    )
    .map_err(failed)?;
    step.commit().map_err(failed)
}

/// The kept night whose day fits, the newest or the oldest of a span.
fn night(store: &Store, from: i64, until: i64, newest: bool) -> Option<Night> {
    let order = if newest { "DESC" } else { "ASC" };
    let data: Vec<u8> = store
        .db
        .query_row(
            &format!(
                "SELECT data FROM pack WHERE kind = ?1 AND day >= ?2 AND day < ?3 ORDER BY day {order} LIMIT 1"
            ),
            params![PACK, from, until],
            |row| row.get(0),
        )
        .ok()?;
    serde_json::from_slice(&pack::unpress(&data).ok()?).ok()
}

/// The sum of a service without what it shares.
const SUMS: &str =
    "SELECT stack, SUM(bytes) FROM space WHERE t = ?1 AND kind != 'shared' GROUP BY 1";

fn sums(store: &Store, at: i64) -> Result<BTreeMap<String, i64>> {
    Ok(rows(store, SUMS, &[&at], 2)?
        .iter()
        .filter_map(|r| Some((r[0].as_str()?.to_owned(), r[1].as_i64()?)))
        .collect())
}

/// `data.json` gets the services with their growth, `space.json` the disks.
fn compare(store: &Store, new: &Night) -> Result<(Value, Value)> {
    let today = new.at - new.at.rem_euclid(DAY);
    let before = night(store, today - 7 * DAY, today, true);
    let month = night(store, today - 31 * DAY, today, false).filter(|n| new.at - n.at >= WEEK);
    let of = |n: &Option<Night>| {
        n.as_ref()
            .map_or(Ok(BTreeMap::new()), |n| sums(store, n.at))
    };
    let (sums_before, sums_month) = (of(&before)?, of(&month)?);
    let folders = new.folders();
    let old = before.as_ref().map(Night::folders).unwrap_or_default();
    let older = month.as_ref().map(Night::folders).unwrap_or_default();
    let mut services: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    for row in rows(
        store,
        "SELECT stack, kind, bytes FROM space WHERE t = ?1",
        &[&new.at],
        3,
    )? {
        services
            .entry(row[0].as_str().unwrap_or("").to_owned())
            .or_default()
            .insert(row[1].as_str().unwrap_or("").to_owned(), row[2].clone());
    }
    let now = sums(store, new.at)?;
    let list: Vec<Value> = services
        .into_iter()
        .map(|(id, kinds)| {
            let bytes = now.get(&id).copied().unwrap_or(0);
            let day = sums_before.get(&id).map(|b| bytes - b);
            let growth = month.as_ref().and_then(|m| {
                let span = (new.at - m.at).max(1);
                let by = i128::from(bytes - sums_month.get(&id)?);
                i64::try_from(by * 30 * i128::from(DAY) / i128::from(span)).ok()
            });
            // Which folder it was, of all that belong to it.
            let folder = day.filter(|d| *d >= JUMP).and_then(|_| {
                new.areas
                    .iter()
                    .filter(|(_, stacks, kind, _)| kind != "shared" && stacks.contains(&id))
                    .filter_map(|(path, ..)| {
                        let path = path.as_str();
                        Some((path, signed(*folders.get(path)?) - signed(*old.get(path)?)))
                    })
                    .max_by_key(|(_, by)| *by)
                    .filter(|(_, by)| *by >= JUMP)
            });
            json!({"id": id, "bytes": bytes, "kinds": kinds, "day": day, "month": growth, "folder": folder, "used_by": new.shares.get(&id), "on": new.on.get(&id)})
        })
        .collect();
    let disks: Vec<Value> = new
        .disks
        .iter()
        .map(|disk| {
            let change = |path: &str, bytes: u64, then: &BTreeMap<&str, u64>| {
                then.get(path).map(|b| signed(bytes) - signed(*b))
            };
            let folders: Vec<Value> = disk
                .folders
                .iter()
                .map(|(p, b)| json!([p, b, change(p, *b, &old), change(p, *b, &older)]))
                .collect();
            json!({"id": disk.id, "root": disk.root, "used": disk.used, "all": disk.all, "folders": folders})
        })
        .collect();
    let since = |n: &Option<Night>| n.as_ref().map(|n| n.at);
    Ok((
        json!({"at": new.at, "before": since(&before), "month": since(&month), "services": list}),
        json!({"at": new.at, "before": since(&before), "month": since(&month), "disks": disks, "areas": new.areas}),
    ))
}

/// The last measurement for `data.json`; `null` before the first one.
#[must_use]
pub fn read(store: &Store) -> Value {
    store
        .get(KEPT)
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null)
}

/// What every service adds a day by each way of the forecast (V-533), by the
/// disk most of it lies on, with the half-life of that disk (V-586).
///
/// # Errors
/// The database cannot be read.
pub fn growth(
    store: &Store,
    half_lives: &BTreeMap<String, u16>,
) -> Result<BTreeMap<String, Vec<Value>>> {
    let mut points: BTreeMap<String, Vec<(i64, i64)>> = BTreeMap::new();
    for row in rows(
        store,
        "SELECT stack, t, SUM(bytes) FROM space WHERE kind != 'shared' GROUP BY 1, 2 ORDER BY 2",
        &[],
        3,
    )? {
        if let (Some(stack), Some(at), Some(bytes)) =
            (row[0].as_str(), row[1].as_i64(), row[2].as_i64())
        {
            points
                .entry(stack.to_owned())
                .or_default()
                .push((at, bytes));
        }
    }
    let newest = read(store);
    let mut found: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for service in newest["services"].as_array().into_iter().flatten() {
        let disk = service["on"].as_object().and_then(|on| {
            on.iter()
                .max_by_key(|(_, bytes)| bytes.as_u64())
                .map(|(disk, _)| disk.clone())
        });
        let id = service["id"].as_str().unwrap_or_default();
        let Some(disk) = disk else {
            continue;
        };
        let half_life = half_lives
            .get(&disk)
            .copied()
            .unwrap_or(crate::history::USUAL_HALF_LIFE);
        if let Some(per_day) = points
            .get(id)
            .and_then(|p| crate::history::growth_per_day(p, half_life))
        {
            found.entry(disk).or_default().push(json!([id, per_day]));
        }
    }
    Ok(found)
}

/// Every night since the beginning: service → time and bytes.
///
/// # Errors
/// The database cannot be read.
pub fn long(store: &Store) -> Result<Value> {
    let mut lines: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for row in rows(
        store,
        "SELECT stack, t, SUM(bytes) FROM space WHERE kind != 'shared' GROUP BY 1, 2 ORDER BY 2",
        &[],
        3,
    )? {
        lines
            .entry(row[0].as_str().unwrap_or("").to_owned())
            .or_default()
            .push(json!([row[1], row[2]]));
    }
    Ok(json!(lines))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    /// 2026-12-23 04:30 UTC.
    const NOW: i64 = 1_798_000_200;

    fn ps(project: &str, name: &str, image: &str, compose: &str) -> String {
        json!({"Names": name, "State": "running", "Status": "Up", "Image": image, "Networks": "a",
            "Labels": format!("com.docker.compose.project={project},com.docker.compose.service=s,com.docker.compose.project.config_files={compose}")})
        .to_string()
            + "\n"
    }

    fn claim(path: &str, stack: &str, tie: Tie) -> Claim {
        Claim {
            path: PathBuf::from(path),
            stack: stack.to_owned(),
            tie,
            store: false,
        }
    }

    fn measured(b: &Bench, now: i64) -> Result<Value> {
        let zone = jiff::tz::TimeZone::UTC;
        let settings = super::super::Settings::default();
        let store = Store::open(&b.dir.path().join("web.db")).unwrap();
        measure(
            &Env {
                paths: &b.paths,
                runner: b.runner.as_ref(),
                logger: &b.logger,
                history: None,
                settings: &settings,
                hostname: "",
                now,
                zone: &zone,
                fetch: &|_, _| Ok(()),
            },
            &store,
        )?;
        Ok(read(&store))
    }

    #[test]
    fn the_subvolumes_of_a_disk_belong_to_it_and_its_snapshots_do_not() {
        // V-777.
        let b = Bench::new();
        b.write(
            "proc/self/mountinfo",
            "1 0 0:31 /@ / rw - btrfs /dev/sda2 rw,subvol=/@\n\
             2 1 0:31 /@home /home rw - btrfs /dev/sda2 rw,subvol=/@home\n\
             3 1 0:31 /@/srv/x /opt/y rw shared:1 - btrfs /dev/sda2 rw\n\
             4 1 0:31 / /mnt/top rw - btrfs /dev/sda2 rw\n\
             5 1 0:31 /@home/anna /srv/a\\040b rw - btrfs /dev/sda2 rw\n\
             6 1 0:44 / /mnt/data rw - btrfs /dev/sdb rw\n\
             7 1 0:31 /@snap /snap rw - btrfs /dev/sda2 rw\n\
             8 1 0:5 / /proc rw - proc proc rw\n",
        );
        let list = "ID 9 gen 1 cgen 1 top level 5 otime 2027-01-01 03:00:00 path <FS_TREE>/@snap\n\
                    ID 8 gen 1 cgen 1 top level 5 otime 2027-01-01 03:00:00 path <FS_TREE>/@/srv/old\n";
        for at in ["/", "/home", "/snap"] {
            b.route(&format!("btrfs subvolume list -a -s {at}"), list);
        }
        let mounts = mounted(b.paths.root());
        let names: Vec<_> = parts(&mounts, &mounts[0])
            .iter()
            .map(|m| m.at.display().to_string())
            .collect();
        // Not what is seen twice: a folder of `/`, the whole file system, and
        // a folder of `/home`.
        assert_eq!(names, ["/home", "/snap"]);
        let zone = jiff::tz::TimeZone::UTC;
        let settings = super::super::Settings::default();
        let env = Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            history: None,
            settings: &settings,
            hostname: "",
            now: 0,
            zone: &zone,
            fetch: &|_, _| Ok(()),
        };
        let root = b.paths.root();
        let all = || -> HashSet<PathBuf> { mounts.iter().map(|m| under(root, &m.at)).collect() };
        let mut closed = all();
        assert!(open_btrfs(&env, &mounts, Path::new("/"), &mut closed));
        let shut = |p: &str| closed.contains(&under(root, Path::new(p)));
        assert!(!shut("/home"));
        for place in [
            "/snap",
            "/srv/old",
            "/srv/a b",
            "/mnt/data",
            "/mnt/top",
            "/opt/y",
        ] {
            assert!(shut(place), "{place}");
        }
        // Unknown snapshots: no subvolume at all.
        let mut closed = all();
        assert!(!open_btrfs(
            &env,
            &mounts,
            Path::new("/mnt/data"),
            &mut closed
        ));
        assert_eq!(closed, all());
    }

    #[test]
    fn who_writes_owns_a_folder_and_several_share_it() {
        let found = areas(&[
            claim("/srv/media", "sonarr", Tie::Writes),
            claim("/srv/media", "jellyfin", Tie::Reads),
            claim("/srv/media/up", "sync", Tie::Writes),
            claim("/opt/x/app", "app", Tie::Project),
            claim("/opt/x/app/log", "reader", Tie::Reads),
        ]);
        let of = |path: &str| {
            let area = found.iter().find(|a| a.path == Path::new(path)).unwrap();
            area.stacks.iter().cloned().collect::<Vec<_>>().join(",")
        };
        assert_eq!(of("/srv/media"), "sonarr");
        assert_eq!(of("/srv/media/up"), "sonarr,sync");
        assert_eq!(of("/opt/x/app/log"), "app");
    }

    #[test]
    fn nothing_on_the_backup_disk_belongs_to_a_service() {
        // I-8: a helper of AIO mounts the backup disk while it runs.
        let b = Bench::new();
        let copies = b.paths.backup_mount().join("server-backup");
        fs::create_dir_all(&copies).unwrap();
        let shown = shown(b.paths.root(), &copies);
        let found = Found {
            stacks: stacks::parse(
                &json!({"Names": "helper", "State": "running", "Status": "Up", "Image": "x",
                    "Networks": "a", "Labels": "com.docker.compose.project=cloud"})
                .to_string(),
            )
            .unwrap(),
            ..Found::default()
        };
        let containers = [Known {
            name: "helper".to_owned(),
            image: "x".to_owned(),
            written: 0,
            log: PathBuf::new(),
            mounts: vec![(shown, true)],
        }];
        let (zone, settings) = (jiff::tz::TimeZone::UTC, super::super::Settings::default());
        let env = Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            history: None,
            settings: &settings,
            hostname: "",
            now: 100 * DAY,
            zone: &zone,
            fetch: &|_, _| Ok(()),
        };
        assert!(claims(&env, &found, &containers).is_empty());
    }

    /// A night as 0.15.0 kept it, with names below the main folders.
    fn old_night(at: i64, bytes: u64) -> Night {
        let folder = |p: &str, b| (p.to_owned(), b);
        Night {
            at,
            disks: vec![Disk {
                id: "data".to_owned(),
                root: "/mnt/data".to_owned(),
                used: bytes,
                all: 2 * bytes,
                folders: vec![
                    folder("/mnt/data", bytes),
                    folder("/mnt/data/private", 7),
                    folder("/mnt/data/apps", bytes),
                    folder("/mnt/data/apps/cloud", bytes),
                    folder("/mnt/data/apps/cloud/anna", bytes),
                    folder("/mnt/data/apps/cloud/anna/up", 5),
                    folder("/mnt/data/apps/cloud/db", 5),
                ],
            }],
            areas: vec![
                (
                    "/mnt/data/apps/cloud".to_owned(),
                    vec!["cloud".to_owned()],
                    "data".to_owned(),
                    bytes,
                ),
                (
                    "/mnt/data/apps/cloud/anna/up".to_owned(),
                    vec!["cloud".to_owned(), "sync".to_owned()],
                    "shared".to_owned(),
                    5,
                ),
                (
                    "/mnt/data/apps/cloud/db".to_owned(),
                    vec!["cloud".to_owned()],
                    "db".to_owned(),
                    5,
                ),
            ],
            ..Night::default()
        }
    }

    #[test]
    fn a_night_names_what_grew_and_what_belongs_to_no_service() {
        // V-747, V-753.
        let b = Bench::new();
        let store = Store::open(&b.dir.path().join("web.db")).unwrap();
        let (first, second) = (100 * DAY + 60, 101 * DAY + 60);
        let mut old = old_night(first, 1_000_000_000);
        old.other = [("snapshots".to_owned(), 5_000_000_000)].into();
        let mut new = old_night(second, 1_200_000_000);
        new.other = [("snapshots".to_owned(), 1_000_000_000)].into();
        for (night, bytes) in [(&old, 1_000_000_000_u64), (&new, 1_200_000_000)] {
            let sums = [(("cloud".to_owned(), "data"), bytes)].into();
            let (zone, settings) = (jiff::tz::TimeZone::UTC, super::super::Settings::default());
            let env = Env {
                paths: &b.paths,
                runner: b.runner.as_ref(),
                logger: &b.logger,
                history: None,
                settings: &settings,
                hostname: "",
                now: night.at,
                zone: &zone,
                fetch: &|_, _| Ok(()),
            };
            keep(&env, &store, night, &sums).unwrap();
        }
        let nights = per_night(&store, 101 * DAY).unwrap();
        assert_eq!(
            nights,
            [json!({
                "at": second, "since": first,
                "services": [["cloud", 200_000_000, ["/mnt/data/apps/cloud", 200_000_000]]],
                "other": {"snapshots": -4_000_000_000_i64},
            })]
        );
    }

    #[test]
    fn what_no_service_has_is_the_rest_of_the_system_disk() {
        // V-753.
        let night = Night {
            disks: vec![Disk {
                id: "system".to_owned(),
                root: "/".to_owned(),
                used: 100,
                all: 200,
                folders: Vec::new(),
            }],
            on: [("a".to_owned(), [("system".to_owned(), 30)].into())].into(),
            ..Night::default()
        };
        let found = unclaimed(
            &night,
            &json!({"images": [[[], "x", 10]]}),
            &json!([{"mount": "/", "snapshots": 25}]),
        );
        assert_eq!(
            found,
            [
                ("images".to_owned(), 10),
                ("rest".to_owned(), 35),
                ("snapshots".to_owned(), 25)
            ]
            .into()
        );
    }

    #[test]
    fn a_shared_folder_named_after_no_service_is_a_row_of_its_own() {
        let mut claims = vec![
            claim("/mnt/data/samba", "cloud", Tie::Writes),
            claim("/mnt/data/samba/films", "jellyfin", Tie::Reads),
            claim("/mnt/data/immich", "immich", Tie::Writes),
            claim("/mnt/data/immich", "cloud", Tie::Reads),
            claim("/opt/x/logs", "a", Tie::Writes),
            claim("/opt/x/logs", "b", Tie::Reads),
        ];
        let mut gone = vec![claim("/mnt/data/samba/films", "jellyfin", Tie::Reads)];
        let found = shares(&mut claims, Some(Path::new("/mnt/data")), &BTreeSet::new());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "samba");
        assert_eq!(found[0].1, ["cloud", "jellyfin"]);
        let owners: Vec<&str> = claims.iter().map(|c| c.stack.as_str()).collect();
        assert_eq!(owners, ["immich", "cloud", "a", "b", "samba"]);
        // I-8: one of its users is gone at the next measurement.
        let before = [PathBuf::from("/mnt/data/samba")].into();
        let again = shares(&mut gone, Some(Path::new("/mnt/data")), &before);
        assert_eq!(again[0].0, "samba");
        assert_eq!(gone.len(), 1);
        assert_eq!(gone[0].stack, "samba");
    }

    #[test]
    fn the_system_disk_and_shares_are_opened_but_no_home() {
        let open: Vec<Open> = vec![
            ("system".into(), "/".into(), 4),
            ("data".into(), "/mnt/data/samba".into(), 2),
        ];
        let yes = |disk: &str, path: &str| opened(&open, disk, Path::new(path));
        assert!(yes("system", "/var/lib/docker/volumes"));
        assert!(!yes("system", "/var/lib/docker/volumes/x"));
        assert!(!yes("system", "/home/anna"));
        assert!(!yes("system", "/root/notes"));
        assert!(yes("data", "/mnt/data/samba/films/old"));
        assert!(!yes("data", "/mnt/data/cloud/anna"));
    }

    #[test]
    fn only_main_folders_and_the_way_to_them_have_a_name() {
        let mut night = old_night(NOW, 100);
        night.clean();
        let names: Vec<&str> = night.disks[0].folders.iter().map(|f| &*f.0).collect();
        assert_eq!(
            names,
            [
                "/mnt/data",
                "/mnt/data/apps",
                "/mnt/data/apps/cloud",
                // The main folder of another service.
                "/mnt/data/apps/cloud/anna/up",
            ]
        );
        let names: Vec<&str> = night.areas.iter().map(|a| &*a.0).collect();
        assert_eq!(
            names,
            ["/mnt/data/apps/cloud", "/mnt/data/apps/cloud/anna/up"]
        );
    }

    #[test]
    fn names_that_were_kept_go_and_sizes_stay() {
        let b = Bench::new();
        let store = Store::open(&b.dir.path().join("web.db")).unwrap();
        let zone = jiff::tz::TimeZone::UTC;
        let settings = super::super::Settings::default();
        let env = Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            history: None,
            settings: &settings,
            hostname: "",
            now: NOW,
            zone: &zone,
            fetch: &|_, _| Ok(()),
        };
        for (at, bytes) in [(NOW - DAY, 1_000_000_000), (NOW, 3_000_000_000)] {
            let mut night = old_night(at, bytes);
            // Without the second service, so that no name of it stays.
            night.areas.remove(1);
            let sums = BTreeMap::from([(("cloud".to_owned(), "data"), bytes)]);
            keep(&Env { now: at, ..env }, &store, &night, &sums).unwrap();
        }
        store.put(KEPT, "{\"folder\":\"anna\"}").unwrap();
        b.write("var/lib/axiom/web/space.json", "anna");
        forget_names(&env, &store).unwrap();
        for at in [NOW - DAY, NOW] {
            let day = at - at.rem_euclid(DAY);
            let text = serde_json::to_string(&night(&store, day, day + 1, true).unwrap()).unwrap();
            assert!(text.contains("apps/cloud"), "{text}");
            assert!(
                !text.contains("anna") && !text.contains("private"),
                "{text}"
            );
        }
        assert!(!b.read("var/lib/axiom/web/space.json").contains("anna"));
        // The jump names the main folder.
        assert_eq!(
            read(&store)["services"][0]["folder"],
            json!(["/mnt/data/apps/cloud", 2_000_000_000])
        );
    }

    fn open(b: &Bench) -> Store {
        Store::open(&b.dir.path().join("web.db")).unwrap()
    }

    #[test]
    #[allow(clippy::too_many_lines)] // one server, seen from every side
    fn folders_images_and_logs_are_added_up_per_service() {
        let b = Bench::new();
        let big = "x".repeat(300_000);
        b.write("opt/docker/shop/compose.yml", "services: {}\n");
        b.write("opt/docker/shop/data/file", &big);
        b.write("opt/docker/shop/db/base", &big);
        let one = b.write("opt/docker/shop/data/one", &big);
        fs::hard_link(&one, b.dir.path().join("opt/docker/shop/data/two")).unwrap();
        b.write("var/lib/docker/containers/abc/abc-json.log", &big);
        let compose = "/opt/docker/shop/compose.yml";
        b.route(
            "docker ps -a --no-trunc --format json",
            &(ps("shop", "app", "x/app", compose) + &ps("shop", "pg", "postgres:16", compose)),
        );
        let line = |name: &str, log: &str, mounts: Value| {
            format!("/{name}\tsha256:1\t1000\t{log}\t{mounts}\n")
        };
        b.route(
            &format!("docker inspect --type container --size --format {INSPECT} app pg"),
            &(line(
                "app",
                "/var/lib/docker/containers/abc/abc-json.log",
                json!([{"Type": "bind", "Source": "/etc", "RW": false}, {"Type": "bind", "Source": "/", "RW": true}]),
            ) + &line("pg", "", json!([{"Type": "bind", "Source": "/opt/docker/shop/db", "RW": true}]))),
        );
        let image = "docker image inspect --format {{.Id}} {{.Size}} sha256:1";
        b.route(image, "sha256:1 7000\n");
        b.route("df -P -B1 -- /", "h 1 400 600 40% /\n");
        let seen = measured(&b, NOW).unwrap();
        let service = &seen["services"][0];
        assert_eq!(service["id"], "shop");
        let kind = |k: &str| service["kinds"][k].as_u64().unwrap_or(0);
        assert!((300_000..330_000).contains(&kind("db")), "{seen}");
        // The file with two names counts once, the database for itself.
        assert!((600_000..660_000).contains(&kind("folders")), "{seen}");
        assert!((302_000..330_000).contains(&kind("own")), "{seen}");
        assert_eq!(kind("image"), 7000);
        assert_eq!(service["day"], Value::Null);
        let again = measured(&b, NOW + DAY).unwrap();
        assert_eq!(again["services"][0]["day"], 0);
        assert_eq!(again["before"], NOW);
        let map: Value = serde_json::from_str(&b.read("var/lib/axiom/web/space.json")).unwrap();
        assert_eq!(map["disks"][0]["id"], "system");
        assert_eq!(map["areas"].as_array().unwrap().len(), 1);
        assert_eq!(map["areas"][0][0], "/opt/docker/shop");
        let named: Vec<&str> = map["disks"][0]["folders"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f[0].as_str())
            .collect();
        // Of the system disk the folders are named, also below a service (V-447).
        assert_eq!(
            named,
            [
                "/",
                "/opt",
                "/opt/docker",
                "/opt/docker/shop",
                "/opt/docker/shop/db"
            ]
        );
        assert_eq!(unused(&open(&b)), Value::Null, "Docker did not tell");
        b.write("var/lib/docker/volumes/old/_data/file", &big);
        b.route(
            "docker volume ls --filter dangling=true --format {{.Name}}\t{{.Mountpoint}}\t{{.Label \"com.docker.compose.project\"}}",
            "small\t/var/lib/docker/volumes/small/_data\t\nold\t/var/lib/docker/volumes/old/_data\tblog\n",
        );
        b.route(
            "docker image ls --no-trunc --quiet",
            "sha256:1\nsha256:2\nsha256:2\nsha256:3\n",
        );
        b.route(
            "docker image inspect --format {{.Id}}\t{{.Size}}\t{{json .RepoTags}} sha256:2 sha256:3",
            "sha256:2\t900\t[\"x/old:1\",\"x/old:2\"]\nsha256:3\t800\t[\"axiom-rollback/app:previous\"]\n",
        );
        measured(&b, NOW + DAY + 60).unwrap();
        let idle = unused(&open(&b));
        assert_eq!(idle["volumes"][0][0], "old");
        assert_eq!(idle["volumes"][0][1], "blog");
        assert!(idle["volumes"][0][2].as_u64().unwrap() >= 300_000);
        assert_eq!(idle["volumes"][1], json!(["small", "", 0]));
        // The one in use and the one for the way back are not in the list.
        assert_eq!(
            idle["images"],
            json!([[["x/old:1", "x/old:2"], "sha256:2", 900]])
        );
        // Without Docker nothing is kept: half a sum would look like a loss.
        b.route_exit(image, 1, "");
        assert!(measured(&b, NOW + 2 * DAY).is_err());
    }
}
