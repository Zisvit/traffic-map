//! Configuration helpers, ported from `trafficmap/config.py`.
//!
//! The Python module builds a `Config` from defaults, TOML, environment
//! variables and CLI arguments.  The Rust port's argument parsing lives in
//! the binaries (see `tmap-dump`); this module owns the built-in defaults
//! and the pure value-conversion helpers those binaries need.

use std::path::PathBuf;

use crate::Config;

/// The assets directory of the repository.
pub const ASSETS: &str = "/home/deb/Projects/traffic-map/assets";

/// The ways of reading the traffic of the machine.
pub const CAPTURE_MODES: &[&str] = &["pcap", "ss"];

const TRUE_VALUES: &[&str] = &["1", "true", "yes"];
const FALSE_VALUES: &[&str] = &["0", "false", "no"];

/// The default cache directory: `$XDG_CACHE_HOME/trafficmap`, falling back
/// to `~/.cache/trafficmap` (`config.default_cache_dir`).
fn default_cache_dir() -> PathBuf {
    let base = std::env::var("XDG_CACHE_HOME")
        .ok()
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".cache"))
        })
        .unwrap_or_else(|| PathBuf::from(".cache"));
    base.join("trafficmap")
}

/// The built-in defaults of `config.Config`.
pub fn default_config() -> Config {
    let assets = PathBuf::from(ASSETS);
    Config {
        fps: 12,
        poll_ms: 1000,
        capture: "pcap".to_owned(),
        iface: String::new(),
        pcap_file: None,
        city_db: assets.join("dbip-city-lite.mmdb"),
        asn_db: Some(assets.join("dbip-asn-lite.mmdb")),
        land_geojson: assets.join("land.geojson"),
        cache_dir: default_cache_dir(),
        ascii: false,
        no_anchor: false,
        anchor: None,
        filter_process: String::new(),
        mock: None,
        snapshot: None,
        frames: 0,
        dump: None,
    }
}

/// Parse an anchor of the form `LAT,LON` (`config._as_anchor`).
///
/// The latitude must be in `[-90, 90]` and the longitude in
/// `[-180, 180]`.  Leading and trailing whitespace is ignored around the
/// whole value and around each component, as Python's `float()` does.
pub fn parse_anchor(s: &str) -> Result<(f64, f64), String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Err(format!("anchor must be 'LAT,LON', got {s:?}"));
    }
    let parts = trimmed.split(',').collect::<Vec<_>>();
    if parts.len() != 2 {
        return Err(format!("anchor must be 'LAT,LON', got {s:?}"));
    }
    let lat = parts[0]
        .trim()
        .parse::<f64>()
        .map_err(|_| format!("anchor must be 'LAT,LON', got {s:?}"))?;
    let lon = parts[1]
        .trim()
        .parse::<f64>()
        .map_err(|_| format!("anchor must be 'LAT,LON', got {s:?}"))?;
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return Err(format!("anchor out of range: {lat},{lon}"));
    }
    Ok((lat, lon))
}

/// Parse a boolean (`config._as_bool`).
///
/// The accepted values are `0`, `1`, `true`, `false`, `yes` and `no`,
/// case-insensitively and surrounded by optional whitespace.
pub fn parse_bool(s: &str) -> Result<bool, String> {
    let token = s.trim().to_ascii_lowercase();
    if TRUE_VALUES.contains(&token.as_str()) {
        return Ok(true);
    }
    if FALSE_VALUES.contains(&token.as_str()) {
        return Ok(false);
    }
    Err(format!(
        "must be one of 0, 1, true, false, yes, no; got {s:?}"
    ))
}

