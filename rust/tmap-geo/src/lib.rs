//! GeoIP resolution, ported from `trafficmap.geo` and `trafficmap.asn_coords`.
//!
//! Two MaxMind databases answer where an address is: a city database
//! with coordinates and names, and an optional ASN database with the
//! network of the address.  Local addresses never reach the map, and
//! addresses of anycast networks are drawn at the point of presence
//! closest to this machine.

mod address;
mod asn_coords;
mod public_ip;
mod sha1;

pub use address::{is_local, normalize};
pub use asn_coords::{
    anycast_place, anycast_places, distance, nearest_place, Place, ANYCAST_POPS, EARTH_RADIUS,
};
pub use public_ip::HTTP_TIMEOUT;

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use maxminddb::Reader;
use serde_json::{Map, Value};
use tmap_core::{Geo, GeoLookup};

/// Country code of an address whose country is not known.
pub const UNKNOWN_COUNTRY: &str = "--";

/// Seconds an anchor stays valid in the cache file.
pub const ANCHOR_TTL: f64 = 3600.0;

/// Maximum number of addresses kept in the in-memory cache.
pub const CACHE_LIMIT: usize = 4096;

/// Radius of the spread of the addresses of one city, in degrees.
pub const SCATTER_DEGREES: f64 = 0.15;

const LAT_RANGE: (f64, f64) = (-90.0, 90.0);
const LON_RANGE: (f64, f64) = (-180.0, 180.0);

/// An LRU cache of resolved places.
#[derive(Default)]
struct Cache {
    entries: HashMap<String, Geo>,
    order: VecDeque<String>,
}

impl Cache {
    fn get(&mut self, key: &str) -> Option<Geo> {
        let geo = self.entries.get(key)?.clone();
        self.order.retain(|entry| entry != key);
        self.order.push_back(key.to_owned());
        Some(geo)
    }

    fn put(&mut self, key: &str, geo: Geo) {
        if self.entries.contains_key(key) {
            self.order.retain(|entry| entry != key);
        }
        self.entries.insert(key.to_owned(), geo);
        self.order.push_back(key.to_owned());
        while self.order.len() > CACHE_LIMIT {
            match self.order.pop_front() {
                Some(oldest) => {
                    self.entries.remove(&oldest);
                }
                None => break,
            }
        }
    }

    fn forget_anycast(&mut self) {
        let stale: Vec<String> = self
            .entries
            .iter()
            .filter(|(_, geo)| geo.asn.is_some_and(|asn| anycast_places(asn).is_some()))
            .map(|(key, _)| key.clone())
            .collect();
        for key in stale {
            self.entries.remove(&key);
            self.order.retain(|entry| entry != &key);
        }
    }
}

/// Resolve addresses to places, and find the anchor of the machine.
pub struct GeoResolver {
    city: Reader<Vec<u8>>,
    asn: Option<Reader<Vec<u8>>>,
    cache_dir: PathBuf,
    cache: Mutex<Cache>,
    scatter: bool,
    home: Option<(f64, f64)>,
    anchor_ip: Mutex<Option<String>>,
}

impl GeoResolver {
    /// Open the databases and build a resolver.
    ///
    /// The ASN database is optional and is skipped when the file does not
    /// exist.  The cache directory holds `anchor.json`.
    pub fn new(
        city_db: &Path,
        asn_db: Option<&Path>,
        cache_dir: &Path,
        scatter: bool,
    ) -> Result<Self, String> {
        let city = open_database(city_db, "city")?;
        let asn = match asn_db {
            Some(path) if path.exists() => Some(open_database(path, "asn")?),
            _ => None,
        };
        Ok(Self {
            city,
            asn,
            cache_dir: cache_dir.to_owned(),
            cache: Mutex::new(Cache::default()),
            scatter,
            home: None,
            anchor_ip: Mutex::new(None),
        })
    }

    /// Tell the resolver where this machine is.
    ///
    /// The place of the machine chooses the point of presence of a
    /// network that answers from many cities.  Places of such networks
    /// resolved before this call are thrown away and looked up again.
    pub fn set_home(&mut self, lat: f64, lon: f64) {
        self.home = Some((lat, lon));
        self.lock_cache().forget_anycast();
    }

