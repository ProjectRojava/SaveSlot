//! Phase 12h UI tests: bulk edits over the selection, paste into rows and as new rows (acceptance:
//! 1,000 pasted rows apply in one transaction), and auto-submit (ADR-042).

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::{CellInput, CellRange};

use crate::data_tab::DataTab;
use crate::data_ui_tests::{open_table, run_sql, val};
use crate::edit_ui_tests::{db_rows, open_editable, open_sqlite_table, pending, setup_table};
use crate::ui_tests::{Connected, wait_for};

type Table = Entity<gpui_kit::component::table::TableState<crate::grid::PagedTableDelegate>>;

/// Select from `a` to `b` as a drag would, and let the tab see it.
fn select(cx: &mut TestAppContext, t: &Table, a: (usize, usize), b: (usize, usize)) {
    t.update(cx, |t, tcx| {
        t.delegate_mut().select_cell(a.0, a.1, false);
        t.delegate_mut().select_cell(b.0, b.1, true);
        tcx.notify();
    });
    cx.run_until_parked();
}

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

fn text(cx: &mut TestAppContext, t: &Table, r: usize, c: usize) -> Option<String> {
    val(cx, t, r, c).flatten()
}

fn apply(cx: &mut TestAppContext, c: &Connected, d: &Entity<DataTab>) -> bool {
    let plan = d.read_with(cx, |d, cx| d.plan(cx)).unwrap();
    on_tab(cx, c, d, |d, w, cx| d.apply(plan, w, cx));
    wait_for(cx, "applied", |cx| !d.read_with(cx, |d, _| d.applying()));
    d.read_with(cx, |d, _| d.last_apply_attempts()).is_some()
}

/// SQLite (always runs): Set value / NULL over a range, all-or-nothing refusals, fill down,
/// deleting selected rows, cloning a row and pasting a block.
#[gpui_kit::test]
fn bulk_edits_cover_the_selection(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (c, d, t) = open_sqlite_table(
        cx,
        dir.path(),
        "phase12_bulk",
        "CREATE TABLE phase12_bulk (id INTEGER PRIMARY KEY, name TEXT, qty INTEGER NOT NULL DEFAULT 0, note TEXT); \
         INSERT INTO phase12_bulk VALUES (1, 'one', 1, 'a'), (2, 'two', 2, 'b'), (3, 'three', 3, 'c'), (4, 'four', 4, 'd')",
    );
    wait_for(cx, "rows", |cx| val(cx, &t, 3, 0).is_some());

    // Set NULL over three notes.
    select(cx, &t, (0, 3), (2, 3));
    on_tab(cx, &c, &d, |d, w, cx| d.set_null(w, cx));
    assert_eq!(pending(cx, &t), 3);
    assert_eq!(val(cx, &t, 1, 3), Some(None));

    // NULL in a NOT NULL column is refused for the whole range: nothing changes.
    select(cx, &t, (0, 2), (1, 3));
    on_tab(cx, &c, &d, |d, w, cx| d.set_null(w, cx));
    assert_eq!(pending(cx, &t), 3, "all or nothing");
    assert_eq!(text(cx, &t, 0, 2).as_deref(), Some("1"));

    // Set value (the dialog's Set) over a block.
    let block = CellRange::from_corners((2, 3), (3, 3));
    on_tab(cx, &c, &d, |d, w, cx| {
        d.set_range(block, CellInput::Value("set".into()), w, cx)
    });
    assert_eq!(text(cx, &t, 3, 3).as_deref(), Some("set"));

    // Fill down copies the top row's names; with one row, the row above.
    select(cx, &t, (0, 1), (2, 1));
    on_tab(cx, &c, &d, |d, w, cx| d.fill_down(w, cx));
    assert_eq!(text(cx, &t, 2, 1).as_deref(), Some("one"));
    select(cx, &t, (3, 1), (3, 1));
    on_tab(cx, &c, &d, |d, w, cx| d.fill_down(w, cx));
    assert_eq!(text(cx, &t, 3, 1).as_deref(), Some("one"));

    // Delete the selected rows (their pending edits give way to the deletion); again un-marks
    // them.
    select(cx, &t, (2, 0), (3, 2));
    on_tab(cx, &c, &d, |d, w, cx| d.delete_row(w, cx));
    assert_eq!(
        t.read_with(cx, |t, _| t.delegate().changes().deletes().count()),
        2
    );
    on_tab(cx, &c, &d, |d, w, cx| d.delete_row(w, cx));
    assert_eq!(
        t.read_with(cx, |t, _| t.delegate().changes().deletes().count()),
        0
    );

    // Clone row 1: the new row is pinned on top, without its id.
    select(cx, &t, (1, 0), (1, 0));
    on_tab(cx, &c, &d, |d, w, cx| d.clone_row(w, cx));
    assert_eq!(text(cx, &t, 0, 0), None, "the key is left to the server");
    assert_eq!(text(cx, &t, 0, 1).as_deref(), Some("one"));
    assert_eq!(text(cx, &t, 0, 2).as_deref(), Some("2"));

    // Paste a 2×2 block at (row 2, name): rows 1 and 2 of the table, below the new row.
    select(cx, &t, (2, 1), (2, 1));
    on_tab(cx, &c, &d, |d, w, cx| d.paste_text("p1\t7\np2\t8\n", w, cx));
    assert_eq!(text(cx, &t, 2, 1).as_deref(), Some("p1"));
    assert_eq!(text(cx, &t, 3, 2).as_deref(), Some("8"));
    // A block taller than what is below is refused.
    let n = pending(cx, &t);
    select(cx, &t, (4, 1), (4, 1));
    on_tab(cx, &c, &d, |d, w, cx| d.paste_text("x\ny\nz", w, cx));
    assert_eq!(pending(cx, &t), n);

    assert!(apply(cx, &c, &d));
    assert_eq!(pending(cx, &t), 0);
    wait_for(cx, "reloaded", |cx| val(cx, &t, 4, 0).is_some());
    assert_eq!(text(cx, &t, 4, 1).as_deref(), Some("one"), "the clone");
    // The toolbar confirms the apply while the saved animation plays, then lets it go.
    assert!(d.read_with(cx, |d, _| d.saved_for_test()));
    cx.executor().advance_clock(
        crate::anim::Art::Saved.intro_duration() + std::time::Duration::from_secs(2),
    );
    cx.run_until_parked();
    assert!(!d.read_with(cx, |d, _| d.saved_for_test()));
}

