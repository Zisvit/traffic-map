//! What the interface knows between two frames (Python `ui._State`).

use std::collections::{HashMap, HashSet};

use tmap_core::anim::Animator;
use tmap_core::{Config, Flow, Geo, Stats};

/// The state of the interface between two frames.
pub struct State {
    pub cfg: Config,
    pub animator: Animator,
    pub stats: Stats,
    pub table_stats: Stats,
    pub anchor: Option<Geo>,
    pub anchor_text: String,
    pub paused: bool,
    pub show_top: bool,
    pub show_labels: bool,
    pub show_help: bool,
    pub filter: String,
    pub filter_input: Option<String>,
    pub directions: HashMap<String, String>,
    pub flows: Vec<Flow>,
    pub visible_flows: Vec<Flow>,
    pub hidden: HashSet<String>,
    pub sockets_only: bool,
    pub error: Option<String>,
    pub error_label: String,
    pub packet_rate: f64,
    pub packet_time: Option<f64>,
    pub now: f64,
}

impl State {
    pub fn new(cfg: Config) -> Self {
        todo!()
    }

    pub fn update(&mut self, flows: Vec<Flow>, stats: Stats) {
        todo!()
    }

    pub fn set_filter(&mut self, text: &str) {
        todo!()
    }

    pub fn refresh(&mut self) {
        todo!()
    }

    pub fn matches(&self, flow: &Flow) -> bool {
        todo!()
    }
}
