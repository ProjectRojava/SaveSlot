//! Phase 12i UI tests: column layouts (reorder, hide, freeze, formats) saved per table and restored
//! on reopen, "Copy as" from the grid, and find in grid (ADR-043).

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::extract::CopyAs;
use saveslot_core::{ColumnFormat, ColumnLayout, TypeClass};

use crate::data_tab::DataTab;
use crate::data_ui_tests::val;
use crate::edit_ui_tests::open_sqlite_table;
use crate::ui_tests::{Connected, wait_for};

type Table = Entity<gpui_kit::component::table::TableState<crate::grid::PagedTableDelegate>>;

const SETUP: &str = "CREATE TABLE phase12_cols (id INTEGER PRIMARY KEY, name TEXT, amount NUMERIC, ok BOOLEAN); \
     INSERT INTO phase12_cols VALUES (1, 'one', 1234567.891, 1), (2, 'two', -0.5, 0), (3, 'Two words', 12, NULL)";

fn on_tab(
    cx: &mut TestAppContext,
    c: &Connected,
    d: &Entity<DataTab>,
    f: impl FnOnce(&mut DataTab, &mut gpui_kit::Window, &mut gpui_kit::Context<DataTab>),
) {
    cx.update_window(c.window, |_, w, cx| d.update(cx, |d, cx| f(d, w, cx)))
        .unwrap();
    cx.run_until_parked();
}

fn select(cx: &mut TestAppContext, t: &Table, a: (usize, usize), b: (usize, usize)) {
    t.update(cx, |t, tcx| {
        t.delegate_mut().select_cell(a.0, a.1, false);
        t.delegate_mut().select_cell(b.0, b.1, true);
        tcx.notify();
    });
    cx.run_until_parked();
}

fn headers(cx: &mut TestAppContext, t: &Table) -> Vec<String> {
    t.read_with(cx, |t, _| t.delegate().export_columns())
}

/// What the grid draws in a cell.
fn shown(cx: &mut TestAppContext, t: &Table, r: usize, c: usize) -> String {
    t.read_with(cx, |t, _| {
        t.delegate()
            .cell_view(r, c)
            .map(|v| v.cell.text.to_string())
            .unwrap_or_default()
    })
}

/// Close the table's tab and open it again (the layout comes back from `saveslot.db`).
fn reopen(cx: &mut TestAppContext, c: &Connected, table: &str) -> (Entity<DataTab>, Table) {
    c.ws.update(cx, |ws, cx| ws.close_active_tab(cx));
    cx.run_until_parked();
    let target = saveslot_core::RelationRef {
        database: c.conns.read_with(cx, |p, _| p.primary_database()),
        schema: "main".into(),
        name: table.into(),
        kind: saveslot_core::RelationKind::Table,
    };
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| {
            ws.open_relation(target, crate::tabs::SubView::Data, w, cx)
        })
    })
    .unwrap();
    let d = c.ws.read_with(cx, |w, cx| {
        w.tabs
            .last()
            .unwrap()
            .table_view()
            .unwrap()
            .read(cx)
            .data
            .clone()
    });
    wait_for(cx, "ready", |cx| d.read_with(cx, |d, _| d.is_ready()));
    let t = d.read_with(cx, |d, _| d.table_for_test().unwrap());
    wait_for(cx, "rows", |cx| val(cx, &t, 2, 0).is_some());
    (d, t)
}

