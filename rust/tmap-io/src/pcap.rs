//! Parser for the table printed by `tshark`, ported from
//! `collector_pcap.py`.
//!
//! The collector itself needs a child process and reader threads; only the
//! line parser is ported here.  Callers can feed it the lines of
//! `tshark -T fields`.

use tmap_core::Packet;

/// The fields of the table of `tshark`, in the order of the columns.
pub const FIELDS: [&str; 14] = [
    "frame.time_epoch",
    "ip.src",
    "ip.dst",
    "ipv6.src",
    "ipv6.dst",
    "ip.proto",
    "ipv6.nxt",
    "ip.len",
    "ipv6.plen",
    "frame.len",
    "tcp.srcport",
    "tcp.dstport",
    "udp.srcport",
    "udp.dstport",
];

/// The number of the protocol of TCP in the header of an IP packet.
const PROTO_TCP: i64 = 6;

/// The number of the protocol of UDP in the header of an IP packet.
const PROTO_UDP: i64 = 17;

/// The length of the header of an IPv6 packet, in bytes.
const IPV6_HEADER: u64 = 40;

const TS: usize = 0;
const IP_SRC: usize = 1;
const IP_DST: usize = 2;
const IPV6_SRC: usize = 3;
const IPV6_DST: usize = 4;
const IP_PROTO: usize = 5;
const IPV6_NXT: usize = 6;
const IP_LEN: usize = 7;
const IPV6_PLEN: usize = 8;
const FRAME_LEN: usize = 9;
const TCP_SRC: usize = 10;
const TCP_DST: usize = 11;
const UDP_SRC: usize = 12;
const UDP_DST: usize = 13;

/// Read one line of the table of `tshark`.
///
/// Returns `None` when the line does not hold a packet.  A broken line
/// never raises: a broken line must not stop the map.
pub fn parse_packet_line(line: &str) -> Option<Packet> {
    let parts: Vec<&str> = line.split(',').collect();
    if parts.len() < FIELDS.len() {
        return None;
    }

    let ts = as_float(parts[TS])?;

    let src = non_empty(parts[IP_SRC]).or_else(|| non_empty(parts[IPV6_SRC]))?;
    let dst = non_empty(parts[IP_DST]).or_else(|| non_empty(parts[IPV6_DST]))?;

    let proto = read_proto(&parts);
    let (src_port, dst_port) = match proto {
        "tcp" => (
            as_int(parts[TCP_SRC]).unwrap_or(0) as u16,
            as_int(parts[TCP_DST]).unwrap_or(0) as u16,
        ),
        "udp" => (
            as_int(parts[UDP_SRC]).unwrap_or(0) as u16,
            as_int(parts[UDP_DST]).unwrap_or(0) as u16,
        ),
        _ => (0, 0),
    };

    Some(Packet {
        ts,
        src: src.to_owned(),
        dst: dst.to_owned(),
        proto: proto.to_owned(),
        src_port,
        dst_port,
        size: read_size(&parts),
    })
}

/// Return the number of the protocol of a packet, if it has one.
fn protocol_number(parts: &[&str]) -> Option<i64> {
    as_int(parts[IP_PROTO]).or_else(|| as_int(parts[IPV6_NXT]))
}

/// Return the size of a packet, in bytes.
fn read_size(parts: &[&str]) -> u64 {
    if let Some(size) = as_int(parts[IP_LEN]) {
        return size as u64;
    }
    if let Some(payload) = as_int(parts[IPV6_PLEN]) {
        return IPV6_HEADER + payload as u64;
    }
    as_int(parts[FRAME_LEN]).unwrap_or(0) as u64
}

/// Return `tcp`, `udp` or `other` for a packet.
fn read_proto(parts: &[&str]) -> &'static str {
    let number = protocol_number(parts);
    if number == Some(PROTO_TCP) {
        return "tcp";
    }
    if number == Some(PROTO_UDP) {
        return "udp";
    }
    if number.is_none() {
        if non_empty(parts[TCP_SRC]).is_some() || non_empty(parts[TCP_DST]).is_some() {
            return "tcp";
        }
        if non_empty(parts[UDP_SRC]).is_some() || non_empty(parts[UDP_DST]).is_some() {
            return "udp";
        }
    }
    "other"
}

/// Return a number of a field of the table, or `None`.
fn as_float(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    text.parse::<f64>().ok()
}

/// Return a whole number of a field of the table, or `None`.
fn as_int(text: &str) -> Option<i64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    text.parse::<i64>().ok()
}

