//! Small filesystem helpers: atomic writes and private-directory checks.

use crate::error::{Error, Result};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

/// Replaces `path` atomically with `data` (temporary file in the same
/// directory, flushed to disk, then renamed). The file ends up with `mode`.
///
/// # Errors
/// Fails if the directory is not writable or the data cannot be flushed.
pub fn write_atomic(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| Error::failure(format!("{} has no parent directory", path.display())))?;
    let name = path
        .file_name()
        .ok_or_else(|| Error::failure(format!("{} has no file name", path.display())))?
        .to_string_lossy();
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let result = (|| -> std::io::Result<()> {
        // A leftover of an earlier run is removed; the new file must be
        // created by this call (never an existing file or a symbolic link).
        let _ = fs::remove_file(&tmp);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp)?;
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        file.write_all(data)?;
        file.sync_all()?;
        fs::rename(&tmp, path)?;
        File::open(dir)?.sync_all()
    })();
    if let Err(err) = result {
        let _ = fs::remove_file(&tmp);
        return Err(Error::failure(format!(
            "cannot write {}: {err}",
            path.display()
        )));
    }
    Ok(())
}

/// Creates `dir` (and parents) with mode 0700 if it does not exist yet.
///
/// # Errors
/// Fails if the directory cannot be created.
pub fn create_private_dir(dir: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|err| Error::failure(format!("cannot create {}: {err}", dir.display())))
}

/// Which owner a private path must have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerCheck {
    /// Owner must be root (production).
    Root,
    /// Owner is not checked (tests, unprivileged dry runs).
    Ignore,
}

/// Checks that `path` is a real file or directory (no symlink), has no
/// access for group or others, and has the expected owner.
///
/// # Errors
/// Returns a configuration error (exit 3) describing the first violation.
pub fn check_private(path: &Path, owner: OwnerCheck) -> Result<()> {
    let meta = fs::symlink_metadata(path)
        .map_err(|err| Error::config(format!("cannot inspect {}: {err}", path.display())))?;
    if meta.file_type().is_symlink() {
        return Err(Error::config(format!(
            "{} must not be a symbolic link",
            path.display()
        )));
    }
    if owner == OwnerCheck::Root && meta.uid() != 0 {
        return Err(Error::config(format!(
            "{} must be owned by root",
            path.display()
        )));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(Error::config(format!(
            "{} must not be accessible by group or others",
            path.display()
        )));
    }
    Ok(())
}

/// Like [`check_private`], but group/others may read and traverse; only
/// write access for them is an error (used for `/etc/axiom` itself).
///
/// # Errors
/// Returns a configuration error (exit 3) describing the first violation.
pub fn check_not_writable_by_others(path: &Path, owner: OwnerCheck) -> Result<()> {
    let meta = fs::symlink_metadata(path)
        .map_err(|err| Error::config(format!("cannot inspect {}: {err}", path.display())))?;
    if meta.file_type().is_symlink() {
        return Err(Error::config(format!(
            "{} must not be a symbolic link",
            path.display()
        )));
    }
    if owner == OwnerCheck::Root && meta.uid() != 0 {
        return Err(Error::config(format!(
            "{} must be owned by root",
            path.display()
        )));
    }
    if meta.mode() & 0o022 != 0 {
        return Err(Error::config(format!(
            "{} must not be writable by group or others",
            path.display()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_replaces_content_and_sets_the_mode() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("state");
        write_atomic(&file, b"one", 0o600).unwrap();
        write_atomic(&file, b"two", 0o600).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"two");
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
        let leftovers: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(leftovers.len(), 1, "no temporary file may remain");
    }

    #[test]
    fn private_check_rejects_group_access_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        write_atomic(&file, b"x", 0o600).unwrap();
        check_private(&file, OwnerCheck::Ignore).unwrap();

        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(check_private(&file, OwnerCheck::Ignore).is_err());

        let link = dir.path().join("l");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        let err = check_private(&link, OwnerCheck::Ignore).unwrap_err();
        assert!(err.message().contains("symbolic link"));
    }

    #[test]
    fn world_readable_is_fine_for_directories_but_not_world_writable() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        check_not_writable_by_others(dir.path(), OwnerCheck::Ignore).unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o775)).unwrap();
        assert!(check_not_writable_by_others(dir.path(), OwnerCheck::Ignore).is_err());
    }

    #[test]
    fn private_dirs_are_created_with_mode_0700() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("a/b");
        create_private_dir(&sub).unwrap();
        assert_eq!(fs::metadata(&sub).unwrap().mode() & 0o777, 0o700);
    }
}
