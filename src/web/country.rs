//! The country of an address (V-340), from the lists of the five address
//! registries. The list is fetched once a month as a whole and kept packed
//! on the server, so nobody learns which address was looked up.

use super::store::Store;
use super::{Env, Fetch};
use crate::error::{Error, Result};
use crate::fsutil;
use std::fs;
use std::net::IpAddr;
use std::path::PathBuf;

const SOURCE: &str = "https://ftp.ripe.net/pub/stats/ripencc/nro-stats/latest/nro-delegated-stats";
const MONTH: i64 = 30 * 86_400;
/// After a failure the next try waits this long.
const RETRY: i64 = 6 * 3600;
/// The first bytes of the packed file; another form gets other ones.
const FORM: &[u8; 4] = b"AXC1";
/// A list with fewer ranges is broken and never replaces a good one.
const ENOUGH: usize = 50_000;

/// Ranges of addresses: first, last, country. IPv4 stands in its own half,
/// of IPv6 only the upper 64 bits count (no smaller part is given away).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Countries {
    v4: Vec<(u64, u64, [u8; 2])>,
    v6: Vec<(u64, u64, [u8; 2])>,
}

fn upper(ip: std::net::Ipv6Addr) -> u64 {
    u64::try_from(ip.to_bits() >> 64).unwrap_or(0)
}

impl Countries {
    /// Takes one line of the list: `registry|cc|type|start|value|date|status|…`.
    pub fn line(&mut self, line: &str) {
        let mut part = line.split('|').skip(1);
        let (Some(country), Some(kind), Some(start), Some(value), _, Some(status)) = (
            part.next(),
            part.next(),
            part.next(),
            part.next(),
            part.next(),
            part.next(),
        ) else {
            return;
        };
        let (&[a, b], "allocated" | "assigned", Ok(value)) =
            (country.as_bytes(), status, value.parse::<u64>())
        else {
            return;
        };
        if !(a.is_ascii_uppercase() && b.is_ascii_uppercase()) {
            return;
        }
        match (kind, start.parse()) {
            ("ipv4", Ok(IpAddr::V4(ip))) if value > 0 => {
                let first = u64::from(ip.to_bits());
                self.v4.push((first, first + value - 1, [a, b]));
            }
            ("ipv6", Ok(IpAddr::V6(ip))) if (1..=64).contains(&value) => {
                let first = upper(ip);
                let rest = u64::MAX.checked_shr(u32::try_from(value).unwrap_or(64));
                self.v6.push((first, first | rest.unwrap_or(0), [a, b]));
            }
            _ => {}
        }
    }

    /// Sorts, and joins neighbours of the same country.
    fn tidy(&mut self) {
        for list in [&mut self.v4, &mut self.v6] {
            list.sort_unstable();
            list.dedup_by(|next, kept| {
                let joined = kept.2 == next.2 && next.0 <= kept.1.saturating_add(1);
                if joined {
                    kept.1 = kept.1.max(next.1);
                }
                joined
            });
        }
    }

    #[must_use]
    pub fn of(&self, ip: &str) -> Option<&str> {
        let (ranges, key) = match ip.parse::<IpAddr>().ok()?.to_canonical() {
            IpAddr::V4(ip) => (&self.v4, u64::from(ip.to_bits())),
            IpAddr::V6(ip) => (&self.v6, upper(ip)),
        };
        let place = ranges.partition_point(|(first, _, _)| *first <= key);
        let (_, last, country) = ranges.get(place.checked_sub(1)?)?;
        (key <= *last)
            .then(|| std::str::from_utf8(country).ok())
            .flatten()
    }

    fn pack(&self) -> Vec<u8> {
        let mut out = FORM.to_vec();
        out.extend(u32::try_from(self.v4.len()).unwrap_or(0).to_le_bytes());
        for (first, last, country) in self.v4.iter().chain(&self.v6) {
            out.extend(first.to_le_bytes());
            out.extend(last.to_le_bytes());
            out.extend(country);
        }
        out
    }

