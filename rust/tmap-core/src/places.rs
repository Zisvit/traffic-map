//! Countries and cities on the map, ported from `trafficmap/places.py`.
//!
//! Two optional Natural Earth datasets are read next to the land polygons:
//!
//! * `countries.geojson` -- the 110m countries, with the Russian name and
//!   the point a country label belongs to;
//! * `cities.geojson` -- the 50m populated places, with the Russian name,
//!   the population and whether the place is a capital.
//!
//! Both datasets give every place a *minimum zoom* at load time, so the
//! renderer only has to compare one number.  A major country is there from
//! x3, a village only from x12.
//!
//! The labels are laid out on the character grid of the map.  A label never
//! covers another label or a panel.  When the preferred place of a label is
//! taken, it steps aside by a row or two, and it is left out when there is
//! no room left.  A city also gets a dot on its place, so that its name is
//! not taken for a country name.

use std::path::Path;

use serde_json::Value;

use crate::{Label, Place, Viewport};

/// The zoom the first countries and cities appear at.
pub const COUNTRY_MIN_ZOOM: f64 = 3.0;
pub const CITY_MIN_ZOOM: f64 = 3.0;

/// The glyph of a city on the map.
pub const CITY_MARKER: &str = "•";

/// From this zoom on the cities are placed before the countries.
const CITY_FIRST_ZOOM: f64 = 6.0;

/// The zoom a country of a label rank appears at.  Natural Earth ranks the
/// countries by the room their name needs; the rank is the stable way to
/// keep the big names of the world from being crowded out by small ones.
const COUNTRY_MIN_ZOOM_BY_RANK: &[(i64, f64)] = &[
    (2, COUNTRY_MIN_ZOOM),
    (3, 3.5),
    (4, 4.5),
    (5, 6.0),
    (6, 7.5),
];

/// The population a city needs for a zoom, from the greatest one down.
const CITY_POPULATION_ZOOMS: &[(i64, f64)] = &[
    (5_000_000, CITY_MIN_ZOOM),
    (1_000_000, 4.0),
    (500_000, 9.0),
    (200_000, 14.0),
    (100_000, 18.0),
    (50_000, 26.0),
];

/// The zoom of a city that none of the population thresholds covers.
const CITY_LAST_ZOOM: f64 = 30.0;

/// How many cells of the map one label may take, on average.
const CELLS_PER_CITY: usize = 80;
const CELLS_PER_COUNTRY: usize = 200;

/// The shifts tried for a country label whose preferred place is taken.
const COUNTRY_OFFSETS: &[(i64, i64)] = &[
    (0, 0),
    (0, -3),
    (0, 3),
    (0, -6),
    (0, 6),
    (-1, 0),
    (1, 0),
    (-1, -4),
    (1, -4),
    (-1, 4),
    (1, 4),
    (-2, 0),
    (2, 0),
];

/// The shifts tried for the dot of a city whose place is taken.
const MARKER_OFFSETS: &[(i64, i64)] = &[(0, 0), (0, -1), (0, 1), (-1, 0), (1, 0)];

/// The character cells of the map that a label may not use.
struct Grid {
    cols: usize,
    rows: usize,
    cells: Vec<u8>,
}

impl Grid {
    fn new(cols: usize, rows: usize, blocked: &[(usize, usize)]) -> Self {
        let mut cells = vec![0u8; cols.saturating_mul(rows)];
        for &(line, column) in blocked {
            if line < rows && column < cols {
                cells[line * cols + column] = 1;
            }
        }
        Self { cols, rows, cells }
    }

    /// Tell whether a run of cells is inside the map and untouched.
    fn free(&self, line: i64, column: i64, width: i64) -> bool {
        if line < 0 || line >= self.rows as i64 {
            return false;
        }
        if column < 0 || width < 1 || column + width > self.cols as i64 {
            return false;
        }
        let base = line as usize * self.cols + column as usize;
        !self.cells[base..base + width as usize].iter().any(|&v| v != 0)
    }

