//! Status bar and panel formatting (Python `ui_panels`).
//!
//! The functions here only need the state of the interface and the map,
//! not the terminal.  Formatting is deliberately done on Unicode scalar
//! values: the Python original counts characters, not bytes, and the
//! status bar is full of arrows and dots.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;

use tmap_core::flows::{TOP_LIMIT, UNKNOWN_PROCESS};
use tmap_core::{Flow, Stats};

use crate::{MapView, State};

// Numeric style codes of `ui_style.py`.
const C_DEFAULT: u8 = 0;
const C_WARNING: u8 = 10;
const C_PANEL: u8 = 11;

// Widths and limits of `ui_const.py`.
const MIN_ZOOM: f64 = 1.0;
const TOP_PANEL_ROWS: usize = 8;
const TOP_PANEL_COLUMNS: usize = 30;
const HELP_PANEL_COLUMNS: usize = 46;
const HELP_LINES: &[&str] = &[
    " keys",
    " q  quit            space  pause the map",
    " t  busiest flows   l  place labels",
    " 1 2 3  zoom        + -  finer zoom",
    " ← → ↑ ↓  pan       c  centre on me",
    " f  filter a process 0  whole world",
    " ?  this help       esc  clears the filter",
];

// Decimal units of a rate, in bytes per second.
const RATE_UNITS: &[(&str, f64)] = &[
    ("KB", 1_000.0),
    ("MB", 1_000.0 * 1_000.0),
    ("GB", 1_000.0 * 1_000.0 * 1_000.0),
    ("TB", 1_000.0 * 1_000.0 * 1_000.0 * 1_000.0),
];

/// The statistics of a machine that has no traffic yet.
pub fn empty_stats() -> Stats {
    Stats {
        tx_rate: 0.0,
        rx_rate: 0.0,
        flows: 0,
        peers: 0,
        countries: IndexMap::new(),
        top: Vec::new(),
        local: 0,
        unknown: 0,
    }
}

/// The name of a flow as the status bar shows it, e.g. `firefox:443`.
pub fn label_of(flow: &Flow) -> String {
    let process = if flow.process.is_empty() {
        UNKNOWN_PROCESS
    } else {
        &flow.process
    };
    format!("{}:{}", process, flow.port)
}

/// The statistics of the flows that pass the filter.
///
/// The machine-wide rates, local and unknown counts come from the table;
/// the flows, peers, countries and busiest flows come from the visible
/// flows only.
pub fn filtered_stats(state: &State, table: &Stats) -> Stats {
    let mut countries: IndexMap<String, usize> = IndexMap::new();
    let mut peers: HashSet<&str> = HashSet::new();
    let mut totals: HashMap<String, f64> = HashMap::new();
    for flow in &state.visible_flows {
        peers.insert(flow.remote.ip.as_str());
        *countries.entry(flow.remote.country.clone()).or_insert(0) += 1;
        let label = label_of(flow);
        *totals.entry(label).or_insert(0.0) += flow.tx_rate + flow.rx_rate;
    }
    let mut top: Vec<(String, f64)> = totals.into_iter().collect();
    // Descending rate, then ascending label (`sorted(..., key=(-rate, label))`).
    top.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    top.truncate(TOP_LIMIT);
    Stats {
        tx_rate: table.tx_rate,
        rx_rate: table.rx_rate,
        flows: state.visible_flows.len(),
        peers: peers.len(),
        countries,
        top,
        local: table.local,
        unknown: table.unknown,
    }
}

/// Format a rate in bytes per second with a decimal unit.
pub fn format_rate(value: f64) -> String {
    if value < 1_000.0 {
        return format!("{} B/s", value as i64);
    }
    for (unit, scale) in RATE_UNITS {
        if value < scale * 1_000.0 {
            return format!("{:.1} {}/s", value / scale, unit);
        }
    }
    let last_scale = RATE_UNITS.last().unwrap().1;
    format!("{:.1} PB/s", value / last_scale)
}

/// Format a zoom factor: `x3` for a preset, `x1.6` for a wheel step.
pub fn format_zoom(value: f64) -> String {
    let rounded = value.round();
    if (value - rounded).abs() < 0.05 {
        format!("x{}", rounded as i64)
    } else {
        format!("x{:.1}", value)
    }
}

