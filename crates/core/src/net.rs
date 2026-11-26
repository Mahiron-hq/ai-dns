//! Address classification shared by settings, catalog and probe evaluation.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// True for an IPv4 address routable on the public Internet.
pub fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0
        || a == 10
        || a == 127
        || a >= 224
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        || (a == 192 && b == 88 && c == 99)
        || (a == 198 && (b == 18 || b == 19))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113))
}

/// True for a global unicast IPv6 address outside documentation, benchmarking and transition ranges.
pub fn is_public_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    let s = ip.segments();
    if s[0] & 0xe000 != 0x2000 {
        return false;
    }
    let documentation = s[0] == 0x2001 && s[1] == 0x0db8;
    let benchmarking = s[0] == 0x2001 && s[1] == 0x0002 && s[2] == 0;
    let teredo = s[0] == 0x2001 && s[1] == 0;
    let orchid = s[0] == 0x2001 && (0x0010..=0x002f).contains(&s[1]);
    let six_to_four = s[0] == 0x2002;
    let documentation_new = s[0] == 0x3fff && s[1] < 0x1000;
    !(documentation || benchmarking || teredo || orchid || six_to_four || documentation_new)
}

pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

/// Parses a dotted-quad IPv4 address strictly: four decimal octets without leading zeros.
pub fn parse_v4_strict(text: &str) -> Option<Ipv4Addr> {
    let parts: Vec<&str> = text.split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let mut octets = [0u8; 4];
    for (slot, part) in octets.iter_mut().zip(&parts) {
        if part.is_empty() || part.len() > 3 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if part.len() > 1 && part.starts_with('0') {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    Some(Ipv4Addr::from(octets))
}

/// A public IPv4 address from text, or None.
pub fn parse_public_v4(text: &str) -> Option<Ipv4Addr> {
    parse_v4_strict(text.trim()).filter(|ip| is_public_v4(*ip))
}

/// The /16 network of an IPv4 address, used to tell a proxy from the real service.
pub fn net16(ip: Ipv4Addr) -> [u8; 2] {
    let [a, b, _, _] = ip.octets();
    [a, b]
}

/// Tests whether an address lies inside a CIDR prefix of the same family.
pub fn in_prefix(ip: IpAddr, network: IpAddr, length: u8) -> bool {
    match (ip, network) {
        (IpAddr::V4(ip), IpAddr::V4(net)) if length <= 32 => {
            let mask = if length == 0 {
                0
            } else {
                u32::MAX << (32 - length)
            };
            u32::from(ip) & mask == u32::from(net) & mask
        }
        (IpAddr::V6(ip), IpAddr::V6(net)) if length <= 128 => {
            let mask = if length == 0 {
                0
            } else {
                u128::MAX << (128 - length)
            };
            u128::from(ip) & mask == u128::from(net) & mask
        }
        _ => false,
    }
}

/// Parses "a.b.c.d/n" or "x::/n".
pub fn parse_prefix(text: &str) -> Option<(IpAddr, u8)> {
    let (address, length) = text.trim().split_once('/')?;
    let address: IpAddr = address.parse().ok()?;
    let length: u8 = length.parse().ok()?;
    let max = if address.is_ipv4() { 32 } else { 128 };
    (length <= max).then_some((address, length))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v4(text: &str) -> Ipv4Addr {
        text.parse().unwrap_or(Ipv4Addr::UNSPECIFIED)
    }

    #[test]
    fn public_v4() {
        for good in [
            "1.1.1.1",
            "8.8.8.8",
            "77.88.8.8",
            "100.63.255.255",
            "100.128.0.1",
            "172.15.0.1",
            "172.32.0.1",
            "192.0.1.1",
            "198.17.0.1",
            "223.255.255.255",
        ] {
            assert!(is_public_v4(v4(good)), "{good}");
        }
        for bad in [
            "0.0.0.0",
            "10.1.2.3",
            "127.0.0.1",
            "100.64.0.1",
            "169.254.1.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "192.0.0.1",
            "192.0.2.1",
            "192.88.99.1",
            "198.18.0.1",
            "198.19.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
        ] {
            assert!(!is_public_v4(v4(bad)), "{bad}");
        }
    }

    #[test]
    fn public_v6() {
        let parse = |t: &str| t.parse::<Ipv6Addr>().unwrap_or(Ipv6Addr::UNSPECIFIED);
        assert!(is_public_v6(parse("2606:4700:4700::1111")));
        assert!(is_public_v6(parse("2a00:1450::1")));
        assert!(is_public_v6(parse("::ffff:8.8.8.8")));
        for bad in [
            "::1",
            "::",
            "fe80::1",
            "fc00::1",
            "ff02::1",
            "2001:db8::1",
            "2001:2::1",
            "2001::1",
            "2001:10::1",
            "2002::1",
            "3fff::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(!is_public_v6(parse(bad)), "{bad}");
        }
        assert!(is_public(IpAddr::V6(parse("2a00::1"))));
        assert!(!is_public(IpAddr::V4(v4("10.0.0.1"))));
    }

    #[test]
    fn strict_v4() {
        assert_eq!(parse_v4_strict("1.2.3.4"), Some(v4("1.2.3.4")));
        for bad in [
            "1.2.3",
            "1.2.3.4.5",
            "01.2.3.4",
            "1.2.3.256",
            "1.2.3.-1",
            "1.2.3.",
            "a.b.c.d",
            "1.2.3.1234",
            " 1.2.3.4",
        ] {
            assert_eq!(parse_v4_strict(bad), None, "{bad}");
        }
        assert_eq!(parse_public_v4(" 8.8.8.8 "), Some(v4("8.8.8.8")));
        assert_eq!(parse_public_v4("10.0.0.1"), None);
    }

    #[test]
    fn prefixes() {
        assert_eq!(net16(v4("142.250.1.2")), [142, 250]);
        let (net, len) =
            parse_prefix("142.250.0.0/15").unwrap_or((IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0));
        assert!(in_prefix(IpAddr::V4(v4("142.251.3.4")), net, len));
        assert!(!in_prefix(IpAddr::V4(v4("142.252.3.4")), net, len));
        assert!(in_prefix(
            IpAddr::V4(v4("9.9.9.9")),
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            0
        ));
        let (net6, len6) =
            parse_prefix("2001:4860::/32").unwrap_or((IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0));
        assert!(in_prefix(
            "2001:4860:1::5".parse().unwrap_or(net6),
            net6,
            len6
        ));
        assert!(in_prefix(
            "::1".parse().unwrap_or(net6),
            "::".parse().unwrap_or(net6),
            0
        ));
        assert!(!in_prefix(IpAddr::V4(v4("1.1.1.1")), net6, len6));
        assert!(parse_prefix("1.2.3.4/33").is_none());
        assert!(parse_prefix("1.2.3.4").is_none());
        assert!(parse_prefix("x/8").is_none());
    }
}
