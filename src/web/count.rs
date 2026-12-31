//! Traffic with the outside by where it goes (V-674): a table of AXIOM in nftables whose chains only count and accept
//! everything. It is made when it is missing (first run, restart, a reloaded
//! rule set). Without `nft` nothing is counted.

use super::Env;
use super::store::Store;
use crate::error::Result;
use crate::exec::{Command, Output, Runner};
use crate::fsutil;
use crate::paths::Paths;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::Ipv6Addr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

const TABLE: &str = include_str!("count.nft");
const LIMIT: Duration = Duration::from_secs(20);

fn ask(env: &Env<'_>, command: &Command) -> Option<Output> {
    env.runner.run(command).ok().filter(Output::success)
}

/// An IPv6 prefix on a link: address and length.
type Prefix = (Ipv6Addr, u8);

fn within((inner, long): Prefix, (outer, short): Prefix) -> bool {
    short <= long
        && (u128::from(inner) ^ u128::from(outer))
            .checked_shr(128 - u32::from(short))
            .unwrap_or(0)
            == 0
}

/// The global prefixes that are on a link of the server (V-725): a device of
/// the home network that reaches it by its public address is at home. From
/// the routes, not the addresses, which can be single ones. `None`: unknown.
fn on_link(env: &Env<'_>) -> Option<BTreeSet<Prefix>> {
    let routes = Command::new("ip", &["-j", "-6", "route", "show", "table", "main"], LIMIT);
    let found: Vec<Value> = serde_json::from_str(&ask(env, &routes)?.stdout).ok()?;
    let inner = ["lo", "br-", "docker", "veth", "tailscale", "wg"];
    let all: BTreeSet<Prefix> = found
        .iter()
        .filter(|r| r.get("gateway").is_none())
        .filter(|r| {
            r["dev"]
                .as_str()
                .is_some_and(|d| !inner.iter().any(|i| d.starts_with(i)))
        })
        .filter_map(|r| {
            let dst = r["dst"].as_str()?;
            let (address, long) = dst.split_once('/').unwrap_or((dst, "128"));
            Some((address.parse::<Ipv6Addr>().ok()?, long.parse::<u8>().ok()?))
        })
        // Global addresses only: the others are in the fixed set.
        .filter(|(address, long)| {
            address.segments()[0] & 0xe000 == 0x2000 && (3..=128).contains(long)
        })
        .collect();
    // The set takes no prefix inside another.
    Some(
        all.iter()
            .copied()
            .filter(|one| !all.iter().any(|other| other != one && within(*one, *other)))
            .collect(),
    )
}

/// What the set of the table holds now.
fn held(text: &str) -> BTreeSet<Prefix> {
    let value: Value = serde_json::from_str(text).unwrap_or_default();
    value["nftables"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| o["set"]["name"] == "own6")
        .flat_map(|o| o["set"]["elem"].as_array().into_iter().flatten())
        .filter_map(|e| {
            let prefix = &e["prefix"];
            match e.as_str() {
                Some(one) => Some((one.parse().ok()?, 128)),
                None => Some((
                    prefix["addr"].as_str()?.parse().ok()?,
                    u8::try_from(prefix["len"].as_u64()?).ok()?,
                )),
            }
        })
        .collect()
}

fn fill(prefixes: &BTreeSet<Prefix>) -> String {
    let flush = "flush set inet axiom_count own6\n";
    if prefixes.is_empty() {
        return flush.to_owned();
    }
    let list: Vec<String> = prefixes.iter().map(|(a, l)| format!("{a}/{l}")).collect();
    format!(
        "{flush}add element inet axiom_count own6 {{ {} }}\n",
        list.join(", ")
    )
}

fn load(env: &Env<'_>, rules: String) {
    let mut command = Command::new("nft", &["-f", "-"], LIMIT);
    command.stdin = Some(rules.into_bytes());
    ask(env, &command);
}

/// Where the counting service leaves what it read, for the live feed: the
/// time in milliseconds and the counters.
#[must_use]
pub fn file(paths: &Paths) -> PathBuf {
    paths.run_dir().join("count/counters")
}

/// Reads the table once and leaves it for the live feed.
fn leave(runner: &dyn Runner, to: &Path, at: i128) -> Result<()> {
    // The counters alone and `-t`: cheaper than the whole table.
    let list = Command::new(
        "nft",
        &[
            "-t",
            "-j",
            "list",
            "counters",
            "table",
            "inet",
            "axiom_count",
        ],
        LIMIT,
    );
    let found = runner
        .run(&list)
        .ok()
        .filter(Output::success)
        .map(|out| parse(&out.stdout));
    if let Some(found) = found.filter(|found| !found.is_empty()) {
        fsutil::write_atomic(
            to,
            serde_json::json!([at, found]).to_string().as_bytes(),
            0o644,
        )?;
    }
    Ok(())
}

