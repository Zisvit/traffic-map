//! Equirectangular projection and great-circle geometry for the TUI map.
//!
//! Ported from `src/trafficmap/projection.py`.  The mapping between
//! geographic coordinates and dot-grid indices lives here, together with
//! the slerp helper used to draw flight paths.  All argument validation is
//! reported through `Result`/`Option` rather than panics.

use crate::Viewport;

/// Angular tolerance for "the two points coincide", in radians.
const EPS: f64 = 1e-9;
/// Norm of the sum of two unit vectors below which they count as antipodal.
const ANTIPODAL_EPS: f64 = 1e-6;
/// Z component above which a point is treated as parallel to the pole axis.
const PARALLEL_EPS: f64 = 0.999;

fn check_viewport(vp: &Viewport) -> Result<(), String> {
    if vp.width < 1 || vp.height < 1 {
        return Err(format!(
            "viewport must have a positive size, got {}x{}",
            vp.width, vp.height
        ));
    }
    if vp.lon_span <= 0.0 || vp.lat_span <= 0.0 {
        return Err(format!(
            "viewport spans must be positive, got lon_span={}, lat_span={}",
            vp.lon_span, vp.lat_span
        ));
    }
    Ok(())
}

fn check_finite(lat: f64, lon: f64) -> Result<(), String> {
    if !lat.is_finite() || !lon.is_finite() {
        return Err(format!(
            "coordinates must be finite, got lat={:?}, lon={:?}",
            lat, lon
        ));
    }
    Ok(())
}

/// Fallible version of [`project`], preserving Python's error reporting.
///
/// `Ok(None)` means "the point is outside the viewport"; `Err` reports an
/// invalid coordinate or viewport.
pub fn try_project(lat: f64, lon: f64, vp: &Viewport) -> Result<Option<(usize, usize)>, String> {
    check_finite(lat, lon)?;
    check_viewport(vp)?;
    // Python's `%` always returns a value with the sign of the divisor;
    // `rem_euclid` is the equivalent for f64.
    let dlon = (lon - vp.center_lon + 180.0).rem_euclid(360.0) - 180.0;
    if dlon.abs() > vp.lon_span / 2.0 {
        return Ok(None);
    }
    if (lat - vp.center_lat).abs() > vp.lat_span / 2.0 {
        return Ok(None);
    }
    let x = ((dlon + vp.lon_span / 2.0) / vp.lon_span * (vp.width - 1) as f64 + 0.5) as i64;
    let y = ((vp.lat_span / 2.0 - (lat - vp.center_lat)) / vp.lat_span
        * (vp.height - 1) as f64
        + 0.5) as i64;
    let x = x.clamp(0, vp.width as i64 - 1) as usize;
    let y = y.clamp(0, vp.height as i64 - 1) as usize;
    Ok(Some((x, y)))
}

/// Project a geographic point to dot-grid indices.
///
/// Returns `None` when the point is outside the viewport *or* when the
/// inputs are invalid (non-finite coordinates or a degenerate viewport).
/// Use [`try_project`] to distinguish those two cases.
pub fn project(lat: f64, lon: f64, vp: &Viewport) -> Option<(usize, usize)> {
    try_project(lat, lon, vp).ok().flatten()
}

/// Fallible version of [`unproject`], preserving Python's error reporting.
pub fn try_unproject(x: usize, y: usize, vp: &Viewport) -> Result<(f64, f64), String> {
    check_viewport(vp)?;
    if vp.width < 2 || vp.height < 2 {
        return Err(format!(
            "viewport must be at least 2x2 cells, got {}x{}",
            vp.width, vp.height
        ));
    }
    let lon = vp.center_lon + (x as f64 / (vp.width - 1) as f64 - 0.5) * vp.lon_span;
    let lat = vp.center_lat + (0.5 - y as f64 / (vp.height - 1) as f64) * vp.lat_span;
    Ok((lat, lon))
}

/// Convert dot-grid indices back to a geographic point `(lat, lon)`.
///
/// This is the exact inverse of the unclamped mapping used by [`project`].
/// Invalid viewports yield `(NaN, NaN)`; use [`try_unproject`] to obtain the
/// error instead.
pub fn unproject(x: usize, y: usize, vp: &Viewport) -> (f64, f64) {
    try_unproject(x, y, vp).unwrap_or((f64::NAN, f64::NAN))
}

