//! Parsers for the collectors, ported from `trafficmap.collector_*`.

pub mod mock;
pub mod pcap;
pub mod pcap_collector;
pub mod ss;

pub use mock::{decode_ticks, MockCollector};
pub use pcap::{parse_packet_line, FIELDS};
pub use pcap_collector::{default_interface, local_addresses, PcapCollector};
pub use ss::parse_sockets;

use tmap_core::SocketRow;

/// A source of socket rows, polled once per tick.
pub trait Collector {
    /// Read the sockets of the machine (or of a recording) once.
    fn poll(&mut self) -> Result<Vec<SocketRow>, String>;
}
