//! One frame, ready to be painted (Python `ui_render`).

use tmap_core::Burst;

use crate::{MapView, State};

/// A frame of the interface: the map, the overlays and the status bar.
pub struct Frame {
    pub cols: usize,
    pub map_height: usize,
    pub rows: Vec<Vec<(String, u8)>>,
    pub overlays: Vec<(usize, usize, String, u8)>,
    pub status: Vec<Vec<(String, u8)>>,
}

impl Frame {
    /// The frame as plain text, with overlays applied as the terminal shows them.
    pub fn text(&self) -> String {
        todo!()
    }
}

/// Draw one frame: land, animation, overlays and status bar.
pub fn render(map: &mut MapView, state: &State, now: f64) -> Frame {
    todo!()
}

/// Put the packets of the bursts on the frame as sparks.
pub fn spawn_pulses(state: &mut State, bursts: &[Burst], now: f64) {
    todo!()
}
