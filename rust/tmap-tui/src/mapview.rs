//! The map: canvas, zoom, viewport and cached masks (Python `ui._Map`).

use std::collections::HashMap;
use std::path::Path;

use tmap_core::braille::Canvas;
use tmap_core::places::{load_cities, load_countries};
use tmap_core::projection::unproject;
use tmap_core::worldmap::{border_cells, coastline, load_geojson, load_land, rasterize};
use tmap_core::{Config, Geo, Place, Viewport};

/// Number of lines of the status bar (Python `ui_const.STATUS_ROWS`).
const STATUS_ROWS: usize = 3;
/// Span of the world at zoom one (Python `ui_const.WORLD_SPAN`).
const WORLD_LON: f64 = 360.0;
const WORLD_LAT: f64 = 180.0;
/// Zoom limits (Python `ui_const.MIN_ZOOM` / `MAX_ZOOM`).
const MIN_ZOOM: f64 = 1.0;
const MAX_ZOOM: f64 = 120.0;
/// Zoom from which country borders are drawn (Python `BORDER_MIN_ZOOM`).
const BORDER_MIN_ZOOM: f64 = 2.0;
/// Names of the optional assets next to the land polygons.
const BORDERS_NAME: &str = "borders.geojson";
const COUNTRIES_NAME: &str = "countries.geojson";
const CITIES_NAME: &str = "cities.geojson";
/// Colour of a country border overlay (Python `ui_style._C_BORDER`).
const C_BORDER: u8 = 14;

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
    borders_geojson: Option<serde_json::Value>,
    countries: Option<Vec<Place>>,
    cities: Option<Vec<Place>>,
}

/// Wrap a longitude into `[-180, 180)` (Python `ui_map._normalize_lon`).
fn normalize_lon(lon: f64) -> f64 {
    (lon + 180.0).rem_euclid(360.0) - 180.0
}

/// Keep the centre of the view inside the latitudes (Python `_clamp_lat`).
fn clamp_lat(center_lat: f64, lat_span: f64) -> f64 {
    let half = lat_span / 2.0;
    center_lat.min(90.0 - half).max(-90.0 + half)
}

/// Whether the viewport is the one of the whole world (Python helper).
fn shows_the_whole_world(vp: &Viewport) -> bool {
    vp.lon_span >= WORLD_LON
        && vp.lat_span >= WORLD_LAT
        && vp.center_lon == 0.0
        && vp.center_lat == 0.0
}

/// Python's `round(value, digits)` for the small number of decimals the
/// cache keys use.
fn round_to(value: f64, digits: i32) -> f64 {
    let factor = 10f64.powi(digits);
    (value * factor).round() / factor
}

/// The cache key of a view: the size is invalidated on resize, so only the
/// four values that describe the part of the world shown are needed here.
fn view_key(vp: &Viewport) -> (f64, f64, f64, f64) {
    (
        round_to(vp.lon_span, 9),
        round_to(vp.lat_span, 9),
        round_to(vp.center_lat, 6),
        round_to(vp.center_lon, 6),
    )
}

/// Read an optional place file; a missing or broken file means no places.
fn load_place_file(path: &Path, loader: fn(&Path) -> Result<Vec<Place>, String>) -> Vec<Place> {
    if !path.exists() {
        return Vec::new();
    }
    loader(path).unwrap_or_default()
}

impl MapView {
    pub fn new(cfg: &Config, cols: usize, rows: usize) -> Self {
        let map_height = rows.saturating_sub(STATUS_ROWS).max(1);
        let canvas = Canvas::new((cols * 2).max(1), map_height * 4)
            .expect("the map canvas always has a positive size");
        Self {
            cfg: cfg.clone(),
            zoom: MIN_ZOOM,
            center: None,
            anchor: None,
            cols,
            rows,
            map_height,
            canvas,
            world: None,
            visible: None,
            visible_key: None,
            coast: None,
            coast_key: None,
            borders: None,
            borders_key: None,
            borders_geojson: None,
            countries: None,
            cities: None,
        }
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.cols = cols;
        self.rows = rows;
        self.map_height = rows.saturating_sub(STATUS_ROWS).max(1);
        self.canvas = Canvas::new((cols * 2).max(1), self.map_height * 4)
            .expect("the map canvas always has a positive size");
        self.invalidate();
    }

