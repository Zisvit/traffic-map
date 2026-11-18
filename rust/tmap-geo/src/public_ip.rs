//! Public address lookup over the network.
//!
//! The Python original asks `api.ipify.org` and `ifconfig.me` over HTTPS.
//! This crate may not add dependencies, so no TLS client is available;
//! the same idea is implemented with plain HTTP requests to services that
//! answer with the caller's address.  Every failure is swallowed: the
//! anchor is a convenience and the map works without it.  The whole
//! search shares one deadline, so an offline machine does not stall.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Seconds the whole search for the public address may take.
pub const HTTP_TIMEOUT: f64 = 2.0;

/// Smallest timeout given to a request, so a nearly spent budget still
/// tries the service instead of giving up right away.
const MIN_HTTP_TIMEOUT: Duration = Duration::from_millis(100);

/// Services that report the public IP of the caller, in order.
const SERVICES: [(&str, &str); 3] = [
    ("checkip.amazonaws.com", "/"),
    ("icanhazip.com", "/"),
    ("ifconfig.me", "/ip"),
];

/// Ask a service for the public address of this machine.
///
/// Returns `None` when every service failed, answered with something that
/// is not an address, or the budget ran out.  No error escapes.
pub fn fetch_public_ip() -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs_f64(HTTP_TIMEOUT.max(0.0));
    for &(host, path) in SERVICES.iter() {
        let now = Instant::now();
        if now >= deadline {
            return None;
        }
        let remaining = deadline - now;
        let timeout = remaining.max(MIN_HTTP_TIMEOUT);
        let (sender, receiver) = mpsc::channel();
        let owned_host = host.to_owned();
        let owned_path = path.to_owned();
        // DNS and connect can block in ways a socket timeout does not
        // cover; a helper thread keeps the wait bounded, like Python's
        // `_call_before`.
        thread::spawn(move || {
            let _ = sender.send(fetch_one(&owned_host, &owned_path, timeout));
        });
        match receiver.recv_timeout(remaining) {
            Ok(Some(ip)) => return Some(ip),
            Ok(None) => continue,
            Err(mpsc::RecvTimeoutError::Timeout) => return None,
            Err(mpsc::RecvTimeoutError::Disconnected) => continue,
        }
    }
    None
}

fn fetch_one(host: &str, path: &str, timeout: Duration) -> Option<String> {
    let address = format!("{host}:80");
    let sockets = address.to_socket_addrs().ok()?;
    for socket in sockets {
        let mut stream = match TcpStream::connect_timeout(&socket, timeout) {
            Ok(stream) => stream,
            Err(_) => continue,
        };
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));
        let request = format!(
            "GET {path} HTTP/1.1\r\n\
             Host: {host}\r\n\
             User-Agent: trafficmap/0.1\r\n\
             Accept: text/plain\r\n\
             Connection: close\r\n\r\n"
        );
        if stream.write_all(request.as_bytes()).is_err() {
            continue;
        }
        let mut raw = Vec::new();
        if stream.read_to_end(&mut raw).is_err() {
            continue;
        }
        if let Some(ip) = parse_response(&raw) {
            return Some(ip);
        }
    }
    None
}

fn parse_response(raw: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(raw);
    let (head, body) = match text.split_once("\r\n\r\n") {
        Some(parts) => parts,
        None => text.split_once("\n\n")?,
    };
    let status = head.lines().next()?;
    if !status.contains(" 200 ") && !status.ends_with(" 200") {
        return None;
    }
    for line in body.lines() {
        let candidate = line.trim();
        if candidate.is_empty() {
            continue;
        }
        if candidate.parse::<std::net::IpAddr>().is_ok() {
            return Some(candidate.to_owned());
        }
        break;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::parse_response;

    #[test]
    fn parses_plain_http_answers() {
        let answer = b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n8.8.8.8\n";
        assert_eq!(parse_response(answer).as_deref(), Some("8.8.8.8"));
        assert_eq!(
            parse_response(b"HTTP/1.1 503 nope\r\n\r\n8.8.8.8").as_deref(),
            None
        );
        assert_eq!(parse_response(b"HTTP/1.1 200 OK\r\n\r\nnot an ip").as_deref(), None);
        assert_eq!(parse_response(b"garbage").as_deref(), None);
    }
}
