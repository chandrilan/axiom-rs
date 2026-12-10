//! All filesystem locations of AXIOM, relative to an injectable root.
//!
//! Production uses the real root `/`; tests use a temporary directory. This
//! replaces the `AXIOM_TEST_ROOT` mechanism of the Bash version.

use std::path::{Path, PathBuf};

/// Filesystem layout of one AXIOM installation.
#[derive(Clone, Debug)]
pub struct Paths {
    root: PathBuf,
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
        Self { root: root.into() }
    }

    fn join(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    /// Local settings and secrets (`/etc/axiom`).
    #[must_use]
    pub fn config_dir(&self) -> PathBuf {
        self.join("etc/axiom")
    }

    /// Durable state (`/var/lib/axiom`).
    #[must_use]
    pub fn state_dir(&self) -> PathBuf {
        self.join("var/lib/axiom")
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
    fn a_custom_root_moves_everything() {
        let paths = Paths::with_root("/tmp/x");
        assert_eq!(paths.state_dir(), Path::new("/tmp/x/var/lib/axiom"));
        assert_eq!(
            paths.run_marker(),
            Path::new("/tmp/x/var/lib/axiom/active-run")
        );
    }
}
