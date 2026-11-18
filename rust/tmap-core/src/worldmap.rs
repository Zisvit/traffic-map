//! Land raster of the world map.
//!
//! Ported from `src/trafficmap/worldmap.py`.  A GeoJSON document is turned
//! into a flat, row-major land mask (1 = land, 0 = water), optionally for a
//! viewport.  `load_land` caches the raster on disk under a name containing
//! the GeoJSON modification time.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use crate::Viewport;

/// Direction of a border inside a character cell: a horizontal line.
pub const BORDER_HORIZONTAL: u8 = 0;
/// Direction of a border inside a character cell: a vertical line.
pub const BORDER_VERTICAL: u8 = 1;
/// Direction of a border inside a character cell: a line going down-right.
pub const BORDER_DOWN: u8 = 2;
/// Direction of a border inside a character cell: a line going up-right.
pub const BORDER_UP: u8 = 3;
/// Two borders of different directions cross in one cell.
pub const BORDER_CROSS: u8 = 4;

/// Read a GeoJSON document from a file.
pub fn load_geojson(path: &Path) -> Result<Value, String> {
    let text = fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {}", path.display(), e))?;
    serde_json::from_str(&text)
        .map_err(|e| format!("malformed GeoJSON {}: {}", path.display(), e))
}

/// Return the turns of the world a mask has to draw.
fn shifts_of(viewport: Option<&Viewport>) -> Vec<f64> {
    match viewport {
        None => vec![0.0],
        Some(vp) => {
            let center = (vp.center_lon + 180.0).rem_euclid(360.0) - 180.0;
            if center.abs() + vp.lon_span / 2.0 <= 180.0 {
                vec![0.0]
            } else {
                vec![-360.0, 0.0, 360.0]
            }
        }
    }
}

/// Return the features of a GeoJSON document.
fn features(geojson: &Value) -> Vec<Value> {
    if let Some(list) = geojson.get("features").and_then(Value::as_array) {
        return list.iter().filter(|f| f.is_object()).cloned().collect();
    }
    if let Some(geometry) = geojson.get("geometry") {
        if geometry.is_object() {
            return vec![json!({ "geometry": geometry })];
        }
    }
    Vec::new()
}

/// Return the outer rings of the polygons of one feature.
fn exterior_rings(feature: &Value) -> Vec<Vec<(f64, f64)>> {
    let geometry = match feature.get("geometry") {
        Some(g) => g,
        None => return Vec::new(),
    };
    if !geometry.is_object() {
        return Vec::new();
    }
    let kind = match geometry.get("type").and_then(Value::as_str) {
        Some(k) => k,
        None => return Vec::new(),
    };
    let coordinates = match geometry.get("coordinates").and_then(Value::as_array) {
        Some(c) => c,
        None => return Vec::new(),
    };
    let polygons: Vec<&Vec<Value>> = match kind {
        "Polygon" => vec![coordinates],
        "MultiPolygon" => coordinates.iter().filter_map(Value::as_array).collect(),
        _ => return Vec::new(),
    };
    let mut rings = Vec::new();
    for polygon in polygons {
        let ring = match polygon.first().and_then(Value::as_array) {
            Some(r) => r,
            None => continue,
        };
        let mut points = Vec::with_capacity(ring.len());
        for point in ring {
            let array = match point.as_array() {
                Some(a) if a.len() >= 2 => a,
                _ => continue,
            };
            if let (Some(lon), Some(lat)) = (array[0].as_f64(), array[1].as_f64()) {
                points.push((lon, lat));
            }
        }
        rings.push(points);
    }
    rings
}

/// Map a geographic coordinate onto a pixel of the mask.
fn to_pixel(
    lon: f64,
    lat: f64,
    width: usize,
    height: usize,
    viewport: Option<&Viewport>,
    shift: f64,
) -> (i64, i64) {
    let w = (width - 1) as f64;
    let h = (height - 1) as f64;
    match viewport {
        None => {
            let x = ((lon + 180.0) / 360.0 * w + 0.5) as i64;
            let y = ((90.0 - lat) / 180.0 * h + 0.5) as i64;
            (x.clamp(0, width as i64 - 1), y.clamp(0, height as i64 - 1))
        }
        Some(vp) => {
            let x = (((lon + shift - vp.center_lon) / vp.lon_span + 0.5) * w + 0.5) as i64;
            let y = ((0.5 - (lat - vp.center_lat) / vp.lat_span) * h + 0.5) as i64;
            (x, y)
        }
    }
}