fn to_xyz(lat: f64, lon: f64) -> (f64, f64, f64) {
    let lat_rad = lat.to_radians();
    let lon_rad = lon.to_radians();
    let cos_lat = lat_rad.cos();
    (cos_lat * lon_rad.cos(), cos_lat * lon_rad.sin(), lat_rad.sin())
}

fn to_geo(x: f64, y: f64, z: f64) -> (f64, f64) {
    let lat = z.clamp(-1.0, 1.0).asin().to_degrees();
    let lon = y.atan2(x).to_degrees();
    (lat, lon)
}

fn cross(a: (f64, f64, f64), b: (f64, f64, f64)) -> (f64, f64, f64) {
    (
        a.1 * b.2 - a.2 * b.1,
        a.2 * b.0 - a.0 * b.2,
        a.0 * b.1 - a.1 * b.0,
    )
}

fn normalize(v: (f64, f64, f64)) -> Result<(f64, f64, f64), String> {
    let length = (v.0 * v.0 + v.1 * v.1 + v.2 * v.2).sqrt();
    if length == 0.0 {
        return Err("cannot normalize a zero-length vector".to_owned());
    }
    Ok((v.0 / length, v.1 / length, v.2 / length))
}

fn orthogonal_axis(v: (f64, f64, f64)) -> Result<(f64, f64, f64), String> {
    let up = if v.2.abs() > PARALLEL_EPS {
        (1.0, 0.0, 0.0)
    } else {
        (0.0, 0.0, 1.0)
    };
    normalize(cross(v, up))
}

fn antipodal_path(v: (f64, f64, f64), n: usize) -> Result<Vec<(f64, f64)>, String> {
    let axis = orthogonal_axis(v)?;
    let mut points = Vec::with_capacity(n);
    for i in 0..n {
        let angle = std::f64::consts::PI * (i as f64 / (n - 1) as f64);
        let cos_a = angle.cos();
        let sin_a = angle.sin();
        points.push(to_geo(
            v.0 * cos_a + axis.0 * sin_a,
            v.1 * cos_a + axis.1 * sin_a,
            v.2 * cos_a + axis.2 * sin_a,
        ));
    }
    Ok(points)
}

