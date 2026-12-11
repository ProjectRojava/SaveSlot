//! SVG export of a [`ChartLayout`] (ADR-036 §4): the same shapes, ticks and legend as the screen,
//! written as text. PNG export rasterises this SVG in the app.

use std::fmt::Write as _;

use super::layout::{CHAR_WIDTH, ChartLayout, LayoutShape};

/// Colours as SVG colour strings (`#rrggbb`).
#[derive(Debug, Clone, PartialEq)]
pub struct SvgPalette {
    pub background: String,
    pub foreground: String,
    pub muted: String,
    pub grid: String,
    /// One per series, reused in turn.
    pub series: Vec<String>,
}

impl SvgPalette {
    fn series(&self, i: usize) -> &str {
        match self.series.len() {
            0 => &self.foreground,
            n => &self.series[i % n],
        }
    }
}

const LEGEND_ROW: f32 = 20.0;
const FONT: &str = r#"font-family="sans-serif" font-size="11""#;

/// The chart as an SVG document, the legend above the plot.
pub fn to_svg(layout: &ChartLayout, palette: &SvgPalette) -> String {
    let legend = legend_rows(&layout.legend, layout.width);
    let top = legend.len() as f32 * LEGEND_ROW + if legend.is_empty() { 0.0 } else { 6.0 };
    let (w, h) = (layout.width, layout.height + top);
    let mut s = String::new();
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">"#,
        w = n(w),
        h = n(h)
    );
    let _ = write!(
        s,
        r#"<rect width="100%" height="100%" fill="{}"/>"#,
        palette.background
    );
    for (row, items) in legend.iter().enumerate() {
        let y = 6.0 + row as f32 * LEGEND_ROW;
        for (x, i) in items {
            let _ = write!(
                s,
                r#"<rect x="{}" y="{}" width="10" height="10" rx="2" fill="{}"/><text x="{}" y="{}" {FONT} fill="{}">{}</text>"#,
                n(*x),
                n(y + 1.0),
                palette.series(*i),
                n(x + 14.0),
                n(y + 10.0),
                palette.foreground,
                escape(&layout.legend[*i])
            );
        }
    }
    let _ = write!(s, r#"<g transform="translate(0 {})">"#, n(top));
    let p = layout.plot;
    if p.w > 0.0 {
        for t in &layout.y_ticks {
            let _ = write!(
                s,
                r#"<line x1="{}" y1="{y}" x2="{}" y2="{y}" stroke="{}" stroke-width="1"/><text x="{}" y="{}" {FONT} fill="{}" text-anchor="end">{}</text>"#,
                n(p.x),
                n(p.x + p.w),
                palette.grid,
                n(p.x - 6.0),
                n(t.pos + 4.0),
                palette.muted,
                escape(&t.label),
                y = n(t.pos)
            );
        }
        for t in &layout.x_ticks {
            let _ = write!(
                s,
                r#"<text x="{}" y="{}" {FONT} fill="{}" text-anchor="middle">{}</text>"#,
                n(t.pos),
                n(p.y + p.h + 16.0),
                palette.muted,
                escape(&t.label)
            );
        }
        let _ = write!(
            s,
            r#"<line x1="{}" y1="{y}" x2="{}" y2="{y}" stroke="{}" stroke-width="1"/>"#,
            n(p.x),
            n(p.x + p.w),
            palette.muted,
            y = n(p.y + p.h)
        );
        let _ = write!(
            s,
            r#"<clipPath id="plot"><rect x="{}" y="{}" width="{}" height="{}"/></clipPath><g clip-path="url(#plot)">"#,
            n(p.x),
            n(p.y),
            n(p.w),
            n(p.h)
        );
    } else {
        s.push_str("<g>");
    }
    for shape in &layout.shapes {
        match shape {
            LayoutShape::Line { series, points } => {
                let _ = write!(
                    s,
                    r#"<polyline fill="none" stroke="{}" stroke-width="1.5" stroke-linejoin="round" points="{}"/>"#,
                    palette.series(*series),
                    pairs(points)
                );
            }
            LayoutShape::Area {
                series,
                points,
                base,
            } => {
                let (Some(first), Some(last)) = (points.first(), points.last()) else {
                    continue;
                };
                let mut fill = points.clone();
                fill.push((last.0, *base));
                fill.push((first.0, *base));
                let c = palette.series(*series);
                let _ = write!(
                    s,
                    r#"<polygon fill="{c}" fill-opacity="0.25" points="{}"/><polyline fill="none" stroke="{c}" stroke-width="1.5" points="{}"/>"#,
                    pairs(&fill),
                    pairs(points)
                );
            }
            LayoutShape::Bars { series, rects } => {
                for r in rects {
                    let _ = write!(
                        s,
                        r#"<rect x="{}" y="{}" width="{}" height="{}" fill="{}"/>"#,
                        n(r.x),
                        n(r.y),
                        n(r.w),
                        n(r.h),
                        palette.series(*series)
                    );
                }
            }
            LayoutShape::Dots {
                series,
                centers,
                radius,
            } => {
                for (x, y) in centers {
                    let _ = write!(
                        s,
                        r#"<circle cx="{}" cy="{}" r="{}" fill="{}"/>"#,
                        n(*x),
                        n(*y),
                        n(*radius),
                        palette.series(*series)
                    );
                }
            }
            LayoutShape::Wedge { series, points } => {
                let _ = write!(
                    s,
                    r#"<polygon fill="{}" stroke="{}" stroke-width="1" points="{}"/>"#,
                    palette.series(*series),
                    palette.background,
                    pairs(points)
                );
            }
        }
    }
    s.push_str("</g></g></svg>");
    s
}