fn non_empty(text: &str) -> Option<&str> {
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_line_of_tcp() {
        let line = "1712345678.5,10.0.0.2,1.1.1.1,,,6,,60,,74,51000,443,,";
        assert_eq!(
            parse_packet_line(line),
            Some(Packet {
                ts: 1_712_345_678.5,
                src: "10.0.0.2".to_owned(),
                dst: "1.1.1.1".to_owned(),
                proto: "tcp".to_owned(),
                src_port: 51000,
                dst_port: 443,
                size: 60,
            })
        );
    }

    #[test]
    fn reads_a_line_of_udp() {
        let line = "1712345678.5,10.0.0.2,8.8.8.8,,,17,,58,,86,,,53000,53";
        let packet = parse_packet_line(line).unwrap();
        assert_eq!(packet.proto, "udp");
        assert_eq!(packet.src_port, 53000);
        assert_eq!(packet.dst_port, 53);
        assert_eq!(packet.size, 58);
        assert_eq!(packet.src, "10.0.0.2");
        assert_eq!(packet.dst, "8.8.8.8");
    }

    #[test]
    fn reads_a_line_of_ipv6() {
        let line = "1712345678.5,,,2001:db8::10,2001:db8::1,,6,,110,,52000,443,,";
        let packet = parse_packet_line(line).unwrap();
        assert_eq!(packet.src, "2001:db8::10");
        assert_eq!(packet.dst, "2001:db8::1");
        assert_eq!(packet.proto, "tcp");
        assert_eq!(packet.src_port, 52000);
        assert_eq!(packet.dst_port, 443);
        assert_eq!(packet.size, 40 + 110);
    }

    #[test]
    fn a_line_of_another_protocol_is_other() {
        let mut parts = vec!["1712345678.5", "10.0.0.2", "1.1.1.1", "", "", "1", "", "", "", "74"];
        parts.extend_from_slice(&["", "", "", ""]);
        let line = parts.join(",");
        let packet = parse_packet_line(&line).unwrap();
        assert_eq!(packet.proto, "other");
        assert_eq!(packet.src_port, 0);
        assert_eq!(packet.dst_port, 0);
        assert_eq!(packet.size, 74);
    }

    #[test]
    fn a_broken_line_is_not_a_packet() {
        assert_eq!(parse_packet_line(""), None);
        assert_eq!(parse_packet_line("not,a,packet"), None);
        assert_eq!(parse_packet_line(",,,,,,,,,,,,,"), None);
        assert_eq!(parse_packet_line("abc,10.0.0.2,1.1.1.1,,,6,,60,,74,1,2,,"), None);
    }

    #[test]
    fn the_fields_of_the_table_are_the_ones_of_the_parser() {
        assert_eq!(FIELDS.len(), 14);
        assert_eq!(FIELDS[0], "frame.time_epoch");
        assert_eq!(FIELDS[12], "udp.srcport");
        assert_eq!(FIELDS[13], "udp.dstport");
    }

    #[test]
    fn the_protocol_is_taken_from_the_ports_when_it_has_no_number() {
        // No ip.proto and no ipv6.nxt: the TCP ports reveal the protocol.
        let line = "1712345678.5,10.0.0.2,1.1.1.1,,,,,,60,74,51000,443,,";
        let packet = parse_packet_line(line).unwrap();
        assert_eq!(packet.proto, "tcp");
        assert_eq!((packet.src_port, packet.dst_port), (51000, 443));

        let line = "1712345678.5,10.0.0.2,8.8.8.8,,,,,,58,86,,,53000,53";
        let packet = parse_packet_line(line).unwrap();
        assert_eq!(packet.proto, "udp");
        assert_eq!((packet.src_port, packet.dst_port), (53000, 53));

        let line = "1712345678.5,10.0.0.2,1.1.1.1,,,,,,58,86,,,,,";
        assert_eq!(parse_packet_line(line).unwrap().proto, "other");
    }

    #[test]
    fn the_size_uses_the_frame_length_as_a_last_resort() {
        let line = "1712345678.5,10.0.0.2,1.1.1.1,,,1,,,,74,,,,";
        let packet = parse_packet_line(line).unwrap();
        assert_eq!(packet.size, 74);
    }

    #[test]
    fn missing_ports_are_zero() {
        let line = "1712345678.5,10.0.0.2,1.1.1.1,,,6,,,,74,,,,";
        let packet = parse_packet_line(line).unwrap();
        assert_eq!(packet.proto, "tcp");
        assert_eq!((packet.src_port, packet.dst_port), (0, 0));
    }

    #[test]
    fn timestamp_is_parsed_as_a_float() {
        let line = "1712345678,10.0.0.2,1.1.1.1,,,6,,60,,74,51000,443,,";
        let packet = parse_packet_line(line).unwrap();
        assert_eq!(packet.ts, 1_712_345_678.0);
    }
}
