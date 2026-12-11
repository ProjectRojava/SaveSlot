//! Where everything goes, in pixels: the plot rectangle, axis ticks, one shape per series (or per
//! slice) and the hover targets. The screen and the SVG export both draw a [`ChartLayout`], so an
//! export shows what the screen shows. Series are downsampled to the plot's width first
//! ([`downsample`]), so the work here is bounded by the screen, not the row count.

use std::collections::HashSet;
use std::f32::consts::{FRAC_PI_2, TAU};

use super::scale::{
    inner_number_ticks, number_label, number_ticks, time_label, time_ticks, value_label,
};
use super::view::visible;
use super::{ChartData, ChartKind, ChartPoint, XAxis, XView, downsample};

/// Average width of a label character at the chart's 11 px font, for spacing labels.
pub const CHAR_WIDTH: f32 = 6.5;
const TOP: f32 = 10.0;
const RIGHT: f32 = 16.0;
const BOTTOM: f32 = 24.0;
/// Category labels longer than this are shortened with "…".
const MAX_LABEL_CHARS: usize = 18;
/// How far from a point the pointer may be and still hover it.
const HIT_RADIUS: f32 = 24.0;
const DOT_RADIUS: f32 = 2.5;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PlotRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl PlotRect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
}

/// A tick at a pixel position along its axis.
#[derive(Debug, Clone, PartialEq)]
pub struct Tick {
    pub pos: f32,
    pub label: String,
}

/// What to draw; `series` picks the colour (for a pie, the slice).
#[derive(Debug, Clone, PartialEq)]
pub enum LayoutShape {
    Line {
        series: usize,
        points: Vec<(f32, f32)>,
    },
    /// Filled between the line and `base` (the value 0, or the plot's bottom).
    Area {
        series: usize,
        points: Vec<(f32, f32)>,
        base: f32,
    },
    Bars {
        series: usize,
        rects: Vec<PlotRect>,
    },
    Dots {
        series: usize,
        centers: Vec<(f32, f32)>,
        radius: f32,
    },
    /// A pie slice as a polygon: the centre, then the arc.
    Wedge {
        series: usize,
        points: Vec<(f32, f32)>,
    },
}

#[derive(Debug, Clone, PartialEq)]
enum TargetArea {
    Point,
    Rect(PlotRect),
    /// Angles in radians, clockwise from 12 o'clock, and the radius.
    Wedge {
        start: f32,
        end: f32,
        radius: f32,
    },
}

/// Something the pointer can hover: a drawn point, bar or slice, with what its tooltip says.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub series: usize,
    /// Where the tooltip points (pixels).
    pub at: (f32, f32),
    /// The result row it came from.
    pub row: usize,
    pub x_label: String,
    pub value: f64,
    area: TargetArea,
}

