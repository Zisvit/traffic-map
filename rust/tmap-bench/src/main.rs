//! Frame-time benchmark: render only, and the whole live pipeline.
//!
//! Ported from `scripts/benchmark.py`.  Both scenes use 200 flows, 300
//! frames, the same anchor, zoom and terminal size.  The render scene draws
//! a fixed crowd of comets; the pipeline scene goes through the flow table,
//! the animator, the state and the renderer.

use std::time::Instant;

use tmap_core::anim::PATH_SAMPLES;
use tmap_core::config::default_config;
use tmap_core::flows::FlowTable;
use tmap_core::projection::great_circle;
use tmap_core::{Config, Geo, GeoLookup, SocketRow};
use tmap_geo::GeoResolver;
use tmap_tui::render::{render, spawn_pulses};
use tmap_tui::{MapView, State};

const ANCHOR: (f64, f64) = (56.8587, 35.9176);
const FRAME_NOW: f64 = 0.6;
const FRAMES: usize = 300;
const COMETS: usize = 200;
const BIRTH_SPAN: f64 = 0.5;
const ZOOM: f64 = 12.0;
const SNAPSHOT_COLS: usize = 80;
const SNAPSHOT_ROWS: usize = 24;
const POLL_SECONDS: f64 = 0.02;
const TX_STEP: u64 = 20_000;
const RX_STEP: u64 = 8_000;

const PIPELINE_IPS: [&str; 20] = [
    "1.1.1.1",
    "8.8.8.8",
    "142.250.185.78",
    "9.9.9.9",
    "104.16.24.84",
    "140.82.121.3",
    "149.154.167.50",
    "91.108.56.106",
    "3.173.21.63",
    "64.233.165.188",
    "13.107.42.14",
    "8.8.4.4",
    "1.1.1.2",
    "193.29.139.249",
    "194.109.5.14",
    "145.100.128.9",
    "213.127.129.83",
    "84.25.32.9",
    "199.165.136.101",
    "11.0.0.1",
];

fn make_scene(cfg: &Config) -> (State, MapView) {
    let mut state = State::new(cfg.clone());
    let mut map = MapView::new(cfg, SNAPSHOT_COLS, SNAPSHOT_ROWS);
    map.zoom = ZOOM;
    let spot = Geo {
        ip: format!("{:.4},{:.4}", ANCHOR.0, ANCHOR.1),
        lat: Some(ANCHOR.0),
        lon: Some(ANCHOR.1),
        country: "--".to_owned(),
        city: None,
        asn: None,
        org: None,
    };
    state.anchor = Some(spot.clone());
    state.animator.anchor = Some(spot.clone());
    map.anchor = Some(spot);
    (state, map)
}

fn remote_points(count: usize) -> Vec<(f64, f64)> {
    (0..count)
        .map(|index| {
            let lat = -80.0 + 160.0 * index as f64 / (count - 1) as f64;
            let lon = -180.0 + 360.0 * ((index * 37) % count) as f64 / count as f64;
            (lat, lon)
        })
        .collect()
}

fn print_samples(mut samples: Vec<f64>, prefix: &str) {
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mean = samples.iter().sum::<f64>() / samples.len() as f64;
    let median = samples[samples.len() / 2];
    let p95 = samples[((samples.len() - 1) * 95) / 100];
    println!("{prefix}mean   : {mean:.2} ms");
    println!("{prefix}median : {median:.2} ms");
    println!("{prefix}p95    : {p95:.2} ms");
}

fn benchmark_render(cfg: &Config) -> Vec<f64> {
    let (mut state, mut map) = make_scene(cfg);
    for (index, remote) in remote_points(COMETS).into_iter().enumerate() {
        let born = index as f64 * BIRTH_SPAN / COMETS as f64;
        let path = great_circle(ANCHOR, remote, PATH_SAMPLES).expect("valid route");
        state.animator.spawn_basic("out", path, born);
    }
    let alive = state
        .animator
        .comets()
        .iter()
        .filter(|comet| !comet.expired(FRAME_NOW))
        .count();
    assert_eq!(alive, COMETS, "{alive} comets alive, expected {COMETS}");
    let _ = render(&mut map, &state, FRAME_NOW);

    let mut samples = Vec::with_capacity(FRAMES);
    for _ in 0..FRAMES {
        let start = Instant::now();
        let _ = render(&mut map, &state, FRAME_NOW);
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    println!("scene: {alive} comets, {FRAMES} frames");
    samples
}

fn pipeline_rows(frame: usize) -> Vec<SocketRow> {
    let mut rows = Vec::with_capacity(COMETS);
    let sent = frame as u64 * TX_STEP;
    let received = frame as u64 * RX_STEP;
    let mut index = 0usize;
    for pid in 100..110i64 {
        for ip in PIPELINE_IPS {
            let port = 50000 + index as u16;
            rows.push(SocketRow {
                proto: "tcp".to_owned(),
                local: ("10.0.0.2".to_owned(), port),
                remote: (ip.to_owned(), 443),
                state: "ESTAB".to_owned(),
                pid: Some(pid),
                process: Some("bench".to_owned()),
                bytes_sent: Some(sent),
                bytes_received: Some(received),
                key: format!("tcp|10.0.0.2:{port}|{ip}:443|{pid}"),
            });
            index += 1;
        }
    }
    rows
}

fn benchmark_pipeline(cfg: &Config) -> Vec<f64> {
    let resolver = GeoResolver::new(
        &cfg.city_db,
        cfg.asn_db.as_deref(),
        &cfg.cache_dir,
        false,
    )
    .expect("open the databases");
    let mut table = FlowTable::new(Box::new(resolver) as Box<dyn GeoLookup>, (POLL_SECONDS * 1000.0) as u64);
    let (mut state, mut map) = make_scene(cfg);

    fn step(table: &mut FlowTable, state: &mut State, map: &mut MapView, frame: usize, now: f64) {
        let events = table.update(&pipeline_rows(frame), now);
        for event in &events {
            state.animator.handle_event(event, now);
        }
        state.update(table.flows(), table.stats());
        spawn_pulses(state, &[], now);
        state.animator.prune(now);
        let _ = render(map, state, now);
    }

    step(&mut table, &mut state, &mut map, 0, 0.0);
    assert_eq!(table.flows().len(), COMETS);
    assert!(!state.animator.comets().is_empty(), "no comet after warm-up");
    println!("pipeline scene: {} flows, {FRAMES} frames", table.flows().len());

    let mut samples = Vec::with_capacity(FRAMES);
    for frame in 1..=FRAMES {
        let now = frame as f64 * POLL_SECONDS;
        let start = Instant::now();
        step(&mut table, &mut state, &mut map, frame, now);
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    samples
}

fn main() {
    let mut cfg = default_config();
    cfg.no_anchor = true;
    print_samples(benchmark_render(&cfg), "");
    print_samples(benchmark_pipeline(&cfg), "pipeline ");
}