    /// Set the home from the coordinates of a place, when it has them.
    ///
    /// This is the counterpart of `anchor()` followed by the Python
    /// `set_home(geo.lat, geo.lon)` call.  A place without coordinates
    /// leaves the current home untouched.
    pub fn set_home_from(&mut self, geo: &Geo) {
        if let (Some(lat), Some(lon)) = (geo.lat, geo.lon) {
            self.set_home(lat, lon);
        }
    }

    /// Resolve one address to its place.
    pub fn resolve(&self, ip: &str) -> Geo {
        let key = normalize(ip);
        if let Some(cached) = self.lock_cache().get(&key) {
            return cached;
        }

        let geo = match address::parse(&key) {
            Some(addr) if !address::in_local_net(addr) => {
                let mut geo = self.lookup_public(&key);
                if self.scatter && !self.is_anchor(&key) {
                    geo = spread(&geo, &key);
                }
                geo
            }
            // A malformed or local address gets no coordinates and no
            // country, like `Geo::unknown`.
            _ => Geo::unknown(&key),
        };

        self.lock_cache().put(&key, geo.clone());
        geo
    }

    /// Resolve the public address of this machine.
    ///
    /// A still-valid cache file is used first, so a warm start costs no
    /// network round trip.  No network or parse error is raised: `None`
    /// is returned when the address cannot be found.
    pub fn anchor(&self) -> Option<Geo> {
        if let Some(cached) = self.read_anchor_cache() {
            self.set_anchor_ip(&cached.ip);
            return Some(cached);
        }

        let ip = public_ip::fetch_public_ip()?;
        self.set_anchor_ip(&ip);
        let geo = self.resolve(&ip);
        self.write_anchor_cache(&geo);
        Some(geo)
    }

    fn lookup_public(&self, ip: &str) -> Geo {
        let addr: IpAddr = match ip.parse() {
            Ok(addr) => addr,
            Err(_) => return Geo::unknown(ip),
        };
        let mut geo = Geo::unknown(ip);

        if let Some(record) = self.record(Some(&self.city), addr) {
            geo.lat = record
                .get("location")
                .and_then(Value::as_object)
                .and_then(|location| float_at(location, "latitude"))
                .or_else(|| float_at(&record, "latitude"));
            geo.lon = record
                .get("location")
                .and_then(Value::as_object)
                .and_then(|location| float_at(location, "longitude"))
                .or_else(|| float_at(&record, "longitude"));

            let country = record.get("country").and_then(Value::as_object);
            let code = country
                .and_then(|country| string_at(country, "iso_code"))
                .or_else(|| country.and_then(|country| string_at(country, "code")));
            geo.country = code.unwrap_or_else(|| UNKNOWN_COUNTRY.to_owned());
            geo.city = record
                .get("city")
                .and_then(Value::as_object)
                .and_then(english_name);
        }

        let (asn, org) = self.lookup_asn(addr);
        geo.asn = asn;
        geo.org = org;

        // An address of a network that answers from many cities is not
        // where the database says: the closest point of presence is the
        // best guess.  The address of this machine is never one of those:
        // its own place is the truth of the database.
        if !self.is_anchor(ip) {
            if let Some(place) = anycast_place(asn, self.home) {
                geo.lat = Some(place.lat);
                geo.lon = Some(place.lon);
                geo.country = place.country.to_owned();
                geo.city = Some(place.city.to_owned());
            }
        }

        geo
    }

    fn lookup_asn(&self, addr: IpAddr) -> (Option<i64>, Option<String>) {
        let Some(record) = self.record(self.asn.as_ref(), addr) else {
            return (None, None);
        };
        let asn = record.get("autonomous_system_number").and_then(|value| {
            value.as_i64().or_else(|| {
                value
                    .as_u64()
                    .and_then(|number| i64::try_from(number).ok())
            })
        });
        let org = record
            .get("autonomous_system_organization")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        (asn, org)
    }

    fn record(&self, reader: Option<&Reader<Vec<u8>>>, addr: IpAddr) -> Option<Map<String, Value>> {
        let reader = reader?;
        match reader.lookup::<Value>(addr) {
            Ok(Value::Object(record)) => Some(record),
            Ok(_) => None,
            Err(_) => None,
        }
    }