    /// Mark a run of cells, and the gap around it, as taken.
    fn take(&mut self, line: i64, column: i64, width: i64, padding: i64) {
        if line < 0 || line >= self.rows as i64 {
            return;
        }
        let base = line as usize * self.cols;
        let mut offset = -padding;
        while offset < width + padding {
            let x = column + offset;
            if x >= 0 && x < self.cols as i64 {
                self.cells[base + x as usize] = 1;
            }
            offset += 1;
        }
    }
}

/// A place of the view, with its point on the dot grid.
struct Candidate {
    place: Place,
    x: i64,
    y: i64,
}

/// Read a GeoJSON document from a file (the equivalent of
/// `worldmap.load_geojson`).
fn load_geojson(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|exc| format!("cannot read {}: {exc}", path.display()))?;
    serde_json::from_str(&text)
        .map_err(|exc| format!("invalid GeoJSON in {}: {exc}", path.display()))
}

/// Return the features of a GeoJSON document that are objects.
fn features(document: &Value) -> Vec<&Value> {
    match document.get("features") {
        Some(Value::Array(items)) => items.iter().filter(|v| v.is_object()).collect(),
        _ => Vec::new(),
    }
}

/// Return the Russian name of a feature, or its English name.
fn name_of(properties: &Value) -> String {
    for key in ["NAME_RU", "NAME", "NAME_EN"] {
        if let Some(Value::String(s)) = properties.get(key) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    String::new()
}

/// Return a finite number from a GeoJSON property (`float()` in Python).
fn number(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    let number = match value {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        Value::Bool(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        _ => return None,
    };
    number.is_finite().then_some(number)
}

/// Return an integer from a GeoJSON property (`int()` in Python).
fn integer(value: Option<&Value>, default: i64) -> i64 {
    let Some(value) = value else {
        return default;
    };
    match value {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i
            } else if let Some(f) = n.as_f64() {
                f.trunc() as i64
            } else {
                default
            }
        }
        Value::String(s) => s.trim().parse::<i64>().unwrap_or(default),
        Value::Bool(b) => {
            if *b {
                1
            } else {
                0
            }
        }
        _ => default,
    }
}

/// Python's `bool()` of a JSON value.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// The zoom a country of a label rank appears at.
fn country_min_zoom(rank: i64) -> f64 {
    if rank <= 2 {
        return COUNTRY_MIN_ZOOM;
    }
    COUNTRY_MIN_ZOOM_BY_RANK
        .iter()
        .find(|(r, _)| *r == rank)
        .map(|(_, z)| *z)
        .unwrap_or(9.0)
}

/// The zoom a city appears at.
fn city_min_zoom(population: i64, capital: bool, world_city: bool) -> f64 {
    if world_city || population >= 5_000_000 {
        return CITY_MIN_ZOOM;
    }
    if capital || population >= 1_000_000 {
        return 4.0;
    }
    for &(threshold, zoom) in CITY_POPULATION_ZOOMS {
        if population >= threshold {
            return zoom;
        }
    }
    CITY_LAST_ZOOM
}

/// Read the countries of a Natural Earth GeoJSON file.
pub fn load_countries(path: &Path) -> Result<Vec<Place>, String> {
    let document = load_geojson(path)?;
    let mut places = Vec::new();
    for feature in features(&document) {
        let Some(properties) = feature.get("properties").filter(|v| v.is_object()) else {
            continue;
        };
        let name = name_of(properties);
        let lat = number(properties.get("LABEL_Y"));
        let lon = number(properties.get("LABEL_X"));
        if name.is_empty() || lat.is_none() || lon.is_none() {
            continue;
        }
        let rank = integer(properties.get("LABELRANK"), 7);
        places.push(Place {
            name,
            lat: lat.unwrap(),
            lon: lon.unwrap(),
            min_zoom: country_min_zoom(rank),
            population: 0,
            capital: false,
            rank: rank.max(0) as u32,
            kind: "country".to_owned(),
        });
    }
    Ok(places)
}