    /// Forget the masks that were built for the old view.
    fn invalidate(&mut self) {
        self.visible = None;
        self.visible_key = None;
        self.coast = None;
        self.coast_key = None;
        self.borders = None;
        self.borders_key = None;
    }

    pub fn spans(&self) -> (f64, f64) {
        let zoom = self.zoom.min(MAX_ZOOM).max(MIN_ZOOM);
        (WORLD_LON / zoom, WORLD_LAT / zoom)
    }

    pub fn viewport(&self) -> Viewport {
        let (lon_span, lat_span) = self.spans();
        let (center_lat, mut center_lon) = match self.center {
            Some((lat, lon)) => (lat, lon),
            None => match &self.anchor {
                Some(anchor) => match (anchor.lat, anchor.lon) {
                    (Some(lat), Some(lon)) => (lat, lon),
                    _ => (0.0, 0.0),
                },
                None => (0.0, 0.0),
            },
        };
        if !(-180.0..180.0).contains(&center_lon) {
            center_lon = normalize_lon(center_lon);
        }
        Viewport {
            width: self.canvas.width,
            height: self.canvas.height,
            center_lat: clamp_lat(center_lat, lat_span),
            center_lon,
            lon_span,
            lat_span,
        }
    }

    pub fn set_zoom(&mut self, zoom: f64) {
        self.zoom = zoom.min(MAX_ZOOM).max(MIN_ZOOM);
        if self.zoom <= MIN_ZOOM {
            // The whole world is visible: following the anchor is the
            // honest state, there is no place to keep.
            self.center = None;
        }
        self.invalidate();
    }

    pub fn reset_zoom(&mut self) {
        self.set_zoom(MIN_ZOOM);
    }

    pub fn recenter(&mut self) {
        self.center = None;
        self.invalidate();
    }

    pub fn pan(&mut self, east: f64, north: f64) {
        if self.zoom <= MIN_ZOOM {
            // The whole world is already there: an arrow must not rotate it.
            return;
        }
        let viewport = self.viewport();
        let (lon_span, lat_span) = self.spans();
        let center_lon = normalize_lon(viewport.center_lon + east * lon_span);
        let center_lat = clamp_lat(viewport.center_lat + north * lat_span, lat_span);
        self.center = Some((center_lat, center_lon));
        self.invalidate();
    }

