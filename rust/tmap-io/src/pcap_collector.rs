//! Live packet capture, ported from `trafficmap.collector_pcap.PcapCollector`.
//!
//! `tshark` prints one line per packet; reader threads turn those lines into
//! packets and collect the errors of the capture.  `poll()` folds the packets
//! into five-tuples and answers with the same socket rows as `ss`, so the flow
//! table cannot tell the two collectors apart.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::Value;
use tmap_core::{Burst, SocketRow};

use crate::pcap::parse_packet_line;

/// The wording of the error when the capture is not allowed.
const NO_PRIVILEGES: &str = "capture needs privileges: run as root, or once: sudo setcap cap_net_raw,cap_net_admin=eip $(command -v dumpcap)";
const MISSING_TSHARK: &str = "tshark is required for packet capture (install wireshark-common or tshark)";

const PERMISSION_WORDS: [&str; 4] = ["denied", "access", "permission", "Отказано в доступе"];
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const START_GRACE: Duration = Duration::from_millis(500);
const STDERR_TAIL: usize = 20;
const MAX_EVENTS: usize = 100_000;

/// The addresses of the loopback, which are always ours.
const LOOPBACK: [&str; 2] = ["127.0.0.1", "::1"];

/// One flow of packets between two ends, with counters that never reset.
#[derive(Debug)]
struct Flow {
    proto: String,
    local: (String, u16),
    remote: (String, u16),
    sent: u64,
    received: u64,
    pid: Option<i64>,
    process: Option<String>,
    last_seen: Instant,
}

#[derive(Default)]
struct State {
    flows: HashMap<String, Flow>,
    events: VecDeque<(f64, String, u64, String)>,
    local_packets: u64,
    transit_packets: u64,
}

/// The collector of the packets of the machine.
pub struct PcapCollector {
    command: Vec<String>,
    addresses: HashSet<String>,
    lookup_processes: bool,
    started: AtomicBool,
    process: Mutex<Option<Child>>,
    sender: Mutex<Option<Sender<tmap_core::Packet>>>,
    packets: Mutex<Option<Receiver<tmap_core::Packet>>>,
    errors: Arc<Mutex<VecDeque<String>>>,
    stderr_done: Arc<AtomicBool>,
    state: Mutex<State>,
}

impl PcapCollector {
    /// Build the standard `tshark` command for an interface or a file.
    pub fn new(
        interface: &str,
        pcap_file: Option<&Path>,
        addresses: Option<HashSet<String>>,
    ) -> Result<Self, String> {
        if !interface.is_empty() && pcap_file.is_some() {
            return Err("give an interface or a file of packets, not both".to_owned());
        }
        let found = addresses.unwrap_or_else(local_addresses);
        if found.is_empty() {
            return Err(
                "cannot read the addresses of the machine (ip -j addr show): the packets cannot be attributed to it"
                    .to_owned(),
            );
        }
        let mut command = vec![
            "tshark".to_owned(),
            "-n".to_owned(),
            "-l".to_owned(),
            "-T".to_owned(),
            "fields".to_owned(),
        ];
        for field in crate::pcap::FIELDS {
            command.push("-e".to_owned());
            command.push(field.to_owned());
        }
        command.extend([
            "-E".to_owned(),
            "separator=,".to_owned(),
            "-E".to_owned(),
            "occurrence=f".to_owned(),
        ]);
        match pcap_file {
            Some(path) => command.extend(["-r".to_owned(), path.display().to_string()]),
            None => command.extend([
                "-i".to_owned(),
                if interface.is_empty() {
                    default_interface()
                } else {
                    interface.to_owned()
                },
            ]),
        }
        let program = command.first().map(String::as_str).unwrap_or("");
        if find_program(program).is_none() {
            return Err(MISSING_TSHARK.to_owned());
        }
        Ok(Self::with_command(command, found, true))
    }

