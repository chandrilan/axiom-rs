//! `axiom restore` (V-104): a guided way to get files back from a Borg
//! repository. It only reads: the files land in a new directory that did not
//! exist, so nothing in use is overwritten. Meant for emergencies and as a
//! practice.

use crate::borgcheck::Settings;
use crate::error::{Error, Result};
use crate::exec::{Command, Runner, tail_lines};
use crate::fsutil;
use crate::lock::{Locks, Mode};
use std::io::Write;
use std::path::Path;
use std::time::Duration;

const REPOSITORIES: [&str; 2] = ["aio-borg", "manual-borg"];
const QUICK: Duration = Duration::from_mins(10);
const EXTRACT: Duration = Duration::from_hours(6);
/// How many archives `list` shows, how many files `files` shows.
const ARCHIVES: &str = "20";
const FILES_SHOWN: usize = 200;

/// What to do.
#[derive(Debug, PartialEq, Eq)]
pub enum Request<'a> {
    /// The newest archives of a repository.
    List,
    /// The files of an archive that contain a text.
    Files { archive: &'a str, filter: &'a str },
    /// Extract paths of an archive into a new directory.
    Get {
        archive: &'a str,
        paths: Vec<&'a str>,
        to: &'a Path,
    },
}

/// The words after `axiom restore`: `[--repo ID]` somewhere, then
/// `list`, `files ARCHIVE [TEXT]` or `get ARCHIVE PATH... --to DIR`.
///
/// # Errors
/// A usage error.
pub fn parse<'a>(words: &[&'a str]) -> Result<(&'a str, Request<'a>)> {
    let usage = || {
        Error::usage(
            "Usage: axiom restore list | files ARCHIVE [TEXT] | get ARCHIVE PATH... --to NEWDIR   (add --repo aio-borg|manual-borg; ARCHIVE may be 'latest')",
        )
    };
    let (mut repo, mut to, mut rest) = ("aio-borg", None, Vec::new());
    let mut it = words.iter().copied();
    while let Some(word) = it.next() {
        match word {
            "--repo" => repo = it.next().ok_or_else(usage)?,
            "--to" => to = Some(Path::new(it.next().ok_or_else(usage)?)),
            _ if word.starts_with("--") => return Err(usage()),
            _ => rest.push(word),
        }
    }
    if !REPOSITORIES.contains(&repo) {
        return Err(usage());
    }
    let request = match (rest.as_slice(), to) {
        (["list"], None) => Request::List,
        (["files", archive], None) => Request::Files {
            archive,
            filter: "",
        },
        (["files", archive, filter], None) => Request::Files { archive, filter },
        (["get", archive, paths @ ..], Some(to)) if !paths.is_empty() => Request::Get {
            archive,
            paths: paths.to_vec(),
            to,
        },
        _ => return Err(usage()),
    };
    Ok((repo, request))
}

/// A path inside an archive: relative, no `..`.
fn archive_path(text: &str) -> Option<&str> {
    let text = text.trim_start_matches('/');
    (!text.is_empty()
        && !text.chars().any(char::is_control)
        && !text.split('/').any(|part| part == ".."))
    .then_some(text)
}

/// An archive name as Borg prints it: no space tricks, no option form.
fn archive_name(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with('-')
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:+@-".contains(c))
}

