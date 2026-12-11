//! Phase 12l: a query result shows as a chart; its settings stay with the result, so a pinned
//! result keeps its chart across runs. SQLite, so it always runs.

use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use saveslot_core::chart::{Aggregation, ChartKind, ChartSort, XAxis};

use crate::chart::ChartView;
use crate::grid::GridView;
use crate::query_tab::{QueryTab, RunScope};
use crate::query_ui_tests::{finished, new_query, run, set_text};
use crate::ui_tests::{Connected, wait_for};

fn sqlite(cx: &mut TestAppContext, dir: &std::path::Path) -> Connected {
    use saveslot_core::{ConnectionProfile, SqliteOpenMode, SqliteSettings};
    let profile = ConnectionProfile::sqlite(
        "chart",
        SqliteSettings {
            path: dir.join("chart.sqlite"),
            open_mode: SqliteOpenMode::Create,
            journal_mode: Default::default(),
            foreign_keys: true,
        },
    );
    crate::ui_tests::connect_profile(cx, profile, None, |_| {})
}

fn run_sql(cx: &mut TestAppContext, w: AnyWindowHandle, q: &Entity<QueryTab>, sql: &str) {
    set_text(cx, w, q, sql, 0);
    run(cx, w, q, RunScope::All);
    finished(cx, q);
}

fn built(cx: &mut TestAppContext, chart: &Entity<ChartView>) {
    wait_for(cx, "chart built", |cx| {
        chart.read_with(cx, |c, _| !c.building_for_test())
    });
}

#[gpui_kit::test]
fn a_result_charts_and_a_pinned_result_keeps_its_chart_settings(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let c = sqlite(cx, dir.path());
    let q = new_query(cx, c.window, &c.ws, None);
    run_sql(
        cx,
        c.window,
        &q,
        "CREATE TABLE phase12l_sales (region text, amount integer);\n\
         INSERT INTO phase12l_sales VALUES ('north', 2), ('south', 5), ('north', 4);",
    );
    run_sql(
        cx,
        c.window,
        &q,
        "SELECT region, amount FROM phase12l_sales ORDER BY rowid;",
    );

    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| q.show_result_chart(0, w, cx))
    })
    .unwrap();
    let (chart, shown) = q
        .read_with(cx, |q, _| q.chart_for_test(0))
        .expect("the result has a chart");
    assert!(shown);
    built(cx, &chart);
    // The first guess: bars of amount per region, one per row.
    let s = chart.read_with(cx, |c, _| c.settings_for_test().clone());
    assert_eq!(
        (s.kind, s.x.as_deref(), s.y.as_slice()),
        (ChartKind::Bar, Some("region"), &["amount".to_string()][..])
    );
    let data = chart
        .read_with(cx, |c, _| c.data_for_test())
        .expect("built")
        .expect("valid settings");
    assert_eq!(
        data.x_axis,
        XAxis::Category(vec!["north".into(), "south".into()])
    );
    assert_eq!(data.point_count(), 3);

    // Sum per region, as a pie, largest first.
    cx.update_window(c.window, |_, w, cx| {
        chart.update(cx, |c, cx| {
            c.update_settings_for_test(w, cx, |s| {
                s.kind = ChartKind::Pie;
                s.aggregation = Aggregation::Sum;
                s.sort = ChartSort::ValueDescending;
            })
        })
    })
    .unwrap();
    built(cx, &chart);
    let data = chart
        .read_with(cx, |c, _| c.data_for_test())
        .expect("built")
        .expect("valid settings");
    let values: Vec<f64> = data.series[0].points.iter().map(|p| p.y).collect();
    assert_eq!(values, [6.0, 5.0]);
    let svg = chart
        .read_with(cx, |c, cx| c.svg(cx))
        .expect("an SVG export");
    assert!(
        svg.starts_with("<svg") && svg.contains(">north</text>"),
        "{svg}"
    );

    // Back to the grid: the chart (and its settings) stay for next time.
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| q.show_result_view(GridView::Grid, w, cx))
    })
    .unwrap();
    assert_eq!(
        q.read_with(cx, |q, _| q.chart_for_test(0).map(|(_, shown)| shown)),
        Some(false)
    );

    // Pinned, the result and its chart survive the next run; the new result has no chart yet.
    q.update(cx, |q, cx| q.toggle_pin(0, cx));
    run_sql(cx, c.window, &q, "SELECT 1 AS one;");
    assert_eq!(q.read_with(cx, |q, _| q.results.len()), 2);
    let (kept, _) = q
        .read_with(cx, |q, _| q.chart_for_test(0))
        .expect("the pinned result keeps its chart");
    assert_eq!(kept, chart);
    let s = kept.read_with(cx, |c, _| c.settings_for_test().clone());
    assert_eq!(
        (s.kind, s.aggregation, s.sort),
        (ChartKind::Pie, Aggregation::Sum, ChartSort::ValueDescending)
    );
    assert!(q.read_with(cx, |q, _| q.chart_for_test(1)).is_none());
}