impl Target {
    pub fn value_label(&self) -> String {
        value_label(self.value)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChartLayout {
    pub width: f32,
    pub height: f32,
    /// The plot area (empty for a pie).
    pub plot: PlotRect,
    pub x_ticks: Vec<Tick>,
    pub y_ticks: Vec<Tick>,
    pub shapes: Vec<LayoutShape>,
    /// Series names, or slice labels for a pie; their index is the colour.
    pub legend: Vec<String>,
    targets: Vec<Target>,
}

impl ChartLayout {
    /// The layout of `data` in a `width` × `height` pixel box, showing `view` of the x axis.
    pub fn new(data: &ChartData, view: XView, width: f32, height: f32) -> ChartLayout {
        if data.kind == ChartKind::Pie {
            return pie(data, width, height);
        }
        let mut layout = ChartLayout {
            width,
            height,
            plot: PlotRect::default(),
            x_ticks: Vec::new(),
            y_ticks: Vec::new(),
            shapes: Vec::new(),
            legend: data.series.iter().map(|s| s.name.clone()).collect(),
            targets: Vec::new(),
        };
        let plot_h = (height - TOP - BOTTOM).max(1.0);
        // Two points per pixel column at most, whatever the width ends up being.
        let buckets = ((width / 2.0) as usize).max(1);
        // Scatter thins by occupied pixel cells below instead: dropping a column's middle values
        // would drop dots that are visible.
        let kept: Vec<Vec<ChartPoint>> = data
            .series
            .iter()
            .map(|s| match data.kind {
                ChartKind::Scatter => visible(&s.points, view).to_vec(),
                _ => downsample(&s.points, view, buckets),
            })
            .collect();

        let in_view = |p: &&ChartPoint| p.x >= view.lo && p.x <= view.hi;
        let (mut y_lo, mut y_hi) = kept
            .iter()
            .flatten()
            .filter(in_view)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
                (lo.min(p.y), hi.max(p.y))
            });
        if !y_lo.is_finite() {
            (y_lo, y_hi) = (0.0, 1.0);
        }
        if matches!(data.kind, ChartKind::Bar | ChartKind::Area) {
            y_lo = y_lo.min(0.0);
            y_hi = y_hi.max(0.0);
        }
        let (y_ticks, y_step) = number_ticks(y_lo, y_hi, ((plot_h / 40.0) as usize).max(2));
        let (y_lo, y_hi) = (
            y_ticks.first().copied().unwrap_or(y_lo),
            y_ticks.last().copied().unwrap_or(y_hi),
        );
        let y_labels: Vec<String> = y_ticks.iter().map(|t| number_label(*t, y_step)).collect();
        let left = y_labels.iter().map(|l| label_width(l)).fold(0.0, f32::max) + 14.0;
        let plot = PlotRect {
            x: left,
            y: TOP,
            w: (width - left - RIGHT).max(1.0),
            h: plot_h,
        };
        layout.plot = plot;
        let y_span = if y_hi > y_lo { y_hi - y_lo } else { 1.0 };
        let to_y = |v: f64| plot.y + plot.h - ((v - y_lo) / y_span) as f32 * plot.h;
        let to_x = |v: f64| plot.x + ((v - view.lo) / view.span()) as f32 * plot.w;
        layout.y_ticks = y_ticks
            .iter()
            .zip(y_labels)
            .map(|(t, label)| Tick {
                pos: to_y(*t),
                label,
            })
            .collect();
        layout.x_ticks = x_ticks(&data.x_axis, view, plot.w)
            .into_iter()
            .map(|(v, label)| Tick {
                pos: to_x(v),
                label,
            })
            .collect();

        let x_label = |x: f64| match &data.x_axis {
            XAxis::Category(labels) => labels.get(x as usize).cloned().unwrap_or_default(),
            XAxis::Number => value_label(x),
            XAxis::Time => time_label(x),
        };
        let base = to_y(0.0_f64.clamp(y_lo, y_hi));
        let n = kept.len().max(1);
        for (s, points) in kept.iter().enumerate() {
            match data.kind {
                ChartKind::Line | ChartKind::Area => {
                    let line: Vec<(f32, f32)> =
                        points.iter().map(|p| (to_x(p.x), to_y(p.y))).collect();
                    for p in points.iter().filter(in_view) {
                        layout.targets.push(Target {
                            series: s,
                            at: (to_x(p.x), to_y(p.y)),
                            row: p.row,
                            x_label: x_label(p.x),
                            value: p.y,
                            area: TargetArea::Point,
                        });
                    }
                    layout.shapes.push(if data.kind == ChartKind::Area {
                        LayoutShape::Area {
                            series: s,
                            points: line,
                            base,
                        }
                    } else {
                        LayoutShape::Line {
                            series: s,
                            points: line,
                        }
                    });
                }
                ChartKind::Scatter => {
                    // One dot per occupied 2-pixel cell: more would paint over each other.
                    let mut cells = HashSet::new();
                    let mut centers = Vec::new();
                    for p in points.iter().filter(in_view) {
                        let at = (to_x(p.x), to_y(p.y));
                        if cells.insert(((at.0 / 2.0) as i32, (at.1 / 2.0) as i32)) {
                            centers.push(at);
                            layout.targets.push(Target {
                                series: s,
                                at,
                                row: p.row,
                                x_label: x_label(p.x),
                                value: p.y,
                                area: TargetArea::Point,
                            });
                        }
                    }
                    layout.shapes.push(LayoutShape::Dots {
                        series: s,
                        centers,
                        radius: DOT_RADIUS,
                    });
                }
                ChartKind::Bar => {
                    let slot = plot.w / view.span() as f32;
                    let group = slot * 0.8;
                    let bar = (group / n as f32).max(1.0);
                    let mut rects = Vec::new();
                    for p in points.iter().filter(in_view) {
                        let left = to_x(p.x) - group / 2.0 + s as f32 * bar;
                        let top = to_y(p.y).min(base);
                        let rect = PlotRect {
                            x: left,
                            y: top,
                            w: bar,
                            h: (to_y(p.y) - base).abs().max(1.0),
                        };
                        rects.push(rect);
                        layout.targets.push(Target {
                            series: s,
                            at: (left + bar / 2.0, to_y(p.y)),
                            row: p.row,
                            x_label: x_label(p.x),
                            value: p.y,
                            area: TargetArea::Rect(rect),
                        });
                    }
                    layout.shapes.push(LayoutShape::Bars { series: s, rects });
                }
                ChartKind::Pie => {}
            }
        }
        layout
    }

