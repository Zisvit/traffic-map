//! The deterministic core of `tmap`, ported from Python.
//!
//! This crate performs no I/O: it turns socket rows into flows and
//! animation events, and renders them onto a Braille canvas.

pub mod anim;
pub mod braille;
pub mod config;
pub mod flows;
pub mod places;
pub mod projection;
pub mod types;
pub mod worldmap;

pub use types::{
    Burst, Config, Flow, FlowEvent, Geo, GeoLookup, Label, Packet, Place, SocketRow, Stats,
    UnknownLookup, Viewport,
};
