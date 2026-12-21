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

/// The one repository (lock name).
pub const REPOSITORY: &str = "aio-borg";
const QUICK: Duration = Duration::from_mins(10);
const EXTRACT: Duration = Duration::from_hours(6);
/// How many archives `list` shows, how many files `files` shows.
const ARCHIVES: &str = "20";
const FILES_SHOWN: usize = 200;
/// Where `mount` and `umount` work without an explicit directory (V-224).
const DEFAULT_MOUNT: &str = "/mnt/axiom-stand";
/// The kernel takes a page of mount options; the overlay option string stays
/// below that (incident 2026-12-21: ten archives, silent EINVAL).
const OVERLAY_OPTIONS_MAX: usize = 4000;

/// What to do.
#[derive(Debug, PartialEq, Eq)]
pub enum Request<'a> {
    /// The newest archives of a repository.
    List,
    /// The files of an archive that contain a text.
    Files { archive: &'a str, filter: &'a str },
    /// Mount the archives of one backup state side by side under a new
    /// directory and show them as one tree (V-139).
    Mount { state: &'a str, to: &'a Path },
    /// Undo `Mount`.
    Umount { to: &'a Path },
    /// Extract paths of an archive into a new directory.
    Get {
        archive: &'a str,
        paths: Vec<&'a str>,
        to: &'a Path,
    },
}

/// The words after `axiom restore`: `list`, `files ARCHIVE [TEXT]` or `get ARCHIVE PATH... --to DIR`.
///
/// # Errors
/// A usage error.
pub fn parse<'a>(words: &[&'a str]) -> Result<Request<'a>> {
    let usage = || {
        Error::usage(
            "Usage: axiom restore list | files ARCHIVE [TEXT] | get ARCHIVE PATH... --to NEWDIR | mount [DAY] [DIR] | umount [DIR]   (ARCHIVE or DAY may be 'latest'; DAY is YYYYMMDD; DIR defaults to /mnt/axiom-stand)",
        )
    };
    let (mut to, mut rest) = (None, Vec::new());
    let mut it = words.iter().copied();
    while let Some(word) = it.next() {
        match word {
            "--to" => to = Some(Path::new(it.next().ok_or_else(usage)?)),
            _ if word.starts_with("--") => return Err(usage()),
            _ => rest.push(word),
        }
    }
    let request = match (rest.as_slice(), to) {
        (["list"], None) => Request::List,
        (["files", archive], None) => Request::Files {
            archive,
            filter: "",
        },
        (["files", archive, filter], None) => Request::Files { archive, filter },
        (["mount", args @ ..], flag) => mount_request(args, flag).ok_or_else(usage)?,
        (["umount"], None) => Request::Umount {
            to: Path::new(DEFAULT_MOUNT),
        },
        (["umount", dir], None) => Request::Umount {
            to: Path::new(*dir),
        },
        (["get", archive, paths @ ..], Some(to)) if !paths.is_empty() => Request::Get {
            archive,
            paths: paths.to_vec(),
            to,
        },
        _ => return Err(usage()),
    };
    Ok(request)
}