    /// What is under the pointer at (`x`, `y`), in the layout's pixels.
    pub fn hit(&self, x: f32, y: f32) -> Option<&Target> {
        let mut best: Option<(f32, &Target)> = None;
        for t in &self.targets {
            match &t.area {
                TargetArea::Rect(r) => {
                    // At least a few pixels wide, so thin bars can be hovered.
                    let pad = ((4.0 - r.w) / 2.0).max(0.0);
                    let wide = PlotRect {
                        x: r.x - pad,
                        w: r.w + 2.0 * pad,
                        ..*r
                    };
                    if wide.contains(x, y) {
                        return Some(t);
                    }
                }
                TargetArea::Wedge { start, end, radius } => {
                    let (dx, dy) = (x - self.width / 2.0, y - self.height / 2.0);
                    if dx.hypot(dy) <= *radius {
                        let a = (dy.atan2(dx) + FRAC_PI_2).rem_euclid(TAU);
                        if a >= *start && a < *end {
                            return Some(t);
                        }
                    }
                }
                TargetArea::Point => {
                    let d = (t.at.0 - x).hypot(t.at.1 - y);
                    if d <= HIT_RADIUS && best.is_none_or(|(b, _)| d < b) {
                        best = Some((d, t));
                    }
                }
            }
        }
        best.map(|(_, t)| t)
    }

    #[cfg(test)]
    pub(crate) fn targets(&self) -> &[Target] {
        &self.targets
    }
}

/// Estimated width of a label, for spacing.
fn label_width(label: &str) -> f32 {
    label.chars().count() as f32 * CHAR_WIDTH
}

/// A category label, shortened to [`MAX_LABEL_CHARS`].
fn short(label: &str) -> String {
    if label.chars().count() <= MAX_LABEL_CHARS {
        return label.to_string();
    }
    let mut s: String = label.chars().take(MAX_LABEL_CHARS - 1).collect();
    s.push('…');
    s
}

/// x ticks (in axis units) that fit `width` pixels without overlapping.
fn x_ticks(axis: &XAxis, view: XView, width: f32) -> Vec<(f64, String)> {
    match axis {
        XAxis::Category(labels) => {
            let first = view.lo.ceil().max(0.0) as usize;
            let last = (view.hi.floor().max(0.0) as usize).min(labels.len().saturating_sub(1));
            if labels.is_empty() || first > last {
                return Vec::new();
            }
            let shown: Vec<String> = labels[first..=last].iter().map(|l| short(l)).collect();
            let widest = shown.iter().map(|l| label_width(l)).fold(0.0, f32::max) + 12.0;
            let per_label = width / view.span() as f32;
            let every = (widest / per_label.max(0.01)).ceil().max(1.0) as usize;
            shown
                .into_iter()
                .enumerate()
                .filter(|(i, _)| (first + i).is_multiple_of(every))
                .map(|(i, l)| ((first + i) as f64, l))
                .collect()
        }
        XAxis::Number => {
            let (ticks, step) =
                inner_number_ticks(view.lo, view.hi, ((width / 80.0) as usize).max(2));
            ticks
                .into_iter()
                .map(|t| (t, number_label(t, step)))
                .collect()
        }
        XAxis::Time => time_ticks(view.lo, view.hi, ((width / 110.0) as usize).max(2)),
    }
}

