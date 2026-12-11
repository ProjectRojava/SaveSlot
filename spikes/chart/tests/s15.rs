//! S15: frame cost of GPUI Kit's LineChart / AreaChart / BarChart with many points.
//! "static" = same data every frame (path cache hit); "pan" = the visible window shifts every
//! frame (path rebuilt, as panning would); "hover" = mouse moves across the plot.
use std::time::Instant;

use gpui_kit::test::TestWindowExt as _;

use gpui_kit::component::chart::{AreaChart, BarChart, LineChart};
use gpui_kit::{
    AppContext as _, Context, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    TestAppContext, Window, div, point, px,
};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Line,
    Area,
    Bar,
}

struct View {
    kind: Kind,
    data: std::rc::Rc<Vec<(SharedString, f64)>>,
    window_len: usize,
    offset: usize,
}

impl Render for View {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let end = (self.offset + self.window_len).min(self.data.len());
        // Index data, as the app would hand the chart row indices into its own buffer.
        let slice: Vec<usize> = (self.offset..end).collect();
        let (dx, dy) = (self.data.clone(), self.data.clone());
        let chart = match self.kind {
            Kind::Line => LineChart::new(slice)
                .x({ let dx = dx.clone(); move |&i: &usize| dx[i].0.clone() })
                .y({ let dy = dy.clone(); move |&i: &usize| dy[i].1 })
                .appear(false)
                .tick_margin(5_000)
                .into_any_element(),
            Kind::Area => AreaChart::new(slice)
                .x({ let dx = dx.clone(); move |&i: &usize| dx[i].0.clone() })
                .y({ let dy = dy.clone(); move |&i: &usize| dy[i].1 })
                .appear(false)
                .tick_margin(5_000)
                .into_any_element(),
            Kind::Bar => BarChart::new(slice)
                .band(move |&i: &usize| dx[i].0.clone())
                .value(move |&i: &usize| dy[i].1)
                .appear(false)
                .tick_margin(5_000)
                .into_any_element(),
        };
        div().w(px(1600.)).h(px(900.)).child(chart)
    }
}

fn pct(times: &mut [f64]) -> (f64, f64, f64) {
    times.sort_by(|a, b| a.total_cmp(b));
    let p = |q: f64| times[((times.len() as f64 - 1.0) * q) as usize];
    (p(0.5), p(0.95), times[times.len() - 1])
}

fn measure(cx: &mut TestAppContext, kind: Kind, n: usize) {
    let data: Vec<(SharedString, f64)> = (0..n + n / 10)
        .map(|i| (SharedString::from(format!("2026-01-01 {i}")), ((i as f64) * 0.01).sin() * 100.0))
        .collect();
    let data = std::rc::Rc::new(data);
    let window = cx.add_window(move |_, _| View { kind, data, window_len: n, offset: 0 });
    let render = |cx: &mut TestAppContext| {
        let t = Instant::now();
        cx.update_window(window.into(), |_, w, cx| w.render_frame(cx)).unwrap();
        t.elapsed().as_secs_f64() * 1000.0
    };
    let first = render(cx);
    let mut stat: Vec<f64> = (0..60)
        .map(|_| {
            window.update(cx, |_, _, cx| cx.notify()).unwrap();
            render(cx)
        })
        .collect();
    let mut pan: Vec<f64> = (0..60)
        .map(|i| {
            window.update(cx, |v, _, cx| {
                v.offset = (i * n / 600).min(n / 10);
                cx.notify();
            })
            .unwrap();
            render(cx)
        })
        .collect();
    let mut hover: Vec<f64> = (0..60)
        .map(|i| {
            let t = Instant::now();
            cx.update_window(window.into(), |_, w, cx| {
                w.simulate_mouse_move(point(px(60. + i as f32 * 25.), px(400.)), cx);
                w.render_frame(cx);
            })
            .unwrap();
            t.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    let (s50, s95, _) = pct(&mut stat);
    let (p50, p95, pmax) = pct(&mut pan);
    let (h50, h95, _) = pct(&mut hover);
    println!(
        "S15 {:?} n={n}: first={first:.1}ms | static p50={s50:.1} p95={s95:.1} | pan p50={p50:.1} p95={p95:.1} max={pmax:.1} | hover p50={h50:.1} p95={h95:.1}",
        match kind { Kind::Line => "line", Kind::Area => "area", Kind::Bar => "bar" }
    );
}

#[gpui_kit::test]
fn s15_chart_scale(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    for kind in [Kind::Line, Kind::Area, Kind::Bar] {
        for n in [1_000, 10_000, 100_000] {
            measure(cx, kind, n);
        }
    }
}
