//! Btrfs snapshots for the backup (V-096): the services stop only for the
//! moment of the snapshot, and Borg reads it afterwards, in a mount namespace
//! of its own where the snapshot lies over the original path. So an archive
//! holds the same paths as before.
//!
//! What cannot be shown completely (a disk without Btrfs) is refused here,
//! and the backup reads it live, while the services stand.

use crate::exec::{Command, Runner};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The folder for the snapshots, at the top of each mounted subvolume.
pub const FOLDER: &str = ".axiom-snapshot";
/// The folder for snapshots that stay until their archive is there (V-450);
/// no sweep touches it.
pub const KEPT: &str = ".axiom-kept";
const LIMIT: Duration = Duration::from_mins(5);

/// Folders of the system that the system archive leaves out.
pub const SYSTEM_EXCLUDES: [&str; 9] = [
    "var/log",
    "var/cache",
    "var/tmp",
    "tmp",
    "var/lib/docker",
    "var/lib/containerd",
    "var/lib/apt/lists",
    "swapfile",
    // The snapshots of the second copy (V-421).
    ".axiom-copy",
];

#[derive(Clone, Debug)]
struct Mount {
    target: PathBuf,
    fstype: String,
    uuid: String,
    /// The path of what is mounted inside its file system, without `/`.
    root: PathBuf,
}

/// What a path consists of.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Parts {
    pub pieces: Vec<Piece>,
}

/// One part of the view: `subvolume/inner` shall be seen at `at`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    /// Where the subvolume to snapshot is visible.
    pub subvolume: PathBuf,
    pub inner: PathBuf,
    pub at: PathBuf,
}

/// The mounts and subvolumes, as far as they are asked for.
pub struct Layout<'a> {
    runner: &'a dyn Runner,
    mounts: Vec<Mount>,
    /// What lies before every path on disk: `/`, another folder in tests.
    base: PathBuf,
}

fn run(runner: &dyn Runner, program: &str, args: &[&str]) -> Result<String, String> {
    let out = runner
        .run(&Command::new(program, args, LIMIT))
        .map_err(|e| format!("{program} could not be started: {}", e.message()))?;
    if out.success() {
        Ok(out.stdout)
    } else {
        Err(format!(
            "{program} {} failed: {}",
            args.join(" "),
            crate::exec::tail_lines(&out.stderr, 2)
        ))
    }
}

