//! Shared data model, ported from the Python dataclasses.

use std::path::PathBuf;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

/// The place of one IP address (`geo.Geo`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Geo {
    pub ip: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub country: String,
    pub city: Option<String>,
    pub asn: Option<i64>,
    pub org: Option<String>,
}

impl Geo {
    /// An unresolved place, the equivalent of `Geo(ip=..., country="--")`.
    pub fn unknown(ip: impl Into<String>) -> Self {
        Self {
            ip: ip.into(),
            lat: None,
            lon: None,
            country: "--".to_owned(),
            city: None,
            asn: None,
            org: None,
        }
    }
}

/// The place lookup that the flow table needs, implemented by `tmap-geo`.
///
/// Keeping the trait in the core crate lets the deterministic pipeline be
/// tested without opening the MMDB files.
pub trait GeoLookup: Send + Sync {
    fn resolve(&self, ip: &str) -> Geo;
}

/// A lookup that knows nothing, useful for tests of the flow table.
pub struct UnknownLookup;

impl GeoLookup for UnknownLookup {
    fn resolve(&self, ip: &str) -> Geo {
        Geo::unknown(ip)
    }
}

/// One remote address of one process (`flows.Flow`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Flow {
    pub key: String,
    pub remote: Geo,
    pub process: String,
    pub pid: Option<i64>,
    pub proto: String,
    pub port: u16,
    pub tx: u64,
    pub rx: u64,
    pub tx_rate: f64,
    pub rx_rate: f64,
    pub first_seen: f64,
    pub last_seen: f64,
    pub state: String,
}

/// Events produced by `FlowTable::update` (`flows.FlowEvent`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum FlowEvent {
    Opened { flow: Flow },
    Updated { flow: Flow, dtx: u64, drx: u64 },
    Renamed { key: String, flow: Flow },
    Closed { key: String },
}

/// What the map shows about the traffic (`flows.Stats`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    pub tx_rate: f64,
    pub rx_rate: f64,
    pub flows: usize,
    pub peers: usize,
    /// Countries in first-seen order, like Python's `Counter`.
    pub countries: IndexMap<String, usize>,
    pub top: Vec<(String, f64)>,
    pub local: usize,
    pub unknown: usize,
}

/// One socket of the machine (`collector_ss.SocketRow`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocketRow {
    pub proto: String,
    pub local: (String, u16),
    pub remote: (String, u16),
    pub state: String,
    pub pid: Option<i64>,
    pub process: Option<String>,
    pub bytes_sent: Option<u64>,
    pub bytes_received: Option<u64>,
    pub key: String,
}

/// Visible window of the world map, in dot-grid cells (`projection.Viewport`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Viewport {
    pub width: usize,
    pub height: usize,
    pub center_lat: f64,
    pub center_lon: f64,
    pub lon_span: f64,
    pub lat_span: f64,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            width: 1,
            height: 1,
            center_lat: 0.0,
            center_lon: 0.0,
            lon_span: 360.0,
            lat_span: 180.0,
        }
    }
}

/// A country or city that can be named on the map (`places.Place`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    pub min_zoom: f64,
    pub population: u64,
    pub capital: bool,
    pub rank: u32,
    pub kind: String,
}

/// One piece of text of the map (`places.Label`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    pub line: usize,
    pub column: usize,
    pub text: String,
    pub kind: String,
    pub marker: bool,
}

/// One packet of the network (`collector_pcap.Packet`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Packet {
    pub ts: f64,
    pub src: String,
    pub dst: String,
    pub proto: String,
    pub src_port: u16,
    pub dst_port: u16,
    pub size: u64,
}

/// The traffic of one peer since the last poll (`collector_pcap.Burst`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Burst {
    pub remote: String,
    pub bytes: u64,
    pub packets: u64,
    pub proto: String,
    pub age: f64,
}

/// The configuration of the program (`config.Config`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub fps: u32,
    pub poll_ms: u64,
    pub capture: String,
    pub iface: String,
    pub pcap_file: Option<PathBuf>,
    pub city_db: PathBuf,
    pub asn_db: Option<PathBuf>,
    pub land_geojson: PathBuf,
    pub cache_dir: PathBuf,
    pub ascii: bool,
    pub no_anchor: bool,
    pub anchor: Option<(f64, f64)>,
    pub filter_process: String,
    pub mock: Option<PathBuf>,
    pub snapshot: Option<PathBuf>,
    pub frames: u64,
    pub dump: Option<PathBuf>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geo_serde_roundtrip() {
        let geo = Geo {
            ip: "1.1.1.1".into(),
            lat: Some(-33.86),
            lon: Some(151.21),
            country: "AU".into(),
            city: Some("Sydney".into()),
            asn: Some(13335),
            org: Some("Cloudflare".into()),
        };
        let json = serde_json::to_string(&geo).unwrap();
        assert_eq!(serde_json::from_str::<Geo>(&json).unwrap(), geo);
    }

    #[test]
    fn event_serde_roundtrip() {
        let flow = Flow {
            key: "1.1.1.1|100|tcp".into(),
            remote: Geo::unknown("1.1.1.1"),
            process: "curl".into(),
            pid: Some(100),
            proto: "tcp".into(),
            port: 443,
            tx: 10,
            rx: 20,
            tx_rate: 1.0,
            rx_rate: 2.0,
            first_seen: 0.0,
            last_seen: 1.0,
            state: "ESTAB".into(),
        };
        let event = FlowEvent::Updated {
            flow,
            dtx: 10,
            drx: 20,
        };
        let json = serde_json::to_string(&event).unwrap();
        assert_eq!(serde_json::from_str::<FlowEvent>(&json).unwrap(), event);
    }
}
