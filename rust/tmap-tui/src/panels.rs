//! Status bar and panel formatting (Python `ui_panels`).

use tmap_core::{Flow, Stats};

use crate::{MapView, State};

pub fn empty_stats() -> Stats {
    todo!()
}

pub fn label_of(flow: &Flow) -> String {
    todo!()
}

pub fn filtered_stats(state: &State, table: &Stats) -> Stats {
    todo!()
}

pub fn format_rate(value: f64) -> String {
    todo!()
}

pub fn format_zoom(value: f64) -> String {
    todo!()
}

pub fn format_coords(lat: f64, lon: f64) -> String {
    todo!()
}

pub fn format_packets(value: f64) -> String {
    todo!()
}

/// The three lines of the status bar.
pub fn status_lines(map: &MapView, state: &State) -> Vec<Vec<(String, u8)>> {
    todo!()
}

/// The panel of the busiest flows.
pub fn top_panel(map: &MapView, state: &State) -> Vec<(usize, usize, String, u8)> {
    todo!()
}

/// The panel of the keys.
pub fn help_panel(map: &MapView) -> Vec<(usize, usize, String, u8)> {
    todo!()
}
