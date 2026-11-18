//! What the interface knows between two frames (Python `ui._State`).

use std::collections::{HashMap, HashSet};

use tmap_core::anim::Animator;
use tmap_core::{Config, Flow, Geo, Stats};

use crate::panels::{empty_stats, filtered_stats, label_of};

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
        let filter = cfg.filter_process.clone();
        let mut state = Self {
            cfg,
            animator: Animator::new(),
            stats: empty_stats(),
            table_stats: empty_stats(),
            anchor: None,
            anchor_text: "anchor unknown".to_owned(),
            paused: false,
            show_top: false,
            show_labels: true,
            show_help: false,
            filter,
            filter_input: None,
            directions: HashMap::new(),
            flows: Vec::new(),
            visible_flows: Vec::new(),
            hidden: HashSet::new(),
            sockets_only: false,
            error: None,
            error_label: "collector error".to_owned(),
            packet_rate: 0.0,
            packet_time: None,
            now: 0.0,
        };
        state.refresh();
        state
    }

    pub fn update(&mut self, flows: Vec<Flow>, stats: Stats) {
        self.table_stats = stats;

        // Python keeps the flows in a dict keyed by `flow.key`: the last
        // flow of a key wins, while the place of its first occurrence is
        // kept in the iteration order.  Reproduce that with a vector so
        // that the visible flows and the labels come out in the same
        // order as in the table.
        let mut by_key: Vec<Flow> = Vec::with_capacity(flows.len());
        for flow in flows {
            match by_key.iter_mut().find(|known| known.key == flow.key) {
                Some(known) => *known = flow,
                None => by_key.push(flow),
            }
        }

        self.directions = by_key
            .iter()
            .map(|flow| {
                let arrow = if flow.tx_rate >= flow.rx_rate {
                    "↑"
                } else {
                    "↓"
                };
                (label_of(flow), arrow.to_owned())
            })
            .collect();
        self.flows = by_key;
        self.refresh();
    }

    pub fn set_filter(&mut self, text: &str) {
        self.filter = text.to_owned();
        self.refresh();
    }

    pub fn refresh(&mut self) {
        let mut visible = Vec::new();
        let mut hidden = HashSet::new();
        for flow in &self.flows {
            if self.matches(flow) {
                visible.push(flow.clone());
            } else {
                hidden.insert(flow.key.clone());
            }
        }
        self.visible_flows = visible;
        self.hidden = hidden;
        // The hidden peers are kept by the animator: they are only not
        // drawn, so that they come back when the filter is removed.
        self.animator.set_hidden(self.hidden.iter().cloned());
        self.stats = filtered_stats(self, &self.table_stats);
    }

    pub fn matches(&self, flow: &Flow) -> bool {
        if self.filter.is_empty() {
            return true;
        }
        // Python uses `flow.process or ""`; the Rust model already holds
        // an owned string, so an empty process simply matches nothing.
        flow.process.contains(&self.filter)
    }
}

#[cfg(test)]
mod tests {
    use indexmap::IndexMap;

    use super::*;
    use tmap_core::config::default_config;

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

    fn local_peer() -> Geo {
        geo("145.100.128.9", 48.0, 2.0, "FR", "Paris")
    }

    fn far_peer() -> Geo {
        geo("8.8.8.8", 37.422, -122.085, "US", "Mountain View")
    }

    fn flow(key: &str, process: &str, remote: Geo, tx: f64, rx: f64) -> Flow {
        Flow {
            key: key.to_owned(),
            remote,
            process: process.to_owned(),
            pid: Some(100),
            proto: "tcp".to_owned(),
            port: 443,
            tx: 0,
            rx: 0,
            tx_rate: tx,
            rx_rate: rx,
            first_seen: 0.0,
            last_seen: 0.0,
            state: "ESTAB".to_owned(),
        }
    }

    fn stats_of(flows: &[Flow]) -> Stats {
        let mut countries = IndexMap::new();
        let mut peers = HashSet::new();
        let mut tx_rate = 0.0;
        let mut rx_rate = 0.0;
        for flow in flows {
            *countries.entry(flow.remote.country.clone()).or_insert(0) += 1;
            peers.insert(flow.remote.ip.clone());
            tx_rate += flow.tx_rate;
            rx_rate += flow.rx_rate;
        }
        Stats {
            tx_rate,
            rx_rate,
            flows: flows.len(),
            peers: peers.len(),
            countries,
            top: Vec::new(),
            local: 0,
            unknown: 0,
        }
    }

    // -- construction ---------------------------------------------------------

