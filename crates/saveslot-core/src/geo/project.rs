//! EPSG:4326 (longitude/latitude, degrees) ↔ EPSG:3857 (Web Mercator, metres): the only
//! reprojection SaveSlot does (ADR-036 §6). Spherical formulas, as Web Mercator defines them.

use std::f64::consts::{FRAC_PI_4, PI};

use geo_types::Coord;

/// The sphere's radius Web Mercator uses (WGS 84's semi-major axis).
pub(super) const EARTH_RADIUS: f64 = 6_378_137.0;
/// Web Mercator stops here: the map is square at this latitude.
pub(super) const MAX_LATITUDE: f64 = 85.051_128_779_806_59;

/// x = longitude, y = latitude, in degrees → Web Mercator metres. Latitudes beyond ±85.05° are
/// clamped (the poles are infinitely far away in this projection).
pub fn lonlat_to_mercator(c: Coord<f64>) -> Coord<f64> {
    let lat = c.y.clamp(-MAX_LATITUDE, MAX_LATITUDE).to_radians();
    Coord {
        x: EARTH_RADIUS * c.x.to_radians(),
        y: EARTH_RADIUS * (FRAC_PI_4 + lat / 2.0).tan().ln(),
    }
}

/// Web Mercator metres → x = longitude, y = latitude, in degrees.
pub fn mercator_to_lonlat(c: Coord<f64>) -> Coord<f64> {
    Coord {
        x: (c.x / EARTH_RADIUS).to_degrees(),
        y: (2.0 * (c.y / EARTH_RADIUS).exp().atan() - PI / 2.0).to_degrees(),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn known_places_land_where_web_mercator_puts_them() {
        let origin = lonlat_to_mercator(Coord { x: 0.0, y: 0.0 });
        assert!(origin.x.abs() < 1e-9 && origin.y.abs() < 1e-9);
        // The world is a square of ±20 037 508.34 m.
        let corner = lonlat_to_mercator(Coord {
            x: 180.0,
            y: MAX_LATITUDE,
        });
        assert!(
            (corner.x - 20_037_508.342_789_244).abs() < 1e-6,
            "{corner:?}"
        );
        assert!(
            (corner.y - 20_037_508.342_789_244).abs() < 1e-3,
            "{corner:?}"
        );
        // London, against the equivalent form y = R · asinh(tan φ).
        let london = lonlat_to_mercator(Coord {
            x: -0.1276,
            y: 51.5072,
        });
        let y = EARTH_RADIUS * 51.5072f64.to_radians().tan().asinh();
        assert!((london.x - -14_204.367).abs() < 0.001, "{london:?}");
        assert!((london.y - y).abs() < 1e-6, "{london:?}");
    }

    #[test]
    fn latitudes_past_the_limit_are_clamped() {
        let pole = lonlat_to_mercator(Coord { x: 0.0, y: 90.0 });
        assert!(pole.y.is_finite());
        assert!((mercator_to_lonlat(pole).y - MAX_LATITUDE).abs() < 1e-9);
    }

    proptest! {
        #[test]
        fn projecting_there_and_back_is_the_identity(lon in -180.0f64..=180.0, lat in -85.0f64..=85.0) {
            let back = mercator_to_lonlat(lonlat_to_mercator(Coord { x: lon, y: lat }));
            prop_assert!((back.x - lon).abs() < 1e-9);
            prop_assert!((back.y - lat).abs() < 1e-9);
        }
    }
}
