//! S19: a real window drawing 200 table boxes and 400 orthogonal edges on a GPUI canvas element,
//! panning and zooming every frame. Three 4 s passes: everything visible, 1:1 panning, zoom sweep.
//! Prints frame intervals and the time spent in the paint callback, then quits.
use std::{cell::RefCell, rc::Rc, time::Instant};

use gpui_kit::{
    App, AppContext as _, Bounds, Context, IntoElement, ParentElement as _, Pixels, Point, Render,
    SharedString, Styled as _, TextAlign, TextRun, Window, canvas, div, fill, point, px, rgb, size,
};
use saveslot_spike_diagram::{TABLES, columns, edges};

const W: f32 = 180.0;
const HEADER: f32 = 24.0;
const ROW: f32 = 18.0;

#[derive(Clone, Copy)]
struct Table {
    x: f32,
    y: f32,
    h: f32,
}

#[derive(Default)]
struct Stats {
    stamps: Vec<Instant>,
    paint_ms: Vec<f64>,
    hit_us: Vec<f64>,
    boxes: usize,
    texts: usize,
    segments: usize,
}

struct View {
    tables: Rc<Vec<Table>>,
    edges: Rc<Vec<(usize, usize)>>,
    stats: Rc<RefCell<Stats>>,
    start: Instant,
    pass: usize,
}

fn text(s: String, at: Point<Pixels>, size_px: f32, window: &mut Window, cx: &mut App) {
    let s = SharedString::from(s);
    let run = TextRun {
        len: s.len(),
        font: window.text_style().font(),
        color: rgb(0x202020).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(s, px(size_px), &[run], None);
    let _ = line.paint(at, px(size_px * 1.25), TextAlign::Left, None, window, cx);
}

#[allow(clippy::too_many_arguments)]
fn paint(
    tables: &[Table],
    edges: &[(usize, usize)],
    stats: &mut Stats,
    bounds: Bounds<Pixels>,
    zoom: f32,
    pan: (f32, f32),
    window: &mut Window,
    cx: &mut App,
) {
    let (vw, vh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let to = |x: f32, y: f32| ((x - pan.0) * zoom, (y - pan.1) * zoom);
    let visible = |x: f32, y: f32, w: f32, h: f32| x < vw && y < vh && x + w > 0.0 && y + h > 0.0;
    let quad = |x: f32, y: f32, w: f32, h: f32, color: u32, window: &mut Window| {
        let at = bounds.origin + point(px(x), px(y));
        window.paint_quad(fill(Bounds::new(at, size(px(w), px(h))), rgb(color)));
    };
    for &(a, b) in edges {
        let (a, b) = (tables[a], tables[b]);
        let (ax, ay) = to(a.x + W, a.y + HEADER / 2.0);
        let (bx, by) = to(b.x, b.y + HEADER / 2.0);
        let mid = (ax + bx) / 2.0;
        if !visible(ax.min(bx), ay.min(by), (ax - bx).abs() + 1.0, (ay - by).abs() + 1.0) {
            continue;
        }
        quad(ax.min(mid), ay, (mid - ax).abs(), 1.0, 0x8090a0, window);
        quad(mid, ay.min(by), 1.0, (by - ay).abs(), 0x8090a0, window);
        quad(mid.min(bx), by, (bx - mid).abs(), 1.0, 0x8090a0, window);
        stats.segments += 3;
    }
    for (i, t) in tables.iter().enumerate() {
        let (x, y) = to(t.x, t.y);
        let (w, h) = (W * zoom, t.h * zoom);
        if !visible(x, y, w, h) {
            continue;
        }
        stats.boxes += 1;
        quad(x, y, w, h, 0xe8ecf2, window);
        quad(x, y, w, HEADER * zoom, 0xb8c8e0, window);
        // Below a third of full size nothing is legible; below 0.6 names only.
        if zoom >= 0.33 {
            let at = bounds.origin + point(px(x + 6.0 * zoom), px(y + 4.0 * zoom));
            text(format!("table_{i}"), at, 12.0 * zoom, window, cx);
            stats.texts += 1;
        }
        if zoom >= 0.6 {
            for c in 0..columns(i) {
                let cy = y + (HEADER + ROW * c as f32) * zoom;
                if cy > vh || cy + ROW * zoom < 0.0 {
                    continue;
                }
                let at = bounds.origin + point(px(x + 6.0 * zoom), px(cy + 2.0 * zoom));
                text(format!("column_{c}  integer"), at, 11.0 * zoom, window, cx);
                stats.texts += 1;
            }
        }
    }
}

const PASSES: [&str; 3] = ["fit all", "pan at 1:1", "zoom sweep"];

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut t = self.start.elapsed().as_secs_f32();
        if t > 4.0 {
            let st = std::mem::take(&mut *self.stats.borrow_mut());
            let pct = |mut v: Vec<f64>| {
                v.sort_by(f64::total_cmp);
                let n = v.len().max(1);
                (v.get(n / 2).copied().unwrap_or(0.0), v.get(n * 95 / 100).copied().unwrap_or(0.0), v.last().copied().unwrap_or(0.0))
            };
            let frames = st.stamps.len().max(1);
            let gaps: Vec<f64> = st.stamps.windows(2).map(|w| (w[1] - w[0]).as_secs_f64() * 1000.0).collect();
            let (a, b, c) = pct(gaps);
            let (d, e, f) = pct(st.paint_ms);
            let (g, h, _) = pct(st.hit_us);
            println!(
                "{}: {frames} frames; interval p50 {a:.1} p95 {b:.1} max {c:.1} ms; paint p50 {d:.1} p95 {e:.1} max {f:.1} ms; \
                 per frame {} boxes, {} texts, {} segments; hit test p50 {g:.1} p95 {h:.1} us; viewport {:?}",
                PASSES[self.pass], st.boxes / frames, st.texts / frames, st.segments / frames, window.viewport_size()
            );
            self.pass += 1;
            self.start = Instant::now();
            t = 0.0;
            if self.pass == PASSES.len() {
                cx.quit();
                self.pass = 0;
            }
        }
        window.request_animation_frame();
        let (tables, edges, stats, pass) = (self.tables.clone(), self.edges.clone(), self.stats.clone(), self.pass);
        let max_x = tables.iter().map(|t| t.x + W).fold(0.0, f32::max);
        let max_y = tables.iter().map(|t| t.y + t.h).fold(0.0, f32::max);
        div().size_full().child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, cx| {
                    let (vw, vh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                    let fit = (vw / max_x).min(vh / max_y);
                    let (zoom, pan) = match pass {
                        0 => (fit, ((t * 3.0).sin() * 20.0, (t * 2.0).cos() * 20.0)),
                        1 => {
                            // Sweep along the fullest layer, so tables stay on screen.
                            let row = tables
                                .iter()
                                .map(|r| (tables.iter().filter(|o| (o.y - r.y).abs() < vh / 2.0).count(), r.y))
                                .max_by_key(|r| r.0)
                                .map_or(0.0, |r| r.1);
                            (1.0, (t / 4.0 * (max_x - vw).max(0.0), row - vh / 3.0 + (t * 2.0).sin() * 100.0))
                        }
                        _ => {
                            let z = fit * (1.0 / fit).powf((t / 4.0 * std::f32::consts::PI).sin().abs());
                            (z, (max_x / 2.0 - vw / z / 2.0, max_y / 2.0 - vh / z / 2.0))
                        }
                    };
                    let mut st = stats.borrow_mut();
                    st.stamps.push(Instant::now());
                    let began = Instant::now();
                    paint(&tables, &edges, &mut st, bounds, zoom, pan, window, cx);
                    st.paint_ms.push(began.elapsed().as_secs_f64() * 1000.0);
                    let began = Instant::now();
                    let p = (pan.0 + vw / 2.0 / zoom, pan.1 + vh / 2.0 / zoom);
                    let hit = tables.iter().rposition(|b| p.0 >= b.x && p.0 < b.x + W && p.1 >= b.y && p.1 < b.y + b.h);
                    std::hint::black_box(hit);
                    st.hit_us.push(began.elapsed().as_secs_f64() * 1e6);
                },
            )
            .size_full(),
        )
    }
}