/// Legend items per row: (x, legend index), wrapped to `width`.
fn legend_rows(legend: &[String], width: f32) -> Vec<Vec<(f32, usize)>> {
    let mut rows: Vec<Vec<(f32, usize)>> = Vec::new();
    let mut x = 8.0;
    for (i, label) in legend.iter().enumerate() {
        let w = 14.0 + label.chars().count() as f32 * CHAR_WIDTH + 16.0;
        if rows.is_empty() || (x + w > width && x > 8.0) {
            rows.push(Vec::new());
            x = 8.0;
        }
        if let Some(row) = rows.last_mut() {
            row.push((x, i));
        }
        x += w;
    }
    rows
}

/// A coordinate with at most one decimal.
fn n(v: f32) -> String {
    let s = format!("{v:.1}");
    match s.strip_suffix(".0") {
        Some("-0") => "0".into(),
        Some(whole) => whole.into(),
        None => s,
    }
}

fn pairs(points: &[(f32, f32)]) -> String {
    let mut s = String::with_capacity(points.len() * 12);
    for (i, (x, y)) in points.iter().enumerate() {
        if i > 0 {
            s.push(' ');
        }
        let _ = write!(s, "{},{}", n(*x), n(*y));
    }
    s
}

fn escape(text: &str) -> String {
    let mut s = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '<' => s.push_str("&lt;"),
            '>' => s.push_str("&gt;"),
            '&' => s.push_str("&amp;"),
            '"' => s.push_str("&quot;"),
            // Control characters are not allowed in XML 1.0.
            c if c.is_control() && c != '\t' => s.push(' '),
            c => s.push(c),
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::super::{ChartData, ChartKind, ChartPoint, Series, XAxis, XView};
    use super::*;

    fn palette() -> SvgPalette {
        SvgPalette {
            background: "#ffffff".into(),
            foreground: "#111111".into(),
            muted: "#777777".into(),
            grid: "#eeeeee".into(),
            series: vec!["#2563eb".into(), "#16a34a".into()],
        }
    }

    #[test]
    fn a_bar_chart_exports_as_this_svg() {
        let d = ChartData {
            kind: ChartKind::Bar,
            x_axis: XAxis::Category(vec!["a<b".into(), "c".into()]),
            x_label: "x".into(),
            series: vec![Series {
                name: "total".into(),
                points: vec![
                    ChartPoint {
                        x: 0.0,
                        y: 2.0,
                        row: 0,
                    },
                    ChartPoint {
                        x: 1.0,
                        y: 4.0,
                        row: 1,
                    },
                ],
            }],
            skipped: 0,
            dropped_series: 0,
        };
        let l = ChartLayout::new(&d, XView::full(&d), 200.0, 120.0);
        let svg = to_svg(&l, &palette());
        let expected = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="146" viewBox="0 0 200 146">"#,
            r##"<rect width="100%" height="100%" fill="#ffffff"/>"##,
            r##"<rect x="8" y="7" width="10" height="10" rx="2" fill="#2563eb"/><text x="22" y="16" font-family="sans-serif" font-size="11" fill="#111111">total</text>"##,
            r#"<g transform="translate(0 26)">"#,
            r##"<line x1="20.5" y1="96" x2="184" y2="96" stroke="#eeeeee" stroke-width="1"/><text x="14.5" y="100" font-family="sans-serif" font-size="11" fill="#777777" text-anchor="end">0</text>"##,
            r##"<line x1="20.5" y1="53" x2="184" y2="53" stroke="#eeeeee" stroke-width="1"/><text x="14.5" y="57" font-family="sans-serif" font-size="11" fill="#777777" text-anchor="end">2</text>"##,
            r##"<line x1="20.5" y1="10" x2="184" y2="10" stroke="#eeeeee" stroke-width="1"/><text x="14.5" y="14" font-family="sans-serif" font-size="11" fill="#777777" text-anchor="end">4</text>"##,
            r##"<text x="61.4" y="112" font-family="sans-serif" font-size="11" fill="#777777" text-anchor="middle">a&lt;b</text>"##,
            r##"<text x="143.1" y="112" font-family="sans-serif" font-size="11" fill="#777777" text-anchor="middle">c</text>"##,
            r##"<line x1="20.5" y1="96" x2="184" y2="96" stroke="#777777" stroke-width="1"/>"##,
            r#"<clipPath id="plot"><rect x="20.5" y="10" width="163.5" height="86"/></clipPath><g clip-path="url(#plot)">"#,
            r##"<rect x="28.7" y="53" width="65.4" height="43" fill="#2563eb"/>"##,
            r##"<rect x="110.4" y="10" width="65.4" height="86" fill="#2563eb"/>"##,
            "</g></g></svg>",
        );
        assert_eq!(svg, expected);
    }

    #[test]
    fn the_legend_wraps_to_the_width() {
        let names: Vec<String> = (0..10).map(|i| format!("series number {i}")).collect();
        let rows = legend_rows(&names, 300.0);
        assert!(rows.len() > 3);
        assert!(rows.iter().all(|r| !r.is_empty()));
        assert_eq!(rows.iter().map(Vec::len).sum::<usize>(), 10);
    }

    #[test]
    fn labels_are_escaped() {
        assert_eq!(escape("a<&>\"\u{7}"), "a&lt;&amp;&gt;&quot; ");
    }
}
