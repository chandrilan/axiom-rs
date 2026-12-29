//! The `key=value` state files (V-254): one way to read them.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// The text of a state file; `None` if it is missing, unreadable or not a
/// regular file (a symlink is never followed).
#[must_use]
pub fn read(path: &Path) -> Option<String> {
    fs::symlink_metadata(path)
        .ok()?
        .file_type()
        .is_file()
        .then(|| fs::read_to_string(path).ok())
        .flatten()
}

/// The value of `key` in the state file `path` (see [`read`]).
#[must_use]
pub fn value(path: &Path, key: &str) -> Option<String> {
    field(&read(path)?, key).map(str::to_owned)
}

/// The value of `key` in `path` as a plain number (see [`number`]).
#[must_use]
pub fn epoch(path: &Path, key: &str) -> Option<i64> {
    number(&read(path)?, key)
}

/// Every line that has a `=`, as `(key, value)`.
pub fn pairs(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter_map(|line| line.split_once('='))
}

/// The value of the first line of `key`.
#[must_use]
pub fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
}

/// The value of `key` if it is a plain number of at most 12 digits (an epoch
/// time, a counter).
#[must_use]
pub fn number(text: &str, key: &str) -> Option<i64> {
    digits(field(text, key)?)
}

/// `value` if it is a plain number of at most 12 digits.
#[must_use]
pub fn digits(value: &str) -> Option<i64> {
    (!value.is_empty() && value.len() <= 12 && value.bytes().all(|b| b.is_ascii_digit()))
        .then(|| value.parse().ok())
        .flatten()
}

/// Why a file that must be exact does not hold up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flaw {
    /// A line without `=`.
    Malformed,
    /// An unknown or repeated key.
    Field,
}

/// All fields of a file that serves as proof: every line is `key=value`, each
/// key is one of `known` and stands once.
///
/// # Errors
/// The first [`Flaw`].
pub fn strict<'a>(text: &'a str, known: &[&str]) -> Result<BTreeMap<&'a str, &'a str>, Flaw> {
    let mut fields = BTreeMap::new();
    for line in text.lines() {
        let (key, value) = line.split_once('=').ok_or(Flaw::Malformed)?;
        if !known.contains(&key) || fields.insert(key, value).is_some() {
            return Err(Flaw::Field);
        }
    }
    Ok(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_and_number_take_the_exact_key_only() {
        let text = "stamped=1\nstamp=12\nempty=\nneg=-1\n";
        assert_eq!(field(text, "stamp"), Some("12"));
        assert_eq!(number(text, "stamp"), Some(12));
        assert_eq!(field(text, "empty"), Some(""));
        assert_eq!(number(text, "empty"), None);
        assert_eq!(number(text, "neg"), None);
        assert_eq!(field(text, "missing"), None);
    }

    #[test]
    fn strict_refuses_junk_unknown_and_repeated_keys() {
        assert_eq!(strict("a=1\nb=\n", &["a", "b"]).unwrap().len(), 2);
        assert_eq!(strict("a=1\njunk\n", &["a"]), Err(Flaw::Malformed));
        assert_eq!(strict("c=1\n", &["a"]), Err(Flaw::Field));
        assert_eq!(strict("a=1\na=2\n", &["a"]), Err(Flaw::Field));
    }

    #[test]
    fn a_link_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("state");
        fs::write(&file, "a=1\n").unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert_eq!(read(&file).as_deref(), Some("a=1\n"));
        assert_eq!(read(&link), None);
    }
}
