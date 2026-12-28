//! Nextcloud AIO in AXIOM's own backup (V-411): stop and snapshot in the one
//! standstill of the night (V-503), update and start, then Borg reads the
//! snapshot. The archive has the name and the layout of AIO's own, so that
//! AIO's interface restores it.

use super::{Backup, Created, INFO_LIMIT, REPOSITORY_ID, RunFailure, SYNC_LIMIT};
use crate::aio::control::own::{self, ROOT};
use crate::aio::control::{Control, Held};
use crate::aio::kept;
use crate::error::{Error, Result};
use crate::fsutil;
use crate::lock::{Locks, MaintenanceLock, Mode};
use crate::notify::{Level, Why};
use crate::snapshot;
use std::path::{Path, PathBuf};

/// The series name of AIO's archive.
const SERIES: &str = crate::aio::control::PROJECT;

/// What became of AIO in this run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// AIO was stopped, so its containers may be new ones.
    pub touched: bool,
    /// Its archive was made.
    pub archived: bool,
    /// Stopped by this run and not confirmed running again.
    pub stopped: bool,
    /// What went wrong, for the end of the run.
    pub failure: Option<String>,
}

/// Where Borg finds each part: `(source on the host, place in the view)`.
type Binds = Vec<(PathBuf, PathBuf)>;

/// AIO stopped and not yet saved (V-503): the services stop beside it, and
/// its snapshot is taken in the same standstill.
pub(super) struct Halted {
    sources: Vec<(&'static str, PathBuf)>,
    folder: PathBuf,
    /// Its snapshot; without one Borg reads AIO while it stands.
    pub(super) view: Option<snapshot::View>,
    binds: Binds,
}

/// The binds that show the parts of `sources` below `view/`[`ROOT`], from the
/// snapshots and copies in `taken` or, without them, live with every mount
/// below.
fn place(
    sources: &[(&str, PathBuf)],
    view: &Path,
    taken: Option<&[(PathBuf, PathBuf)]>,
    below: &dyn Fn(&Path) -> Vec<PathBuf>,
) -> Binds {
    let mut binds = Vec::new();
    for (name, source) in sources {
        let target = view.join(ROOT).join(name);
        let here = |at: &Path| {
            at.strip_prefix(source).ok().map(|rest| {
                if rest.as_os_str().is_empty() {
                    target.clone()
                } else {
                    target.join(rest)
                }
            })
        };
        match taken {
            Some(taken) => binds.extend(
                taken
                    .iter()
                    .filter_map(|(from, at)| Some((from.clone(), here(at)?))),
            ),
            None => binds.extend(
                std::iter::once(source.clone())
                    .chain(below(source))
                    .filter_map(|at| Some((at.clone(), here(&at)?))),
            ),
        }
    }
    snapshot::sort_binds(&mut binds);
    binds
}

impl<'a> Backup<'a> {
    fn control(&self) -> Control<'a> {
        Control::new(self.env, &self.settings.hostname, self.sleep, self.clock)
    }

    /// What became of AIO.
    #[must_use]
    pub fn aio_outcome(&self) -> &Outcome {
        &self.aio
    }

    /// One failure of the AIO part: incident, alert, remembered for the end.
    fn aio_failed(&mut self, reason: &str) {
        let reason = format!("Nextcloud AIO: {}.", reason.trim_end_matches('.'));
        self.incident(&reason);
        self.env.notify.notify(
            Level::Alert(Why::DataAtRisk),
            "Nextcloud AIO backup failed",
            &reason,
            None,
        );
        self.aio.failure.get_or_insert(reason);
    }

    /// The end of a run whose AIO part failed.
    pub(super) fn aio_verdict(&self) -> std::result::Result<(), RunFailure> {
        match &self.aio.failure {
            Some(reason) => Err(self.fail(Error::failure(reason.clone()))),
            None => Ok(()),
        }
    }

    fn start_aio(&mut self, held: &MaintenanceLock) {
        // A stop that failed may have left AIO running; nothing to start.
        if self.control().is_running() {
            self.aio.stopped = false;
            return;
        }
        match self.control().start(held) {
            Ok(_) => self.aio.stopped = false,
            Err(reason) => self.aio_failed(&format!("it could not be started again ({reason})")),
        }
    }

    /// The exit hook: AIO must not stay stopped.
    pub(super) fn start_left_aio(&mut self, proof: &MaintenanceLock) {
        if !self.aio.stopped {
            return;
        }
        self.start_aio(proof);
        if !self.aio.stopped && !self.services.stopped() {
            self.safe.set(true);
        }
    }

