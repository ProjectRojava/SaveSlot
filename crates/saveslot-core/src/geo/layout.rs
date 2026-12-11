//! Features in pixels for one view: features outside the view are culled, lines and rings drop
//! vertices that fall within a pixel of the previous one, and points are binned to one per
//! occupied 2-pixel cell, so the work stays bounded by the screen, not the row count (ADR-036 §6).
//! Hit testing uses the same geometry.

use std::collections::HashSet;

use geo_types::Coord;

use super::{Feature, GeoData, MapView, Shape};

/// How far from a dot or a line the pointer may be and still hover it.
const POINT_HIT: f32 = 7.0;
const LINE_HIT: f32 = 4.0;
/// Pixels beyond the box still laid out, so shapes crossing the edge are drawn whole.
const MARGIN: f32 = 4.0;

/// A line or polygon on screen, with the index of its feature in [`GeoData::features`].
#[derive(Debug, Clone, PartialEq)]
pub enum MapShape {
    Line {
        feature: usize,
        points: Vec<(f32, f32)>,
    },
    Polygon {
        feature: usize,
        rings: Vec<Vec<(f32, f32)>>,
    },
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct GeoLayout {
    pub width: f32,
    pub height: f32,
    /// Polygons first, then lines, in feature order: the order to paint.
    pub shapes: Vec<MapShape>,
    /// Point positions, one per occupied cell, with their feature.
    pub dots: Vec<(f32, f32, usize)>,
}

impl GeoLayout {
    pub fn new(data: &GeoData, view: &MapView, width: f32, height: f32) -> GeoLayout {
        let mut layout = GeoLayout {
            width,
            height,
            ..GeoLayout::default()
        };
        let area = view.visible(width + 2.0 * MARGIN, height + 2.0 * MARGIN);
        let mut lines = Vec::new();
        let mut cells = HashSet::new();
        for (i, f) in data.features.iter().enumerate() {
            let b = f.bbox;
            if b.max().x < area.min().x
                || b.min().x > area.max().x
                || b.max().y < area.min().y
                || b.min().y > area.max().y
            {
                continue;
            }
            for s in &f.shapes {
                match s {
                    Shape::Point(c) => {
                        let (x, y) = view.to_screen(*c, width, height);
                        if cells.insert(((x / 2.0).floor() as i32, (y / 2.0).floor() as i32)) {
                            layout.dots.push((x, y, i));
                        }
                    }
                    Shape::Line(l) => lines.push(MapShape::Line {
                        feature: i,
                        points: simplify(l, view, width, height),
                    }),
                    Shape::Polygon(rings) => layout.shapes.push(MapShape::Polygon {
                        feature: i,
                        rings: rings
                            .iter()
                            .map(|r| simplify(r, view, width, height))
                            .collect(),
                    }),
                }
            }
        }
        layout.shapes.extend(lines);
        layout
    }

    /// The feature under (`x`, `y`): the nearest dot, else a line, else the topmost polygon.
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        let dot = self
            .dots
            .iter()
            .map(|(dx, dy, f)| ((dx - x).hypot(dy - y), *f))
            .filter(|(d, _)| *d <= POINT_HIT)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, f)) = dot {
            return Some(f);
        }
        let line = self.shapes.iter().rev().find_map(|s| match s {
            MapShape::Line { feature, points } => points
                .windows(2)
                .any(|w| segment_distance((x, y), w[0], w[1]) <= LINE_HIT)
                .then_some(*feature),
            MapShape::Polygon { .. } => None,
        });
        line.or_else(|| {
            self.shapes.iter().rev().find_map(|s| match s {
                MapShape::Polygon { feature, rings } => {
                    // Even-odd over all rings: a point in a hole is outside.
                    let inside = !rings
                        .iter()
                        .filter(|r| contains(r, (x, y)))
                        .count()
                        .is_multiple_of(2);
                    inside.then_some(*feature)
                }
                MapShape::Line { .. } => None,
            })
        })
    }
}

/// One feature in pixels, for drawing a selection over the layout.
pub fn feature_on_screen(
    feature: &Feature,
    index: usize,
    view: &MapView,
    width: f32,
    height: f32,
) -> (Vec<(f32, f32)>, Vec<MapShape>) {
    let mut dots = Vec::new();
    let mut shapes = Vec::new();
    for s in &feature.shapes {
        match s {
            Shape::Point(c) => dots.push(view.to_screen(*c, width, height)),
            Shape::Line(l) => shapes.push(MapShape::Line {
                feature: index,
                points: simplify(l, view, width, height),
            }),
            Shape::Polygon(rings) => shapes.push(MapShape::Polygon {
                feature: index,
                rings: rings
                    .iter()
                    .map(|r| simplify(r, view, width, height))
                    .collect(),
            }),
        }
    }
    (dots, shapes)
}