/// Slices clockwise from 12 o'clock, in the data's order.
fn pie(data: &ChartData, width: f32, height: f32) -> ChartLayout {
    let labels = match &data.x_axis {
        XAxis::Category(l) => l.clone(),
        _ => Vec::new(),
    };
    let mut layout = ChartLayout {
        width,
        height,
        plot: PlotRect::default(),
        x_ticks: Vec::new(),
        y_ticks: Vec::new(),
        shapes: Vec::new(),
        legend: labels.clone(),
        targets: Vec::new(),
    };
    let Some(series) = data.series.first() else {
        return layout;
    };
    let total: f64 = series.points.iter().map(|p| p.y).sum();
    if total <= 0.0 {
        return layout;
    }
    let center = (width / 2.0, height / 2.0);
    let radius = (width.min(height) / 2.0 - 12.0).max(4.0);
    let mut start = 0.0f32;
    for (i, p) in series.points.iter().enumerate() {
        let sweep = (p.y / total) as f32 * TAU;
        let end = (start + sweep).min(TAU);
        // About one segment per 3 degrees.
        let steps = ((sweep / 0.05).ceil() as usize).max(1);
        let mut points = vec![center];
        points.extend((0..=steps).map(|k| {
            let a = start + sweep * k as f32 / steps as f32 - FRAC_PI_2;
            (center.0 + radius * a.cos(), center.1 + radius * a.sin())
        }));
        let mid = start + sweep / 2.0 - FRAC_PI_2;
        layout.targets.push(Target {
            series: i,
            at: (
                center.0 + radius * 0.6 * mid.cos(),
                center.1 + radius * 0.6 * mid.sin(),
            ),
            row: p.row,
            x_label: labels.get(i).cloned().unwrap_or_default(),
            value: p.y,
            area: TargetArea::Wedge {
                start,
                end: if i + 1 == series.points.len() {
                    TAU
                } else {
                    end
                },
                radius,
            },
        });
        layout.shapes.push(LayoutShape::Wedge { series: i, points });
        start = end;
    }
    layout
}

#[cfg(test)]
mod tests {
    use super::super::Series;
    use super::*;

    fn data(kind: ChartKind, axis: XAxis, series: Vec<Vec<(f64, f64)>>) -> ChartData {
        ChartData {
            kind,
            x_axis: axis,
            x_label: "x".into(),
            series: series
                .into_iter()
                .enumerate()
                .map(|(i, pts)| Series {
                    name: format!("s{i}"),
                    points: pts
                        .into_iter()
                        .enumerate()
                        .map(|(row, (x, y))| ChartPoint { x, y, row })
                        .collect(),
                })
                .collect(),
            skipped: 0,
            dropped_series: 0,
        }
    }

    #[test]
    fn a_line_maps_values_into_the_plot_and_hovers_the_nearest_point() {
        let d = data(
            ChartKind::Line,
            XAxis::Number,
            vec![vec![(0.0, 0.0), (5.0, 50.0), (10.0, 100.0)]],
        );
        let l = ChartLayout::new(&d, XView::full(&d), 400.0, 300.0);
        let LayoutShape::Line { points, .. } = &l.shapes[0] else {
            panic!("a line: {:?}", l.shapes)
        };
        let p = l.plot;
        assert_eq!(points[0], (p.x, p.y + p.h));
        assert_eq!(points[2], (p.x + p.w, p.y));
        let hit = l
            .hit(p.x + p.w / 2.0 + 3.0, p.y + p.h / 2.0)
            .expect("near the middle point");
        assert_eq!(
            (hit.row, hit.value_label(), hit.x_label.as_str()),
            (1, "50".into(), "5")
        );
        assert!(l.hit(p.x + p.w / 4.0, p.y).is_none(), "nothing near");
        assert_eq!(
            l.y_ticks
                .iter()
                .map(|t| t.label.as_str())
                .collect::<Vec<_>>(),
            ["0", "20", "40", "60", "80", "100"]
        );
    }

