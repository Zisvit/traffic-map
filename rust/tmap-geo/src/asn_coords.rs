//! The places of the networks that answer from many cities at once.
//!
//! The city database knows where an address is *registered*, which is not
//! always where the machine is.  A content network puts a copy of its
//! servers in every city it can (anycast), and the database gives all of
//! them the place of one office.  This table holds the networks whose
//! answer is known to be a point of presence, and the place chosen for
//! them is the one closest to this machine.

/// Radius of the Earth, in kilometres.
pub const EARTH_RADIUS: f64 = 6371.0;

/// One city a network answers from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// Name of the city in English.
    pub city: &'static str,
    /// ISO 3166-1 alpha-2 code of the country of the city.
    pub country: &'static str,
    /// Latitude of the city in degrees.
    pub lat: f64,
    /// Longitude of the city in degrees.
    pub lon: f64,
}

const AMSTERDAM: Place = Place {
    city: "Amsterdam",
    country: "NL",
    lat: 52.3676,
    lon: 4.9041,
};
const ASHBURN: Place = Place {
    city: "Ashburn",
    country: "US",
    lat: 39.0438,
    lon: -77.4874,
};
const CAMBRIDGE: Place = Place {
    city: "Cambridge",
    country: "US",
    lat: 42.3736,
    lon: -71.1097,
};
const DUBLIN: Place = Place {
    city: "Dublin",
    country: "IE",
    lat: 53.3498,
    lon: -6.2603,
};
const FRANKFURT: Place = Place {
    city: "Frankfurt",
    country: "DE",
    lat: 50.1109,
    lon: 8.6821,
};
const LONDON: Place = Place {
    city: "London",
    country: "GB",
    lat: 51.5074,
    lon: -0.1278,
};
const LOS_ANGELES: Place = Place {
    city: "Los Angeles",
    country: "US",
    lat: 34.0522,
    lon: -118.2437,
};
const LOS_GATOS: Place = Place {
    city: "Los Gatos",
    country: "US",
    lat: 37.2350,
    lon: -121.9624,
};
const MENLO_PARK: Place = Place {
    city: "Menlo Park",
    country: "US",
    lat: 37.4848,
    lon: -122.1484,
};
const MIAMI: Place = Place {
    city: "Miami",
    country: "US",
    lat: 25.7617,
    lon: -80.1918,
};
const MOSCOW: Place = Place {
    city: "Moscow",
    country: "RU",
    lat: 55.7558,
    lon: 37.6173,
};
const MOUNTAIN_VIEW: Place = Place {
    city: "Mountain View",
    country: "US",
    lat: 37.4220,
    lon: -122.0850,
};
const NEW_YORK: Place = Place {
    city: "New York",
    country: "US",
    lat: 40.7128,
    lon: -74.0060,
};
const PARIS: Place = Place {
    city: "Paris",
    country: "FR",
    lat: 48.8566,
    lon: 2.3522,
};
const SAN_FRANCISCO: Place = Place {
    city: "San Francisco",
    country: "US",
    lat: 37.7749,
    lon: -122.4194,
};
const SAO_PAULO: Place = Place {
    city: "São Paulo",
    country: "BR",
    lat: -23.5505,
    lon: -46.6333,
};
const SINGAPORE: Place = Place {
    city: "Singapore",
    country: "SG",
    lat: 1.3521,
    lon: 103.8198,
};
const ST_PETERSBURG: Place = Place {
    city: "St Petersburg",
    country: "RU",
    lat: 59.9343,
    lon: 30.3351,
};
const STOCKHOLM: Place = Place {
    city: "Stockholm",
    country: "SE",
    lat: 59.3293,
    lon: 18.0686,
};
const SYDNEY: Place = Place {
    city: "Sydney",
    country: "AU",
    lat: -33.8688,
    lon: 151.2093,
};
const TOKYO: Place = Place {
    city: "Tokyo",
    country: "JP",
    lat: 35.6762,
    lon: 139.6503,
};
const WARSAW: Place = Place {
    city: "Warsaw",
    country: "PL",
    lat: 52.2297,
    lon: 21.0122,
};

