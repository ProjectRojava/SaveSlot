//! The visible x range (pan and zoom) and the per-pixel downsampling that keeps a chart's drawing
//! bounded by its width rather than its row count (ADR-036 §1).

use super::{ChartData, ChartPoint, XAxis};

/// The x range on screen, in the axis' units (a category's index for category axes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct XView {
    pub lo: f64,
    pub hi: f64,
}

/// The narrowest view, as a share of the full range, so a zoom never collapses the axis.
const MIN_SPAN: f64 = 1e-6;

impl XView {
    /// Everything: every category, or the points' x range (padded when it is a single value).
    pub fn full(data: &ChartData) -> XView {
        if let XAxis::Category(labels) = &data.x_axis {
            return XView {
                lo: -0.5,
                hi: labels.len().max(1) as f64 - 0.5,
            };
        }
        let (lo, hi) = data
            .series
            .iter()
            .flat_map(|s| s.points.first().into_iter().chain(s.points.last()))
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
                (lo.min(p.x), hi.max(p.x))
            });
        if !lo.is_finite() || !hi.is_finite() {
            return XView { lo: 0.0, hi: 1.0 };
        }
        if lo == hi {
            let pad = match data.x_axis {
                XAxis::Time => 43_200.0,
                _ => (lo.abs() * 0.05).max(1.0),
            };
            return XView {
                lo: lo - pad,
                hi: hi + pad,
            };
        }
        XView { lo, hi }
    }

    pub fn span(self) -> f64 {
        self.hi - self.lo
    }

    /// Zoom by `factor` (below 1 zooms in) keeping the x at `anchor` (0 = left edge, 1 = right)
    /// where it is, within `full`.
    pub fn zoom(self, factor: f64, anchor: f64, full: XView) -> XView {
        let anchor = anchor.clamp(0.0, 1.0);
        let span = (self.span() * factor).clamp(full.span() * MIN_SPAN, full.span());
        let at = self.lo + self.span() * anchor;
        XView {
            lo: at - span * anchor,
            hi: at - span * anchor + span,
        }
        .within(full)
    }

    /// Move by `fraction` of the visible span (positive moves right), within `full`.
    pub fn pan(self, fraction: f64, full: XView) -> XView {
        let d = self.span() * fraction;
        XView {
            lo: self.lo + d,
            hi: self.hi + d,
        }
        .within(full)
    }

    /// Shifted (not shrunk) back inside `full`.
    fn within(self, full: XView) -> XView {
        let span = self.span().min(full.span());
        let lo = self.lo.clamp(full.lo, full.hi - span);
        XView { lo, hi: lo + span }
    }
}

/// The points of `points` (in x order) inside `view`, plus the nearest one outside each edge.
pub(super) fn visible(points: &[ChartPoint], view: XView) -> &[ChartPoint] {
    let start = points.partition_point(|p| p.x < view.lo).saturating_sub(1);
    let end = (points.partition_point(|p| p.x <= view.hi) + 1).min(points.len());
    points.get(start..end).unwrap_or(&[])
}

/// The points of `points` (in x order) to draw in `view` with `buckets` pixel columns: per column
/// the first, lowest, highest and last point, in order, plus the nearest point outside each edge
/// so lines run to the border. Every kept point is a real one (its row is kept).
pub fn downsample(points: &[ChartPoint], view: XView, buckets: usize) -> Vec<ChartPoint> {
    let visible = visible(points, view);
    let buckets = buckets.max(1);
    if visible.len() <= buckets * 4 {
        return visible.to_vec();
    }
    let span = view.span();
    let bucket = |x: f64| -> usize {
        let b = ((x - view.lo) / span * buckets as f64).floor();
        b.clamp(0.0, (buckets - 1) as f64) as usize
    };
    let mut out = Vec::with_capacity(buckets * 4);
    let mut i = 0;
    while i < visible.len() {
        let b = bucket(visible[i].x);
        let mut j = i;
        let (mut lo, mut hi) = (i, i);
        while j < visible.len() && bucket(visible[j].x) == b {
            if visible[j].y < visible[lo].y {
                lo = j;
            }
            if visible[j].y > visible[hi].y {
                hi = j;
            }
            j += 1;
        }
        let mut keep = [i, lo, hi, j - 1];
        keep.sort_unstable();
        let mut last = None;
        for k in keep {
            if last != Some(k) {
                out.push(visible[k]);
                last = Some(k);
            }
        }
        i = j;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pts(n: usize) -> Vec<ChartPoint> {
        (0..n)
            .map(|i| ChartPoint {
                x: i as f64,
                y: ((i * 7919) % 1000) as f64,
                row: i,
            })
            .collect()
    }

    #[test]
    fn a_small_series_is_drawn_whole() {
        let p = pts(10);
        let v = XView { lo: 0.0, hi: 9.0 };
        assert_eq!(downsample(&p, v, 100), p);
    }

    #[test]
    fn downsampling_keeps_each_columns_extremes_and_edges() {
        let p = pts(100_000);
        let v = XView {
            lo: 0.0,
            hi: 99_999.0,
        };
        let out = downsample(&p, v, 800);
        assert!(out.len() <= 800 * 4, "{}", out.len());
        assert_eq!(out.first(), p.first());
        assert_eq!(out.last(), p.last());
        // The global extremes survive.
        let max = p.iter().map(|q| q.y).fold(f64::MIN, f64::max);
        let min = p.iter().map(|q| q.y).fold(f64::MAX, f64::min);
        assert!(out.iter().any(|q| q.y == max));
        assert!(out.iter().any(|q| q.y == min));
        // Kept points are real rows, in order.
        assert!(out.windows(2).all(|w| w[0].row < w[1].row));
        assert!(out.iter().all(|q| p[q.row] == *q));
    }

    #[test]
    fn a_zoomed_view_keeps_one_point_past_each_edge() {
        let p = pts(1_000);
        let out = downsample(
            &p,
            XView {
                lo: 100.5,
                hi: 200.5,
            },
            1_000,
        );
        assert_eq!(out.first().map(|q| q.row), Some(100));
        assert_eq!(out.last().map(|q| q.row), Some(201));
    }

    #[test]
    fn zoom_keeps_the_anchor_and_stays_inside_the_full_range() {
        let full = XView { lo: 0.0, hi: 100.0 };
        let z = full.zoom(0.5, 0.5, full);
        assert_eq!(z, XView { lo: 25.0, hi: 75.0 });
        let z = full.zoom(0.5, 0.0, full);
        assert_eq!(z, XView { lo: 0.0, hi: 50.0 });
        // Zooming out past the full range stops at it.
        assert_eq!(z.zoom(10.0, 0.3, full), full);
        // Never narrower than the minimum span.
        let tiny = (0..200).fold(full, |v, _| v.zoom(0.5, 0.5, full));
        assert!(tiny.span() >= 100.0 * MIN_SPAN * 0.999);
    }

    #[test]
    fn pan_stops_at_the_ends() {
        let full = XView { lo: 0.0, hi: 100.0 };
        let v = XView { lo: 10.0, hi: 30.0 };
        assert_eq!(v.pan(0.5, full), XView { lo: 20.0, hi: 40.0 });
        assert_eq!(v.pan(-5.0, full), XView { lo: 0.0, hi: 20.0 });
        assert_eq!(
            v.pan(50.0, full),
            XView {
                lo: 80.0,
                hi: 100.0
            }
        );
    }
}
