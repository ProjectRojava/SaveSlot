//! The opt-in tile layer (ADR-036 §6, ADR-048): which XYZ ("slippy map") tiles cover a Web
//! Mercator view, where each goes on screen, and the URL from the user's template. Nothing here
//! fetches anything; the app fetches only when the user turned tiles on and gave a template.

use std::f64::consts::PI;

use geo_types::Coord;

use super::MapView;
use super::project::EARTH_RADIUS;

/// Pixels per tile side, as every XYZ tile server serves them.
pub const TILE_SIZE: f64 = 256.0;
/// Deepest zoom level asked for (most public servers stop at 19).
const MAX_ZOOM: u8 = 19;
/// Tiles drawn at most, whatever the window size.
const MAX_TILES: usize = 96;

/// One tile and its place on screen (pixels from the box's top left).
#[derive(Debug, Clone, PartialEq)]
pub struct Tile {
    pub z: u8,
    /// Wrapped into `0..2^z`, ready for the URL.
    pub x: u32,
    pub y: u32,
    pub left: f32,
    pub top: f32,
    pub size: f32,
}

/// Whether `template` is a usable tile URL: `http(s)://` with `{z}`, `{x}` and `{y}`.
pub fn valid_tile_template(template: &str) -> bool {
    let t = template.trim();
    (t.starts_with("https://") || t.starts_with("http://"))
        && ["{z}", "{x}", "{y}"].iter().all(|p| t.contains(p))
        && !t.chars().any(char::is_whitespace)
}

/// The URL of a tile, or `None` for an unusable template.
pub fn tile_url(template: &str, tile: &Tile) -> Option<String> {
    valid_tile_template(template).then(|| {
        template
            .trim()
            .replace("{z}", &tile.z.to_string())
            .replace("{x}", &tile.x.to_string())
            .replace("{y}", &tile.y.to_string())
    })
}

/// The tiles covering `view` in a `width` × `height` box, at the zoom level whose tiles are
/// closest to their natural size. Empty when the view would need more than a sensible number.
pub fn tiles(view: &MapView, width: f32, height: f32) -> Vec<Tile> {
    let world = 2.0 * PI * EARTH_RADIUS;
    let z = (world / (TILE_SIZE * view.scale))
        .log2()
        .round()
        .clamp(0.0, f64::from(MAX_ZOOM)) as u8;
    let n = 1u32 << z;
    let tile_world = world / f64::from(n);
    let size = (tile_world / view.scale) as f32;
    let area = view.visible(width, height);
    let half = world / 2.0;
    // Tile columns from the left edge of the world, rows from its top edge.
    // A far edge exactly on a tile boundary does not need the next tile.
    let col = |x: f64| (x + half) / tile_world;
    let row = |y: f64| (half - y) / tile_world;
    let (c0, c1) = (
        col(area.min().x).floor() as i64,
        col(area.max().x).ceil() as i64 - 1,
    );
    let (r0, r1) = (
        (row(area.max().y).floor() as i64).max(0),
        (row(area.min().y).ceil() as i64 - 1).min(i64::from(n) - 1),
    );
    if c1 < c0 || r1 < r0 || ((c1 - c0 + 1) * (r1 - r0 + 1)) as usize > MAX_TILES {
        return Vec::new();
    }
    let mut out = Vec::new();
    for r in r0..=r1 {
        for c in c0..=c1 {
            let corner = Coord {
                x: c as f64 * tile_world - half,
                y: half - r as f64 * tile_world,
            };
            let (left, top) = view.to_screen(corner, width, height);
            out.push(Tile {
                z,
                // The world repeats sideways.
                x: c.rem_euclid(i64::from(n)) as u32,
                y: r as u32,
                left,
                top,
                size,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_need_a_scheme_and_all_three_placeholders() {
        assert!(valid_tile_template(
            "https://tile.example.org/{z}/{x}/{y}.png"
        ));
        assert!(!valid_tile_template("tile.example.org/{z}/{x}/{y}.png"));
        assert!(!valid_tile_template("https://tile.example.org/{z}/{x}.png"));
        assert!(!valid_tile_template("file:///{z}/{x}/{y}"));
        assert!(!valid_tile_template(""));
        let t = Tile {
            z: 3,
            x: 4,
            y: 2,
            left: 0.0,
            top: 0.0,
            size: 256.0,
        };
        assert_eq!(
            tile_url("https://t.example/{z}/{x}/{y}.png?k=1", &t).as_deref(),
            Some("https://t.example/3/4/2.png?k=1")
        );
        assert_eq!(tile_url("nope", &t), None);
    }

    #[test]
    fn the_whole_world_at_zoom_zero_is_one_tile() {
        let world = 2.0 * PI * EARTH_RADIUS;
        let v = MapView {
            center: Coord { x: 0.0, y: 0.0 },
            scale: world / 256.0,
        };
        let t = tiles(&v, 256.0, 256.0);
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].z, t[0].x, t[0].y), (0, 0, 0));
        assert!((t[0].left).abs() < 0.01 && (t[0].top).abs() < 0.01);
        assert!((t[0].size - 256.0).abs() < 0.01);
    }

    #[test]
    fn a_closer_view_picks_a_deeper_level_and_covers_the_box() {
        let world = 2.0 * PI * EARTH_RADIUS;
        // Zoom 2 is 1024 px wide: the view below shows its top-left quarter-ish.
        let v = MapView {
            center: Coord {
                x: -world / 4.0,
                y: world / 4.0,
            },
            scale: world / 1024.0,
        };
        let t = tiles(&v, 512.0, 512.0);
        assert!(t.iter().all(|t| t.z == 2));
        assert_eq!(t.len(), 4);
        let mut xy: Vec<(u32, u32)> = t.iter().map(|t| (t.x, t.y)).collect();
        xy.sort();
        assert_eq!(xy, [(0, 0), (0, 1), (1, 0), (1, 1)]);
        // Panned past the date line, columns wrap.
        let east = MapView {
            center: Coord {
                x: world / 2.0,
                y: 0.0,
            },
            ..v
        };
        assert!(tiles(&east, 512.0, 512.0).iter().any(|t| t.x == 0));
    }
}
