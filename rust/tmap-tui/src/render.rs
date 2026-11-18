//! One frame, ready to be painted (Python `ui_render`).
//!
//! The frame holds the text of the map, split into runs of one colour, and
//! the pieces of text that are put over it (borders, labels, panels, arrows).
//! [`Frame::text`] is the plain-text surface used by the snapshots: it applies
//! the overlays over the map lines, appends the status lines and ends with one
//! newline.

use std::collections::{HashMap, HashSet};

use tmap_core::anim::{Animator, Comet, STYLE_LAND};
use tmap_core::braille::Canvas;
use tmap_core::places::{self, COUNTRY_MIN_ZOOM};
use tmap_core::projection::project;
use tmap_core::{Burst, Geo, Label, Place, Viewport};

use crate::{panels, MapView, State};

// -- colours (Python `ui_style`) --------------------------------------------

const C_DEFAULT: u8 = 0;
const C_LAND: u8 = 1;
const C_ANCHOR: u8 = 2;
const C_PEER: u8 = 3;
const C_LABEL: u8 = 12;
const C_CITY: u8 = 15;

// -- policy constants (Python `ui_const`) -----------------------------------

const BORDER_MIN_ZOOM: f64 = 2.0;
const MIN_ZOOM: f64 = 1.0;
const PACKET_RATE_TTL: f64 = 2.0;
const TOP_PANEL_ROWS: usize = 8;
const TOP_PANEL_COLUMNS: usize = 30;
const HELP_PANEL_COLUMNS: usize = 46;
const HELP_LINE_COUNT: usize = 7;
const EDGE_ARROWS: [&str; 8] = ["→", "↘", "↓", "↙", "←", "↖", "↑", "↗"];

// ---------------------------------------------------------------------------
// Frame
// ---------------------------------------------------------------------------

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
    ///
    /// The overlays are applied in their order over the map lines, so a later
    /// overlay wins on a shared cell.  Characters, not bytes, are the unit of
    /// painting: the map is made of Braille characters and the labels may be
    /// non-ASCII.  The status lines follow the map, and the result ends with
    /// exactly one newline.
    pub fn text(&self) -> String {
        let mut lines: Vec<Vec<char>> = self
            .rows
            .iter()
            .map(|row| row.iter().flat_map(|(text, _)| text.chars()).collect())
            .collect();

        for (line, column, text, _colour) in &self.overlays {
            if *line >= lines.len() {
                continue;
            }
            let row = &mut lines[*line];
            for (offset, character) in text.chars().enumerate() {
                let at = column + offset;
                if at < row.len() {
                    row[at] = character;
                }
            }
        }

        for row in &self.status {
            lines.push(row.iter().flat_map(|(text, _)| text.chars()).collect());
        }

        let mut out = String::new();
        for (index, row) in lines.iter().enumerate() {
            if index > 0 {
                out.push('\n');
            }
            out.extend(row.iter());
        }
        out.push('\n');
        out
    }
}

// ---------------------------------------------------------------------------
// Colour and text helpers (Python `ui_style` / `_colour_of` / `_text_rows`)
// ---------------------------------------------------------------------------

fn in_colour(style: u8) -> Option<u8> {
    match style {
        2 => Some(7), // dim incoming tail
        3 => Some(8), // incoming tail
        5 => Some(9), // bright incoming tail
        6 => Some(9), // incoming comet head
        _ => None,
    }
}

fn out_colour(style: u8) -> Option<u8> {
    match style {
        2 => Some(4), // dim outgoing tail
        3 => Some(5), // outgoing tail
        5 => Some(6), // bright outgoing tail
        6 => Some(6), // outgoing comet head
        _ => None,
    }
}

fn plain_colour(style: u8) -> u8 {
    match style {
        0 => C_DEFAULT,
        1 => C_LAND,
        4 => C_PEER,
        7 => C_ANCHOR,
        8 | 9 => 13, // pulse
        _ => C_DEFAULT,
    }
}

/// Colour of one cell: incoming overrides outgoing, which is the fallback
/// for all comet styles even when the cell has no direction.
fn colour_of(style: u8, direction: Option<&str>) -> u8 {
    if direction == Some("in") {
        if let Some(colour) = in_colour(style) {
            return colour;
        }
    }
    if direction == Some("out") {
        if let Some(colour) = out_colour(style) {
            return colour;
        }
    }
    if let Some(colour) = out_colour(style) {
        return colour;
    }
    plain_colour(style)
}

/// One character per cell: Braille characters, or ASCII glyphs of the styles.
fn text_rows(canvas: &Canvas, ascii: bool) -> Vec<String> {
    if ascii {
        canvas.rows_ascii()
    } else {
        canvas.rows()
    }
}