    /// Zoom in or out, keeping the point under the cursor in place
    /// (Python `_Map.zoom_by`, used by the wheel and the zoom keys).
    pub fn zoom_by(&mut self, factor: f64, cursor: Option<(usize, usize)>) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let new_zoom = (self.zoom * factor).min(MAX_ZOOM).max(MIN_ZOOM);
        if new_zoom == self.zoom {
            return;
        }
        let old = self.viewport();
        let (cx, cy) = cursor.unwrap_or((old.width / 2, old.height / 2));
        let x = cx.min(old.width - 1);
        let y = cy.min(old.height - 1);
        let (lat, lon) = unproject(x, y, &old);
        self.zoom = new_zoom;
        let (lon_span, lat_span) = self.spans();
        if new_zoom <= MIN_ZOOM {
            self.center = None;
        } else {
            let center_lon = normalize_lon(lon - (x as f64 / (old.width - 1) as f64 - 0.5) * lon_span);
            let center_lat = lat - (0.5 - y as f64 / (old.height - 1) as f64) * lat_span;
            self.center = Some((center_lat, center_lon));
        }
        self.invalidate();
    }

    /// The land of the visible world, one byte per dot (Python `land_mask`).
    pub fn land_mask(&mut self) -> Vec<u8> {
        let viewport = self.viewport();
        let key = view_key(&viewport);
        if let (Some(mask), Some(saved)) = (&self.visible, &self.visible_key) {
            if *saved == key {
                return mask.clone();
            }
        }
        let visible = if viewport.lon_span >= WORLD_LON && viewport.lat_span >= WORLD_LAT {
            let world = self.world_mask();
            if shows_the_whole_world(&viewport) {
                world
            } else {
                sample_mask(&world, &viewport)
            }
        } else {
            self.zoom_mask(&viewport)
        };
        self.visible = Some(visible.clone());
        self.visible_key = Some(key);
        visible
    }

    /// The whole world raster, cached on disk by `tmap_core::worldmap`.
    fn world_mask(&self) -> Vec<u8> {
        let width = self.canvas.width;
        let height = self.canvas.height;
        load_land(&self.cfg.cache_dir, &self.cfg.land_geojson, width, height)
            .unwrap_or_else(|_| vec![0u8; width * height])
    }

    /// A zoomed view, rasterized from the polygons at the canvas resolution.
    fn zoom_mask(&mut self, viewport: &Viewport) -> Vec<u8> {
        if self.world.is_none() {
            self.world = load_geojson(&self.cfg.land_geojson).ok();
        }
        match &self.world {
            Some(geojson) => rasterize(geojson, self.canvas.width, self.canvas.height, Some(viewport))
                .unwrap_or_else(|_| vec![0u8; self.canvas.width * self.canvas.height]),
            None => vec![0u8; self.canvas.width * self.canvas.height],
        }
    }

    /// The coastline mask of the current view, cached between frames.
    pub fn coastline_mask(&mut self) -> Vec<u8> {
        let viewport = self.viewport();
        let key = view_key(&viewport);
        if let Some(mask) = &self.coast {
            if self.coast_key == Some(key) {
                return mask.clone();
            }
        }
        let land = self.land_mask();
        let coast = coastline(&land, self.canvas.width, self.canvas.height);
        self.coast = Some(coast.clone());
        self.coast_key = Some(key);
        coast
    }

    /// The country borders of the visible world (Python `_Map.borders`).
    fn borders(&mut self) -> HashMap<(usize, usize), u8> {
        if self.zoom < BORDER_MIN_ZOOM {
            return HashMap::new();
        }
        let viewport = self.viewport();
        let key = view_key(&viewport);
        if let Some(cells) = &self.borders {
            if self.borders_key == Some(key) {
                return cells.clone();
            }
        }
        let path = self.cfg.land_geojson.with_file_name(BORDERS_NAME);
        let cells = if !path.exists() {
            HashMap::new()
        } else {
            if self.borders_geojson.is_none() {
                self.borders_geojson = load_geojson(&path).ok();
            }
            match &self.borders_geojson {
                Some(geojson) => border_cells(geojson, &viewport),
                None => HashMap::new(),
            }
        };
        self.borders = Some(cells.clone());
        self.borders_key = Some(key);
        cells
    }

    /// Country borders drawn over the land as overlays (Python
    /// `ui_render._border_overlays`).  The renderer still decides whether
    /// a cell is free of data; here every border cell gets a quiet glyph.
    pub fn border_overlays(&mut self, ascii: bool) -> Vec<(usize, usize, String, u8)> {
        let glyph = if ascii { "." } else { "·" };
        let mut cells: Vec<_> = self.borders().into_iter().collect();
        cells.sort_by_key(|(cell, _)| *cell);
        cells
            .into_iter()
            .map(|((line, column), _code)| (line, column, glyph.to_owned(), C_BORDER))
            .collect()
    }

    /// The countries and cities of the map (Python `_Map.places`).
    pub fn places(&mut self) -> (Vec<Place>, Vec<Place>) {
        if self.countries.is_none() {
            let path = self.cfg.land_geojson.with_file_name(COUNTRIES_NAME);
            self.countries = Some(load_place_file(&path, load_countries));
        }
        if self.cities.is_none() {
            let path = self.cfg.land_geojson.with_file_name(CITIES_NAME);
            self.cities = Some(load_place_file(&path, load_cities));
        }
        (
            self.countries.clone().unwrap_or_default(),
            self.cities.clone().unwrap_or_default(),
        )
    }
}

/// Take the visible part of the world out of its raster (Python
/// `_sample_mask`).  The lookups of the two axes are made once so the
/// copy is a simple walk over the rows.
fn sample_mask(world: &[u8], viewport: &Viewport) -> Vec<u8> {
    let width = viewport.width;
    let height = viewport.height;
    let mut x_map = Vec::with_capacity(width);
    for x in 0..width {
        let (_, lon) = unproject(x, 0, viewport);
        let lon = normalize_lon(lon);
        let index = ((lon + 180.0) / 360.0 * (width - 1) as f64 + 0.5) as i64;
        x_map.push(index.clamp(0, width as i64 - 1) as usize);
    }
    let mut y_map = Vec::with_capacity(height);
    for y in 0..height {
        let (lat, _) = unproject(0, y, viewport);
        let index = ((90.0 - lat) / 180.0 * (height - 1) as f64 + 0.5) as i64;
        y_map.push(index.clamp(0, height as i64 - 1) as usize);
    }
    let mut visible = vec![0u8; width * height];
    for y in 0..height {
        let base = y_map[y] * width;
        for x in 0..width {
            visible[y * width + x] = world[base + x_map[x]];
        }
    }
    visible
}