/// Format a place as `55.8N 37.6E`.
pub fn format_coords(lat: f64, lon: f64) -> String {
    let north = if lat >= 0.0 { 'N' } else { 'S' };
    let east = if lon >= 0.0 { 'E' } else { 'W' };
    format!("{:.1}{} {:.1}{}", lat.abs(), north, lon.abs(), east)
}

/// Format a rate of packets per second, e.g. `834 pkt/s` or `12.4k pkt/s`.
pub fn format_packets(value: f64) -> String {
    if value < 1_000.0 {
        format!("{} pkt/s", value as i64)
    } else {
        format!("{:.1}k pkt/s", value / 1_000.0)
    }
}

/// The three lines of the status bar.
pub fn status_lines(map: &MapView, state: &State) -> Vec<Vec<(String, u8)>> {
    let center = if map.zoom > MIN_ZOOM {
        let vp = map.viewport();
        Some((vp.center_lat, vp.center_lon))
    } else {
        None
    };
    status_lines_impl(map.cols, map.zoom, center, state, &state.stats, is_root())
}

/// The panel of the busiest flows, drawn over the last map columns.
pub fn top_panel(map: &MapView, state: &State) -> Vec<(usize, usize, String, u8)> {
    top_panel_impl(map.cols, state)
}

/// The panel of the keys, drawn on the left of the map.
pub fn help_panel(_map: &MapView) -> Vec<(usize, usize, String, u8)> {
    panel_lines(HELP_LINES, 2, HELP_PANEL_COLUMNS)
}

// -- the port of the Python private helpers -------------------------------

