//! Btrfs snapshots for the backup (V-096): the services stop only for the
//! moment of the snapshot, and Borg reads it afterwards, in a mount namespace
//! of its own where the snapshot lies over the original path. So an archive
//! holds the same paths as before.
//!
//! A snapshot does not reach into another subvolume or file system below it.
//! Whatever cannot be shown completely is refused here, and the backup then
//! reads it the old way, while the services stand.

use crate::exec::{Command, Runner};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The folder for the snapshots, at the top of each mounted subvolume.
pub const FOLDER: &str = ".axiom-snapshot";
const LIMIT: Duration = Duration::from_mins(5);

/// Folders of the system that the system archive leaves out.
pub const SYSTEM_EXCLUDES: [&str; 8] = [
    "var/log",
    "var/cache",
    "var/tmp",
    "tmp",
    "var/lib/docker",
    "var/lib/containerd",
    "var/lib/apt/lists",
    "swapfile",
];

#[derive(Clone, Debug)]
struct Mount {
    target: PathBuf,
    fstype: String,
    uuid: String,
    /// The path of what is mounted inside its file system, without `/`.
    root: PathBuf,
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

    /// Everything that has to be bound so that `path` is seen as a whole.
    ///
    /// # Errors
    /// Why a snapshot cannot show it: not Btrfs, or another file system below.
    pub fn pieces(&self, path: &Path) -> Result<Vec<Piece>, String> {
        let mut pieces = vec![self.holder(path)?];
        let mut dirs = vec![path.to_path_buf()];
        for mount in &self.mounts {
            if mount.target != path && mount.target.starts_with(path) {
                if mount.fstype != "btrfs" {
                    return Err(format!(
                        "another file system is mounted below {}: {}",
                        path.display(),
                        mount.target.display()
                    ));
                }
                pieces.push(self.holder(&mount.target)?);
                dirs.push(mount.target.clone());
            }
        }
        for dir in dirs {
            for at in self.nested(&dir)? {
                if !self.mounts.iter().any(|m| m.target == at) && !pieces.iter().any(|p| p.at == at)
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

    /// The system: the subvolume of `/` and every other part of the same
    /// file system, without what [`SYSTEM_EXCLUDES`] leaves out anyway.
    ///
    /// # Errors
    /// `/` is not a Btrfs, or it cannot be listed.
    pub fn system(&self) -> Result<Vec<Piece>, String> {
        let top = Path::new("/");
        let uuid = self.btrfs_mount(top)?.uuid.clone();
        let left_out = |at: &Path| {
            SYSTEM_EXCLUDES
                .iter()
                .any(|e| at.starts_with(join(top, Path::new(e))))
                || is_snapshot(at)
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

    /// The folder for snapshots of `subvolume`: on the same file system.
    fn folder(&self, subvolume: &Path) -> Result<PathBuf, String> {
        let target = &self.btrfs_mount(subvolume)?.target;
        let relative = target.strip_prefix("/").unwrap_or(target);
        Ok(join(&self.base, relative).join(FOLDER))
    }
}

fn join(base: &Path, rest: &Path) -> PathBuf {
    if rest.as_os_str().is_empty() {
        base.to_path_buf()
    } else {
        base.join(rest)
    }
}

/// Snapshots of AXIOM and of Timeshift are no data.
fn is_snapshot(path: &Path) -> bool {
    path.components().any(|c| {
        let name = c.as_os_str();
        name == FOLDER || name == "timeshift-btrfs"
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
    /// Source in a snapshot, target in the original tree.
    pub binds: Vec<(PathBuf, PathBuf)>,
}

impl View {
    /// Snapshots every subvolume of `pieces`, read-only.
    ///
    /// # Errors
    /// One of them failed; the others are removed again.
    pub fn take(layout: &Layout<'_>, pieces: &[Piece], name: &str) -> Result<Self, String> {
        let mut view = Self::default();
        let mut done: Vec<(&Path, PathBuf)> = Vec::new();
        for piece in pieces {
            let snapshot = if let Some((_, at)) = done.iter().find(|(s, _)| *s == piece.subvolume) {
                at.clone()
            } else {
                match view.snapshot(layout, &piece.subvolume, &format!("{name}-{}", done.len())) {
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
        name: &str,
    ) -> Result<PathBuf, String> {
        let folder = layout.folder(subvolume)?;
        crate::fsutil::create_private_dir(&folder).map_err(|e| e.message().to_owned())?;
        let at = folder.join(name);
        let (from, to) = (subvolume.display().to_string(), at.display().to_string());
        run(
            layout.runner,
            "btrfs",
            &["subvolume", "snapshot", "-r", &from, &to],
        )?;
        self.taken.push(at.clone());
        Ok(at)
    }

    /// Removes the snapshots; what cannot be removed is named.
    pub fn drop_all(&mut self, runner: &dyn Runner) -> Vec<String> {
        self.binds.clear();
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
        let folder = layout.folder(&mount.target);
        let found = std::fs::read_dir(folder.unwrap_or_default());
        for entry in found.into_iter().flatten().flatten() {
            if !left.taken.contains(&entry.path()) {
                left.taken.push(entry.path());
            }
        }
    }
    left.drop_all(layout.runner)
}

/// The script between `unshare` and the program: binds, changes into the
/// folder, runs. Every value is an argument, none is part of the text.
const SCRIPT: &str = r#"set -e; while [ "$1" != -- ]; do mount --bind "$1" "$2"; shift 2; done; shift; cd "$1"; shift; exec "$@""#;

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