/// Fill one polygon into the mask with an even-odd scanline algorithm.
///
/// This fills exactly the pixels whose integer centre lies inside or on the
/// polygon, which is the set PIL's `ImageDraw.polygon(..., fill=1)` paints.
fn fill_polygon(mask: &mut [u8], width: usize, height: usize, points: &[(i64, i64)]) {
    if points.len() < 3 {
        return;
    }
    let min_y = points.iter().map(|p| p.1).min().unwrap().max(0);
    let max_y = points.iter().map(|p| p.1).max().unwrap().min(height as i64 - 1);
    if min_y > max_y {
        return;
    }
    for y in min_y..=max_y {
        let mut xs: Vec<f64> = Vec::new();
        for i in 0..points.len() {
            let (ax, ay) = points[i];
            let (bx, by) = points[(i + 1) % points.len()];
            if (ay <= y && y < by) || (by <= y && y < ay) {
                xs.push(ax as f64 + (y - ay) as f64 * (bx - ax) as f64 / (by - ay) as f64);
            }
        }
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let row = (y as usize) * width;
        for pair in xs.chunks(2) {
            if pair.len() < 2 {
                continue;
            }
            let lo = pair[0].ceil() as i64;
            let hi = pair[1].floor() as i64;
            for x in lo.max(0)..=hi.min(width as i64 - 1) {
                mask[row + x as usize] = 1;
            }
        }
    }
    // Integer points that lie exactly on an edge are boundary dots.
    for i in 0..points.len() {
        let (ax, ay) = points[i];
        let (bx, by) = points[(i + 1) % points.len()];
        if ay == by {
            if ay < 0 || ay >= height as i64 {
                continue;
            }
            let row = ay as usize * width;
            for x in ax.min(bx).max(0)..=ax.max(bx).min(width as i64 - 1) {
                mask[row + x as usize] = 1;
            }
        } else {
            for y in ay.min(by).max(0)..=ay.max(by).min(height as i64 - 1) {
                let x = ax as f64 + (y - ay) as f64 * (bx - ax) as f64 / (by - ay) as f64;
                let rounded = x.round();
                if (x - rounded).abs() < 1e-9 && rounded >= 0.0 && rounded < width as f64 {
                    mask[y as usize * width + rounded as usize] = 1;
                }
            }
        }
    }
}

/// Rasterize the land polygons of a GeoJSON document.
///
/// With no viewport the mask covers the whole world; with a viewport it
/// shows just the part of the world the viewport covers, redrawing polygons
/// one whole turn to either side when the view crosses the antimeridian.
pub fn rasterize(
    geojson: &Value,
    width: usize,
    height: usize,
    viewport: Option<&Viewport>,
) -> Result<Vec<u8>, String> {
    if width < 1 || height < 1 {
        return Err(format!("mask size must be positive, got {}x{}", width, height));
    }
    if !geojson.is_object() {
        return Err("expected a GeoJSON object".to_owned());
    }
    if let Some(vp) = viewport {
        if vp.lon_span <= 0.0 || vp.lat_span <= 0.0 {
            return Err(format!("viewport must have a positive span, got {:?}", vp));
        }
    }
    let mut mask = vec![0u8; width * height];
    let shifts = shifts_of(viewport);
    for feature in features(geojson) {
        for ring in exterior_rings(&feature) {
            for shift in &shifts {
                let points: Vec<(i64, i64)> = ring
                    .iter()
                    .map(|(lon, lat)| to_pixel(*lon, *lat, width, height, viewport, *shift))
                    .collect();
                fill_polygon(&mut mask, width, height, &points);
            }
        }
    }
    Ok(mask)
}

/// Fallible version of [`coastline`].
pub fn try_coastline(mask: &[u8], width: usize, height: usize) -> Result<Vec<u8>, String> {
    if width < 1 || height < 1 {
        return Err(format!("mask size must be positive, got {}x{}", width, height));
    }
    if mask.len() != width * height {
        return Err(format!(
            "mask must hold {} dots, got {}",
            width * height,
            mask.len()
        ));
    }
    let mut edge = vec![0u8; mask.len()];
    for y in 0..height {
        for x in 0..width {
            let index = y * width + x;
            if mask[index] == 0 {
                continue;
            }
            if (x > 0 && mask[index - 1] == 0)
                || (x + 1 < width && mask[index + 1] == 0)
                || (y > 0 && mask[index - width] == 0)
                || (y + 1 < height && mask[index + width] == 0)
            {
                edge[index] = 1;
            }
        }
    }
    Ok(edge)
}

/// Return the dots of the mask that touch water.
///
/// The neighbour outside the grid counts as land, so a view that cuts
/// through a continent does not draw a frame along the edge of the screen.
/// Invalid sizes return an empty mask; use [`try_coastline`] for the error.
pub fn coastline(mask: &[u8], width: usize, height: usize) -> Vec<u8> {
    try_coastline(mask, width, height).unwrap_or_default()
}