    #[test]
    fn a_new_state_has_the_python_defaults() {
        let state = State::new(default_config());
        assert!(state.animator.hidden().is_empty());
        assert_eq!(state.anchor, None);
        assert_eq!(state.anchor_text, "anchor unknown");
        assert!(!state.paused);
        assert!(!state.show_top);
        assert!(state.show_labels);
        assert!(!state.show_help);
        assert_eq!(state.filter, "");
        assert_eq!(state.filter_input, None);
        assert!(state.directions.is_empty());
        assert!(state.flows.is_empty());
        assert!(state.visible_flows.is_empty());
        assert!(state.hidden.is_empty());
        assert!(!state.sockets_only);
        assert_eq!(state.error, None);
        assert_eq!(state.error_label, "collector error");
        assert_eq!(state.packet_rate, 0.0);
        assert_eq!(state.packet_time, None);
        assert_eq!(state.now, 0.0);
        assert_eq!(state.stats.flows, 0);
        assert_eq!(state.stats.peers, 0);
        assert_eq!(state.table_stats.flows, 0);
    }

    #[test]
    fn the_filter_starts_from_the_configuration() {
        let mut cfg = default_config();
        cfg.filter_process = "curl".to_owned();
        let state = State::new(cfg);
        assert_eq!(state.filter, "curl");
    }

    // -- matching -------------------------------------------------------------

    #[test]
    fn an_empty_filter_matches_every_flow() {
        let state = State::new(default_config());
        for process in ["curl", "firefox", ""] {
            let flow = flow("k", process, local_peer(), 1.0, 0.0);
            assert!(state.matches(&flow), "process = {process:?}");
        }
    }

    #[test]
    fn a_filter_matches_a_substring_of_the_process() {
        let mut state = State::new(default_config());
        state.set_filter("fire");
        assert!(state.matches(&flow("k", "firefox", local_peer(), 1.0, 0.0)));
        assert!(!state.matches(&flow("k", "curl", local_peer(), 1.0, 0.0)));
        // The match uses the raw process name, not its display label:
        // an empty process never holds a non-empty filter.
        assert!(!state.matches(&flow("k", "", local_peer(), 1.0, 0.0)));
        state.set_filter("unknown");
        assert!(!state.matches(&flow("k", "", local_peer(), 1.0, 0.0)));
        state.set_filter("own");
        assert!(state.matches(&flow("k", "unknown", local_peer(), 1.0, 0.0)));
    }

    // -- updating -------------------------------------------------------------

    #[test]
    fn an_update_keeps_the_flows_the_directions_and_the_table_stats() {
        let mut state = State::new(default_config());
        let out = flow("1.1.1.1|100|tcp", "curl", local_peer(), 2000.0, 100.0);
        let incoming = flow("8.8.8.8|200|tcp", "firefox", far_peer(), 10.0, 900.0);
        let table = stats_of(&[out.clone(), incoming.clone()]);
        state.update(vec![out.clone(), incoming.clone()], table.clone());

        assert_eq!(state.table_stats, table);
        assert_eq!(state.flows, vec![out.clone(), incoming.clone()]);
        assert_eq!(state.visible_flows, vec![out.clone(), incoming.clone()]);
        assert!(state.hidden.is_empty());
        assert_eq!(state.directions.get("curl:443").map(String::as_str), Some("↑"));
        assert_eq!(
            state.directions.get("firefox:443").map(String::as_str),
            Some("↓")
        );
    }

    #[test]
    fn equal_rates_point_up() {
        let mut state = State::new(default_config());
        let flow = flow("k", "curl", local_peer(), 100.0, 100.0);
        state.update(vec![flow], stats_of(&[]));
        assert_eq!(state.directions.get("curl:443").map(String::as_str), Some("↑"));
    }

    #[test]
    fn an_update_replaces_the_flows_of_the_previous_poll() {
        let mut state = State::new(default_config());
        let one = flow("a", "curl", local_peer(), 1.0, 0.0);
        state.update(vec![one.clone()], stats_of(&[one.clone()]));
        assert_eq!(state.visible_flows, vec![one]);

        let two = flow("b", "firefox", far_peer(), 2.0, 0.0);
        state.update(vec![two.clone()], stats_of(&[two.clone()]));
        assert_eq!(state.flows, vec![two.clone()]);
        assert_eq!(state.visible_flows, vec![two]);
    }

    #[test]
    fn a_duplicate_key_keeps_the_last_flow() {
        let mut state = State::new(default_config());
        let old = flow("same", "curl", local_peer(), 1.0, 0.0);
        let new = flow("same", "firefox", far_peer(), 2.0, 0.0);
        state.update(vec![old, new.clone()], stats_of(&[]));
        assert_eq!(state.flows, vec![new]);
        assert_eq!(state.directions.len(), 1);
        assert_eq!(
            state.directions.get("firefox:443").map(String::as_str),
            Some("↑")
        );
    }