    /// Build a collector with an explicit command, for tests and recordings.
    pub fn with_command(
        command: Vec<String>,
        addresses: HashSet<String>,
        lookup_processes: bool,
    ) -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            command,
            addresses,
            lookup_processes,
            started: AtomicBool::new(false),
            process: Mutex::new(None),
            sender: Mutex::new(Some(sender)),
            packets: Mutex::new(Some(receiver)),
            errors: Arc::new(Mutex::new(VecDeque::new())),
            stderr_done: Arc::new(AtomicBool::new(false)),
            state: Mutex::new(State::default()),
        }
    }

    fn start(&self) -> Result<(), String> {
        if self.started.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let mut parts = self.command.iter();
        let program = parts.next().ok_or_else(|| "empty capture command".to_owned())?;
        let mut command = Command::new(program);
        command
            .args(parts)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|exc| format!("cannot start the capture: {exc}"))?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        *self.process.lock().unwrap() = Some(child);

        let sender = self.sender.lock().unwrap().clone();
        if let (Some(stdout), Some(sender)) = (stdout, sender) {
            std::thread::Builder::new()
                .name("tmap-pcap".to_owned())
                .spawn(move || read_packets(stdout, sender))
                .map_err(|exc| format!("cannot start the packet reader: {exc}"))?;
        }
        if let Some(stderr) = stderr {
            let errors = Arc::clone(&self.errors);
            let done = Arc::clone(&self.stderr_done);
            std::thread::Builder::new()
                .name("tmap-pcap-errors".to_owned())
                .spawn(move || read_errors(stderr, errors, done))
                .map_err(|exc| format!("cannot start the error reader: {exc}"))?;
        }

        // A capture that cannot start dies at once: report the real error
        // before the first poll instead of showing an empty map.
        let deadline = Instant::now() + START_GRACE;
        while Instant::now() < deadline {
            if self.is_dead() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if self.failure_code().is_some_and(|code| code != 0) {
            return Err(self.failure());
        }
        Ok(())
    }

    /// Read the packets of the last polling interval as socket rows.
    pub fn poll(&self) -> Result<Vec<SocketRow>, String> {
        self.start()?;
        if let Some(code) = self.failure_code() {
            if code != 0 {
                return Err(self.failure());
            }
        }
        self.read_all();
        self.drain_finished();
        self.evict_idle();
        Ok(self.rows())
    }

    fn is_dead(&self) -> bool {
        self.process
            .lock()
            .unwrap()
            .as_mut()
            .and_then(|child| child.try_wait().ok().flatten())
            .is_some()
    }

    fn failure_code(&self) -> Option<i32> {
        self.process
            .lock()
            .unwrap()
            .as_mut()
            .and_then(|child| child.try_wait().ok().flatten())
            .map(|status| status.code().unwrap_or(-1))
    }

    fn failure(&self) -> String {
        let deadline = Instant::now() + Duration::from_secs(1);
        while !self.stderr_done.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let text = self.errors.lock().unwrap().iter().cloned().collect::<Vec<_>>().join(" ");
        if PERMISSION_WORDS.iter().any(|word| text.contains(word)) {
            NO_PRIVILEGES.to_owned()
        } else {
            format!("packet capture stopped: {text}")
        }
    }

    fn read_all(&self) {
        let receiver = self.packets.lock().unwrap();
        let Some(receiver) = receiver.as_ref() else {
            return;
        };
        let mut state = self.state.lock().unwrap();
        while let Ok(packet) = receiver.try_recv() {
            account(&mut state, &self.addresses, packet);
        }
    }

    fn drain_finished(&self) {
        if !self.is_dead() {
            return;
        }
        // Give the reader a moment to hand over the last lines of a file.
        std::thread::sleep(Duration::from_millis(10));
        self.read_all();
    }

    fn evict_idle(&self) {
        let mut state = self.state.lock().unwrap();
        let now = Instant::now();
        state
            .flows
            .retain(|_, flow| now.duration_since(flow.last_seen) <= IDLE_TIMEOUT);
    }

    fn rows(&self) -> Vec<SocketRow> {
        let processes = if self.lookup_processes {
            process_table()
        } else {
            HashMap::new()
        };
        let mut state = self.state.lock().unwrap();
        let mut rows = Vec::with_capacity(state.flows.len());
        for flow in state.flows.values_mut() {
            if let Some(&(pid, ref process)) = processes.get(&flow.local.1) {
                if flow.pid.is_none() || flow.pid == Some(pid) {
                    flow.pid = Some(pid);
                    flow.process = process.clone();
                }
            }
            rows.push(SocketRow {
                proto: flow.proto.clone(),
                local: flow.local.clone(),
                remote: flow.remote.clone(),
                state: "ESTAB".to_owned(),
                pid: flow.pid,
                process: flow.process.clone(),
                bytes_sent: Some(flow.sent),
                bytes_received: Some(flow.received),
                key: format!(
                    "{}|{}:{}|{}:{}",
                    flow.proto, flow.local.0, flow.local.1, flow.remote.0, flow.remote.1
                ),
            });
        }
        rows
    }

    /// The traffic of the peers since the last call, busiest first.
    pub fn drain_bursts(&self) -> Vec<Burst> {
        let mut state = self.state.lock().unwrap();
        if state.events.is_empty() {
            return Vec::new();
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |value| value.as_secs_f64());
        let mut totals: HashMap<(String, String), (u64, u64)> = HashMap::new();
        let mut newest: HashMap<(String, String), f64> = HashMap::new();
        for (ts, remote, size, proto) in state.events.drain(..) {
            let counter = totals.entry((remote.clone(), proto.clone())).or_insert((0, 0));
            counter.0 += size;
            counter.1 += 1;
            if ts > *newest.get(&(remote.clone(), proto.clone())).unwrap_or(&0.0) {
                newest.insert((remote, proto), ts);
            }
        }
        let mut bursts: Vec<Burst> = totals
            .into_iter()
            .filter(|(_, (bytes, _))| *bytes > 0)
            .map(|((remote, proto), (bytes, packets))| {
                let age = (now - newest[&(remote.clone(), proto.clone())]).max(0.0);
                Burst {
                    remote,
                    bytes,
                    packets,
                    proto,
                    age,
                }
            })
            .collect();
        bursts.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.remote.cmp(&b.remote)));
        bursts
    }

    /// Stop the capture and its readers.
    pub fn close(&self) {
        if let Some(child) = self.process.lock().unwrap().as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.started.store(false, Ordering::SeqCst);
    }
}