impl<'a> Layout<'a> {
    /// # Errors
    /// `findmnt` did not answer.
    pub fn read(runner: &'a dyn Runner, base: &Path) -> Result<Self, String> {
        let args = ["-J", "-l", "-o", "TARGET,FSTYPE,UUID,FSROOT"];
        let text = run(runner, "findmnt", &args)?;
        let json: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| format!("findmnt printed no JSON: {e}"))?;
        let list = json
            .get("filesystems")
            .and_then(|v| v.as_array())
            .ok_or("findmnt printed no list")?;
        let mounts = list
            .iter()
            .filter_map(|entry| {
                let field = |name: &str| entry.get(name).and_then(|v| v.as_str());
                Some(Mount {
                    target: PathBuf::from(field("target")?),
                    fstype: field("fstype")?.to_owned(),
                    uuid: field("uuid").unwrap_or_default().to_owned(),
                    root: PathBuf::from(field("fsroot")?.trim_start_matches('/')),
                })
            })
            .collect();
        Ok(Self {
            runner,
            mounts,
            base: base.to_path_buf(),
        })
    }

    /// The mount that holds `path`; the last one mounted wins.
    fn mount_of(&self, path: &Path) -> Option<&Mount> {
        self.mounts
            .iter()
            .filter(|m| path.starts_with(&m.target))
            .max_by_key(|m| m.target.components().count())
    }

    /// The subvolumes of the file system at `mount`, as paths inside it.
    fn subvolumes(&self, mount: &Mount) -> Result<Vec<PathBuf>, String> {
        let target = mount.target.display().to_string();
        let text = run(self.runner, "btrfs", &["subvolume", "list", "-a", &target])?;
        text.lines()
            .map(|line| {
                let (_, path) = line
                    .split_once(" path ")
                    .ok_or("btrfs printed an unknown list")?;
                Ok(PathBuf::from(
                    path.strip_prefix("<FS_TREE>/").unwrap_or(path),
                ))
            })
            .collect()
    }

    /// The mount points below `path`.
    #[must_use]
    pub fn mounts_below(&self, path: &Path) -> Vec<PathBuf> {
        self.mounts
            .iter()
            .filter(|m| m.target != path && m.target.starts_with(path))
            .map(|m| m.target.clone())
            .collect()
    }

    /// What of `path` a view of `system` (the pieces of [`Self::system`])
    /// does not show, so that Borg has to read it beside it (V-461): the path
    /// itself, or the other disks and left out subvolumes below it.
    #[must_use]
    pub fn outside(&self, system: &[Piece], path: &Path) -> Vec<PathBuf> {
        let shown = |at: &Path| {
            self.mount_of(at)
                .is_some_and(|m| system.iter().any(|piece| piece.at == m.target))
        };
        if !shown(path) {
            return vec![path.to_path_buf()];
        }
        let mut found: Vec<PathBuf> = self
            .mounts_below(path)
            .into_iter()
            .filter(|at| !shown(at))
            .collect();
        // Subvolumes that no mount shows and the system leaves out.
        if let Ok(parts) = self.parts(path) {
            found.extend(
                parts
                    .pieces
                    .into_iter()
                    .filter(|p| !system.iter().any(|s| s.subvolume == p.subvolume))
                    .map(|p| p.at),
            );
        }
        found.sort();
        found.dedup();
        found
    }

    fn btrfs_mount(&self, path: &Path) -> Result<&Mount, String> {
        match self.mount_of(path) {
            Some(mount) if mount.fstype == "btrfs" => Ok(mount),
            _ => Err(format!("{} is not on Btrfs", path.display())),
        }
    }

    /// The subvolume that holds `path`, and `path` inside it.
    fn holder(&self, path: &Path) -> Result<Piece, String> {
        let mount = self.btrfs_mount(path)?;
        let rest = path
            .strip_prefix(&mount.target)
            .map_err(|e| e.to_string())?;
        let inside = mount.root.join(rest);
        let subvolume = self
            .subvolumes(mount)?
            .into_iter()
            .filter(|s| inside.starts_with(s))
            .max_by_key(|s| s.components().count())
            .unwrap_or_default();
        let visible = subvolume.strip_prefix(&mount.root).map_err(|_| {
            format!(
                "only a part of the subvolume of {} is mounted",
                path.display()
            )
        })?;
        Ok(Piece {
            subvolume: join(&mount.target, visible),
            inner: inside
                .strip_prefix(&subvolume)
                .map_err(|e| e.to_string())?
                .to_path_buf(),
            at: path.to_path_buf(),
        })
    }

    /// Subvolumes inside `dir` that are not mounted themselves.
    fn nested(&self, dir: &Path) -> Result<Vec<PathBuf>, String> {
        let mount = self.btrfs_mount(dir)?;
        let rest = dir.strip_prefix(&mount.target).map_err(|e| e.to_string())?;
        let inside = mount.root.join(rest);
        Ok(self
            .subvolumes(mount)?
            .into_iter()
            .filter(|s| s != &inside)
            .filter_map(|s| Some(join(dir, s.strip_prefix(&inside).ok()?)))
            .filter(|at| !is_snapshot(at))
            .collect())
    }

    /// Every subvolume of the file system `uuid` that can be reached and is no
    /// snapshot, once each: a command that stays inside one subvolume sees
    /// every file this way (V-462). What is mounted counts even if it was
    /// made as a snapshot, as a restored system is.
    ///
    /// # Errors
    /// A subvolume cannot be listed.
    pub fn subvolume_folders(&self, uuid: &str) -> Result<Vec<PathBuf>, String> {
        let (mut folders, mut seen) = (Vec::new(), Vec::new());
        let own = |m: &&Mount| m.fstype == "btrfs" && m.uuid == uuid && !is_snapshot(&m.target);
        for mount in self.mounts.iter().filter(own) {
            let target = mount.target.display().to_string();
            let args = ["subvolume", "list", "-a", "-s", &target];
            let snapshots: Vec<PathBuf> = run(self.runner, "btrfs", &args)?
                .lines()
                .filter_map(|line| line.split_once(" path "))
                .map(|(_, p)| PathBuf::from(p.strip_prefix("<FS_TREE>/").unwrap_or(p)))
                .collect();
            let mut add = |inside: PathBuf, at: PathBuf| {
                if !seen.contains(&inside) {
                    seen.push(inside);
                    folders.push(at);
                }
            };
            add(mount.root.clone(), mount.target.clone());
            for at in self.nested(&mount.target)? {
                let Ok(rest) = at.strip_prefix(&mount.target) else {
                    continue;
                };
                let inside = mount.root.join(rest);
                if !snapshots.contains(&inside) && !self.mounts.iter().any(|m| m.target == at) {
                    add(inside, at);
                }
            }
        }
        Ok(folders)
    }

    /// What `path` is made of, as a snapshot shows it.
    ///
    /// # Errors
    /// A part of it is not on Btrfs, or a subvolume cannot be listed.
    pub fn parts(&self, path: &Path) -> Result<Parts, String> {
        let mut parts = Parts::default();
        let below = self
            .mounts
            .iter()
            .filter(|m| m.target != path && m.target.starts_with(path))
            .map(|m| m.target.clone());
        let tops: Vec<PathBuf> = std::iter::once(path.to_path_buf()).chain(below).collect();
        for top in &tops {
            match self.mount_of(top) {
                Some(m) if m.fstype == "btrfs" => parts.pieces.push(self.holder(top)?),
                _ => return Err(format!("{} is not on Btrfs", top.display())),
            }
            for at in self.nested(top)? {
                if !self.mounts.iter().any(|m| m.target == at)
                    && !parts.pieces.iter().any(|p| p.at == at)
                {
                    parts.pieces.push(Piece {
                        subvolume: at.clone(),
                        inner: PathBuf::new(),
                        at,
                    });
                }
            }
        }
        sort(&mut parts.pieces);
        Ok(parts)
    }

    /// The system: the subvolume of `/` and every other part of the same
    /// file system, without what [`SYSTEM_EXCLUDES`] leaves out anyway.
    ///
    /// # Errors
    /// `/` is not a Btrfs, or it cannot be listed.
    pub fn system(&self) -> Result<Vec<Piece>, String> {
        let top = Path::new("/");
        let uuid = self.btrfs_mount(top)?.uuid.clone();
        // A subvolume with an active swap file cannot be snapshotted; it is
        // left out whole. Directly in `/` it still stops the archive.
        let swaps = std::fs::read_to_string(self.base.join("proc/swaps")).unwrap_or_default();
        let holds_swap = |at: &Path| {
            at != top
                && swaps
                    .lines()
                    .filter_map(|line| line.split_whitespace().next())
                    .any(|file| Path::new(file).starts_with(at))
        };
        let left_out = |at: &Path| {
            SYSTEM_EXCLUDES
                .iter()
                .any(|e| at.starts_with(join(top, Path::new(e))))
                || is_snapshot(at)
                || holds_swap(at)
        };
        let mut pieces = vec![self.holder(top)?];
        let mut dirs = vec![top.to_path_buf()];
        for mount in &self.mounts {
            if mount.target != top
                && mount.uuid == uuid
                && mount.fstype == "btrfs"
                && !left_out(&mount.target)
            {
                pieces.push(self.holder(&mount.target)?);
                dirs.push(mount.target.clone());
            }
        }
        for dir in dirs {
            for at in self.nested(&dir)? {
                if !left_out(&at)
                    && !self.mounts.iter().any(|m| m.target == at)
                    && !pieces.iter().any(|p| p.at == at)
                {
                    pieces.push(Piece {
                        subvolume: at.clone(),
                        inner: PathBuf::new(),
                        at,
                    });
                }
            }
        }
        sort(&mut pieces);
        Ok(pieces)
    }

    /// Subvolumes inside the mounted parts of the system that are mounted
    /// nowhere themselves; what Docker and containerd keep is left out.
    ///
    /// # Errors
    /// `/` is not a Btrfs, or it cannot be listed.
    pub fn unmounted_subvolumes(&self) -> Result<Vec<String>, String> {
        let uuid = self.btrfs_mount(Path::new("/"))?.uuid.clone();
        let mut found: Vec<PathBuf> = Vec::new();
        for mount in &self.mounts {
            if mount.fstype != "btrfs" || mount.uuid != uuid || is_snapshot(&mount.target) {
                continue;
            }
            for at in self.nested(&mount.target)? {
                if !["/var/lib/docker", "/var/lib/containerd"]
                    .iter()
                    .any(|left| at.starts_with(left))
                    && !self.mounts.iter().any(|m| m.target == at)
                {
                    found.push(at);
                }
            }
        }
        found.sort();
        found.dedup();
        Ok(found.iter().map(|at| at.display().to_string()).collect())
    }

    /// Where the file system of `path` is mounted; `path` must be a
    /// subvolume of its own (V-457).
    ///
    /// # Errors
    /// It is not on Btrfs, not a subvolume, or the subvolumes cannot be listed.
    pub fn mount_of_subvolume(&self, path: &Path) -> Result<PathBuf, String> {
        let piece = self.holder(path)?;
        if piece.subvolume != path || !piece.inner.as_os_str().is_empty() {
            return Err(format!("{} is not a subvolume", path.display()));
        }
        Ok(self.btrfs_mount(path)?.target.clone())
    }

    /// The mount points of every mounted Btrfs.
    #[must_use]
    pub fn btrfs_targets(&self) -> Vec<PathBuf> {
        self.mounts
            .iter()
            .filter(|m| m.fstype == "btrfs" && !is_snapshot(&m.target))
            .map(|m| m.target.clone())
            .collect()
    }

    /// The folder for snapshots of `subvolume`: on the same file system.
    pub(crate) fn folder(&self, subvolume: &Path, name: &str) -> Result<PathBuf, String> {
        let target = &self.btrfs_mount(subvolume)?.target;
        let relative = target.strip_prefix("/").unwrap_or(target);
        Ok(join(&self.base, relative).join(name))
    }
}

