//! Headless dump: the flows of the machine as lines of JSON.
//!
//! This is the Rust counterpart of `tmap --dump`.  It never touches the
//! terminal, writes one JSON object per line and stops cleanly on SIGTERM.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use clap::Parser;
use serde_json::{json, Value};
use tmap_core::config::{default_config, parse_anchor};
use tmap_core::{Config, Flow, FlowEvent, GeoLookup, SocketRow};
use tmap_geo::GeoResolver;
use tmap_io::mock::MockCollector;
use tmap_io::PcapCollector;
use tmap_io::ss::parse_sockets;

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn stop(_signal: i32) {
    STOP.store(true, Ordering::SeqCst);
}

#[derive(Parser, Debug)]
#[command(name = "tmap-dump", about = "Write the flows of the machine as JSONL")]
struct Cli {
    /// Write the events to this file
    #[arg(long)]
    dump: PathBuf,

    /// Replay a mock recording instead of reading the sockets
    #[arg(long)]
    mock: Option<PathBuf>,

    /// How to read the traffic: pcap or ss
    #[arg(long, default_value = "pcap")]
    capture: String,

    /// Interface to capture on; empty means the route to the internet
    #[arg(long, default_value = "")]
    iface: String,

    /// Read packets from a file instead of capturing live
    #[arg(long)]
    pcap_file: Option<PathBuf>,

    /// Collector interval in milliseconds
    #[arg(long, default_value_t = 1000)]
    poll_ms: u64,

    /// City MMDB
    #[arg(long)]
    city_db: Option<PathBuf>,

    /// ASN MMDB
    #[arg(long)]
    asn_db: Option<PathBuf>,

    /// Directory for the land cache
    #[arg(long)]
    cache_dir: Option<PathBuf>,

    /// Position of this machine as LAT,LON
    #[arg(long)]
    anchor: Option<String>,

    /// Do not resolve the position of this machine
    #[arg(long)]
    no_anchor: bool,

    /// Send diagnostics to stderr
    #[arg(long)]
    verbose: bool,
}

fn main() {
    let code = match run(Cli::parse()) {
        Ok(()) => 0,
        Err(message) => {
            eprintln!("tmap: {message}");
            2
        }
    };
    std::process::exit(code);
}

fn run(cli: Cli) -> Result<(), String> {
    let mut cfg: Config = default_config();
    cfg.dump = Some(cli.dump.clone());
    cfg.mock = cli.mock.clone();
    cfg.poll_ms = cli.poll_ms;
    if !matches!(cli.capture.as_str(), "pcap" | "ss") {
        return Err(format!("capture must be one of pcap, ss, got {:?}", cli.capture));
    }
    cfg.capture = cli.capture.clone();
    cfg.iface = cli.iface;
    cfg.pcap_file = cli.pcap_file;
    if let Some(path) = cli.city_db {
        cfg.city_db = path;
    }
    if let Some(path) = cli.asn_db {
        cfg.asn_db = Some(path);
    }
    if let Some(path) = cli.cache_dir {
        cfg.cache_dir = path;
    }
    if !cli.no_anchor {
        if let Some(text) = cli.anchor.as_deref() {
            cfg.anchor = Some(parse_anchor(text)?);
        }
    }
    cfg.no_anchor = cli.no_anchor;

    let mut resolver = GeoResolver::new(
        &cfg.city_db,
        cfg.asn_db.as_deref(),
        &cfg.cache_dir,
        false,
    )?;
    if let Some((lat, lon)) = cfg.anchor {
        resolver.set_home(lat, lon);
    }

    let collector = make_collector(&cfg)?;
    let mut table = tmap_core::flows::FlowTable::new(
        Box::new(resolver) as Box<dyn GeoLookup>,
        cfg.poll_ms,
    );
    let interval = Duration::from_millis(cfg.poll_ms);
    let started = Instant::now();

    unsafe {
        libc::signal(libc::SIGTERM, stop as usize);
        libc::signal(libc::SIGINT, stop as usize);
    }

    let file = File::create(&cfg.dump.clone().unwrap())
        .map_err(|exc| format!("cannot write the dump: {exc}"))?;
    let mut out = BufWriter::new(file);
    while !STOP.load(Ordering::SeqCst) {
        let now = started.elapsed().as_secs_f64();
        let rows = match collector.rows() {
            Ok(rows) => rows,
            Err(exc) => {
                if cli.verbose {
                    eprintln!("tmap: cannot read the sockets: {exc}");
                }
                std::thread::sleep(interval);
                continue;
            }
        };
        let events = table.update(&rows, now);
        for event in events {
            for record in records(&event, now) {
                let line = serde_json::to_string(&record)
                    .map_err(|exc| format!("cannot encode a record: {exc}"))?;
                out.write_all(line.as_bytes())
                    .and_then(|()| out.write_all(b"\n"))
                    .map_err(|exc| format!("cannot write the dump: {exc}"))?;
            }
        }
        out.flush()
            .map_err(|exc| format!("cannot flush the dump: {exc}"))?;
        std::thread::sleep(interval);
    }
    Ok(())
}

/// The source of socket rows: a mock recording or the `ss` command.
enum Source {
    Mock(MockCollector),
    Ss,
    Pcap(PcapCollector),
}

impl Source {
    fn rows(&self) -> Result<Vec<SocketRow>, String> {
        match self {
            Source::Mock(collector) => collector.poll(),
            Source::Pcap(collector) => collector.poll(),
            Source::Ss => {
                let output = Command::new("ss")
                    .args(["-H", "-p", "-n", "-t", "-u", "-i"])
                    .output()
                    .map_err(|exc| format!("cannot run ss: {exc}"))?;
                if !output.status.success() {
                    return Err("ss exited with a failure".to_owned());
                }
                Ok(parse_sockets(&String::from_utf8_lossy(&output.stdout)))
            }
        }
    }
}

fn make_collector(cfg: &Config) -> Result<Source, String> {
    if let Some(path) = &cfg.mock {
        return Ok(Source::Mock(MockCollector::new(path)?));
    }
    if cfg.capture == "ss" {
        return Ok(Source::Ss);
    }
    Ok(Source::Pcap(PcapCollector::new(&cfg.iface, cfg.pcap_file.as_deref(), None)?))
}

/// The JSON objects that describe one event, as in `dump._records`.
fn records(event: &FlowEvent, now: f64) -> Vec<Value> {
    match event {
        FlowEvent::Renamed { key, flow } => vec![
            json!({"t": now, "type": "closed", "key": key}),
            flow_record(flow, now, "opened", 0, 0),
        ],
        FlowEvent::Opened { flow } => vec![flow_record(flow, now, "opened", 0, 0)],
        FlowEvent::Updated { flow, dtx, drx } => {
            vec![flow_record(flow, now, "updated", *dtx, *drx)]
        }
        FlowEvent::Closed { key } => {
            vec![json!({"t": now, "type": "closed", "key": key})]
        }
    }
}

fn flow_record(flow: &Flow, now: f64, kind: &str, dtx: u64, drx: u64) -> Value {
    json!({
        "t": now,
        "type": kind,
        "ip": flow.remote.ip,
        "port": flow.port,
        "proto": flow.proto,
        "process": if flow.process.is_empty() { Value::Null } else { Value::String(flow.process.clone()) },
        "pid": flow.pid,
        "tx": flow.tx,
        "rx": flow.rx,
        "dtx": dtx,
        "drx": drx,
        "lat": flow.remote.lat,
        "lon": flow.remote.lon,
        "country": flow.remote.country,
    })
}