impl Drop for PcapCollector {
    fn drop(&mut self) {
        self.close();
    }
}

fn account(state: &mut MutexGuard<'_, State>, addresses: &HashSet<String>, packet: tmap_core::Packet) {
    let src_ours = addresses.contains(&packet.src);
    let dst_ours = addresses.contains(&packet.dst);
    let (local, remote, outgoing) = if src_ours && dst_ours {
        state.local_packets += 1;
        return;
    } else if src_ours {
        (
            (packet.src.clone(), packet.src_port),
            (packet.dst.clone(), packet.dst_port),
            true,
        )
    } else if dst_ours {
        (
            (packet.dst.clone(), packet.dst_port),
            (packet.src.clone(), packet.src_port),
            false,
        )
    } else {
        state.transit_packets += 1;
        return;
    };
    if packet.proto != "tcp" && packet.proto != "udp" {
        return;
    }
    let key = format!(
        "{}|{}:{}|{}:{}",
        packet.proto, local.0, local.1, remote.0, remote.1
    );
    let event_remote = remote.0.clone();
    let flow = state.flows.entry(key).or_insert_with(|| Flow {
        proto: packet.proto.clone(),
        local,
        remote,
        sent: 0,
        received: 0,
        pid: None,
        process: None,
        last_seen: Instant::now(),
    });
    if outgoing {
        flow.sent += packet.size;
    } else {
        flow.received += packet.size;
    }
    flow.last_seen = Instant::now();
    state.events.push_back((packet.ts, event_remote, packet.size, packet.proto));
    while state.events.len() > MAX_EVENTS {
        state.events.pop_front();
    }
}

fn read_packets(stdout: std::process::ChildStdout, sender: Sender<tmap_core::Packet>) {
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if let Some(packet) = parse_packet_line(&line) {
            if sender.send(packet).is_err() {
                break;
            }
        }
    }
}

fn read_errors(
    stderr: std::process::ChildStderr,
    errors: Arc<Mutex<VecDeque<String>>>,
    done: Arc<AtomicBool>,
) {
    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
        let text = line.trim();
        if !text.is_empty() {
            let mut errors = errors.lock().unwrap();
            errors.push_back(text.to_owned());
            while errors.len() > STDERR_TAIL {
                errors.pop_front();
            }
        }
    }
    done.store(true, Ordering::SeqCst);
}

/// The addresses of this machine, from `ip -j addr show`.
pub fn local_addresses() -> HashSet<String> {
    let Some(text) = run(&["ip", "-j", "addr", "show"]) else {
        return HashSet::new();
    };
    let Ok(Value::Array(interfaces)) = serde_json::from_str::<Value>(&text) else {
        return HashSet::new();
    };
    let mut addresses: HashSet<String> = LOOPBACK.iter().map(|value| (*value).to_owned()).collect();
    for interface in interfaces {
        let Some(info) = interface.get("addr_info").and_then(Value::as_array) else {
            continue;
        };
        for info in info {
            if let Some(local) = info.get("local").and_then(Value::as_str) {
                if !local.is_empty() {
                    addresses.insert(local.to_owned());
                }
            }
        }
    }
    addresses
}