/// `mount [DAY] [DIR]` as `mount SOURCE TARGET` is spelled everywhere else on
/// Linux (V-224): a lone word that starts with `/` is the directory, any other
/// lone word the day; `--to DIR` stays as the old spelling of the directory.
fn mount_request<'a>(args: &[&'a str], flag: Option<&'a Path>) -> Option<Request<'a>> {
    let (state, target) = match (args, flag) {
        ([], flag) => ("latest", flag),
        ([word], None) if word.starts_with('/') => ("latest", Some(Path::new(*word))),
        ([state], flag) => (*state, flag),
        ([state, target], None) => (*state, Some(Path::new(*target))),
        _ => return None,
    };
    Some(Request::Mount {
        state,
        to: target.unwrap_or_else(|| Path::new(DEFAULT_MOUNT)),
    })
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
            // a renamed repository folder is a documented operation (V-132)
            .env("BORG_RELOCATED_REPO_ACCESS_IS_OK", "yes")
            .env("BORG_PASSPHRASE", settings.passphrase_for(repo))
    };
    let call = |command: &Command| -> Result<String> {
        // The message names the program that failed (a failed `mount` was
        // reported as "borg failed", incident 2026-12-21).
        let program = Path::new(&command.program).file_name().map_or_else(
            || command.program.clone(),
            |n| n.to_string_lossy().into_owned(),
        );
        let output = runner
            .run(command)
            .map_err(|e| Error::failure(format!("{program} could not be started: {e}")))?;
        if output.success() && output.is_truncated() {
            // V-201: the middle of the answer is missing; a search in it
            // would report "not found" for a file that is in the archive.
            Err(Error::failure(
                "The answer of borg is too long to read completely (the middle was cut); a search in it could miss files. List with borg itself and a path, e.g. 'borg list ::ARCHIVE PATH'.",
            ))
        } else if output.success() {
            Ok(output.stdout)
        } else {
            Err(Error::failure(format!(
                "{program} failed with exit status {}: {}",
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
        Request::Mount { state, to } => {
            let listed = call(&borg(QUICK, &["list", "--short"]))?;
            let chosen = state_archives(&listed, state)?;
            mount_state(runner, &borg, &call, &chosen, to, out)?;
        }
        Request::Umount { to } => unmount_state(runner, to, out)?,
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
            let output = runner
                .run(&borg(EXTRACT, &args).cwd(to))
                .map_err(|e| Error::failure(format!("borg could not be started: {e}")))?;
            let mut restored = wanted.len();
            if !output.success() {
                // V-202: a failed extraction must not leave the next try
                // with "exists already".
                let text = output.combined();
                let missing: Vec<&str> = text
                    .lines()
                    .filter_map(|l| {
                        l.trim()
                            .strip_prefix("Include pattern '")
                            .and_then(|r| r.strip_suffix("' never matched."))
                    })
                    .collect();
                let partial = output.status_number() == 1
                    && !missing.is_empty()
                    && missing.len() < wanted.len();
                if partial {
                    restored = wanted.len() - missing.len();
                    let _ = writeln!(
                        out,
                        "Not found in {name} ({}): {}",
                        missing.len(),
                        missing.join(", ")
                    );
                } else {
                    // Empty: nothing was written, the directory goes again.
                    let emptied = std::fs::remove_dir(to).is_ok();
                    let kept = if emptied {
                        String::new()
                    } else {
                        format!(
                            " {} keeps what was restored; delete it ('rm -r') or choose a new directory before the next try.",
                            to.display()
                        )
                    };
                    let why = if output.status_number() == 1 && !missing.is_empty() {
                        format!("None of the paths is in {name}: {}.", missing.join(", "))
                    } else {
                        format!(
                            "borg failed with exit status {}: {}",
                            output.status_number(),
                            tail_lines(&text, 5)
                        )
                    };
                    return Err(Error::failure(format!("{why}{kept}")));
                }
            }
            let _ = writeln!(
                out,
                "Restored {restored} path(s) of {name} from {repo} into {}. Nothing existing was overwritten; check the files, then copy what you need.",
                to.display()
            );
        }
    }
    Ok(())
}

/// `(day, stamp, series)` of an archive name: `<YYYYMMDD_HHMMSS>-<series>`
/// (AIO's and AXIOM's current names) or `<host>-YYYY-MM-DD_HH-MM[-<service>]`.
pub(crate) fn split_name(name: &str) -> Option<(String, String, String)> {
    use std::sync::LazyLock;
    static NEW: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^(\d{8})_(\d{6})-(.+)$").unwrap());
    static OLD: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^(.+?)-(\d{4})-(\d{2})-(\d{2})_(\d{2})-(\d{2})(-.+)?$").unwrap()
    });
    if let Some(found) = NEW.captures(name) {
        return Some((
            found[1].to_owned(),
            format!("{}_{}", &found[1], &found[2]),
            found[3].to_owned(),
        ));
    }
    let found = OLD.captures(name)?;
    let day = format!("{}{}{}", &found[2], &found[3], &found[4]);
    let stamp = format!("{day}_{}{}00", &found[5], &found[6]);
    let series = format!("{}{}", &found[1], found.get(7).map_or("", |m| m.as_str()));
    Some((day, stamp, series))
}

