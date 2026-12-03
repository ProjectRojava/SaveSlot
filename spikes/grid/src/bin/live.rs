//! S6 live: real window, real GPU/software renderer. Scrolls a 100k x 30 DataTable continuously for
//! ~4 s and prints the interval between rendered frames. Run: cargo run --release --bin live
use std::{cell::RefCell, rc::Rc, time::{Duration, Instant}};

use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableState};
use gpui_kit::{App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Window, div, px};

struct Synth { cols: Vec<Column> }
impl TableDelegate for Synth {
    fn columns_count(&self, _: &App) -> usize { self.cols.len() }
    fn rows_count(&self, _: &App) -> usize { 100_000 }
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
    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        let stamps = Rc::new(RefCell::new(Vec::new()));
        let s2 = stamps.clone();
        let win = gpui_kit::open_window(Default::default(), cx, move |window, cx| {
            let cols = (0..30).map(|i| Column::new(format!("c{i}"), format!("col{i}")).width(px(120.))).collect();
            let table = cx.new(|cx| TableState::new(Synth { cols }, window, cx));
            cx.new(|_| View { table, stamps: s2 })
        }).unwrap();
        let table = win.1.read_with(cx, |v, _| v.table.clone());
        cx.spawn(async move |cx| {
            let start = Instant::now();
            let mut i = 0usize;
            while start.elapsed() < Duration::from_secs(4) {
                i += 37;
                table.update(cx, |t, cx| t.scroll_to_row(i % 100_000, cx));
                cx.background_executor().timer(Duration::from_millis(2)).await;
            }
            let st = stamps.borrow();
            let mut d: Vec<f64> = st.windows(2).map(|w| (w[1] - w[0]).as_secs_f64() * 1000.0).collect();
            d.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let n = d.len().max(1);
            println!("LIVE frames={} p50={:.2}ms p95={:.2}ms max={:.2}ms", st.len(), d[n / 2], d[n * 95 / 100], d[n - 1]);
            cx.update(|cx| cx.quit());
        }).detach();
    });
}
