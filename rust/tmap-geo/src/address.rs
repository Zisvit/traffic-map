//! Address parsing, IPv4-mapped IPv6 handling and the local-network list.
//!
//! The list of local networks is explicit on purpose: the CGNAT range
//! (`100.64.0.0/10`, where Tailscale lives) has to count as local
//! regardless of the Python release a past version of the code ran on.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Parse an address, ignoring surrounding whitespace.
pub(crate) fn parse(text: &str) -> Option<IpAddr> {
    text.trim().parse::<IpAddr>().ok()
}

/// Return the IPv4 address hidden in an IPv4-mapped IPv6 address.
pub(crate) fn unmap(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(address),
        IpAddr::V4(_) => address,
    }
}

/// Tell whether an address belongs to one of the local networks.
pub(crate) fn in_local_net(address: IpAddr) -> bool {
    match unmap(address) {
        IpAddr::V4(v4) => in_local_v4(v4),
        IpAddr::V6(v6) => in_local_v6(v6),
    }
}

fn in_local_v4(address: Ipv4Addr) -> bool {
    let value = u32::from(address);
    (value >> 24) == 0 // 0.0.0.0/8
        || (value >> 24) == 10 // 10.0.0.0/8
        || (value >> 22) == 0b0110_0100_01 // 100.64.0.0/10
        || (value >> 24) == 127 // 127.0.0.0/8
        || (value >> 16) == 0xA9FE // 169.254.0.0/16
        || (value >> 20) == 0xAC1 // 172.16.0.0/12
        || (value >> 16) == 0xC0A8 // 192.168.0.0/16
        || (value >> 28) == 0xE // 224.0.0.0/4
        || value == u32::MAX // 255.255.255.255/32
}

fn in_local_v6(address: Ipv6Addr) -> bool {
    let octets = address.octets();
    address.is_unspecified() // ::/128
        || address == Ipv6Addr::LOCALHOST // ::1/128
        || (octets[0] >> 1) == 0x7E // fc00::/7
        || (u16::from_be_bytes([octets[0], octets[1]]) >> 6) == 0x3FA // fe80::/10
        || octets[0] == 0xFF // ff00::/8
}

/// Tell whether an address stays off the map.
///
/// A malformed address counts as local: it cannot be resolved, so it is
/// unusable anyway.  An IPv4-mapped IPv6 address is classified like the
/// IPv4 address it hides.
pub fn is_local(ip: &str) -> bool {
    match parse(ip) {
        Some(address) => in_local_net(address),
        None => true,
    }
}

/// Return the text of an address with IPv4-mapped IPv6 unmapped.
///
/// Every other address keeps the text it came with, after trimming: the
/// databases are asked about the same text the caller supplied.  A text
/// that is not an address is returned unchanged.
pub fn normalize(ip: &str) -> String {
    let text = ip.trim();
    match parse(text) {
        Some(address @ IpAddr::V6(_)) => match unmap(address) {
            IpAddr::V4(mapped) => mapped.to_string(),
            IpAddr::V6(_) => text.to_owned(),
        },
        _ => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::{in_local_net, is_local, normalize, parse};

    #[test]
    fn local_ranges() {
        for ip in [
            "0.1.2.3",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.1.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "224.0.0.1",
            "239.255.255.255",
            "255.255.255.255",
            "::",
            "::1",
            "fc00::1",
            "fdff::1",
            "fe80::1",
            "febf::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "not an address",
            "",
        ] {
            assert!(is_local(ip), "expected {ip} to be local");
        }
    }

    #[test]
    fn public_ranges() {
        for ip in [
            "8.8.8.8",
            "1.1.1.1",
            "100.63.255.255",
            "100.128.0.1",
            "172.15.255.255",
            "172.32.0.1",
            "223.255.255.255",
            "240.0.0.1",
            "2001:4860:4860::8888",
            "::ffff:8.8.8.8",
        ] {
            assert!(!is_local(ip), "expected {ip} to be public");
        }
    }

    #[test]
    fn normalization_keeps_original_text() {
        assert_eq!(normalize(" 8.8.8.8 "), "8.8.8.8");
        assert_eq!(normalize("::ffff:8.8.8.8"), "8.8.8.8");
        assert_eq!(normalize(" ::ffff:127.0.0.1 "), "127.0.0.1");
        assert_eq!(normalize("2001:0db8::1"), "2001:0db8::1");
        assert_eq!(normalize("garbage"), "garbage");
        assert_eq!(normalize(""), "");
    }

    #[test]
    fn local_net_check_unmaps() {
        let mapped = parse("::ffff:10.0.0.1").unwrap();
        assert!(in_local_net(mapped));
    }
}