/// Map a geographic point onto the character-cell grid.
fn to_cell(lat: f64, lon: f64, viewport: &Viewport) -> (f64, f64) {
    let dlon = (lon - viewport.center_lon + 180.0).rem_euclid(360.0) - 180.0;
    let x = (dlon / viewport.lon_span + 0.5) * (viewport.width - 1) as f64 / 2.0;
    let y = (0.5 - (lat - viewport.center_lat) / viewport.lat_span)
        * (viewport.height - 1) as f64
        / 4.0;
    (x, y)
}

/// Clip a segment to a rectangle with the Liang-Barsky algorithm.
fn clip_segment(
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    xmin: f64,
    ymin: f64,
    xmax: f64,
    ymax: f64,
) -> Option<(f64, f64, f64, f64)> {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let mut low = 0.0f64;
    let mut high = 1.0f64;
    for (p, q) in [(-dx, x0 - xmin), (dx, xmax - x0), (-dy, y0 - ymin), (dy, ymax - y0)] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
            continue;
        }
        let ratio = q / p;
        if p < 0.0 {
            low = low.max(ratio);
        } else {
            high = high.min(ratio);
        }
        if low > high {
            return None;
        }
    }
    Some((x0 + low * dx, y0 + low * dy, x0 + high * dx, y0 + high * dy))
}

fn py_round(value: f64) -> i64 {
    let floor = value.floor();
    let frac = value - floor;
    if frac < 0.5 {
        floor as i64
    } else if frac > 0.5 {
        floor as i64 + 1
    } else {
        let f = floor as i64;
        if f % 2 == 0 { f } else { f + 1 }
    }
}

/// Draw one clipped segment into the cell map, with Bresenham.
fn draw_border(
    cells: &mut HashMap<(usize, usize), u8>,
    owners: &mut HashMap<(usize, usize), usize>,
    segment: (f64, f64, f64, f64),
    line_id: usize,
) {
    let mut x0 = py_round(segment.0);
    let mut y0 = py_round(segment.1);
    let x1 = py_round(segment.2);
    let y1 = py_round(segment.3);
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut error = dx + dy;
    let direction = if x0 == x1 {
        BORDER_VERTICAL
    } else if y0 == y1 {
        BORDER_HORIZONTAL
    } else if (x1 - x0) * (y1 - y0) > 0 {
        BORDER_DOWN
    } else {
        BORDER_UP
    };
    loop {
        if x0 >= 0 && y0 >= 0 {
            let key = (y0 as usize, x0 as usize);
            match cells.get(&key) {
                None => {
                    cells.insert(key, direction);
                    owners.insert(key, line_id);
                }
                Some(_) if owners.get(&key) != Some(&line_id) => {
                    cells.insert(key, BORDER_CROSS);
                }
                _ => {}
            }
        }
        if x0 == x1 && y0 == y1 {
            break;
        }
        let doubled = 2 * error;
        if doubled >= dy {
            error += dy;
            x0 += sx;
        }
        if doubled <= dx {
            error += dx;
            y0 += sy;
        }
    }
}

/// Return the polylines of a GeoJSON document as `(lon, lat)` pairs.
fn lines(geojson: &Value) -> Vec<Vec<(f64, f64)>> {
    let documents: Vec<&Value> = match geojson.get("features").and_then(Value::as_array) {
        Some(features) => features.iter().filter(|f| f.is_object()).collect(),
        None => vec![geojson],
    };
    let mut lines = Vec::new();
    for document in documents {
        let geometry = match document.get("geometry") {
            Some(g) => {
                if !g.is_object() {
                    continue;
                }
                g
            }
            None => document,
        };
        let kind = match geometry.get("type").and_then(Value::as_str) {
            Some(k) => k,
            None => continue,
        };
        let coordinates = match geometry.get("coordinates").and_then(Value::as_array) {
            Some(c) => c,
            None => continue,
        };
        let candidates: Vec<&Vec<Value>> = match kind {
            "LineString" => vec![coordinates],
            "MultiLineString" => coordinates.iter().filter_map(Value::as_array).collect(),
            _ => continue,
        };
        for candidate in candidates {
            let line: Vec<(f64, f64)> = candidate
                .iter()
                .filter_map(|point| {
                    let array = point.as_array()?;
                    if array.len() < 2 {
                        return None;
                    }
                    Some((array[0].as_f64()?, array[1].as_f64()?))
                })
                .collect();
            if line.len() >= 2 {
                lines.push(line);
            }
        }
    }
    lines
}