/// Split one character row into runs of one colour.
///
/// The colour of a cell is decided by its style and by the incoming-comet
/// overrides; the text is sliced by character so the runs line up with the
/// Braille cells.
fn coloured_segments(
    style_row: &[u8],
    text: &str,
    in_columns: Option<&HashSet<usize>>,
) -> Vec<(String, u8)> {
    let characters: Vec<char> = text.chars().collect();
    let mut segments = Vec::new();
    if style_row.is_empty() {
        return segments;
    }

    let colour_at = |x: usize| {
        let direction = if in_columns.is_some_and(|columns| columns.contains(&x)) {
            Some("in")
        } else {
            None
        };
        colour_of(style_row[x], direction)
    };

    let mut start = 0;
    let mut current = colour_at(0);
    let length = style_row.len().min(characters.len());
    for x in 1..length {
        let colour = colour_at(x);
        if colour != current {
            segments.push((characters[start..x].iter().collect(), current));
            start = x;
            current = colour;
        }
    }
    segments.push((characters[start..].iter().collect(), current));
    segments
}

// ---------------------------------------------------------------------------
// Incoming comets (Python `_in_cells`)
// ---------------------------------------------------------------------------

/// Cells touched by the comets that come to the machine, by character row.
///
/// The main canvas keeps the maximum style of a dot but not the direction of
/// the comet that painted it, so the incoming comets are drawn a second time
/// on a scratch canvas.  The cells that canvas touches are the ones painted
/// in the incoming colours.
fn in_cells(
    animator: &Animator,
    viewport: &Viewport,
    width: usize,
    height: usize,
    now: f64,
) -> HashMap<usize, HashSet<usize>> {
    let mut cells: HashMap<usize, HashSet<usize>> = HashMap::new();
    let comets: Vec<&Comet> = animator
        .comets()
        .iter()
        .filter(|comet| comet.kind == "in" && !comet.expired(now))
        .collect();
    if comets.is_empty() {
        return cells;
    }
    let Ok(mut scratch) = Canvas::new(width, height) else {
        return cells;
    };

    for comet in comets {
        let points = comet.trail(now, animator.trail_length);
        if points.is_empty() {
            continue;
        }
        let mut previous: Option<(usize, usize)> = None;
        for (lat, lon) in points {
            let Some(point) = project(lat, lon, viewport) else {
                previous = None;
                continue;
            };
            if let Some((px, py)) = previous {
                scratch.line(px as i64, py as i64, point.0 as i64, point.1 as i64, 1);
            } else {
                // The first point has no segment to it: mark the head of a
                // newborn comet as well.
                let _ = scratch.set(point.0 as i64, point.1 as i64, 1);
            }
            previous = Some(point);
        }
    }

    for (cy, row) in scratch.cell_styles().iter().enumerate() {
        for (cx, style) in row.iter().enumerate() {
            if *style != 0 {
                cells.entry(cy).or_default().insert(cx);
            }
        }
    }
    cells
}

// ---------------------------------------------------------------------------
// Overlays (Python `_anchor_overlays`, `_edge_*`, `_place_overlays`)
// ---------------------------------------------------------------------------

/// Wrap a longitude into `[-180, 180)` (Python `ui_map._normalize_lon`).
fn normalize_lon(lon: f64) -> f64 {
    (lon + 180.0).rem_euclid(360.0) - 180.0
}

/// Name of the anchor next to its dot, when the map is zoomed in.
fn anchor_overlays(
    anchor: Option<&Geo>,
    zoom: f64,
    cols: usize,
    map_height: usize,
    viewport: &Viewport,
) -> Vec<(usize, usize, String, u8)> {
    let Some(anchor) = anchor else {
        return Vec::new();
    };
    if zoom < BORDER_MIN_ZOOM {
        return Vec::new();
    }
    let (Some(lat), Some(lon)) = (anchor.lat, anchor.lon) else {
        return Vec::new();
    };
    let Some((x, y)) = project(lat, lon, viewport) else {
        return Vec::new();
    };
    let line = y / 4;
    let column = x / 2;
    let name = anchor
        .city
        .as_deref()
        .filter(|city| !city.is_empty())
        .unwrap_or("you")
        .trim();
    let raw = format!(" {name}");
    let limit = cols.saturating_sub(column + 1);
    let text: String = raw.chars().take(limit).collect();
    if line >= map_height || text.trim().is_empty() {
        return Vec::new();
    }
    vec![(line, column + 1, text, C_ANCHOR)]
}

/// The edge cell and arrow of a point outside the view, if it is outside.
fn edge_cell(
    lat: f64,
    lon: f64,
    viewport: &Viewport,
    cols: usize,
    map_height: usize,
) -> Option<(usize, usize, &'static str)> {
    if cols == 0 || map_height == 0 {
        return None;
    }
    let dlon = normalize_lon(lon - viewport.center_lon) / viewport.lon_span;
    let dlat = (viewport.center_lat - lat) / viewport.lat_span;
    if dlon.abs() <= 0.5 && dlat.abs() <= 0.5 {
        return None;
    }
    let tx = if dlon != 0.0 {
        0.5 / dlon.abs()
    } else {
        f64::INFINITY
    };
    let ty = if dlat != 0.0 {
        0.5 / dlat.abs()
    } else {
        f64::INFINITY
    };
    let step = tx.min(ty);
    let x = 0.5 + dlon * step;
    let y = 0.5 + dlat * step;
    let column = ((x * cols as f64) as isize).clamp(0, cols as isize - 1) as usize;
    let line = ((y * map_height as f64) as isize).clamp(0, map_height as isize - 1) as usize;
    let angle = dlat.atan2(dlon);
    let octant = ((angle + std::f64::consts::FRAC_PI_8) / std::f64::consts::FRAC_PI_4) as isize;
    let octant = octant.rem_euclid(8) as usize;
    Some((line, column, EDGE_ARROWS[octant]))
}

