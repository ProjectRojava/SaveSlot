//! Phase 12k: comparing two query results in a console opens a comparison tab whose summary counts
//! the differences and whose navigation steps through them. SQLite, so it always runs.

use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext, VisualTestContext};
use saveslot_core::row_diff::{DiffMatch, DiffSummary};

use crate::query_tab::{QueryTab, RunScope};
use crate::query_ui_tests::{finished, new_query, run, set_text};
use crate::ui_tests::{Connected, wait_for};

fn sqlite(cx: &mut TestAppContext, dir: &std::path::Path) -> Connected {
    use saveslot_core::{ConnectionProfile, SqliteOpenMode, SqliteSettings};
    let profile = ConnectionProfile::sqlite(
        "compare",
        SqliteSettings {
            path: dir.join("compare.sqlite"),
            open_mode: SqliteOpenMode::Create,
            journal_mode: Default::default(),
            foreign_keys: true,
        },
    );
    crate::ui_tests::connect_profile(cx, profile, None, |_| {})
}

fn compare(
    cx: &mut TestAppContext,
    c: &Connected,
    q: &Entity<QueryTab>,
    by: DiffMatch,
) -> Entity<crate::diff_view::DiffView> {
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| q.compare_results(0, 1, by, w, cx))
    })
    .unwrap();
    wait_for(cx, "comparison ready", |cx| {
        q.read_with(cx, |q, _| !q.compare_busy_for_test())
    });
    let last = q.read_with(cx, |q, _| q.results.len() - 1);
    assert_eq!(q.read_with(cx, |q, _| q.active), Some(last));
    q.read_with(cx, |q, _| q.diff_view_for_test(last))
        .expect("the comparison opened as a result tab")
}

/// Two results of a SQLite console and their comparison, which is the open result.
pub(crate) fn open_diff(
    cx: &mut TestAppContext,
    dir: &std::path::Path,
) -> (Connected, Entity<crate::diff_view::DiffView>) {
    let c = sqlite(cx, dir);
    let q = new_query(cx, c.window, &c.ws, Some("select 1 as x; select 2 as x"));
    run(cx, c.window, &q, RunScope::All);
    finished(cx, &q);
    let v = compare(cx, &c, &q, DiffMatch::Position);
    (c, v)
}

/// The right halves of the first `lines` lines start at one place, whatever is on them.
pub(crate) fn assert_halves_line_up(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    lines: usize,
) {
    let mut cx = VisualTestContext::from_window(window, cx);
    cx.update(|w, _| w.refresh());
    cx.run_until_parked();
    let starts: Vec<_> = (0..lines)
        .map(|i| {
            let name: &'static str = format!("diff-right-{i}").leak();
            cx.debug_bounds(name).expect("the line is drawn").left()
        })
        .collect();
    assert!(starts.iter().all(|s| *s == starts[0]), "{starts:?}");
}

#[gpui_kit::test]
fn comparing_two_results_counts_and_steps_through_the_differences(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let c = sqlite(cx, dir.path());
    let q = new_query(cx, c.window, &c.ws, None);
    let sql = "SELECT 1 AS id, 'a' AS v UNION ALL SELECT 2, 'b' UNION ALL SELECT 3, 'c' UNION ALL SELECT 4, 'd';\n\
               SELECT 1 AS id, 'a' AS v UNION ALL SELECT 3, 'C' UNION ALL SELECT 4, 'd' UNION ALL SELECT 5, 'e';";
    set_text(cx, c.window, &q, sql, 0);
    run(cx, c.window, &q, RunScope::All);
    finished(cx, &q);
    assert_eq!(q.read_with(cx, |q, _| q.compare_candidates(0)), [1]);

    let v = compare(cx, &c, &q, DiffMatch::Key(vec!["id".into()]));
    assert_eq!(
        v.read_with(cx, |v, _| v.summary()),
        DiffSummary {
            same: 2,
            changed: 1,
            added: 1,
            removed: 1,
            duplicate_keys: 0
        }
    );
    assert_halves_line_up(cx, c.window, 5);
    // Lines: 1 same, 2 removed, 3 changed, 4 same, 5 added. It opens on the first difference.
    assert_eq!(v.read_with(cx, |v, _| v.current_for_test()), Some(1));
    let step = |cx: &mut TestAppContext, forward: bool| {
        v.update(cx, |v, _| v.step(forward));
        v.read_with(cx, |v, _| v.current_for_test())
    };
    assert_eq!(step(cx, true), Some(2));
    assert_eq!(step(cx, true), Some(4));
    assert_eq!(step(cx, true), Some(4), "stays on the last difference");
    assert_eq!(step(cx, false), Some(2));

    // By position the rows pair up one for one: everything after the first row differs.
    let v = compare(cx, &c, &q, DiffMatch::Position);
    assert_eq!(
        v.read_with(cx, |v, _| v.summary()),
        DiffSummary {
            same: 1,
            changed: 3,
            ..Default::default()
        }
    );

    // A key column the other result lacks is refused, and no tab opens.
    let before = q.read_with(cx, |q, _| q.results.len());
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| {
            q.compare_results(0, 1, DiffMatch::Key(vec!["nope".into()]), w, cx)
        })
    })
    .unwrap();
    wait_for(cx, "comparison refused", |cx| {
        q.read_with(cx, |q, _| !q.compare_busy_for_test())
    });
    assert_eq!(q.read_with(cx, |q, _| q.results.len()), before);

    // The dialog opens on a row result.
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| q.open_compare(0, w, cx))
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_text_comparison_steps_through_hunks_in_both_layouts(cx: &mut TestAppContext) {
    crate::ui_tests::setup(cx);
    let left = "CREATE TABLE t (\n  id int,\n  a text,\n  b text,\n  z text\n);";
    let right = "CREATE TABLE t (\n  id bigint,\n  a text,\n  b text,\n  c date,\n  z text\n);";
    let window = cx.add_window(|_, cx| {
        crate::diff_view::DiffView::text(
            "old".into(),
            "new".into(),
            saveslot_core::text_diff::diff_text(left, right),
            cx,
        )
    });
    let view = window.root(cx).unwrap();
    let step = |cx: &mut TestAppContext, forward: bool| {
        view.update(cx, |v, cx| {
            v.step(forward);
            cx.notify();
        });
        cx.run_until_parked();
        view.read_with(cx, |v, _| v.current_for_test())
    };
    cx.run_until_parked();
    // Side by side: the changed line 2 and the added line 5.
    assert_eq!(view.read_with(cx, |v, _| v.current_for_test()), Some(1));
    assert_eq!(step(cx, true), Some(4));
    assert_eq!(step(cx, true), Some(4), "stays on the last difference");
    // Unified shows both forms of the changed line, so the addition sits one further down.
    view.update(cx, |v, cx| {
        v.set_one_column(true);
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |v, _| v.current_for_test()), Some(5));
    assert_eq!(step(cx, false), Some(1));
    view.update(cx, |v, _| v.set_one_column(false));
    assert_eq!(view.read_with(cx, |v, _| v.current_for_test()), Some(1));
}
