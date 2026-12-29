//! The performance budgets that need the screens (roadmap §9, design §14), measured in a window of
//! the test platform: the time to build and lay out a frame, without what the graphics card does.
//! The numbers of a release are in `docs/perf/`. By hand, one at a time, on a quiet computer:
//!
//! `cargo test --release -p saveslot-app measure -- --ignored --nocapture --test-threads 1`

use std::time::{Duration, Instant};

use gpui_kit::{AppContext as _, TestAppContext};
use saveslot_core::EngineKind;
use saveslot_core::recording::Limit;

use crate::data_ui_tests::{frame, open_table, run_sql};
use crate::diagram_ui_tests;
use crate::main_window::TabView;
use crate::query_tab::{ResultBody, RunScope};
use crate::query_ui_tests::{finished, new_query, run, set_text};
use crate::record_ui_tests::Case;
use crate::ui_tests::{Connected, connect_main_window, connect_main_window_with, wait_for};

const PG: &str = "SAVESLOT_TEST_PG_URL";

/// What the system counts for this process. On macOS not `ps`, which also counts pages that are
/// freed and not yet taken back.
fn memory_mb() -> f64 {
    let pid = std::process::id().to_string();
    let run = |program: &str, args: &[&str]| {
        let out = std::process::Command::new(program).args(args).output();
        String::from_utf8_lossy(&out.expect("the program runs").stdout).into_owned()
    };
    if cfg!(target_os = "macos") {
        let said = run("footprint", &["-f", "bytes", &pid]);
        let (_, size) = said.split_once("Footprint: ").expect("a footprint");
        let bytes = size.split_whitespace().next().expect("a size");
        return bytes.parse::<f64>().expect("a number") / 1048576.;
    }
    let kb = run("ps", &["-o", "rss=", "-p", &pid]);
    kb.trim().parse::<f64>().expect("ps names a size") / 1024.
}

/// Runs `one` 300 times and returns the time that 95 of 100 stay below, and the longest.
fn p95_and_max(mut one: impl FnMut(usize)) -> (Duration, Duration) {
    let mut all: Vec<_> = (0..300)
        .map(|i| {
            let from = Instant::now();
            one(i);
            from.elapsed()
        })
        .collect();
    all.sort_unstable();
    (all[285], all[299])
}

fn result_rows(cx: &mut TestAppContext, c: &Connected, sql: &str) {
    let q = new_query(cx, c.window, &c.ws, None);
    set_text(cx, c.window, &q, sql, 0);
    run(cx, c.window, &q, RunScope::All);
    finished(cx, &q);
    assert_eq!(q.read_with(cx, |q, _| q.results.len()), 1);
}

#[gpui_kit::test]
#[ignore = "measurement, run by hand"]
fn measure_a_result_of_a_hundred_thousand_rows(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window_with(cx, PG, |s| s.data.max_result_rows = 100_000) else {
        return;
    };
    frame(cx, &c);
    let before = memory_mb();
    let columns: Vec<_> = (1..=30)
        .map(|i| format!("'text ' || g || ' {i}' AS c{i}"))
        .collect();
    let sql = format!(
        "SELECT {} FROM generate_series(1, 100000) g",
        columns.join(", ")
    );
    result_rows(cx, &c, &sql);
    frame(cx, &c);
    let more = memory_mb() - before;
    println!("100,000 rows of 30 texts: {more:.0} MB more than before");
    let table = c.ws.read_with(cx, |w, cx| {
        let q = w
            .tabs
            .last()
            .and_then(|t| t.query_view())
            .expect("a console");
        match &q.read(cx).results[0].body {
            ResultBody::Rows { table, .. } => table.clone(),
            _ => panic!("the result is a grid"),
        }
    });
    let (p95, max) = p95_and_max(|i| {
        table.update(cx, |t, cx| t.scroll_to_row(i * 333, cx));
        frame(cx, &c);
    });
    println!("scrolling it, a frame: p95 {p95:.1?}, longest {max:.1?}");
    assert!(more < 300., "{more:.0} MB");
}

#[gpui_kit::test]
#[ignore = "measurement, run by hand"]
fn measure_the_first_page_of_a_table_and_a_cancel(cx: &mut TestAppContext) {
    const TABLE: &str = "phase18_measure_page";
    let Some(c) = connect_main_window(cx, PG) else {
        return;
    };
    run_sql(cx, PG, &format!("DROP TABLE IF EXISTS {TABLE}"));
    run_sql(
        cx,
        PG,
        &format!(
            "CREATE TABLE {TABLE} AS SELECT g AS id, repeat('x', 50) AS a, g * 2 AS b \
             FROM generate_series(1, 100000) g"
        ),
    );
    run_sql(cx, PG, &format!("ALTER TABLE {TABLE} ADD PRIMARY KEY (id)"));
    let from = Instant::now();
    open_table(cx, &c, TABLE);
    frame(cx, &c);
    println!(
        "opening a table with its first page: {:.1?}",
        from.elapsed()
    );
    run_sql(cx, PG, &format!("DROP TABLE {TABLE}"));

    let q = new_query(cx, c.window, &c.ws, None);
    set_text(cx, c.window, &q, "SELECT pg_sleep(600)", 0);
    run(cx, c.window, &q, RunScope::All);
    std::thread::sleep(Duration::from_millis(500));
    cx.run_until_parked();
    let from = Instant::now();
    cx.update_window(c.window, |_, w, cx| q.update(cx, |q, cx| q.cancel(w, cx)))
        .expect("the window is open");
    finished(cx, &q);
    println!("from cancel to idle: {:.1?}", from.elapsed());
}