/// Read the populated places of a Natural Earth GeoJSON file.
pub fn load_cities(path: &Path) -> Result<Vec<Place>, String> {
    let document = load_geojson(path)?;
    let mut places = Vec::new();
    for feature in features(&document) {
        let Some(properties) = feature.get("properties").filter(|v| v.is_object()) else {
            continue;
        };
        let name = name_of(properties);
        let lat = number(properties.get("LATITUDE"));
        let lon = number(properties.get("LONGITUDE"));
        if name.is_empty() || lat.is_none() || lon.is_none() {
            continue;
        }
        let population = integer(properties.get("POP_MAX"), 0);
        let capital = truthy(properties.get("ADM0CAP"));
        let world_city = truthy(properties.get("WORLDCITY"));
        places.push(Place {
            name,
            lat: lat.unwrap(),
            lon: lon.unwrap(),
            min_zoom: city_min_zoom(population, capital, world_city),
            population: population.max(0) as u64,
            capital,
            rank: 99,
            kind: "city".to_owned(),
        });
    }
    Ok(places)
}

/// Project a geographic point to dot-grid indices, ported from
/// `projection.project`.  `None` means "the point is outside the viewport".
fn project(lat: f64, lon: f64, vp: &Viewport) -> Option<(i64, i64)> {
    if !lat.is_finite() || !lon.is_finite() {
        return None;
    }
    if vp.width == 0 || vp.height == 0 || vp.lon_span <= 0.0 || vp.lat_span <= 0.0 {
        return None;
    }
    let dlon = (lon - vp.center_lon + 180.0).rem_euclid(360.0) - 180.0;
    if dlon.abs() > vp.lon_span / 2.0 {
        return None;
    }
    if (lat - vp.center_lat).abs() > vp.lat_span / 2.0 {
        return None;
    }
    let x = ((dlon + vp.lon_span / 2.0) / vp.lon_span * (vp.width as f64 - 1.0) + 0.5)
        as i64;
    let y = ((vp.lat_span / 2.0 - (lat - vp.center_lat)) / vp.lat_span
        * (vp.height as f64 - 1.0)
        + 0.5) as i64;
    Some((
        x.clamp(0, vp.width as i64 - 1),
        y.clamp(0, vp.height as i64 - 1),
    ))
}

/// Return the places of the view that the zoom is close enough for.
fn visible(places: &[Place], vp: &Viewport, zoom: f64) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for place in places {
        if zoom < place.min_zoom {
            continue;
        }
        let Some((x, y)) = project(place.lat, place.lon, vp) else {
            continue;
        };
        candidates.push(Candidate {
            place: place.clone(),
            x,
            y,
        });
    }
    candidates
}

/// Bring a run of text inside the map.
fn fit(grid: &Grid, line: i64, column: i64, width: i64) -> Option<(i64, i64)> {
    if line < 0 || line >= grid.rows as i64 || width > grid.cols as i64 {
        return None;
    }
    let max_column = grid.cols as i64 - width;
    Some((line, column.clamp(0, max_column)))
}

/// Place a country name near its label point.
fn place_country(grid: &mut Grid, candidate: &Candidate, labels: &mut Vec<Label>) -> bool {
    let name = &candidate.place.name;
    let width = name.chars().count() as i64;
    if width < 1 || width > grid.cols as i64 - 2 {
        return false;
    }
    let line = candidate.y / 4;
    let column = candidate.x / 2 - width / 2;
    for &(down, right) in COUNTRY_OFFSETS {
        let Some((fit_line, fit_column)) = fit(grid, line + down, column + right, width)
        else {
            continue;
        };
        if !grid.free(fit_line, fit_column, width) {
            continue;
        }
        grid.take(fit_line, fit_column, width, 1);
        labels.push(Label {
            line: fit_line as usize,
            column: fit_column as usize,
            text: name.clone(),
            kind: "country".to_owned(),
            marker: false,
        });
        return true;
    }
    false
}

/// Return a free cell for the dot of a city.
fn marker_position(grid: &Grid, line: i64, column: i64) -> Option<(i64, i64)> {
    for &(down, right) in MARKER_OFFSETS {
        let candidate_line = line + down;
        let candidate_column = column + right;
        if grid.free(candidate_line, candidate_column, 1) {
            return Some((candidate_line, candidate_column));
        }
    }
    None
}