/// The interface of the route to the internet.
pub fn default_interface() -> String {
    if let Some(text) = run(&["ip", "-j", "route", "get", "1.1.1.1"]) {
        if let Ok(Value::Array(routes)) = serde_json::from_str::<Value>(&text) {
            for route in routes {
                if let Some(device) = route.get("dev").and_then(Value::as_str) {
                    if !device.is_empty() {
                        return device.to_owned();
                    }
                }
            }
        }
    }
    if let Some(text) = run(&["ip", "route", "show", "default"]) {
        let words: Vec<&str> = text.split_whitespace().collect();
        for (index, word) in words.iter().enumerate() {
            if *word == "dev" && index + 1 < words.len() {
                return words[index + 1].to_owned();
            }
        }
    }
    String::new()
}

fn find_program(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|directory| directory.join(name))
            .find(|path| path.is_file())
    })
}

fn run(arguments: &[&str]) -> Option<String> {
    let output = Command::new(arguments[0])
        .args(&arguments[1..])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn process_table() -> HashMap<u16, (i64, Option<String>)> {
    let mut table = HashMap::new();
    let Some(output) = run(&["ss", "-H", "-p", "-n", "-t", "-u"]) else {
        return table;
    };
    for row in crate::ss::parse_sockets(&output) {
        if let Some(pid) = row.pid {
            table.insert(row.local.1, (pid, row.process));
        }
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addresses() -> HashSet<String> {
        ["192.168.1.10".to_owned(), "2001:db8::10".to_owned()].into_iter().collect()
    }

    fn sample_lines() -> &'static str {
        "1712345678.0,192.168.1.10,1.1.1.1,,,6,,60,,74,51000,443,,\n\
         1712345678.1,8.8.8.8,192.168.1.10,,,6,,80,,84,53,52000,,\n\
         1712345678.2,1.1.1.1,8.8.8.8,,,6,,60,,74,443,53,,\n\
         1712345678.3,192.168.1.10,192.168.1.10,,,6,,60,,74,51000,51000,,"
    }

    fn fixture_command() -> Vec<String> {
        let path = std::env::temp_dir().join("tmap-pcap-lines.txt");
        std::fs::write(&path, sample_lines()).unwrap();
        vec!["cat".to_owned(), path.display().to_string()]
    }

    #[test]
    fn accounts_only_the_traffic_of_the_machine() {
        let collector = PcapCollector::with_command(fixture_command(), addresses(), false);
        let rows = collector.poll().unwrap();
        assert_eq!(rows.len(), 2, "transit and local packets are not flows");
        let outgoing = rows.iter().find(|row| row.bytes_sent > Some(0)).unwrap();
        assert_eq!(outgoing.remote.0, "1.1.1.1");
        assert_eq!(outgoing.bytes_sent, Some(60));
        let incoming = rows.iter().find(|row| row.bytes_received > Some(0)).unwrap();
        assert_eq!(incoming.remote.0, "8.8.8.8");
        assert_eq!(incoming.bytes_received, Some(80));
    }

    #[test]
    fn the_key_of_a_row_does_not_change() {
        let collector = PcapCollector::with_command(fixture_command(), addresses(), false);
        let first = collector.poll().unwrap();
        let second = collector.poll().unwrap();
        assert_eq!(first.len(), second.len());
        for row in &second {
            assert_eq!(row.key, format!("{}|{}:{}|{}:{}", row.proto, row.local.0, row.local.1, row.remote.0, row.remote.1));
        }
    }

    #[test]
    fn bursts_are_busiest_first_and_drained_once() {
        let collector = PcapCollector::with_command(fixture_command(), addresses(), false);
        collector.poll().unwrap();
        let bursts = collector.drain_bursts();
        assert_eq!(bursts.len(), 2);
        assert_eq!(bursts[0].remote, "8.8.8.8");
        assert_eq!(bursts[0].bytes, 80);
        assert!(collector.drain_bursts().is_empty());
    }

    #[test]
    fn a_permission_error_is_explained() {
        let path = std::env::temp_dir().join("tmap-pcap-fail.sh");
        std::fs::write(
            &path,
            "#!/bin/sh\necho 'permission denied' >&2\nexit 1\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let collector =
            PcapCollector::with_command(vec![path.display().to_string()], addresses(), false);
        let error = collector.poll().unwrap_err();
        assert_eq!(error, NO_PRIVILEGES);
    }

    #[test]
    fn local_addresses_include_the_loopback() {
        let found = local_addresses();
        assert!(found.contains("127.0.0.1"));
        assert!(found.contains("::1"));
    }
}
