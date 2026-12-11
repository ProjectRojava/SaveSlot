//! What part of the map is on screen: a centre and a scale (map units per pixel), with y pointing
//! up on the map and down on the screen. Fitting, panning and zooming are pure functions.

use geo_types::{Coord, Rect};

/// Share of the box kept free around fitted data.
const PADDING: f64 = 0.08;
/// Closest and farthest zoom, in map units per pixel.
const MIN_SCALE: f64 = 1e-9;
const MAX_SCALE: f64 = 1e9;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapView {
    pub center: Coord<f64>,
    /// Map units per pixel.
    pub scale: f64,
}

impl MapView {
    /// The view showing all of `bounds` in a `width` × `height` pixel box, with a margin. A single
    /// point (an empty box) gets a span of `point_span` map units around it.
    pub fn fit(bounds: Rect<f64>, width: f32, height: f32, point_span: f64) -> MapView {
        let (w, h) = (f64::from(width.max(1.0)), f64::from(height.max(1.0)));
        let usable = 1.0 - 2.0 * PADDING;
        let (dx, dy) = (bounds.width(), bounds.height());
        let scale = if dx <= 0.0 && dy <= 0.0 {
            point_span / w.min(h)
        } else {
            (dx / (w * usable)).max(dy / (h * usable))
        };
        MapView {
            center: bounds.center(),
            scale: scale.clamp(MIN_SCALE, MAX_SCALE),
        }
    }

    /// Screen position (pixels from the box's top left) of a map coordinate.
    pub fn to_screen(&self, c: Coord<f64>, width: f32, height: f32) -> (f32, f32) {
        (
            (f64::from(width) / 2.0 + (c.x - self.center.x) / self.scale) as f32,
            (f64::from(height) / 2.0 - (c.y - self.center.y) / self.scale) as f32,
        )
    }

    /// Map coordinate under a screen position.
    pub fn to_map(&self, x: f32, y: f32, width: f32, height: f32) -> Coord<f64> {
        Coord {
            x: self.center.x + (f64::from(x) - f64::from(width) / 2.0) * self.scale,
            y: self.center.y - (f64::from(y) - f64::from(height) / 2.0) * self.scale,
        }
    }

    /// The map rectangle on screen.
    pub fn visible(&self, width: f32, height: f32) -> Rect<f64> {
        Rect::new(
            self.to_map(0.0, height, width, height),
            self.to_map(width, 0.0, width, height),
        )
    }

    /// Move the map with the pointer: `dx`, `dy` pixels (right and down).
    pub fn pan(self, dx: f32, dy: f32) -> MapView {
        MapView {
            center: Coord {
                x: self.center.x - f64::from(dx) * self.scale,
                y: self.center.y + f64::from(dy) * self.scale,
            },
            ..self
        }
    }

    /// Zoom by `factor` (below 1 zooms in) keeping the map point under (`x`, `y`) in place.
    pub fn zoom(self, factor: f64, x: f32, y: f32, width: f32, height: f32) -> MapView {
        let anchor = self.to_map(x, y, width, height);
        let scale = (self.scale * factor).clamp(MIN_SCALE, MAX_SCALE);
        let ratio = scale / self.scale;
        MapView {
            center: Coord {
                x: anchor.x + (self.center.x - anchor.x) * ratio,
                y: anchor.y + (self.center.y - anchor.y) * ratio,
            },
            scale,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Rect<f64> {
        Rect::new(Coord { x: x0, y: y0 }, Coord { x: x1, y: y1 })
    }

    #[test]
    fn fitting_shows_all_the_data_with_a_margin() {
        let b = rect(0.0, 0.0, 1_000.0, 500.0);
        let v = MapView::fit(b, 400.0, 400.0, 1.0);
        // The wider side decides: 1000 units over 84 % of 400 px.
        assert!((v.scale - 1_000.0 / (400.0 * 0.84)).abs() < 1e-9);
        let (x0, y0) = v.to_screen(b.min(), 400.0, 400.0);
        let (x1, y1) = v.to_screen(b.max(), 400.0, 400.0);
        assert!(
            (x0 - 32.0).abs() < 0.01 && (x1 - 368.0).abs() < 0.01,
            "{x0} {x1}"
        );
        // y is up on the map, down on the screen.
        assert!(y0 > y1 && y1 > 0.0 && y0 < 400.0);
    }

    #[test]
    fn a_single_point_is_centred_with_the_given_span() {
        let p = Coord { x: 5.0, y: 7.0 };
        let v = MapView::fit(Rect::new(p, p), 200.0, 100.0, 50.0);
        assert_eq!(v.center, p);
        assert!((v.scale - 0.5).abs() < 1e-12);
        assert_eq!(v.to_screen(p, 200.0, 100.0), (100.0, 50.0));
    }

    #[test]
    fn screen_and_map_positions_round_trip() {
        let v = MapView {
            center: Coord { x: 10.0, y: -4.0 },
            scale: 0.25,
        };
        let m = v.to_map(13.0, 71.0, 300.0, 200.0);
        let (x, y) = v.to_screen(m, 300.0, 200.0);
        assert!((x - 13.0).abs() < 1e-4 && (y - 71.0).abs() < 1e-4);
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        let v = MapView {
            center: Coord { x: 0.0, y: 0.0 },
            scale: 1.0,
        };
        let before = v.to_map(30.0, 40.0, 200.0, 100.0);
        let z = v.zoom(0.5, 30.0, 40.0, 200.0, 100.0);
        assert_eq!(z.scale, 0.5);
        let after = z.to_map(30.0, 40.0, 200.0, 100.0);
        assert!((after.x - before.x).abs() < 1e-9 && (after.y - before.y).abs() < 1e-9);
    }

    #[test]
    fn panning_follows_the_pointer() {
        let v = MapView {
            center: Coord { x: 0.0, y: 0.0 },
            scale: 2.0,
        };
        let p = Coord { x: 3.0, y: 3.0 };
        let (x, y) = v.to_screen(p, 100.0, 100.0);
        let moved = v.pan(10.0, -5.0);
        assert_eq!(moved.to_screen(p, 100.0, 100.0), (x + 10.0, y - 5.0));
    }
}
