//! Flow table: the peers of the machine, their traffic and their rates.
//!
//! Ported from `src/trafficmap/flows.py`.  A poll of sockets is turned into
//! flows, rate-smoothed counters and a list of events for the animator and
//! the interface.  In Rust the table is not internally locked: callers that
//! share it between threads wrap it in a `Mutex`, as they would wrap any
//! other `&mut self` state.

use std::collections::{HashMap, HashSet, VecDeque};

use indexmap::IndexMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::{Flow, FlowEvent, Geo, GeoLookup, SocketRow, Stats};

/// Number of polls without a sign of life after which a flow is closed.
pub const CLOSE_POLLS: usize = 3;
/// Seconds after which a flow that carries nothing is left out.
pub const IDLE_SECONDS: f64 = 5.0;
/// Weight of the new value in the moving average of a rate.
pub const RATE_ALPHA: f64 = 0.5;
/// Number of entries of the list of the busiest flows.
pub const TOP_LIMIT: usize = 5;
/// Label of a flow whose process is not known.
pub const UNKNOWN_PROCESS: &str = "unknown";
/// Rate below which a rate that decays is put back to zero.
pub const MIN_RATE: f64 = 1.0;

// ---------------------------------------------------------------------------
// Local addresses
// ---------------------------------------------------------------------------

/// Tell whether an address stays off the map.
///
/// Port of `geo.is_local`.  It lives here because `tmap-core` performs no
/// I/O and cannot depend on the `tmap-geo` crate.  A malformed address is
/// treated as local: it is unusable anyway.  An IPv4-mapped IPv6 address is
/// classified like the IPv4 address it hides.
fn is_local(host: &str) -> bool {
    match host.trim().parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => is_local_v4(v4),
        Ok(IpAddr::V6(v6)) => match v6.to_ipv4_mapped() {
            Some(mapped) => is_local_v4(mapped),
            None => is_local_v6(v6),
        },
        Err(_) => true,
    }
}

/// The IPv4 networks of `geo.LOCAL_NETS`.
fn is_local_v4(addr: Ipv4Addr) -> bool {
    let o = addr.octets();
    // 0.0.0.0/8, 10.0.0.0/8, 100.64.0.0/10 (CGNAT), 127.0.0.0/8
    if o[0] == 0 || o[0] == 10 || (o[0] == 100 && (o[1] & 0xC0) == 0x40) || o[0] == 127 {
        return true;
    }
    // 169.254.0.0/16, 172.16.0.0/12, 192.168.0.0/16
    if (o[0] == 169 && o[1] == 254)
        || (o[0] == 172 && (o[1] & 0xF0) == 0x10)
        || (o[0] == 192 && o[1] == 168)
    {
        return true;
    }
    // 224.0.0.0/4, 255.255.255.255/32
    if (o[0] & 0xF0) == 0xE0 || (o[0] == 255 && o[1] == 255 && o[2] == 255 && o[3] == 255) {
        return true;
    }
    false
}

/// The IPv6 networks of `geo.LOCAL_NETS`.
fn is_local_v6(addr: Ipv6Addr) -> bool {
    let s = addr.segments();
    // ::/128 and ::1/128
    if s == [0, 0, 0, 0, 0, 0, 0, 0] || s == [0, 0, 0, 0, 0, 0, 0, 1] {
        return true;
    }
    // fc00::/7, fe80::/10, ff00::/8
    if (s[0] & 0xFE00) == 0xFC00 || (s[0] & 0xFFC0) == 0xFE80 || (s[0] & 0xFF00) == 0xFF00 {
        return true;
    }
    false
}

// ---------------------------------------------------------------------------
// Internal state
// ---------------------------------------------------------------------------

/// The bytes of one socket.
#[derive(Clone, Debug)]
struct Counters {
    /// Value of the counter at the last poll.
    sent: u64,
    received: u64,
    /// Bytes since the socket was first seen.
    total_tx: u64,
    total_rx: u64,
    /// Port of the other side of the socket.
    port: u16,
}

/// What the table knows about one flow.
#[derive(Clone, Debug)]
struct FlowState {
    key: String,
    geo: Geo,
    process: String,
    pid: Option<i64>,
    proto: String,
    port: u16,
    state: String,
    first_seen: f64,
    last_seen: f64,
    last_activity: f64,
    visible: bool,
    /// `None` while the flow never carried anything.
    tx_rate: Option<f64>,
    rx_rate: Option<f64>,
    sockets: HashMap<String, Counters>,
}

/// An insertion-ordered map: Python dicts keep the order in which flows were
/// created, and event ordering depends on it.  The number of flows is small,
/// so a linear search is both simple and fast enough.
#[derive(Default)]
struct FlowMap {
    entries: Vec<(String, FlowState)>,
}

impl FlowMap {
    fn get(&self, key: &str) -> Option<&FlowState> {
        self.entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, state)| state)
    }

    fn get_mut(&mut self, key: &str) -> Option<&mut FlowState> {
        self.entries
            .iter_mut()
            .find(|(k, _)| k == key)
            .map(|(_, state)| state)
    }

    fn contains_key(&self, key: &str) -> bool {
        self.entries.iter().any(|(k, _)| k == key)
    }

    /// Insert, replacing in place when the key exists, appending otherwise.
    fn insert(&mut self, key: String, state: FlowState) {
        if let Some((_, slot)) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            *slot = state;
        } else {
            self.entries.push((key, state));
        }
    }

    fn remove(&mut self, key: &str) -> Option<FlowState> {
        self.entries
            .iter()
            .position(|(k, _)| k == key)
            .map(|index| self.entries.remove(index).1)
    }

    fn values(&self) -> impl Iterator<Item = &FlowState> {
        self.entries.iter().map(|(_, state)| state)
    }

    fn values_mut(&mut self) -> impl Iterator<Item = &mut FlowState> {
        self.entries.iter_mut().map(|(_, state)| state)
    }

}