/// Acceptance (criterion 5): 1,000 pasted TSV rows become 1,000 pending inserts, applied in one
/// transaction: one bad row rolls all of them back. A header row opens the column mapping.
#[gpui_kit::test]
fn pasting_1000_rows_applies_them_in_one_transaction(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some((c, d, t)) = open_editable(
            cx,
            var,
            "phase12_bulk_paste",
            "id int primary key, name text, qty int not null default 0",
            "(5000, 'existing', 1)",
        ) else {
            continue;
        };
        // Row 1,000 repeats the existing key.
        let tsv: String = (1..=1000)
            .map(|i| {
                let id = if i == 1000 { 5000 } else { i };
                format!("{id}\tname {i}\t{i}\n")
            })
            .collect();
        on_tab(cx, &c, &d, |d, w, cx| d.paste_new_rows_text(&tsv, w, cx));
        assert_eq!(pending(cx, &t), 1000, "{var}");
        assert_eq!(
            d.read_with(cx, |d, cx| d.plan(cx))
                .unwrap()
                .statements
                .len(),
            1000
        );
        apply(cx, &c, &d);
        assert_eq!(pending(cx, &t), 1000, "{var}: nothing applied");
        assert_eq!(
            db_rows(cx, var, "select count(*)::text from phase12_bulk_paste"),
            vec![vec![Some("1".to_owned())]],
            "{var}: one transaction, rolled back"
        );
        // Drop the bad row (the newest new row is the last one pinned) and apply again.
        t.update(cx, |t, _| t.delegate_mut().revert_row(999));
        assert_eq!(pending(cx, &t), 999);
        assert!(apply(cx, &c, &d));
        assert_eq!(pending(cx, &t), 0, "{var}");
        assert_eq!(d.read_with(cx, |d, _| d.last_apply_attempts()), Some(1));
        assert_eq!(
            db_rows(cx, var, "select count(*)::text from phase12_bulk_paste"),
            vec![vec![Some("1000".to_owned())]],
            "{var}"
        );

        // A header names the columns in another order: the mapping dialog opens.
        on_tab(cx, &c, &d, |d, w, cx| {
            d.paste_new_rows_text("QTY\tid\tname\n9\t6001\tx\n", w, cx)
        });
        let m = d
            .read_with(cx, |d, _| d.paste_mapping_for_test())
            .expect("mapping dialog");
        assert_eq!(
            m.read_with(cx, |m, cx| m.mapping_for_test(cx)).targets,
            vec![Some(2), Some(0), Some(1)]
        );
        // Skip the pasted name: the column keeps its default (NULL).
        cx.update_window(c.window, |_, w, cx| {
            m.update(cx, |m, cx| {
                m.map_for_test(2, None, w, cx);
                m.confirm_for_test(w, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(pending(cx, &t), 1);
        assert!(apply(cx, &c, &d));
        assert_eq!(
            db_rows(
                cx,
                var,
                "select name, qty::text from phase12_bulk_paste where id = 6001"
            ),
            vec![vec![None, Some("9".to_owned())]],
            "{var}"
        );
        run_sql(cx, var, "drop table phase12_bulk_paste");
    }
}

/// Auto-submit applies each row change on its own as soon as it is made; a new row waits until
/// the selection leaves it. Production asks first; read-only connections refuse.
#[gpui_kit::test]
fn auto_submit_applies_rows_as_they_are_finished(cx: &mut TestAppContext) {
    let var = "SAVESLOT_TEST_PG_URL";
    let Some((c, d, t)) = open_editable(
        cx,
        var,
        "phase12_bulk_auto",
        "id int primary key, name text",
        "(1, 'one'), (2, 'two')",
    ) else {
        return;
    };

    // Production: turning it on asks first.
    c.conns
        .update(cx, |p, _| p.profile.color = saveslot_core::EnvTag::Prod);
    on_tab(cx, &c, &d, |d, w, cx| d.toggle_auto_submit(w, cx));
    assert!(!d.read_with(cx, |d, _| d.auto_submit()));
    assert!(
        cx.update_window(c.window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
    );
    cx.update_window(c.window, |_, w, cx| w.close_dialog(cx))
        .unwrap();
    c.conns
        .update(cx, |p, _| p.profile.color = saveslot_core::EnvTag::None);

    on_tab(cx, &c, &d, |d, w, cx| d.toggle_auto_submit(w, cx));
    assert!(d.read_with(cx, |d, _| d.auto_submit()));

    // An update is applied straight away.
    let name = CellRange::single((0, 1));
    on_tab(cx, &c, &d, |d, w, cx| {
        d.set_range(name, CellInput::Value("ONE".into()), w, cx)
    });
    wait_for(cx, "submitted", |cx| {
        !d.read_with(cx, |d, _| d.applying()) && pending(cx, &t) == 0
    });
    assert_eq!(
        db_rows(cx, var, "select name from phase12_bulk_auto where id = 1"),
        vec![vec![Some("ONE".to_owned())]]
    );

    // A new row waits while it is selected...
    on_tab(cx, &c, &d, |d, w, cx| d.insert_row(w, cx));
    on_tab(cx, &c, &d, |d, w, cx| {
        d.set_range(
            CellRange::single((0, 0)),
            CellInput::Value("3".into()),
            w,
            cx,
        )
    });
    select(cx, &t, (0, 1), (0, 1));
    assert_eq!(pending(cx, &t), 1, "still on the new row");
    // ...and is applied once the selection leaves it.
    select(cx, &t, (1, 1), (1, 1));
    wait_for(cx, "new row submitted", |cx| {
        !d.read_with(cx, |d, _| d.applying()) && pending(cx, &t) == 0
    });
    assert_eq!(
        db_rows(cx, var, "select count(*)::text from phase12_bulk_auto"),
        vec![vec![Some("3".to_owned())]]
    );

    // A rejected change stays pending, marked, and is not retried until edited.
    on_tab(cx, &c, &d, |d, w, cx| d.insert_row(w, cx));
    on_tab(cx, &c, &d, |d, w, cx| {
        d.set_range(
            CellRange::single((0, 0)),
            CellInput::Value("1".into()),
            w,
            cx,
        )
    });
    select(cx, &t, (2, 1), (2, 1));
    wait_for(cx, "rejected", |cx| {
        !d.read_with(cx, |d, _| d.applying())
            && t.read_with(cx, |t, _| !t.delegate().edit.errors.is_empty())
    });
    assert_eq!(pending(cx, &t), 1, "the duplicate key stays pending");
    select(cx, &t, (1, 1), (1, 1));
    assert!(!d.read_with(cx, |d, _| d.applying()), "not retried");
    run_sql(cx, var, "drop table phase12_bulk_auto");
}

#[gpui_kit::test]
fn auto_submit_is_refused_on_read_only_connections(cx: &mut TestAppContext) {
    let var = "SAVESLOT_TEST_PG_URL";
    let Some((mut profile, pw)) = crate::ui_tests::profile_from(var) else {
        return;
    };
    profile.read_only = true;
    let c = crate::ui_tests::connect_profile(cx, profile, pw, |_| {});
    setup_table(
        cx,
        var,
        "phase12_bulk_ro",
        "id int primary key, name text",
        "(1, 'one')",
    );
    let (d, t) = open_table(cx, &c, "phase12_bulk_ro");
    wait_for(cx, "described", |cx| {
        t.read_with(cx, |t, _| t.delegate().description().is_some())
    });
    on_tab(cx, &c, &d, |d, w, cx| d.toggle_auto_submit(w, cx));
    assert!(!d.read_with(cx, |d, _| d.auto_submit()));
    run_sql(cx, var, "drop table phase12_bulk_ro");
}