/// Return a free place for the name of a city, around its dot.
fn city_text_position(
    grid: &Grid,
    name: &str,
    line: i64,
    column: i64,
) -> Option<(i64, i64)> {
    let width = name.chars().count() as i64;
    let middle = width / 2;
    let candidates = [
        (line, column + 2),
        (line, column - width - 2),
        (line - 1, column - middle),
        (line + 1, column - middle),
        (line - 2, column - middle),
        (line + 2, column - middle),
        (line - 1, column + 2),
        (line + 1, column + 2),
    ];
    for (candidate_line, candidate_column) in candidates {
        let Some((fit_line, fit_column)) = fit(grid, candidate_line, candidate_column, width)
        else {
            continue;
        };
        if fit_line == line && fit_column <= column && column < fit_column + width {
            continue;
        }
        if grid.free(fit_line, fit_column, width) {
            return Some((fit_line, fit_column));
        }
    }
    None
}

/// Place the dot and the name of a city.
fn place_city(grid: &mut Grid, candidate: &Candidate, labels: &mut Vec<Label>) -> bool {
    let name = &candidate.place.name;
    let width = name.chars().count() as i64;
    if width < 1 || width > grid.cols as i64 - 4 {
        return false;
    }
    let line = candidate.y / 4;
    let column = candidate.x / 2;
    let Some((marker_line, marker_column)) = marker_position(grid, line, column) else {
        return false;
    };
    let Some((text_line, text_column)) =
        city_text_position(grid, name, marker_line, marker_column)
    else {
        return false;
    };
    grid.take(marker_line, marker_column, 1, 0);
    grid.take(text_line, text_column, width, 1);
    labels.push(Label {
        line: marker_line as usize,
        column: marker_column as usize,
        text: CITY_MARKER.to_owned(),
        kind: "city".to_owned(),
        marker: true,
    });
    labels.push(Label {
        line: text_line as usize,
        column: text_column as usize,
        text: name.clone(),
        kind: "city".to_owned(),
        marker: false,
    });
    true
}

/// Place the country names of the view, most important first.
fn place_countries(grid: &mut Grid, candidates: &[Candidate], labels: &mut Vec<Label>) {
    let limit = std::cmp::max(4, grid.cols.saturating_mul(grid.rows) / CELLS_PER_COUNTRY);
    let mut placed = 0;
    for candidate in candidates {
        if placed >= limit {
            break;
        }
        if place_country(grid, candidate, labels) {
            placed += 1;
        }
    }
}

/// Place the city dots and names of the view, biggest first.
fn place_cities(grid: &mut Grid, candidates: &[Candidate], labels: &mut Vec<Label>) {
    let limit = std::cmp::max(6, grid.cols.saturating_mul(grid.rows) / CELLS_PER_CITY);
    let mut placed = 0;
    for candidate in candidates {
        if placed >= limit {
            break;
        }
        if place_city(grid, candidate, labels) {
            placed += 1;
        }
    }
}