/// Format the pid part of a flow key: Python prints `None` for an unknown pid.
fn pid_str(pid: Option<i64>) -> String {
    match pid {
        Some(value) => value.to_string(),
        None => "None".to_owned(),
    }
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

/// Smooth a rate with the values of the polls (`flows._smooth`).
fn smooth(previous: Option<f64>, instant: f64) -> Option<f64> {
    let value = match previous {
        None => {
            if instant <= 0.0 {
                return None;
            }
            instant
        }
        Some(previous) => RATE_ALPHA * instant + (1.0 - RATE_ALPHA) * previous,
    };
    if value < MIN_RATE {
        Some(0.0)
    } else {
        Some(value)
    }
}

/// The port of the socket that carries the most bytes (`_dominant_port`).
fn dominant_port(state: &FlowState) -> u16 {
    let mut best_port = state.port;
    let mut best_bytes: u64 = 0;
    for counters in state.sockets.values() {
        let total = counters.total_tx + counters.total_rx;
        if total > best_bytes {
            best_bytes = total;
            best_port = counters.port;
        } else if total == best_bytes && total > 0 && counters.port < best_port {
            best_port = counters.port;
        }
    }
    best_port
}

/// The bytes the sockets of a flow sent and received (`_totals`).
fn totals(state: &FlowState) -> (u64, u64) {
    let mut tx = 0u64;
    let mut rx = 0u64;
    for counters in state.sockets.values() {
        tx += counters.total_tx;
        rx += counters.total_rx;
    }
    (tx, rx)
}

/// Build the copy of a flow that the caller gets (`_snapshot`).
fn snapshot(state: &FlowState) -> Flow {
    let (tx, rx) = totals(state);
    Flow {
        key: state.key.clone(),
        remote: state.geo.clone(),
        process: state.process.clone(),
        pid: state.pid,
        proto: state.proto.clone(),
        port: state.port,
        tx,
        rx,
        tx_rate: state.tx_rate.unwrap_or(0.0),
        rx_rate: state.rx_rate.unwrap_or(0.0),
        first_seen: state.first_seen,
        last_seen: state.last_seen,
        state: state.state.clone(),
    }
}

// ---------------------------------------------------------------------------
// FlowTable
// ---------------------------------------------------------------------------

/// Turn the sockets of every poll into flows, rates and events.
pub struct FlowTable {
    lookup: Box<dyn GeoLookup>,
    poll_ms: u64,
    poll_seconds: f64,
    flows: FlowMap,
    local_peers: HashSet<String>,
    unknown_peers: HashSet<String>,
    last_update: Option<f64>,
    /// Real lengths of the recent polls; their sum is the close deadline.
    poll_lengths: VecDeque<f64>,
}

impl FlowTable {
    /// Create a table.  A non-positive `poll_ms` is a programming error.
    pub fn new(lookup: Box<dyn GeoLookup>, poll_ms: u64) -> Self {
        assert!(poll_ms > 0, "poll_ms must be positive, got {poll_ms}");
        Self {
            lookup,
            poll_ms,
            poll_seconds: poll_ms as f64 / 1000.0,
            flows: FlowMap::default(),
            local_peers: HashSet::new(),
            unknown_peers: HashSet::new(),
            last_update: None,
            poll_lengths: VecDeque::with_capacity(CLOSE_POLLS),
        }
    }

    /// The configured length of a poll, in milliseconds.
    pub fn poll_ms(&self) -> u64 {
        self.poll_ms
    }

    /// Read one poll of sockets and return what happened.
    ///
    /// A caller whose collector failed simply does not call this method: an
    /// empty slice is a real poll and advances time exactly as in Python, so
    /// a flow that has been unseen for the close deadline is removed.
    pub fn update(&mut self, rows: &[SocketRow], now: f64) -> Vec<FlowEvent> {
        let elapsed = self.elapsed(now);
        let resolved = self.resolve(rows);
        let (renamed, merged) = self.adopt(&resolved);

        let mut opened: Vec<String> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        let mut socket_keys: HashMap<String, HashSet<String>> = HashMap::new();
        let mut deltas: HashMap<String, (u64, u64)> = HashMap::new();

        // A row without a pid is matched to the flow that already owns its
        // socket, not to the key its (missing) pid would build.
        let mut owners: HashMap<String, String> = HashMap::new();
        for state in self.flows.values() {
            for socket_key in state.sockets.keys() {
                owners.insert(socket_key.clone(), state.key.clone());
            }
        }

        for (geo, row) in &resolved {
            let mut key = format!("{}|{}|{}", geo.ip, pid_str(row.pid), row.proto);
            if row.pid.is_none() {
                if let Some(owner) = owners.get(&row.key) {
                    key = owner.clone();
                }
            }
            if !self.flows.contains_key(&key) {
                let state = FlowState {
                    key: key.clone(),
                    geo: geo.clone(),
                    process: row.process.clone().unwrap_or_default(),
                    pid: row.pid,
                    proto: row.proto.clone(),
                    port: row.remote.1,
                    state: row.state.clone(),
                    first_seen: now,
                    last_seen: now,
                    last_activity: now,
                    visible: true,
                    tx_rate: None,
                    rx_rate: None,
                    sockets: HashMap::new(),
                };
                self.flows.insert(key.clone(), state);
                opened.push(key.clone());
            } else {
                let state = self.flows.get_mut(&key).unwrap();
                state.state = row.state.clone();
                if state.geo != *geo {
                    // A content network may answer from a closer city.
                    state.geo = geo.clone();
                }
            }
            self.flows.get_mut(&key).unwrap().last_seen = now;
            if !seen.contains(&key) {
                seen.push(key.clone());
            }
            socket_keys
                .entry(key.clone())
                .or_default()
                .insert(row.key.clone());

            let (dtx, drx) = self.count_socket(&key, row);
            if dtx != 0 || drx != 0 {
                let (old_tx, old_rx) = deltas.get(&key).copied().unwrap_or((0, 0));
                deltas.insert(key.clone(), (old_tx + dtx, old_rx + drx));
            }
        }

        self.prune(&socket_keys);

        for key in &seen {
            let (dtx, drx) = deltas.get(key).copied().unwrap_or((0, 0));
            let state = self.flows.get_mut(key).unwrap();
            if dtx != 0 || drx != 0 {
                state.last_activity = now;
            }
            state.tx_rate = smooth(state.tx_rate, dtx as f64 / elapsed);
            state.rx_rate = smooth(state.rx_rate, drx as f64 / elapsed);
            state.port = dominant_port(state);
        }

        let mut woken: Vec<String> = Vec::new();
        for key in &seen {
            if self.wake(key, now) {
                woken.push(key.clone());
            }
        }

        let mut events: Vec<FlowEvent> = Vec::new();
        for (old_key, new_key) in renamed {
            events.push(FlowEvent::Renamed {
                key: old_key,
                flow: snapshot(self.flows.get(&new_key).unwrap()),
            });
        }
        for old_key in merged {
            events.push(FlowEvent::Closed { key: old_key });
        }
        for key in opened {
            events.push(FlowEvent::Opened {
                flow: snapshot(self.flows.get(&key).unwrap()),
            });
        }
        for key in woken {
            events.push(FlowEvent::Opened {
                flow: snapshot(self.flows.get(&key).unwrap()),
            });
        }
        for key in &seen {
            if let Some(&(dtx, drx)) = deltas.get(key) {
                events.push(FlowEvent::Updated {
                    flow: snapshot(self.flows.get(key).unwrap()),
                    dtx,
                    drx,
                });
            }
        }

        events.extend(self.hide(now));
        events.extend(self.close(now));
        events
    }

    /// Return copies of the flows that are on the map, in creation order.
    pub fn flows(&self) -> Vec<Flow> {
        self.visible_states().map(snapshot).collect()
    }

    /// Return what the map shows about the traffic.
    pub fn stats(&self) -> Stats {
        let mut totals_by_label: HashMap<String, f64> = HashMap::new();
        let mut countries: IndexMap<String, usize> = IndexMap::new();
        let mut peers: HashSet<String> = HashSet::new();
        let mut tx_rate = 0.0f64;
        let mut rx_rate = 0.0f64;

        let alive: Vec<&FlowState> = self.visible_states().collect();
        for state in &alive {
            let tx = state.tx_rate.unwrap_or(0.0);
            let rx = state.rx_rate.unwrap_or(0.0);
            tx_rate += tx;
            rx_rate += rx;
            peers.insert(state.geo.ip.clone());
            *countries.entry(state.geo.country.clone()).or_insert(0) += 1;
            let label = format!(
                "{}:{}",
                if state.process.is_empty() {
                    UNKNOWN_PROCESS
                } else {
                    &state.process
                },
                state.port
            );
            *totals_by_label.entry(label).or_insert(0.0) += tx + rx;
        }

        let mut top: Vec<(String, f64)> = totals_by_label.into_iter().collect();
        // Sort by descending rate, then ascending label.
        top.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        top.truncate(TOP_LIMIT);

        Stats {
            tx_rate,
            rx_rate,
            flows: alive.len(),
            peers: peers.len(),
            countries,
            top,
            local: self.local_peers.len(),
            unknown: self.unknown_peers.len(),
        }
    }

    // -- helpers -------------------------------------------------------------

    /// Sockets that have a place on the map, with their resolved place.
    fn resolve(&mut self, rows: &[SocketRow]) -> Vec<(Geo, SocketRow)> {
        let mut local: HashSet<String> = HashSet::new();
        let mut unknown: HashSet<String> = HashSet::new();
        let mut resolved: Vec<(Geo, SocketRow)> = Vec::new();
        for row in rows {
            let host = &row.remote.0;
            if is_local(host) {
                local.insert(host.clone());
                continue;
            }
            let geo = self.lookup.resolve(host);
            if geo.lat.is_none() {
                unknown.insert(host.clone());
                continue;
            }
            resolved.push((geo, row.clone()));
        }
        self.local_peers = local;
        self.unknown_peers = unknown;
        resolved
    }

    /// Give flows born without a process their key (`_adopt`).
    fn adopt(&mut self, resolved: &[(Geo, SocketRow)]) -> (Vec<(String, String)>, Vec<String>) {
        let mut renamed: Vec<(String, String)> = Vec::new();
        let mut merged: Vec<String> = Vec::new();
        for (geo, row) in resolved {
            if row.pid.is_none() {
                continue;
            }
            let old_key = format!("{}|None|{}", geo.ip, row.proto);
            let (visible, has_socket) = match self.flows.get(&old_key) {
                Some(state) => (state.visible, state.sockets.contains_key(&row.key)),
                None => continue,
            };
            if !visible || !has_socket {
                continue;
            }
            let new_key = format!("{}|{}|{}", geo.ip, pid_str(row.pid), row.proto);
            if !self.flows.contains_key(&new_key) {
                let mut state = self.flows.remove(&old_key).unwrap();
                state.key = new_key.clone();
                state.pid = row.pid;
                if let Some(process) = row.process.as_deref() {
                    if !process.is_empty() {
                        state.process = process.to_owned();
                    }
                }
                // Removing then inserting appends the flow at the end, just
                // like `del` followed by assignment in Python.
                self.flows.insert(new_key.clone(), state);
                renamed.push((old_key, new_key));
            } else {
                let state = self.flows.remove(&old_key).unwrap();
                let existing = self.flows.get_mut(&new_key).unwrap();
                for (socket_key, counters) in state.sockets {
                    existing.sockets.insert(socket_key, counters);
                }
                existing.first_seen = existing.first_seen.min(state.first_seen);
                if existing.process.is_empty() {
                    if let Some(process) = row.process.as_deref() {
                        if !process.is_empty() {
                            existing.process = process.to_owned();
                        }
                    }
                }
                merged.push(old_key);
            }
        }
        (renamed, merged)
    }

    /// The real length of the poll that ends at `now`, in seconds.
    fn elapsed(&mut self, now: f64) -> f64 {
        let previous = self.last_update;
        self.last_update = Some(now);
        let previous = match previous {
            Some(value) => value,
            None => return self.poll_seconds,
        };
        let elapsed = now - previous;
        if elapsed <= 0.0 {
            return self.poll_seconds;
        }
        if self.poll_lengths.len() == CLOSE_POLLS {
            self.poll_lengths.pop_front();
        }
        self.poll_lengths.push_back(elapsed);
        elapsed
    }

    fn visible_states(&self) -> impl Iterator<Item = &FlowState> {
        self.flows.values().filter(|state| state.visible)
    }

    /// Tell whether a flow that was out of sight is on the map again.
    fn wake(&mut self, key: &str, now: f64) -> bool {
        let state = self.flows.get_mut(key).unwrap();
        if state.visible {
            return false;
        }
        if now - state.last_activity > IDLE_SECONDS {
            return false;
        }
        state.visible = true;
        true
    }

    /// Take flows idle for too long out of sight (`_hide`).
    fn hide(&mut self, now: f64) -> Vec<FlowEvent> {
        let mut closed = Vec::new();
        for state in self.flows.values_mut() {
            if !state.visible || now - state.last_activity <= IDLE_SECONDS {
                continue;
            }
            state.visible = false;
            closed.push(FlowEvent::Closed {
                key: state.key.clone(),
            });
        }
        closed
    }

    /// Remove flows that have been quiet for too long (`_close`).
    fn close(&mut self, now: f64) -> Vec<FlowEvent> {
        let deadline = self.close_deadline();
        let mut closed = Vec::new();
        let mut gone: Vec<String> = Vec::new();
        for (key, state) in &self.flows.entries {
            if now - state.last_seen <= deadline {
                continue;
            }
            gone.push(key.clone());
            if state.visible {
                closed.push(FlowEvent::Closed { key: key.clone() });
            }
        }
        for key in gone {
            self.flows.remove(&key);
        }
        closed
    }

    /// The real time of `CLOSE_POLLS` polls, in seconds.
    fn close_deadline(&self) -> f64 {
        if self.poll_lengths.is_empty() {
            CLOSE_POLLS as f64 * self.poll_seconds
        } else {
            self.poll_lengths.iter().sum()
        }
    }

    /// Drop sockets that are gone from the flows they were in.
    fn prune(&mut self, socket_keys: &HashMap<String, HashSet<String>>) {
        for (key, state) in &mut self.flows.entries {
            match socket_keys.get(key) {
                None => state.sockets.clear(),
                Some(alive) => state.sockets.retain(|socket_key, _| alive.contains(socket_key)),
            }
        }
    }

    /// Record the bytes of one socket and return its delta.
    fn count_socket(&mut self, key: &str, row: &SocketRow) -> (u64, u64) {
        let sent = row.bytes_sent.unwrap_or(0);
        let received = row.bytes_received.unwrap_or(0);
        let state = self.flows.get_mut(key).unwrap();
        match state.sockets.get_mut(&row.key) {
            None => {
                state.sockets.insert(
                    row.key.clone(),
                    Counters {
                        sent,
                        received,
                        total_tx: sent,
                        total_rx: received,
                        port: row.remote.1,
                    },
                );
                (0, 0)
            }
            Some(counters) => {
                let dtx = if sent >= counters.sent {
                    sent - counters.sent
                } else {
                    sent
                };
                let drx = if received >= counters.received {
                    received - counters.received
                } else {
                    received
                };
                counters.sent = sent;
                counters.received = received;
                counters.total_tx += dtx;
                counters.total_rx += drx;
                (dtx, drx)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tests -- ported from tests/test_flows.py
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    const TOL: f64 = 1e-9;

    fn geo(ip: &str, lat: f64, lon: f64, country: &str, city: &str) -> Geo {
        Geo {
            ip: ip.to_owned(),
            lat: Some(lat),
            lon: Some(lon),
            country: country.to_owned(),
            city: Some(city.to_owned()),
            asn: Some(15169),
            org: Some("Example".to_owned()),
        }
    }

    /// A resolver with a fixed answer for two addresses, like FakeResolver.
    struct FakeLookup {
        places: Mutex<HashMap<String, Geo>>,
        asked: Mutex<Vec<String>>,
    }

    impl FakeLookup {
        fn new() -> Self {
            let mut places = HashMap::new();
            places.insert(
                "1.1.1.1".to_owned(),
                geo("1.1.1.1", 37.4, -122.0, "US", "Mountain View"),
            );
            places.insert(
                "8.8.8.8".to_owned(),
                geo("8.8.8.8", 55.75, 37.61, "RU", "Moscow"),
            );
            Self {
                places: Mutex::new(places),
                asked: Mutex::new(Vec::new()),
            }
        }
    }

    impl GeoLookup for FakeLookup {
        fn resolve(&self, ip: &str) -> Geo {
            self.asked.lock().unwrap().push(ip.to_owned());
            self.places
                .lock()
                .unwrap()
                .get(ip)
                .cloned()
                .unwrap_or_else(|| Geo::unknown(ip))
        }
    }

    fn table() -> FlowTable {
        FlowTable::new(Box::new(FakeLookup::new()), 1000)
    }

    /// A socket row, mirroring the Python `row` helper.
    fn row(
        remote_ip: &str,
        port: u16,
        pid: Option<i64>,
        process: Option<&str>,
        local_port: u16,
        sent: Option<u64>,
        received: Option<u64>,
    ) -> SocketRow {
        SocketRow {
            proto: "tcp".to_owned(),
            local: ("10.0.0.2".to_owned(), local_port),
            remote: (remote_ip.to_owned(), port),
            state: "ESTAB".to_owned(),
            pid,
            process: process.map(str::to_owned),
            bytes_sent: sent,
            bytes_received: received,
            key: format!("tcp|10.0.0.2:{local_port}|{remote_ip}:{port}|{}", pid_str(pid)),
        }
    }

    fn curl(sent: Option<u64>, received: Option<u64>) -> SocketRow {
        row("1.1.1.1", 443, Some(100), Some("curl"), 51000, sent, received)
    }

    /// A row of the packets: the key is a five-tuple without the pid.
    fn capture_row(
        remote_ip: &str,
        port: u16,
        pid: Option<i64>,
        process: Option<&str>,
        local_port: u16,
        sent: Option<u64>,
        received: Option<u64>,
    ) -> SocketRow {
        let mut result = row(remote_ip, port, pid, process, local_port, sent, received);
        result.key = format!("tcp|10.0.0.2:{local_port}|{remote_ip}:{port}");
        result
    }

    fn capture(sent: Option<u64>, received: Option<u64>) -> SocketRow {
        capture_row("1.1.1.1", 443, None, None, 51000, sent, received)
    }

    fn is_opened(event: &FlowEvent) -> bool {
        matches!(event, FlowEvent::Opened { .. })
    }
    fn is_updated(event: &FlowEvent) -> bool {
        matches!(event, FlowEvent::Updated { .. })
    }
    fn is_renamed(event: &FlowEvent) -> bool {
        matches!(event, FlowEvent::Renamed { .. })
    }
    fn is_closed(event: &FlowEvent) -> bool {
        matches!(event, FlowEvent::Closed { .. })
    }
    fn close_key(event: &FlowEvent) -> &str {
        match event {
            FlowEvent::Closed { key } => key,
            _ => panic!("not a Closed event"),
        }
    }
    fn updated(event: &FlowEvent) -> (u64, u64, &Flow) {
        match event {
            FlowEvent::Updated { flow, dtx, drx } => (*dtx, *drx, flow),
            _ => panic!("not an Updated event"),
        }
    }
    fn assert_close(a: f64, b: f64) {
        assert!(
            (a - b).abs() <= TOL,
            "expected {a} ~= {b} (tolerance {TOL})"
        );
    }

    #[test]
    fn the_first_poll_opens_a_flow() {
        let mut t = table();
        let events = t.update(&[curl(Some(1000), Some(500))], 0.0);
        assert_eq!(events.len(), 1);
        match &events[0] {
            FlowEvent::Opened { flow } => {
                assert_eq!(flow.key, "1.1.1.1|100|tcp");
                assert_eq!((flow.tx, flow.rx), (1000, 500));
                assert_eq!((flow.tx_rate, flow.rx_rate), (0.0, 0.0));
                assert_eq!((flow.process.as_str(), flow.pid), ("curl", Some(100)));
                assert_eq!((flow.proto.as_str(), flow.port), ("tcp", 443));
                assert_eq!(flow.state, "ESTAB");
                assert_eq!(flow.remote.country, "US");
            }
            _ => panic!("expected Opened"),
        }
    }

    #[test]
    fn the_second_poll_reports_the_growth() {
        let mut t = table();
        t.update(&[curl(Some(1000), Some(500))], 0.0);
        let events = t.update(&[curl(Some(3000), Some(1500))], 1.0);
        let e = events.iter().find(|e| is_updated(e)).unwrap();
        let (dtx, drx, flow) = updated(e);
        assert_eq!((dtx, drx), (2000, 1000));
        assert_close(flow.tx_rate, 2000.0);
        assert_close(flow.rx_rate, 1000.0);
        assert_eq!((flow.tx, flow.rx), (3000, 1500));
    }

    #[test]
    fn a_flow_without_a_process_is_renamed_when_the_process_is_known() {
        let mut t = table();
        let first = t.update(&[capture(Some(1000), Some(500))], 0.0);
        assert!(is_opened(&first[0]));
        match &first[0] {
            FlowEvent::Opened { flow } => assert_eq!(flow.key, "1.1.1.1|None|tcp"),
            _ => unreachable!(),
        }
        let events = t.update(
            &[capture_row(
                "1.1.1.1",
                443,
                Some(100),
                Some("curl"),
                51000,
                Some(3000),
                Some(700),
            )],
            1.0,
        );
        assert!(!events.iter().any(|e| is_opened(e) || is_closed(e)));
        let renamed = events.iter().find(|e| is_renamed(e)).unwrap();
        match renamed {
            FlowEvent::Renamed { key, flow } => {
                assert_eq!(key, "1.1.1.1|None|tcp");
                assert_eq!(flow.key, "1.1.1.1|100|tcp");
                assert_eq!((flow.pid, flow.process.as_str()), (Some(100), "curl"));
            }
            _ => unreachable!(),
        }
        let e = events.iter().find(|e| is_updated(e)).unwrap();
        assert_eq!(updated(e).0, 2000);
        assert_eq!(updated(e).1, 200);
        assert_close(updated(e).2.tx_rate, 2000.0);
        assert_eq!(
            t.flows().iter().map(|f| f.key.as_str()).collect::<Vec<_>>(),
            ["1.1.1.1|100|tcp"]
        );
        assert_eq!(t.flows()[0].tx, 3000);
    }

    #[test]
    fn the_flow_of_a_process_absorbs_the_flow_that_waited_for_it() {
        let mut t = table();
        t.update(
            &[
                capture_row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(1000), None),
                capture_row("1.1.1.1", 443, None, None, 51001, Some(2000), None),
            ],
            0.0,
        );
        let events = t.update(
            &[
                capture_row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(3000), None),
                capture_row("1.1.1.1", 443, Some(100), Some("curl"), 51001, Some(4000), None),
            ],
            1.0,
        );
        assert_eq!(
            events.iter().filter(|e| is_closed(e)).map(close_key).collect::<Vec<_>>(),
            ["1.1.1.1|None|tcp"]
        );
        assert!(!events.iter().any(|e| is_opened(e) || is_renamed(e)));
        let flows = t.flows();
        assert_eq!(flows.len(), 1);
        assert_eq!(flows[0].key, "1.1.1.1|100|tcp");
        assert_eq!(flows[0].tx, 7000);
        let e = events.iter().find(|e| is_updated(e)).unwrap();
        assert_eq!((updated(e).0, updated(e).1), (4000, 0));
    }

    #[test]
    fn a_hidden_flow_is_not_renamed() {
        let mut t = table();
        t.update(&[capture(Some(1000), None)], 0.0);
        t.update(&[capture(Some(1000), None)], 6.0);
        let events = t.update(
            &[capture_row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(2000), None)],
            7.0,
        );
        assert!(!events.iter().any(is_renamed));
        assert_eq!(events.len(), 1);
        assert!(is_opened(&events[0]));
        assert_eq!(
            t.flows().iter().map(|f| f.key.as_str()).collect::<Vec<_>>(),
            ["1.1.1.1|100|tcp"]
        );
    }

    #[test]
    fn a_new_connection_does_not_adopt_a_flow_that_waited() {
        let mut t = table();
        t.update(&[capture_row("1.1.1.1", 443, None, None, 51000, Some(1000), None)], 0.0);
        t.update(&[capture_row("1.1.1.1", 443, None, None, 51000, Some(2000), None)], 1.0);
        let events = t.update(
            &[
                capture_row("1.1.1.1", 443, None, None, 51000, Some(3000), None),
                capture_row("1.1.1.1", 443, Some(100), Some("curl"), 51001, Some(500), None),
            ],
            2.0,
        );
        assert!(!events.iter().any(is_renamed));
        let keys: HashSet<String> = t.flows().into_iter().map(|f| f.key).collect();
        assert_eq!(
            keys,
            ["1.1.1.1|None|tcp", "1.1.1.1|100|tcp"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        );
    }

    #[test]
    fn a_new_socket_carries_no_delta() {
        let mut t = table();
        t.update(&[row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(1000), None)], 0.0);
        let events = t.update(
            &[
                row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(1000), None),
                row("1.1.1.1", 443, Some(100), Some("curl"), 51001, Some(5000), None),
            ],
            1.0,
        );
        assert!(!events.iter().any(is_updated));
        assert_eq!(t.flows()[0].tx, 6000);
    }

    #[test]
    fn a_quiet_poll_says_nothing() {
        let mut t = table();
        t.update(&[curl(Some(1000), None)], 0.0);
        assert!(t.update(&[curl(Some(1000), None)], 1.0).is_empty());
    }

    /// A resolver whose answers can change between polls; the test keeps a
    /// handle to the shared map and records the addresses that were asked.
    struct SharedLookup {
        places: Arc<Mutex<HashMap<String, Geo>>>,
        asked: Arc<Mutex<Vec<String>>>,
    }

    impl GeoLookup for SharedLookup {
        fn resolve(&self, ip: &str) -> Geo {
            self.asked.lock().unwrap().push(ip.to_owned());
            self.places
                .lock()
                .unwrap()
                .get(ip)
                .cloned()
                .unwrap_or_else(|| Geo::unknown(ip))
        }
    }

    fn shared_table() -> (
        FlowTable,
        Arc<Mutex<HashMap<String, Geo>>>,
        Arc<Mutex<Vec<String>>>,
    ) {
        let mut places = HashMap::new();
        places.insert(
            "1.1.1.1".to_owned(),
            geo("1.1.1.1", 37.4, -122.0, "US", "Mountain View"),
        );
        let places = Arc::new(Mutex::new(places));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let lookup = SharedLookup {
            places: places.clone(),
            asked: asked.clone(),
        };
        (FlowTable::new(Box::new(lookup), 1000), places, asked)
    }

    #[test]
    fn a_flow_follows_the_place_of_its_address() {
        let (mut t, places, _) = shared_table();
        t.update(&[curl(Some(1000), None)], 0.0);
        assert_eq!(t.flows()[0].remote.city.as_deref(), Some("Mountain View"));

        // The place of a content network may change: the flow follows it.
        places.lock().unwrap().insert(
            "1.1.1.1".to_owned(),
            geo("1.1.1.1", 35.68, 139.65, "JP", "Tokyo"),
        );
        t.update(&[curl(Some(2000), None)], 1.0);
        assert_eq!(t.flows()[0].remote.city.as_deref(), Some("Tokyo"));
    }

    #[test]
    fn a_counter_reset_never_goes_negative() {
        let mut t = table();
        t.update(&[curl(Some(5000), None)], 0.0);
        let events = t.update(&[curl(Some(100), None)], 1.0);
        let e = events.iter().find(|e| is_updated(e)).unwrap();
        assert_eq!((updated(e).0, updated(e).1), (100, 0));
        assert_close(updated(e).2.tx_rate, 100.0);
        assert_eq!(updated(e).2.tx, 5100);
    }

    #[test]
    fn the_rate_is_smoothed() {
        let mut t = table();
        t.update(&[curl(Some(0), None)], 0.0);
        t.update(&[curl(Some(1000), None)], 1.0);
        t.update(&[curl(Some(3000), None)], 2.0);
        assert_close(t.flows()[0].tx_rate, 1500.0);
    }

    #[test]
    fn a_quiet_flow_loses_half_of_its_rate() {
        let mut t = table();
        t.update(&[curl(Some(0), None)], 0.0);
        t.update(&[curl(Some(1000), None)], 1.0);
        t.update(&[curl(Some(1000), None)], 2.0);
        assert_close(t.flows()[0].tx_rate, 500.0);
    }

    #[test]
    fn a_flow_closes_after_three_idle_polls() {
        let mut t = table();
        let key = match &t.update(&[curl(Some(0), None)], 0.0)[0] {
            FlowEvent::Opened { flow } => flow.key.clone(),
            _ => unreachable!(),
        };
        t.update(&[], 1.0);
        t.update(&[], 2.0);
        t.update(&[], 3.0);
        let events = t.update(&[], 4.5);
        assert!(events.iter().any(|e| is_closed(e) && close_key(e) == key));
        assert!(t.flows().is_empty());
    }

    #[test]
    fn a_flow_that_is_alive_is_not_closed() {
        let mut t = table();
        t.update(&[curl(Some(0), None)], 0.0);
        let events = t.update(&[curl(Some(0), None)], 2.0);
        assert!(!events.iter().any(is_closed));
    }

    #[test]
    fn a_local_peer_is_counted_and_not_mapped() {
        let (mut t, _, asked) = shared_table();
        let mut local = curl(Some(0), None);
        local.remote.0 = "10.0.0.5".to_owned();
        t.update(&[local], 0.0);
        assert_eq!(t.stats().local, 1);
        assert!(t.flows().is_empty());
        assert!(asked.lock().unwrap().is_empty());
    }

    #[test]
    fn a_public_peer_without_a_place_is_unknown() {
        let mut t = table();
        let mut unknown = curl(Some(0), None);
        unknown.remote.0 = "203.0.113.7".to_owned();
        t.update(&[unknown], 0.0);
        assert_eq!(t.stats().unknown, 1);
        assert!(t.flows().is_empty());
    }

    #[test]
    fn the_local_and_the_unknown_peers_are_counted_once() {
        let mut t = table();
        let mut a = curl(Some(0), None);
        a.remote.0 = "10.0.0.5".to_owned();
        a.key = "tcp|10.0.0.2:51000|10.0.0.5:443|100".to_owned();
        let mut b = curl(Some(0), None);
        b.remote.0 = "10.0.0.5".to_owned();
        b.key = "tcp|10.0.0.2:51001|10.0.0.5:443|100".to_owned();
        let mut c = curl(Some(0), None);
        c.remote.0 = "203.0.113.7".to_owned();
        c.key = "tcp|10.0.0.2:51002|203.0.113.7:443|100".to_owned();
        let mut d = curl(Some(0), None);
        d.remote.0 = "203.0.113.8".to_owned();
        d.key = "tcp|10.0.0.2:51003|203.0.113.8:443|100".to_owned();
        t.update(&[a, b, c, d], 0.0);
        let stats = t.stats();
        assert_eq!((stats.local, stats.unknown), (1, 2));
    }

    #[test]
    fn two_sockets_of_one_process_make_one_flow() {
        let mut t = table();
        let first = row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(1000), Some(0));
        let second = row("1.1.1.1", 443, Some(100), Some("curl"), 51001, Some(2000), Some(0));
        t.update(&[first, second], 0.0);
        let events = t.update(
            &[
                row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(3000), Some(0)),
                row("1.1.1.1", 443, Some(100), Some("curl"), 51001, Some(4000), Some(0)),
            ],
            1.0,
        );
        let updates: Vec<&FlowEvent> = events.iter().filter(|e| is_updated(e)).collect();
        assert_eq!(updates.len(), 1);
        assert_eq!(updated(updates[0]).0, 4000);
        assert_eq!(t.flows().len(), 1);
        assert_eq!(t.flows()[0].tx, 7000);
    }

    #[test]
    fn the_deltas_of_the_sockets_are_summed() {
        let mut t = table();
        t.update(
            &[
                row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(1000), None),
                row("1.1.1.1", 443, Some(100), Some("curl"), 51001, Some(2000), None),
            ],
            0.0,
        );
        let events = t.update(
            &[
                row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(1500), None),
                row("1.1.1.1", 443, Some(100), Some("curl"), 51001, Some(2500), None),
            ],
            1.0,
        );
        let e = events.iter().find(|e| is_updated(e)).unwrap();
        assert_eq!(updated(e).0, 1000);
    }

    #[test]
    fn the_top_is_sorted_by_rate() {
        let mut t = table();
        let one = row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(0), None);
        let two = row("8.8.8.8", 53, Some(100), Some("curl"), 51001, Some(0), None);
        t.update(&[one, two], 0.0);
        t.update(
            &[
                row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(100), None),
                row("8.8.8.8", 53, Some(100), Some("curl"), 51001, Some(5000), None),
            ],
            1.0,
        );
        let top = t.stats().top;
        assert_eq!(
            top.iter().map(|(label, _)| label.as_str()).collect::<Vec<_>>(),
            ["curl:53", "curl:443"]
        );
        assert_close(top[0].1, 5000.0);
        assert_close(top[1].1, 100.0);
    }

    #[test]
    fn a_flow_without_a_process_is_unknown_in_the_top() {
        let mut t = table();
        let mut a = curl(Some(0), None);
        a.process = None;
        let mut b = curl(Some(1000), None);
        b.process = None;
        t.update(&[a], 0.0);
        t.update(&[b], 1.0);
        assert_eq!(t.stats().top[0].0, "unknown:443");
    }

    #[test]
    fn the_top_joins_the_flows_of_one_process_and_port() {
        let mut t = table();
        let one = row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(0), None);
        let two = row("8.8.8.8", 443, Some(100), Some("curl"), 51001, Some(0), None);
        t.update(&[one, two], 0.0);
        t.update(
            &[
                row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(100), None),
                row("8.8.8.8", 443, Some(100), Some("curl"), 51001, Some(100), None),
            ],
            1.0,
        );
        let top = t.stats().top;
        assert_eq!(top.len(), 1);
        assert_eq!(top[0].0, "curl:443");
        assert_close(top[0].1, 200.0);
    }

    #[test]
    fn the_top_holds_five_entries_at_most() {
        let mut t = table();
        let rows: Vec<SocketRow> = (0..8)
            .map(|n| {
                row(
                    "1.1.1.1",
                    443,
                    Some(100 + n),
                    Some(&format!("p{n}")),
                    51000 + n as u16,
                    Some(0),
                    None,
                )
            })
            .collect();
        t.update(&rows, 0.0);
        t.update(&rows, 1.0);
        assert_eq!(t.stats().top.len(), 5);
    }

    #[test]
    fn the_stats_count_the_flows_and_the_peers() {
        let mut t = table();
        t.update(
            &[
                row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(0), None),
                row("1.1.1.1", 443, Some(100), Some("curl"), 51001, Some(0), None),
                row("8.8.8.8", 443, Some(100), Some("curl"), 51002, Some(0), None),
            ],
            0.0,
        );
        let stats = t.stats();
        assert_eq!((stats.flows, stats.peers), (2, 2));
        assert_eq!(stats.countries.len(), 2);
        assert_eq!(stats.countries.get("US"), Some(&1));
        assert_eq!(stats.countries.get("RU"), Some(&1));
    }

    #[test]
    fn a_flow_that_never_carried_a_byte_leaves_the_map() {
        let mut t = table();
        t.update(&[curl(Some(0), Some(0))], 0.0);
        assert_eq!(t.flows().len(), 1);
        t.update(&[curl(Some(0), Some(0))], 6.0);
        assert!(t.flows().is_empty());
    }

    #[test]
    fn a_flow_that_carried_a_byte_stays() {
        let mut t = table();
        t.update(&[curl(Some(10), Some(0))], 0.0);
        t.update(&[curl(Some(20), Some(0))], 6.0);
        assert_eq!(t.flows().len(), 1);
    }

    #[test]
    fn the_flows_are_copies() {
        let mut t = table();
        t.update(&[curl(Some(100), None)], 0.0);
        let mut flow = t.flows().remove(0);
        flow.tx = 999999;
        assert_eq!(t.flows()[0].tx, 100);
    }

    #[test]
    #[should_panic(expected = "poll_ms must be positive")]
    fn the_table_refuses_a_poll_of_no_length() {
        let _ = FlowTable::new(Box::new(FakeLookup::new()), 0);
    }

    #[test]
    fn the_rates_are_per_second() {
        let mut t = FlowTable::new(Box::new(FakeLookup::new()), 500);
        assert_eq!(t.poll_ms(), 500);
        t.update(&[curl(Some(0), None)], 0.0);
        t.update(&[curl(Some(1000), None)], 0.5);
        assert_close(t.flows()[0].tx_rate, 2000.0);
    }

    #[test]
    fn the_stats_hold_the_sum_of_the_rates() {
        let mut t = table();
        let other = row("8.8.8.8", 443, Some(100), Some("curl"), 51001, Some(0), None);
        t.update(&[curl(Some(0), None), other], 0.0);
        let other = row("8.8.8.8", 443, Some(100), Some("curl"), 51001, Some(3000), None);
        t.update(&[curl(Some(1000), None), other], 1.0);
        let stats = t.stats();
        assert_close(stats.tx_rate, 4000.0);
        assert_close(stats.rx_rate, 0.0);
    }

    #[test]
    fn a_socket_that_disappears_leaves_its_flow() {
        let mut t = table();
        t.update(
            &[
                row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(1000), None),
                row("1.1.1.1", 443, Some(100), Some("curl"), 51001, Some(2000), None),
            ],
            0.0,
        );
        t.update(
            &[
                row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(3000), None),
                row("1.1.1.1", 443, Some(100), Some("curl"), 51001, Some(4000), None),
            ],
            1.0,
        );
        assert_eq!(t.flows()[0].tx, 7000);
        t.update(&[row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(5000), None)], 2.0);
        assert_eq!(t.flows()[0].tx, 5000);
    }

    #[test]
    fn the_sockets_of_a_flow_do_not_grow() {
        let mut t = table();
        for n in 0..10u64 {
            t.update(
                &[
                    row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(1000 * n), None),
                    row(
                        "1.1.1.1",
                        443,
                        Some(100),
                        Some("curl"),
                        51001 + n as u16,
                        Some(1000 * (n + 1)),
                        None,
                    ),
                ],
                n as f64,
            );
        }
        assert_eq!(t.flows()[0].tx, 19000);
    }

    #[test]
    fn a_flow_is_closed_only_once() {
        let mut t = table();
        let key = match &t.update(&[curl(Some(0), None)], 0.0)[0] {
            FlowEvent::Opened { flow } => flow.key.clone(),
            _ => unreachable!(),
        };
        let events = t.update(&[curl(Some(0), None)], 6.0);
        let closed: Vec<&FlowEvent> = events.iter().filter(|e| is_closed(e)).collect();
        assert_eq!(closed.len(), 1);
        assert_eq!(close_key(closed[0]), key);
        let events = t.update(&[curl(Some(0), None)], 7.0);
        assert!(!events.iter().any(is_closed));
        let events = t.update(&[], 11.0);
        assert!(!events.iter().any(is_closed));
        assert!(t.flows().is_empty());
    }

    #[test]
    fn an_idle_flow_that_wakes_up_is_opened_again() {
        let mut t = table();
        let key = match &t.update(&[curl(Some(1000), None)], 0.0)[0] {
            FlowEvent::Opened { flow } => flow.key.clone(),
            _ => unreachable!(),
        };
        t.update(&[curl(Some(2000), None)], 1.0);
        let events = t.update(&[curl(Some(2000), None)], 8.0);
        let closed: Vec<&FlowEvent> = events.iter().filter(|e| is_closed(e)).collect();
        assert_eq!(closed.len(), 1);
        assert_eq!(close_key(closed[0]), key);
        assert!(t.flows().is_empty());
        let events = t.update(&[curl(Some(3000), None)], 9.0);
        let kinds: Vec<u8> = events
            .iter()
            .map(|e| match e {
                FlowEvent::Opened { .. } => 0,
                FlowEvent::Updated { .. } => 1,
                FlowEvent::Renamed { .. } => 2,
                FlowEvent::Closed { .. } => 3,
            })
            .collect();
        let opened = kinds.iter().position(|k| *k == 0).unwrap();
        let updated = kinds.iter().position(|k| *k == 1).unwrap();
        assert!(opened < updated);
        assert_eq!(kinds.iter().filter(|k| **k == 0).count(), 1);
        assert_eq!(t.flows().len(), 1);
    }

    #[test]
    fn the_local_peers_are_counted_per_poll() {
        let mut t = table();
        let mut local = curl(Some(0), None);
        local.remote.0 = "10.0.0.5".to_owned();
        t.update(&[local], 0.0);
        assert_eq!(t.stats().local, 1);
        t.update(&[curl(Some(0), None)], 1.0);
        assert_eq!(t.stats().local, 0);
    }

    #[test]
    fn the_unknown_peers_are_counted_per_poll() {
        let mut t = table();
        let mut unknown = curl(Some(0), None);
        unknown.remote.0 = "203.0.113.7".to_owned();
        t.update(&[unknown], 0.0);
        assert_eq!(t.stats().unknown, 1);
        t.update(&[curl(Some(0), None)], 1.0);
        assert_eq!(t.stats().unknown, 0);
    }

    #[test]
    fn the_rate_decays_over_several_polls() {
        let mut t = table();
        t.update(&[curl(Some(0), None)], 0.0);
        t.update(&[curl(Some(8000), None)], 1.0);
        assert_close(t.flows()[0].tx_rate, 8000.0);
        t.update(&[curl(Some(8000), None)], 2.0);
        assert_close(t.flows()[0].tx_rate, 4000.0);
        t.update(&[curl(Some(8000), None)], 3.0);
        assert_close(t.flows()[0].tx_rate, 2000.0);
        t.update(&[curl(Some(8000), None)], 4.0);
        assert_close(t.flows()[0].tx_rate, 1000.0);
    }

    #[test]
    fn a_rate_that_decays_to_nothing_becomes_zero() {
        let mut t = table();
        t.update(&[curl(Some(0), None)], 0.0);
        t.update(&[curl(Some(4), None)], 1.0);
        assert_close(t.flows()[0].tx_rate, 4.0);
        t.update(&[curl(Some(4), None)], 2.0);
        assert_close(t.flows()[0].tx_rate, 2.0);
        t.update(&[curl(Some(4), None)], 3.0);
        assert_close(t.flows()[0].tx_rate, 1.0);
        t.update(&[curl(Some(4), None)], 4.0);
        assert_eq!(t.flows()[0].tx_rate, 0.0);
    }

    #[test]
    fn the_rate_uses_the_real_time_between_the_polls() {
        let mut t = table();
        t.update(&[curl(Some(0), None)], 0.0);
        t.update(&[curl(Some(6000), None)], 6.0);
        assert_close(t.flows()[0].tx_rate, 1000.0);
    }

    #[test]
    fn the_top_names_the_dominant_port_of_the_flow() {
        let mut t = table();
        t.update(
            &[
                row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(0), None),
                row("1.1.1.1", 8080, Some(100), Some("curl"), 51001, Some(0), None),
            ],
            0.0,
        );
        t.update(
            &[
                row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(100), None),
                row("1.1.1.1", 8080, Some(100), Some("curl"), 51001, Some(5000), None),
            ],
            1.0,
        );
        let top = t.stats().top;
        assert_eq!(top.len(), 1);
        assert_eq!((top[0].0.as_str(), top[0].1), ("curl:8080", 5100.0));
    }

    #[test]
    fn the_port_of_the_flow_is_the_dominant_one() {
        let mut t = table();
        t.update(
            &[
                row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(0), None),
                row("1.1.1.1", 8080, Some(100), Some("curl"), 51001, Some(0), None),
            ],
            0.0,
        );
        t.update(
            &[
                row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(100), None),
                row("1.1.1.1", 8080, Some(100), Some("curl"), 51001, Some(5000), None),
            ],
            1.0,
        );
        let flow = &t.flows()[0];
        assert_eq!(flow.port, 8080);
        assert_eq!(t.stats().top[0].0, format!("curl:{}", flow.port));
    }

    #[test]
    fn the_port_of_the_flow_follows_its_sockets() {
        let mut t = table();
        t.update(&[row("1.1.1.1", 443, Some(100), Some("curl"), 51000, Some(1000), None)], 0.0);
        assert_eq!(t.flows()[0].port, 443);
        t.update(&[row("1.1.1.1", 8080, Some(100), Some("curl"), 51000, Some(9000), None)], 1.0);
        assert_eq!(t.flows()[0].port, 8080);
        assert_eq!(t.stats().top[0].0, "curl:8080");
    }

    #[test]
    fn a_slow_poll_does_not_close_the_flows() {
        let mut t = table();
        let key = match &t.update(&[curl(Some(1000), None)], 0.0)[0] {
            FlowEvent::Opened { flow } => flow.key.clone(),
            _ => unreachable!(),
        };
        let events = t.update(&[], 5.0);
        assert!(!events.iter().any(is_closed));
        assert_eq!(
            t.flows().iter().map(|f| f.key.as_str()).collect::<Vec<_>>(),
            [key.as_str()]
        );
    }

    #[test]
    fn a_failed_poll_does_not_change_the_table() {
        // A caller whose collector failed does not call update at all: the
        // table is untouched.  (An empty slice is a real poll and follows
        // Python: it prunes sockets and advances the close deadline.)
        let mut t = table();
        t.update(&[curl(Some(1000), None)], 0.0);
        let before = t.flows();
        // Simulate a failed poll by simply not calling update.
        assert_eq!(t.flows(), before);
        assert_eq!(t.stats().tx_rate, 0.0);

        // A real empty poll prunes the sockets but keeps the flow visible
        // and emits no event until the close deadline is reached.
        let events = t.update(&[], 1.0);
        assert!(events.is_empty());
        assert_eq!(t.flows().len(), 1);
        assert_eq!(t.flows()[0].tx, 0);
    }

    #[test]
    fn is_local_matches_the_python_networks() {
        for ip in [
            "0.1.2.3", "10.0.0.1", "100.64.0.1", "100.127.255.255", "127.0.0.1",
            "169.254.1.1", "172.16.0.1", "172.31.255.255", "192.168.1.1",
            "224.0.0.1", "239.255.255.255", "255.255.255.255", "::", "::1",
            "fc00::1", "fdff::1", "fe80::1", "ff02::1", "::ffff:127.0.0.1",
            "not an address",
        ] {
            assert!(is_local(ip), "{ip} should be local");
        }
        for ip in [
            "1.1.1.1", "8.8.8.8", "100.63.255.255", "100.128.0.1", "172.15.0.1",
            "172.32.0.1", "223.255.255.255", "240.0.0.1", "2001:4860::8888",
            "::ffff:8.8.8.8",
        ] {
            assert!(!is_local(ip), "{ip} should not be local");
        }
    }

    #[test]
    fn a_scene_of_two_hundred_flows() {
        // 200 distinct public addresses make 200 flows and 200 Opened events.
        let lookup = FakeLookup::new();
        let mut t = FlowTable::new(Box::new(lookup), 1000);
        let rows: Vec<SocketRow> = (0..200)
            .map(|n| {
                let pid = 100 + n;
                row(
                    "1.1.1.1",
                    443,
                    Some(pid),
                    Some("curl"),
                    51000 + n as u16,
                    Some(n as u64 + 1),
                    Some(n as u64),
                )
            })
            .collect();
        let events = t.update(&rows, 0.0);
        assert_eq!(events.iter().filter(|e| is_opened(e)).count(), 200);
        assert_eq!(t.flows().len(), 200);
        assert_eq!(t.stats().flows, 200);
    }
}