    /// Update and start in one go. After an error AIO is started and the
    /// update tried once more (operator 2026-12-26).
    fn update_aio(&mut self, held: Held<'_>) {
        self.phase("aio-update");
        let control = self.control();
        let mut result = control.update_and_start(held.maintenance());
        if let Err(first) = &result {
            self.env.logger.warn(&format!(
                "The AIO update failed ({first}); starting AIO and trying once more."
            ));
            if let Err(reason) = control.start(held.maintenance()) {
                self.env.logger.warn(&reason);
            }
            result = control.update_and_start(held.maintenance());
        }
        match result {
            Ok(()) => {
                self.aio.stopped = false;
                control.moved("start");
            }
            Err(reason) => {
                // Running or not: the verdict names the failed update.
                self.aio.stopped = !control.is_running();
                if self.aio.stopped {
                    self.start_aio(held.maintenance());
                }
                self.aio_failed(&format!("the update failed ({reason})"));
            }
        }
    }

    /// The snapshots of the sources, or why Borg reads them live. They are
    /// kept and recorded at once, so that a failure, also a power cut, leaves
    /// them; the next archive releases them (V-450). After an unclean stop
    /// (`clean` false) nothing is copied: only Btrfs gives such a snapshot.
    fn snapshot_aio(
        &self,
        sources: &[(&str, PathBuf)],
        clean: bool,
    ) -> std::result::Result<snapshot::View, String> {
        let layout = snapshot::Layout::read(self.env.runner, self.env.paths.root())?;
        let mut parts = snapshot::Parts::default();
        for (_, path) in sources {
            let found = layout.parts(path)?;
            parts.pieces.extend(found.pieces);
        }
        snapshot::sort(&mut parts.pieces);
        // The time in the name: these outlive their run.
        let name = format!("{}-{}", self.run_stamp, self.run_id());
        let view = snapshot::View::take_in(&layout, &parts.pieces, &name, snapshot::KEPT)?;
        kept::keep(self.env, &view, (self.clock)(), clean);
        Ok(view)
    }

    /// The folder Borg runs in, with an empty directory per part. Its path
    /// never changes, so that Borg knows the files again.
    fn aio_view(&self, sources: &[(&str, PathBuf)]) -> Result<PathBuf> {
        let view = self.env.paths.run_dir().join("aio-view");
        fsutil::create_private_dir(&view)?;
        fsutil::create_private_dir(&view.join(ROOT))?;
        for (name, _) in sources {
            fsutil::create_private_dir(&view.join(ROOT).join(name))?;
        }
        Ok(view)
    }

    /// Stops AIO cleanly; `None`: not to be saved. What failed is in
    /// [`Self::aio_outcome`], the services are saved anyway.
    pub(super) fn aio_halt(&mut self, held: Held<'_>) -> Option<Halted> {
        self.phase("aio-preflight");
        let control = self.control();
        let found = control.own_preflight().and_then(|()| control.own_sources());
        let ready = found.and_then(|sources| {
            let view = self
                .aio_view(&sources)
                .map_err(|e| e.message().to_owned())?;
            Ok((sources, view))
        });
        let (sources, folder) = match ready {
            Ok(ready) => ready,
            Err(reason) => {
                self.aio_failed(&format!("not backed up, it was left alone: {reason}"));
                return None;
            }
        };
        control.pull_running_images();

        self.phase("aio-stop");
        let stopped_at = (self.clock)();
        self.aio.touched = true;
        self.aio.stopped = true;
        self.safe.set(false);
        let clean = control
            .stop(held)
            .and_then(|_| {
                control
                    .database_ended_cleanly()
                    .then_some(())
                    .ok_or_else(|| "the database did not end cleanly".to_owned())
            })
            .and_then(|()| own::clean_stop(&sources, stopped_at));
        if let Err(reason) = clean {
            // Before anything starts: the state as it stands (V-450).
            let kept = match self.snapshot_aio(&sources, false) {
                Ok(view) if !view.taken().is_empty() => {
                    "; a snapshot of it is kept, see 'axiom status'"
                }
                _ => "",
            };
            // Without an archive no update: AIO is only started again.
            self.start_aio(held.maintenance());
            self.aio_failed(&format!("not backed up: {reason}{kept}"));
            return None;
        }

        Some(Halted {
            sources,
            folder,
            view: None,
            binds: Vec::new(),
        })
    }

