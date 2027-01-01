//! Which service talks to the outside (V-340): the connections that were
//! opened from here, by kind (mail, DNS, web …) and country. The kernel's
//! table of connections (`nf_conntrack`) knows them all; where it cannot be
//! read, the open TCP connections of each container stand in for it, and
//! the page says so.

use super::country::Countries;
use super::place::{Place, Places};
use super::stacks::Found;
use super::store::{Store, failed};
use super::{Env, view};
use crate::error::Result;
use rusqlite::params;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;

/// The server itself, as a sender.
const SELF: &str = "server";
const HOUR: i64 = 3600;

/// One connection that was opened here.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Connection {
    from: String,
    to: String,
    port: u16,
}

/// What a port is for. Anything unusual stays `other`.
fn kind(port: u16) -> &'static str {
    match port {
        25 | 465 | 587 | 110 | 143 | 993 | 995 | 4190 => "mail",
        53 | 853 => "dns",
        80 | 443 => "web",
        8448 => "matrix",
        123 => "time",
        22 => "ssh",
        _ => "other",
    }
}

/// The first direction of a line of `nf_conntrack`: who began it.
fn tracked(line: &str) -> Option<Connection> {
    let field = |key: &str| {
        line.split_whitespace()
            .find_map(|word| word.strip_prefix(key)?.strip_prefix('='))
    };
    Some(Connection {
        from: field("src")?.to_owned(),
        to: field("dst")?.to_owned(),
        port: field("dport")?.parse().ok()?,
    })
}

/// `0100007F:0035`: words of four bytes in the order of the processor.
fn socket(text: &str) -> Option<(IpAddr, u16)> {
    let (ip, port) = text.split_once(':')?;
    let words: Vec<[u8; 4]> = (0..ip.len() / 8)
        .map(|i| {
            let word = u32::from_str_radix(ip.get(i * 8..i * 8 + 8)?, 16).ok()?;
            Some(word.to_le_bytes())
        })
        .collect::<Option<_>>()?;
    let ip = match words.as_slice() {
        [word] => IpAddr::V4(Ipv4Addr::from(*word)),
        [a, b, c, d] => {
            let bytes: [u8; 16] = [*a, *b, *c, *d].concat().try_into().ok()?;
            IpAddr::V6(Ipv6Addr::from(bytes)).to_canonical()
        }
        _ => return None,
    };
    Some((ip, u16::from_str_radix(port, 16).ok()?))
}

/// The established connections of `/proc/PID/net/tcp` that do not belong to
/// a port somebody listens on here.
fn open(text: &str) -> Vec<(IpAddr, u16)> {
    let rows: Vec<(_, _, &str)> = text
        .lines()
        .skip(1)
        .filter_map(|line| {
            let mut words = line.split_whitespace().skip(1);
            Some((
                socket(words.next()?)?,
                socket(words.next()?)?,
                words.next()?,
            ))
        })
        .collect();
    let listens: BTreeSet<u16> = rows
        .iter()
        .filter(|(_, _, state)| *state == "0A")
        .map(|((_, port), _, _)| *port)
        .collect();
    rows.into_iter()
        .filter(|((_, port), _, state)| *state == "01" && !listens.contains(port))
        .map(|(_, to, _)| to)
        .collect()
}