/// Place the names of the countries and the cities on the map.
///
/// The countries and the cities of the view are ordered by importance; a
/// label that does not fit next to a more important one steps aside or is
/// left out.  The result never has two labels on one cell.
pub fn layout_labels(
    countries: &[Place],
    cities: &[Place],
    vp: &Viewport,
    zoom: f64,
    cols: usize,
    rows: usize,
    blocked: &[(usize, usize)],
) -> Vec<Label> {
    if cols < 4 || rows < 1 || zoom < COUNTRY_MIN_ZOOM.min(CITY_MIN_ZOOM) {
        return Vec::new();
    }
    let mut grid = Grid::new(cols, rows, blocked);
    let mut labels = Vec::new();
    let mut country_items = visible(countries, vp, zoom);
    let mut city_items = visible(cities, vp, zoom);

    country_items.sort_by(|a, b| {
        a.place
            .rank
            .cmp(&b.place.rank)
            .then_with(|| a.place.name.cmp(&b.place.name))
    });
    city_items.sort_by(|a, b| {
        b.place
            .population
            .cmp(&a.place.population)
            .then_with(|| b.place.capital.cmp(&a.place.capital))
            .then_with(|| a.place.name.cmp(&b.place.name))
    });

    if zoom < CITY_FIRST_ZOOM {
        place_countries(&mut grid, &country_items, &mut labels);
        place_cities(&mut grid, &city_items, &mut labels);
    } else {
        place_cities(&mut grid, &city_items, &mut labels);
        place_countries(&mut grid, &country_items, &mut labels);
    }
    labels
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    const TOL: f64 = 1e-9;

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() <= TOL,
            "expected {expected}, got {actual}"
        );
    }

    /// A viewport of a zoomed map (the one from `tests/test_places.py`).
    fn viewport() -> Viewport {
        Viewport {
            width: 160,
            height: 80,
            center_lat: 50.0,
            center_lon: 10.0,
            lon_span: 120.0,
            lat_span: 60.0,
        }
    }

    fn country(name: &str, lat: f64, lon: f64, min_zoom: f64, rank: u32) -> Place {
        Place {
            name: name.to_owned(),
            lat,
            lon,
            min_zoom,
            population: 0,
            capital: false,
            rank,
            kind: "country".to_owned(),
        }
    }

    fn city(name: &str, lat: f64, lon: f64, min_zoom: f64, population: u64) -> Place {
        Place {
            name: name.to_owned(),
            lat,
            lon,
            min_zoom,
            population,
            capital: false,
            rank: 99,
            kind: "city".to_owned(),
        }
    }

    /// Write a FeatureCollection with one point feature per property set.
    fn write_geojson(file_name: &str, properties: &[&str]) -> PathBuf {
        let features = properties
            .iter()
            .map(|props| {
                format!(
                    "{{\"type\":\"Feature\",\"properties\":{props},\
                     \"geometry\":{{\"type\":\"Point\",\"coordinates\":[0.0,0.0]}}}}"
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let document = format!("{{\"type\":\"FeatureCollection\",\"features\":[{features}]}}");
        let path = std::env::temp_dir().join(file_name);
        std::fs::write(&path, document).unwrap();
        path
    }

    #[test]
    fn countries_take_the_russian_name_and_the_label_point() {
        let path = write_geojson(
            "tmap_places_countries_names.geojson",
            &[
                r#"{"NAME":"Germany","NAME_RU":"Германия","LABEL_X":10.0,"LABEL_Y":51.0,"LABELRANK":2}"#,
                r#"{"NAME":"Nowhere","LABEL_X":1.0,"LABEL_Y":2.0,"LABELRANK":6}"#,
            ],
        );

        let countries = load_countries(&path).unwrap();

        assert_eq!(
            countries.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["Германия", "Nowhere"]
        );
        let germany = &countries[0];
        assert_close(germany.lat, 51.0);
        assert_close(germany.lon, 10.0);
        assert_close(germany.min_zoom, COUNTRY_MIN_ZOOM);
        assert_eq!(germany.kind, "country");
    }

    #[test]
    fn a_country_without_a_point_is_left_out() {
        let path = write_geojson(
            "tmap_places_country_no_point.geojson",
            &[r#"{"NAME":"Nowhere","LABEL_X":null,"LABEL_Y":10.0}"#],
        );
        assert!(load_countries(&path).unwrap().is_empty());
    }

    #[test]
    fn a_country_labelrank_sets_its_zoom() {
        let path = write_geojson(
            "tmap_places_country_ranks.geojson",
            &[
                r#"{"NAME":"A","NAME_RU":"А","LABEL_X":1.0,"LABEL_Y":1.0,"LABELRANK":2}"#,
                r#"{"NAME":"B","NAME_RU":"Б","LABEL_X":2.0,"LABEL_Y":2.0,"LABELRANK":4}"#,
                r#"{"NAME":"C","NAME_RU":"В","LABEL_X":3.0,"LABEL_Y":3.0,"LABELRANK":6}"#,
                r#"{"NAME":"D","NAME_RU":"Г","LABEL_X":4.0,"LABEL_Y":4.0,"LABELRANK":7}"#,
            ],
        );

        let zooms = load_countries(&path)
            .unwrap()
            .iter()
            .map(|p| p.min_zoom)
            .collect::<Vec<_>>();

        assert_eq!(zooms.len(), 4);
        for (actual, expected) in zooms.iter().zip([3.0, 4.5, 7.5, 9.0]) {
            assert_close(*actual, expected);
        }
    }

    #[test]
    fn a_city_zoom_follows_its_size_and_status() {
        let path = write_geojson(
            "tmap_places_city_zooms.geojson",
            &[
                r#"{"NAME":"World","LATITUDE":1.0,"LONGITUDE":1.0,"POP_MAX":10,"WORLDCITY":1}"#,
                r#"{"NAME":"Big","LATITUDE":2.0,"LONGITUDE":2.0,"POP_MAX":5000000}"#,
                r#"{"NAME":"Capital","LATITUDE":3.0,"LONGITUDE":3.0,"POP_MAX":50000,"ADM0CAP":1}"#,
                r#"{"NAME":"Million","LATITUDE":4.0,"LONGITUDE":4.0,"POP_MAX":1000000}"#,
                r#"{"NAME":"Half","LATITUDE":5.0,"LONGITUDE":5.0,"POP_MAX":500000}"#,
                r#"{"NAME":"Town","LATITUDE":6.0,"LONGITUDE":6.0,"POP_MAX":200000}"#,
                r#"{"NAME":"Village","LATITUDE":7.0,"LONGITUDE":7.0,"POP_MAX":100000}"#,
                r#"{"NAME":"Hamlet","LATITUDE":8.0,"LONGITUDE":8.0,"POP_MAX":50000}"#,
            ],
        );

        let cities = load_cities(&path).unwrap();

        let zooms = cities.iter().map(|p| p.min_zoom).collect::<Vec<_>>();
        for (actual, expected) in zooms
            .iter()
            .zip([CITY_MIN_ZOOM, CITY_MIN_ZOOM, 4.0, 4.0, 9.0, 14.0, 18.0, 26.0])
        {
            assert_close(*actual, expected);
        }
        assert!(cities[2].capital);
        assert_eq!(cities[0].population, 10);
        assert_eq!(cities[0].kind, "city");
    }

    #[test]
    fn a_city_without_a_point_is_left_out() {
        let path = write_geojson(
            "tmap_places_city_no_point.geojson",
            &[r#"{"NAME":"Nowhere","LATITUDE":null,"LONGITUDE":10.0}"#],
        );
        assert!(load_cities(&path).unwrap().is_empty());
    }

    #[test]
    fn the_labels_start_at_zoom_three() {
        let countries = [country("Германия", 51.0, 10.0, COUNTRY_MIN_ZOOM, 99)];
        let cities = [city("Берлин", 52.5, 13.4, CITY_MIN_ZOOM, 3_000_000)];

        assert!(layout_labels(&countries, &cities, &viewport(), 2.9, 80, 21, &[]).is_empty());
        let labels = layout_labels(&countries, &cities, &viewport(), 3.0, 80, 21, &[]);
        let texts = labels.iter().map(|l| l.text.as_str()).collect::<Vec<_>>();
        assert!(texts.contains(&"Германия"));
        assert!(texts.contains(&"Берлин"));
        assert!(texts.contains(&CITY_MARKER));
    }

    #[test]
    fn the_labels_of_places_outside_the_view_are_left_out() {
        let countries = [country("Германия", 51.0, 10.0, COUNTRY_MIN_ZOOM, 99)];
        let far = [city("Сидней", -33.9, 151.2, CITY_MIN_ZOOM, 5_000_000)];

        let labels = layout_labels(&countries, &far, &viewport(), 3.0, 80, 21, &[]);

        assert_eq!(
            labels.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
            ["Германия"]
        );
    }

    #[test]
    fn labels_do_not_overlap_each_other() {
        let countries = [
            country("Германия", 51.0, 10.0, COUNTRY_MIN_ZOOM, 2),
            country("Франция", 46.7, 2.6, COUNTRY_MIN_ZOOM, 2),
        ];
        let cities = [
            {
                let mut p = city("Берлин", 52.5, 13.4, CITY_MIN_ZOOM, 3_000_000);
                p.capital = true;
                p
            },
            city("Гамбург", 53.5, 10.0, CITY_MIN_ZOOM, 1_800_000),
            city("Мюнхен", 48.1, 11.6, CITY_MIN_ZOOM, 1_500_000),
        ];

        let labels = layout_labels(&countries, &cities, &viewport(), 6.0, 80, 21, &[]);

        let mut taken: Vec<(usize, usize)> = Vec::new();
        for label in &labels {
            let cells = (0..label.text.chars().count())
                .map(|offset| (label.line, label.column + offset))
                .collect::<Vec<_>>();
            for cell in &cells {
                assert!(!taken.contains(cell), "{:?} overlaps another label", label.text);
            }
            taken.extend(cells);
        }
    }

    #[test]
    fn a_country_label_steps_aside_when_its_place_is_taken() {
        let first = country("Германия", 51.0, 10.0, COUNTRY_MIN_ZOOM, 2);
        let second = country("Франция", 51.0, 10.0, COUNTRY_MIN_ZOOM, 2);

        let labels = layout_labels(&[first, second], &[], &viewport(), 3.0, 40, 11, &[]);

        assert_eq!(labels.len(), 2);
        assert_ne!((labels[0].line, labels[0].column), (labels[1].line, labels[1].column));
    }

    #[test]
    fn a_label_stays_out_of_the_blocked_cells() {
        let country = country("Германия", 51.0, 10.0, COUNTRY_MIN_ZOOM, 2);
        let city = city("Берлин", 52.5, 13.4, CITY_MIN_ZOOM, 3_000_000);
        let blocked = (0..21)
            .flat_map(|line| (0..30).map(move |column| (line, column)))
            .collect::<Vec<_>>();

        let labels = layout_labels(&[country], &[city], &viewport(), 3.0, 80, 21, &blocked);

        for label in &labels {
            for offset in 0..label.text.chars().count() {
                assert!(!blocked.contains(&(label.line, label.column + offset)));
            }
        }
    }

    #[test]
    fn a_city_gets_a_dot_next_to_its_name() {
        let city = city("Берлин", 52.5, 13.4, CITY_MIN_ZOOM, 3_000_000);

        let labels = layout_labels(&[], &[city], &viewport(), 3.0, 80, 21, &[]);

        let marker = labels.iter().find(|l| l.marker).unwrap();
        let text = labels.iter().find(|l| l.text == "Берлин").unwrap();
        assert_eq!(marker.text, CITY_MARKER);
        assert_eq!(marker.kind, "city");
        assert!(marker.line.abs_diff(text.line) <= 2);
        assert!(marker.column.abs_diff(text.column) <= text.text.chars().count() + 2);
    }

    #[test]
    fn a_label_that_cannot_fit_is_left_out() {
        let country = country(
            "Очень длинное название страны",
            51.0,
            10.0,
            COUNTRY_MIN_ZOOM,
            99,
        );
        assert!(layout_labels(&[country], &[], &viewport(), 3.0, 10, 21, &[]).is_empty());
    }

    #[test]
    fn a_non_geojson_document_gives_no_places() {
        let path = std::env::temp_dir().join("tmap_places_not_geojson.json");
        std::fs::write(&path, r#"{"hello":"world"}"#).unwrap();
        assert!(load_countries(&path).unwrap().is_empty());
        assert!(load_cities(&path).unwrap().is_empty());
    }

    #[test]
    fn a_missing_file_is_an_error() {
        let path = std::env::temp_dir().join("tmap_places_does_not_exist.geojson");
        let _ = std::fs::remove_file(&path);
        assert!(load_countries(&path).is_err());
        assert!(load_cities(&path).is_err());
    }

    #[test]
    fn project_wraps_around_the_antimeridian_and_rejects_outside_points() {
        let vp = Viewport {
            width: 160,
            height: 80,
            center_lat: 0.0,
            center_lon: 179.0,
            lon_span: 4.0,
            lat_span: 10.0,
        };
        assert!(project(0.0, -179.0, &vp).is_some());
        assert!(project(0.0, 100.0, &vp).is_none());
        assert!(project(20.0, 179.0, &vp).is_none());
    }
}