#[cfg(test)]
mod tests {
    use super::*;
    use tmap_core::config::default_config;
    use tmap_core::projection::project;

    const PRESET_1: f64 = 1.0;
    const PRESET_2: f64 = 3.0;
    const PRESET_3: f64 = 12.0;
    const ZOOM_STEP: f64 = 1.25;
    const PAN_FRACTION: f64 = 0.25;
    const SNAPSHOT_COLS: usize = 80;
    const SNAPSHOT_ROWS: usize = 24;

    fn anchor() -> Geo {
        Geo {
            ip: "198.51.100.42".to_owned(),
            lat: Some(52.4),
            lon: Some(4.9),
            country: "NL".to_owned(),
            city: Some("Amsterdam".to_owned()),
            asn: Some(47172),
            org: Some("Example".to_owned()),
        }
    }

    /// An anchor away from the poles and the Greenwich meridian.
    fn polar_anchor() -> Geo {
        Geo {
            ip: "193.29.139.249".to_owned(),
            lat: Some(89.0),
            lon: Some(4.9),
            country: "NO".to_owned(),
            city: Some("Tromso".to_owned()),
            asn: Some(47172),
            org: Some("Example".to_owned()),
        }
    }

    fn world_anchor() -> Geo {
        Geo {
            lat: Some(45.0),
            ..anchor()
        }
    }

    fn make_map(anchor: Option<Geo>, zoom: f64) -> MapView {
        let mut map = MapView::new(&default_config(), SNAPSHOT_COLS, SNAPSHOT_ROWS);
        map.anchor = anchor;
        map.zoom = zoom;
        map
    }

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    fn visible_latitudes(vp: &Viewport) -> (f64, f64) {
        let bottom = unproject(0, vp.height - 1, vp).0;
        let top = unproject(0, 0, vp).0;
        (bottom, top)
    }

    fn real_land() -> bool {
        default_config().land_geojson.exists()
    }

    // -- construction and geometry -------------------------------------------

    #[test]
    fn a_new_map_shows_the_whole_world() {
        let map = MapView::new(&default_config(), SNAPSHOT_COLS, SNAPSHOT_ROWS);
        assert_eq!(map.zoom, MIN_ZOOM);
        assert_eq!(map.center, None);
        assert_eq!(map.anchor, None);
        assert_eq!(map.cols, SNAPSHOT_COLS);
        assert_eq!(map.rows, SNAPSHOT_ROWS);
        assert_eq!(map.map_height, SNAPSHOT_ROWS - STATUS_ROWS);
        assert_eq!(map.canvas.width, SNAPSHOT_COLS * 2);
        assert_eq!(map.canvas.height, (SNAPSHOT_ROWS - STATUS_ROWS) * 4);
        assert_eq!(map.spans(), (360.0, 180.0));
    }

    #[test]
    fn the_view_of_the_world_shows_the_whole_world() {
        let map = make_map(Some(anchor()), PRESET_1);
        let vp = map.viewport();
        assert_eq!(vp.lat_span, 180.0);
        assert_eq!(vp.center_lat, 0.0);
        let (bottom, top) = visible_latitudes(&vp);
        assert_eq!((bottom, top), (-90.0, 90.0));
        assert!(project(anchor().lat.unwrap(), anchor().lon.unwrap(), &vp).is_some());
    }

    #[test]
    fn the_anchor_is_the_centre_of_the_view_when_it_fits() {
        let map = make_map(Some(anchor()), PRESET_3);
        let vp = map.viewport();
        assert_eq!(vp.lat_span, 180.0 / PRESET_3);
        assert_eq!(vp.lat_span, 15.0);
        assert_eq!(vp.center_lat, 52.4);
        assert_eq!(vp.center_lon, 4.9);
        assert!(project(anchor().lat.unwrap(), anchor().lon.unwrap(), &vp).is_some());
    }

    #[test]
    fn the_centre_of_the_view_slides_to_the_anchor_near_the_pole() {
        let map = make_map(Some(polar_anchor()), PRESET_3);
        let vp = map.viewport();
        assert_eq!(vp.center_lat, 82.5);
        assert!(project(polar_anchor().lat.unwrap(), polar_anchor().lon.unwrap(), &vp).is_some());
        let (bottom, top) = visible_latitudes(&vp);
        assert!(-90.0 <= bottom && bottom <= top && top <= 90.0);
    }