    /// The snapshot of the halted AIO, taken while everything stands.
    pub(super) fn aio_snapshot_halted(&self, aio: &mut Halted) {
        let taken = self.snapshot_aio(&aio.sources, true);
        let layout = snapshot::Layout::read(self.env.runner, self.env.paths.root()).ok();
        let below = |path: &Path| {
            layout
                .as_ref()
                .map(|l| l.mounts_below(path))
                .unwrap_or_default()
        };
        match taken {
            Ok(view) => {
                aio.binds = place(&aio.sources, &aio.folder, Some(&view.binds), &below);
                aio.view = Some(view);
            }
            Err(reason) => {
                self.env.logger.info(&format!(
                    "No snapshot, Nextcloud stands while Borg reads: {reason}."
                ));
                aio.binds = place(&aio.sources, &aio.folder, None, &below);
            }
        }
    }

    /// Starts AIO updated, if it has a snapshot, and lets Borg read it; without
    /// one AIO starts after Borg. Returns its archive.
    pub(super) fn aio_save(&mut self, held: Held<'_>, aio: Halted) -> Option<Created> {
        let Halted {
            sources,
            folder,
            mut view,
            binds,
        } = aio;
        if view.is_some() {
            self.update_aio(held);
        }
        let data = sources
            .iter()
            .find(|(name, _)| *name == own::DATA)
            .map(|(_, path)| path.clone())
            .unwrap_or_default();
        let mut excludes = own::excludes(&data);
        excludes.push("*/.axiom-system".to_owned());
        excludes.push("*/.axiom-kept".to_owned());
        let target = format!("{}-{SERIES}", self.run_stamp);
        self.view = Some((binds, folder));
        let (status, made) = self.create_archive(&target, SERIES, &excludes, &[ROOT.to_owned()]);
        self.view = None;
        // With copies or snapshots AIO is updated already.
        let snapshotted = view.as_ref().is_some_and(|v| !v.taken().is_empty());
        if view.take().is_none() {
            self.update_aio(held);
        }
        if status >= 2 {
            let kept = if snapshotted {
                "; the snapshot is kept, see 'axiom status'"
            } else {
                ""
            };
            self.aio_failed(&format!(
                "borg create failed with exit status {status}{kept}"
            ));
        } else {
            self.aio.archived = true;
        }
        made
    }

    /// AIO's freshness marker, once the archive is on the disk. A trial with
    /// the switch off writes none: nothing relies on it yet.
    pub(super) fn record_aio_success(&self) {
        if !self.aio.archived {
            return;
        }
        if self.settings.aio_own {
            self.control().record_or_warn();
        } else {
            kept::release(self.env);
        }
    }

    /// `axiom aio backup --own`: only AIO, by hand, for the trial and the
    /// test restore. Nothing is pruned.
    ///
    /// # Errors
    /// Why no archive was made or AIO is not confirmed running.
    pub fn run_aio_only(
        &mut self,
        proof: &MaintenanceLock,
        locks: &Locks,
    ) -> std::result::Result<(), RunFailure> {
        let early = |error: Error| RunFailure { error, safe: true };
        if !self.env.aio {
            return Err(early(Error::config(crate::aio::SWITCHED_OFF)));
        }
        self.check_hostname().map_err(early)?;
        self.check_repository().map_err(early)?;
        let Some(repository) = locks
            .repository(REPOSITORY_ID, Mode::Exclusive)
            .map_err(early)?
        else {
            return Err(early(Error::failure("The Borg repository is busy.")));
        };
        if !self.borg_words(INFO_LIMIT, &["info"]).success() {
            return Err(early(Error::failure(
                "The Borg repository failed its read-only access check; nothing was stopped.",
            )));
        }
        if let Some((_, reason)) = self.disk_full() {
            return Err(early(Error::failure(format!(
                "Backup not started: {reason}."
            ))));
        }
        let held = Held::new(proof, &repository).map_err(early)?;
        self.begin_marker(proof).map_err(early)?;
        self.run_stamp = jiff::Timestamp::from_second((self.clock)())
            .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
            .strftime("%Y%m%d_%H%M%S")
            .to_string();
        self.safe.set(true);
        self.sweep_snapshots();
        let made = self.aio_halt(held).and_then(|mut aio| {
            self.aio_snapshot_halted(&mut aio);
            self.aio_save(held, aio)
        });
        self.start_left_aio(proof);
        self.phase("sync");
        if self.sync(SYNC_LIMIT) != 0 {
            self.aio_failed("sync failed after the archive");
        } else {
            self.record_aio_success();
        }
        if !self.aio.stopped {
            self.safe.set(true);
        }
        self.finish_marker();
        if let Some(made) = made {
            self.env
                .logger
                .info(&format!("AIO archive made: {}", made.name));
        }
        self.aio_verdict()
    }
}