/// Screen points, without vertices less than a pixel from the last kept one (the last vertex is
/// always kept, so lines end where they should).
fn simplify(coords: &[Coord<f64>], view: &MapView, width: f32, height: f32) -> Vec<(f32, f32)> {
    let mut out: Vec<(f32, f32)> = Vec::new();
    let last = coords.len().saturating_sub(1);
    for (i, c) in coords.iter().enumerate() {
        let p = view.to_screen(*c, width, height);
        match out.last() {
            Some(q) if i != last && (p.0 - q.0).abs() < 1.0 && (p.1 - q.1).abs() < 1.0 => {}
            _ => out.push(p),
        }
    }
    out
}

fn segment_distance(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0)
    };
    (p.0 - (a.0 + t * dx)).hypot(p.1 - (a.1 + t * dy))
}

/// Ray casting.
fn contains(ring: &[(f32, f32)], p: (f32, f32)) -> bool {
    let mut inside = false;
    let n = ring.len();
    for i in 0..n {
        let (a, b) = (ring[i], ring[(i + n - 1) % n]);
        if (a.1 > p.1) != (b.1 > p.1) && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0 {
            inside = !inside;
        }
    }
    inside
}

#[cfg(test)]
mod tests {
    use geo_types::Rect;

    use super::super::Space;
    use super::*;

    fn feature(row: usize, shapes: Vec<Shape>) -> Feature {
        let coords: Vec<Coord<f64>> = shapes
            .iter()
            .flat_map(|s| match s {
                Shape::Point(c) => vec![*c],
                Shape::Line(l) => l.clone(),
                Shape::Polygon(r) => r.iter().flatten().copied().collect(),
            })
            .collect();
        let lo = coords.iter().fold(coords[0], |a, c| Coord {
            x: a.x.min(c.x),
            y: a.y.min(c.y),
        });
        let hi = coords.iter().fold(coords[0], |a, c| Coord {
            x: a.x.max(c.x),
            y: a.y.max(c.y),
        });
        Feature {
            row,
            shapes,
            bbox: Rect::new(lo, hi),
        }
    }

    fn c(x: f64, y: f64) -> Coord<f64> {
        Coord { x, y }
    }

    fn data(features: Vec<Feature>) -> GeoData {
        GeoData {
            features,
            space: Space::Planar(None),
            bounds: None,
            skipped: 0,
            empty: 0,
            other_srid: 0,
        }
    }

    /// 1 map unit per pixel, map (0, 0) at the box's centre (100, 100).
    fn view() -> MapView {
        MapView {
            center: c(0.0, 0.0),
            scale: 1.0,
        }
    }

    #[test]
    fn hovering_finds_points_lines_and_polygons_but_not_holes() {
        let square = |r: f64| vec![c(-r, -r), c(r, -r), c(r, r), c(-r, r)];
        let d = data(vec![
            feature(0, vec![Shape::Polygon(vec![square(50.0), square(10.0)])]),
            feature(1, vec![Shape::Line(vec![c(-80.0, 80.0), c(80.0, 80.0)])]),
            feature(2, vec![Shape::Point(c(30.0, 30.0))]),
        ]);
        let l = GeoLayout::new(&d, &view(), 200.0, 200.0);
        // Map (30, 30) is screen (130, 70).
        assert_eq!(l.hit(132.0, 71.0), Some(2));
        // The line at map y = 80 is screen y = 20.
        assert_eq!(l.hit(150.0, 22.0), Some(1));
        assert_eq!(l.hit(100.0 + 40.0, 100.0 + 5.0), Some(0), "in the ring");
        assert_eq!(l.hit(100.0, 100.0), None, "in the hole");
        assert_eq!(l.hit(5.0, 195.0), None);
    }

    #[test]
    fn features_outside_the_view_are_not_laid_out() {
        let d = data(vec![
            feature(0, vec![Shape::Point(c(0.0, 0.0))]),
            feature(1, vec![Shape::Point(c(5_000.0, 0.0))]),
            feature(2, vec![Shape::Line(vec![c(900.0, 0.0), c(950.0, 0.0)])]),
        ]);
        let l = GeoLayout::new(&d, &view(), 200.0, 200.0);
        assert_eq!(l.dots.len(), 1);
        assert!(l.shapes.is_empty());
    }

    #[test]
    fn many_points_bin_to_occupied_cells() {
        let pts = (0..100_000)
            .map(|i| feature(i, vec![Shape::Point(c((i % 50) as f64, (i % 37) as f64))]))
            .collect();
        let l = GeoLayout::new(&data(pts), &view(), 200.0, 200.0);
        assert!(l.dots.len() <= 50 * 37, "{}", l.dots.len());
    }

    #[test]
    fn a_dense_line_keeps_about_one_vertex_per_pixel_and_its_ends() {
        let line: Vec<Coord<f64>> = (0..10_000)
            .map(|i| c(i as f64 * 0.01 - 50.0, 0.0))
            .collect();
        let d = data(vec![feature(0, vec![Shape::Line(line)])]);
        let l = GeoLayout::new(&d, &view(), 200.0, 200.0);
        let MapShape::Line { points, .. } = &l.shapes[0] else {
            panic!("a line")
        };
        assert!(points.len() <= 102, "{}", points.len());
        assert_eq!(points.first(), Some(&(50.0, 100.0)));
        assert!((points.last().unwrap().0 - 149.99).abs() < 0.01);
    }
}