    #[test]
    fn a_longitude_out_of_range_is_normalized() {
        let mut map = make_map(None, PRESET_2);
        map.center = Some((10.0, 200.0));
        assert_eq!(map.viewport().center_lon, -160.0);
        map.center = Some((10.0, 180.0));
        assert_eq!(map.viewport().center_lon, -180.0);
        map.center = Some((10.0, -180.0));
        assert_eq!(map.viewport().center_lon, -180.0);
        map.center = Some((10.0, 4.9));
        assert_eq!(map.viewport().center_lon, 4.9);
    }

    #[test]
    fn a_map_without_an_anchor_is_centred_on_greenwich() {
        let map = make_map(None, PRESET_2);
        let vp = map.viewport();
        assert_eq!(vp.center_lat, 0.0);
        assert_eq!(vp.center_lon, 0.0);
    }

    // -- zoom -----------------------------------------------------------------

    #[test]
    fn the_zoom_changes_the_span_of_the_viewport() {
        let mut map = make_map(Some(anchor()), PRESET_1);
        let mut spans = Vec::new();
        for zoom in [PRESET_1, PRESET_2, PRESET_3] {
            map.set_zoom(zoom);
            let vp = map.viewport();
            spans.push((vp.lon_span, vp.lat_span));
        }
        assert_eq!(spans, [(360.0, 180.0), (120.0, 60.0), (30.0, 15.0)]);
        let vp = map.viewport();
        assert_eq!(vp.center_lat, 52.4);
        assert_eq!(vp.center_lon, 4.9);
    }

    #[test]
    fn spans_are_clamped_even_when_the_zoom_is_set_directly() {
        let mut map = make_map(Some(anchor()), PRESET_1);
        map.zoom = 0.1;
        assert_eq!(map.spans(), (360.0, 180.0));
        map.zoom = 1000.0;
        assert_eq!(map.spans(), (360.0 / 120.0, 180.0 / 120.0));
        assert_eq!(map.viewport().lat_span, 1.5);
    }

    #[test]
    fn the_zoom_stops_at_the_limits() {
        let mut map = make_map(Some(anchor()), PRESET_1);
        for _ in 0..100 {
            map.zoom_by(1.0 / ZOOM_STEP, None);
        }
        assert_eq!(map.zoom, MIN_ZOOM);
        for _ in 0..200 {
            map.zoom_by(ZOOM_STEP, None);
        }
        assert!(close(map.zoom, 120.0, 1e-9));
        assert!(close(map.viewport().lon_span, WORLD_LON / 120.0, 1e-9));
    }

    #[test]
    fn the_zoom_steps_are_continuous() {
        let mut map = make_map(Some(anchor()), PRESET_1);
        let before = map.viewport();
        map.zoom_by(ZOOM_STEP, None);
        let after = map.viewport();
        assert!(close(after.lon_span, before.lon_span / ZOOM_STEP, 1e-9));
        assert!(close(after.lat_span, before.lat_span / ZOOM_STEP, 1e-9));
        map.zoom_by(1.0 / ZOOM_STEP, None);
        assert!(close(map.viewport().lon_span, before.lon_span, 1e-9));
        assert!(close(map.viewport().lat_span, before.lat_span, 1e-9));
    }

    #[test]
    fn a_zoom_keeps_the_point_of_the_cursor_in_place() {
        let mut map = make_map(Some(anchor()), PRESET_1);
        let cursor = (map.canvas.width / 3, map.canvas.height / 3);
        let before = unproject(cursor.0, cursor.1, &map.viewport());
        map.zoom_by(ZOOM_STEP, Some(cursor));
        let after = unproject(cursor.0, cursor.1, &map.viewport());
        assert!(close(before.0, after.0, 1e-6));
        assert!(close(before.1, after.1, 1e-6));
    }

    #[test]
    fn a_preset_keeps_the_view_where_the_wheel_left_it() {
        let mut map = make_map(Some(anchor()), PRESET_1);
        map.zoom_by(ZOOM_STEP, Some((0, 0)));
        let center = map.center.expect("the wheel moved the centre");
        map.set_zoom(PRESET_2);
        assert_eq!(map.center, Some(center));
        assert!(close(map.viewport().center_lat, center.0, 1e-9));
        assert!(close(map.viewport().center_lon, center.1, 1e-9));
    }