/// Rasterize country borders onto the character cells of a view.
pub fn border_cells(geojson: &Value, vp: &Viewport) -> HashMap<(usize, usize), u8> {
    if !geojson.is_object() {
        return HashMap::new();
    }
    if vp.width < 2 || vp.height < 4 {
        return HashMap::new();
    }
    if vp.lon_span <= 0.0 || vp.lat_span <= 0.0 {
        return HashMap::new();
    }
    let mut cells = HashMap::new();
    let mut owners = HashMap::new();
    for (line_id, line) in lines(geojson).iter().enumerate() {
        let mut previous_lon: Option<f64> = None;
        let mut previous: Option<(f64, f64)> = None;
        for (lon, lat) in line {
            if !lon.is_finite() || !lat.is_finite() {
                previous = None;
                previous_lon = None;
                continue;
            }
            if let Some(pl) = previous_lon {
                if (lon - pl).abs() > 180.0 {
                    previous = None;
                    previous_lon = None;
                    continue;
                }
            }
            let point = to_cell(*lat, *lon, vp);
            if let Some(prev) = previous {
                let clipped = clip_segment(
                    prev.0,
                    prev.1,
                    point.0,
                    point.1,
                    0.0,
                    0.0,
                    (vp.width / 2).saturating_sub(1) as f64,
                    (vp.height / 4).saturating_sub(1) as f64,
                );
                if let Some(segment) = clipped {
                    draw_border(&mut cells, &mut owners, segment, line_id);
                }
            }
            previous = Some(point);
            previous_lon = Some(*lon);
        }
    }
    cells
}

fn mtime_ns(path: &Path) -> Result<u128, String> {
    let modified = fs::metadata(path)
        .map_err(|e| format!("cannot stat {}: {}", path.display(), e))?
        .modified()
        .map_err(|e| format!("cannot read mtime of {}: {}", path.display(), e))?;
    modified
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .map_err(|e| format!("mtime of {} is before the epoch: {}", path.display(), e))
}

fn read_cache(cache_file: &Path, size: usize) -> Option<Vec<u8>> {
    let data = fs::read(cache_file).ok()?;
    if data.len() != size || data.iter().any(|b| *b > 1) {
        return None;
    }
    Some(data)
}

