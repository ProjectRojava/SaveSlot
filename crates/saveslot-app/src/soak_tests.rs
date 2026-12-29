//! Hours of scripted use (roadmap §10): open and close tabs, query, edit, export and record a run.
//! Memory, open files and sessions must stay flat. Before each release candidate, on its own and
//! with a server nobody else uses:
//!
//! `cargo test --release -p saveslot-app soak -- --ignored --nocapture`
//!
//! `SAVESLOT_SOAK_MINUTES` changes the time, 120 by default.

use std::time::{Duration, Instant};

use gpui_kit::{AppContext as _, TestAppContext};
use saveslot_core::CellInput;
use saveslot_transfer::ExportOptions;

use crate::data_ui_tests::open_table;
use crate::edit_ui_tests::{pending, setup_table};
use crate::export_ui_tests;
use crate::query_tab::RunScope;
use crate::query_ui_tests::{finished, new_query, run, set_text};
use crate::record_ui_tests::{Case, TOTAL, TWICE};
use crate::ui_tests::wait_for;

const PG: &str = "SAVESLOT_TEST_PG_URL";
const TABLE: &str = "phase18_soak";

#[derive(Debug, Clone, Copy)]
struct Use {
    memory_kb: usize,
    files: usize,
}

fn in_use() -> Use {
    let ps = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .expect("ps runs");
    let memory = String::from_utf8_lossy(&ps.stdout);
    Use {
        memory_kb: memory.trim().parse().expect("ps names a size"),
        files: std::fs::read_dir("/dev/fd").expect("a folder").count(),
    }
}

fn median(of: &[Use], what: impl Fn(&Use) -> usize) -> usize {
    let mut all: Vec<_> = of.iter().map(what).collect();
    all.sort_unstable();
    all[all.len() / 2]
}

/// One round of what people do. Every tab it opens is closed again.
fn round(cx: &mut TestAppContext, case: &Case, n: usize) {
    let c = &case.c;
    let q = new_query(cx, c.window, &c.ws, None);
    let sql = format!("select g, repeat('x', 100) as x, {n} as n from generate_series(1, 2000) g");
    set_text(cx, c.window, &q, &sql, 0);
    run(cx, c.window, &q, RunScope::All);
    finished(cx, &q);
    let (results, said) = q.read_with(cx, |q, _| (q.results.len(), q.said_for_test()));
    assert_eq!(results, 1, "round {n}: {said:?}");

    let (data, table) = open_table(cx, c, TABLE);
    wait_for(cx, "editable", |cx| {
        table.read_with(cx, |t, _| t.delegate().is_editable())
    });
    table.update(cx, |t, _| {
        t.delegate_mut()
            .set_input(0, 1, CellInput::Value(format!("name {n}")))
            .expect("the cell takes a text")
    });
    let plan = data.read_with(cx, |d, cx| d.plan(cx)).expect("a plan");
    cx.update_window(c.window, |_, w, cx| {
        data.update(cx, |d, cx| d.apply(plan, w, cx))
    })
    .expect("the window is open");
    wait_for(cx, "applied", |cx| {
        !data.read_with(cx, |d, _| d.applying()) && pending(cx, &table) == 0
    });

    let sql = format!("select * from generate_series({n}, {n} + 20000) g");
    export_ui_tests::to_temp_file(cx, PG, &sql, ExportOptions::default());

    let tab = case.record(cx, TOTAL, "SELECT {s}.total(50)");
    for _ in 0..10 {
        case.press(cx, "f7");
    }
    assert!(tab.read_with(cx, |t, _| t.recording_for_test().is_some()));

    drop((q, data, table, tab));
    cx.update_window(c.window, |_, _, cx| {
        c.ws.update(cx, |ws, cx| {
            while !ws.tabs.is_empty() {
                ws.close_tab(0, cx);
            }
        })
    })
    .expect("the window is open");
    // Timers of a test wait for its own clock. What waits a moment, such as an editor's colours,
    // holds its tab until then.
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    // A test window has no screen, so nobody else takes the frames that moving notices ask for.
    cx.update_window(c.window, |_, w, cx| w.simulate_next_frame(cx))
        .expect("the window is open");
    cx.run_until_parked();
}

#[gpui_kit::test]
#[ignore = "hours of scripted use; run by hand with --release"]
fn hours_of_use_need_no_more_memory_files_or_sessions(cx: &mut TestAppContext) {
    let minutes: u64 = std::env::var("SAVESLOT_SOAK_MINUTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(120);
    let Some(case) = Case::new(cx, "soak") else {
        return;
    };
    case.sql(cx, TWICE);
    setup_table(
        cx,
        PG,
        TABLE,
        "id int primary key, name text",
        "(1, 'a'), (2, 'b')",
    );

    let (start, whole) = (Instant::now(), Duration::from_secs(minutes * 60));
    let (mut seen, mut said) = (Vec::new(), None);
    while start.elapsed() < whole {
        round(cx, &case, seen.len());
        let now = in_use();
        seen.push(now);
        let minute = start.elapsed().as_secs() / 60;
        if said != Some(minute) {
            said = Some(minute);
            println!("minute {minute}, round {}: {now:?}", seen.len());
        }
    }
    case.drop_schema(cx);

    // The first tenth fills caches that have a limit.
    let settled = &seen[seen.len() / 10..];
    let (early, late) = settled.split_at(settled.len() / 2);
    for (what, of) in [
        ("memory in KB", (|u| u.memory_kb) as fn(&Use) -> usize),
        ("open files", |u| u.files),
    ] {
        let (before, after) = (median(early, of), median(late, of));
        println!("{} rounds, {what}: {before}, then {after}", seen.len());
        assert!(
            after * 100 <= before * 105,
            "{what}: {before}, then {after}"
        );
    }
}
