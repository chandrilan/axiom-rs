//! Which ports of the server are open, seen from the Pi (V-346): once a day,
//! when there is nothing to fetch. The server names the ports that listen
//! there; a few well-known ones are tried as well, because a router can pass
//! them on to another machine. Only TCP: UDP does not say whether it is open.

use super::Pi;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::ErrorKind;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

/// A little less than a day, so that the check does not wander.
const EVERY: i64 = 86_400 - 1800;
/// After every closed port. `CrowdSec` and others take fast tries of many
/// closed ports for an attack and would lock out the Pi.
const PAUSE: Duration = Duration::from_secs(6);
const WAIT: Duration = Duration::from_secs(4);
/// No longer list is taken from the server.
const MOST: usize = 100;

/// Remote access, files, databases, administration.
const KNOWN: [u16; 28] = [
    21, 22, 23, 25, 53, 80, 110, 139, 143, 443, 445, 465, 587, 993, 1883, 2375, 3000, 3306, 3389,
    5432, 5900, 6379, 8000, 8006, 8080, 8443, 9000, 9090,
];

/// Host, port, whether over IPv6 → open; `None` if there is no way there.
pub type Knock<'a> = &'a dyn Fn(&str, u16, bool) -> Option<bool>;

/// The [`Knock`] of the real world: connects and hangs up at once.
#[must_use]
pub fn knock(host: &str, port: u16, six: bool) -> Option<bool> {
    let address = (host, port)
        .to_socket_addrs()
        .ok()?
        .find(|a: &SocketAddr| a.is_ipv6() == six)?;
    match TcpStream::connect_timeout(&address, WAIT) {
        Ok(_) => Some(true),
        Err(e)
            if matches!(
                e.kind(),
                ErrorKind::NetworkUnreachable | ErrorKind::AddrNotAvailable
            ) =>
        {
            None
        }
        Err(_) => Some(false),
    }
}

/// `22,80,443`; anything else in it is left out.
#[must_use]
pub fn list(text: &str) -> BTreeSet<u16> {
    text.split(',')
        .filter_map(|p| p.parse().ok())
        .filter(|p| *p > 0)
        .take(MOST)
        .collect()
}

impl Pi<'_> {
    /// Tries the ports and tells the server. Never a failure of the pull.
    pub(super) fn look_at_ports(&self, listening: &BTreeSet<u16>) {
        let now = (self.clock)();
        let stamp = self.at("var/lib/offsite-pull/last-ports");
        let last = std::fs::read_to_string(&stamp)
            .ok()
            .and_then(|t| t.trim().parse::<i64>().ok());
        if last.is_some_and(|t| (0..EVERY).contains(&(now - t))) {
            return;
        }
        let _ = crate::fsutil::create_private_dir(&self.at("var/lib/offsite-pull"));
        // Before the work: a check that breaks off is not begun again at once.
        if crate::fsutil::write_atomic(&stamp, format!("{now}\n").as_bytes(), 0o600).is_err() {
            return;
        }
        // The target may be a name from the configuration of ssh.
        let target = &self.link.target;
        let host = self
            .text("ssh", &self.ssh_args(&["-G", target]), 30)
            .and_then(|t| {
                t.lines()
                    .find_map(|l| l.strip_prefix("hostname ").map(str::to_owned))
            })
            .unwrap_or_else(|| target.rsplit('@').next().unwrap_or(target).to_owned());
        let mut wanted = listening.clone();
        wanted.extend(KNOWN);
        wanted.extend(self.link.port.parse::<u16>());
        self.step(&format!(
            "trying {} ports of the server from here",
            wanted.len()
        ));
        // IPv4, IPv6: the open ones, `None` without a way there.
        let mut open = [Some(Vec::new()), Some(Vec::new())];
        for port in &wanted {
            let mut closed = false;
            for (six, found) in open.iter_mut().enumerate() {
                let Some(ports) = found else { continue };
                match (self.knock)(&host, *port, six == 1) {
                    Some(true) => ports.push(port.to_string()),
                    Some(false) => closed = true,
                    None => *found = None,
                }
            }
            if closed {
                (self.sleep)(PAUSE);
            }
        }
        let [four, six] = open;
        if four.is_none() && six.is_none() {
            (self.say)("offsite-pull: the ports of the server could not be tried.");
            return;
        }
        let mut request = format!("{}checked={}", crate::offsite::PORTS, wanted.len());
        for (name, found) in [("v4", four), ("v6", six)] {
            if let Some(list) = found {
                let _ = write!(request, " {name}={}", list.join(","));
            }
        }
        let _ = self.run("ssh", &self.ssh_args(&[target, &request]), 90);
    }
}
