//! S16: painting N map points on a GPUI canvas: one quad per point vs one path of squares.
use std::time::Instant;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, IntoElement, ParentElement as _, PathBuilder, Render, Styled as _,
    TestAppContext, Window, canvas, div, fill, point, px, rgb, size, Bounds,
};

struct View {
    pts: std::rc::Rc<Vec<(f32, f32)>>,
    as_path: bool,
}

impl Render for View {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let pts = self.pts.clone();
        let as_path = self.as_path;
        div().w(px(1600.)).h(px(900.)).child(
            canvas(|_, _, _| {}, move |b, _, w, _| {
                if as_path {
                    let mut p = PathBuilder::fill();
                    for &(x, y) in pts.iter() {
                        let o = b.origin + point(px(x * 1600.), px(y * 900.));
                        p.move_to(o);
                        p.line_to(o + point(px(3.), px(0.)));
                        p.line_to(o + point(px(3.), px(3.)));
                        p.line_to(o + point(px(0.), px(3.)));
                        p.close();
                    }
                    if let Ok(path) = p.build() {
                        w.paint_path(path, rgb(0x3366cc));
                    }
                } else {
                    for &(x, y) in pts.iter() {
                        let o = b.origin + point(px(x * 1600.), px(y * 900.));
                        w.paint_quad(fill(Bounds::new(o, size(px(3.), px(3.))), rgb(0x3366cc)));
                    }
                }
            })
            .size_full(),
        )
    }
}

#[gpui_kit::test]
fn s16_canvas_points(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    for n in [10_000usize, 100_000] {
        for as_path in [false, true] {
            let pts: Vec<(f32, f32)> = (0..n)
                .map(|i| (((i * 7919) % 10007) as f32 / 10007.0, ((i * 104_729) % 10009) as f32 / 10009.0))
                .collect();
            let pts = std::rc::Rc::new(pts);
            let window = cx.add_window(move |_, _| View { pts, as_path });
            let mut t: Vec<f64> = (0..40)
                .map(|_| {
                    window.update(cx, |_, _, cx| cx.notify()).unwrap();
                    let s = Instant::now();
                    cx.update_window(window.into(), |_, w, cx| w.render_frame(cx)).unwrap();
                    s.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            t.sort_by(|a, b| a.total_cmp(b));
            println!("S16 n={n} {}: p50={:.1}ms p95={:.1}ms", if as_path { "path" } else { "quads" }, t[20], t[38]);
        }
    }
}
