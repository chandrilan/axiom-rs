//! The format number of the state directory (V-030).
//!
//! Inside one major version the state files, the history and the markers
//! only grow (new fields; unknown ones are ignored). Whoever changes a
//! format in a way an older program cannot read raises [`FORMAT`]. A binary
//! that finds a number it does not know refuses before it touches anything,
//! so a rollback to an older release never damages a newer state.

use crate::error::{Error, Result};
use crate::paths::Paths;
use std::fs;

/// The format this binary reads and writes.
pub const FORMAT: u32 = 1;

fn file(paths: &Paths) -> std::path::PathBuf {
    paths.state_dir().join("format")
}

/// Checks the number in the state directory and records [`FORMAT`] if the
/// directory has none yet or an older one. Without a state directory
/// nothing is written (a fresh machine: `axiom setup` creates it).
///
/// # Errors
/// The state was written by a newer AXIOM, or the number is unreadable.
pub fn ensure(paths: &Paths) -> Result<()> {
    let path = file(paths);
    let found = match fs::read_to_string(&path) {
        Ok(text) => Some(text.trim().parse::<u32>().map_err(|_| {
            Error::failure(format!(
                "{} does not hold a format number; nothing was changed.",
                path.display()
            ))
        })?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(Error::failure(format!(
                "Cannot read {}: {error}.",
                path.display()
            )));
        }
    };
    match found {
        Some(number) if number > FORMAT => Err(Error::failure(format!(
            "The state in {} was written by a newer AXIOM (format {number}; this program knows format {FORMAT}). Install the newer version; nothing was changed.",
            paths.state_dir().display()
        ))),
        Some(number) if number == FORMAT => Ok(()),
        _ => {
            if paths.state_dir().is_dir() {
                crate::fsutil::write_atomic(&path, format!("{FORMAT}\n").as_bytes(), 0o600)?;
            }
            Ok(())
        }
    }
}

/// Whether this binary may work with the state as it is now: no number yet,
/// or one it knows. After a newer version has run, it may not (V-409).
#[must_use]
pub fn readable(paths: &Paths) -> bool {
    match fs::read_to_string(file(paths)) {
        Ok(text) => text.trim().parse::<u32>().is_ok_and(|n| n <= FORMAT),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(dir.path());
        (dir, paths)
    }

    #[test]
    fn a_fresh_machine_without_a_state_directory_stays_untouched() {
        let (dir, paths) = paths();
        ensure(&paths).unwrap();
        assert!(!dir.path().join("var").exists());
    }

    #[test]
    fn a_newer_or_unreadable_number_is_not_readable() {
        let (_dir, paths) = paths();
        assert!(readable(&paths));
        fs::create_dir_all(paths.state_dir()).unwrap();
        for (text, expected) in [("1\n", true), ("2\n", false), ("x", false)] {
            fs::write(file(&paths), text).unwrap();
            assert_eq!(readable(&paths), expected, "{text:?}");
        }
    }

    #[test]
    fn the_number_is_recorded_once_and_accepted_afterwards() {
        let (_dir, paths) = paths();
        fs::create_dir_all(paths.state_dir()).unwrap();
        ensure(&paths).unwrap();
        assert_eq!(fs::read_to_string(file(&paths)).unwrap(), "1\n");
        ensure(&paths).unwrap();
    }

    #[test]
    fn a_newer_format_is_refused_and_left_alone() {
        let (_dir, paths) = paths();
        fs::create_dir_all(paths.state_dir()).unwrap();
        fs::write(file(&paths), "2\n").unwrap();
        let error = ensure(&paths).unwrap_err();
        assert!(error.message().contains("newer AXIOM (format 2"));
        assert_eq!(fs::read_to_string(file(&paths)).unwrap(), "2\n");
    }

    #[test]
    fn garbage_is_refused() {
        let (_dir, paths) = paths();
        fs::create_dir_all(paths.state_dir()).unwrap();
        fs::write(file(&paths), "x").unwrap();
        assert!(ensure(&paths).is_err());
    }
}