/// `axiom web count` (V-728): a service of its own with the one right to read
/// the firewall and nothing to read from anybody else. As often as the live
/// feed asks, which leaves its pace in seconds beside its files.
///
/// # Errors
/// The folder cannot be made or written.
pub fn serve(paths: &Paths, runner: &dyn Runner) -> Result<()> {
    let to = file(paths);
    if let Some(folder) = to.parent() {
        fs::create_dir_all(folder)?;
        fs::set_permissions(folder, fs::Permissions::from_mode(0o755))?;
    }
    let mut read = jiff::Timestamp::UNIX_EPOCH;
    while crate::signals::pending().is_none() {
        let pace = fs::read_to_string(super::feed::dir(paths).join("pace"))
            .ok()
            .and_then(|t| t.trim().parse::<i64>().ok())
            .unwrap_or(super::seconds::EVERY);
        let now = jiff::Timestamp::now();
        if now.as_second() - read.as_second() >= pace {
            leave(runner, &to, now.as_millisecond().into())?;
            read = now;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    Ok(())
}

/// Adds the counters `net.<where>.<in|out>` to `counters`.
pub(super) fn add(env: &Env<'_>, counters: &mut BTreeMap<String, u64>) {
    let list = Command::new(
        "nft",
        &["-j", "list", "table", "inet", "axiom_count"],
        LIMIT,
    );
    let own = on_link(env);
    // Missing, or one of an older AXIOM without the set of the own prefixes.
    let Some(out) = ask(env, &list).filter(|out| out.stdout.contains("\"own6\"")) else {
        load(
            env,
            TABLE.to_owned() + &own.as_ref().map(fill).unwrap_or_default(),
        );
        return;
    };
    // A new prefix of the provider: only the set changes, the counters stay.
    if let Some(own) = own.filter(|own| *own != held(&out.stdout)) {
        load(env, fill(&own));
    }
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

    /// V-725: the prefixes on the links count as home; routes through a
    /// router, the ones of containers and local ones do not.
    #[test]
    fn the_prefixes_on_the_links_are_kept_in_the_set() {
        let bench = crate::testing::Bench::new();
        let routes = serde_json::json!([
            {"dst": "2001:db8:1:2::/64", "dev": "eth0"},
            {"dst": "2001:db8:1:2::7", "dev": "eth0"},
            {"dst": "2001:db8:9::/56", "gateway": "fe80::1", "dev": "eth0"},
            {"dst": "2001:db8:d::/64", "dev": "br-0123"},
            {"dst": "fe80::/64", "dev": "eth0"},
            {"dst": "default", "gateway": "fe80::1", "dev": "eth0"},
        ]);
        bench.runner.route(
            "ip -j -6 route show table main",
            Output::exited(0, &routes.to_string(), ""),
        );
        let settings = crate::web::Settings::default();
        let zone = jiff::tz::TimeZone::UTC;
        let env = Env {
            paths: &bench.paths,
            runner: bench.runner.as_ref(),
            logger: &bench.logger,
            history: Some(&bench.history),
            settings: &settings,
            hostname: "",
            now: 0,
            zone: &zone,
            fetch: &|_, _| Ok(()),
        };
        let own = on_link(&env).unwrap();
        assert_eq!(
            fill(&own),
            "flush set inet axiom_count own6\nadd element inet axiom_count own6 { 2001:db8:1:2::/64 }\n"
        );
        let table = serde_json::json!({"nftables": [{"set": {"name": "own6", "elem": [{"prefix": {"addr": "2001:db8:1:2::", "len": 64}}]}}]});
        assert_eq!(held(&table.to_string()), own);
        assert_eq!(fill(&BTreeSet::new()), "flush set inet axiom_count own6\n");
    }

    #[test]
    fn the_counting_service_leaves_the_counters_with_their_time() {
        let bench = crate::testing::Bench::new();
        let file = bench.dir.path().join("counters");
        leave(bench.runner.as_ref(), &file, 5).unwrap();
        assert!(!file.exists(), "nothing is written without a table");
        let table = crate::testing::json_fixture("web", "nft-axiom-count.json");
        bench.runner.route(
            "nft -t -j list counters table inet axiom_count",
            Output::exited(0, &table, ""),
        );
        leave(bench.runner.as_ref(), &file, 5000).unwrap();
        let (at, found): (i64, BTreeMap<String, u64>) =
            serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!((at, found["net.home.in"]), (5000, 1104));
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