#[gpui_kit::test]
#[ignore = "measurement, run by hand"]
fn measure_a_plan_of_500_nodes(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, PG) else {
        return;
    };
    let q = new_query(cx, c.window, &c.ws, None);
    let branches: Vec<_> = (0..500)
        .map(|i| format!("SELECT * FROM generate_series(1, {}) g", i + 2))
        .collect();
    set_text(cx, c.window, &q, &branches.join(" UNION ALL "), 0);
    frame(cx, &c);
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| q.explain(false, w, cx))
    })
    .expect("the window is open");
    wait_for(cx, "the plan", |cx| {
        !q.read_with(cx, |q, _| q.is_explaining_for_test())
    });
    let nodes = q.read_with(cx, |q, _| {
        fn count(n: &saveslot_core::plan::PlanNode) -> usize {
            1 + n.children.iter().map(count).sum::<usize>()
        }
        q.plan_for_test()
            .map(|(p, _)| p.root.as_ref().map_or(0, count))
    });
    let (p95, max) = p95_and_max(|_| {
        cx.update_window(c.window, |_, w, _| w.refresh())
            .expect("the window is open");
        frame(cx, &c);
    });
    println!("a plan of {nodes:?} nodes, a frame: p95 {p95:.1?}, longest {max:.1?}");
}

/// Needs the large fixture (`dev/fixtures/large`), whose schemas have 250 tables each.
#[gpui_kit::test]
#[ignore = "measurement, run by hand"]
fn measure_a_diagram_of_a_schema(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, PG) else {
        return;
    };
    let from = Instant::now();
    let diagram = diagram_ui_tests::open(cx, &c, "large_00", None);
    frame(cx, &c);
    println!("opening the diagram of large_00: {:.1?}", from.elapsed());
    let (p95, max) = p95_and_max(|_| {
        diagram.update(cx, |_, cx| cx.notify());
        frame(cx, &c);
    });
    println!("a frame of it: p95 {p95:.1?}, longest {max:.1?}");
}

#[gpui_kit::test]
#[ignore = "measurement, run by hand"]
fn measure_memory_at_rest(cx: &mut TestAppContext) {
    let vars = [PG, "SAVESLOT_TEST_CRDB_URL", "SAVESLOT_TEST_MYSQL_URL"];
    let mut open = Vec::new();
    for var in vars {
        open.extend(connect_main_window(cx, var));
    }
    println!("{} data sources: {:.0} MB", open.len(), memory_mb());
    for i in 0..20 {
        let c = &open[i % open.len()];
        let sql = if c.conns.read_with(cx, |p, _| p.session.info().engine) == EngineKind::MySql {
            "SELECT * FROM information_schema.columns LIMIT 500"
        } else {
            "SELECT g, repeat('x', 100) FROM generate_series(1, 500) g"
        };
        result_rows(cx, c, sql);
        frame(cx, c);
    }
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    let tabs: usize = open
        .iter()
        .map(|c| {
            c.ws.read_with(cx, |w, _| {
                w.tabs
                    .iter()
                    .filter(|t| matches!(t.view, TabView::Query(_)))
                    .count()
            })
        })
        .sum();
    println!("with {tabs} consoles of 500 rows: {:.0} MB", memory_mb());
}

#[gpui_kit::test]
#[ignore = "measurement, run by hand"]
fn measure_a_recording_that_reaches_the_limit(cx: &mut TestAppContext) {
    const LOOP: &str = "CREATE FUNCTION {s}.loops(n int) RETURNS int LANGUAGE plpgsql AS $$
DECLARE
    total int := 0;
    note text := '';
BEGIN
    FOR i IN 1..n LOOP
        total := total + i;
        note := 'step ' || i;
    END LOOP;
    RETURN total;
END $$";
    let Some(case) = Case::new(cx, "measure") else {
        return;
    };
    let before = memory_mb();
    let from = Instant::now();
    let tab = case.record(cx, LOOP, "SELECT {s}.loops(100000)");
    println!("recording to the limit: {:.1?}", from.elapsed());
    let recording = tab
        .read_with(cx, |t, _| t.recording_for_test())
        .expect("a recording");
    assert_eq!(recording.limit, Some(Limit::Steps));
    println!(
        "{} steps, {:.0} MB more than before",
        recording.moments.len(),
        memory_mb() - before
    );
    let (p95, max) = p95_and_max(|_| {
        case.press(cx, "f7");
        frame(cx, &case.c);
    });
    println!("a step in the tab: p95 {p95:.1?}, longest {max:.1?}");
    case.drop_schema(cx);
}