fn join(base: &Path, rest: &Path) -> PathBuf {
    if rest.as_os_str().is_empty() {
        base.to_path_buf()
    } else {
        base.join(rest)
    }
}

/// Snapshots are no data.
pub(crate) fn is_snapshot(path: &Path) -> bool {
    path.components().any(|c| {
        let name = c.as_os_str();
        name == FOLDER
            || name == KEPT
            || name == crate::dailysnap::FOLDER
            || name == crate::systemdisk::copy::FOLDER
            || name == crate::systemdisk::copy::SOURCE
    })
}

/// Outer paths first: a bind over an outer one would hide the inner ones.
pub fn sort(pieces: &mut [Piece]) {
    pieces.sort_by_key(|p| (p.at.components().count(), p.at.clone()));
}

/// The snapshots of one group, and what has to be bound where.
#[derive(Debug, Default)]
pub struct View {
    taken: Vec<PathBuf>,
    /// The subvolume each of `taken` shows.
    sources: Vec<PathBuf>,
    /// Source in a snapshot, target in the original tree.
    pub binds: Vec<(PathBuf, PathBuf)>,
}

impl View {
    /// Snapshots every subvolume of `pieces`, read-only.
    ///
    /// # Errors
    /// One of them failed; the others are removed again.
    pub fn take(layout: &Layout<'_>, pieces: &[Piece], name: &str) -> Result<Self, String> {
        Self::take_in(layout, pieces, name, FOLDER)
    }

