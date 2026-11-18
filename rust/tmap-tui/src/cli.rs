//! The command line of `tmap`, compatible with the Python program.

use std::path::PathBuf;

use clap::Parser;
use tmap_core::config::{default_config, parse_anchor, parse_capture};
use tmap_core::Config;

#[derive(Parser, Debug)]
#[command(name = "tmap", version, about = "A traffic map for the terminal")]
pub struct Cli {
    #[arg(long, default_value_t = 12)]
    pub fps: u32,
    #[arg(long, default_value_t = 1000)]
    pub poll_ms: u64,
    #[arg(long, default_value = "pcap")]
    pub capture: String,
    #[arg(long, default_value = "")]
    pub iface: String,
    #[arg(long)]
    pub pcap_file: Option<PathBuf>,
    #[arg(long)]
    pub city_db: Option<PathBuf>,
    #[arg(long)]
    pub asn_db: Option<PathBuf>,
    #[arg(long)]
    pub land_geojson: Option<PathBuf>,
    #[arg(long)]
    pub cache_dir: Option<PathBuf>,
    #[arg(long, default_value_t = false)]
    pub ascii: bool,
    #[arg(long, default_value_t = false)]
    pub no_anchor: bool,
    #[arg(long)]
    pub anchor: Option<String>,
    #[arg(long, default_value = "")]
    pub filter_process: String,
    #[arg(long)]
    pub mock: Option<PathBuf>,
    #[arg(long)]
    pub snapshot: Option<PathBuf>,
    #[arg(long, default_value_t = 0)]
    pub frames: usize,
    #[arg(long)]
    pub verbose: bool,
}

impl Cli {
    /// Build a `Config` from the parsed arguments and the built-in defaults.
    pub fn config(&self) -> Result<Config, String> {
        let mut cfg = default_config();
        cfg.fps = self.fps;
        cfg.poll_ms = self.poll_ms;
        cfg.capture = parse_capture(&self.capture)?;
        cfg.iface = self.iface.clone();
        cfg.pcap_file = self.pcap_file.clone();
        if let Some(path) = &self.city_db {
            cfg.city_db = path.clone();
        }
        if self.asn_db.is_some() {
            cfg.asn_db = self.asn_db.clone();
        }
        if let Some(path) = &self.land_geojson {
            cfg.land_geojson = path.clone();
        }
        if let Some(path) = &self.cache_dir {
            cfg.cache_dir = path.clone();
        }
        cfg.ascii = self.ascii;
        cfg.no_anchor = self.no_anchor;
        cfg.filter_process = self.filter_process.clone();
        cfg.mock = self.mock.clone();
        cfg.snapshot = self.snapshot.clone();
        cfg.frames = self.frames as u64;
        if let Some(text) = &self.anchor {
            if !text.trim().is_empty() {
                cfg.anchor = Some(parse_anchor(text)?);
            }
        }
        Ok(cfg)
    }
}
