//! Parser for the output of `ss -t -u -a -i -n -p`.
//!
//! Ported from `trafficmap/collector_ss.py`.  Only the parsing is ported;
//! running `ss` itself is left to the caller (see `tmap-dump`).

use tmap_core::SocketRow;

/// Addresses that stand for every address or for no address at all.
const WILDCARD_HOSTS: [&str; 3] = ["0.0.0.0", "::", "*"];

/// States of a socket that carry no live flow.
const SKIPPED_STATES: [&str; 2] = ["LISTEN", "TIME-WAIT"];

/// The first words of the header of the table.
const HEADER_WORDS: [&str; 2] = ["netid", "state"];

/// The parts of a socket line that do not come from the counters.
#[derive(Clone, Debug)]
struct Fields {
    proto: String,
    state: String,
    local: (String, u16),
    remote: (String, u16),
    process: Option<String>,
    pid: Option<i64>,
}

/// Read the sockets of an `ss` output.
///
/// The header of the table, the listening sockets, the sockets without a
/// peer and the closed ones are left out.  A line that cannot be read is
/// skipped instead of raising.
pub fn parse_sockets(text: &str) -> Vec<SocketRow> {
    let mut rows: Vec<SocketRow> = Vec::new();
    let mut fields: Option<Fields> = None;
    let mut counters: Vec<String> = Vec::new();

    for raw in text.lines() {
        if raw.trim().is_empty() {
            continue;
        }
        if raw.chars().next().is_some_and(char::is_whitespace) {
            // An indented line carries the counters of the socket above.
            if fields.is_some() {
                counters.push(raw.to_owned());
            }
            continue;
        }

        if let Some(previous) = fields.take() {
            rows.push(build(previous, &counters));
            counters.clear();
        }

        let first = raw.split_whitespace().next().unwrap_or("");
        if HEADER_WORDS.contains(&first.to_lowercase().as_str()) {
            // The header of the table.
            continue;
        }

        fields = read_line(raw);
    }

    if let Some(last) = fields {
        rows.push(build(last, &counters));
    }
    rows
}

/// Read one socket line, or return `None` when it is not one.
fn read_line(line: &str) -> Option<Fields> {
    // The Python regex is:
    //   ^(tcp|udp)\s+(\S+)\s+\S+\s+\S+\s+(\S+)\s+(\S+)(.*)$
    let tokens = tokens_with_spans(line);
    if tokens.len() < 6 {
        return None;
    }
    // The regex is anchored at the start of the line and matches only
    // lowercase "tcp" or "udp".
    if tokens[0].1 != 0 || (tokens[0].0 != "tcp" && tokens[0].0 != "udp") {
        return None;
    }

    let proto = tokens[0].0.to_lowercase();
    let state = tokens[1].0.to_uppercase();
    let local = split_addr(tokens[4].0)?;
    let remote = split_addr(tokens[5].0)?;

    if SKIPPED_STATES.contains(&state.as_str()) {
        return None;
    }
    if WILDCARD_HOSTS.contains(&remote.0.as_str()) {
        return None;
    }

    // `rest` is everything that follows the peer token.
    let rest = &line[tokens[5].2..];
    let (process, pid) = read_process(rest);
    Some(Fields {
        proto,
        state,
        local,
        remote,
        process,
        pid,
    })
}

/// Build the row of a socket from its line and its counters.
fn build(fields: Fields, counters: &[String]) -> SocketRow {
    let (sent, received) = read_counters(counters);
    let pid_text = match fields.pid {
        Some(pid) => pid.to_string(),
        None => "None".to_owned(),
    };
    let key = format!(
        "{}|{}:{}|{}:{}|{}",
        fields.proto, fields.local.0, fields.local.1, fields.remote.0, fields.remote.1, pid_text
    );
    SocketRow {
        proto: fields.proto,
        local: fields.local,
        remote: fields.remote,
        state: fields.state,
        pid: fields.pid,
        process: fields.process,
        bytes_sent: sent,
        bytes_received: received,
        key,
    }
}

/// Split an address of a socket into its host and its port.
///
/// The host may be an IPv4 address, an IPv6 address in brackets or a name
/// with a zone on it; the zone is dropped.  A port of `*` means that
/// there is no port and is read as zero.
fn split_addr(text: &str) -> Option<(String, u16)> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }

    let (host, port_text) = if text.starts_with('[') {
        let end = text.find(']')?;
        let host = &text[1..end];
        let tail = &text[end + 1..];
        if !tail.starts_with(':') {
            return None;
        }
        (host, &tail[1..])
    } else {
        let index = text.rfind(':')?;
        (&text[..index], &text[index + 1..])
    };

    let host = match host.find('%') {
        Some(zone) => &host[..zone],
        None => host,
    };
    if host.is_empty() {
        return None;
    }

    if port_text == "*" {
        return Some((host.to_owned(), 0));
    }
    let port: i64 = port_text.parse().ok()?;
    if !(0..=65535).contains(&port) {
        return None;
    }
    Some((host.to_owned(), port as u16))
}

