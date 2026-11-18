//! Replay a recorded file of sockets, ported from `collector_mock.py`.

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use tmap_core::SocketRow;

use crate::Collector;

/// Decode a JSONL recording into its ticks.
///
/// Every line holds one tick: `{"t": 0.0, "sockets": [...]}`.  Lines that
/// are not JSON or do not hold a tick are skipped, as are broken sockets.
pub fn decode_ticks(text: &str) -> Vec<(f64, Vec<SocketRow>)> {
    let mut ticks = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(payload) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(tick) = read_tick(&payload) {
            ticks.push(tick);
        }
    }
    ticks
}

/// Read one tick of a recording.
fn read_tick(payload: &Value) -> Option<(f64, Vec<SocketRow>)> {
    let object = payload.as_object()?;
    let time = as_float(object.get("t")?)?;
    let sockets = object.get("sockets")?.as_array()?;
    let rows = sockets.iter().filter_map(read_socket).collect();
    Some((time, rows))
}

/// Read one socket of a tick.
fn read_socket(payload: &Value) -> Option<SocketRow> {
    let object = payload.as_object()?;
    let proto = non_empty_str(object.get("proto")?)?;
    let local = read_address(object.get("local")?)?;
    let remote = read_address(object.get("remote")?)?;

    let state = object
        .get("state")
        .and_then(non_empty_str)
        .unwrap_or_else(|| "ESTAB".to_owned());
    let pid = object.get("pid").and_then(as_i64);
    let process = object.get("process").and_then(non_empty_str);
    let bytes_sent = object.get("bytes_sent").and_then(as_u64);
    let bytes_received = object.get("bytes_received").and_then(as_u64);

    let pid_text = match pid {
        Some(pid) => pid.to_string(),
        None => "None".to_owned(),
    };
    let key = format!(
        "{proto}|{}:{}|{}:{}|{pid_text}",
        local.0, local.1, remote.0, remote.1
    );
    Some(SocketRow {
        proto,
        local,
        remote,
        state,
        pid,
        process,
        bytes_sent,
        bytes_received,
        key,
    })
}

/// Read the address of one side of a socket: a `[host, port]` pair.
fn read_address(payload: &Value) -> Option<(String, u16)> {
    let pair = payload.as_array()?;
    if pair.len() != 2 {
        return None;
    }
    let host = non_empty_str(&pair[0])?;
    let port = as_u64(&pair[1])?;
    if port > u16::MAX as u64 {
        return None;
    }
    Some((host, port as u16))
}

/// A float, but not a boolean (which JSON can hold).
fn as_float(value: &Value) -> Option<f64> {
    if value.is_boolean() {
        return None;
    }
    value.as_f64()
}

/// An integer, but not a boolean.
fn as_i64(value: &Value) -> Option<i64> {
    if value.is_boolean() {
        return None;
    }
    value.as_i64()
}

/// A non-negative integer, but not a boolean.
fn as_u64(value: &Value) -> Option<u64> {
    if value.is_boolean() {
        return None;
    }
    value.as_u64()
}

fn non_empty_str(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    if text.is_empty() {
        None
    } else {
        Some(text.to_owned())
    }
}

/// A collector that replays the ticks of a JSONL recording.
///
/// `poll` answers with the sockets of the current tick and moves the
/// pointer to the next one.  The last tick is repeated when the file is
/// over.  `current_time` is the time of the tick the next poll answers
/// with, so it must be read *before* the poll.
pub struct MockCollector {
    path: PathBuf,
    ticks: Vec<(f64, Vec<SocketRow>)>,
    index: Cell<usize>,
    time: Cell<f64>,
}