    #[test]
    fn bars_start_at_zero_and_group_side_by_side() {
        let d = data(
            ChartKind::Bar,
            XAxis::Category(vec!["a".into(), "b".into()]),
            vec![vec![(0.0, 10.0), (1.0, -5.0)], vec![(0.0, 4.0)]],
        );
        let l = ChartLayout::new(&d, XView::full(&d), 400.0, 300.0);
        let (LayoutShape::Bars { rects: r0, .. }, LayoutShape::Bars { rects: r1, .. }) =
            (&l.shapes[0], &l.shapes[1])
        else {
            panic!("bars: {:?}", l.shapes)
        };
        // A negative bar hangs below the zero line, where the positive one stands on it.
        assert!((r0[1].y - (r0[0].y + r0[0].h)).abs() < 0.01);
        // The second series sits right of the first in the same category.
        assert!((r1[0].x - (r0[0].x + r0[0].w)).abs() < 0.01);
        let t = l.hit(r1[0].x + 1.0, r1[0].y + 1.0).expect("on the bar");
        assert_eq!((t.series, t.x_label.as_str()), (1, "a"));
        assert_eq!(
            l.x_ticks
                .iter()
                .map(|t| t.label.as_str())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
    }

    #[test]
    fn category_labels_thin_out_to_fit() {
        let labels: Vec<String> = (0..1_000).map(|i| format!("label {i}")).collect();
        let pts = (0..1_000).map(|i| (i as f64, 1.0)).collect();
        let d = data(ChartKind::Bar, XAxis::Category(labels), vec![pts]);
        let l = ChartLayout::new(&d, XView::full(&d), 800.0, 300.0);
        assert!(l.x_ticks.len() < 20, "{}", l.x_ticks.len());
        assert!(l.x_ticks.windows(2).all(|w| w[1].pos - w[0].pos >= 50.0));
    }

    #[test]
    fn a_pie_covers_the_circle_and_hovers_its_slices() {
        let d = data(
            ChartKind::Pie,
            XAxis::Category(vec!["a".into(), "b".into()]),
            vec![vec![(0.0, 3.0), (1.0, 1.0)]],
        );
        let l = ChartLayout::new(&d, XView::full(&d), 200.0, 200.0);
        assert_eq!(l.shapes.len(), 2);
        assert_eq!(l.legend, ["a", "b"]);
        // "a" is three quarters, clockwise from the top: the right side is "a", the upper left "b".
        assert_eq!(l.hit(160.0, 100.0).map(|t| t.x_label.as_str()), Some("a"));
        assert_eq!(l.hit(70.0, 70.0).map(|t| t.x_label.as_str()), Some("b"));
        assert!(l.hit(1.0, 1.0).is_none(), "outside the circle");
    }

    #[test]
    fn scatter_draws_one_dot_per_occupied_cell() {
        let pts = (0..100_000)
            .map(|i| ((i % 100) as f64, (i % 7) as f64))
            .collect();
        let mut d = data(ChartKind::Scatter, XAxis::Number, vec![pts]);
        d.series[0].points.sort_by(|a, b| a.x.total_cmp(&b.x));
        let l = ChartLayout::new(&d, XView::full(&d), 800.0, 400.0);
        let LayoutShape::Dots { centers, .. } = &l.shapes[0] else {
            panic!("dots")
        };
        assert!(centers.len() <= 700, "{}", centers.len());
        assert_eq!(centers.len(), l.targets().len());
    }

    #[test]
    fn layout_work_is_bounded_by_the_width() {
        let pts = (0..100_000)
            .map(|i| (i as f64, (i as f64 * 0.01).sin()))
            .collect();
        let d = data(ChartKind::Line, XAxis::Number, vec![pts]);
        let l = ChartLayout::new(&d, XView::full(&d), 1_000.0, 400.0);
        let LayoutShape::Line { points, .. } = &l.shapes[0] else {
            panic!("a line")
        };
        assert!(points.len() <= 2_000 + 2, "{}", points.len());
    }
}