/// Read the process column of a socket line.  The first entry wins.
fn read_process(text: &str) -> (Option<String>, Option<i64>) {
    const NEEDLE: &str = "users:((";
    for (index, _) in text.match_indices(NEEDLE) {
        let after = &text[index + NEEDLE.len()..];
        if let Some((name, pid)) = read_process_quoted(after) {
            return (name, Some(pid));
        }
        if let Some((name, pid)) = read_process_bare(after) {
            return (name, Some(pid));
        }
    }
    (None, None)
}

/// Try the quoted form: `users:(("curl",pid=100, ...`.
fn read_process_quoted(after: &str) -> Option<(Option<String>, i64)> {
    if !after.starts_with('"') {
        return None;
    }
    // `[^"]*` cannot cross a quote, so the closing quote is the first
    // one after the opening quote.
    let close = after[1..].find('"')? + 1;
    let name = &after[1..close];
    let rest = &after[close + 1..];
    if !rest.starts_with(',') {
        return None;
    }
    let pid = read_pid_suffix(&rest[1..])?;
    Some((non_empty(name), pid))
}

/// Try the bare form: `users:(curl,pid=100, ...`.
fn read_process_bare(after: &str) -> Option<(Option<String>, i64)> {
    let comma = after.find(',')?;
    let name = &after[..comma];
    let pid = read_pid_suffix(&after[comma + 1..])?;
    Some((non_empty(name), pid))
}

/// Match `\s*pid=(\d+)` at the start of `rest`.
fn read_pid_suffix(rest: &str) -> Option<i64> {
    let rest = rest.trim_start_matches(char::is_whitespace);
    let digits = rest.strip_prefix("pid=")?;
    let mut end = 0;
    for (index, ch) in digits.char_indices() {
        if ch.is_ascii_digit() {
            end = index + ch.len_utf8();
        } else {
            break;
        }
    }
    if end == 0 {
        return None;
    }
    digits[..end].parse::<i64>().ok()
}

fn non_empty(text: &str) -> Option<String> {
    if text.is_empty() {
        None
    } else {
        Some(text.to_owned())
    }
}

/// Read the byte counters of the indented lines of a socket.
fn read_counters(lines: &[String]) -> (Option<u64>, Option<u64>) {
    let mut sent = None;
    let mut received = None;
    for line in lines {
        for (name, value) in find_counters(line) {
            if name == "sent" {
                sent = Some(value);
            } else {
                received = Some(value);
            }
        }
    }
    (sent, received)
}

/// The equivalent of `\bbytes_(sent|received):(\d+)\b` `findall`.
fn find_counters(line: &str) -> Vec<(&'static str, u64)> {
    let mut found = Vec::new();
    for (index, _) in line.match_indices("bytes_") {
        let after = &line[index..];
        let (name, digits) = if let Some(rest) = after.strip_prefix("bytes_sent:") {
            ("sent", rest)
        } else if let Some(rest) = after.strip_prefix("bytes_received:") {
            ("received", rest)
        } else {
            continue;
        };
        // The `\b` before "bytes_" requires a non-word character (or the
        // start of the line) just before it.
        if let Some(previous) = line[..index].chars().next_back() {
            if is_word_char(previous) {
                continue;
            }
        }
        let mut end = 0;
        for (offset, ch) in digits.char_indices() {
            if ch.is_ascii_digit() {
                end = offset + ch.len_utf8();
            } else {
                break;
            }
        }
        if end == 0 {
            continue;
        }
        // The trailing `\b` rejects values with a suffix such as `15M`.
        if let Some(next) = digits[end..].chars().next() {
            if is_word_char(next) {
                continue;
            }
        }
        if let Ok(value) = digits[..end].parse::<u64>() {
            found.push((name, value));
        }
    }
    found
}

fn is_word_char(ch: char) -> bool {
    ch == '_' || ch.is_ascii_alphanumeric()
}

