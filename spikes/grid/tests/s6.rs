use gpui_kit::test::TestWindowExt as _;
use std::{cell::Cell, ops::Range, rc::Rc, time::Instant};

use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableState};
use gpui_kit::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, Window, div, px,
};

struct Synth {
    cols: Vec<Column>,
    rows: usize,
    tds: Rc<Cell<usize>>,
    visible_rows: Rc<Cell<(usize, usize)>>,
    visible_cols: Rc<Cell<(usize, usize)>>,
}

impl TableDelegate for Synth {
    fn columns_count(&self, _: &App) -> usize {
        self.cols.len()
    }
    fn rows_count(&self, _: &App) -> usize {
        self.rows
    }
    fn column(&self, ix: usize, _: &App) -> Column {
        self.cols[ix].clone()
    }
    fn render_th(&mut self, ix: usize, _: &mut Window, _: &mut Context<TableState<Self>>) -> impl IntoElement {
        // Custom header content: name + dimmed type + key marker. Proves a per-column render hook.
        div().flex().gap_1().child(format!("col{ix}")).child("int4").child(if ix == 0 { "PK" } else { "" })
    }
    fn render_td(&mut self, r: usize, c: usize, _: &mut Window, _: &mut Context<TableState<Self>>) -> impl IntoElement {
        self.tds.set(self.tds.get() + 1);
        div().child(format!("r{r}c{c}"))
    }
    fn visible_rows_changed(&mut self, v: Range<usize>, _: &mut Window, _: &mut Context<TableState<Self>>) {
        self.visible_rows.set((v.start, v.end));
    }
    fn visible_columns_changed(&mut self, v: Range<usize>, _: &mut Window, _: &mut Context<TableState<Self>>) {
        self.visible_cols.set((v.start, v.end));
    }
}

struct View(Entity<TableState<Synth>>);
impl Render for View {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(DataTable::new(&self.0))
    }
}

fn rss_mb() -> f64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("VmRSS")).map(str::to_owned))
        .and_then(|l| l.split_whitespace().nth(1).and_then(|n| n.parse::<f64>().ok()))
        .map_or(0.0, |kb| kb / 1024.0)
}

fn measure(cx: &mut TestAppContext, rows: usize, ncols: usize) {
    let tds = Rc::new(Cell::new(0));
    let vr = Rc::new(Cell::new((0, 0)));
    let vc = Rc::new(Cell::new((0, 0)));
    let cols: Vec<Column> =
        (0..ncols).map(|i| Column::new(format!("c{i}"), format!("col{i}")).width(px(120.))).collect();
    let (tds2, vr2, vc2) = (tds.clone(), vr.clone(), vc.clone());
    let before = rss_mb();
    let window = cx.add_window(move |window, cx| {
        let state = cx.new(|cx| {
            TableState::new(Synth { cols, rows, tds: tds2, visible_rows: vr2, visible_cols: vc2 }, window, cx)
                .cell_selectable(true)
        });
        View(state)
    });
    let state = window.read_with(cx, |v, _| v.0.clone()).unwrap();
    let mut times = Vec::new();
    let mut max_tds = 0;
    for i in 0..300usize {
        tds.set(0);
        let t = Instant::now();
        state.update(cx, |s, cx| {
            s.scroll_to_row((i * rows / 300).min(rows - 1), cx);
            s.scroll_to_col((i * 7) % ncols, cx);
        });
        cx.update_window(window.into(), |_, w, cx| w.render_frame(cx)).unwrap();
        times.push(t.elapsed().as_secs_f64() * 1000.0);
        max_tds = max_tds.max(tds.get());
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p = |q: f64| times[((times.len() as f64 - 1.0) * q) as usize];
    println!(
        "S6 rows={rows} cols={ncols}: frame p50={:.2}ms p95={:.2}ms max={:.2}ms | max render_td per frame={max_tds} | visible rows={:?} cols={:?} | RSS +{:.0} MB",
        p(0.5), p(0.95), times[times.len() - 1], vr.get(), vc.get(), rss_mb() - before
    );
}

#[gpui_kit::test]
fn s6_datatable_scale(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    measure(cx, 100_000, 30);
    measure(cx, 100_000, 150);
    measure(cx, 1_000_000, 30);
}