impl MockCollector {
    /// Read the recording at `path`.
    pub fn new(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path)
            .map_err(|exc| format!("cannot read {}: {exc}", path.display()))?;
        let ticks = decode_ticks(&text);
        let time = ticks.first().map_or(0.0, |tick| tick.0);
        Ok(Self {
            path: path.to_owned(),
            ticks,
            index: Cell::new(0),
            time: Cell::new(time),
        })
    }

    /// Answer with the sockets of the current tick and move on.
    pub fn poll(&self) -> Result<Vec<SocketRow>, String> {
        if self.ticks.is_empty() {
            return Ok(Vec::new());
        }
        let index = self.index.get();
        let rows = self.ticks[index].1.clone();
        if index + 1 < self.ticks.len() {
            self.index.set(index + 1);
        }
        self.time.set(self.ticks[self.index.get()].0);
        Ok(rows)
    }

    /// The time of the tick the next poll answers with.
    pub fn current_time(&self) -> f64 {
        self.time.get()
    }

    /// The number of ticks of the recording.
    pub fn ticks(&self) -> usize {
        self.ticks.len()
    }

    /// The path of the recording.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Collector for MockCollector {
    fn poll(&mut self) -> Result<Vec<SocketRow>, String> {
        MockCollector::poll(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../../../tests/fixtures/mock.jsonl");

    #[test]
    fn the_ticks_are_read() {
        let ticks = decode_ticks(FIXTURE);
        assert_eq!(ticks.len(), 6);
        assert_eq!(ticks[0].0, 0.0);
        assert_eq!(ticks[5].0, 5.0);
        assert_eq!(ticks[0].1.len(), 6);
    }

    #[test]
    fn the_sockets_of_the_first_tick_are_decoded() {
        let rows = &decode_ticks(FIXTURE)[0].1;
        let remotes: std::collections::HashSet<_> =
            rows.iter().map(|row| row.remote.0.as_str()).collect();
        assert_eq!(
            remotes,
            [
                "1.1.1.1",
                "142.250.185.78",
                "203.0.113.7",
                "9.9.9.9",
                "10.0.0.5",
                "8.8.8.8",
            ]
            .into_iter()
            .collect()
        );
        let curl = rows
            .iter()
            .find(|row| row.remote.0 == "1.1.1.1")
            .unwrap();
        assert_eq!(curl.proto, "tcp");
        assert_eq!(curl.local, ("10.0.0.2".to_owned(), 51000));
        assert_eq!(curl.remote, ("1.1.1.1".to_owned(), 443));
        assert_eq!(curl.state, "ESTAB");
        assert_eq!(curl.pid, Some(100));
        assert_eq!(curl.process.as_deref(), Some("curl"));
        assert_eq!(curl.bytes_sent, Some(1_200_000));
        assert_eq!(curl.bytes_received, Some(40_000));
        assert_eq!(curl.key, "tcp|10.0.0.2:51000|1.1.1.1:443|100");
    }

    #[test]
    fn the_counters_grow() {
        let ticks = decode_ticks(FIXTURE);
        for index in 0..ticks.len() - 1 {
            let first: std::collections::HashMap<_, _> =
                ticks[index].1.iter().map(|row| (&row.key, row)).collect();
            let second: std::collections::HashMap<_, _> = ticks[index + 1]
                .1
                .iter()
                .map(|row| (&row.key, row))
                .collect();
            for (key, row) in first {
                if let Some(sent) = row.bytes_sent {
                    assert!(second[key].bytes_sent.unwrap() > sent);
                }
            }
        }
    }

    #[test]
    fn optional_fields_are_kept() {
        let rows = &decode_ticks(FIXTURE)[0].1;
        let dns = rows.iter().find(|row| row.remote.0 == "9.9.9.9").unwrap();
        assert_eq!(dns.proto, "udp");
        assert_eq!(dns.bytes_sent, None);
        assert_eq!(dns.bytes_received, None);
        assert_eq!(dns.pid, Some(400));
        assert_eq!(dns.process.as_deref(), Some("systemd-resolved"));

        let no_process = rows.iter().find(|row| row.remote.0 == "8.8.8.8").unwrap();
        assert_eq!(no_process.process, None);
        assert_eq!(no_process.pid, None);
        assert_eq!(no_process.key, "tcp|10.0.0.2:55000|8.8.8.8:53|None");
    }

    #[test]
    fn a_broken_line_is_skipped() {
        let text = concat!(
            "not json\n",
            "{\"t\": 1.0, \"sockets\": []}\n",
            "{\"t\": \"soon\", \"sockets\": []}\n",
            "{\"t\": 2.0, \"sockets\": [{\"proto\": \"tcp\"}]}\n",
        );
        let ticks = decode_ticks(text);
        assert_eq!(ticks.len(), 2);
        assert_eq!(ticks[0].0, 1.0);
        assert_eq!(ticks[1].0, 2.0);
        assert!(ticks[0].1.is_empty());
        assert!(ticks[1].1.is_empty());
    }

    #[test]
    fn a_broken_socket_is_skipped() {
        let text = concat!(
            "{\"t\": 1.0, \"sockets\": [{\"proto\": \"tcp\"},",
            " {\"proto\": \"tcp\", \"local\": [\"10.0.0.2\", 1],",
            " \"remote\": [\"1.1.1.1\", 443], \"state\": \"ESTAB\"}]}\n",
        );
        let ticks = decode_ticks(text);
        assert_eq!(ticks.len(), 1);
        assert_eq!(ticks[0].1.len(), 1);
        assert_eq!(ticks[0].1[0].remote, ("1.1.1.1".to_owned(), 443));
    }

    #[test]
    fn defaults_and_validation() {
        let text = concat!(
            "{\"t\": 0, \"sockets\": [{\"proto\": \"udp\",",
            " \"local\": [\"10.0.0.2\", 0], \"remote\": [\"1.1.1.1\", 65535]}]}\n",
            "{\"t\": true, \"sockets\": []}\n",
            "{\"t\": 2.0, \"sockets\": [{\"proto\": \"tcp\",",
            " \"local\": [\"10.0.0.2\", 65536], \"remote\": [\"1.1.1.1\", 443]}]}\n",
            "{\"t\": 3.0, \"sockets\": [{\"proto\": \"tcp\",",
            " \"local\": [\"10.0.0.2\", true], \"remote\": [\"1.1.1.1\", 443]}]}\n",
            "{\"t\": 4.0, \"sockets\": [{\"proto\": \"tcp\",",
            " \"local\": [\"\", 1], \"remote\": [\"1.1.1.1\", 443]}]}\n",
        );
        let ticks = decode_ticks(text);
        // The boolean time is not a tick.  The other three ticks are
        // kept even though each of their sockets is broken: a tick with
        // no readable sockets is still a tick.
        assert_eq!(ticks.len(), 4);
        assert_eq!(ticks[0].0, 0.0);
        assert_eq!(ticks[1].0, 2.0);
        assert!(ticks[1].1.is_empty());
        assert!(ticks[2].1.is_empty());
        assert!(ticks[3].1.is_empty());
        let row = &ticks[0].1[0];
        assert_eq!(row.state, "ESTAB");
        assert_eq!(row.local, ("10.0.0.2".to_owned(), 0));
        assert_eq!(row.remote, ("1.1.1.1".to_owned(), 65535));
        assert_eq!(row.pid, None);
        assert_eq!(row.key, "udp|10.0.0.2:0|1.1.1.1:65535|None");
    }

    #[test]
    fn empty_text_has_no_ticks() {
        assert!(decode_ticks("").is_empty());
        assert!(decode_ticks("\n \n").is_empty());
    }

    #[test]
    fn collector_advances_the_tick_and_repeats_the_last_one() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/mock.jsonl");
        let collector = MockCollector::new(&path).unwrap();
        assert_eq!(collector.ticks(), 6);
        assert_eq!(collector.current_time(), 0.0);
        assert_eq!(collector.poll().unwrap().len(), 6);
        assert_eq!(collector.current_time(), 1.0);
        collector.poll().unwrap();
        assert_eq!(collector.current_time(), 2.0);
        for _ in 0..10 {
            collector.poll().unwrap();
        }
        assert_eq!(collector.current_time(), 5.0);
        assert_eq!(collector.poll().unwrap().len(), 6);
        assert_eq!(collector.current_time(), 5.0);
    }

    #[test]
    fn collector_is_usable_through_the_trait() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/mock.jsonl");
        let mut collector = MockCollector::new(&path).unwrap();
        let trait_collector: &mut dyn Collector = &mut collector;
        let rows = trait_collector.poll().unwrap();
        assert_eq!(rows.len(), 6);
    }

    #[test]
    fn a_missing_recording_is_an_error() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/does_not_exist.jsonl");
        assert!(MockCollector::new(&path).is_err());
    }
}