/// Sample the great circle connecting two `(lat, lon)` points, in degrees.
///
/// Coincident points degenerate to a straight line in lat/lon space (taking
/// the short way round); antipodal points use an auxiliary orthogonal axis
/// because no unique great circle exists.
pub fn great_circle(
    a: (f64, f64),
    b: (f64, f64),
    n: usize,
) -> Result<Vec<(f64, f64)>, String> {
    if n < 2 {
        return Err(format!("n must be at least 2, got {}", n));
    }
    let (lat_a, lon_a) = a;
    let (lat_b, lon_b) = b;
    check_finite(lat_a, lon_a)?;
    check_finite(lat_b, lon_b)?;
    let va = to_xyz(lat_a, lon_a);
    let vb = to_xyz(lat_b, lon_b);

    let dot = (va.0 * vb.0 + va.1 * vb.1 + va.2 * vb.2).clamp(-1.0, 1.0);
    let omega = dot.acos();
    // The chord is a numerically stabler measure of "same point" than
    // acos(dot), which loses precision near 1.0.
    let chord = ((va.0 - vb.0).powi(2) + (va.1 - vb.1).powi(2) + (va.2 - vb.2).powi(2)).sqrt();
    if omega < EPS || chord < EPS {
        let dlon = (lon_b - lon_a + 180.0).rem_euclid(360.0) - 180.0;
        let mut points = Vec::with_capacity(n);
        for i in 0..n {
            let t = i as f64 / (n - 1) as f64;
            points.push((lat_a + (lat_b - lat_a) * t, lon_a + dlon * t));
        }
        return Ok(points);
    }

    let sin_omega = omega.sin();
    // Near opposition acos loses precision; the norm of the vector sum is
    // ~0 exactly at opposition and ~2*cos(omega/2) elsewhere.
    let sum_norm = ((va.0 + vb.0).powi(2) + (va.1 + vb.1).powi(2) + (va.2 + vb.2).powi(2)).sqrt();
    if sin_omega.abs() < EPS || sum_norm < ANTIPODAL_EPS {
        return antipodal_path(va, n);
    }

    let mut points = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f64 / (n - 1) as f64;
        let f = ((1.0 - t) * omega).sin() / sin_omega;
        let g = (t * omega).sin() / sin_omega;
        points.push(to_geo(
            f * va.0 + g * vb.0,
            f * va.1 + g * vb.1,
            f * va.2 + g * vb.2,
        ));
    }
    Ok(points)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vp(w: usize, h: usize, clat: f64, clon: f64, lspan: f64, aspan: f64) -> Viewport {
        Viewport {
            width: w,
            height: h,
            center_lat: clat,
            center_lon: clon,
            lon_span: lspan,
            lat_span: aspan,
        }
    }

    fn world() -> Viewport {
        vp(360, 180, 0.0, 0.0, 360.0, 180.0)
    }

    /// Central angle (haversine) between two lat/lon points, in radians.
    fn central_angle(p: (f64, f64), q: (f64, f64)) -> f64 {
        let lat1 = p.0.to_radians();
        let lon1 = p.1.to_radians();
        let lat2 = q.0.to_radians();
        let lon2 = q.1.to_radians();
        let hav = ((lat2 - lat1) / 2.0).sin().powi(2)
            + lat1.cos() * lat2.cos() * ((lon2 - lon1) / 2.0).sin().powi(2);
        2.0 * hav.min(1.0).sqrt().asin()
    }

    fn dot(a: (f64, f64), b: (f64, f64)) -> f64 {
        central_angle(a, b).cos()
    }

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    const ANTIPODAL_PAIRS: [((f64, f64), (f64, f64)); 6] = [
        ((0.0, 0.0), (0.0, 180.0)),
        ((80.0, 0.0), (-80.0, 180.0)),
        ((35.0, 17.0), (-35.0, -163.0)),
        ((-62.5, 133.75), (62.5, -46.25)),
        ((45.5, -73.25), (-45.5, 106.75)),
        ((70.0, 20.0), (-70.0, -160.0)),
    ];

    #[test]
    fn center_maps_to_center() {
        assert_eq!(project(0.0, 0.0, &world()), Some((180, 90)));
    }

    #[test]
    fn outside_viewport_is_none() {
        let v = vp(360, 180, 0.0, 0.0, 90.0, 45.0);
        assert_eq!(project(0.0, 120.0, &v), None);
    }

    #[test]
    fn great_circle_endpoints() {
        let pts = great_circle((55.75, 37.61), (40.71, -74.0), 32).unwrap();
        assert_eq!(pts.len(), 32);
        assert!(close(pts[0].0, 55.75, 1e-9));
        assert!(close(pts[0].1, 37.61, 1e-9));
        assert!(close(pts[31].0, 40.71, 1e-9));
        assert!(close(pts[31].1, -74.0, 1e-9));
        let mid = pts[16];
        assert!(mid.0 > 55.0 && mid.0 < 70.0);
        assert!(mid.1 > -40.0 && mid.1 < -20.0);
    }

    #[test]
    fn antipodal_pairs_cover_the_imprecise_dot_product() {
        let dots: Vec<f64> = ANTIPODAL_PAIRS.iter().map(|(a, b)| dot(*a, *b)).collect();
        assert!(dots.iter().any(|d| *d > -1.0));
    }

    #[test]
    fn antipodal_path_is_half_a_great_circle() {
        for (a, b) in ANTIPODAL_PAIRS {
            let n = 17;
            let pts = great_circle(a, b, n).unwrap();
            assert_eq!(pts.len(), n);
            let steps: Vec<f64> = (0..n - 1).map(|i| central_angle(pts[i], pts[i + 1])).collect();
            let total: f64 = steps.iter().sum();
            assert!(close(total, std::f64::consts::PI, 1e-6));
            let max = steps.iter().fold(f64::NEG_INFINITY, |m, v| m.max(*v));
            let min = steps.iter().fold(f64::INFINITY, |m, v| m.min(*v));
            assert!(max - min < 1e-6);
        }
    }

    #[test]
    fn antipodal_path_endpoints_are_the_given_points() {
        let a = (80.0, 0.0);
        let b = (-80.0, 180.0);
        let pts = great_circle(a, b, 32).unwrap();
        assert!(central_angle(pts[0], a) < 1e-9);
        assert!(central_angle(pts[31], b) < 1e-9);
    }

    #[test]
    fn antipodal_path_has_no_jumps() {
        let pts = great_circle((80.0, 0.0), (-80.0, 180.0), 32).unwrap();
        let steps: Vec<f64> = (0..pts.len() - 1)
            .map(|i| central_angle(pts[i], pts[i + 1]))
            .collect();
        let total: f64 = steps.iter().sum();
        assert!(close(total, std::f64::consts::PI, 1e-6));
        let max = steps.iter().fold(f64::NEG_INFINITY, |m, v| m.max(*v));
        let min = steps.iter().fold(f64::INFINITY, |m, v| m.min(*v));
        assert!(max - min < 1e-6);
        assert!(close(max, std::f64::consts::PI / 31.0, 1e-6));
    }

    #[test]
    fn project_unproject_round_trip() {
        let v = vp(360, 180, 40.0, 10.0, 120.0, 60.0);
        for (lat, lon) in [(40.0, 10.0), (10.0, -20.0), (69.0, 55.0), (11.0, 65.0)] {
            let (x, y) = project(lat, lon, &v).unwrap();
            let (back_lat, back_lon) = unproject(x, y, &v);
            assert!((back_lat - lat).abs() <= 0.5);
            assert!((back_lon - lon).abs() <= 0.5);
        }
    }

    #[test]
    fn unproject_inverts_center() {
        // The Python test uses abs=1.0: with an even-sized grid the middle
        // index is half a cell away from the exact centre.
        let (lat, lon) = unproject(180, 90, &world());
        assert!(close(lat, 0.0, 1.0));
        assert!(close(lon, 0.0, 1.0));
    }

    #[test]
    fn latitude_outside_span_is_none() {
        let v = vp(360, 180, 0.0, 0.0, 90.0, 45.0);
        assert_eq!(project(80.0, 0.0, &v), None);
        assert!(project(0.0, 0.0, &v).is_some());
    }

    #[test]
    fn longitude_wraps_around_antimeridian() {
        let v = world();
        let east = project(0.0, 179.0, &v).unwrap();
        let west = project(0.0, -179.0, &v).unwrap();
        let distance = east.0.abs_diff(west.0);
        assert!(distance.min(v.width - distance) <= 4);
    }

    #[test]
    fn great_circle_two_points_are_endpoints() {
        let pts = great_circle((55.75, 37.61), (40.71, -74.0), 2).unwrap();
        assert_eq!(pts.len(), 2);
        assert!(close(pts[0].0, 55.75, 1e-9));
        assert!(close(pts[0].1, 37.61, 1e-9));
        assert!(close(pts[1].0, 40.71, 1e-9));
        assert!(close(pts[1].1, -74.0, 1e-9));
    }

    #[test]
    fn great_circle_requires_at_least_two_points() {
        for n in [0, 1] {
            assert!(great_circle((0.0, 0.0), (10.0, 10.0), n).is_err());
        }
    }

    #[test]
    fn great_circle_same_point_is_straight_line() {
        let pts = great_circle((10.0, 20.0), (10.0, 20.0), 5).unwrap();
        assert_eq!(pts.len(), 5);
        assert!(pts.iter().all(|p| *p == (10.0, 20.0)));
    }

    #[test]
    fn great_circle_coincident_points_take_the_short_way() {
        let pts = great_circle((0.0, 0.0), (0.0, 360.0), 5).unwrap();
        assert_eq!(pts.len(), 5);
        assert!(pts.iter().all(|p| close(p.1, 0.0, 1e-9)));
    }

    #[test]
    fn great_circle_short_way_across_the_antimeridian() {
        let pts = great_circle((0.0, 0.0), (0.0, 350.0), 5).unwrap();
        let lons: Vec<f64> = pts.iter().map(|p| p.1).collect();
        let expected = [0.0, -2.5, -5.0, -7.5, -10.0];
        for (got, want) in lons.iter().zip(expected.iter()) {
            assert!(close(*got, *want, 1e-9));
        }
    }

    #[test]
    fn great_circle_near_identical_points_stay_on_a_line() {
        let a = (10.0, 20.0);
        let b = (10.00000005, 20.0);
        let pts = great_circle(a, b, 5).unwrap();
        assert_eq!(pts.len(), 5);
        for (index, (lat, lon)) in pts.iter().enumerate() {
            let expected_lat = a.0 + (b.0 - a.0) * (index as f64 / 4.0);
            assert!(close(*lon, 20.0, 1e-9));
            assert!((lat - expected_lat).abs() < 1e-12);
        }
    }

    #[test]
    fn great_circle_steps_are_uniform() {
        let a = (55.75, 37.61);
        let b = (40.71, -74.0);
        let pts = great_circle(a, b, 64).unwrap();
        let steps: Vec<f64> = (0..pts.len() - 1)
            .map(|i| central_angle(pts[i], pts[i + 1]))
            .collect();
        let total: f64 = steps.iter().sum();
        assert!(close(total, central_angle(a, b), 1e-9));
        let max = steps.iter().fold(f64::NEG_INFINITY, |m, v| m.max(*v));
        let min = steps.iter().fold(f64::INFINITY, |m, v| m.min(*v));
        assert!(max - min < 1e-9);
        assert!(close(max, central_angle(a, b) / 63.0, 1e-9));
    }

    #[test]
    fn great_circle_polar_endpoints() {
        let pts = great_circle((90.0, 0.0), (-90.0, 0.0), 8).unwrap();
        assert_eq!(pts.len(), 8);
        assert!(pts.iter().all(|p| (-90.0..=90.0).contains(&p.0)));
        assert!(close(pts[0].0, 90.0, 1e-9));
        assert!(close(pts[7].0, -90.0, 1e-9));
    }

    #[test]
    fn great_circle_antipodal_poles_do_not_crash() {
        let pts = great_circle((90.0, 0.0), (-90.0, 180.0), 6).unwrap();
        assert_eq!(pts.len(), 6);
        assert!(pts.iter().all(|p| (-90.0..=90.0).contains(&p.0)));
    }

    #[test]
    fn great_circle_angular_distance_is_preserved() {
        let a = (10.0, 20.0);
        let b = (11.0, 21.0);
        let pts = great_circle(a, b, 33).unwrap();
        let distances: Vec<f64> = pts.iter().map(|p| central_angle(a, *p)).collect();
        assert!(close(distances[0], 0.0, 1e-9));
        assert!(close(distances[32], central_angle(a, b), 1e-6));
        for i in 0..distances.len() - 1 {
            assert!(distances[i] <= distances[i + 1] + 1e-9);
        }
    }

    #[test]
    fn project_uses_outermost_columns_for_the_viewport_edges() {
        let v = vp(10, 10, 0.0, 0.0, 20.0, 20.0);
        assert_eq!(project(0.0, 10.0, &v).unwrap().0, v.width - 1);
        assert_eq!(project(0.0, -10.0, &v).unwrap().0, 0);
        assert_eq!(project(10.0, 0.0, &v).unwrap().1, 0);
        assert_eq!(project(-10.0, 0.0, &v).unwrap().1, v.height - 1);
    }

    #[test]
    fn degenerate_viewport_and_non_finite_coordinates_are_rejected() {
        assert!(project(0.0, 0.0, &vp(10, 10, 0.0, 0.0, 0.0, 180.0)).is_none());
        assert!(project(0.0, 0.0, &vp(0, 10, 0.0, 0.0, 360.0, 180.0)).is_none());
        assert!(try_unproject(0, 0, &vp(1, 10, 0.0, 0.0, 360.0, 180.0)).is_err());
        assert!(try_unproject(0, 0, &vp(10, 10, 0.0, 0.0, 0.0, 180.0)).is_err());
        assert!(try_unproject(0, 0, &vp(10, 10, 0.0, 0.0, 360.0, 0.0)).is_err());
        assert!(try_unproject(0, 0, &vp(0, 10, 0.0, 0.0, 360.0, 180.0)).is_err());
        assert!(unproject(0, 0, &vp(1, 10, 0.0, 0.0, 360.0, 180.0))
            .0
            .is_nan());

        let v = vp(10, 10, 0.0, 0.0, 360.0, 180.0);
        assert!(project(f64::NAN, 0.0, &v).is_none());
        assert!(project(0.0, f64::INFINITY, &v).is_none());
        assert!(great_circle((f64::NAN, 0.0), (0.0, 0.0), 3).is_err());
        assert!(great_circle((0.0, 0.0), (0.0, f64::NEG_INFINITY), 3).is_err());
    }
}