/// The archives of one backup state: the last archive of each series on
/// the day (`latest` = the newest day with an archive).
fn state_archives(listed: &str, state: &str) -> Result<Vec<String>> {
    let parsed: Vec<(String, String, String, String)> = listed
        .lines()
        .map(str::trim)
        .filter(|n| archive_name(n))
        .filter_map(|n| split_name(n).map(|(d, s, r)| (n.to_owned(), d, s, r)))
        .collect();
    let day = if state == "latest" {
        parsed.iter().map(|p| p.1.clone()).max()
    } else {
        let compact = state.replace('-', "");
        (compact.len() == 8 && compact.bytes().all(|b| b.is_ascii_digit())).then_some(compact)
    }
    .ok_or_else(|| {
        Error::usage(
            "The state is a day: YYYYMMDD (or 'latest'); 'axiom restore list' shows the archives.",
        )
    })?;
    let mut last: std::collections::BTreeMap<&str, (&str, &str)> =
        std::collections::BTreeMap::new();
    for (name, d, stamp, series) in &parsed {
        if *d == day
            && last
                .get(series.as_str())
                .is_none_or(|(_, s)| stamp.as_str() > *s)
        {
            last.insert(series, (name, stamp));
        }
    }
    if last.is_empty() {
        return Err(Error::failure(format!(
            "There is no archive of {day} ('axiom restore list' shows the newest)."
        )));
    }
    Ok(last.values().map(|(n, _)| (*n).to_owned()).collect())
}

fn parts_dir(to: &Path) -> std::path::PathBuf {
    let mut name = to.as_os_str().to_owned();
    name.push(".parts");
    std::path::PathBuf::from(name)
}

/// Mounts every archive below `<to>.parts/<archive>` and lays one read-only
/// tree over them at `to`.
fn mount_state(
    runner: &dyn Runner,
    borg: &dyn Fn(Duration, &[&str]) -> Command,
    call: &dyn Fn(&Command) -> Result<String>,
    archives: &[String],
    to: &Path,
    out: &mut dyn Write,
) -> Result<()> {
    if !to.is_absolute() {
        return Err(Error::usage("The target must be an absolute path."));
    }
    let parts = parts_dir(to);
    let needed: usize = archives
        .iter()
        .map(|archive| parts.join(archive).as_os_str().len() + 1)
        .sum();
    if archives.len() > 1 && needed > OVERLAY_OPTIONS_MAX {
        return Err(Error::usage(format!(
            "{} archives are too many for one tree: the kernel takes about {OVERLAY_OPTIONS_MAX} characters of mount options and the paths need {needed}. Choose a shorter directory.",
            archives.len()
        )));
    }
    if std::fs::symlink_metadata(to).is_ok() || std::fs::symlink_metadata(&parts).is_ok() {
        return Err(Error::usage(format!(
            "{} (or its .parts directory) exists already; the mount needs new directories.",
            to.display()
        )));
    }
    fsutil::create_private_dir(&parts)?;
    fsutil::create_private_dir(to)?;
    let mut mounted: Vec<std::path::PathBuf> = Vec::new();
    let result = (|| -> Result<()> {
        for archive in archives {
            let part = parts.join(archive);
            fsutil::create_private_dir(&part)?;
            let reference = format!("::{archive}");
            let target = part.display().to_string();
            call(&borg(QUICK, &["mount", &reference, &target]))?;
            mounted.push(part);
        }
        // Top-level names that several archives hold are merged below.
        let mut owners: std::collections::BTreeMap<String, Vec<&str>> =
            std::collections::BTreeMap::new();
        for (archive, part) in archives.iter().zip(&mounted) {
            for entry in std::fs::read_dir(part).into_iter().flatten().flatten() {
                owners
                    .entry(entry.file_name().to_string_lossy().into_owned())
                    .or_default()
                    .push(archive);
            }
        }
        let target = to.display().to_string();
        let lower: Vec<String> = mounted.iter().map(|p| p.display().to_string()).collect();
        let command = if lower.len() == 1 {
            Command::new("mount", &["--bind", "-o", "ro", &lower[0], &target], QUICK)
        } else {
            let options = format!("ro,lowerdir={}", lower.join(":"));
            // Debian 13 (util-linux with the new mount interface) passes an
            // option string of more than 256 characters as EINVAL without a
            // word in dmesg; ten archives were enough (incident 2026-12-21).
            // The old mount(2) path takes a page and reports in dmesg.
            Command::new(
                "mount",
                &["-t", "overlay", "overlay", "-o", &options, &target],
                QUICK,
            )
            .env("LIBMOUNT_FORCE_MOUNT2", "always")
        };
        call(&command)?;
        for (name, who) in owners.iter().filter(|(_, who)| who.len() > 1) {
            let _ = writeln!(
                out,
                "Merged: /{name} exists in {} archives ({}); for a file in several of them the first archive shown wins.",
                who.len(),
                who.join(", ")
            );
        }
        Ok(())
    })();
    if let Err(error) = result {
        // Nothing stays half mounted.
        let _ = unmount_state(runner, to, &mut std::io::sink());
        return Err(error);
    }
    let _ = writeln!(
        out,
        "{} archive(s) of one state are mounted read-only at {} (one tree, the original paths).",
        archives.len(),
        to.display()
    );
    for archive in archives {
        let _ = writeln!(out, "  {archive}");
    }
    let _ = writeln!(
        out,
        "While they are mounted, the repository is locked for writers and the night's backup waits. Done? axiom restore umount {}",
        to.display()
    );
    Ok(())
}