/// The TCP ports of this machine that others could reach if nothing stood in
/// between: everything that does not listen on the machine itself only.
#[must_use]
pub fn listening(root: &Path) -> BTreeSet<u16> {
    ["tcp", "tcp6"]
        .iter()
        .flat_map(|name| {
            let text = fs::read_to_string(root.join("proc/net").join(name)).unwrap_or_default();
            text.lines()
                .skip(1)
                .filter_map(|line| {
                    let words: Vec<&str> = line.split_whitespace().take(4).collect();
                    let (ip, port) = socket(words.get(1)?)?;
                    (words.get(3) == Some(&"0A") && !ip.is_loopback()).then_some(port)
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Sender, kind, country → connections.
type Sums = BTreeMap<(String, &'static str, String), i64>;

fn sums(root: &Path, found: &Found, places: &Places, land: Option<&Countries>) -> (Sums, bool) {
    let mut sums = Sums::new();
    let mut add = |stack: &str, to: &str, port: u16| {
        let country = land.and_then(|l| l.of(to)).unwrap_or("");
        *sums
            .entry((stack.to_owned(), kind(port), country.to_owned()))
            .or_default() += 1;
    };
    if let Ok(text) = fs::read_to_string(root.join("proc/net/nf_conntrack")) {
        let owner: BTreeMap<&str, &str> = found
            .details
            .iter()
            .filter_map(|(name, d)| Some((found.stack_of(name)?, &d.addresses)))
            .flat_map(|(stack, ips)| ips.iter().map(move |ip| (ip.as_str(), stack)))
            .collect();
        for c in text.lines().filter_map(tracked) {
            if places.of(&c.from) == Place::Server && places.of(&c.to) == Place::Outside {
                let from = owner.get(c.from.as_str()).copied().unwrap_or(SELF);
                add(from, &c.to, c.port);
            }
        }
        return (sums, true);
    }
    // 1 is the server itself.
    let containers = found
        .details
        .iter()
        .filter(|(_, d)| d.pid > 0 && !d.host_network)
        .filter_map(|(name, d)| Some((found.stack_of(name)?, d.pid)));
    for (stack, pid) in containers.chain([(SELF, 1)]) {
        for name in ["tcp", "tcp6"] {
            let file = root.join(format!("proc/{pid}/net/{name}"));
            for (ip, port) in open(&fs::read_to_string(file).unwrap_or_default()) {
                let ip = ip.to_string();
                if places.of(&ip) == Place::Outside {
                    add(stack, &ip, port);
                }
            }
        }
    }
    (sums, false)
}

/// Counts the connections of this minute and keeps the most of every hour.
///
/// # Errors
/// The database cannot be written.
pub fn record(
    env: &Env<'_>,
    store: &Store,
    found: &Found,
    places: &Places,
    land: Option<&Countries>,
) -> Result<Value> {
    let (now, complete) = sums(env.paths.root(), found, places, land);
    keep(store, env.now, &now)?;
    let day = highest(store, env.now - 24 * HOUR)?;
    let now: Vec<Value> = now
        .iter()
        .map(|((stack, kind, country), n)| json!([stack, kind, country, n]))
        .collect();
    Ok(json!({"now": now, "day": day, "complete": complete}))
}

/// Instead of a country: all of them together at one moment (V-784). Added up
/// from the highest of each country it would be more than there ever was.
const ALL: &str = "*";

/// Keeps the most of the hour: of every country and of all together.
fn keep(store: &Store, now: i64, found: &Sums) -> Result<()> {
    let mut of = found.clone();
    for ((stack, kind, _), n) in found {
        *of.entry((stack.clone(), kind, ALL.to_owned())).or_default() += n;
    }
    let step = store.db.unchecked_transaction().map_err(failed)?;
    for ((stack, kind, country), n) in &of {
        step.execute(
            "INSERT INTO outside VALUES (?1,?2,?3,?4,?5)
             ON CONFLICT DO UPDATE SET n = MAX(n, excluded.n)",
            params![now - now.rem_euclid(HOUR), stack, kind, country, n],
        )
        .map_err(failed)?;
    }
    step.commit().map_err(failed)
}

/// Sender, kind, country, the most at one moment since `since`, and hours.
fn highest(store: &Store, since: i64) -> Result<Vec<Vec<Value>>> {
    view::rows(
        store,
        "SELECT stack, kind, country, MAX(n), COUNT(*) FROM outside WHERE t >= ?1
         GROUP BY 1, 2, 3 ORDER BY 4 DESC LIMIT 400",
        &[&since],
        5,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_of_the_kernel_names_who_began() {
        let line = "ipv4     2 tcp      6 431999 ESTABLISHED src=172.20.0.5 dst=203.0.113.9 sport=51000 dport=587 src=203.0.113.9 dst=192.0.2.1 sport=587 dport=51000 [ASSURED] mark=0 zone=0 use=2";
        let found = tracked(line).unwrap();
        assert_eq!(
            (found.from.as_str(), found.to.as_str(), kind(found.port)),
            ("172.20.0.5", "203.0.113.9", "mail")
        );
        assert_eq!(
            tracked("ipv4 2 icmp 1 29 src=192.0.2.1 dst=192.0.2.2 type=8"),
            None
        );
    }

    /// V-784: 5 to one country in the morning and 4 to another in the evening
    /// were never 9 at the same time.
    #[test]
    fn the_most_at_the_same_time_is_over_all_countries() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("web.db")).unwrap();
        let sums = |list: &[(&str, i64)]| -> Sums {
            list.iter()
                .map(|(land, n)| (("matrix".to_owned(), "web", (*land).to_owned()), *n))
                .collect()
        };
        keep(&store, HOUR, &sums(&[("DE", 5), ("US", 1)])).unwrap();
        keep(&store, HOUR + 60, &sums(&[("DE", 2)])).unwrap();
        keep(&store, 9 * HOUR, &sums(&[("US", 4)])).unwrap();
        let found = highest(&store, 0).unwrap();
        let of = |land: &str| found.iter().find(|r| r[2] == land).unwrap()[3].clone();
        assert_eq!(
            (of("*"), of("DE"), of("US")),
            (json!(6), json!(5), json!(4))
        );
    }

    #[test]
    fn the_sockets_of_a_container_show_only_what_it_opened() {
        // Listens on 443, is asked there, and asks 203.0.113.9:8448 itself.
        let text = "  sl  local_address rem_address   st\n\
             0: 00000000:01BB 00000000:0000 0A 0\n\
             1: 050014AC:01BB 097100CB:D431 01 0\n\
             2: 050014AC:C738 097100CB:2100 01 0\n";
        assert_eq!(open(text), [("203.0.113.9".parse().unwrap(), 8448)]);
        let mapped = socket("0000000000000000FFFF0000097100CB:0035").unwrap();
        assert_eq!(mapped, ("203.0.113.9".parse().unwrap(), 53));
        assert_eq!(socket("xyz:1"), None);
    }
}
