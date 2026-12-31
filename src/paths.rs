//! All filesystem locations of AXIOM, relative to an injectable root.
//!
//! Production uses the real root `/`; tests use a temporary directory. This
//! replaces the `AXIOM_TEST_ROOT` mechanism of the Bash version.

use std::path::{Path, PathBuf};

/// Filesystem layout of one AXIOM installation.
#[derive(Clone, Debug)]
pub struct Paths {
    root: PathBuf,
    /// Relative to the root, as is `data`.
    backup: PathBuf,
    /// `None`: there is no separate data disk (`DATA_MOUNT = "off"`).
    data: Option<PathBuf>,
}

impl Paths {
    /// The real system layout.
    #[must_use]
    pub fn system() -> Self {
        Self::with_root("/")
    }

    /// A layout below `root` (tests, dry runs).
    #[must_use]
    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            backup: PathBuf::from("mnt/data-backup"),
            data: Some(PathBuf::from("mnt/data-raid")),
        }
    }

    /// The same layout with the mount points of `config.toml` (V-303). Read
    /// once at the start, so that every part of a run sees the same ones. A
    /// file or value that is not usable changes nothing here: loading the
    /// configuration reports it and stops the run.
    #[must_use]
    pub fn with_configured_mounts(mut self) -> Self {
        use crate::config::{self, Type};
        let text = std::fs::read_to_string(self.config_dir().join("config.toml"));
        let table = text
            .ok()
            .and_then(|text| text.parse::<toml::Table>().ok())
            .unwrap_or_default();
        let value = |key: &str, ty: Type| {
            table
                .get(key)
                .and_then(toml::Value::as_str)
                .filter(|v| !v.is_empty() && config::check_text(ty, v).is_ok())
        };
        if let Some(mount) = value("BACKUP_MOUNT", Type::Mount) {
            self.backup = PathBuf::from(mount.trim_start_matches('/'));
        }
        match value("DATA_MOUNT", Type::MountOrOff) {
            Some("off") => self.data = None,
            Some(mount) => self.data = Some(PathBuf::from(mount.trim_start_matches('/'))),
            None => {}
        }
        self
    }

    fn join(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    /// Local settings and secrets (`/etc/axiom`).
    #[must_use]
    pub fn config_dir(&self) -> PathBuf {
        self.join("etc/axiom")
    }

    /// The definition of the services (`/etc/axiom/services.toml`, V-134).
    #[must_use]
    pub fn services_file(&self) -> PathBuf {
        self.config_dir().join("services.toml")
    }

    /// One file per watched software (`/etc/axiom/versions.d`, V-093).
    #[must_use]
    pub fn versions_dir(&self) -> PathBuf {
        self.join("etc/axiom/versions.d")
    }

    /// The default folder of the operator's own scripts (V-268).
    #[must_use]
    pub fn scripts_dir(&self) -> PathBuf {
        self.join("opt/scripts")
    }

    /// Durable state (`/var/lib/axiom`).
    #[must_use]
    pub fn state_dir(&self) -> PathBuf {
        self.join("var/lib/axiom")
    }

    /// Kernel and process information (`/proc`).
    #[must_use]
    pub fn proc_dir(&self) -> PathBuf {
        self.join("proc")
    }

    /// Mount point of the backup disk.
    #[must_use]
    pub fn backup_mount(&self) -> PathBuf {
        self.root.join(&self.backup)
    }

    /// Mount point of the data disk (`DATA_MOUNT`), if there is one.
    #[must_use]
    pub fn data_mount(&self) -> Option<PathBuf> {
        self.data.as_ref().map(|data| self.root.join(data))
    }

    /// The file systems that must be mounted before anything touches data.
    #[must_use]
    pub fn required_mounts(&self) -> Vec<PathBuf> {
        self.data_mount()
            .into_iter()
            .chain([self.backup_mount()])
            .collect()
    }

    /// Cron drop-in directory (`/etc/cron.d`).
    #[must_use]
    pub fn cron_dir(&self) -> PathBuf {
        self.join("etc/cron.d")
    }

    /// Logs (`/var/log/axiom`).
    #[must_use]
    pub fn log_dir(&self) -> PathBuf {
        self.join("var/log/axiom")
    }

    /// Volatile data, gone after a reboot (`/run/axiom`).
    #[must_use]
    pub fn run_dir(&self) -> PathBuf {
        self.join("run/axiom")
    }

    /// Lock files (`/run/axiom/locks`).
    #[must_use]
    pub fn lock_dir(&self) -> PathBuf {
        self.run_dir().join("locks")
    }

    /// The main log file.
    #[must_use]
    pub fn log_file(&self) -> PathBuf {
        self.log_dir().join("axiom.log")
    }

    /// The services stopped for the backup (`backup-services`).
    #[must_use]
    pub fn backup_services_file(&self) -> PathBuf {
        self.state_dir().join("backup-services")
    }

    /// The freshness marker of the local backup (`last-successful-backup`).
    #[must_use]
    pub fn backup_success_file(&self) -> PathBuf {
        self.state_dir().join("last-successful-backup")
    }

    /// The archives of the last runs with their times (`last-backup-archives`).
    #[must_use]
    pub fn backup_archives_file(&self) -> PathBuf {
        self.state_dir().join("last-backup-archives")
    }

    /// The freshness marker of the AIO backup (`last-successful-aio-backup`).
    #[must_use]
    pub fn aio_success_file(&self) -> PathBuf {
        self.state_dir().join("last-successful-aio-backup")
    }

    /// The snapshots of AIO that wait for their archive (V-450).
    #[must_use]
    pub fn aio_kept_file(&self) -> PathBuf {
        self.state_dir().join("aio-kept-snapshots")
    }

    /// Old images kept by the last updates (`image-rollback.tsv`).
    #[must_use]
    pub fn image_rollback_file(&self) -> PathBuf {
        self.state_dir().join("image-rollback.tsv")
    }

    /// The images recorded before the pull of the container updates
    /// (`image-pending.tsv`); the restart after the backup reads it.
    #[must_use]
    pub fn image_pending_file(&self) -> PathBuf {
        self.state_dir().join("image-pending.tsv")
    }

    /// V-741: there while the last backup is not confirmed.
    #[must_use]
    pub fn backup_unconfirmed_file(&self) -> PathBuf {
        self.state_dir().join("backup-unconfirmed")
    }

    /// The day of the last Nextcloud app update that ended well
    /// (`apps-last-success`); the update is due again from the next weekday
    /// on until it has worked (V-213).
    #[must_use]
    pub fn apps_success_file(&self) -> PathBuf {
        self.state_dir().join("apps-last-success")
    }

    /// `/srv`, the parent of the offsite export directory.
    #[must_use]
    pub fn srv_dir(&self) -> PathBuf {
        self.join("srv")
    }

    /// The read-only export for the Pi (`/srv/axiom-offsite-export`).
    #[must_use]
    pub fn offsite_export_dir(&self) -> PathBuf {
        self.srv_dir().join("axiom-offsite-export")
    }

    /// When the Pi last pulled (`last-offsite-pull`).
    #[must_use]
    pub fn offsite_pull_file(&self) -> PathBuf {
        self.state_dir().join("last-offsite-pull")
    }

    /// The AXIOM version the Pi reported at its last pull (`pi-version`).
    #[must_use]
    pub fn pi_version_file(&self) -> PathBuf {
        self.state_dir().join("pi-version")
    }

    /// The marker of a planned reboot (`planned-reboot`).
    #[must_use]
    pub fn planned_reboot_file(&self) -> PathBuf {
        self.state_dir().join("planned-reboot")
    }

    /// `WordPress` versions of the last run (`wordpress-versions`).
    #[must_use]
    pub fn wordpress_versions_file(&self) -> PathBuf {
        self.state_dir().join("wordpress-versions")
    }

    /// What the last run saw of AIO: the Nextcloud version and the image of
    /// every AIO container (`aio-record`).
    #[must_use]
    pub fn aio_record_file(&self) -> PathBuf {
        self.state_dir().join("aio-record")
    }

    /// The run marker of an unfinished run.
    #[must_use]
    pub fn run_marker(&self) -> PathBuf {
        self.state_dir().join("active-run")
    }

    /// The `SQLite` history database.
    #[must_use]
    pub fn history_db(&self) -> PathBuf {
        self.state_dir().join("history.db")
    }

    /// Notifications that could not be delivered anywhere.
    #[must_use]
    pub fn undelivered_dir(&self) -> PathBuf {
        self.state_dir().join("undelivered")
    }

    /// Messages sent without Matrix, waiting for it.
    #[must_use]
    pub fn matrix_later_dir(&self) -> PathBuf {
        self.state_dir().join(crate::notify::MATRIX_LATER)
    }

    /// Open findings of the health checks.
    #[must_use]
    pub fn health_state(&self) -> PathBuf {
        self.state_dir().join("health-state.tsv")
    }

    /// Accepted SMART counter values per disk and attribute.
    #[must_use]
    pub fn smart_baseline(&self) -> PathBuf {
        self.state_dir().join("smart-baseline.tsv")
    }

    /// Epoch up to which the kernel log has been triaged.
    #[must_use]
    pub fn health_kernel_cursor(&self) -> PathBuf {
        self.state_dir().join("health-kernel-cursor")
    }

    /// Stable device names (`/dev/disk/by-id`).
    #[must_use]
    pub fn disk_by_id_dir(&self) -> PathBuf {
        self.join("dev/disk/by-id")
    }

    /// The installation root as given.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_layout_uses_the_documented_directories() {
        let paths = Paths::system();
        assert_eq!(paths.config_dir(), Path::new("/etc/axiom"));
        assert_eq!(paths.state_dir(), Path::new("/var/lib/axiom"));
        assert_eq!(paths.log_dir(), Path::new("/var/log/axiom"));
        assert_eq!(paths.run_dir(), Path::new("/run/axiom"));
        assert_eq!(paths.lock_dir(), Path::new("/run/axiom/locks"));
    }

    #[test]
    fn the_mount_points_come_from_the_configuration() {
        // V-303.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("etc/axiom")).unwrap();
        let read = |text: &str| {
            std::fs::write(root.join("etc/axiom/config.toml"), text).unwrap();
            let paths = Paths::with_root(root).with_configured_mounts();
            (paths.backup_mount(), paths.data_mount())
        };
        let default = (
            root.join("mnt/data-backup"),
            Some(root.join("mnt/data-raid")),
        );
        assert_eq!(read(""), default);
        assert_eq!(read("BACKUP_MOUNT = \"\"\nDATA_MOUNT = \"\""), default);
        // Not usable: `Config::load` stops such a run.
        for bad in ["= broken", "BACKUP_MOUNT = \"/\"\nDATA_MOUNT = \"../x\""] {
            assert_eq!(read(bad), default, "{bad}");
        }
        assert_eq!(
            read("BACKUP_MOUNT = \"/srv/backup\"\nDATA_MOUNT = \"/srv/data\""),
            (root.join("srv/backup"), Some(root.join("srv/data")))
        );
        assert_eq!(read("DATA_MOUNT = \"off\""), (default.0.clone(), None));
        let off = Paths::with_root(root).with_configured_mounts();
        assert_eq!(off.required_mounts(), [root.join("mnt/data-backup")]);
        // The layout itself stays as it was without a file.
        assert_eq!(
            Paths::system().backup_mount(),
            Path::new("/mnt/data-backup")
        );
    }

    #[test]
    fn a_custom_root_moves_everything() {
        let paths = Paths::with_root("/tmp/x");
        assert_eq!(paths.state_dir(), Path::new("/tmp/x/var/lib/axiom"));
        assert_eq!(
            paths.run_marker(),
            Path::new("/tmp/x/var/lib/axiom/active-run")
        );
    }
}