/// The points of presence of the networks that answer from many cities,
/// by autonomous system number.  The first place of a network is its
/// main one: it is used when the place of this machine is not known.
pub const ANYCAST_POPS: &[(i64, &[Place])] = &[
    // Cloudflare: the CDN behind a large part of the web.
    (
        13335,
        &[
            AMSTERDAM,
            FRANKFURT,
            LONDON,
            PARIS,
            WARSAW,
            STOCKHOLM,
            MOSCOW,
            ST_PETERSBURG,
            NEW_YORK,
            LOS_ANGELES,
            SINGAPORE,
            TOKYO,
            SAO_PAULO,
            SYDNEY,
        ],
    ),
    // Google and YouTube.
    (
        15169,
        &[
            MOUNTAIN_VIEW,
            AMSTERDAM,
            FRANKFURT,
            LONDON,
            PARIS,
            WARSAW,
            STOCKHOLM,
            MOSCOW,
            ST_PETERSBURG,
            NEW_YORK,
            LOS_ANGELES,
            SINGAPORE,
            TOKYO,
            SAO_PAULO,
            SYDNEY,
        ],
    ),
    // Akamai, and the second network of the same CDN.
    (
        20940,
        &[
            CAMBRIDGE,
            AMSTERDAM,
            FRANKFURT,
            LONDON,
            PARIS,
            WARSAW,
            STOCKHOLM,
            MOSCOW,
            ST_PETERSBURG,
            NEW_YORK,
            LOS_ANGELES,
            SINGAPORE,
            TOKYO,
            SAO_PAULO,
        ],
    ),
    (
        16625,
        &[
            CAMBRIDGE,
            AMSTERDAM,
            FRANKFURT,
            LONDON,
            PARIS,
            WARSAW,
            STOCKHOLM,
            MOSCOW,
            ST_PETERSBURG,
            NEW_YORK,
            LOS_ANGELES,
            SINGAPORE,
            TOKYO,
            SAO_PAULO,
        ],
    ),
    // Fastly: the Python package index, among others.
    (
        54113,
        &[
            SAN_FRANCISCO,
            AMSTERDAM,
            FRANKFURT,
            LONDON,
            PARIS,
            STOCKHOLM,
            MOSCOW,
            NEW_YORK,
            LOS_ANGELES,
            SINGAPORE,
            TOKYO,
            SYDNEY,
        ],
    ),
    // Meta: Facebook, Instagram, WhatsApp.
    (
        32934,
        &[
            MENLO_PARK,
            AMSTERDAM,
            FRANKFURT,
            LONDON,
            DUBLIN,
            PARIS,
            STOCKHOLM,
            MOSCOW,
            WARSAW,
            NEW_YORK,
            LOS_ANGELES,
            SINGAPORE,
            TOKYO,
            SAO_PAULO,
        ],
    ),
    // X.
    (
        13414,
        &[
            SAN_FRANCISCO,
            AMSTERDAM,
            FRANKFURT,
            LONDON,
            DUBLIN,
            ASHBURN,
            MOSCOW,
            SINGAPORE,
            TOKYO,
        ],
    ),
    // Netflix: the video is served from the exchanges of every country.
    (
        2906,
        &[
            LOS_GATOS,
            AMSTERDAM,
            FRANKFURT,
            LONDON,
            PARIS,
            STOCKHOLM,
            MOSCOW,
            ASHBURN,
            NEW_YORK,
            LOS_ANGELES,
            SINGAPORE,
            TOKYO,
            SAO_PAULO,
        ],
    ),
    // Telegram: a handful of data centres, not anycast.
    (62041, &[AMSTERDAM, MIAMI, SINGAPORE]),
    // GitHub.
    (
        36459,
        &[
            SAN_FRANCISCO,
            AMSTERDAM,
            FRANKFURT,
            LONDON,
            ASHBURN,
            SINGAPORE,
            TOKYO,
        ],
    ),
];