#[gpui_kit::test]
fn column_layouts_are_kept_per_table_across_reopening(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (c, d, t) = open_sqlite_table(cx, dir.path(), "phase12_cols", SETUP);
    wait_for(cx, "rows", |cx| val(cx, &t, 2, 0).is_some());
    assert_eq!(headers(cx, &t), ["id", "name", "amount", "ok"]);

    // The header drag: loaded rows are re-arranged in place, without a reload.
    let requests = t.read_with(cx, |t, _| t.delegate().requests_issued);
    cx.update_window(c.window, |_, w, cx| {
        t.update(cx, |t, cx| {
            gpui_kit::component::table::TableDelegate::move_column(t.delegate_mut(), 2, 0, w, cx)
        })
    })
    .unwrap();
    assert_eq!(headers(cx, &t), ["amount", "id", "name", "ok"]);
    assert_eq!(val(cx, &t, 0, 2), Some(Some("one".into())));
    assert_eq!(
        t.read_with(cx, |t, _| t.delegate().requests_issued),
        requests
    );

    // Hide, freeze and format through the tab (what the dialogs and menu do); each is saved.
    on_tab(cx, &c, &d, |d, w, cx| {
        d.update_layout(w, cx, |l| {
            // Keep the dragged order: the drag above bypassed the save.
            l.order = vec!["amount".into(), "id".into(), "name".into(), "ok".into()];
            l.set_hidden("ok", true);
            l.frozen = 1;
        })
    });
    wait_for(cx, "reloaded", |cx| val(cx, &t, 2, 0).is_some());
    assert_eq!(headers(cx, &t), ["amount", "id", "name"]);
    on_tab(cx, &c, &d, |d, w, cx| {
        d.set_column_format(
            "amount",
            ColumnFormat {
                grouping: true,
                decimals: Some(2),
                ..Default::default()
            },
            w,
            cx,
        )
    });
    assert_eq!(shown(cx, &t, 0, 0), "1,234,567.89");
    // Formats change the display only: copy and the value stay as stored.
    assert_eq!(val(cx, &t, 0, 0), Some(Some("1234567.891".into())));

    let (_, t2) = reopen(cx, &c, "phase12_cols");
    assert_eq!(headers(cx, &t2), ["amount", "id", "name"]);
    let layout: ColumnLayout = t2.read_with(cx, |t, _| t.delegate().layout.clone());
    assert_eq!(layout.frozen, 1);
    assert_eq!(shown(cx, &t2, 0, 0), "1,234,567.89");
    assert_eq!(shown(cx, &t2, 1, 0), "-0.50");
}