    fn lock_cache(&self) -> MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn is_anchor(&self, ip: &str) -> bool {
        self.anchor_ip
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_deref()
            == Some(ip)
    }

    fn set_anchor_ip(&self, ip: &str) {
        *self
            .anchor_ip
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(normalize(ip));
    }

    fn anchor_path(&self) -> PathBuf {
        self.cache_dir.join("anchor.json")
    }

    fn read_anchor_cache(&self) -> Option<Geo> {
        let raw = fs::read_to_string(self.anchor_path()).ok()?;
        let data: Value = serde_json::from_str(&raw).ok()?;
        let payload = data.as_object()?;
        let expires_at = payload.get("expires_at")?.as_f64()?;
        if !expires_at.is_finite() || expires_at <= now_secs() {
            return None;
        }
        anchor_from_payload(payload)
    }

    fn write_anchor_cache(&self, geo: &Geo) {
        let path = self.anchor_path();
        let mut payload = Map::new();
        payload.insert("ip".to_owned(), Value::String(geo.ip.clone()));
        payload.insert(
            "lat".to_owned(),
            geo.lat.map_or(Value::Null, |value| json_number(value)),
        );
        payload.insert(
            "lon".to_owned(),
            geo.lon.map_or(Value::Null, |value| json_number(value)),
        );
        payload.insert("country".to_owned(), Value::String(geo.country.clone()));
        payload.insert(
            "city".to_owned(),
            geo.city.clone().map_or(Value::Null, Value::String),
        );
        payload.insert(
            "asn".to_owned(),
            geo.asn.map_or(Value::Null, |value| Value::from(value)),
        );
        payload.insert(
            "org".to_owned(),
            geo.org.clone().map_or(Value::Null, Value::String),
        );
        payload.insert("expires_at".to_owned(), json_number(now_secs() + ANCHOR_TTL));

        let Some(text) = serde_json::to_string(&Value::Object(payload)).ok() else {
            return;
        };
        let _ = fs::create_dir_all(&self.cache_dir);
        let temporary = self
            .cache_dir
            .join(format!(".anchor.{}.tmp", std::process::id()));
        if fs::write(&temporary, text).is_ok() {
            let _ = fs::rename(&temporary, &path);
        } else {
            let _ = fs::remove_file(&temporary);
        }
    }
}

impl GeoLookup for GeoResolver {
    fn resolve(&self, ip: &str) -> Geo {
        GeoResolver::resolve(self, ip)
    }
}

/// Move the place of an address a little, around its own city.
///
/// The offset comes from the SHA-1 digest of the address text, so the
/// dot never moves between two frames and addresses of one city spread
/// apart.  A place without coordinates is kept as it is.
pub fn spread(geo: &Geo, ip: &str) -> Geo {
    let (Some(lat), Some(lon)) = (geo.lat, geo.lon) else {
        return geo.clone();
    };
    let digest = sha1::sha1(ip.as_bytes());
    let offset_lat = u32::from_be_bytes(digest[0..4].try_into().unwrap()) as f64 / 2f64.powi(31)
        - 1.0;
    let offset_lon = u32::from_be_bytes(digest[4..8].try_into().unwrap()) as f64 / 2f64.powi(31)
        - 1.0;
    let new_lat = (lat + offset_lat * SCATTER_DEGREES).clamp(LAT_RANGE.0, LAT_RANGE.1);
    let mut new_lon = lon + offset_lon * SCATTER_DEGREES;
    if new_lon < LON_RANGE.0 || new_lon >= LON_RANGE.1 {
        new_lon = (new_lon + 180.0).rem_euclid(360.0) - 180.0;
    }
    let mut result = geo.clone();
    result.lat = Some(new_lat);
    result.lon = Some(new_lon);
    result
}

fn open_database(path: &Path, kind: &str) -> Result<Reader<Vec<u8>>, String> {
    if !path.exists() {
        return Err(format!("{kind} database not found: {}", path.display()));
    }
    Reader::open_readfile(path)
        .map_err(|error| format!("{kind} database {} is not readable: {error}", path.display()))
}