    #[test]
    fn a_non_positive_zoom_factor_does_nothing() {
        let mut map = make_map(Some(anchor()), PRESET_2);
        map.zoom_by(0.0, None);
        map.zoom_by(-2.0, None);
        assert_eq!(map.zoom, PRESET_2);
    }

    // -- recentre, reset and pan ----------------------------------------------

    #[test]
    fn the_c_key_takes_the_view_back_to_the_anchor() {
        let mut map = make_map(Some(anchor()), PRESET_2);
        map.pan(0.5, 0.25);
        assert!(map.center.is_some());
        map.recenter();
        assert_eq!(map.center, None);
        let vp = map.viewport();
        assert!(close(vp.center_lat, anchor().lat.unwrap(), 1e-9));
        assert!(close(vp.center_lon, anchor().lon.unwrap(), 1e-9));
        assert_eq!(map.zoom, PRESET_2);
    }

    #[test]
    fn the_zero_key_shows_the_whole_world_again() {
        let mut map = make_map(Some(anchor()), PRESET_3);
        map.zoom_by(ZOOM_STEP, Some((0, 0)));
        assert!(map.center.is_some());
        map.reset_zoom();
        assert_eq!(map.zoom, MIN_ZOOM);
        assert_eq!(map.center, None);
        assert_eq!(map.viewport().lon_span, WORLD_LON);
    }

    #[test]
    fn the_arrow_keys_pan_the_view_and_stop_at_the_pole() {
        let mut map = make_map(Some(anchor()), PRESET_2);
        let before = map.viewport();
        map.pan(PAN_FRACTION, 0.0);
        let after = map.viewport();
        assert!(close(
            after.center_lon,
            before.center_lon + before.lon_span * PAN_FRACTION,
            1e-9
        ));
        assert!(close(after.center_lat, before.center_lat, 1e-9));

        map.pan(-PAN_FRACTION, 0.0);
        assert!(close(map.viewport().center_lon, before.center_lon, 1e-9));

        map.pan(0.0, -PAN_FRACTION);
        assert!(close(
            map.viewport().center_lat,
            before.center_lat - before.lat_span * PAN_FRACTION,
            1e-9
        ));

        for _ in 0..10 {
            map.pan(0.0, PAN_FRACTION);
        }
        assert!(close(
            map.viewport().center_lat,
            90.0 - before.lat_span / 2.0,
            1e-9
        ));
    }

    #[test]
    fn the_arrows_do_not_move_the_whole_world() {
        let mut map = make_map(Some(anchor()), PRESET_1);
        map.pan(PAN_FRACTION, 0.0);
        assert_eq!(map.center, None);
        assert_eq!(map.viewport().center_lat, 0.0);
    }

    #[test]
    fn a_pan_wraps_the_center_around_the_antimeridian() {
        let mut map = make_map(Some(anchor()), PRESET_3);
        map.pan(0.25, 0.0);
        // The anchor is at 4.9E and the span is 30 degrees; several pans
        // carry the centre past 180 degrees where it must wrap around.
        for _ in 0..8 {
            map.pan(0.25, 0.0);
        }
        let lon = map.viewport().center_lon;
        assert!(-180.0 <= lon && lon < 180.0);
    }

    // -- resize and caches ----------------------------------------------------

    #[test]
    fn a_resize_rebuilds_the_canvas_and_invalidates_the_masks() {
        let mut map = make_map(Some(anchor()), PRESET_2);
        let _ = map.land_mask();
        let _ = map.coastline_mask();
        assert!(map.visible_key.is_some());
        assert!(map.coast_key.is_some());

        map.resize(100, 30);
        assert_eq!(map.cols, 100);
        assert_eq!(map.rows, 30);
        assert_eq!(map.map_height, 27);
        assert_eq!(map.canvas.width, 200);
        assert_eq!(map.canvas.height, 108);
        assert!(map.visible_key.is_none());
        assert!(map.coast_key.is_none());
        assert!(map.borders_key.is_none());
    }

    #[test]
    fn zooming_and_panning_invalidate_the_caches() {
        let mut map = make_map(Some(anchor()), PRESET_1);
        let _ = map.coastline_mask();
        let key = map.visible_key;
        assert!(key.is_some());

        map.set_zoom(PRESET_2);
        assert_eq!(map.visible_key, None);
        let _ = map.land_mask();
        let zoomed_key = map.visible_key;
        assert_ne!(zoomed_key, key);

        map.pan(0.25, 0.0);
        assert_eq!(map.visible_key, None);
        let _ = map.land_mask();
        assert_ne!(map.visible_key, zoomed_key);

        map.recenter();
        assert_eq!(map.visible_key, None);
        map.reset_zoom();
        assert_eq!(map.visible_key, None);
    }

