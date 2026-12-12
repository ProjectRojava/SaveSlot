//! S20: layout crates on 200 tables / 400 references, and SVG -> PNG without GPUI.
use std::time::Instant;

use layout::backends::svg::SVGWriter;
use layout::core::base::Orientation;
use layout::core::geometry::Point;
use layout::core::style::StyleAttr;
use layout::std_shapes::shapes::{Arrow, Element, ShapeKind};
use layout::topo::layout::VisualGraph;
use saveslot_spike_diagram::{TABLES, columns, edges};

const W: f64 = 180.0;

fn size(t: usize) -> (f64, f64) {
    (W, 24.0 + 18.0 * columns(t) as f64)
}

fn main() {
    let which = std::env::args().nth(1).unwrap_or_default();
    let edges = edges();
    if which == "sugiyama" {
        let v: Vec<(u32, (f64, f64))> = (0..TABLES as u32).map(|t| (t, size(t as usize))).collect();
        let e: Vec<(u32, u32)> = edges.iter().map(|&(a, b)| (a as u32, b as u32)).collect();
        let start = Instant::now();
        let out = rust_sugiyama::from_vertices_and_edges(&v, &e, &Default::default());
        let took = start.elapsed();
        // Count overlapping boxes: the coordinates are box centres.
        let mut overlaps = 0;
        let (mut width, mut height) = (0.0f64, 0.0f64);
        for (nodes, w, h) in &out {
            width = width.max(*w);
            height = height.max(*h);
            for (i, (a, p)) in nodes.iter().enumerate() {
                for (b, q) in &nodes[i + 1..] {
                    let (sa, sb) = (size(*a), size(*b));
                    if (p.0 - q.0).abs() < (sa.0 + sb.0) / 2.0 && (p.1 - q.1).abs() < (sa.1 + sb.1) / 2.0 {
                        overlaps += 1;
                    }
                }
            }
        }
        let pts: Vec<(f64, f64)> = out.iter().flat_map(|c| c.0.iter().map(|n| n.1)).collect();
        let span = |f: fn(&(f64, f64)) -> f64| {
            pts.iter().map(f).fold(f64::MIN, f64::max) - pts.iter().map(f).fold(f64::MAX, f64::min)
        };
        println!("placed {} of {TABLES}; extent {:.0} x {:.0}", pts.len(), span(|p| p.0), span(|p| p.1));
        println!("rust-sugiyama 0.4.0: {took:?}, {} components, {width:.0} x {height:.0}, overlapping pairs {overlaps}", out.len());
    } else {
        let mut g = VisualGraph::new(Orientation::LeftToRight);
        let handles: Vec<_> = (0..TABLES)
            .map(|t| {
                let (w, h) = size(t);
                g.add_node(Element::create(
                    ShapeKind::new_box(&format!("table_{t}")),
                    StyleAttr::simple(),
                    Orientation::LeftToRight,
                    Point::new(w, h),
                ))
            })
            .collect();
        for &(a, b) in &edges {
            g.add_edge(Arrow::simple(""), handles[a], handles[b]);
        }
        let mut svg = SVGWriter::new();
        let start = Instant::now();
        g.do_it(false, false, false, &mut svg);
        let took = start.elapsed();
        let svg = svg.finalize();
        println!("layout-rs 0.1.3: {took:?}, SVG {} KiB", svg.len() / 1024);
        std::fs::create_dir_all("target/out").unwrap();
        std::fs::write("target/out/layout-rs.svg", &svg).unwrap();
        let start = Instant::now();
        let mut opt = resvg::usvg::Options::default();
        opt.fontdb_mut().load_system_fonts();
        let tree = resvg::usvg::Tree::from_str(&svg, &opt).unwrap();
        let full = tree.size();
        // A PNG no wider or taller than 8192 px.
        let scale = (8192.0 / full.width().max(full.height())).min(1.0);
        let mut px = resvg::tiny_skia::Pixmap::new(
            (full.width() * scale) as u32,
            (full.height() * scale) as u32,
        )
        .unwrap();
        resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut px.as_mut());
        px.save_png("target/out/layout-rs.png").unwrap();
        println!(
            "resvg 0.45: SVG {:.0} x {:.0} -> PNG {} x {} in {:?}, {} KiB",
            full.width(),
            full.height(),
            px.width(),
            px.height(),
            start.elapsed(),
            std::fs::metadata("target/out/layout-rs.png").unwrap().len() / 1024
        );
    }
}