/// Runs the request.
///
/// # Errors
/// The repository is in use or unknown, borg fails, or the target exists.
#[allow(clippy::too_many_lines)]
pub fn run(
    runner: &dyn Runner,
    settings: &Settings,
    locks: &Locks,
    repo: &str,
    request: &Request<'_>,
    out: &mut dyn Write,
) -> Result<()> {
    let borg = |timeout: Duration, args: &[&str]| {
        Command::new("borg", args, timeout)
            .env("BORG_REPO", settings.repository_for(repo).unwrap_or(""))
            .env("BORG_PASSPHRASE", settings.passphrase_for(repo))
    };
    let call = |command: &Command| -> Result<String> {
        let output = runner
            .run(command)
            .map_err(|e| Error::failure(format!("borg could not be started: {e}")))?;
        if output.success() {
            Ok(output.stdout)
        } else {
            Err(Error::failure(format!(
                "borg failed with exit status {}: {}",
                output.status_number(),
                tail_lines(&output.combined(), 5)
            )))
        }
    };
    let _lock = locks.repository(repo, Mode::Shared)?.ok_or_else(|| {
        Error::failure(format!(
            "The repository {repo} is in use (backup, check or offsite). Try again later."
        ))
    })?;
    let resolve = |archive: &str| -> Result<String> {
        if archive != "latest" {
            return archive_name(archive)
                .then(|| archive.to_owned())
                .ok_or_else(|| {
                    Error::usage("That is not an archive name ('axiom restore list').")
                });
        }
        let listed = call(&borg(QUICK, &["list", "--short", "--last", "1"]))?;
        listed
            .lines()
            .last()
            .map(str::trim)
            .filter(|name| archive_name(name))
            .map(str::to_owned)
            .ok_or_else(|| Error::failure(format!("{repo} has no archive.")))
    };
    match request {
        Request::List => {
            let listed = call(&borg(QUICK, &["list", "--short", "--last", ARCHIVES]))?;
            let _ = writeln!(
                out,
                "Newest archives of {repo} (the last one is the newest):"
            );
            let _ = write!(out, "{listed}");
            let _ = writeln!(
                out,
                "Next: axiom restore files ARCHIVE [TEXT]  (ARCHIVE may be 'latest')"
            );
        }
        Request::Files { archive, filter } => {
            let name = resolve(archive)?;
            let reference = format!("::{name}");
            let listed = call(&borg(
                QUICK * 3,
                &["list", "--format", "{path}{NL}", &reference],
            ))?;
            let found: Vec<&str> = listed.lines().filter(|l| l.contains(filter)).collect();
            for line in found.iter().take(FILES_SHOWN) {
                let _ = writeln!(out, "{line}");
            }
            let _ = writeln!(
                out,
                "{} of {} path(s) of {name} contain '{filter}'{}.",
                found.len().min(FILES_SHOWN),
                found.len(),
                if found.len() > FILES_SHOWN {
                    "; narrow the text to see the rest"
                } else {
                    ""
                }
            );
            let _ = writeln!(
                out,
                "Next: axiom restore get {name} PATH... --to NEWDIR   (a directory that does not exist yet)"
            );
        }
        Request::Get { archive, paths, to } => {
            if std::fs::symlink_metadata(to).is_ok() {
                return Err(Error::usage(format!(
                    "{} exists already; restore only writes into a new directory, nothing is overwritten.",
                    to.display()
                )));
            }
            if !to.is_absolute() {
                return Err(Error::usage("The target must be an absolute path."));
            }
            let wanted: Vec<&str> = paths
                .iter()
                .map(|p| {
                    archive_path(p).ok_or_else(|| {
                        Error::usage(format!("'{p}' is not a path inside an archive."))
                    })
                })
                .collect::<Result<_>>()?;
            let name = resolve(archive)?;
            let reference = format!("::{name}");
            fsutil::create_private_dir(to)?;
            let mut args = vec!["extract", reference.as_str()];
            args.extend(wanted.iter().copied());
            call(&borg(EXTRACT, &args).cwd(to))?;
            let _ = writeln!(
                out,
                "Restored {} path(s) of {name} from {repo} into {}. Nothing existing was overwritten; check the files, then copy what you need.",
                wanted.len(),
                to.display()
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aio::tests::answer;
    use crate::testing::Bench;

    fn settings(b: &Bench) -> Settings {
        Settings {
            aio_repository: "/r/aio".into(),
            repository: "/r/manual".into(),
            passphrase: "secret1".into(),
            aio_passphrase: None,
            restore_sample: false,
            backup_mount: b.paths.backup_mount(),
        }
    }

    fn go(b: &Bench, words: &[&str]) -> (crate::error::Result<()>, String) {
        let (repo, request) = match parse(words) {
            Ok(parsed) => parsed,
            Err(error) => return (Err(error), String::new()),
        };
        let locks = Locks::open(b.paths.lock_dir()).unwrap();
        let mut out = Vec::new();
        let result = run(
            b.runner.as_ref(),
            &settings(b),
            &locks,
            repo,
            &request,
            &mut out,
        );
        (result, String::from_utf8(out).unwrap())
    }

    #[test]
    fn the_words_are_parsed_and_wrong_ones_show_the_usage() {
        assert_eq!(parse(&["list"]).unwrap(), ("aio-borg", Request::List));
        let (repo, request) = parse(&[
            "get",
            "latest",
            "etc/hosts",
            "--to",
            "/x",
            "--repo",
            "manual-borg",
        ])
        .unwrap();
        assert_eq!(repo, "manual-borg");
        assert!(matches!(request, Request::Get { .. }));
        for bad in [
            &[][..],
            &["get", "a"],
            &["get", "a", "p"],
            &["list", "--to", "/x"],
            &["list", "--repo", "other"],
            &["list", "--what"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn list_and_files_read_the_repository() {
        let b = Bench::new();
        answer(&b.runner, "borg list --short --last 20", 0, "a1\na2\n");
        answer(&b.runner, "borg list --short --last 1", 0, "a1\na2\n");
        answer(
            &b.runner,
            "borg list --format {path}{NL} ::a2",
            0,
            "etc/hosts\netc/fstab\nvar/log/x\n",
        );
        let (result, out) = go(&b, &["list"]);
        result.unwrap();
        assert!(out.contains("a1\na2\n"), "{out}");
        let (result, out) = go(&b, &["files", "latest", "etc/"]);
        result.unwrap();
        assert!(out.contains("etc/hosts\netc/fstab\n"), "{out}");
        assert!(out.contains("2 of 2 path(s) of a2"), "{out}");
        assert!(!out.contains("var/log"));
    }

    #[test]
    fn get_writes_only_into_a_new_directory_and_only_for_clean_paths() {
        let b = Bench::new();
        answer(&b.runner, "borg extract ::a2 etc/hosts", 0, "");
        let target = b.paths.root().join("back");
        let to = target.to_str().unwrap().to_owned();
        let (result, out) = go(&b, &["get", "a2", "/etc/hosts", "--to", &to]);
        result.unwrap();
        assert!(out.contains("Nothing existing was overwritten"), "{out}");
        assert!(target.is_dir());
        // The directory exists now: refused.
        let (result, _) = go(&b, &["get", "a2", "etc/hosts", "--to", &to]);
        assert!(result.unwrap_err().message().contains("exists already"));
        let other = b.paths.root().join("back2");
        let other = other.to_str().unwrap();
        let (result, _) = go(&b, &["get", "a2", "../etc", "--to", other]);
        assert!(result.is_err());
        assert!(!std::path::Path::new(other).exists());
        let (result, _) = go(&b, &["get", "--evil", "etc", "--to", other]);
        assert!(result.is_err());
    }

    #[test]
    fn a_busy_repository_is_reported() {
        let b = Bench::new();
        let other = Locks::open(b.paths.lock_dir()).unwrap();
        let _held = other
            .repository("aio-borg", Mode::Exclusive)
            .unwrap()
            .unwrap();
        let (result, _) = go(&b, &["list"]);
        assert!(result.unwrap_err().message().contains("is in use"));
    }
}
