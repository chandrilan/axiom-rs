//! The access logs Caddy rotated away before the cockpit began to read
//! (V-351): each is read once, one per run, the newest first, so that the
//! history begins as early as Caddy still knows it.
//!
//! No request may count twice. A file was read either as a whole while it
//! was the live log, or not at all; so its lines are looked up among the kept
//! requests, and if most of them are there the file is left alone.

use super::caddy::{self, Rules};
use super::pack::{self, DAY};
use super::place::Places;
use super::stacks::Found;
use super::store::{Request, Store};
use super::{Env, search};
use crate::error::Result;
use std::collections::{BTreeSet, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// No file unpacks to more than this.
const LIMIT: u64 = 1 << 30;
/// A packed file that is younger may still be written.
const SETTLED: i64 = 3600;

/// `NAME-access-2026-12-01T00-00-00.000.log(.gz)`: the name of the log, and
/// that of the file before Caddy packed it.
fn part(name: &str) -> Option<(&str, &str)> {
    let plain = name.strip_suffix(".gz").unwrap_or(name);
    let (log, time) = plain.strip_suffix(".log")?.rsplit_once("-access-")?;
    let year = time.split('-').next()?;
    (year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit())).then_some((log, plain))
}

fn lines(file: &Path, stack: &str, rules: &Rules<'_>) -> std::io::Result<Vec<Request>> {
    let open = File::open(file)?;
    let text: Box<dyn Read> = if file.extension().is_some_and(|e| e == "gz") {
        Box::new(flate2::read::MultiGzDecoder::new(open))
    } else {
        Box::new(open)
    };
    let mut from = BufReader::new(text.take(LIMIT));
    let (mut found, mut line) = (Vec::new(), Vec::new());
    while from.read_until(b'\n', &mut line)? > 0 {
        found.extend(caddy::parse(&line, stack, rules));
        line.clear();
    }
    Ok(found)
}

/// What stays the same however a request was judged or shortened.
fn mark(r: &Request) -> (i64, String, u16, u64) {
    (r.time, pack::network_of(&r.ip), r.status, r.bytes)
}

fn known(store: &Store, list: &[Request], days: &BTreeSet<i64>) -> Result<bool> {
    let mut kept = HashSet::new();
    for day in days {
        kept.extend(pack::whole_day(store, *day)?.iter().map(mark));
    }
    let there = list.iter().filter(|r| kept.contains(&mark(r))).count();
    Ok(there * 2 > list.len())
}

/// Reads the next file that was not looked at yet.
///
/// # Errors
/// The database cannot be read or written.
pub fn read(env: &Env<'_>, store: &Store, found: &Found, places: &Places) -> Result<()> {
    // First what came before is packed, so that the database stays small.
    if pack::behind(store, env.now)? {
        return Ok(());
    }
    let rules = Rules {
        settings: env.settings,
        places,
    };
    let live: HashSet<u64> = caddy::logs(env)
        .iter()
        .filter_map(|(file, ..)| store.position(&file.display().to_string()))
        .map(|(inode, _)| inode)
        .collect();
    for folder in &env.settings.caddy_logs {
        let folder = env
            .paths
            .root()
            .join(folder.strip_prefix("/").unwrap_or(folder));
        for (file, inode, size) in caddy::files(&folder).iter().rev() {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            let Some((log, plain)) = part(&name) else {
                continue;
            };
            let key = folder.join(plain);
            let packed = *name != *plain;
            let id = key.display().to_string();
            // The live reader still needs the end of a file it had begun, and
            // while Caddy packs a file both are there.
            if store.position(&id).is_some() || live.contains(inode) || (packed && key.exists()) {
                continue;
            }
            let stack = caddy::stack_of(log, env.settings, found).unwrap_or_else(|| log.to_owned());
            let list = match lines(file, &stack, &rules) {
                Ok(list) => list,
                Err(error) => {
                    let young = file.metadata().is_ok_and(|m| env.now - m.mtime() < SETTLED);
                    if young {
                        continue;
                    }
                    env.logger.warn(&format!(
                        "The old access log {name} cannot be read: {error}"
                    ));
                    store.add(&[], &id, *inode, *size)?;
                    return Ok(());
                }
            };
            let days: BTreeSet<i64> = list
                .iter()
                .map(|r| r.time - r.time.rem_euclid(DAY))
                .collect();
            if list.is_empty() || known(store, &list, &days)? {
                store.add(&[], &id, *inode, *size)?;
                return Ok(());
            }
            store.add_old(&list, &id, *inode, *size, env.zone)?;
            for day in days {
                search::forget(env.paths, day)?;
            }
            env.logger.info(&format!(
                "The old access log {name} was read: {} requests.",
                list.len()
            ));
            return Ok(());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotated_logs_are_told_from_live_ones() {
        let plain = "a-b-access-2026-12-01T00-00-00.000.log";
        assert_eq!(part(plain), Some(("a-b", plain)));
        assert_eq!(part(&format!("{plain}.gz")), Some(("a-b", plain)));
        let sized = "x-access-2026-12-01T00-00-00.000-size.log";
        assert_eq!(part(sized), Some(("x", sized)));
        for other in [
            "x-access.log",
            "x-access-old.log",
            "caddy.log",
            "x-access-2026.txt",
        ] {
            assert_eq!(part(other), None, "{other}");
        }
    }
}