/// Parse the capture mode (`config._as_capture`).
///
/// The accepted values are `pcap` and `ss`, case-insensitively and
/// surrounded by optional whitespace.
pub fn parse_capture(s: &str) -> Result<String, String> {
    let mode = s.trim().to_ascii_lowercase();
    if CAPTURE_MODES.contains(&mode.as_str()) {
        return Ok(mode);
    }
    Err(format!("capture must be one of pcap, ss, got {s:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOL: f64 = 1e-9;

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() <= TOL,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn defaults_match_the_python_config() {
        let cfg = default_config();
        assert_eq!(cfg.fps, 12);
        assert_eq!(cfg.poll_ms, 1000);
        assert_eq!(cfg.capture, "pcap");
        assert_eq!(cfg.iface, "");
        assert_eq!(cfg.ascii, false);
        assert_eq!(cfg.no_anchor, false);
        assert_eq!(cfg.anchor, None);
        assert_eq!(cfg.filter_process, "");
        assert_eq!(cfg.frames, 0);
        assert_eq!(cfg.mock, None);
        assert_eq!(cfg.snapshot, None);
        assert_eq!(cfg.dump, None);
    }

    #[test]
    fn default_values_for_paths() {
        let cfg = default_config();
        let assets = PathBuf::from(ASSETS);
        assert_eq!(cfg.city_db, assets.join("dbip-city-lite.mmdb"));
        assert_eq!(cfg.asn_db, Some(assets.join("dbip-asn-lite.mmdb")));
        assert_eq!(cfg.land_geojson, assets.join("land.geojson"));
        assert_eq!(cfg.cache_dir, default_cache_dir());
        assert_eq!(cfg.cache_dir.file_name().unwrap(), "trafficmap");
    }

    #[test]
    fn parse_anchor_parses_lat_lon() {
        let (lat, lon) = parse_anchor("55.75,37.61").unwrap();
        assert_close(lat, 55.75);
        assert_close(lon, 37.61);
    }

    #[test]
    fn parse_anchor_ignores_whitespace() {
        let (lat, lon) = parse_anchor(" 55.75 , 37.61 ").unwrap();
        assert_close(lat, 55.75);
        assert_close(lon, 37.61);
    }

    #[test]
    fn parse_anchor_accepts_the_range_boundaries() {
        assert_eq!(parse_anchor("90,180").unwrap(), (90.0, 180.0));
        assert_eq!(parse_anchor("-90,-180").unwrap(), (-90.0, -180.0));
        assert_eq!(parse_anchor("0,0").unwrap(), (0.0, 0.0));
    }

    #[test]
    fn parse_anchor_rejects_the_wrong_number_of_parts() {
        assert!(parse_anchor("1,2,3").is_err());
        assert!(parse_anchor("1").is_err());
        assert!(parse_anchor("").is_err());
        assert!(parse_anchor("   ").is_err());
    }

    #[test]
    fn parse_anchor_rejects_out_of_range_values() {
        assert!(parse_anchor("91,0").is_err());
        assert!(parse_anchor("-91,0").is_err());
        assert!(parse_anchor("0,181").is_err());
        assert!(parse_anchor("0,-181").is_err());
    }

    #[test]
    fn parse_anchor_rejects_non_numbers() {
        assert!(parse_anchor("a,b").is_err());
        assert!(parse_anchor("nan,0").is_err());
        assert!(parse_anchor("1,").is_err());
    }

    #[test]
    fn parse_bool_accepts_the_true_values() {
        for raw in ["true", "TRUE", "1", "yes", "Yes", " true "] {
            assert_eq!(parse_bool(raw).unwrap(), true, "raw = {raw:?}");
        }
    }

    #[test]
    fn parse_bool_accepts_the_false_values() {
        for raw in ["false", "FALSE", "0", "no", "No", " NO "] {
            assert_eq!(parse_bool(raw).unwrap(), false, "raw = {raw:?}");
        }
    }

    #[test]
    fn parse_bool_rejects_unknown_values() {
        assert!(parse_bool("maybe").is_err());
        assert!(parse_bool("2").is_err());
        assert!(parse_bool("").is_err());
        assert!(parse_bool("true false").is_err());
    }

    #[test]
    fn parse_capture_accepts_the_known_modes() {
        for raw in ["pcap", "PCAP", " ss ", "SS"] {
            let mode = parse_capture(raw).unwrap();
            assert!(mode == "pcap" || mode == "ss", "raw = {raw:?}");
        }
        assert_eq!(parse_capture(" ss ").unwrap(), "ss");
    }

    #[test]
    fn parse_capture_rejects_unknown_modes() {
        let error = parse_capture("tap").unwrap_err();
        assert!(error.contains("capture"), "{error}");
        assert!(parse_capture("").is_err());
    }
}
