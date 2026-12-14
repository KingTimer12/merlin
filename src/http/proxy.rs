//! Client address behind reverse proxies.
//!
//! `X-Forwarded-For` is only believed when the direct peer is a configured
//! trusted proxy (`MERLIN_TRUSTED_PROXIES`); otherwise any client could forge
//! it to dodge the brute-force lockout or lock out someone else. The header
//! is read right to left, skipping trusted hops, and the first untrusted
//! address is the client.

use std::net::IpAddr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cidr {
    net: IpAddr,
    len: u8,
}

impl Cidr {
    /// `10.0.0.0/8`, `::1`, `192.168.1.10` (a bare address is a /32 or /128).
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let (ip, len) = match s.split_once('/') {
            Some((ip, len)) => (ip.parse::<IpAddr>().ok()?, Some(len.parse::<u8>().ok()?)),
            None => (s.parse::<IpAddr>().ok()?, None),
        };
        let max = if ip.is_ipv4() { 32 } else { 128 };
        let len = len.unwrap_or(max);
        (len <= max).then_some(Self { net: ip, len })
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        let ip = canonical(ip);
        match (canonical(self.net), ip) {
            (IpAddr::V4(n), IpAddr::V4(a)) => prefix_eq(&n.octets(), &a.octets(), self.len.min(32)),
            (IpAddr::V6(n), IpAddr::V6(a)) => prefix_eq(&n.octets(), &a.octets(), self.len),
            _ => false,
        }
    }
}

/// IPv4-mapped IPv6 (`::ffff:1.2.3.4`) is treated as the IPv4 address.
fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    }
}

fn prefix_eq(a: &[u8], b: &[u8], bits: u8) -> bool {
    let (full, rest) = ((bits / 8) as usize, bits % 8);
    if a[..full] != b[..full] {
        return false;
    }
    rest == 0 || {
        let mask = 0xffu8 << (8 - rest);
        a[full] & mask == b[full] & mask
    }
}

/// Parse a comma-separated list; returns the bad entries as errors.
pub fn parse_list(s: &str) -> Result<Vec<Cidr>, Vec<String>> {
    let (mut ok, mut bad) = (Vec::new(), Vec::new());
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        match Cidr::parse(part) {
            Some(c) => ok.push(c),
            None => bad.push(part.to_owned()),
        }
    }
    if bad.is_empty() { Ok(ok) } else { Err(bad) }
}

/// The real client address for a request from `peer` carrying the given
/// `X-Forwarded-For` value(s).
pub fn client_ip<'a>(
    peer: IpAddr,
    forwarded: impl IntoIterator<Item = &'a str>,
    trusted: &[Cidr],
) -> IpAddr {
    let is_trusted = |ip: IpAddr| trusted.iter().any(|c| c.contains(ip));
    if !is_trusted(peer) {
        return canonical(peer);
    }
    let hops: Vec<&str> = forwarded
        .into_iter()
        .flat_map(|h| h.split(','))
        .map(str::trim)
        .collect();
    let mut client = peer;
    for hop in hops.iter().rev() {
        // Garbage in the chain: stop at the last address we could trust.
        let Ok(ip) = hop.parse::<IpAddr>() else {
            break;
        };
        client = ip;
        if !is_trusted(ip) {
            break;
        }
    }
    canonical(client)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn cidr_matching() {
        let c = Cidr::parse("10.0.0.0/8").unwrap();
        assert!(c.contains(ip("10.1.2.3")));
        assert!(!c.contains(ip("11.0.0.1")));
        assert!(c.contains(ip("::ffff:10.9.9.9")), "mapped IPv4");
        let c = Cidr::parse("172.16.0.0/12").unwrap();
        assert!(c.contains(ip("172.31.255.1")));
        assert!(!c.contains(ip("172.32.0.1")));
        assert!(Cidr::parse("::1").unwrap().contains(ip("::1")));
        assert!(Cidr::parse("fd00::/8").unwrap().contains(ip("fd12::5")));
        assert!(Cidr::parse("0.0.0.0/0").unwrap().contains(ip("8.8.8.8")));
        assert!(Cidr::parse("10.0.0.0/33").is_none());
        assert!(Cidr::parse("nope").is_none());
        assert_eq!(
            parse_list("127.0.0.1, x, 10.0.0.0/8"),
            Err(vec!["x".into()])
        );
    }

    #[test]
    fn untrusted_peer_cannot_spoof() {
        let trusted = parse_list("127.0.0.1").unwrap();
        let got = client_ip(ip("203.0.113.9"), ["1.2.3.4"], &trusted);
        assert_eq!(got, ip("203.0.113.9"));
    }

    #[test]
    fn trusted_chain_is_walked_right_to_left() {
        let trusted = parse_list("127.0.0.1,10.0.0.0/8").unwrap();
        // Client forged the first entry; the proxies appended the real one.
        let got = client_ip(
            ip("127.0.0.1"),
            ["6.6.6.6, 198.51.100.7", "10.0.0.2"],
            &trusted,
        );
        assert_eq!(got, ip("198.51.100.7"));
        // No header: the proxy itself.
        assert_eq!(client_ip(ip("127.0.0.1"), [], &trusted), ip("127.0.0.1"));
        // Garbage hop stops the walk at the last trusted address.
        assert_eq!(
            client_ip(ip("127.0.0.1"), ["9.9.9.9, junk"], &trusted),
            ip("127.0.0.1")
        );
    }
}
