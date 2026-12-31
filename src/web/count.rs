//! Traffic with the outside by where it goes (V-674): a table of AXIOM in nftables whose chains only count and accept
//! everything. It is made when it is missing (first run, restart, a reloaded
//! rule set). Without `nft` nothing is counted.

use super::Env;
use super::store::Store;
use crate::error::Result;
use crate::exec::{Command, Output};
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;

const TABLE: &str = include_str!("count.nft");
const LIMIT: Duration = Duration::from_secs(20);

fn ask(env: &Env<'_>, command: &Command) -> Option<Output> {
    env.runner.run(command).ok().filter(Output::success)
}

/// Adds the counters `net.<where>.<in|out>` to `counters`.
pub(super) fn add(env: &Env<'_>, counters: &mut BTreeMap<String, u64>) {
    let list = Command::new(
        "nft",
        &["-j", "list", "table", "inet", "axiom_count"],
        LIMIT,
    );
    // Missing, or the one of 0.53.0 that counted containers too (V-702).
    let Some(out) = ask(env, &list).filter(|out| !out.stdout.contains("\"c_in\"")) else {
        let mut make = Command::new("nft", &["-f", "-"], LIMIT);
        make.stdin = Some(TABLE.as_bytes().to_vec());
        ask(env, &make);
        return;
    };
    counters.append(&mut parse(&out.stdout));
}

fn parse(text: &str) -> BTreeMap<String, u64> {
    let mut found = BTreeMap::new();
    let value: Value = serde_json::from_str(text).unwrap_or_default();
    for object in value["nftables"].as_array().into_iter().flatten() {
        let counter = &object["counter"];
        if let (Some(name), Some(bytes)) = (counter["name"].as_str(), counter["bytes"].as_u64())
            && let Some((place, way)) = name.split_once('_')
        {
            found.insert(format!("net.{place}.{way}"), bytes);
        }
    }
    found
}

/// Minutes of one month and one direction in which the line was free (under
/// a tenth of its speed), partly used, or full (from four fifths).
pub(super) type Months = BTreeMap<String, [[u64; 3]; 2]>;
const KEPT: &str = "line-months";

fn class(rate: f64, mbit: u32) -> usize {
    let share = rate / (f64::from(mbit) * 125_000.0);
    usize::from(share >= 0.1) + usize::from(share >= 0.8)
}

#[must_use]
pub(super) fn months(store: &Store) -> Months {
    store
        .get(KEPT)
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Counts this measurement for the month (V-678): taken while measuring,
/// because averages over long steps would hide full minutes. Needs the speed
/// of the line (`web.line_down_mbit`, `web.line_up_mbit`).
///
/// # Errors
/// The database cannot be written.
pub(super) fn tally(env: &Env<'_>, store: &Store, values: &[(String, f64)]) -> Result<()> {
    let [down, up] = env.settings.line;
    let rate = |key: &str| values.iter().find(|(k, _)| k == key).map(|(_, v)| *v);
    let found = [
        rate("net.internet.in").zip(down),
        rate("net.internet.out").zip(up),
    ];
    if found.iter().all(Option::is_none) {
        return Ok(());
    }
    let month = jiff::Timestamp::from_second(env.now)
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
        .to_zoned_datetime(env.zone.clone())
        .strftime("%Y-%m")
        .to_string();
    let mut all = months(store);
    let entry = all.entry(month).or_default();
    for (way, found) in found.into_iter().enumerate() {
        if let Some((rate, mbit)) = found {
            entry[way][class(rate, mbit)] += 1;
        }
    }
    store.put(KEPT, &serde_json::to_string(&all).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minute_is_free_partly_used_or_full() {
        // 8 Mbit/s are 1 000 000 bytes a second.
        assert_eq!(class(50_000.0, 8), 0);
        assert_eq!(class(100_000.0, 8), 1);
        assert_eq!(class(800_000.0, 8), 2);
    }

    #[test]
    fn the_table_is_read_by_place() {
        let server = parse(&crate::testing::json_fixture("web", "nft-axiom-count.json"));
        assert_eq!(server["net.home.in"], 1104);
        assert_eq!(server["net.home.out"], 1584);
        assert_eq!(server["net.internet.in"], 0);
        assert!(parse("no json").is_empty());
    }
}
