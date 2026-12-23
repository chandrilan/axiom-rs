//! Where a request came from, seen from the server: itself (also its
//! containers, which reach the services over the public names), the home
//! network, or outside. At home devices use public IPv6 addresses too, so
//! the networks of the interfaces decide, not "private address".

use super::Env;
use crate::exec::Command;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::net::IpAddr;
use std::path::Path;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Server,
    Home,
    Outside,
}

/// Networks: address and length of the prefix.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Places {
    server: Vec<(IpAddr, u32)>,
    home: Vec<(IpAddr, u32)>,
}

fn bits(ip: IpAddr) -> (u128, u32) {
    match ip.to_canonical() {
        IpAddr::V4(ip) => (u128::from(ip.to_bits()), 32),
        IpAddr::V6(ip) => (ip.to_bits(), 128),
    }
}

fn holds((network, prefix): (IpAddr, u32), ip: IpAddr) -> bool {
    let ((network, size), (ip, other)) = (bits(network), bits(ip));
    size == other
        && prefix <= size
        && (prefix == 0 || (network ^ ip).checked_shr(size - prefix).unwrap_or(0) == 0)
}

fn private(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_unique_local() || ip.is_unicast_link_local(),
    }
}

impl Places {
    #[must_use]
    pub fn of(&self, ip: &str) -> Place {
        let Ok(ip) = ip.parse::<IpAddr>() else {
            return Place::Outside;
        };
        if ip.to_canonical().is_loopback() || self.server.iter().any(|n| holds(*n, ip)) {
            Place::Server
        } else if private(ip) || self.home.iter().any(|n| holds(*n, ip)) {
            Place::Home
        } else {
            Place::Outside
        }
    }

    /// Reads `ip -j addr show`: bridges of Docker and the own addresses are
    /// the server, the networks of the other interfaces are at home.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut places = Self::default();
        let list: Vec<Value> = serde_json::from_str(text).unwrap_or_default();
        for interface in &list {
            let name = interface.get("ifname").and_then(Value::as_str);
            let docker = name.is_some_and(|n| n.starts_with("br-") || n.starts_with("docker"));
            let addresses = interface.get("addr_info").and_then(Value::as_array);
            for address in addresses.into_iter().flatten() {
                let field = |key: &str| address.get(key).and_then(Value::as_str);
                let prefix = address
                    .get("prefixlen")
                    .and_then(Value::as_u64)
                    .and_then(|p| u32::try_from(p).ok());
                let (Some(ip), Some(prefix), Some("global")) = (
                    field("local").and_then(|ip| ip.parse::<IpAddr>().ok()),
                    prefix,
                    field("scope"),
                ) else {
                    continue;
                };
                if docker {
                    places.server.push((ip, prefix));
                } else {
                    places.server.push((ip, bits(ip).1));
                    places.home.push((ip, prefix));
                }
            }
        }
        places
    }

    /// Adds what `web.home` names: addresses, networks, or files with some in
    /// them (such as the list of the own changing address).
    pub fn add(&mut self, root: &Path, entries: &[String]) {
        for entry in entries {
            let text = if entry.starts_with('/') {
                std::fs::read_to_string(root.join(entry.trim_start_matches('/')))
                    .unwrap_or_default()
            } else {
                entry.clone()
            };
            self.home
                .extend(text.split_whitespace().filter_map(network));
        }
    }
}

/// `192.0.2.1` or `2001:db8::/56`.
#[must_use]
pub fn network(text: &str) -> Option<(IpAddr, u32)> {
    let (ip, prefix) = match text.split_once('/') {
        Some((ip, prefix)) => (ip, Some(prefix.parse::<u32>().ok()?)),
        None => (text, None),
    };
    let ip = ip.parse::<IpAddr>().ok()?;
    let size = bits(ip).1;
    Some((ip, prefix.unwrap_or(size))).filter(|(_, p)| (1..=size).contains(p))
}

/// The networks of this machine at the moment; the provider may change the
/// public ones every day.
#[must_use]
pub fn read(env: &Env<'_>) -> Places {
    let command = Command::new("ip", &["-j", "addr", "show"], Duration::from_secs(10));
    let mut places = env
        .runner
        .run(&command)
        .ok()
        .filter(crate::exec::Output::success)
        .map(|out| Places::parse(&out.stdout))
        .unwrap_or_default();
    places.add(env.paths.root(), &env.settings.home);
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The addresses as `ip` prints them (documentation ranges).
    const IP: &str = r#"[
      {"ifname":"lo","addr_info":[{"family":"inet","local":"127.0.0.1","prefixlen":8,"scope":"host"}]},
      {"ifname":"enp1s0","addr_info":[
        {"family":"inet","local":"192.168.1.10","prefixlen":24,"scope":"global"},
        {"family":"inet6","local":"2001:db8:0:2::10","prefixlen":64,"scope":"global"},
        {"family":"inet6","local":"fe80::1","prefixlen":64,"scope":"link"}]},
      {"ifname":"br-0123456789ab","addr_info":[
        {"family":"inet","local":"172.20.0.1","prefixlen":16,"scope":"global"},
        {"family":"inet6","local":"fd10:b1d4:f3e9:7::1","prefixlen":64,"scope":"global"}]}]"#;

    #[test]
    fn containers_home_and_outside_are_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("own"), "remote_ip 198.51.100.7\n").unwrap();
        let mut places = Places::parse(IP);
        places.add(
            dir.path(),
            &["/own".to_owned(), "2001:db8:5::/48".to_owned()],
        );
        for (ip, place) in [
            ("127.0.0.1", Place::Server),
            ("172.20.0.9", Place::Server),
            ("fd10:b1d4:f3e9:7::5", Place::Server),
            ("192.168.1.10", Place::Server),
            ("2001:db8:0:2::10", Place::Server),
            ("192.168.1.44", Place::Home),
            ("::ffff:192.168.1.44", Place::Home),
            // A phone at home has a public address of the same network.
            ("2001:db8:0:2:aaaa::1", Place::Home),
            ("198.51.100.7", Place::Home),
            ("2001:db8:5:1::1", Place::Home),
            ("2001:db8:0:3::1", Place::Outside),
            ("203.0.113.9", Place::Outside),
            ("nonsense", Place::Outside),
        ] {
            assert_eq!(places.of(ip), place, "{ip}");
        }
    }

    #[test]
    fn a_network_of_everything_is_a_mistake() {
        assert_eq!(network("0.0.0.0/0"), None);
        assert_eq!(network("192.0.2.0/33"), None);
        assert!(network("192.0.2.0/24").is_some());
    }
}