    /// [`Self::take`] into the folder `folder` of each file system.
    ///
    /// # Errors
    /// One of them failed; the others are removed again.
    pub fn take_in(
        layout: &Layout<'_>,
        pieces: &[Piece],
        name: &str,
        folder: &str,
    ) -> Result<Self, String> {
        let mut view = Self::default();
        let mut done: Vec<(&Path, PathBuf)> = Vec::new();
        for piece in pieces {
            let snapshot = if let Some((_, at)) = done.iter().find(|(s, _)| *s == piece.subvolume) {
                at.clone()
            } else {
                let name = format!("{name}-{}", done.len());
                match view.snapshot(layout, &piece.subvolume, folder, &name) {
                    Ok(at) => {
                        done.push((&piece.subvolume, at.clone()));
                        at
                    }
                    Err(reason) => {
                        view.drop_all(layout.runner);
                        return Err(reason);
                    }
                }
            };
            view.binds
                .push((join(&snapshot, &piece.inner), piece.at.clone()));
        }
        Ok(view)
    }

    fn snapshot(
        &mut self,
        layout: &Layout<'_>,
        subvolume: &Path,
        folder: &str,
        name: &str,
    ) -> Result<PathBuf, String> {
        let folder = layout.folder(subvolume, folder)?;
        crate::fsutil::create_private_dir(&folder).map_err(|e| e.message().to_owned())?;
        let at = folder.join(name);
        let (from, to) = (subvolume.display().to_string(), at.display().to_string());
        run(
            layout.runner,
            "btrfs",
            &["subvolume", "snapshot", "-r", &from, &to],
        )?;
        self.taken.push(at.clone());
        self.sources.push(subvolume.to_path_buf());
        Ok(at)
    }

