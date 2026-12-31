//! The city of an address (V-707), from the database `CrowdSec` keeps on the
//! server (`MaxMind` DB format). Only the few bytes of each lookup are read,
//! and nobody learns which address was looked up.

use std::fs::File;
use std::net::IpAddr;
use std::os::unix::fs::FileExt;
use std::path::Path;

/// Where `CrowdSec` keeps it, below the root.
pub const FILE: &str = "var/lib/crowdsec/data/GeoLite2-City.mmdb";
/// Stands before the description of the database, near its end.
const MARK: &[u8] = b"\xab\xcd\xefMaxMind.com";
/// Deeper than any real record; a broken one can point at itself.
const DEPTH: u8 = 16;

/// One value of the database, as far as it is wanted here.
#[derive(Debug)]
enum Data {
    Text(String),
    Number(u64),
    Map(Vec<(String, Data)>),
    Other,
}

impl Data {
    fn get(&self, key: &str) -> Option<&Data> {
        match self {
            Data::Map(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn number(&self, key: &str) -> Option<u64> {
        match self.get(key)? {
            Data::Number(n) => Some(*n),
            _ => None,
        }
    }

    fn text(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Data::Text(t) => Some(t),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct Cities {
    file: File,
    nodes: u64,
    /// Bits of one of the two records of a node.
    record: u64,
    v6: bool,
}

impl Cities {
    /// `None`: no file, or not such a database.
    #[must_use]
    pub fn open(path: &Path) -> Option<Self> {
        let file = File::open(path).ok()?;
        let length = file.metadata().ok()?.len();
        let from = length.saturating_sub(128 * 1024);
        let mut tail = vec![0; usize::try_from(length - from).ok()?];
        file.read_exact_at(&mut tail, from).ok()?;
        let mark = tail.windows(MARK.len()).rposition(|w| w == MARK)?;
        let start = from + u64::try_from(mark + MARK.len()).ok()?;
        let mut cities = Cities {
            file,
            nodes: 0,
            record: 0,
            v6: false,
        };
        let (about, _) = cities.value(start, start, DEPTH)?;
        cities.nodes = about.number("node_count")?;
        cities.record = about.number("record_size")?;
        cities.v6 = about.number("ip_version")? == 6;
        matches!(cities.record, 24 | 28 | 32).then_some(cities)
    }

    fn bytes<const N: usize>(&self, at: u64) -> Option<[u8; N]> {
        let mut found = [0; N];
        self.file.read_exact_at(&mut found, at).ok()?;
        Some(found)
    }

    /// A whole number of `n` bytes.
    fn whole(&self, at: u64, n: u64) -> Option<u64> {
        let mut found = 0;
        for i in 0..n {
            found = found << 8 | u64::from(self.bytes::<1>(at + i)?[0]);
        }
        Some(found)
    }

    /// One side of a node of the search tree.
    fn next(&self, node: u64, right: bool) -> Option<u64> {
        let at = node * self.record / 4;
        let side = u64::from(right);
        match self.record {
            24 => self.whole(at + 3 * side, 3),
            32 => self.whole(at + 4 * side, 4),
            _ => {
                let middle = u64::from(self.bytes::<1>(at + 3)?[0]);
                let high = if right { middle & 0x0f } else { middle >> 4 };
                Some(high << 24 | self.whole(at + 4 * side, 3)?)
            }
        }
    }

    /// The value at `at` and where the next one begins; pointers count from
    /// `base`.
    fn value(&self, at: u64, base: u64, depth: u8) -> Option<(Data, u64)> {
        let depth = depth.checked_sub(1)?;
        let [control] = self.bytes(at)?;
        let mut at = at + 1;
        let mut kind = control >> 5;
        let mut size = u64::from(control & 0x1f);
        if kind == 1 {
            let n = (size >> 3) + 1;
            let rest = self.whole(at, n)?;
            let pointer = match n {
                1 => (size & 7) << 8 | rest,
                2 => ((size & 7) << 16 | rest) + 2048,
                3 => ((size & 7) << 24 | rest) + 526_336,
                _ => rest,
            };
            let (found, _) = self.value(base + pointer, base, depth)?;
            return Some((found, at + n));
        }
        if kind == 0 {
            kind = self.bytes::<1>(at)?[0].checked_add(7)?;
            at += 1;
        }
        if size >= 29 {
            let n = size - 28;
            size = self.whole(at, n)? + [29, 285, 65_821][usize::try_from(n - 1).ok()?];
            at += n;
        }
        match kind {
            2 => {
                let mut text = vec![0; usize::try_from(size.min(4096)).ok()?];
                self.file.read_exact_at(&mut text, at).ok()?;
                Some((Data::Text(String::from_utf8(text).ok()?), at + size))
            }
            5 | 6 | 9 => Some((Data::Number(self.whole(at, size.min(8))?), at + size)),
            7 => {
                let mut pairs = Vec::new();
                for _ in 0..size.min(256) {
                    let (Data::Text(key), next) = self.value(at, base, depth)? else {
                        return None;
                    };
                    let (found, next) = self.value(next, base, depth)?;
                    pairs.push((key, found));
                    at = next;
                }
                Some((Data::Map(pairs), at))
            }
            11 => {
                for _ in 0..size.min(256) {
                    at = self.value(at, base, depth)?.1;
                }
                Some((Data::Other, at))
            }
            // A truth value has no bytes of its own.
            14 => Some((Data::Other, at)),
            _ => Some((Data::Other, at + size)),
        }
    }

    /// The name of the city in English and German.
    #[must_use]
    pub fn of(&self, ip: &str) -> Option<[String; 2]> {
        let (bits, length) = match ip.parse::<IpAddr>().ok()?.to_canonical() {
            // In a tree of IPv6, IPv4 stands behind 96 zeros.
            IpAddr::V4(ip) => (u128::from(ip.to_bits()), if self.v6 { 128 } else { 32 }),
            IpAddr::V6(ip) if self.v6 => (ip.to_bits(), 128),
            IpAddr::V6(_) => return None,
        };
        let mut node = 0;
        for i in (0..length).rev() {
            if node >= self.nodes {
                break;
            }
            node = self.next(node, bits >> i & 1 == 1)?;
        }
        // The data follows the tree behind 16 zeros; `nodes` itself says
        // that there is none.
        let offset = node.checked_sub(self.nodes + 16)?;
        let base = self.nodes * self.record / 4 + 16;
        let (found, _) = self.value(base + offset, base, DEPTH)?;
        let names = found.get("city")?.get("names")?;
        let english = names.text("en")?;
        let german = names.text("de").unwrap_or(english);
        Some([english.to_owned(), german.to_owned()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str) -> Vec<u8> {
        let mut out = vec![0x40 | u8::try_from(t.len()).unwrap()];
        out.extend(t.bytes());
        out
    }

    fn map(pairs: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut out = vec![0xe0 | u8::try_from(pairs.len()).unwrap()];
        for (key, value) in pairs {
            out.extend(text(key));
            out.extend(value);
        }
        out
    }

    /// A database of IPv4 with one node: addresses that begin with a zero
    /// lie in a city, the others nowhere.
    fn database() -> Vec<u8> {
        let number = |n: u8| vec![0xc1, n];
        // Node 0: the left side points at the data, the right one at nothing.
        let mut out = vec![0, 0, 17, 0, 0, 1];
        out.extend([0; 16]);
        // The record of the data begins with a name the city then points at.
        let mut data = map(&[("city", map(&[("names", map(&[("en", text("Munich"))]))]))]);
        let german = data.len();
        data.extend(text("München"));
        let city = map(&[(
            "names",
            map(&[
                ("en", text("Munich")),
                ("de", vec![0x20, u8::try_from(german).unwrap()]),
            ]),
        )]);
        let record = map(&[("city", city)]);
        let at = data.len();
        data.extend(record);
        out[2] = u8::try_from(17 + at).unwrap();
        out.extend(data);
        out.extend(MARK);
        out.extend(map(&[
            ("node_count", number(1)),
            ("record_size", number(24)),
            ("ip_version", number(4)),
        ]));
        out
    }

    #[test]
    fn the_city_of_an_address_is_read_from_the_database() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("city.mmdb");
        std::fs::write(&file, database()).unwrap();
        let cities = Cities::open(&file).unwrap();
        assert_eq!(
            cities.of("10.0.0.1"),
            Some(["Munich".to_owned(), "München".to_owned()])
        );
        assert_eq!(cities.of("192.0.2.1"), None);
        assert_eq!(cities.of("::1"), None);
        assert_eq!(cities.of("no address"), None);
        std::fs::write(&file, "something else").unwrap();
        assert!(Cities::open(&file).is_none());
        assert!(Cities::open(&dir.path().join("missing")).is_none());
    }
}