/// Arrows to the peers and the anchor that are off the map.
fn edge_markers(
    state: &State,
    viewport: &Viewport,
    zoom: f64,
    cols: usize,
    map_height: usize,
) -> Vec<(usize, usize, String, u8)> {
    if zoom <= MIN_ZOOM {
        return Vec::new();
    }
    let mut places: Vec<(f64, f64, u8)> = Vec::new();
    for peer in state.animator.visible_peers() {
        if let (Some(lat), Some(lon)) = (peer.geo.lat, peer.geo.lon) {
            places.push((lat, lon, C_PEER));
        }
    }
    if let Some(anchor) = &state.anchor {
        if let (Some(lat), Some(lon)) = (anchor.lat, anchor.lon) {
            places.push((lat, lon, C_ANCHOR));
        }
    }

    // `setdefault`: the first place to reach a cell keeps its arrow and colour.
    let mut markers: Vec<((usize, usize), (String, u8))> = Vec::new();
    for (lat, lon, colour) in places {
        if let Some((line, column, arrow)) = edge_cell(lat, lon, viewport, cols, map_height) {
            let key = (line, column);
            if markers.iter().any(|(other, _)| *other == key) {
                continue;
            }
            markers.push((key, (arrow.to_owned(), colour)));
        }
    }
    markers
        .into_iter()
        .map(|((line, column), (arrow, colour))| (line, column, arrow, colour))
        .collect()
}

/// Cells a place label must leave alone: the panels, the anchor dot and its
/// name, the edge arrows and the dots of the peers on the map.
fn blocked_cells(
    state: &State,
    viewport: &Viewport,
    cols: usize,
    map_height: usize,
    anchor_overlays: &[(usize, usize, String, u8)],
    edge_overlays: &[(usize, usize, String, u8)],
) -> HashSet<(usize, usize)> {
    let mut blocked: HashSet<(usize, usize)> = HashSet::new();

    if state.show_top {
        let first = cols.saturating_sub(TOP_PANEL_COLUMNS);
        for line in 0..(TOP_PANEL_ROWS + 1).min(map_height) {
            for column in first..cols {
                blocked.insert((line, column));
            }
        }
    }
    if state.show_help {
        let last = cols.min(2 + HELP_PANEL_COLUMNS);
        for line in 0..HELP_LINE_COUNT.min(map_height) {
            for column in 2..last {
                blocked.insert((line, column));
            }
        }
    }
    for (line, column, text, _colour) in anchor_overlays {
        for offset in 0..text.chars().count() {
            blocked.insert((*line, column + offset));
        }
    }
    if let Some(anchor) = &state.anchor {
        if let (Some(lat), Some(lon)) = (anchor.lat, anchor.lon) {
            if let Some((x, y)) = project(lat, lon, viewport) {
                blocked.insert((y / 4, x / 2));
            }
        }
    }
    for peer in state.animator.visible_peers() {
        if let (Some(lat), Some(lon)) = (peer.geo.lat, peer.geo.lon) {
            if let Some((x, y)) = project(lat, lon, viewport) {
                blocked.insert((y / 4, x / 2));
            }
        }
    }
    for (line, column, _text, _colour) in edge_overlays {
        blocked.insert((*line, *column));
    }
    blocked
}

/// The optional country and city files, next to the land polygons.
#[cfg(test)]
fn load_places(cfg: &tmap_core::Config) -> (Vec<Place>, Vec<Place>) {
    let Some(directory) = cfg.land_geojson.parent() else {
        return (Vec::new(), Vec::new());
    };
    let countries_path = directory.join("countries.geojson");
    let cities_path = directory.join("cities.geojson");
    let countries = if countries_path.exists() {
        places::load_countries(&countries_path).unwrap_or_default()
    } else {
        Vec::new()
    };
    let cities = if cities_path.exists() {
        places::load_cities(&cities_path).unwrap_or_default()
    } else {
        Vec::new()
    };
    (countries, cities)
}