    fn unpack(data: &[u8]) -> Option<Self> {
        let data = data.strip_prefix(FORM)?;
        let (count, data) = data.split_first_chunk::<4>()?;
        let (rows, []) = data.as_chunks::<18>() else {
            return None;
        };
        let number = |part: &[u8]| part.try_into().map(u64::from_le_bytes).ok();
        let all: Vec<_> = rows
            .iter()
            .map(|r| Some((number(&r[..8])?, number(&r[8..16])?, [r[16], r[17]])))
            .collect::<Option<_>>()?;
        let count = usize::try_from(u32::from_le_bytes(*count)).ok()?;
        let (v4, v6) = all.split_at_checked(count)?;
        Some(Self {
            v4: v4.to_vec(),
            v6: v6.to_vec(),
        })
    }
}

fn file(env: &Env<'_>) -> PathBuf {
    env.paths.state_dir().join("web-countries.bin")
}

/// When the kept list was written.
#[must_use]
pub fn changed(env: &Env<'_>) -> Option<std::time::SystemTime> {
    fs::metadata(file(env)).ok()?.modified().ok()
}

/// The kept list; `None` before the first fetch or when it is switched off.
#[must_use]
pub fn read(env: &Env<'_>) -> Option<Countries> {
    env.settings
        .countries
        .then(|| fs::read(file(env)).ok())
        .flatten()
        .and_then(|data| Countries::unpack(&data))
}

fn fetch(fetch: Fetch<'_>) -> Result<Countries> {
    let mut found = Countries::default();
    fetch(SOURCE, &mut |line| found.line(line))?;
    found.tidy();
    if found.v4.len() + found.v6.len() < ENOUGH {
        return Err(Error::failure("the list of the registries is incomplete"));
    }
    Ok(found)
}

/// Fetches the list if there is none or it is a month old. A failure is a
/// line in the log, the old list stays.
///
/// # Errors
/// The database or the file cannot be written.
pub fn renew(env: &Env<'_>, store: &Store) -> Result<()> {
    if !env.settings.countries || env.settings.caddy_logs.is_empty() {
        return Ok(());
    }
    let when = |key: &str| store.get(key).and_then(|t| t.parse::<i64>().ok());
    let young = |t: Option<i64>, limit| t.is_some_and(|t| (0..limit).contains(&(env.now - t)));
    if (file(env).exists() && young(when("countries"), MONTH))
        || young(when("countries-try"), RETRY)
    {
        return Ok(());
    }
    store.put("countries-try", &env.now.to_string())?;
    match fetch(env.fetch) {
        Ok(list) => {
            fsutil::write_atomic(&file(env), &list.pack(), 0o600)?;
            store.put("countries", &env.now.to_string())
        }
        Err(error) => {
            env.logger.warn(&format!(
                "The list of countries for the web cockpit was not fetched: {}",
                error.message()
            ));
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "2|nro|20261223|7|19821213|20261223|+0000
nro|*|ipv4|*|3|summary
ripencc|DE|ipv4|203.0.112.0|256|20100101|assigned|x|e-stats
ripencc|DE|ipv4|203.0.113.0|256|20100101|allocated|x|e-stats
arin|US|ipv4|203.0.114.0|512|20100101|allocated|x|e-stats
arin||ipv4|203.0.120.0|512||available||e-stats
apnic|JP|ipv6|2001:db8::|32|20100101|allocated|x|e-stats
iana|ZZ|ipv6|100::|8|19960801|reserved|ietf|iana";

    #[test]
    fn an_address_finds_its_country_also_after_packing() {
        let mut list = Countries::default();
        LIST.lines().for_each(|l| list.line(l));
        list.tidy();
        assert_eq!(list.v4.len(), 2, "neighbours are joined");
        let list = Countries::unpack(&list.pack()).unwrap();
        for (ip, country) in [
            ("203.0.112.0", Some("DE")),
            ("203.0.113.255", Some("DE")),
            ("::ffff:203.0.114.1", Some("US")),
            ("203.0.116.0", None),
            ("203.0.111.255", None),
            ("2001:db8:ffff:ffff::1", Some("JP")),
            ("2001:db9::", None),
            // Shortened after 90 days: still found.
            ("2001:db8::", Some("JP")),
            ("nonsense", None),
        ] {
            assert_eq!(list.of(ip), country, "{ip}");
        }
        assert_eq!(Countries::unpack(b"AXC1\x01\0\0\0"), None);
        assert_eq!(Countries::unpack(b"other"), None);
    }

    #[test]
    fn half_a_list_is_refused() {
        let source: Fetch<'_> = &|_, take| {
            LIST.lines().for_each(take);
            Ok(())
        };
        assert!(fetch(source).is_err());
    }
}