    /// The snapshot subvolumes.
    #[must_use]
    pub fn taken(&self) -> &[PathBuf] {
        &self.taken
    }

    /// Each subvolume with its snapshot.
    pub fn pairs(&self) -> impl Iterator<Item = (&Path, &Path)> {
        self.sources
            .iter()
            .zip(&self.taken)
            .map(|(from, at)| (from.as_path(), at.as_path()))
    }

    /// Removes the snapshots; what cannot be removed is named.
    pub fn drop_all(&mut self, runner: &dyn Runner) -> Vec<String> {
        self.binds.clear();
        self.sources.clear();
        self.taken
            .drain(..)
            .filter_map(|at| {
                let shown = at.display().to_string();
                run(runner, "btrfs", &["subvolume", "delete", &shown]).err()
            })
            .collect()
    }
}

/// Removes the snapshots that an interrupted run left behind.
#[must_use]
pub fn sweep(layout: &Layout<'_>) -> Vec<String> {
    let mut left = View::default();
    for mount in layout.mounts.iter().filter(|m| m.fstype == "btrfs") {
        let folder = layout.folder(&mount.target, FOLDER);
        let found = std::fs::read_dir(folder.unwrap_or_default());
        for entry in found.into_iter().flatten().flatten() {
            if !left.taken.contains(&entry.path()) {
                left.taken.push(entry.path());
            }
        }
    }
    left.drop_all(layout.runner)
}

/// Outer targets first, like [`sort`].
pub fn sort_binds(binds: &mut [(PathBuf, PathBuf)]) {
    binds.sort_by_key(|(_, at)| (at.components().count(), at.clone()));
}

/// The script between `unshare` and the program: binds, changes into the
/// folder, runs. Every value is an argument, none is part of the text.
///
/// Borg's own cache and configuration stay the live ones: with `/root` among
/// the targets a snapshot would lie over them, read-only, and `borg create`
/// failed to lock its cache.
const SCRIPT: &str = r#"set -e
own() { n=0; h=${HOME:-/root}; for d in "$h/.cache/borg" "$h/.config/borg"; do n=$((n+1)); if [ -d "$d" ]; then "$1" "$d" /run/axiom-keep/$n; fi; done; }
save() { mkdir -p "$2"; mount --bind "$1" "$2"; }
back() { if mountpoint -q "$2"; then mount --bind "$2" "$1"; fi; }
own save
while [ "$1" != -- ]; do mount --bind "$1" "$2"; shift 2; done; shift
own back
cd "$1"; shift; exec "$@""#;

/// The arguments of `unshare` that run `program` with these binds, inside
/// `folder`.
#[must_use]
pub fn wrapped(
    binds: &[(PathBuf, PathBuf)],
    folder: &Path,
    program: &str,
    args: &[&str],
) -> Vec<String> {
    let mut out: Vec<String> = [
        "--mount",
        "--propagation",
        "private",
        "--",
        "sh",
        "-c",
        SCRIPT,
        "sh",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    for (from, to) in binds {
        out.push(from.display().to_string());
        out.push(to.display().to_string());
    }
    out.push("--".to_owned());
    out.push(folder.display().to_string());
    out.push(program.to_owned());
    out.extend(args.iter().map(|a| (*a).to_owned()));
    out
}

#[cfg(test)]
mod tests;
