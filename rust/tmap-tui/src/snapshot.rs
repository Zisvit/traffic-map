//! Render a recording without a terminal and write the last frame.
//!
//! The clock of a mock collector is the time of the tick it is about to
//! answer with, so the same recording always produces the same picture.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use tmap_core::flows::FlowTable;
use tmap_core::{Burst, Config, Geo, GeoLookup};
use tmap_geo::GeoResolver;
use tmap_io::mock::MockCollector;
use tmap_io::PcapCollector;
use tmap_io::ss::parse_sockets;

use crate::panels::empty_stats;
use crate::render::{render, spawn_pulses};
use crate::{MapView, State};

/// The terminal the snapshot pretends to be drawn on.
const SNAPSHOT_COLS: usize = 80;
const SNAPSHOT_ROWS: usize = 24;

/// The source of socket rows of one frame.
enum Source {
    Mock(MockCollector),
    Ss,
    Pcap(PcapCollector),
}

impl Source {
    fn rows(&self) -> Result<Vec<tmap_core::SocketRow>, String> {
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

    fn clock(&self, started: Instant) -> f64 {
        match self {
            Source::Mock(collector) => collector.current_time(),
            Source::Ss | Source::Pcap(_) => started.elapsed().as_secs_f64(),
        }
    }

    fn sockets_only(&self) -> bool {
        matches!(self, Source::Ss)
    }

    fn bursts(&self) -> Vec<Burst> {
        match self {
            Source::Pcap(collector) => collector.drain_bursts(),
            _ => Vec::new(),
        }
    }
}

fn make_source(cfg: &Config) -> Result<Source, String> {
    if let Some(path) = &cfg.mock {
        return Ok(Source::Mock(MockCollector::new(path)?));
    }
    if cfg.capture == "ss" {
        return Ok(Source::Ss);
    }
    Ok(Source::Pcap(PcapCollector::new(&cfg.iface, cfg.pcap_file.as_deref(), None)?))
}

/// Find the place of this machine and return it with the search time.
fn resolve_anchor(resolver: &mut GeoResolver, cfg: &Config) -> (Option<Geo>, Option<f64>) {
    if let Some((lat, lon)) = cfg.anchor {
        let geo = Geo {
            ip: format!("{lat:.4},{lon:.4}"),
            lat: Some(lat),
            lon: Some(lon),
            country: "--".to_owned(),
            city: None,
            asn: None,
            org: None,
        };
        resolver.set_home(lat, lon);
        return (Some(geo), None);
    }
    let start = Instant::now();
    let Some(geo) = resolver.anchor() else {
        return (None, None);
    };
    let elapsed = start.elapsed().as_secs_f64() * 1000.0;
    if let (Some(lat), Some(lon)) = (geo.lat, geo.lon) {
        resolver.set_home(lat, lon);
    }
    (Some(geo), Some(elapsed))
}

fn anchor_label(geo: Option<&Geo>, elapsed: Option<f64>) -> String {
    let Some(geo) = geo else {
        return "anchor unknown".to_owned();
    };
    let mut parts = vec![format!("anchor {}", geo.ip)];
    if !geo.country.is_empty() && geo.country != "--" {
        parts.push(geo.country.clone());
    }
    if let Some(elapsed) = elapsed {
        parts.push(format!("geo {elapsed:.0}ms"));
    }
    parts.join(" · ")
}

/// Write the last frame of `frames` to `path`.
pub fn snapshot(cfg: &Config, path: &Path, frames: usize) -> Result<(), String> {

    if !cfg.land_geojson.exists() {
        return Err(format!(
            "land map not found: {} (run 'make assets' to download the map)",
            cfg.land_geojson.display()
        ));
    }
    let mut resolver = GeoResolver::new(
        &cfg.city_db,
        cfg.asn_db.as_deref(),
        &cfg.cache_dir,
        true,
    )?;


    let source = make_source(cfg)?;
    let started = Instant::now();

    let mut state = State::new(cfg.clone());
    state.sockets_only = source.sockets_only();
    state.stats = empty_stats();
    state.table_stats = empty_stats();
    let mut map = MapView::new(cfg, SNAPSHOT_COLS, SNAPSHOT_ROWS);

    if !cfg.no_anchor {
        let (geo, elapsed) = resolve_anchor(&mut resolver, cfg);
        state.anchor_text = anchor_label(geo.as_ref(), elapsed);
        state.anchor = geo.clone();
        state.animator.anchor = geo.clone();
        map.anchor = geo;
    }

    let mut table = FlowTable::new(
        Box::new(resolver) as Box<dyn GeoLookup>,
        cfg.poll_ms.max(1),
    );
    let mut frame = None;
    let mut previous: Option<f64> = None;
    for _ in 0..frames.max(1) {
        let now = source.clock(started);
        let rows = match source.rows() {
            Ok(rows) => rows,
            Err(exc) => {
                state.error = Some(exc);
                continue;
            }
        };
        state.error = None;
        if previous.is_none() || Some(now) != previous {
            let events = table.update(&rows, now);
            previous = Some(now);
            for event in &events {
                state.animator.handle_event(event, now);
            }
        }
        state.update(table.flows(), table.stats());
        spawn_pulses(&mut state, &source.bursts(), now);
        state.now = now;
        state.animator.prune(state.now);
        frame = Some(render(&mut map, &state, state.now));
    }


    let text = frame.map(|frame| frame.text()).unwrap_or_default();
    fs::write(path, text).map_err(|exc| format!("cannot write the snapshot: {exc}"))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn anchor_label_without_place() {
        assert_eq!(anchor_label(None, None), "anchor unknown");
    }

    #[test]
    fn anchor_label_with_place() {
        let geo = Geo {
            ip: "1.1.1.1".into(),
            lat: None,
            lon: None,
            country: "AU".into(),
            city: None,
            asn: None,
            org: None,
        };
        assert_eq!(anchor_label(Some(&geo), Some(12.3)), "anchor 1.1.1.1 · AU · geo 12ms");
        assert_eq!(anchor_label(Some(&geo), None), "anchor 1.1.1.1 · AU");
    }

    #[test]
    fn snapshot_needs_the_land_map() {
        let cfg = Config {
            land_geojson: PathBuf::from("/definitely/missing/land.geojson"),
            ..default_config()
        };
        assert!(snapshot(&cfg, Path::new("/tmp/tmap-x.txt"), 1).is_err());
    }

    fn default_config() -> Config {
        tmap_core::config::default_config()
    }
}