fn main() {
    let edges = edges();
    let sizes: Vec<(u32, (f64, f64))> = (0..TABLES as u32)
        .map(|t| (t, (f64::from(W), f64::from(HEADER + ROW * columns(t as usize) as f32))))
        .collect();
    let pairs: Vec<(u32, u32)> = edges.iter().map(|&(a, b)| (a as u32, b as u32)).collect();
    let mut tables = vec![Table { x: 0.0, y: 0.0, h: 0.0 }; TABLES];
    // Components come laid out from the same origin; stack them.
    let mut below = 0.0f64;
    for (nodes, _, _) in rust_sugiyama::from_vertices_and_edges(&sizes, &pairs, &Default::default()) {
        let low = |f: fn(&(f64, f64)) -> f64| nodes.iter().map(|n| f(&n.1)).fold(f64::MAX, f64::min);
        let (x0, y0) = (low(|p| p.0), low(|p| p.1));
        let mut bottom = below;
        for &(i, (x, y)) in &nodes {
            let h = sizes[i].1.1;
            let top = y - y0 + below;
            tables[i] = Table { x: (x - x0) as f32, y: top as f32, h: h as f32 };
            bottom = bottom.max(top + h);
        }
        below = bottom + 60.0;
    }
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        gpui_kit::open_window(Default::default(), cx, move |_, cx| {
            cx.new(|_| View {
                tables: Rc::new(tables),
                edges: Rc::new(edges),
                stats: Default::default(),
                start: Instant::now(),
                pass: 0,
            })
        })
        .expect("a window opens");
    });
}