fn float_at(record: &Map<String, Value>, key: &str) -> Option<f64> {
    record.get(key).and_then(Value::as_f64)
}

fn string_at(record: &Map<String, Value>, key: &str) -> Option<String> {
    record
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn english_name(record: &Map<String, Value>) -> Option<String> {
    record
        .get("names")
        .and_then(Value::as_object)
        .and_then(|names| string_at(names, "en"))
}

fn json_number(value: f64) -> Value {
    serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

/// Build the anchor of a cache file, or `None` when it is broken.
fn anchor_from_payload(payload: &Map<String, Value>) -> Option<Geo> {
    let ip = payload.get("ip")?.as_str()?.trim();
    if ip.parse::<IpAddr>().is_err() {
        return None;
    }
    let lat = coordinate(payload.get("lat"), LAT_RANGE).ok()?;
    let lon = coordinate(payload.get("lon"), LON_RANGE).ok()?;
    let country = match payload.get("country") {
        None => UNKNOWN_COUNTRY.to_owned(),
        Some(Value::String(name)) if name.is_empty() => UNKNOWN_COUNTRY.to_owned(),
        Some(Value::String(name)) => name.clone(),
        _ => return None,
    };
    let asn = payload.get("asn").and_then(|value| {
        value.as_i64().or_else(|| {
            value
                .as_u64()
                .and_then(|number| i64::try_from(number).ok())
        })
    });
    Some(Geo {
        ip: ip.to_owned(),
        lat,
        lon,
        country,
        city: optional_str(payload.get("city")),
        asn,
        org: optional_str(payload.get("org")),
    })
}

/// Validate a coordinate read from the anchor cache file.
fn coordinate(value: Option<&Value>, limits: (f64, f64)) -> Result<Option<f64>, ()> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let number = value.as_f64().ok_or(())?;
    if !number.is_finite() || number < limits.0 || number > limits.1 {
        return Err(());
    }
    Ok(Some(number))
}

fn optional_str(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assets() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets")
    }

    fn resolver(scatter: bool) -> GeoResolver {
        GeoResolver::new(
            &assets().join("dbip-city-lite.mmdb"),
            Some(&assets().join("dbip-asn-lite.mmdb")),
            &std::env::temp_dir().join("tmap-geo-tests"),
            scatter,
        )
        .expect("the local MMDB assets must open")
    }

    #[test]
    fn spread_is_stable_and_bounded() {
        let geo = Geo {
            ip: "8.8.8.8".into(),
            lat: Some(0.0),
            lon: Some(179.99),
            country: "US".into(),
            city: None,
            asn: None,
            org: None,
        };
        let first = spread(&geo, "8.8.8.8");
        assert_eq!(first, spread(&geo, "8.8.8.8"));
        assert_ne!(first, spread(&geo, "8.8.8.7"));
        assert!(first.lat.unwrap().abs() <= SCATTER_DEGREES);
        assert!(first.lon.unwrap() >= -180.0 && first.lon.unwrap() < 180.0);
        let unknown = Geo::unknown("8.8.8.8");
        assert_eq!(spread(&unknown, "8.8.8.8"), unknown);
    }

    #[test]
    fn resolve_with_local_databases() {
        let map = resolver(false);
        let google = map.resolve("8.8.8.8");
        assert_eq!(google.asn, Some(15169));
        assert_eq!(google.country, "US");
        assert_eq!(google.city.as_deref(), Some("Mountain View"));
        assert!(google.org.as_deref().is_some_and(|org| org.contains("Google")));
        assert!(google.lat.is_some() && google.lon.is_some());

        let cloudflare = map.resolve("1.1.1.1");
        assert_eq!(cloudflare.asn, Some(13335));
        assert_eq!(cloudflare.country, "NL");
        assert_eq!(cloudflare.city.as_deref(), Some("Amsterdam"));
        assert!(cloudflare.org.as_deref().is_some_and(|org| org.contains("Cloudflare")));

        assert_eq!(map.resolve("127.0.0.1"), Geo::unknown("127.0.0.1"));
        assert_eq!(map.resolve("not an address"), Geo::unknown("not an address"));
        assert_eq!(map.resolve("::ffff:8.8.8.8"), google);
        assert_eq!(map.resolve(" 8.8.8.8 "), google);
    }

    #[test]
    fn home_chooses_the_closest_presence_and_invalidates_cache() {
        let mut map = resolver(false);
        assert_eq!(map.resolve("1.1.1.1").city.as_deref(), Some("Amsterdam"));
        map.set_home(51.5074, -0.1278);
        assert_eq!(map.resolve("1.1.1.1").city.as_deref(), Some("London"));
        map.set_home(37.42, -122.08);
        assert_eq!(map.resolve("1.1.1.1").city.as_deref(), Some("Los Angeles"));

        let geo = Geo {
            ip: "".into(),
            lat: Some(51.5),
            lon: Some(-0.12),
            country: "--".into(),
            city: None,
            asn: None,
            org: None,
        };
        map.set_home_from(&geo);
        assert_eq!(map.resolve("1.1.1.1").city.as_deref(), Some("London"));
    }

    #[test]
    fn scatter_keeps_each_address_on_its_own_dot() {
        let plain = resolver(false);
        let scattered = resolver(true);
        let base = plain.resolve("8.8.8.8");
        let moved = scattered.resolve("8.8.8.8");
        assert_eq!(moved.country, base.country);
        assert_eq!(moved.city, base.city);
        assert_eq!(moved.ip, base.ip);
        assert_ne!(moved.lat, base.lat);
        assert_ne!(moved.lon, base.lon);
        assert_eq!(scattered.resolve("8.8.8.8"), moved);
    }

    #[test]
    fn anchor_cache_needs_no_network_and_stops_the_spread() {
        let cache_dir = std::env::temp_dir().join(format!(
            "tmap-geo-anchor-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::create_dir_all(&cache_dir);
        let path = cache_dir.join("anchor.json");
        let payload = format!(
            "{{\"ip\":\"1.1.1.1\",\"lat\":-33.8688,\"lon\":151.209,\
             \"country\":\"AU\",\"city\":\"Sydney\",\"asn\":13335,\
             \"org\":\"Cloudflare\",\"expires_at\":{}}}",
            now_secs() + ANCHOR_TTL
        );
        fs::write(&path, &payload).unwrap();

        let map = GeoResolver::new(
            &assets().join("dbip-city-lite.mmdb"),
            Some(&assets().join("dbip-asn-lite.mmdb")),
            &cache_dir,
            false,
        )
        .unwrap();
        let anchor = map.anchor().expect("the cache file holds the anchor");
        assert_eq!(anchor.city.as_deref(), Some("Sydney"));
        assert_eq!(anchor.country, "AU");
        // The address of this machine is never moved to a point of
        // presence, even though Cloudflare is in the anycast table.
        assert_eq!(map.resolve("1.1.1.1").city.as_deref(), Some("Sydney"));
    }

    #[test]
    fn anchor_payload_validation() {
        let mut payload = Map::new();
        payload.insert("ip".into(), Value::String("8.8.8.8".into()));
        payload.insert("lat".into(), Value::from(37.4));
        payload.insert("lon".into(), Value::Null);
        payload.insert("country".into(), Value::String("US".into()));
        let geo = anchor_from_payload(&payload).unwrap();
        assert_eq!(geo.lat, Some(37.4));
        assert_eq!(geo.lon, None);
        assert_eq!(geo.country, "US");

        payload.insert("lat".into(), Value::from(91.0));
        assert!(anchor_from_payload(&payload).is_none());
        payload.insert("lat".into(), Value::String("37.4".into()));
        assert!(anchor_from_payload(&payload).is_none());
        payload.insert("lat".into(), Value::Bool(true));
        assert!(anchor_from_payload(&payload).is_none());
    }

    #[test]
    fn cache_limit_is_bounded() {
        let mut cache = Cache::default();
        for index in 0..CACHE_LIMIT + 10 {
            cache.put(&format!("1.1.{}.{}", index / 256, index % 256), Geo::unknown(index.to_string()));
        }
        assert_eq!(cache.entries.len(), CACHE_LIMIT);
        assert_eq!(cache.order.len(), CACHE_LIMIT);
    }
}
