//! The snapshots a backup reads from.

use super::{
    Backup, Group, MaintenanceLock, Path, PathBuf, System, group_parts, outermost, snapshot,
};

impl Backup<'_> {
    /// Snapshots an interrupted run left behind.
    pub(super) fn sweep_snapshots(&self) {
        if let Ok(layout) = snapshot::Layout::read(self.env.runner, self.env.paths.root()) {
            for reason in snapshot::sweep(&layout) {
                self.env.logger.warn(&reason);
            }
        }
    }

    pub(super) fn remove_snapshots(&self, view: &mut snapshot::View) {
        for reason in view.drop_all(self.env.runner) {
            self.env.logger.warn(&reason);
        }
    }

    /// The snapshots of a stopped group; `None`: Borg reads it as it stands.
    pub(super) fn snapshot_group(&self, group: &Group, n: usize) -> Option<snapshot::View> {
        let taken =
            snapshot::Layout::read(self.env.runner, self.env.paths.root()).and_then(|layout| {
                let parts = group_parts(&layout, group)?;
                // The snapshots of all groups exist side by side.
                snapshot::View::take(&layout, &parts.pieces, &format!("{}-{n}", self.run_id()))
            });
        match taken {
            Ok(view) => Some(view),
            Err(reason) => {
                self.env.logger.info(&format!(
                    "No snapshot, the services stand meanwhile: {reason}."
                ));
                None
            }
        }
    }

    /// V-470: what Borg is about to read stays as the snapshots of the day.
    pub(super) fn keep_daily_snapshots<'v>(&self, views: impl Iterator<Item = &'v snapshot::View>) {
        let taken: Vec<(PathBuf, PathBuf)> = views
            .flat_map(snapshot::View::pairs)
            .map(|(from, at)| (from.to_path_buf(), at.to_path_buf()))
            .collect();
        let env = self.env;
        let complete = crate::dailysnap::Snapshots {
            runner: env.runner,
            root: env.paths.root(),
            zone: &env.zone,
            now: env.now,
            say: &|text| env.logger.info(text),
        }
        .keep(
            &taken,
            &self.settings.daily_paths,
            // V-741: nothing expires while no backup has confirmed it.
            if env.paths.backup_unconfirmed_file().exists() {
                36_500
            } else {
                self.settings.daily_nights
            },
        );
        if !complete {
            env.logger
                .warn("Not every daily snapshot of the data is there; the log says which.");
        }
    }

    /// The system disk on `@` (V-096): the system snapshots stay on that
    /// disk, so the night's archive is the copy elsewhere. Taken while the
    /// services stand, so it holds what they keep there as they left it.
    pub(super) fn snapshot_system(&self) -> (i32, Option<System>) {
        if self.services_layout().is_none() {
            return (0, None);
        }
        let taken =
            snapshot::Layout::read(self.env.runner, self.env.paths.root()).and_then(|layout| {
                let pieces = layout.system()?;
                let view =
                    snapshot::View::take(&layout, &pieces, &format!("{}-system", self.run_id()))?;
                let outside = self
                    .lists
                    .paths()
                    .iter()
                    .flat_map(|path| layout.outside(&pieces, Path::new(path)))
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>();
                Ok(System {
                    view,
                    outside: outermost(&outside),
                })
            });
        match taken {
            Ok(system) => (0, Some(system)),
            Err(reason) => {
                self.incident(&format!(
                    "The system was not saved: no snapshot of / ({reason}). A swap file in / prevents it; give it a subvolume of its own."
                ));
                (1, None)
            }
        }
    }

    /// V-460: before Borg, so that the way back is there if it fails.
    pub(super) fn keep_way_back(&self, snapshot: &Path, proof: &MaintenanceLock) {
        let Some(root) = self.services_layout().filter(|_| self.settings.way_back) else {
            return;
        };
        if let Err(error) =
            crate::systemsnap::keep(self.env, &root, snapshot, proof, self.settings.daily_nights)
        {
            self.env.logger.warn(&format!(
                "The snapshot of / was not kept as the way back: {}",
                crate::error::sentence(error.message())
            ));
        }
    }

    pub(super) fn services_layout(&self) -> Option<crate::btrfs::Root> {
        crate::btrfs::root_layout(self.env.runner)
    }
}