    #[test]
    fn the_masks_are_reused_while_the_view_does_not_change() {
        let mut map = make_map(Some(world_anchor()), PRESET_1);
        let land = map.land_mask();
        let coast = map.coastline_mask();
        assert_eq!(land.len(), map.canvas.width * map.canvas.height);
        assert_eq!(coast.len(), land.len());
        // A second call with the same view returns the cached value.
        assert_eq!(map.land_mask(), land);
        assert_eq!(map.coastline_mask(), coast);
    }

    #[test]
    fn a_missing_border_file_leaves_the_map_without_borders() {
        let mut cfg = default_config();
        cfg.land_geojson = Path::new("/nonexistent/tmap/land.geojson").to_path_buf();
        let mut map = MapView::new(&cfg, SNAPSHOT_COLS, SNAPSHOT_ROWS);
        map.zoom = PRESET_2;
        assert!(map.borders().is_empty());
        assert!(map.border_overlays(false).is_empty());
    }

    #[test]
    fn borders_are_not_drawn_on_the_whole_world() {
        let mut map = make_map(Some(anchor()), PRESET_1);
        assert!(map.border_overlays(false).is_empty());
        map.set_zoom(PRESET_3);
        // The asset may or may not hold a border in this small view; what
        // matters is that the call at world zoom never produces one.
        for (_, _, text, colour) in map.border_overlays(true) {
            assert_eq!(text, ".");
            assert_eq!(colour, C_BORDER);
        }
    }

    #[test]
    fn a_missing_place_file_leaves_the_map_without_labels() {
        let mut cfg = default_config();
        cfg.land_geojson = Path::new("/nonexistent/tmap/land.geojson").to_path_buf();
        let mut map = MapView::new(&cfg, SNAPSHOT_COLS, SNAPSHOT_ROWS);
        let (countries, cities) = map.places();
        assert!(countries.is_empty());
        assert!(cities.is_empty());
    }

    // -- the real map (ported from the asset-backed Python tests) -------------

    #[test]
    fn the_known_points_of_the_world_are_on_the_right_side() {
        if !real_land() {
            return;
        }
        let mut map = make_map(Some(world_anchor()), PRESET_1);
        let land = map.land_mask();
        let vp = map.viewport();
        for (lat, lon) in [(0.0, 20.0), (40.0, -100.0), (50.0, 100.0)] {
            let (x, y) = project(lat, lon, &vp).expect("a known point must be visible");
            assert_eq!(land[y * map.canvas.width + x], 1, "{lat},{lon} is land");
        }
        for (lat, lon) in [(0.0, -150.0), (-40.0, -30.0)] {
            let (x, y) = project(lat, lon, &vp).expect("a known point must be visible");
            assert_eq!(land[y * map.canvas.width + x], 0, "{lat},{lon} is water");
        }
    }

    #[test]
    fn the_anchor_is_on_the_land() {
        if !real_land() {
            return;
        }
        let mut map = make_map(Some(anchor()), PRESET_1);
        let land = map.land_mask();
        let vp = map.viewport();
        let (x, y) = project(52.4, 4.9, &vp).unwrap();
        assert_eq!(land[y * map.canvas.width + x], 1);
    }

    #[test]
    fn the_zoom_shows_another_land() {
        if !real_land() {
            return;
        }
        let mut map = make_map(Some(anchor()), PRESET_1);
        let world = map.land_mask();
        map.set_zoom(PRESET_2);
        assert_ne!(map.land_mask(), world);
        map.set_zoom(PRESET_3);
        assert_ne!(map.land_mask(), world);
    }

    #[test]
    fn the_coast_follows_the_land() {
        if !real_land() {
            return;
        }
        let mut map = make_map(Some(anchor()), PRESET_1);
        let land = map.land_mask();
        let coast = map.coastline_mask();
        assert!(coast.iter().any(|v| *v == 1));
        assert!(land.iter().any(|v| *v == 1));
        // Every coast dot is a land dot.
        for (index, flag) in coast.iter().enumerate() {
            if *flag == 1 {
                assert_eq!(land[index], 1);
            }
        }
    }
}