/// Undoes `mount_state`: the tree, then every archive, then the directories.
fn unmount_state(runner: &dyn Runner, to: &Path, out: &mut dyn Write) -> Result<()> {
    let ok = |program: &str, args: &[&str]| {
        runner
            .run(&Command::new(program, args, QUICK))
            .is_ok_and(|o| o.success())
    };
    let mounted = |path: &Path| ok("mountpoint", &["-q", "--", &path.display().to_string()]);
    let mut problems = Vec::new();
    if mounted(to) && !ok("umount", &[&to.display().to_string()]) {
        problems.push(to.display().to_string());
    }
    let parts = parts_dir(to);
    for entry in std::fs::read_dir(&parts).into_iter().flatten().flatten() {
        let part = entry.path();
        if mounted(&part) && !ok("borg", &["umount", &part.display().to_string()]) {
            problems.push(part.display().to_string());
            continue;
        }
        let _ = std::fs::remove_dir(&part);
    }
    if problems.is_empty() {
        let _ = std::fs::remove_dir(&parts);
        let _ = std::fs::remove_dir(to);
        let _ = writeln!(out, "Unmounted {}.", to.display());
        Ok(())
    } else {
        Err(Error::failure(format!(
            "Still mounted: {}. Close programs that use the tree and try again.",
            problems.join(", ")
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aio::tests::answer;
    use crate::testing::Bench;

    fn settings(b: &Bench) -> Settings {
        Settings {
            repository: "/r/manual".into(),
            passphrase: "secret1".into(),
            restore_sample: false,
            backup_mount: b.paths.backup_mount(),
        }
    }

    fn go(b: &Bench, words: &[&str]) -> (crate::error::Result<()>, String) {
        let request = match parse(words) {
            Ok(parsed) => parsed,
            Err(error) => return (Err(error), String::new()),
        };
        let locks = Locks::open(b.paths.lock_dir()).unwrap();
        let mut out = Vec::new();
        let result = run(
            b.runner.as_ref(),
            &settings(b),
            &locks,
            REPOSITORY,
            &request,
            &mut out,
        );
        (result, String::from_utf8(out).unwrap())
    }

    #[test]
    fn the_words_are_parsed_and_wrong_ones_show_the_usage() {
        assert_eq!(parse(&["list"]).unwrap(), Request::List);
        let request = parse(&["get", "latest", "etc/hosts", "--to", "/x"]).unwrap();
        assert!(matches!(request, Request::Get { .. }));
        for bad in [
            &[][..],
            &["get", "a"],
            &["get", "a", "p"],
            &["list", "--to", "/x"],
            &["list", "--repo", "aio-borg"],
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
    fn a_cut_file_list_is_an_error_not_an_empty_search() {
        // V-201: the runner keeps 16 MiB; a search in a cut list must not say
        // that a file is not in the archive.
        let b = Bench::new();
        answer(&b.runner, "borg list --short --last 1", 0, "a2\n");
        let cut = format!(
            "etc/hosts\n{} 99 bytes in the middle dropped, the beginning and the end are kept]\nvar/x\n",
            crate::exec::CUT_MARK
        );
        answer(&b.runner, "borg list --format {path}{NL} ::a2", 0, &cut);
        let (result, out) = go(&b, &["files", "latest", "secret.txt"]);
        let error = result.unwrap_err();
        assert!(
            error.message().contains("too long to read"),
            "{}",
            error.message()
        );
        assert!(!out.contains("0 of"), "{out}");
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
    fn a_failed_get_does_not_block_the_second_try() {
        // V-202: the target was created before `borg extract` and stayed
        // after a failure; the next call stopped with "exists already".
        let b = Bench::new();
        answer(
            &b.runner,
            "borg extract ::a2 etc/hosts",
            2,
            "Repository is damaged\n",
        );
        let target = b.paths.root().join("back");
        let to = target.to_str().unwrap().to_owned();
        let (result, _) = go(&b, &["get", "a2", "etc/hosts", "--to", &to]);
        let message = result.unwrap_err().message().to_owned();
        assert!(message.contains("exit status 2"), "{message}");
        assert!(!target.exists(), "an empty target is removed again");
        answer(&b.runner, "borg extract ::a2 etc/hosts", 0, "");
        let (result, _) = go(&b, &["get", "a2", "etc/hosts", "--to", &to]);
        result.unwrap();
    }

    #[test]
    fn a_partial_get_names_what_was_restored_and_what_was_not_found() {
        let b = Bench::new();
        answer(
            &b.runner,
            "borg extract ::a2 etc/hosts etc/nope",
            1,
            "Include pattern 'etc/nope' never matched.\n",
        );
        let target = b.paths.root().join("back");
        let to = target.to_str().unwrap().to_owned();
        let (result, out) = go(&b, &["get", "a2", "etc/hosts", "etc/nope", "--to", &to]);
        result.unwrap();
        assert!(out.contains("Not found in a2 (1): etc/nope"), "{out}");
        assert!(out.contains("Restored 1 path(s)"), "{out}");
        // Nothing found at all: an error, the empty directory goes again.
        let other = b.paths.root().join("back2");
        let other = other.to_str().unwrap();
        answer(
            &b.runner,
            "borg extract ::a2 etc/nope",
            1,
            "Include pattern 'etc/nope' never matched.\n",
        );
        let (result, _) = go(&b, &["get", "a2", "etc/nope", "--to", other]);
        assert!(
            result
                .unwrap_err()
                .message()
                .contains("None of the paths is in a2: etc/nope.")
        );
        assert!(!std::path::Path::new(other).exists());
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

    const LISTING: &str = "borg-benchmark-crud2\n20261201_020000-nextcloud-aio\n20261202_020000-nextcloud-aio\n20261202_030000-srv\n20261202_030000-srv-db\nsrv-2026-12-01_03-00\n20261203_020000-nextcloud-aio\n";

    #[test]
    fn a_state_is_the_last_archive_of_each_series_on_one_day() {
        let day = |state: &str| state_archives(LISTING, state).unwrap();
        assert_eq!(
            day("20261202"),
            [
                "20261202_020000-nextcloud-aio",
                "20261202_030000-srv",
                "20261202_030000-srv-db"
            ]
        );
        // The old name of the host series counts for its day.
        assert_eq!(
            day("2026-12-01"),
            ["20261201_020000-nextcloud-aio", "srv-2026-12-01_03-00"]
        );
        assert_eq!(day("latest"), ["20261203_020000-nextcloud-aio"]);
        assert!(state_archives(LISTING, "20250101").is_err());
        assert!(state_archives(LISTING, "tomorrow").is_err());
    }

    #[test]
    fn mount_puts_each_archive_below_parts_and_one_tree_over_them() {
        let b = Bench::new();
        answer(&b.runner, "borg list --short", 0, LISTING);
        let target = b.paths.root().join("state");
        let to = target.to_str().unwrap().to_owned();
        let parts = format!("{to}.parts");
        for name in [
            "20261202_020000-nextcloud-aio",
            "20261202_030000-srv",
            "20261202_030000-srv-db",
        ] {
            answer(
                &b.runner,
                &format!("borg mount ::{name} {parts}/{name}"),
                0,
                "",
            );
        }
        answer(
            &b.runner,
            &format!(
                "mount -t overlay overlay -o ro,lowerdir={parts}/20261202_020000-nextcloud-aio:{parts}/20261202_030000-srv:{parts}/20261202_030000-srv-db {to}"
            ),
            0,
            "",
        );
        let (result, out) = go(&b, &["mount", "20261202", "--to", &to]);
        result.unwrap();
        assert!(
            out.contains("3 archive(s) of one state are mounted read-only"),
            "{out}"
        );
        assert!(out.contains("axiom restore umount"), "{out}");
        // An existing target is refused.
        let (result, _) = go(&b, &["mount", "20261202", "--to", &to]);
        assert!(result.unwrap_err().message().contains("exists already"));
    }

    #[test]
    fn a_failing_mount_leaves_nothing_behind() {
        let b = Bench::new();
        answer(&b.runner, "borg list --short", 0, LISTING);
        let target = b.paths.root().join("broken");
        let to = target.to_str().unwrap().to_owned();
        let name = "20261203_020000-nextcloud-aio";
        answer(
            &b.runner,
            &format!("borg mount ::{name} {to}.parts/{name}"),
            2,
            "",
        );
        let (result, _) = go(&b, &["mount", "latest", "--to", &to]);
        assert!(result.is_err());
        assert!(!target.exists());
        assert!(!std::path::Path::new(&format!("{to}.parts")).exists());
    }

    #[test]
    fn umount_words_are_parsed() {
        assert_eq!(
            parse(&["umount", "/x"]).unwrap(),
            Request::Umount {
                to: Path::new("/x")
            }
        );
        assert!(parse(&["umount", "/x", "/y"]).is_err());
    }

    #[test]
    fn mount_is_spelled_like_mount_with_the_directory_last() {
        let default = Path::new(DEFAULT_MOUNT);
        let day = |state, to| Request::Mount { state, to };
        assert_eq!(parse(&["mount"]).unwrap(), day("latest", default));
        assert_eq!(
            parse(&["mount", "20261202"]).unwrap(),
            day("20261202", default)
        );
        assert_eq!(
            parse(&["mount", "/mnt/x"]).unwrap(),
            day("latest", Path::new("/mnt/x"))
        );
        assert_eq!(
            parse(&["mount", "20261202", "/mnt/x"]).unwrap(),
            day("20261202", Path::new("/mnt/x"))
        );
        // The old spelling stays.
        assert_eq!(
            parse(&["mount", "20261202", "--to", "/mnt/x"]).unwrap(),
            day("20261202", Path::new("/mnt/x"))
        );
        assert_eq!(parse(&["umount"]).unwrap(), Request::Umount { to: default });
        // The directory twice, or too many words, is a usage error.
        assert!(parse(&["mount", "20261202", "/a", "--to", "/b"]).is_err());
        assert!(parse(&["mount", "a", "/b", "c"]).is_err());
    }

    /// The archives of the night of 2026-12-21 as `borg list --short` showed
    /// them: ten archives of one state, the option string of the overlay
    /// mount was long enough for the new mount interface to refuse it.
    const INCIDENT: &str = "20261221_022945-debian-server-authelia\n20261221_022945-debian-server-immich\n20261221_022945-debian-server-mariadb\n20261221_022945-debian-server-matrix\n20261221_022945-debian-server-postgres\n20261221_022945-debian-server-rest\n20261221_022945-debian-server-vaultwarden\n20261221_022945-debian-server-wordpress-beta\n20261221_022945-debian-server-wordpress-alpha\n20261221_024302-nextcloud-aio\n";

    fn incident_names() -> Vec<&'static str> {
        INCIDENT.lines().collect()
    }

    #[test]
    fn ten_archives_are_mounted_through_the_old_mount_call() {
        let b = Bench::new();
        answer(&b.runner, "borg list --short", 0, INCIDENT);
        let target = b.paths.root().join("stand");
        let to = target.to_str().unwrap().to_owned();
        let parts = format!("{to}.parts");
        let lower: Vec<String> = incident_names()
            .iter()
            .map(|name| format!("{parts}/{name}"))
            .collect();
        for name in incident_names() {
            answer(
                &b.runner,
                &format!("borg mount ::{name} {parts}/{name}"),
                0,
                "",
            );
        }
        let overlay = format!(
            "mount -t overlay overlay -o ro,lowerdir={} {to}",
            lower.join(":")
        );
        answer(&b.runner, &overlay, 0, "");
        let (result, out) = go(&b, &["mount", "latest", &to]);
        result.unwrap();
        assert!(
            out.contains("10 archive(s) of one state are mounted"),
            "{out}"
        );
        // More than 256 characters: only the old mount(2) path takes that.
        let call = b
            .runner
            .calls()
            .into_iter()
            .find(|c| c.program == "mount" && c.args.contains(&"overlay".to_owned()))
            .unwrap();
        assert!(call.args.iter().any(|a| a.len() > 256));
        assert!(
            call.env
                .contains(&("LIBMOUNT_FORCE_MOUNT2".to_owned(), "always".to_owned()))
        );
    }

    #[test]
    fn a_failed_mount_names_mount_and_not_borg() {
        let b = Bench::new();
        answer(
            &b.runner,
            "borg list --short",
            0,
            "20261221_022945-a\n20261221_022945-b\n",
        );
        let target = b.paths.root().join("stand");
        let to = target.to_str().unwrap().to_owned();
        let parts = format!("{to}.parts");
        for name in ["20261221_022945-a", "20261221_022945-b"] {
            answer(
                &b.runner,
                &format!("borg mount ::{name} {parts}/{name}"),
                0,
                "",
            );
        }
        answer(
            &b.runner,
            &format!(
                "mount -t overlay overlay -o ro,lowerdir={parts}/20261221_022945-a:{parts}/20261221_022945-b {to}"
            ),
            32,
            "mount: wrong fs type, bad option, bad superblock on overlay",
        );
        let (result, _) = go(&b, &["mount", "latest", &to]);
        let message = result.unwrap_err().message().to_owned();
        assert!(
            message.starts_with("mount failed with exit status 32"),
            "{message}"
        );
        assert!(!target.exists());
    }

    #[test]
    fn too_many_archives_for_one_option_string_are_refused_before_anything_is_mounted() {
        let b = Bench::new();
        let names: Vec<String> = (0..80)
            .map(|n| format!("20261221_022945-a-long-series-name-{n:03}"))
            .collect();
        answer(
            &b.runner,
            "borg list --short",
            0,
            &(names.join("\n") + "\n"),
        );
        let target = b.paths.root().join("stand");
        let (result, _) = go(&b, &["mount", "latest", target.to_str().unwrap()]);
        assert!(
            result
                .unwrap_err()
                .message()
                .contains("too many for one tree")
        );
        assert!(
            !b.runner
                .calls()
                .iter()
                .any(|c| c.args.first().is_some_and(|a| a == "mount"))
        );
    }
}
