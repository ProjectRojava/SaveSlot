//! Grid bench (S6 live): real window, real GPU/software renderer. Scrolls a rows x cols DataTable continuously for
//! ~4 s and prints the interval between rendered frames. Run: cargo run --release --bin live
use std::{cell::RefCell, rc::Rc, time::{Duration, Instant}};

use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableState};
use gpui_kit::{App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Window, div, px};

struct Synth { cols: Vec<Column>, rows: usize }
impl TableDelegate for Synth {
    fn columns_count(&self, _: &App) -> usize { self.cols.len() }
    fn rows_count(&self, _: &App) -> usize { self.rows }
    fn column(&self, ix: usize, _: &App) -> Column { self.cols[ix].clone() }
    fn render_td(&mut self, r: usize, c: usize, _: &mut Window, _: &mut Context<TableState<Self>>) -> impl IntoElement {
        div().child(format!("r{r}c{c}"))
    }
}
struct View { table: Entity<TableState<Synth>>, stamps: Rc<RefCell<Vec<Instant>>> }
impl Render for View {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.stamps.borrow_mut().push(Instant::now());
        div().size_full().child(DataTable::new(&self.table))
    }
}

fn main() {
    // usage: live [rows] [cols]   (defaults 100000 30; also try 10000 150)
    let args: Vec<usize> = std::env::args().skip(1).filter_map(|a| a.parse().ok()).collect();
    let (nrows, ncols) = (args.first().copied().unwrap_or(100_000), args.get(1).copied().unwrap_or(30));
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        let stamps = Rc::new(RefCell::new(Vec::new()));
        let s2 = stamps.clone();
        let win = gpui_kit::open_window(Default::default(), cx, move |window, cx| {
            let cols = (0..ncols).map(|i| Column::new(format!("c{i}"), format!("col{i}")).width(px(120.))).collect();
            let table = cx.new(|cx| TableState::new(Synth { cols, rows: nrows }, window, cx));
            cx.new(|_| View { table, stamps: s2 })
        }).unwrap();
        let table = win.1.read_with(cx, |v, _| v.table.clone());
        cx.spawn(async move |cx| {
            let start = Instant::now();
            let mut i = 0usize;
            while start.elapsed() < Duration::from_secs(4) {
                i += 37;
                table.update(cx, |t, cx| t.scroll_to_row(i % nrows, cx));
                cx.background_executor().timer(Duration::from_millis(2)).await;
            }
            let st = stamps.borrow();
            let mut d: Vec<f64> = st.windows(2).map(|w| (w[1] - w[0]).as_secs_f64() * 1000.0).collect();
            d.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let n = d.len().max(1);
            println!("LIVE {nrows}x{ncols} frames={} p50={:.2}ms p95={:.2}ms max={:.2}ms", st.len(), d[n / 2], d[n * 95 / 100], d[n - 1]);
            cx.update(|cx| cx.quit());
        }).detach();
    });
}
