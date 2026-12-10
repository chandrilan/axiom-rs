//! Address validation: only a plain, public address is ever sent.

/// An IPv4 address in plain dotted form that is not loopback, private or
/// link-local. The address comes from an HTTPS service; this only keeps an
/// error page or garbage out of the update.
#[must_use]
pub fn valid_ipv4(value: &str) -> bool {
    let parts: Vec<&str> = value.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    let mut numbers = [0u32; 4];
    for (slot, part) in numbers.iter_mut().zip(&parts) {
        let plain = !part.is_empty()
            && part.len() <= 3
            && part.bytes().all(|b| b.is_ascii_digit())
            && (*part == "0" || !part.starts_with('0'));
        if !plain {
            return false;
        }
        *slot = part.parse().unwrap_or(u32::MAX);
    }
    let [a, b, c, d] = numbers;
    if a >= 224 || b > 255 || c > 255 || d > 255 {
        return false;
    }
    let reserved = a == 0
        || a == 10
        || a == 127
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168);
    !reserved
}

/// An IPv6 address in the global unicast range `2000::/3`, written in hex
/// groups with at most one `::`.
#[must_use]
pub fn valid_ipv6(value: &str) -> bool {
    let value = value.to_ascii_lowercase();
    let bytes = value.as_bytes();
    let starts_global = bytes.len() >= 5
        && matches!(bytes[0], b'2' | b'3')
        && bytes[1..4].iter().all(u8::is_ascii_hexdigit)
        && bytes[4] == b':';
    if !starts_global {
        return false;
    }
    let characters = value.bytes().all(|b| b.is_ascii_hexdigit() || b == b':');
    let trailing_single = value.ends_with(':') && !value.ends_with("::");
    if !characters || value.contains(":::") || value.matches("::").count() > 1 || trailing_single {
        return false;
    }
    let compressed = value.contains("::");
    let joined = match value.split_once("::") {
        Some((head, tail)) => format!("{head}:{tail}"),
        None => value.clone(),
    };
    let mut groups: Vec<&str> = joined.split(':').collect();
    if groups.last() == Some(&"") {
        groups.pop();
    }
    let count_ok = if compressed {
        groups.len() <= 7
    } else {
        groups.len() == 8
    };
    count_ok
        && groups
            .iter()
            .all(|g| g.is_empty() || (g.len() <= 4 && g.bytes().all(|b| b.is_ascii_hexdigit())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv4_follows_the_bash_rules() {
        for good in [
            "8.8.8.8",
            "93.184.216.34",
            "100.63.0.1",
            "100.128.0.1",
            "172.15.0.1",
            "172.32.0.1",
            "223.255.255.255",
        ] {
            assert!(valid_ipv4(good), "{good}");
        }
        for bad in [
            "",
            "1.2.3",
            "1.2.3.4.5",
            "01.2.3.4",
            "1.2.3.04",
            "0.1.2.3",
            "10.0.0.1",
            "127.0.0.1",
            "100.64.0.1",
            "100.127.255.255",
            "169.254.1.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "224.0.0.1",
            "256.1.1.1",
            "1.2.3.256",
            "1.2.3.1000",
            "a.b.c.d",
            "1.2.3.4 ",
            "<html>",
        ] {
            assert!(!valid_ipv4(bad), "{bad}");
        }
    }

    #[test]
    fn ipv6_must_be_global_and_well_formed() {
        for good in [
            "2001:db8::1",
            "2a02:8071:1234:5678:9abc:def0:1234:5678",
            "2001:DB8::1",
            "3fff::1",
            "2001:db8::",
        ] {
            assert!(valid_ipv6(good), "{good}");
        }
        for bad in [
            "",
            "::1",
            "fe80::1",
            "fd00::1",
            "2001",
            "2001:db8",
            "2001:db8:::1",
            "2001::db8::1",
            "2001:db8::1:",
            "2001:db8:1:2:3:4:5:6:7",
            "2001:db8:1:2:3:4:5",
            "2001:db8::g",
            "2001:db8::12345",
            "2001:db8:1:2:3:4:5:6::",
            "2001:db8::1%eth0",
        ] {
            assert!(!valid_ipv6(bad), "{bad}");
        }
    }
}