/// Return the points of presence of one network, if it is in the table.
pub fn anycast_places(asn: i64) -> Option<&'static [Place]> {
    ANYCAST_POPS
        .iter()
        .find(|(number, _)| *number == asn)
        .map(|(_, places)| *places)
        .filter(|places| !places.is_empty())
}

/// Return the place of the network an address belongs to.
///
/// The result is the point of presence closest to the machine, the main
/// one when the machine has no place, and `None` for a network that is
/// not in the table.
pub fn anycast_place(asn: Option<i64>, home: Option<(f64, f64)>) -> Option<Place> {
    nearest_place(anycast_places(asn?)?, home)
}

/// Return the place of a list that is closest to this machine.
///
/// The first place is returned when the machine has no place, and `None`
/// when the list is empty.
pub fn nearest_place(places: &[Place], home: Option<(f64, f64)>) -> Option<Place> {
    let first = *places.first()?;
    let (lat, lon) = match home {
        Some(home) => home,
        None => return Some(first),
    };
    places
        .iter()
        .min_by(|left, right| {
            let left = distance(lat, lon, left.lat, left.lon);
            let right = distance(lat, lon, right.lat, right.lon);
            left.partial_cmp(&right).unwrap_or(std::cmp::Ordering::Equal)
        })
        .copied()
}

/// Return the great-circle distance of two places, in kilometres.
pub fn distance(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let phi1 = lat1.to_radians();
    let phi2 = lat2.to_radians();
    let dphi = (lat2 - lat1).to_radians();
    let dlambda = (lon2 - lon1).to_radians();
    let a = (dphi / 2.0).sin().powi(2)
        + phi1.cos() * phi2.cos() * (dlambda / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS * a.sqrt().min(1.0).asin()
}

#[cfg(test)]
mod tests {
    use super::{anycast_place, anycast_places, distance, nearest_place, Place};

    #[test]
    fn great_circle() {
        assert_eq!(distance(0.0, 0.0, 0.0, 0.0), 0.0);
        let one_degree = distance(0.0, 0.0, 0.0, 1.0);
        assert!((one_degree - 111.195).abs() < 0.01, "{one_degree}");
        assert_eq!(distance(51.5, -0.12, 52.37, 4.9), distance(52.37, 4.9, 51.5, -0.12));
    }

    #[test]
    fn nearest_of_list() {
        let places = [
            Place {
                city: "A",
                country: "XX",
                lat: 0.0,
                lon: 0.0,
            },
            Place {
                city: "B",
                country: "YY",
                lat: 0.0,
                lon: 10.0,
            },
        ];
        assert_eq!(nearest_place(&places, None).unwrap().city, "A");
        assert_eq!(nearest_place(&places, Some((0.0, 9.0))).unwrap().city, "B");
        assert_eq!(nearest_place(&places, Some((0.0, -9.0))).unwrap().city, "A");
        assert!(nearest_place(&[], None).is_none());
    }

    #[test]
    fn anycast_table() {
        assert_eq!(anycast_place(None, None), None);
        assert_eq!(anycast_place(Some(999_999), None), None);
        assert_eq!(anycast_place(Some(13335), None).unwrap().city, "Amsterdam");
        assert_eq!(anycast_place(Some(15169), None).unwrap().city, "Mountain View");
        assert_eq!(
            anycast_place(Some(13335), Some((51.5074, -0.1278)))
                .unwrap()
                .city,
            "London"
        );
        assert_eq!(
            anycast_place(Some(13335), Some((37.42, -122.08)))
                .unwrap()
                .city,
            "Los Angeles"
        );
        assert_eq!(anycast_places(62041).unwrap().len(), 3);
    }
}