    #[test]
    fn the_data_stays_when_the_collector_reports_an_error() {
        let mut state = State::new(default_config());
        let flow = flow("1.1.1.1|100|tcp", "curl", local_peer(), 2000.0, 0.0);
        state.update(vec![flow.clone()], stats_of(&[flow.clone()]));
        state.error = Some("the command failed".to_owned());

        assert_eq!(state.stats.flows, 1);
        assert_eq!(state.stats.peers, 1);
        assert_eq!(state.visible_flows, vec![flow]);
    }

    // -- filtering ------------------------------------------------------------

    #[test]
    fn the_filter_hides_the_peers_and_the_numbers_then_brings_them_back() {
        let mut state = State::new(default_config());
        let curl = flow("1.1.1.1|100|tcp", "curl", local_peer(), 1000.0, 0.0);
        let firefox = flow("8.8.8.8|200|tcp", "firefox", far_peer(), 1000.0, 0.0);
        state.update(
            vec![curl.clone(), firefox.clone()],
            stats_of(&[curl.clone(), firefox.clone()]),
        );
        assert!(state.animator.hidden().is_empty());

        state.set_filter("curl");
        assert_eq!(state.filter, "curl");
        assert_eq!(state.hidden, HashSet::from([firefox.key.clone()]));
        assert_eq!(state.visible_flows, vec![curl.clone()]);
        assert!(state.animator.hidden().contains(&firefox.key));
        assert_eq!(state.stats.flows, 1);
        assert_eq!(state.stats.peers, 1);
        // The numbers of the machine stay the ones of the whole table.
        assert_eq!(state.stats.tx_rate, 2000.0);

        state.set_filter("");
        assert!(state.hidden.is_empty());
        assert!(state.animator.hidden().is_empty());
        assert_eq!(state.visible_flows.len(), 2);
        assert_eq!(state.stats.flows, 2);
        assert_eq!(state.stats.peers, 2);
    }

    #[test]
    fn the_filter_of_an_empty_map_is_not_a_failure() {
        let mut state = State::new(default_config());
        state.set_filter("curl");
        assert!(state.visible_flows.is_empty());
        assert!(state.hidden.is_empty());
        assert_eq!(state.stats.flows, 0);
        assert_eq!(state.stats.peers, 0);
    }

    #[test]
    fn the_filter_keeps_the_directions_of_the_hidden_flows() {
        let mut state = State::new(default_config());
        let incoming = flow("k", "firefox", far_peer(), 10.0, 900.0);
        state.update(vec![incoming], stats_of(&[]));
        state.set_filter("curl");
        assert_eq!(
            state.directions.get("firefox:443").map(String::as_str),
            Some("↓")
        );
    }

    #[test]
    fn filtered_stats_count_visible_countries_and_busiest_flows() {
        let mut state = State::new(default_config());
        let one = flow("a", "curl", local_peer(), 100.0, 50.0);
        let two = flow("b", "curl", local_peer(), 900.0, 0.0);
        let mut table = stats_of(&[one.clone(), two.clone()]);
        table.tx_rate = 12.0;
        table.rx_rate = 7.0;
        table.local = 3;
        table.unknown = 2;
        state.update(vec![one, two], table);

        assert_eq!(state.stats.tx_rate, 12.0);
        assert_eq!(state.stats.rx_rate, 7.0);
        assert_eq!(state.stats.local, 3);
        assert_eq!(state.stats.unknown, 2);
        assert_eq!(state.stats.flows, 2);
        assert_eq!(state.stats.peers, 1);
        assert_eq!(state.stats.countries.get("FR"), Some(&2));
        // Both flows share the label "curl:443", so their rates add up.
        assert_eq!(
            state.stats.top.first(),
            Some(&("curl:443".to_owned(), 1050.0))
        );
    }

    #[test]
    fn clearing_the_filter_is_the_same_as_an_empty_filter() {
        let mut state = State::new(default_config());
        let curl = flow("a", "curl", local_peer(), 1.0, 0.0);
        let firefox = flow("b", "firefox", far_peer(), 1.0, 0.0);
        state.update(vec![curl, firefox], stats_of(&[]));
        state.set_filter("curl");
        assert_eq!(state.stats.flows, 1);
        state.set_filter("");
        assert_eq!(state.filter, "");
        assert_eq!(state.stats.flows, 2);
    }
}