/// Names of the countries and cities of the view.
fn place_overlays(
    state: &State,
    viewport: &Viewport,
    zoom: f64,
    cols: usize,
    map_height: usize,
    blocked: &HashSet<(usize, usize)>,
    countries: &[Place],
    cities: &[Place],
) -> Vec<(usize, usize, String, u8)> {
    if !state.show_labels || zoom < COUNTRY_MIN_ZOOM {
        return Vec::new();
    }
    if countries.is_empty() && cities.is_empty() {
        return Vec::new();
    }
    let blocked: Vec<(usize, usize)> = blocked.iter().copied().collect();
    let labels: Vec<Label> =
        places::layout_labels(&countries, &cities, viewport, zoom, cols, map_height, &blocked);
    labels
        .into_iter()
        .map(|label| {
            let colour = if label.kind == "city" {
                C_CITY
            } else {
                C_LABEL
            };
            let text = if label.marker && state.cfg.ascii {
                "o".to_owned()
            } else {
                label.text
            };
            (label.line, label.column, text, colour)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Draw one frame: land, animation, overlays and status bar.
pub fn render(map: &mut MapView, state: &State, now: f64) -> Frame {
    map.canvas.clear();
    let coastline = map.coastline_mask();
    // The mask is built for this very canvas; a size mismatch cannot happen.
    let _ = map.canvas.blit_land(&coastline);

    let viewport = map.viewport();
    state.animator.draw(&mut map.canvas, &viewport, now);

    let style_rows = map.canvas.cell_styles();
    let texts = text_rows(&map.canvas, state.cfg.ascii);
    let overrides = in_cells(
        &state.animator,
        &viewport,
        map.canvas.width,
        map.canvas.height,
        now,
    );

    let rows: Vec<Vec<(String, u8)>> = style_rows
        .iter()
        .enumerate()
        .map(|(y, style_row)| {
            coloured_segments(style_row, &texts[y], overrides.get(&y))
        })
        .collect();

    // The overlays are applied in this order by `Frame::text`; the same order
    // is used when a later element shares a cell with an earlier one.
    let mut overlays = Vec::new();

    // Borders never cover a peer, a comet or the anchor.
    for (line, column, text, colour) in map.border_overlays(state.cfg.ascii) {
        if line >= style_rows.len() || column >= style_rows[line].len() {
            continue;
        }
        if style_rows[line][column] > STYLE_LAND {
            continue;
        }
        overlays.push((line, column, text, colour));
    }

    let anchors = anchor_overlays(
        state.anchor.as_ref(),
        map.zoom,
        map.cols,
        map.map_height,
        &viewport,
    );
    let edges = edge_markers(state, &viewport, map.zoom, map.cols, map.map_height);
    let blocked = blocked_cells(
        state,
        &viewport,
        map.cols,
        map.map_height,
        &anchors,
        &edges,
    );

    let (countries, cities) = map.places();
    overlays.extend(place_overlays(
        state,
        &viewport,
        map.zoom,
        map.cols,
        map.map_height,
        &blocked,
        &countries,
        &cities,
    ));
    overlays.extend(anchors);
    overlays.extend(edges);
    if state.show_top {
        overlays.extend(panels::top_panel(map, state));
    }
    if state.show_help {
        overlays.extend(panels::help_panel(map));
    }

    Frame {
        cols: map.cols,
        map_height: map.map_height,
        rows,
        overlays,
        status: panels::status_lines(map, state),
    }
}

/// Put the packets of the bursts on the frame as sparks (Python `_spawn_pulses`).
pub fn spawn_pulses(state: &mut State, bursts: &[Burst], now: f64) {
    if bursts.is_empty() {
        // The packets stopped: forget the rate so a quiet machine does not
        // show the rate of the last burst forever.
        if let Some(previous) = state.packet_time {
            if now - previous > PACKET_RATE_TTL {
                state.packet_rate = 0.0;
            }
        }
        return;
    }

    // A peer with no flow has no place, and therefore no spark.
    let mut places: HashMap<String, (Geo, String)> = HashMap::new();
    for flow in &state.visible_flows {
        places
            .entry(flow.remote.ip.clone())
            .or_insert_with(|| (flow.remote.clone(), flow.key.clone()));
    }

    let mut pulses: Vec<(Geo, f64, f64, String)> = Vec::new();
    let mut packets: u64 = 0;
    for burst in bursts {
        packets = packets.saturating_add(burst.packets);
        if let Some((geo, key)) = places.get(&burst.remote) {
            // The spark happens when the packets did, not when they were read.
            pulses.push((
                geo.clone(),
                now - burst.age,
                burst.bytes as f64,
                key.clone(),
            ));
        }
    }
    for (geo, born, weight, key) in pulses {
        state.animator.spawn_pulse(&geo, born, weight, &key);
    }

    let previous = state.packet_time;
    state.packet_time = Some(now);
    if let Some(previous) = previous {
        if now > previous {
            let instant = packets as f64 / (now - previous);
            state.packet_rate = if state.packet_rate == 0.0 {
                instant
            } else {
                0.7 * state.packet_rate + 0.3 * instant
            };
        }
    }
}

// ---------------------------------------------------------------------------
// Tests -- ported from tests/test_ui_map.py and tests/test_ui_snapshot.py
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use tmap_core::config::default_config;
    use tmap_core::projection::great_circle;
    use tmap_core::{Config, Flow, FlowEvent, Stats};

    fn geo(ip: &str, lat: f64, lon: f64, country: &str, city: Option<&str>) -> Geo {
        Geo {
            ip: ip.to_owned(),
            lat: Some(lat),
            lon: Some(lon),
            country: country.to_owned(),
            city: city.map(str::to_owned),
            asn: None,
            org: None,
        }
    }

    fn anchor() -> Geo {
        geo("198.51.100.42", 52.4, 4.9, "NL", Some("Amsterdam"))
    }

    fn far_peer() -> Geo {
        geo("8.8.8.8", 37.422, -122.085, "US", Some("Mountain View"))
    }

    fn local_peer() -> Geo {
        geo("145.100.128.9", 48.0, 2.0, "FR", Some("Paris"))
    }

    fn flow(key: &str, remote: Geo) -> Flow {
        Flow {
            key: key.to_owned(),
            remote,
            process: "curl".to_owned(),
            pid: Some(100),
            proto: "tcp".to_owned(),
            port: 443,
            tx: 0,
            rx: 0,
            tx_rate: 1000.0,
            rx_rate: 0.0,
            first_seen: 0.0,
            last_seen: 0.0,
            state: "ESTAB".to_owned(),
        }
    }

    fn test_state() -> State {
        State {
            cfg: default_config(),
            animator: Animator::new(),
            stats: Stats::default(),
            table_stats: Stats::default(),
            anchor: None,
            anchor_text: String::new(),
            paused: false,
            show_top: false,
            show_labels: true,
            show_help: false,
            filter: String::new(),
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
        }
    }

    /// The viewport of `tests/test_ui_map.py`'s zoom-2 map.
    fn zoom2_viewport() -> Viewport {
        Viewport {
            width: 160,
            height: 84,
            center_lat: 52.4,
            center_lon: 4.9,
            lon_span: 120.0,
            lat_span: 60.0,
        }
    }

    fn world_viewport() -> Viewport {
        Viewport {
            width: 160,
            height: 84,
            center_lat: 0.0,
            center_lon: 0.0,
            lon_span: 360.0,
            lat_span: 180.0,
        }
    }

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() <= 1e-9,
            "expected {expected}, got {actual}"
        );
    }

    // -- Frame::text --------------------------------------------------------

    #[test]
    fn frame_text_holds_its_overlays() {
        // From `test_the_text_of_a_frame_holds_its_overlays`.
        let frame = Frame {
            cols: 5,
            map_height: 1,
            rows: vec![vec![("abcde".to_owned(), 0)]],
            overlays: vec![(0, 1, "XY".to_owned(), 1)],
            status: Vec::new(),
        };
        assert_eq!(frame.text(), "aXYde\n");
    }

    #[test]
    fn frame_text_applies_overlays_in_order_and_clips_the_edges() {
        let frame = Frame {
            cols: 6,
            map_height: 2,
            rows: vec![vec![("abcdef".to_owned(), 0)]],
            overlays: vec![
                (0, 1, "XYZ".to_owned(), 0),
                (0, 2, "Q".to_owned(), 0),  // later overlay wins on that cell
                (5, 0, "NO".to_owned(), 0), // past the map
                (0, 9, "W".to_owned(), 0),  // past the line
            ],
            status: Vec::new(),
        };
        assert_eq!(frame.text(), "aXQZef\n");
    }

    #[test]
    fn frame_text_uses_characters_not_bytes() {
        let frame = Frame {
            cols: 3,
            map_height: 1,
            rows: vec![vec![("⠀⠀⠀".to_owned(), 0)]],
            overlays: vec![(0, 1, "→".to_owned(), 0)],
            status: Vec::new(),
        };
        assert_eq!(frame.text(), "⠀→⠀\n");
    }

    #[test]
    fn frame_text_appends_the_status_lines_with_one_trailing_newline() {
        let frame = Frame {
            cols: 4,
            map_height: 1,
            rows: vec![vec![("abcd".to_owned(), 0)]],
            overlays: Vec::new(),
            status: vec![
                vec![("wxyz".to_owned(), 0)],
                vec![("12".to_owned(), 0), ("34".to_owned(), 1)],
            ],
        };
        assert_eq!(frame.text(), "abcd\nwxyz\n1234\n");
    }

    // -- colours and text ---------------------------------------------------

    #[test]
    fn every_style_has_its_colour() {
        assert_eq!(colour_of(0, None), C_DEFAULT);
        assert_eq!(colour_of(1, None), C_LAND);
        assert_eq!(colour_of(4, None), C_PEER);
        assert_eq!(colour_of(7, None), C_ANCHOR);
        assert_eq!(colour_of(8, None), 13);
        assert_eq!(colour_of(9, None), 13);
        assert_eq!(colour_of(99, None), C_DEFAULT);

        // Outgoing comets, and the fallback for cells without a direction.
        assert_eq!(colour_of(2, Some("out")), 4);
        assert_eq!(colour_of(3, Some("out")), 5);
        assert_eq!(colour_of(5, None), 6);
        assert_eq!(colour_of(6, None), 6);
        assert_eq!(colour_of(6, Some("out")), 6);

        // Incoming comets override the outgoing colours.
        assert_eq!(colour_of(2, Some("in")), 7);
        assert_eq!(colour_of(3, Some("in")), 8);
        assert_eq!(colour_of(5, Some("in")), 9);
        assert_eq!(colour_of(6, Some("in")), 9);
        // A non-comet style is unaffected by the direction.
        assert_eq!(colour_of(4, Some("in")), C_PEER);
    }

    #[test]
    fn text_rows_hold_the_glyph_of_the_style() {
        // From `test_the_ascii_rows_hold_the_glyph_of_the_style`.
        let mut canvas = Canvas::new(4, 8).unwrap();
        canvas.set(0, 0, 4).unwrap();
        assert_eq!(canvas.cell_styles(), vec![vec![4, 0], vec![0, 0]]);
        assert_eq!(text_rows(&canvas, true), vec!["* ", "  "]);
        assert_eq!(text_rows(&canvas, false), canvas.rows());
        assert!(text_rows(&canvas, false)[0]
            .chars()
            .all(|ch| ('⠀'..='⣿').contains(&ch)));
    }

    #[test]
    fn segments_split_on_colour_and_honour_incoming_overrides() {
        let row = [1, 1, 6, 6, 1];
        assert_eq!(
            coloured_segments(&row, "abcde", None),
            vec![
                ("ab".to_owned(), 1),
                ("cd".to_owned(), 6),
                ("e".to_owned(), 1),
            ]
        );
        let incoming: HashSet<usize> = [2, 3].into_iter().collect();
        assert_eq!(
            coloured_segments(&row, "abcde", Some(&incoming)),
            vec![
                ("ab".to_owned(), 1),
                ("cd".to_owned(), 9),
                ("e".to_owned(), 1),
            ]
        );
        // A newborn comet has only its head: it must still be cyan.
        assert_eq!(
            coloured_segments(&[6], "x", Some(&[0].into_iter().collect())),
            vec![("x".to_owned(), 9)]
        );
        // The runs are sliced by character, not by byte.
        assert_eq!(
            coloured_segments(&[6, 1], "⠀⠀", None),
            vec![("⠀".to_owned(), 6), ("⠀".to_owned(), 1)]
        );
    }

    // -- incoming comets ----------------------------------------------------

    #[test]
    fn the_head_of_a_new_incoming_comet_is_marked() {
        // From `test_the_head_of_a_new_incoming_comet_is_cyan`.
        let mut animator = Animator::new();
        animator.anchor = Some(anchor());
        let path = great_circle(
            (far_peer().lat.unwrap(), far_peer().lon.unwrap()),
            (anchor().lat.unwrap(), anchor().lon.unwrap()),
            40,
        )
        .unwrap();
        animator.spawn("in", path, 0.0, "");
        let viewport = world_viewport();
        let cells = in_cells(&animator, &viewport, viewport.width, viewport.height, 0.0);
        let point = project(far_peer().lat.unwrap(), far_peer().lon.unwrap(), &viewport).unwrap();
        assert!(cells[&(point.1 / 4)].contains(&(point.0 / 2)));
        assert_eq!(colour_of(6, Some("in")), 9);
    }

    #[test]
    fn outgoing_and_expired_comets_are_not_marked() {
        let mut animator = Animator::new();
        animator.anchor = Some(anchor());
        let path = great_circle(
            (far_peer().lat.unwrap(), far_peer().lon.unwrap()),
            (anchor().lat.unwrap(), anchor().lon.unwrap()),
            40,
        )
        .unwrap();
        animator.spawn("out", path.clone(), 0.0, "");
        animator.spawn("in", path, -10.0, "");
        let viewport = world_viewport();
        assert!(in_cells(&animator, &viewport, viewport.width, viewport.height, 0.0).is_empty());
        assert!(in_cells(&animator, &viewport, viewport.width, viewport.height, 20.0).is_empty());
    }

    // -- longitude, borders of the view and panels' cells -------------------

    #[test]
    fn longitudes_are_wrapped_into_the_world() {
        assert_close(normalize_lon(0.0), 0.0);
        assert_close(normalize_lon(180.0), -180.0);
        assert_close(normalize_lon(190.0), -170.0);
        assert_close(normalize_lon(-190.0), 170.0);
        assert_close(normalize_lon(540.0), -180.0);
    }

    #[test]
    fn an_off_screen_peer_points_to_the_edge_of_the_map() {
        // From `test_an_off_screen_peer_points_to_the_edge_of_the_map`.
        let viewport = zoom2_viewport();
        let cell = edge_cell(
            far_peer().lat.unwrap(),
            far_peer().lon.unwrap(),
            &viewport,
            80,
            21,
        );
        let (line, column, arrow) = cell.unwrap();
        assert!(line < 21 && column < 80);
        assert!(["←", "↖", "↙"].contains(&arrow));
        assert!(edge_cell(
            local_peer().lat.unwrap(),
            local_peer().lon.unwrap(),
            &viewport,
            80,
            21,
        )
        .is_none());
    }

    #[test]
    fn the_whole_world_has_no_edge() {
        // From `test_the_zoom_of_the_edge_markers_does_not_draw_the_world`.
        let viewport = world_viewport();
        assert!(edge_cell(
            far_peer().lat.unwrap(),
            far_peer().lon.unwrap(),
            &viewport,
            80,
            21,
        )
        .is_none());
    }

    #[test]
    fn edge_markers_show_a_peer_outside_the_view() {
        // From `test_the_edge_markers_show_a_peer_outside_the_view`.
        let mut state = test_state();
        state.animator.handle_event(
            &FlowEvent::Opened {
                flow: flow("8.8.8.8|443|tcp", far_peer()),
            },
            0.0,
        );
        let viewport = zoom2_viewport();
        let markers = edge_markers(&state, &viewport, 3.0, 80, 21);
        assert_eq!(markers.len(), 1);
        let (line, column, arrow, colour) = &markers[0];
        assert!(*line < 21 && *column < 80);
        assert!(["←", "↖", "↙"].contains(&arrow.as_str()));
        assert_eq!(*colour, C_PEER);
        // At the whole-world zoom the arrows disappear.
        assert!(edge_markers(&state, &world_viewport(), 1.0, 80, 21).is_empty());
    }

    #[test]
    fn the_anchor_is_labelled_on_a_zoomed_map() {
        // From `test_the_anchor_is_labelled_on_a_zoomed_map`.
        let viewport = zoom2_viewport();
        let overlays = anchor_overlays(Some(&anchor()), 3.0, 80, 21, &viewport);
        assert_eq!(overlays.len(), 1);
        assert!(overlays[0].2.contains("Amsterdam"));
        assert_eq!(overlays[0].3, C_ANCHOR);
        assert!(anchor_overlays(Some(&anchor()), 1.0, 80, 21, &world_viewport()).is_empty());
        assert!(anchor_overlays(None, 3.0, 80, 21, &viewport).is_empty());
    }

    #[test]
    fn an_anchor_without_a_city_is_called_you() {
        let unknown = geo("198.51.100.42", 52.4, 4.9, "NL", None);
        let overlays = anchor_overlays(Some(&unknown), 3.0, 80, 21, &zoom2_viewport());
        assert_eq!(overlays[0].2.trim(), "you");
    }

    #[test]
    fn blocked_cells_hold_the_panels_and_the_dots() {
        let mut state = test_state();
        state.show_top = true;
        state.show_help = true;
        state.anchor = Some(anchor());
        state.animator.handle_event(
            &FlowEvent::Opened {
                flow: flow("145.100.128.9|100|tcp", local_peer()),
            },
            0.0,
        );
        let viewport = zoom2_viewport();
        let anchors = anchor_overlays(Some(&anchor()), 3.0, 80, 21, &viewport);
        let edges = edge_markers(&state, &viewport, 3.0, 80, 21);
        let blocked = blocked_cells(&state, &viewport, 80, 21, &anchors, &edges);

        // The top panel covers the right edge of the first nine lines.
        assert!(blocked.contains(&(0, 79)));
        assert!(blocked.contains(&(8, 50)));
        assert!(!blocked.contains(&(9, 50)));
        // The help panel covers the left edge of its seven lines.
        assert!(blocked.contains(&(0, 2)));
        assert!(blocked.contains(&(6, 45)));
        assert!(!blocked.contains(&(7, 2)));
        // The anchor name and the peers' dots are left alone by labels.
        assert!(blocked.contains(&(anchors[0].0, anchors[0].1)));
        for (line, column, _text, _colour) in &edges {
            assert!(blocked.contains(&(*line, *column)));
        }
        let point = project(local_peer().lat.unwrap(), local_peer().lon.unwrap(), &viewport).unwrap();
        assert!(blocked.contains(&(point.1 / 4, point.0 / 2)));
    }

    #[test]
    fn missing_place_files_leave_the_map_without_labels() {
        // From `test_a_missing_place_file_leaves_the_map_without_labels`.
        let mut state = test_state();
        state.cfg.land_geojson = PathBuf::from("/definitely/missing/land.geojson");
        let (countries, cities) = load_places(&state.cfg);
        assert!(countries.is_empty() && cities.is_empty());
        let blocked = HashSet::new();
        assert!(place_overlays(&state, &zoom2_viewport(), 12.0, 80, 21, &blocked, &[], &[]).is_empty());
    }

    #[test]
    fn place_labels_need_zoom_and_the_switch() {
        let state = test_state();
        let blocked = HashSet::new();
        assert!(place_overlays(&state, &zoom2_viewport(), 1.0, 80, 21, &blocked, &[], &[]).is_empty());
        let mut off = test_state();
        off.show_labels = false;
        assert!(place_overlays(&off, &zoom2_viewport(), 12.0, 80, 21, &blocked, &[], &[]).is_empty());
    }

    // -- packet sparks (Python `_spawn_pulses`) ------------------------------

    #[test]
    fn bursts_of_packets_become_sparks() {
        // From `test_the_bursts_of_the_packets_become_sparks`.
        let mut state = test_state();
        let peer = local_peer();
        let known = flow("1.1.1.1|100|tcp", peer.clone());
        state.visible_flows.push(known.clone());
        let burst = Burst {
            remote: peer.ip.clone(),
            bytes: 2048,
            packets: 12,
            proto: "tcp".to_owned(),
            age: 0.25,
        };
        spawn_pulses(&mut state, &[burst], 10.0);
        assert_eq!(state.animator.pulses().len(), 1);
        let pulse = &state.animator.pulses()[0];
        assert_eq!(pulse.geo, peer);
        assert_close(pulse.born, 9.75);
        assert_close(pulse.weight, 2048.0);
        assert_eq!(pulse.flow_key, known.key);
    }

    #[test]
    fn a_burst_of_a_peer_without_a_flow_has_no_spark() {
        let mut state = test_state();
        let burst = Burst {
            remote: "9.9.9.9".to_owned(),
            bytes: 100,
            packets: 1,
            proto: "tcp".to_owned(),
            age: 0.0,
        };
        spawn_pulses(&mut state, &[burst], 1.0);
        assert!(state.animator.pulses().is_empty());
        assert_eq!(state.packet_time, Some(1.0));
    }

    fn burst(packets: u64) -> Burst {
        Burst {
            remote: local_peer().ip,
            bytes: packets * 100,
            packets,
            proto: "tcp".to_owned(),
            age: 0.0,
        }
    }

    #[test]
    fn the_rate_of_the_packets_is_smoothed() {
        // From `test_the_rate_of_the_packets_is_smoothed`.
        let mut state = test_state();
        state
            .visible_flows
            .push(flow("1.1.1.1|100|tcp", local_peer()));
        spawn_pulses(&mut state, &[burst(50)], 1.0);
        assert_close(state.packet_rate, 0.0);
        spawn_pulses(&mut state, &[burst(50)], 2.0);
        assert_close(state.packet_rate, 50.0);
        spawn_pulses(&mut state, &[burst(10)], 3.0);
        assert_close(state.packet_rate, 0.7 * 50.0 + 0.3 * 10.0);
    }

    #[test]
    fn the_rate_is_forgotten_when_the_packets_stop() {
        // From `test_the_rate_of_the_packets_is_forgotten_when_they_stop`.
        let mut state = test_state();
        state
            .visible_flows
            .push(flow("1.1.1.1|100|tcp", local_peer()));
        spawn_pulses(&mut state, &[burst(50)], 1.0);
        spawn_pulses(&mut state, &[burst(50)], 2.0);
        assert!(state.packet_rate > 0.0);
        spawn_pulses(&mut state, &[], 5.0);
        assert_close(state.packet_rate, 0.0);
        // Before the TTL the rate is kept.
        spawn_pulses(&mut state, &[burst(50)], 6.0);
        spawn_pulses(&mut state, &[burst(50)], 7.0);
        spawn_pulses(&mut state, &[], 8.5);
        assert!(state.packet_rate > 0.0);
    }

    #[test]
    fn the_first_flow_of_a_peer_wins() {
        let mut state = test_state();
        let first = flow("first", local_peer());
        let second = flow("second", local_peer());
        state.visible_flows = vec![first.clone(), second];
        spawn_pulses(&mut state, &[burst(3)], 1.0);
        assert_eq!(state.animator.pulses()[0].flow_key, first.key);
    }

    // -- whole frames -------------------------------------------------------

    #[test]
    fn render_builds_a_frame_of_the_expected_shape() {
        // From `test_snapshot_has_the_map_and_the_status_bar`: the plain text
        // of a frame is the map plus the three lines of the status bar.
        let cfg = default_config();
        let mut map = MapView::new(&cfg, 80, 24);
        let state = State::new(cfg);
        let frame = render(&mut map, &state, 0.0);

        assert_eq!(frame.cols, 80);
        assert_eq!(frame.map_height, 21);
        assert_eq!(frame.rows.len(), 21);
        assert_eq!(frame.status.len(), 3);
        for row in &frame.rows {
            assert_eq!(row.iter().map(|(text, _)| text.chars().count()).sum::<usize>(), 80);
        }
        let text = frame.text();
        assert_eq!(text.lines().count(), 24);
        assert!(text.ends_with('\n'));
        assert!(!text.ends_with("\n\n"));
    }

    #[test]
    fn render_applies_the_anchor_name_over_the_zoomed_map() {
        // From `test_the_anchor_is_labelled_on_a_zoomed_map` and
        // `test_the_text_of_a_frame_holds_its_overlays`.
        let cfg = default_config();
        let mut map = MapView::new(&cfg, 80, 24);
        map.anchor = Some(anchor());
        map.set_zoom(3.0);
        let mut state = State::new(cfg);
        state.anchor = Some(anchor());
        state.animator.anchor = Some(anchor());
        let frame = render(&mut map, &state, 0.0);
        assert!(frame.text().contains("Amsterdam"));
    }

    #[test]
    fn render_ascii_mode_has_no_braille_characters() {
        // From `test_the_ascii_snapshot_has_no_braille_character`.
        let cfg = Config {
            ascii: true,
            ..default_config()
        };
        let mut map = MapView::new(&cfg, 80, 24);
        let state = State::new(cfg);
        let frame = render(&mut map, &state, 0.0);
        let text = frame.text();
        assert!(text.contains('#'), "the land is not on the map");
        assert!(!text.chars().any(|ch| ('⠀'..='⣿').contains(&ch)));
        assert_eq!(text.lines().count(), 24);
    }
}
