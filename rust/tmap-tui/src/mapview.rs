//! The map: canvas, zoom, viewport and cached masks (Python `ui._Map`).

use std::collections::HashMap;

use tmap_core::braille::Canvas;
use tmap_core::{Config, Geo, Viewport};

/// The map shown on the screen.
pub struct MapView {
    pub cfg: Config,
    pub zoom: f64,
    pub center: Option<(f64, f64)>,
    pub anchor: Option<Geo>,
    pub cols: usize,
    pub rows: usize,
    pub map_height: usize,
    pub canvas: Canvas,
    world: Option<serde_json::Value>,
    visible: Option<Vec<u8>>,
    visible_key: Option<(f64, f64, f64, f64)>,
    coast: Option<Vec<u8>>,
    coast_key: Option<(f64, f64, f64, f64)>,
    borders: Option<HashMap<(usize, usize), u8>>,
    borders_key: Option<(f64, f64, f64, f64)>,
}

impl MapView {
    pub fn new(cfg: &Config, cols: usize, rows: usize) -> Self {
        todo!()
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        todo!()
    }

    pub fn spans(&self) -> (f64, f64) {
        todo!()
    }

    pub fn viewport(&self) -> Viewport {
        todo!()
    }

    pub fn set_zoom(&mut self, zoom: f64) {
        todo!()
    }

    pub fn reset_zoom(&mut self) {
        todo!()
    }

    pub fn recenter(&mut self) {
        todo!()
    }

    pub fn pan(&mut self, east: f64, north: f64) {
        todo!()
    }

    /// The coastline mask of the current view, cached between frames.
    pub fn coastline_mask(&mut self) -> Vec<u8> {
        todo!()
    }

    /// Country borders drawn over the land as overlays.
    pub fn border_overlays(&mut self, ascii: bool) -> Vec<(usize, usize, String, u8)> {
        todo!()
    }
}