/// Split a line into whitespace-delimited tokens with their byte spans.
fn tokens_with_spans(line: &str) -> Vec<(&str, usize, usize)> {
    let mut tokens = Vec::new();
    let mut iter = line.char_indices().peekable();
    while let Some(&(start, ch)) = iter.peek() {
        if ch.is_whitespace() {
            iter.next();
            continue;
        }
        let mut end = start + ch.len_utf8();
        iter.next();
        while let Some(&(offset, next)) = iter.peek() {
            if next.is_whitespace() {
                break;
            }
            end = offset + next.len_utf8();
            iter.next();
        }
        tokens.push((&line[start..end], start, end));
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../../../tests/fixtures/ss_tinup.txt");

    const HEADER: &str =
        "Netid State      Recv-Q Send-Q     Local Address:Port     Peer Address:Port Process\n";

    #[test]
    fn parses_ipv4_with_process() {
        let rows = parse_sockets(FIXTURE);
        let row = rows
            .iter()
            .find(|r| r.remote.1 == 443 && r.process.as_deref() == Some("curl"))
            .unwrap();
        assert_eq!(row.bytes_sent, Some(1200));
        assert_eq!(row.bytes_received, Some(9000));
        assert_eq!(row.proto, "tcp");
        assert_eq!(row.pid, Some(100));
    }

    #[test]
    fn parses_ipv6() {
        let rows = parse_sockets(FIXTURE);
        let row = rows.iter().find(|r| r.remote.0.contains(':')).unwrap();
        assert_eq!(row.remote, ("2001:db8::1".to_owned(), 443));
        assert_eq!(row.local, ("2001:db8::1".to_owned(), 51001));
        assert_eq!(row.bytes_sent, Some(4096));
        assert_eq!(row.bytes_received, Some(2048));
        assert_eq!(row.process.as_deref(), Some("wget"));
    }

    #[test]
    fn skips_listen_and_wildcard() {
        for row in parse_sockets(FIXTURE) {
            assert_ne!(row.state, "LISTEN");
            assert!(!WILDCARD_HOSTS.contains(&row.remote.0.as_str()));
        }
    }

    #[test]
    fn header_is_not_a_socket() {
        let rows = parse_sockets(FIXTURE);
        assert_eq!(rows.len(), 5);
        assert!(rows.iter().all(|r| r.proto == "tcp" || r.proto == "udp"));
        assert!(rows.iter().all(|r| r.state != "Recv-Q" && r.state != "Send-Q"));
    }

    #[test]
    fn udp_row_has_no_counters() {
        let udp: Vec<_> = parse_sockets(FIXTURE)
            .into_iter()
            .filter(|r| r.proto == "udp")
            .collect();
        assert_eq!(udp.len(), 1);
        assert!(udp.iter().all(|r| r.bytes_sent.is_none()));
        assert!(udp.iter().all(|r| r.bytes_received.is_none()));
    }

    #[test]
    fn row_without_process_has_no_pid() {
        let rows = parse_sockets(FIXTURE);
        let row = rows
            .iter()
            .find(|r| r.remote == ("199.165.136.101".to_owned(), 443))
            .unwrap();
        assert_eq!(row.pid, None);
        assert_eq!(row.process, None);
        assert_eq!(row.bytes_sent, Some(1_094_493));
        assert_eq!(row.bytes_received, Some(135_460));
    }

    #[test]
    fn zone_is_stripped() {
        let rows = parse_sockets(FIXTURE);
        let row = rows.iter().find(|r| r.proto == "udp").unwrap();
        assert_eq!(row.local, ("192.168.170.189".to_owned(), 68));
        assert_eq!(row.remote, ("192.168.170.1".to_owned(), 67));
    }

    #[test]
    fn key_format() {
        let rows = parse_sockets(FIXTURE);
        let row = rows
            .iter()
            .find(|r| r.process.as_deref() == Some("curl"))
            .unwrap();
        assert_eq!(row.key, "tcp|10.0.0.2:51000|1.1.1.1:443|100");
        let without = rows
            .iter()
            .find(|r| r.process.is_none() && r.proto == "tcp")
            .unwrap();
        assert_eq!(
            without.key,
            "tcp|192.168.170.189:50376|199.165.136.101:443|None"
        );
    }

    #[test]
    fn garbage_line_is_skipped() {
        let text = format!(
            "{FIXTURE}this is not a socket line\n\tand not counters either\n"
        );
        let rows = parse_sockets(&text);
        assert_eq!(rows.len(), 5);
        assert!(rows
            .iter()
            .any(|r| r.key == "tcp|10.0.0.2:51000|1.1.1.1:443|100"));
        assert!(!rows.iter().any(|r| r.key.contains("not a socket line")));
    }

    #[test]
    fn time_wait_is_skipped() {
        let rows = parse_sockets(FIXTURE);
        assert!(rows.iter().all(|r| r.state != "TIME-WAIT"));
        assert!(rows
            .iter()
            .all(|r| r.remote != ("127.0.0.1".to_owned(), 10808)));
    }

    #[test]
    fn first_process_entry_wins() {
        let text = format!(
            "{HEADER}tcp   ESTAB      0      0   10.0.0.2:51000   1.1.1.1:443   \
             users:((\"first\",pid=1,fd=2),(\"second\",pid=3,fd=4))\n"
        );
        let rows = parse_sockets(&text);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].process.as_deref(), Some("first"));
        assert_eq!(rows[0].pid, Some(1));
    }

    #[test]
    fn process_name_with_spaces() {
        let text = format!(
            "{HEADER}tcp   ESTAB      0      0   10.0.0.2:51000   1.1.1.1:443   \
             users:((\"My App\",pid=42,fd=7))\n"
        );
        let rows = parse_sockets(&text);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].process.as_deref(), Some("My App"));
        assert_eq!(rows[0].pid, Some(42));
    }

    #[test]
    fn bare_process_name_is_read() {
        let text = format!(
            "{HEADER}tcp   ESTAB      0      0   10.0.0.2:51000   1.1.1.1:443   \
             users:((curl,pid=7,fd=1))\n"
        );
        let rows = parse_sockets(&text);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].process.as_deref(), Some("curl"));
        assert_eq!(rows[0].pid, Some(7));
    }

    #[test]
    fn output_without_a_header_keeps_the_first_socket() {
        let text = concat!(
            "tcp   ESTAB      0      0   10.0.0.2:51000   1.1.1.2:443\n",
            "tcp   ESTAB      0      0   10.0.0.3:51001   1.1.1.2:443\n",
        );
        let rows = parse_sockets(text);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].key, "tcp|10.0.0.2:51000|1.1.1.2:443|None");
        assert_eq!(rows[1].key, "tcp|10.0.0.3:51001|1.1.1.2:443|None");
    }

    #[test]
    fn a_line_before_the_header_keeps_the_first_socket() {
        let text = format!(
            "ss: something worth a warning\n{HEADER}\
             tcp   ESTAB      0      0   10.0.0.2:51000   1.1.1.1:443\n"
        );
        let rows = parse_sockets(&text);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].key, "tcp|10.0.0.2:51000|1.1.1.1:443|None");
    }

    #[test]
    fn wildcard_address_is_read_as_port_zero() {
        let text = format!(
            "{HEADER}tcp   ESTAB      0      0        *:*   1.1.1.1:443\n"
        );
        let rows = parse_sockets(&text);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].local, ("*".to_owned(), 0));
    }

    #[test]
    fn counter_with_a_suffix_is_unknown() {
        let text = format!(
            "{HEADER}tcp   ESTAB      0      0   10.0.0.2:51000   1.1.1.1:443\n\
             \tcubic bytes_sent:15M bytes_received:9K\n"
        );
        let rows = parse_sockets(&text);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].bytes_sent, None);
        assert_eq!(rows[0].bytes_received, None);
    }

    #[test]
    fn the_last_counter_of_a_flow_wins() {
        let text = format!(
            "{HEADER}tcp   ESTAB      0      0   10.0.0.2:51000   1.1.1.1:443\n\
             \tcubic bytes_sent:10 bytes_received:20\n\
             \tbbr bytes_sent:30 bytes_received:40\n"
        );
        let rows = parse_sockets(&text);
        assert_eq!(rows[0].bytes_sent, Some(30));
        assert_eq!(rows[0].bytes_received, Some(40));
    }

    #[test]
    fn malformed_addresses_and_ports_are_skipped() {
        let text = format!(
            "{HEADER}\
             tcp ESTAB 0 0 nocolon 1.1.1.1:443\n\
             tcp ESTAB 0 0 10.0.0.2:99999 1.1.1.1:443\n\
             tcp ESTAB 0 0 [broken:443 1.1.1.1:443\n\
             tcp ESTAB 0 0 10.0.0.2:x 1.1.1.1:443\n\
             TCP ESTAB 0 0 10.0.0.2:51000 1.1.1.1:443\n"
        );
        assert!(parse_sockets(&text).is_empty());
    }

    #[test]
    fn empty_input_has_no_rows() {
        assert!(parse_sockets("").is_empty());
        assert!(parse_sockets("\n\n\t\n").is_empty());
    }

    #[test]
    fn counters_before_the_first_socket_are_ignored() {
        let text = format!(
            "{HEADER}\tbytes_sent:7 bytes_received:8\n\
             tcp ESTAB 0 0 10.0.0.2:51000 1.1.1.1:443\n"
        );
        let rows = parse_sockets(&text);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].bytes_sent, None);
        assert_eq!(rows[0].bytes_received, None);
    }
}