/// Python's `os.geteuid() == 0`, with the Windows fallback of
/// `ui_collect._is_root` (no `geteuid` means not root).
fn is_root() -> bool {
    #[cfg(unix)]
    {
        unsafe { libc::geteuid() == 0 }
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Take at most `max` characters, like Python's `text[:max]`.
fn char_slice(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// Python's `str.ljust`, counted in characters.
fn ljust(text: &str, width: usize) -> String {
    let len = text.chars().count();
    if len >= width {
        text.to_owned()
    } else {
        format!("{}{}", text, " ".repeat(width - len))
    }
}

/// Python's `str.rjust`, counted in characters.
fn rjust(text: &str, width: usize) -> String {
    let len = text.chars().count();
    if len >= width {
        text.to_owned()
    } else {
        format!("{}{}", " ".repeat(width - len), text)
    }
}

/// Python's `_panel_lines`: a background line of a fixed width.
fn panel_lines(lines: &[&str], column: usize, width: usize) -> Vec<(usize, usize, String, u8)> {
    lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            (index, column, ljust(&char_slice(line, width), width), C_PANEL)
        })
        .collect()
}

/// Python's `_join`: a dot between the pieces of a line.
fn join(parts: &[(String, u8)]) -> Vec<(String, u8)> {
    let mut segments = Vec::with_capacity(parts.len() * 2);
    for (index, (text, colour)) in parts.iter().enumerate() {
        if index != 0 {
            segments.push((" · ".to_owned(), C_DEFAULT));
        }
        segments.push((text.clone(), *colour));
    }
    segments
}

/// Python's `_length`: the number of characters of the joined line.
fn length(segments: &[(String, u8)]) -> usize {
    segments.iter().map(|(text, _)| text.chars().count()).sum()
}

/// Python's `_cut`: cut to a width, marking the missing text with `…`.
fn cut(segments: Vec<(String, u8)>, width: usize) -> Vec<(String, u8)> {
    let mut cut = Vec::new();
    let mut left = width;
    for (text, colour) in segments {
        if left == 0 {
            break;
        }
        let len = text.chars().count();
        if len > left {
            let piece = format!("{}…", char_slice(&text, left - 1).trim_end());
            cut.push((piece, colour));
            break;
        }
        cut.push((text, colour));
        left -= len;
    }
    cut
}

/// The fixed warnings of the third line, before the changing parts.
fn fixed_warnings(
    sockets_only: bool,
    root: bool,
    error: Option<&str>,
    error_label: &str,
) -> Vec<(String, u8)> {
    let mut fixed = Vec::new();
    if sockets_only && !root {
        // Without root the sockets are only the sockets of the user.
        // With root, or with the packets of the machine, this is a lie.
        fixed.push(("no root: only your sockets".to_owned(), C_WARNING));
    }
    if let Some(error) = error.filter(|text| !text.is_empty()) {
        // The collector is down: its banner is the first thing to read.
        fixed.push((format!("{}: {}", error_label, error), C_WARNING));
    }
    fixed
}

/// The composition of the status bar, with `root` passed in so the
/// warnings can be tested without depending on the privileges of the
/// machine that runs the tests.
fn status_lines_impl(
    cols: usize,
    zoom: f64,
    center: Option<(f64, f64)>,
    state: &State,
    stats: &Stats,
    root: bool,
) -> Vec<Vec<(String, u8)>> {
    let mut parts = vec![
        format!("↑ {}", format_rate(stats.tx_rate)),
        format!("↓ {}", format_rate(stats.rx_rate)),
        format!("flows {}", stats.flows),
        format!("peers {}", stats.peers),
        format!("local {}", stats.local),
    ];
    if stats.unknown != 0 {
        parts.push(format!("unknown {}", stats.unknown));
    }
    if state.packet_rate > 0.0 {
        parts.push(format_packets(state.packet_rate));
    }
    // `Counter.most_common(4)` sorts by count and keeps insertion order for
    // ties.  `IndexMap` preserves the order in which countries were seen.
    let mut countries: Vec<(&String, &usize)> = stats.countries.iter().collect();
    countries.sort_by(|a, b| b.1.cmp(a.1));
    let codes: Vec<&str> = countries
        .into_iter()
        .take(4)
        .map(|(code, _)| code.as_str())
        .filter(|code| *code != "--")
        .collect();
    if !codes.is_empty() {
        parts.push(codes.join(" "));
    }
    let first = vec![(char_slice(&parts.join("   "), cols), C_DEFAULT)];

    let mut items = Vec::new();
    for (label, rate) in stats.top.iter().take(3) {
        let arrow = state
            .directions
            .get(label)
            .map(String::as_str)
            .unwrap_or("·");
        items.push(format!("{} {}{}", label, arrow, format_rate(*rate)));
    }
    let second = vec![(char_slice(&items.join(" · "), cols), C_DEFAULT)];

    let fixed = fixed_warnings(
        state.sockets_only,
        root,
        state.error.as_deref(),
        &state.error_label,
    );
    let mut changing: Vec<(String, u8)> = vec![(state.anchor_text.clone(), C_DEFAULT)];
    if zoom > MIN_ZOOM {
        if let Some((lat, lon)) = center {
            changing.push((format!("zoom {}", format_zoom(zoom)), C_DEFAULT));
            changing.push((format!("at {}", format_coords(lat, lon)), C_DEFAULT));
        }
    }
    if let Some(filter_input) = &state.filter_input {
        changing.push((format!("filter: {}", filter_input), C_DEFAULT));
    } else if !state.filter.is_empty() {
        changing.push((format!("filter: {}", state.filter), C_DEFAULT));
    }
    if state.paused {
        changing.push(("paused".to_owned(), C_WARNING));
    }
    changing.push(("q quit  ? help".to_owned(), C_DEFAULT));

    let mut composed = join(&fixed);
    composed.extend(join(&changing));
    // The last parts are the least important: they go first.
    while changing.len() > 1 && length(&composed) > cols {
        changing.pop();
        composed = join(&fixed);
        composed.extend(join(&changing));
    }
    let third = cut(composed, cols);

    vec![first, second, third]
}

/// The busiest flows, as lines over the last columns of the map.
fn top_panel_impl(cols: usize, state: &State) -> Vec<(usize, usize, String, u8)> {
    let column = cols.saturating_sub(TOP_PANEL_COLUMNS);
    let mut lines: Vec<String> = vec![" busiest flows".to_owned()];
    let mut busiest: Vec<&Flow> = state.visible_flows.iter().collect();
    busiest.sort_by(|a, b| {
        (b.tx_rate + b.rx_rate)
            .partial_cmp(&(a.tx_rate + a.rx_rate))
            .unwrap_or(Ordering::Equal)
    });
    for flow in busiest.into_iter().take(TOP_PANEL_ROWS) {
        let arrow = if flow.tx_rate >= flow.rx_rate { '↑' } else { '↓' };
        let rate = format_rate(flow.tx_rate + flow.rx_rate);
        let label = ljust(&char_slice(&label_of(flow), 14), 14);
        // Python's `<2` and `>6` are minimum widths: they never cut.
        let country = ljust(&flow.remote.country, 2);
        let rate = rjust(&rate, 6);
        lines.push(format!(" {} {} {}{}", label, country, arrow, rate));
    }
    let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
    panel_lines(&borrowed, column, TOP_PANEL_COLUMNS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tmap_core::anim::Animator;
    use tmap_core::Geo;

    fn test_state() -> State {
        State {
            cfg: tmap_core::config::default_config(),
            animator: Animator::new(),
            stats: empty_stats(),
            table_stats: empty_stats(),
            anchor: None,
            anchor_text: String::new(),
            paused: false,
            show_top: false,
            show_labels: false,
            show_help: false,
            filter: String::new(),
            filter_input: None,
            directions: HashMap::new(),
            flows: Vec::new(),
            visible_flows: Vec::new(),
            hidden: HashSet::new(),
            sockets_only: false,
            error: None,
            error_label: String::new(),
            packet_rate: 0.0,
            packet_time: None,
            now: 0.0,
        }
    }

    fn flow(process: &str, port: u16, ip: &str, country: &str, tx: f64, rx: f64) -> Flow {
        Flow {
            key: format!("{}|{}|tcp", ip, port),
            remote: Geo {
                ip: ip.to_owned(),
                lat: None,
                lon: None,
                country: country.to_owned(),
                city: None,
                asn: None,
                org: None,
            },
            process: process.to_owned(),
            pid: Some(100),
            proto: "tcp".to_owned(),
            port,
            tx: 0,
            rx: 0,
            tx_rate: tx,
            rx_rate: rx,
            first_seen: 0.0,
            last_seen: 0.0,
            state: "ESTAB".to_owned(),
        }
    }

    fn third_text(segments: &[(String, u8)]) -> String {
        segments.iter().map(|(text, _)| text.as_str()).collect()
    }

    #[test]
    fn empty_stats_has_no_traffic() {
        let stats = empty_stats();
        assert_eq!(stats.tx_rate, 0.0);
        assert_eq!(stats.rx_rate, 0.0);
        assert_eq!(stats.flows, 0);
        assert_eq!(stats.peers, 0);
        assert!(stats.countries.is_empty());
        assert!(stats.top.is_empty());
        assert_eq!(stats.local, 0);
        assert_eq!(stats.unknown, 0);
    }

    #[test]
    fn label_of_uses_the_process_and_the_port() {
        let flow = flow("firefox", 443, "1.1.1.1", "US", 1.0, 0.0);
        assert_eq!(label_of(&flow), "firefox:443");
    }

    #[test]
    fn label_of_falls_back_to_unknown_without_a_process() {
        let flow = flow("", 8080, "1.1.1.1", "US", 1.0, 0.0);
        assert_eq!(label_of(&flow), "unknown:8080");
    }

    #[test]
    fn filtered_stats_takes_the_machine_numbers_from_the_table() {
        let mut state = test_state();
        state.visible_flows = vec![
            flow("firefox", 443, "1.1.1.1", "US", 4.0, 5.0),
            flow("firefox", 443, "1.1.1.2", "US", 1.0, 0.0),
            flow("curl", 80, "2.2.2.2", "NL", 2.0, 2.0),
        ];
        let mut table = empty_stats();
        table.tx_rate = 100.0;
        table.rx_rate = 200.0;
        table.local = 3;
        table.unknown = 4;

        let stats = filtered_stats(&state, &table);
        assert_eq!(stats.tx_rate, 100.0);
        assert_eq!(stats.rx_rate, 200.0);
        assert_eq!(stats.local, 3);
        assert_eq!(stats.unknown, 4);
        assert_eq!(stats.flows, 3);
        assert_eq!(stats.peers, 3);
        assert_eq!(stats.countries.get("US"), Some(&2));
        assert_eq!(stats.countries.get("NL"), Some(&1));
        assert_eq!(
            stats.top,
            vec![
                ("firefox:443".to_owned(), 10.0),
                ("curl:80".to_owned(), 4.0),
            ]
        );
    }

    #[test]
    fn filtered_stats_breaks_ties_by_name_and_limits_the_top() {
        let mut state = test_state();
        state.visible_flows = (0..6)
            .map(|i| flow(&format!("p{}", i), 80, &format!("1.1.1.{}", i), "US", 1.0, 0.0))
            .collect();
        let stats = filtered_stats(&state, &empty_stats());
        assert_eq!(stats.top.len(), TOP_LIMIT);
        assert_eq!(stats.top[0].0, "p0:80");
        assert_eq!(stats.top[4].0, "p4:80");
    }

    #[test]
    fn format_rate_reads_rates_not_amounts() {
        // Ported from `test_the_rates_are_read_as_rates` and
        // `test_snapshot_shows_the_rates`.
        assert_eq!(format_rate(512.0), "512 B/s");
        assert_eq!(format_rate(9_000_000.0), "9.0 MB/s");
        assert_eq!(format_rate(1_200_000.0), "1.2 MB/s");
        assert_eq!(format_rate(101_000.0), "101.0 KB/s");
    }

    #[test]
    fn format_rate_uses_decimal_units_at_every_threshold() {
        assert_eq!(format_rate(999.0), "999 B/s");
        assert_eq!(format_rate(1_000.0), "1.0 KB/s");
        assert_eq!(format_rate(999_999.0), "1000.0 KB/s");
        assert_eq!(format_rate(1.0e6), "1.0 MB/s");
        assert_eq!(format_rate(1.0e9), "1.0 GB/s");
        assert_eq!(format_rate(1.0e12), "1.0 TB/s");
        assert_eq!(format_rate(1.0e15), "1000.0 PB/s");
        assert_eq!(format_rate(-5.5), "-5 B/s");
    }

    #[test]
    fn format_zoom_uses_presets_and_wheel_steps() {
        assert_eq!(format_zoom(1.0), "x1");
        assert_eq!(format_zoom(3.0), "x3");
        assert_eq!(format_zoom(12.0), "x12");
        assert_eq!(format_zoom(1.625), "x1.6");
        assert_eq!(format_zoom(12.06), "x12.1");
        assert_eq!(format_zoom(12.04), "x12");
    }

    #[test]
    fn format_coords_uses_hemispheres() {
        assert_eq!(format_coords(55.8, 37.6), "55.8N 37.6E");
        assert_eq!(format_coords(-33.9, -70.6), "33.9S 70.6W");
        assert_eq!(format_coords(0.0, 0.0), "0.0N 0.0E");
        // Ported from the zoomed snapshot: Amsterdam.
        assert_eq!(format_coords(52.4, 4.9), "52.4N 4.9E");
    }

    #[test]
    fn format_packets_uses_kilo_for_big_rates() {
        assert_eq!(format_packets(834.0), "834 pkt/s");
        assert_eq!(format_packets(999.0), "999 pkt/s");
        assert_eq!(format_packets(1_000.0), "1.0k pkt/s");
        assert_eq!(format_packets(1_234.0), "1.2k pkt/s");
    }

    #[test]
    fn first_status_line_counts_the_machine() {
        let mut state = test_state();
        state.packet_rate = 1_234.0;
        let mut stats = empty_stats();
        stats.tx_rate = 1_200_000.0;
        stats.rx_rate = 9_100_000.0;
        stats.flows = 3;
        stats.peers = 2;
        stats.local = 1;
        stats.unknown = 1;
        stats
            .countries
            .insert("US".to_owned(), 2);
        stats
            .countries
            .insert("NL".to_owned(), 1);
        stats
            .countries
            .insert("--".to_owned(), 1);

        // A wide enough terminal keeps every part of the first line.
        let lines = status_lines_impl(120, 1.0, None, &state, &stats, false);
        let text = third_text(&lines[0]);
        assert_eq!(text, "↑ 1.2 MB/s   ↓ 9.1 MB/s   flows 3   peers 2   local 1   unknown 1   1.2k pkt/s   US NL");
        assert_eq!(lines[0][0].1, C_DEFAULT);
        // Snapshot-width terminals cut the least important part.
        let lines = status_lines_impl(80, 1.0, None, &state, &stats, false);
        assert!(third_text(&lines[0]).chars().count() <= 80);
    }

    #[test]
    fn first_status_line_omits_optional_parts_when_empty() {
        let state = test_state();
        let mut stats = empty_stats();
        stats.countries.insert("--".to_owned(), 5);
        let lines = status_lines_impl(80, 1.0, None, &state, &stats, false);
        let text = third_text(&lines[0]);
        assert!(text.contains("flows 0"));
        assert!(!text.contains("unknown"));
        assert!(!text.contains("pkt/s"));
        assert!(!text.contains("--"));
    }

    #[test]
    fn first_status_line_cuts_by_characters_not_bytes() {
        let state = test_state();
        let mut stats = empty_stats();
        stats.tx_rate = 1_200_000.0;
        let lines = status_lines_impl(5, 1.0, None, &state, &stats, false);
        assert_eq!(third_text(&lines[0]), "↑ 1.2");
        assert_eq!(third_text(&lines[0]).chars().count(), 5);
    }

    #[test]
    fn second_status_line_shows_the_rate_of_every_flow() {
        // Ported from `test_the_second_line_of_the_status_bar_shows_rates`.
        let mut state = test_state();
        state
            .directions
            .insert("firefox:443".to_owned(), "↓".to_owned());
        let mut stats = empty_stats();
        stats.top = vec![("firefox:443".to_owned(), 9_000_000.0)];
        let lines = status_lines_impl(80, 1.0, None, &state, &stats, false);
        assert_eq!(third_text(&lines[1]), "firefox:443 ↓9.0 MB/s");
        assert!(!third_text(&lines[1]).contains("9.0M"));

        // Without a known direction the middle dot is used.
        state.directions.clear();
        let lines = status_lines_impl(80, 1.0, None, &state, &stats, false);
        assert_eq!(third_text(&lines[1]), "firefox:443 ·9.0 MB/s");
    }

    #[test]
    fn second_status_line_joins_three_flows_and_cuts_them() {
        let state = test_state();
        let mut stats = empty_stats();
        stats.top = vec![
            ("a".to_owned(), 1.0),
            ("b".to_owned(), 1.0),
            ("c".to_owned(), 1.0),
            ("d".to_owned(), 1.0),
        ];
        let lines = status_lines_impl(80, 1.0, None, &state, &stats, false);
        assert_eq!(third_text(&lines[1]), "a ·1 B/s · b ·1 B/s · c ·1 B/s");
        let lines = status_lines_impl(4, 1.0, None, &state, &stats, false);
        assert_eq!(third_text(&lines[1]).chars().count(), 4);
    }

    #[test]
    fn third_status_line_has_anchor_and_hints() {
        let mut state = test_state();
        state.anchor_text = "anchor 198.51.100.42 · NL".to_owned();
        let stats = empty_stats();
        let lines = status_lines_impl(80, 1.0, None, &state, &stats, false);
        assert_eq!(
            third_text(&lines[2]),
            "anchor 198.51.100.42 · NL · q quit  ? help"
        );
        assert_eq!(lines[2][0].1, C_DEFAULT);
        assert_eq!(lines[2][2].1, C_DEFAULT);
    }

    #[test]
    fn the_root_banner_speaks_of_the_sockets() {
        // Ported from `test_the_banner_of_the_root_speaks_of_the_sockets`.
        let mut state = test_state();
        state.sockets_only = true;
        let stats = empty_stats();
        let lines = status_lines_impl(80, 1.0, None, &state, &stats, false);
        assert!(third_text(&lines[2]).contains("no root: only your sockets"));
        assert_eq!(lines[2][0].1, C_WARNING);

        // With root, or with the packets of the machine, the warning
        // would be a lie.
        let lines = status_lines_impl(80, 1.0, None, &state, &stats, true);
        assert!(!third_text(&lines[2]).contains("no root"));
        state.sockets_only = false;
        let lines = status_lines_impl(80, 1.0, None, &state, &stats, false);
        assert!(!third_text(&lines[2]).contains("no root"));
    }

    #[test]
    fn the_collector_error_banner_is_fixed_and_warns() {
        // Ported from the collector-down test in `test_ui_map.py`.
        let mut state = test_state();
        state.error = Some("the command failed".to_owned());
        state.error_label = "collector error".to_owned();
        let stats = empty_stats();
        let lines = status_lines_impl(80, 1.0, None, &state, &stats, false);
        assert!(third_text(&lines[2]).contains("collector error: the command failed"));
        let colours: Vec<u8> = lines[2]
            .iter()
            .filter(|(text, _)| text.contains("collector error"))
            .map(|(_, colour)| *colour)
            .collect();
        assert_eq!(colours, vec![C_WARNING]);
    }

    #[test]
    fn warnings_come_before_the_changing_parts() {
        let mut state = test_state();
        state.sockets_only = true;
        state.error = Some("the command failed".to_owned());
        state.error_label = "capture error".to_owned();
        state.anchor_text = "anchor 1.1.1.1".to_owned();
        let stats = empty_stats();
        let text = third_text(&status_lines_impl(80, 1.0, None, &state, &stats, false)[2]);
        let warning = text.find("no root: only your sockets").unwrap();
        let error = text.find("capture error: the command failed").unwrap();
        let anchor = text.find("anchor 1.1.1.1").unwrap();
        assert!(warning < error && error < anchor);
    }

    #[test]
    fn warnings_stay_in_a_narrow_terminal() {
        // Ported from `test_the_warnings_stay_in_a_narrow_terminal`.
        let mut state = test_state();
        state.sockets_only = true;
        state.error = Some(
            "capture needs privileges: run as root, or once: sudo setcap".to_owned(),
        );
        state.error_label = "capture error".to_owned();
        let stats = empty_stats();
        let lines = status_lines_impl(80, 1.0, None, &state, &stats, false);
        let text = third_text(&lines[2]);
        assert!(text.chars().count() <= 80);
        assert!(text.contains("no root: only your sockets"));
        assert!(text.contains("capture error"));
    }

    #[test]
    fn the_zoomed_status_line_shows_the_centre() {
        // Ported from `test_the_status_bar_shows_where_a_zoomed_view_is`.
        let mut state = test_state();
        state.anchor_text = "anchor 198.51.100.42 · NL".to_owned();
        let stats = empty_stats();
        let text = third_text(&status_lines_impl(
            80,
            3.0,
            Some((52.4, 4.9)),
            &state,
            &stats,
            false,
        )[2]);
        assert!(text.contains("zoom x3"));
        assert!(text.contains("at 52.4N 4.9E"));
        let text = third_text(&status_lines_impl(80, 1.0, None, &state, &stats, false)[2]);
        assert!(!text.contains("at "));
    }

    #[test]
    fn the_status_line_shows_the_filter_being_typed() {
        // Ported from `test_the_escape_key_takes_the_filter_away`.
        let mut state = test_state();
        state.filter = "firefox".to_owned();
        let stats = empty_stats();
        let text = third_text(&status_lines_impl(80, 1.0, None, &state, &stats, false)[2]);
        assert!(text.contains("filter: firefox"));

        // The input being typed wins over the committed filter.
        state.filter_input = Some("curl".to_owned());
        let text = third_text(&status_lines_impl(80, 1.0, None, &state, &stats, false)[2]);
        assert!(text.contains("filter: curl"));
        assert!(!text.contains("filter: firefox"));

        state.filter_input = Some(String::new());
        state.filter.clear();
        let text = third_text(&status_lines_impl(80, 1.0, None, &state, &stats, false)[2]);
        assert!(text.contains("filter: "));
    }

    #[test]
    fn the_paused_marker_is_a_warning() {
        let mut state = test_state();
        state.paused = true;
        let stats = empty_stats();
        let lines = status_lines_impl(80, 1.0, None, &state, &stats, false);
        let text = third_text(&lines[2]);
        assert!(text.contains("paused"));
        let colours: Vec<u8> = lines[2]
            .iter()
            .filter(|(text, _)| text == "paused")
            .map(|(_, colour)| *colour)
            .collect();
        assert_eq!(colours, vec![C_WARNING]);
    }

    #[test]
    fn the_trailing_parts_go_first_when_the_line_is_too_long() {
        let mut state = test_state();
        state.anchor_text = "anchor 1.1.1.1 · NL".to_owned();
        state.filter = "firefox".to_owned();
        state.paused = true;
        let stats = empty_stats();
        let text = third_text(&status_lines_impl(
            30,
            3.0,
            Some((52.4, 4.9)),
            &state,
            &stats,
            false,
        )[2]);
        assert!(text.chars().count() <= 30);
        assert!(text.contains("anchor 1.1.1.1 · NL"));
        assert!(text.contains("zoom x3"));
        assert!(!text.contains("filter"));
        assert!(!text.contains("paused"));
        assert!(!text.contains("q quit"));
    }

    #[test]
    fn join_length_and_cut_handle_multibyte_text() {
        let parts = vec![
            ("← → ↑ ↓".to_owned(), C_DEFAULT),
            ("·".to_owned(), C_WARNING),
        ];
        let segments = join(&parts);
        assert_eq!(segments[1], (" · ".to_owned(), C_DEFAULT));
        assert_eq!(length(&segments), 7 + 3 + 1);

        let cut = cut(segments, 8);
        // 7 chars fit; the 3-char separator does not fit in the one
        // column that is left, so it is replaced by an ellipsis.
        assert_eq!(third_text(&cut), "← → ↑ ↓…");
        assert_eq!(third_text(&cut).chars().count(), 8);
    }

    #[test]
    fn the_panel_of_the_busiest_flows_shows_rates() {
        // Ported from `test_the_panel_of_the_busiest_flows_shows_rates`.
        let mut state = test_state();
        state.visible_flows = vec![
            flow("curl", 443, "1.1.1.1", "US", 9_000_000.0, 0.0),
            flow("firefox", 443, "8.8.8.8", "NL", 1_000.0, 2_000.0),
        ];
        let lines = super::top_panel_impl(80, &state);
        assert_eq!(lines[0], (0, 50, ljust(" busiest flows", 30), C_PANEL));
        let text: String = lines.iter().map(|(_, _, text, _)| text.as_str()).collect();
        assert!(text.contains("curl:443"));
        assert!(text.contains("9.0 MB/s"));
        assert!(!text.contains("9.0M"));
        assert!(text.contains("↑"));
        assert!(text.contains("↓"));
        // Every line is padded to the panel width and has the panel style.
        for (index, (_, column, text, colour)) in lines.iter().enumerate() {
            assert_eq!(*column, 50);
            assert_eq!(index, lines[index].0);
            assert_eq!(text.chars().count(), TOP_PANEL_COLUMNS);
            assert_eq!(*colour, C_PANEL);
        }
    }

    #[test]
    fn the_panel_of_the_busiest_flows_is_limited_and_offset() {
        let mut state = test_state();
        state.visible_flows = (0..10)
            .map(|i| flow(&format!("p{}", i), 80, &format!("1.1.1.{}", i), "US", i as f64, 0.0))
            .collect();
        let lines = super::top_panel_impl(10, &state);
        assert_eq!(lines.len(), TOP_PANEL_ROWS + 1);
        assert!(lines.iter().all(|(_, column, _, _)| *column == 0));
        // The slowest flows are the last ones and never make it.
        assert!(lines[1].2.contains("p9:80"));
        assert!(!lines.iter().any(|(_, _, text, _)| text.contains("p0:80")));
    }

    #[test]
    fn the_help_panel_is_on_the_left_and_has_the_keys() {
        // `help_panel` only uses the width of the map; the panel lines
        // are the same whatever the width, so test them directly.
        let lines = panel_lines(HELP_LINES, 2, HELP_PANEL_COLUMNS);
        assert_eq!(lines.len(), HELP_LINES.len());
        assert_eq!(lines[0], (0, 2, ljust(" keys", 46), C_PANEL));
        assert!(lines[1].2.contains("q  quit"));
        assert!(lines[4].2.contains("← → ↑ ↓"));
        for (_, column, text, colour) in &lines {
            assert_eq!(*column, 2);
            assert_eq!(text.chars().count(), HELP_PANEL_COLUMNS);
            assert_eq!(*colour, C_PANEL);
        }
    }
}