fn write_cache(cache_file: &Path, mask: &[u8]) -> Result<(), String> {
    if let Some(parent) = cache_file.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {}", parent.display(), e))?;
    }
    let name = cache_file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "land.bin".to_owned());
    let temp = cache_file.with_file_name(format!(
        ".{}.{}.{}.tmp",
        name,
        process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::write(&temp, mask).map_err(|e| format!("cannot write {}: {}", temp.display(), e))?;
    if let Err(e) = fs::rename(&temp, cache_file) {
        let _ = fs::remove_file(&temp);
        return Err(format!(
            "cannot rename {} to {}: {}",
            temp.display(),
            cache_file.display(),
            e
        ));
    }
    Ok(())
}

fn prune_cache(cache_dir: &Path, width: usize, height: usize, keep: &Path) {
    let prefix = format!("land_{}x{}_", width, height);
    let entries = match fs::read_dir(cache_dir) {
        Ok(entries) => entries,
        Err(e) => {
            eprintln!("warning: cannot list the cache {}: {}", cache_dir.display(), e);
            return;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if path == keep || !name.starts_with(&prefix) || !name.ends_with(".bin") {
            continue;
        }
        if let Err(e) = fs::remove_file(&path) {
            eprintln!(
                "warning: cannot remove the stale cache file {}: {}",
                path.display(),
                e
            );
        }
    }
}

/// Return the land mask of the world, using an on-disk cache.
pub fn load_land(
    cache_dir: &Path,
    geojson_path: &Path,
    width: usize,
    height: usize,
) -> Result<Vec<u8>, String> {
    if width < 1 || height < 1 {
        return Err(format!("mask size must be positive, got {}x{}", width, height));
    }
    let stamp = mtime_ns(geojson_path)?;
    let cache_file = cache_dir.join(format!("land_{}x{}_{}.bin", width, height, stamp));
    if let Some(cached) = read_cache(&cache_file, width * height) {
        return Ok(cached);
    }
    let geojson = load_geojson(geojson_path)?;
    let mask = rasterize(&geojson, width, height, None)?;
    write_cache(&cache_file, &mask)?;
    if cache_dir.exists() {
        prune_cache(cache_dir, width, height, &cache_file);
    }
    Ok(mask)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/land_sample.geojson")
    }

    fn sample() -> Value {
        load_geojson(&fixture()).unwrap()
    }

    fn real_land() -> Option<PathBuf> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/land.geojson");
        if path.exists() { Some(path) } else { None }
    }

    const WIDTH: usize = 80;
    const HEIGHT: usize = 40;

    fn pixel(lon: f64, lat: f64, width: usize, height: usize) -> (usize, usize) {
        let x = ((lon + 180.0) / 360.0 * (width - 1) as f64 + 0.5) as i64;
        let y = ((90.0 - lat) / 180.0 * (height - 1) as f64 + 0.5) as i64;
        (x.clamp(0, width as i64 - 1) as usize, y.clamp(0, height as i64 - 1) as usize)
    }

    fn index(lon: f64, lat: f64, width: usize, height: usize) -> usize {
        let (x, y) = pixel(lon, lat, width, height);
        y * width + x
    }

    fn viewport_index(lon: f64, lat: f64, vp: &Viewport) -> usize {
        let dlon = (lon - vp.center_lon + 180.0).rem_euclid(360.0) - 180.0;
        let x = ((dlon / vp.lon_span + 0.5) * (vp.width - 1) as f64 + 0.5) as i64;
        let y = ((0.5 - (lat - vp.center_lat) / vp.lat_span) * (vp.height - 1) as f64 + 0.5) as i64;
        assert!(x >= 0 && (x as usize) < vp.width, "x={} is outside the mask", x);
        assert!(y >= 0 && (y as usize) < vp.height, "y={} is outside the mask", y);
        y as usize * vp.width + x as usize
    }

    fn view(w: usize, h: usize, clat: f64, clon: f64, lspan: f64, aspan: f64) -> Viewport {
        Viewport {
            width: w,
            height: h,
            center_lat: clat,
            center_lon: clon,
            lon_span: lspan,
            lat_span: aspan,
        }
    }

    fn border_view() -> Viewport {
        view(20, 12, 0.0, 0.0, 40.0, 20.0)
    }

    fn border(lines: &[Vec<(f64, f64)>]) -> Value {
        let geometry = if lines.len() == 1 {
            json!({"type": "LineString", "coordinates": lines[0]})
        } else {
            json!({"type": "MultiLineString", "coordinates": lines})
        };
        json!({"type": "Feature", "geometry": geometry, "properties": {}})
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tmap-core-worldmap-{}-{}-{}",
            name,
            process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn load_geojson_parses_the_fixture() {
        let doc = sample();
        assert_eq!(doc["type"], "FeatureCollection");
        assert_eq!(doc["features"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn rasterize_marks_land_and_water() {
        let mask = rasterize(&sample(), WIDTH, HEIGHT, None).unwrap();
        assert_eq!(mask.len(), WIDTH * HEIGHT);
        assert!(mask.iter().all(|v| *v <= 1));
        assert_eq!(mask[index(0.0, 0.0, WIDTH, HEIGHT)], 1);
        assert_eq!(mask[index(-150.0, 0.0, WIDTH, HEIGHT)], 0);
    }

    #[test]
    fn rasterize_draws_the_small_square_on_its_own() {
        let geojson = sample();
        let features: Vec<Value> = geojson["features"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["properties"]["name"] != "gulf-of-guinea-square")
            .cloned()
            .collect();
        let without = json!({"type": "FeatureCollection", "features": features});
        let idx = index(0.0, 0.0, WIDTH, HEIGHT);
        assert_eq!(rasterize(&without, WIDTH, HEIGHT, None).unwrap()[idx], 0);
        assert_eq!(rasterize(&geojson, WIDTH, HEIGHT, None).unwrap()[idx], 1);
    }

    #[test]
    fn rasterize_handles_multipolygon() {
        let geojson = sample();
        let features = geojson["features"].as_array().unwrap();
        let continents: Vec<&Value> = features
            .iter()
            .filter(|f| f["properties"]["name"] != "gulf-of-guinea-square")
            .collect();
        let square: Vec<&Value> = features
            .iter()
            .filter(|f| f["properties"]["name"] == "gulf-of-guinea-square")
            .collect();
        let coordinates: Vec<Value> = continents
            .iter()
            .map(|f| f["geometry"]["coordinates"].clone())
            .collect();
        let multipolygon = json!({
            "type": "Feature",
            "properties": {"name": "continents"},
            "geometry": {"type": "MultiPolygon", "coordinates": coordinates},
        });
        let mut separate_features: Vec<Value> = continents.iter().map(|f| (*f).clone()).collect();
        separate_features.extend(square.iter().map(|f| (*f).clone()));
        let separate = json!({"type": "FeatureCollection", "features": separate_features});
        let mut combined_features = vec![multipolygon];
        combined_features.extend(square.iter().map(|f| (*f).clone()));
        let combined = json!({"type": "FeatureCollection", "features": combined_features});
        assert_eq!(
            rasterize(&combined, WIDTH, HEIGHT, None).unwrap(),
            rasterize(&separate, WIDTH, HEIGHT, None).unwrap()
        );
    }

    #[test]
    fn rasterize_skips_unknown_geometry_types() {
        let geojson = json!({
            "type": "FeatureCollection",
            "features": [
                {"type": "Feature", "geometry": {"type": "Point", "coordinates": [0.0, 0.0]}},
                {"type": "Feature", "geometry": {"type": "Polygon", "coordinates": [[[-1, -1], [1, -1], [1, 1], [-1, 1]]]}},
            ],
        });
        let mask = rasterize(&geojson, WIDTH, HEIGHT, None).unwrap();
        assert_eq!(mask[index(0.0, 0.0, WIDTH, HEIGHT)], 1);
        assert_eq!(mask.iter().map(|v| *v as usize).sum::<usize>(), 4);
    }

    #[test]
    fn rasterize_rejects_bad_arguments() {
        assert!(rasterize(&sample(), 0, HEIGHT, None).is_err());
        assert!(rasterize(&sample(), WIDTH, 0, None).is_err());
        assert!(rasterize(&json!([]), WIDTH, HEIGHT, None).is_err());
        let vp = view(WIDTH, HEIGHT, 0.0, 0.0, 0.0, 10.0);
        assert!(rasterize(&sample(), WIDTH, HEIGHT, Some(&vp)).is_err());
    }

    #[test]
    fn a_viewport_draws_the_part_it_shows() {
        let vp = view(WIDTH, HEIGHT, 0.0, 0.0, 6.0, 3.0);
        let mask = rasterize(&sample(), WIDTH, HEIGHT, Some(&vp)).unwrap();
        assert_eq!(mask.len(), WIDTH * HEIGHT);
        assert_eq!(mask[viewport_index(0.0, 0.0, &vp)], 1);
        assert_eq!(mask[viewport_index(1.5, 0.0, &vp)], 0);
    }

    #[test]
    fn a_viewport_over_the_antimeridian_draws_both_sides() {
        let east = json!({"type": "Feature", "geometry": {"type": "Polygon", "coordinates": [[[170.0, 10.0], [180.0, 10.0], [180.0, 30.0], [170.0, 30.0], [170.0, 10.0]]]}});
        let west = json!({"type": "Feature", "geometry": {"type": "Polygon", "coordinates": [[[-180.0, -30.0], [-170.0, -30.0], [-170.0, -10.0], [-180.0, -10.0], [-180.0, -30.0]]]}});
        let geojson = json!({"type": "FeatureCollection", "features": [east, west]});
        let vp = view(WIDTH, HEIGHT, 0.0, 180.0, 40.0, 80.0);
        let mask = rasterize(&geojson, WIDTH, HEIGHT, Some(&vp)).unwrap();
        assert_eq!(mask[viewport_index(175.0, 20.0, &vp)], 1);
        assert_eq!(mask[viewport_index(-175.0, -20.0, &vp)], 1);
        assert_eq!(mask[viewport_index(165.0, 0.0, &vp)], 0);
    }

    #[test]
    fn a_viewport_does_not_borrow_the_land_of_the_other_side() {
        let east = json!({"type": "Feature", "geometry": {"type": "Polygon", "coordinates": [[[170.0, 10.0], [180.0, 10.0], [180.0, 30.0], [170.0, 30.0], [170.0, 10.0]]]}});
        let geojson = json!({"type": "FeatureCollection", "features": [east]});
        let vp = view(WIDTH, HEIGHT, 0.0, 0.0, 40.0, 80.0);
        let mask = rasterize(&geojson, WIDTH, HEIGHT, Some(&vp)).unwrap();
        assert!(mask.iter().all(|v| *v == 0));
    }

    #[test]
    fn coastline_of_one_land_dot_is_one_dot() {
        let mut mask = vec![0u8; 5 * 5];
        mask[2 * 5 + 2] = 1;
        let edge = coastline(&mask, 5, 5);
        assert_eq!(edge.iter().map(|v| *v as usize).sum::<usize>(), 1);
        assert_eq!(edge[2 * 5 + 2], 1);
    }

    #[test]
    fn coastline_of_all_land_is_empty() {
        let mask = vec![1u8; 5 * 5];
        assert_eq!(coastline(&mask, 5, 5).iter().map(|v| *v as usize).sum::<usize>(), 0);
    }

    #[test]
    fn coastline_keeps_the_inside_of_a_block() {
        let mut mask = vec![0u8; 5 * 5];
        for y in 1..4 {
            for x in 1..4 {
                mask[y * 5 + x] = 1;
            }
        }
        let edge = coastline(&mask, 5, 5);
        assert_eq!(edge.iter().map(|v| *v as usize).sum::<usize>(), 8);
        assert_eq!(edge[2 * 5 + 2], 0);
    }

    #[test]
    fn coastline_rejects_a_mask_of_another_size() {
        assert!(coastline(&vec![0u8; 4], 3, 3).is_empty());
        assert!(try_coastline(&vec![0u8; 4], 3, 3).is_err());
    }

    #[test]
    fn a_horizontal_border_is_a_row_of_cells() {
        let cells = border_cells(&border(&[vec![(5.0, 0.0), (-5.0, 0.0)]]), &border_view());
        let got: std::collections::HashSet<(usize, usize)> = cells.keys().copied().collect();
        let expected: std::collections::HashSet<(usize, usize)> =
            [(1, 4), (1, 5), (1, 6)].into_iter().collect();
        assert_eq!(got, expected);
        assert!(cells.values().all(|v| *v == BORDER_HORIZONTAL));
    }

    #[test]
    fn a_vertical_border_is_a_column_of_cells() {
        let cells = border_cells(&border(&[vec![(0.0, -5.0), (0.0, 5.0)]]), &border_view());
        let got: std::collections::HashSet<(usize, usize)> = cells.keys().copied().collect();
        let expected: std::collections::HashSet<(usize, usize)> =
            [(1, 5), (2, 5)].into_iter().collect();
        assert_eq!(got, expected);
        assert!(cells.values().all(|v| *v == BORDER_VERTICAL));
    }

    #[test]
    fn a_border_is_clipped_to_the_view() {
        let vp = border_view();
        let cells = border_cells(&border(&[vec![(-30.0, 0.0), (30.0, 0.0)]]), &vp);
        let columns: std::collections::HashSet<usize> = cells.keys().map(|k| k.1).collect();
        assert_eq!(columns, (0..vp.width / 2).collect());
        assert!(cells.keys().all(|k| k.0 == 1));
    }

    #[test]
    fn borders_of_both_directions_cross() {
        let cells = border_cells(
            &border(&[vec![(5.0, 0.0), (-5.0, 0.0)], vec![(0.0, -5.0), (0.0, 5.0)]]),
            &border_view(),
        );
        assert_eq!(cells.get(&(1, 5)), Some(&BORDER_CROSS));
    }

    #[test]
    fn a_border_outside_the_view_is_not_drawn() {
        let cells = border_cells(&border(&[vec![(100.0, 0.0), (110.0, 0.0)]]), &border_view());
        assert!(cells.is_empty());
    }

    #[test]
    fn a_border_that_jumps_the_antimeridian_is_skipped() {
        let cells = border_cells(&border(&[vec![(-179.0, 0.0), (179.0, 0.0)]]), &border_view());
        assert!(cells.is_empty());
    }

    #[test]
    fn a_multi_line_border_is_drawn() {
        let cells = border_cells(
            &border(&[
                vec![(-5.0, -5.0), (-5.0, 5.0)],
                vec![(5.0, -5.0), (5.0, 5.0)],
            ]),
            &border_view(),
        );
        assert!(cells.contains_key(&(1, 4)) || cells.contains_key(&(2, 4)));
        assert!(cells.contains_key(&(1, 6)) || cells.contains_key(&(2, 6)));
    }

    #[test]
    fn border_cells_of_a_tiny_viewport_is_empty() {
        let vp = view(1, 2, 0.0, 0.0, 40.0, 20.0);
        assert!(border_cells(&border(&[vec![(5.0, 0.0), (-5.0, 0.0)]]), &vp).is_empty());
    }

    #[test]
    fn cache_roundtrip() {
        let dir = temp_dir("roundtrip");
        let first = load_land(&dir, &fixture(), WIDTH, HEIGHT).unwrap();
        let stamp = mtime_ns(&fixture()).unwrap();
        let cache_file = dir.join(format!("land_{}x{}_{}.bin", WIDTH, HEIGHT, stamp));
        assert!(cache_file.exists());
        let modified = fs::metadata(&cache_file).unwrap().modified().unwrap();
        let second = load_land(&dir, &fixture(), WIDTH, HEIGHT).unwrap();
        assert_eq!(second, first);
        assert_eq!(fs::metadata(&cache_file).unwrap().modified().unwrap(), modified);
        assert_eq!(fs::read(&cache_file).unwrap(), first);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cache_is_kept_per_resolution() {
        let dir = temp_dir("per-resolution");
        load_land(&dir, &fixture(), WIDTH, HEIGHT).unwrap();
        load_land(&dir, &fixture(), WIDTH * 2, HEIGHT * 2).unwrap();
        let stamp = mtime_ns(&fixture()).unwrap();
        assert!(dir.join(format!("land_{}x{}_{}.bin", WIDTH, HEIGHT, stamp)).exists());
        assert!(dir.join(format!("land_{}x{}_{}.bin", WIDTH * 2, HEIGHT * 2, stamp)).exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cache_file_is_created_in_a_missing_directory() {
        let base = temp_dir("missing");
        let dir = base.join("nested").join("cache");
        let mask = load_land(&dir, &fixture(), WIDTH, HEIGHT).unwrap();
        assert_eq!(mask.len(), WIDTH * HEIGHT);
        assert!(fs::read_dir(&dir).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("land_")
        }));
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_broken_cache_file_is_rasterized_again() {
        let dir = temp_dir("broken");
        let mask = load_land(&dir, &fixture(), WIDTH, HEIGHT).unwrap();
        let stamp = mtime_ns(&fixture()).unwrap();
        let cache_file = dir.join(format!("land_{}x{}_{}.bin", WIDTH, HEIGHT, stamp));
        fs::write(&cache_file, vec![2u8; WIDTH * HEIGHT]).unwrap();
        let again = load_land(&dir, &fixture(), WIDTH, HEIGHT).unwrap();
        assert_eq!(again, mask);
        assert!(fs::read(&cache_file).unwrap().iter().all(|b| *b <= 1));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stale_cache_files_are_removed() {
        let dir = temp_dir("stale");
        let mask = load_land(&dir, &fixture(), WIDTH, HEIGHT).unwrap();
        let stamp = mtime_ns(&fixture()).unwrap();
        let current = dir.join(format!("land_{}x{}_{}.bin", WIDTH, HEIGHT, stamp));
        let stale = dir.join(format!("land_{}x{}_1.bin", WIDTH, HEIGHT));
        let other = dir.join(format!("land_{}x{}_1.bin", WIDTH * 2, HEIGHT * 2));
        fs::write(&stale, vec![0u8; WIDTH * HEIGHT]).unwrap();
        fs::write(&other, vec![0u8; WIDTH * 2 * HEIGHT * 2]).unwrap();
        fs::remove_file(&current).unwrap();
        let again = load_land(&dir, &fixture(), WIDTH, HEIGHT).unwrap();
        assert_eq!(again, mask);
        assert!(!stale.exists());
        assert!(current.exists());
        assert!(other.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn land_fraction_with_real_asset() {
        let path = match real_land() {
            Some(path) => path,
            None => return,
        };
        let geojson = load_geojson(&path).unwrap();
        let width = 160;
        let height = 80;
        let mask = rasterize(&geojson, width, height, None).unwrap();
        let fraction = mask.iter().map(|v| *v as usize).sum::<usize>() as f64 / mask.len() as f64;
        assert!(
            (0.20..0.45).contains(&fraction),
            "land fraction is {}",
            fraction
        );
        assert_eq!(mask[index(20.0, 0.0, width, height)], 1);
        assert_eq!(mask[index(-150.0, 0.0, width, height)], 0);
    }

    #[test]
    fn the_caspian_is_the_only_hole_and_is_painted_as_land() {
        let path = match real_land() {
            Some(path) => path,
            None => return,
        };
        let geojson = load_geojson(&path).unwrap();
        let mut holes: Vec<Vec<Value>> = Vec::new();
        for feature in geojson["features"].as_array().unwrap() {
            let geometry = &feature["geometry"];
            let coordinates = match geometry["coordinates"].as_array() {
                Some(c) => c,
                None => continue,
            };
            let polygons: Vec<&Vec<Value>> = match geometry["type"].as_str() {
                Some("Polygon") => vec![coordinates],
                Some("MultiPolygon") => coordinates.iter().filter_map(Value::as_array).collect(),
                _ => continue,
            };
            for polygon in polygons {
                if polygon.len() > 1 {
                    holes.push(polygon[1].as_array().unwrap().clone());
                }
            }
        }
        assert_eq!(holes.len(), 1);
        let width = 400;
        let height = 240;
        let mask = rasterize(&geojson, width, height, None).unwrap();
        for point in &holes[0] {
            let array = point.as_array().unwrap();
            let lon = array[0].as_f64().unwrap();
            let lat = array[1].as_f64().unwrap();
            assert_eq!(mask[index(lon, lat, width, height)], 1);
        }
    }

    #[test]
    fn a_zoom_of_a_known_place_is_land() {
        let path = match real_land() {
            Some(path) => path,
            None => return,
        };
        let geojson = load_geojson(&path).unwrap();
        let vp = view(200, 100, 50.0, 10.0, 20.0, 10.0);
        let mask = rasterize(&geojson, 200, 100, Some(&vp)).unwrap();
        assert_eq!(mask[viewport_index(13.4, 52.5, &vp)], 1);
        assert_eq!(mask[viewport_index(13.0, 54.5, &vp)], 0);
    }

    #[test]
    fn load_land_rejects_a_bad_size() {
        let dir = temp_dir("bad-size");
        assert!(load_land(&dir, &fixture(), 0, HEIGHT).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