#[gpui_kit::test]
fn the_format_dialog_checks_its_input_and_formats_the_column(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (c, d, t) = open_sqlite_table(cx, dir.path(), "phase12_cols", SETUP);
    wait_for(cx, "rows", |cx| val(cx, &t, 2, 0).is_some());
    assert_eq!(
        t.read_with(cx, |t, _| t.delegate().column_class(2)),
        TypeClass::Number
    );
    select(cx, &t, (0, 2), (0, 2));
    on_tab(cx, &c, &d, |d, w, cx| d.format_column(w, cx));
    let dialog = d.read_with(cx, |d, _| d.format_dialog_for_test()).unwrap();
    cx.update_window(c.window, |_, w, cx| {
        dialog.update(cx, |f, cx| {
            f.set_for_test(true, "99", w, cx);
            f.apply_for_test(w, cx);
        })
    })
    .unwrap();
    assert!(dialog.read_with(cx, |f, _| f.error_for_test()).is_some());
    assert_eq!(shown(cx, &t, 0, 2), "1234567.891", "nothing applied");
    cx.update_window(c.window, |_, w, cx| {
        dialog.update(cx, |f, cx| {
            f.set_for_test(true, "", w, cx);
            f.apply_for_test(w, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(shown(cx, &t, 0, 2), "1,234,567.891");
}

#[gpui_kit::test]
fn copy_as_sql_uses_the_table_and_row_keys(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (c, d, t) = open_sqlite_table(cx, dir.path(), "phase12_cols", SETUP);
    wait_for(cx, "rows", |cx| val(cx, &t, 2, 0).is_some());
    select(cx, &t, (0, 1), (1, 2));
    let copy = |cx: &mut TestAppContext, f| d.read_with(cx, |d, cx| d.copy_text(f, cx));
    assert_eq!(
        copy(cx, CopyAs::SqlUpdate).unwrap(),
        "UPDATE \"main\".\"phase12_cols\" SET \"name\" = 'one', \"amount\" = 1234567.891 WHERE \"id\" = 1;\n\
         UPDATE \"main\".\"phase12_cols\" SET \"name\" = 'two', \"amount\" = -0.5 WHERE \"id\" = 2;"
    );
    assert_eq!(
        copy(cx, CopyAs::SqlInsert).unwrap(),
        "INSERT INTO \"main\".\"phase12_cols\" (\"name\", \"amount\") VALUES\n  ('one', 1234567.891),\n  ('two', -0.5);"
    );
    assert_eq!(
        copy(cx, CopyAs::Markdown).unwrap(),
        "| name | amount |\n| --- | ---: |\n| one | 1234567.891 |\n| two | -0.5 |"
    );
    // A new row has no key yet: UPDATE says so.
    on_tab(cx, &c, &d, |d, w, cx| d.insert_row(w, cx));
    select(cx, &t, (0, 1), (1, 1));
    let e = copy(cx, CopyAs::SqlUpdate).unwrap_err();
    assert!(e.contains("row 1 is a new row"), "{e}");
}

#[gpui_kit::test]
fn find_steps_through_loaded_matches_and_escalates_to_a_filter(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (c, d, t) = open_sqlite_table(cx, dir.path(), "phase12_cols", SETUP);
    wait_for(cx, "rows", |cx| val(cx, &t, 2, 0).is_some());
    on_tab(cx, &c, &d, |d, w, cx| d.open_find(w, cx));
    // Typing in the find bar (set_value does not send the input's change event, so the test
    // passes the term on as the subscription would).
    on_tab(cx, &c, &d, |d, w, cx| {
        let input = d.find_input_for_test().unwrap();
        input.update(cx, |i, cx| i.set_value("TWO", w, cx));
        d.set_find_term("TWO", w, cx)
    });
    let matches = |cx: &mut TestAppContext| {
        t.read_with(cx, |t, _| {
            t.delegate()
                .find
                .as_ref()
                .map(|f| f.matches.clone())
                .unwrap_or_default()
        })
    };
    assert_eq!(matches(cx), [(1, 1), (2, 1)]);
    let focus = |cx: &mut TestAppContext| t.read_with(cx, |t, _| t.delegate().focus);
    assert_eq!(focus(cx), Some((1, 1)), "the first match is selected");
    on_tab(cx, &c, &d, |d, w, cx| d.find_step(true, w, cx));
    assert_eq!(focus(cx), Some((2, 1)));
    on_tab(cx, &c, &d, |d, w, cx| d.find_step(true, w, cx));
    assert_eq!(focus(cx), Some((1, 1)), "wraps around");
    on_tab(cx, &c, &d, |d, w, cx| d.find_step(false, w, cx));
    assert_eq!(focus(cx), Some((2, 1)));
    // Matches follow edits.
    on_tab(cx, &c, &d, |d, w, cx| {
        d.set_range(
            saveslot_core::CellRange::single((0, 1)),
            saveslot_core::CellInput::Value("network".into()),
            w,
            cx,
        )
    });
    assert_eq!(matches(cx), [(0, 1), (1, 1), (2, 1)]);
    t.update(cx, |t, _| t.delegate_mut().revert_row(0));
    // Server-side: the term becomes a filter on the shown columns.
    on_tab(cx, &c, &d, |d, w, cx| d.search_server_side(w, cx));
    wait_for(cx, "filtered", |cx| {
        !t.read_with(cx, |t, _| t.delegate().is_loading()) && val(cx, &t, 2, 0).is_none()
    });
    assert_eq!(val(cx, &t, 0, 1), Some(Some("two".into())));
    assert_eq!(val(cx, &t, 1, 1), Some(Some("Two words".into())));
    on_tab(cx, &c, &d, |d, w, cx| d.close_find(w, cx));
    assert!(t.read_with(cx, |t, _| t.delegate().find.is_none()));
}
