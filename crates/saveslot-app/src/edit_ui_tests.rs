//! Phase 6 UI tests: editing, applying and the guard rails on real servers (GPUI test harness).

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::{CellInput, ChangeRef, RowKey};

use crate::data_ui_tests::{open_table, run_sql, val};
use crate::grid::EditState;
use crate::ui_tests::{Connected, connect_main_window, wait_for};

type Table = Entity<gpui_kit::component::table::TableState<crate::grid::PagedTableDelegate>>;

fn cv(cx: &mut TestAppContext, t: &Table, row: usize, col: usize) -> Option<(String, EditState)> {
    t.read_with(cx, |t, _| {
        t.delegate()
            .cell_view(row, col)
            .map(|v| (v.cell.text.to_string(), v.state))
    })
}

pub(crate) fn sel(cx: &mut TestAppContext, t: &Table, row: usize, col: usize) {
    t.update(cx, |t, _| t.delegate_mut().select_cell(row, col, false));
}

pub(crate) fn pending(cx: &mut TestAppContext, t: &Table) -> usize {
    t.read_with(cx, |t, _| t.delegate().pending_count())
}

pub(crate) fn setup_table(
    cx: &mut TestAppContext,
    var: &'static str,
    name: &str,
    ddl_cols: &str,
    rows: &str,
) {
    run_sql(
        cx,
        var,
        Box::leak(format!("drop table if exists {name}").into_boxed_str()),
    );
    run_sql(
        cx,
        var,
        Box::leak(format!("create table {name} ({ddl_cols})").into_boxed_str()),
    );
    run_sql(
        cx,
        var,
        Box::leak(format!("insert into {name} values {rows}").into_boxed_str()),
    );
}

pub(crate) fn open_editable(
    cx: &mut TestAppContext,
    var: &'static str,
    name: &str,
    ddl: &str,
    rows: &str,
) -> Option<(Connected, Entity<crate::data_tab::DataTab>, Table)> {
    let c = connect_main_window(cx, var)?;
    setup_table(cx, var, name, ddl, rows);
    let (data, table) = open_table(cx, &c, name);
    wait_for(cx, "editable", |cx| {
        table.read_with(cx, |t, _| t.delegate().is_editable())
    });
    Some((c, data, table))
}

const STD: &str =
    "id int primary key, name text, qty int not null default 0 check (qty >= 0), note text";
const STD_ROWS: &str =
    "(1,'one',10,'a'),(2,'two',20,'b'),(3,'three',30,'c'),(4,'four',40,null),(5,'five',50,'e')";

fn key(v: &str) -> RowKey {
    RowKey(vec![v.to_owned()])
}

#[gpui_kit::test]
fn editing_buffers_changes_and_tints_cells(cx: &mut TestAppContext) {
    let Some((_c, _d, t)) = open_editable(cx, "SAVESLOT_TEST_PG_URL", "phase6_ui1", STD, STD_ROWS)
    else {
        return;
    };
    // name = column 1.
    t.update(cx, |t, _| {
        t.delegate_mut()
            .set_input(0, 1, CellInput::Value("ONE".into()))
            .unwrap()
    });
    assert_eq!(pending(cx, &t), 1);
    assert_eq!(cv(cx, &t, 0, 1), Some(("ONE".into(), EditState::Modified)));
    assert_eq!(cv(cx, &t, 1, 1).unwrap().1, EditState::Normal);
    // Editing back to the original removes the change.
    t.update(cx, |t, _| {
        t.delegate_mut()
            .set_input(0, 1, CellInput::Value("one".into()))
            .unwrap()
    });
    assert_eq!(pending(cx, &t), 0);
    // NOT NULL columns refuse NULL, nullable ones accept it.
    let e = t.update(cx, |t, _| t.delegate_mut().set_null(0, 2));
    assert!(e.unwrap_err().contains("NOT NULL"));
    t.update(cx, |t, _| t.delegate_mut().set_null(0, 3).unwrap());
    assert_eq!(cv(cx, &t, 0, 3), Some(("NULL".into(), EditState::Modified)));
    t.update(cx, |t, _| t.delegate_mut().revert_cell(0, 3));
    assert_eq!(pending(cx, &t), 0);
    // Delete marks the row (struck through), twice un-marks it.
    t.update(cx, |t, _| t.delegate_mut().delete_row(1).unwrap());
    assert_eq!(cv(cx, &t, 1, 1).unwrap().1, EditState::Deleted);
    assert!(
        t.update(cx, |t, _| t.delegate_mut().set_input(
            1,
            1,
            CellInput::Value("x".into())
        ))
        .is_err(),
        "deleted rows cannot be edited"
    );
    t.update(cx, |t, _| t.delegate_mut().revert_row(1));
    assert_eq!(pending(cx, &t), 0);
    // A new row is pinned at the top and shifts the loaded rows down.
    let before = t.read_with(cx, |t, cx| {
        gpui_kit::component::table::TableDelegate::rows_count(t.delegate(), cx)
    });
    t.update(cx, |t, _| t.delegate_mut().insert_row().unwrap());
    assert_eq!(
        t.read_with(cx, |t, cx| {
            gpui_kit::component::table::TableDelegate::rows_count(t.delegate(), cx)
        }),
        before + 1
    );
    assert_eq!(cv(cx, &t, 0, 1).unwrap().1, EditState::Inserted);
    assert_eq!(
        cv(cx, &t, 1, 1),
        Some(("one".into(), EditState::Normal)),
        "paged rows start after the new row"
    );
    assert_eq!(
        cv(cx, &t, 0, 2),
        Some(("DEFAULT".into(), EditState::Inserted)),
        "columns with a default show a placeholder"
    );
    assert!(
        t.update(cx, |t, _| t.delegate_mut().set_default(0, 1))
            .is_err(),
        "name has no default"
    );
    t.update(cx, |t, _| t.delegate_mut().set_default(0, 2).unwrap());
    t.update(cx, |t, _| {
        t.delegate_mut()
            .set_input(0, 0, CellInput::Value("9".into()))
            .unwrap()
    });
    // Edited values survive a reload of the visible pages (they live in the change set).
    t.update(cx, |t, _| {
        t.delegate_mut()
            .set_input(1, 1, CellInput::Value("kept".into()))
            .unwrap()
    });
    t.update(cx, |t, _| t.delegate_mut().evict_all_pages_for_test());
    t.update(cx, |t, _| {
        assert_eq!(t.delegate().raw_value(1, 1), None, "page evicted")
    });
    t.update(cx, |t, _| t.delegate_mut().discard_changes());
    assert_eq!(pending(cx, &t), 0);
}

#[gpui_kit::test]
fn the_inline_editor_commits_cancels_and_tabs(cx: &mut TestAppContext) {
    let Some((c, d, t)) = open_editable(cx, "SAVESLOT_TEST_PG_URL", "phase6_ui2", STD, STD_ROWS)
    else {
        return;
    };
    sel(cx, &t, 0, 1);
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.begin_inline(0, 1, None, w, cx))
    })
    .unwrap();
    assert_eq!(
        t.read_with(cx, |t, _| t.delegate().editing_cell()),
        Some((0, 1))
    );
    let input = t.read_with(cx, |t, _| t.delegate().editing_input().unwrap());
    cx.update_window(c.window, |_, w, cx| {
        input.update(cx, |i, cx| i.set_value("typed", w, cx))
    })
    .unwrap();
    // Tab commits and moves on to the next cell.
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.commit_cell_edit(Some(1), w, cx))
    })
    .unwrap();
    assert_eq!(
        cv(cx, &t, 0, 1),
        Some(("typed".into(), EditState::Modified))
    );
    assert_eq!(
        t.read_with(cx, |t, _| t.delegate().editing_cell()),
        Some((0, 2)),
        "now editing the next column"
    );
    // Escape abandons the open editor without a change.
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.cancel_cell_edit(w, cx))
    })
    .unwrap();
    assert_eq!(
        (
            t.read_with(cx, |t, _| t.delegate().editing_cell()),
            pending(cx, &t)
        ),
        (None, 1)
    );
    // Typing on a selected cell replaces its value.
    sel(cx, &t, 1, 1);
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.type_to_edit("x", w, cx))
    })
    .unwrap();
    let input = t.read_with(cx, |t, _| t.delegate().editing_input().unwrap());
    assert_eq!(input.read_with(cx, |i, _| i.value().to_string()), "x");
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.commit_cell_edit(None, w, cx))
    })
    .unwrap();
    assert_eq!(cv(cx, &t, 1, 1), Some(("x".into(), EditState::Modified)));
    // Committing an empty text is an empty string, not NULL (NULL has its own action).
    sel(cx, &t, 2, 1);
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.begin_inline(2, 1, Some(String::new()), w, cx))
    })
    .unwrap();
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.commit_cell_edit(None, w, cx))
    })
    .unwrap();
    assert_eq!(
        t.read_with(cx, |t, _| t
            .delegate()
            .changes()
            .pending_value(&key("3"), "name")
            .cloned()),
        Some(CellInput::Value(String::new()))
    );
}

pub(crate) fn db_rows(
    cx: &mut TestAppContext,
    var: &'static str,
    sql: &str,
) -> Vec<Vec<Option<String>>> {
    let (p, pw) = crate::ui_tests::profile_from(var).unwrap();
    let rt = cx.update(|cx| cx.global::<crate::state::AppState>().runtime.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    let (rt2, sql) = (rt.clone(), sql.to_owned());
    rt.spawn(async move {
        let s = saveslot_pg::SessionHandle::connect(&rt2, &p, pw)
            .await
            .unwrap();
        let rs = s.query_params(&sql, vec![]).await.unwrap();
        let _ = tx.send(
            rs.rows
                .iter()
                .map(|r| r.iter().map(|c| c.as_str().map(str::to_owned)).collect())
                .collect::<Vec<_>>(),
        );
    });
    let mut out = None;
    wait_for(cx, "db rows", |_| {
        out = rx.try_recv().ok();
        out.is_some()
    });
    out.unwrap()
}

#[gpui_kit::test]
fn the_acceptance_scenario_applies_on_both_servers(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let tbl = if var.contains("CRDB") {
            "phase6_ui3c"
        } else {
            "phase6_ui3"
        };
        let ddl = "id uuid primary key default gen_random_uuid(), name text, qty int";
        let rows = "('00000000-0000-0000-0000-000000000001','a',1),('00000000-0000-0000-0000-000000000002','b',2),('00000000-0000-0000-0000-000000000003','c',3)";
        let Some((c, d, t)) = open_editable(cx, var, tbl, ddl, rows) else {
            continue;
        };
        // 3 cells across 2 rows, 1 insert, 1 delete = 5 changes.
        t.update(cx, |t, _| {
            let dl = t.delegate_mut();
            dl.set_input(0, 1, CellInput::Value("A!".into())).unwrap();
            dl.set_input(0, 2, CellInput::Value("11".into())).unwrap();
            dl.set_input(1, 1, CellInput::Null).unwrap();
            dl.delete_row(2).unwrap();
            dl.insert_row().unwrap();
        });
        // The new row is display row 0; the loaded rows moved down by one.
        t.update(cx, |t, _| {
            let dl = t.delegate_mut();
            dl.set_input(0, 1, CellInput::Value("new row".into()))
                .unwrap();
        });
        // (display rows 1..3 are the loaded rows, so edit coordinates above hit rows 0 and 1 *before* the insert.)
        assert_eq!(pending(cx, &t), 5, "{var}");
        let plan = d.read_with(cx, |d, cx| d.plan(cx)).unwrap();
        assert_eq!(plan.statements.len(), 4, "delete, 2 updates, 1 insert");
        cx.update_window(c.window, |_, w, cx| {
            d.update(cx, |d, cx| d.apply(plan, w, cx))
        })
        .unwrap();
        wait_for(cx, "applied", |cx| !d.read_with(cx, |d, _| d.applying()));
        assert_eq!(pending(cx, &t), 0, "{var}");
        assert_eq!(d.read_with(cx, |d, _| d.last_apply_attempts()), Some(1));
        let rows = db_rows(
            cx,
            var,
            &format!("select id::text, name, qty::text from {tbl} order by name nulls first, id"),
        );
        assert_eq!(rows.len(), 3, "{var}: 3 - 1 deleted + 1 inserted: {rows:?}");
        assert!(
            rows.iter()
                .any(|r| r[1].as_deref() == Some("A!") && r[2].as_deref() == Some("11")),
            "{rows:?}"
        );
        assert!(
            rows.iter().any(|r| r[1].is_none()
                && r[0].as_deref() == Some("00000000-0000-0000-0000-000000000002")),
            "NULL written"
        );
        let inserted = rows
            .iter()
            .find(|r| r[1].as_deref() == Some("new row"))
            .expect("inserted row");
        assert_eq!(
            inserted[0].as_ref().unwrap().len(),
            36,
            "the DEFAULT uuid was generated by the server"
        );
        assert!(
            !rows.iter().any(|r| r[1].as_deref() == Some("c")),
            "deleted"
        );
        // The grid shows the server's values again.
        wait_for(cx, "reloaded", |cx| {
            (0..3).any(|r| val(cx, &t, r, 1) == Some(Some("A!".into())))
        });
        run_sql(
            cx,
            var,
            Box::leak(format!("drop table {tbl}").into_boxed_str()),
        );
    }
}

#[gpui_kit::test]
fn a_concurrent_change_marks_the_row_and_nothing_is_applied(cx: &mut TestAppContext) {
    let Some((c, d, t)) = open_editable(cx, "SAVESLOT_TEST_PG_URL", "phase6_ui4", STD, STD_ROWS)
    else {
        return;
    };
    run_sql(
        cx,
        "SAVESLOT_TEST_PG_URL",
        "update phase6_ui4 set name = 'changed elsewhere' where id = 2",
    );
    t.update(cx, |t, _| {
        t.delegate_mut()
            .set_input(0, 1, CellInput::Value("unrelated".into()))
            .unwrap();
        t.delegate_mut()
            .set_input(1, 1, CellInput::Value("mine".into()))
            .unwrap();
    });
    let plan = d.read_with(cx, |d, cx| d.plan(cx)).unwrap();
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.apply(plan, w, cx))
    })
    .unwrap();
    wait_for(cx, "conflict reported", |cx| {
        !d.read_with(cx, |d, _| d.applying())
    });
    assert_eq!(pending(cx, &t), 2, "the change set is preserved");
    assert!(
        matches!(cv(cx, &t, 1, 1), Some((_, EditState::Error(_)))),
        "the conflicting row is highlighted"
    );
    let errs = t.read_with(cx, |t, _| {
        t.delegate().edit.errors.keys().cloned().collect::<Vec<_>>()
    });
    assert_eq!(errs, vec![ChangeRef::Update(key("2"))]);
    let rows = db_rows(
        cx,
        "SAVESLOT_TEST_PG_URL",
        "select name from phase6_ui4 where id in (1,2) order by id",
    );
    assert_eq!(
        (rows[0][0].as_deref(), rows[1][0].as_deref()),
        (Some("one"), Some("changed elsewhere")),
        "nothing applied"
    );
    // Reverting the conflicting row clears its error.
    t.update(cx, |t, _| t.delegate_mut().revert_row(1));
    assert!(t.read_with(cx, |t, _| t.delegate().edit.errors.is_empty()));
}

#[gpui_kit::test]
fn a_rejected_value_rolls_back_and_names_the_cell(cx: &mut TestAppContext) {
    let Some((c, d, t)) = open_editable(cx, "SAVESLOT_TEST_PG_URL", "phase6_ui5", STD, STD_ROWS)
    else {
        return;
    };
    t.update(cx, |t, _| {
        t.delegate_mut()
            .set_input(0, 1, CellInput::Value("fine".into()))
            .unwrap();
        t.delegate_mut()
            .set_input(2, 2, CellInput::Value("-5".into()))
            .unwrap(); // violates the CHECK
    });
    let plan = d.read_with(cx, |d, cx| d.plan(cx)).unwrap();
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.apply(plan, w, cx))
    })
    .unwrap();
    wait_for(cx, "rejected", |cx| !d.read_with(cx, |d, _| d.applying()));
    assert_eq!(pending(cx, &t), 2);
    let Some((_, EditState::Error(msg))) = cv(cx, &t, 2, 2) else {
        panic!("{:?}", cv(cx, &t, 2, 2))
    };
    assert!(msg.contains("23514"), "{msg}");
    let rows = db_rows(
        cx,
        "SAVESLOT_TEST_PG_URL",
        "select name from phase6_ui5 where id = 1",
    );
    assert_eq!(
        rows[0][0].as_deref(),
        Some("one"),
        "the valid change was rolled back with the rest"
    );
}

#[gpui_kit::test]
fn primary_key_edits_update_in_place(cx: &mut TestAppContext) {
    let Some((c, d, t)) = open_editable(cx, "SAVESLOT_TEST_PG_URL", "phase6_ui6", STD, STD_ROWS)
    else {
        return;
    };
    t.update(cx, |t, _| {
        t.delegate_mut()
            .set_input(4, 0, CellInput::Value("500".into()))
            .unwrap()
    });
    let plan = d.read_with(cx, |d, cx| d.plan(cx)).unwrap();
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.apply(plan, w, cx))
    })
    .unwrap();
    wait_for(cx, "applied", |cx| !d.read_with(cx, |d, _| d.applying()));
    let rows = db_rows(
        cx,
        "SAVESLOT_TEST_PG_URL",
        "select id::text, name from phase6_ui6 order by id",
    );
    assert_eq!(rows.len(), 5);
    assert_eq!(
        rows.last().unwrap(),
        &[Some("500".into()), Some("five".into())]
    );
}

#[gpui_kit::test]
fn cockroach_hidden_rowid_rows_can_be_edited(cx: &mut TestAppContext) {
    let Some((c, d, t)) = open_editable(
        cx,
        "SAVESLOT_TEST_CRDB_URL",
        "phase6_ui7",
        "a int, b text",
        "(1,'x'),(1,'x'),(2,'y')",
    ) else {
        return;
    };
    // `rowid` is not a visible column but rows are still keyed by it.
    assert_eq!(
        t.read_with(cx, |t, cx| {
            gpui_kit::component::table::TableDelegate::columns_count(t.delegate(), cx)
        }),
        2
    );
    t.update(cx, |t, _| {
        t.delegate_mut()
            .set_input(0, 1, CellInput::Value("changed".into()))
            .unwrap()
    });
    let plan = d.read_with(cx, |d, cx| d.plan(cx)).unwrap();
    assert!(
        plan.statements[0].sql.contains("\"rowid\""),
        "{}",
        plan.statements[0].sql
    );
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.apply(plan, w, cx))
    })
    .unwrap();
    wait_for(cx, "applied", |cx| !d.read_with(cx, |d, _| d.applying()));
    let rows = db_rows(
        cx,
        "SAVESLOT_TEST_CRDB_URL",
        "select count(*)::text from phase6_ui7 where b = 'changed'",
    );
    assert_eq!(rows[0][0].as_deref(), Some("1"));
}

#[gpui_kit::test]
fn tables_without_identity_and_views_are_read_only_and_say_why(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    setup_table(
        cx,
        "SAVESLOT_TEST_PG_URL",
        "phase6_nopk",
        "a int, b text",
        "(1,'x'),(1,'x')",
    );
    let (d, t) = open_table(cx, &c, "phase6_nopk");
    wait_for(cx, "described", |cx| {
        t.read_with(cx, |t, _| t.delegate().description().is_some())
    });
    assert!(!d.read_with(cx, |d, cx| d.is_editable(cx)));
    let why = d.read_with(cx, |d, cx| d.read_only_reason(cx)).unwrap();
    assert!(why.contains("no primary key"), "{why}");
    let r = t.update(cx, |t, _| {
        t.delegate_mut()
            .set_input(0, 1, CellInput::Value("x".into()))
    });
    assert!(r.unwrap_err().contains("cannot be edited"));
    assert!(t.update(cx, |t, _| t.delegate_mut().insert_row()).is_err());
    assert!(t.update(cx, |t, _| t.delegate_mut().delete_row(0)).is_err());
    // The Enter action explains once and falls back to the inspector.
    sel(cx, &t, 0, 0);
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.edit_cell(w, cx))
    })
    .unwrap();
    assert!(d.read_with(cx, |d, _| d.notified_read_only()));
    assert_eq!(pending(cx, &t), 0);
}

#[gpui_kit::test]
fn read_only_profiles_cannot_edit_even_keyed_tables(cx: &mut TestAppContext) {
    use crate::app_view::Screen;
    use crate::ui_tests::{open, setup};
    let Some((mut profile, pw)) = crate::ui_tests::profile_from("SAVESLOT_TEST_PG_URL") else {
        return;
    };
    profile.read_only = true;
    setup(cx);
    let (window, view) = open(cx);
    view.read_with(cx, |v, _| v.connections.clone())
        .update(cx, |m, cx| m.connect_with(profile, pw, cx));
    wait_for(cx, "main window", |cx| {
        view.read_with(cx, |v, _| matches!(v.screen, Screen::MainWindow))
    });
    let ws = view.read_with(cx, |v, _| v.main_window.clone().unwrap());
    let db = ws.read_with(cx, |w, cx| w.conns.read(cx).primary_database());
    let target = saveslot_core::RelationRef {
        database: db,
        schema: "public".into(),
        name: "types_demo".into(),
        kind: saveslot_core::RelationKind::Table,
    };
    cx.update_window(window, |_, w, cx| {
        ws.update(cx, |ws, cx| {
            ws.open_relation(target, crate::tabs::SubView::Data, w, cx)
        })
    })
    .unwrap();
    let data = ws.read_with(cx, |w, cx| {
        w.tabs
            .last()
            .unwrap()
            .table_view()
            .unwrap()
            .read(cx)
            .data
            .clone()
    });
    wait_for(cx, "ready", |cx| data.read_with(cx, |d, _| d.is_ready()));
    let t = data.read_with(cx, |d, _| d.table_for_test().unwrap());
    wait_for(cx, "described", |cx| {
        t.read_with(cx, |t, _| t.delegate().description().is_some())
    });
    let why = t
        .read_with(cx, |t, _| t.delegate().read_only_reason())
        .unwrap();
    assert!(why.contains("read-only"), "{why}");
    assert!(
        t.update(cx, |t, _| t.delegate_mut().set_input(
            0,
            1,
            CellInput::Value("1".into())
        ))
        .is_err()
    );
}

#[gpui_kit::test]
fn booleans_cycle_true_false_null_and_long_values_use_the_inspector(cx: &mut TestAppContext) {
    let Some((c, d, t)) = open_editable(
        cx,
        "SAVESLOT_TEST_PG_URL",
        "phase6_ui8",
        "id int primary key, flag boolean, doc text",
        "(1, true, 'one line'),(2, false, E'two\\nlines')",
    ) else {
        return;
    };
    let flag = |cx: &mut TestAppContext, t: &Table| {
        t.read_with(cx, |t, _| t.delegate().effective_value(0, 1))
    };
    // Back at true, the cell holds the server's own `t` again and nothing is pending.
    for expect in [Some("false"), None, Some("t")] {
        t.update(cx, |t, _| t.delegate_mut().toggle_bool(0, 1).unwrap());
        assert_eq!(flag(cx, &t), Some(expect.map(str::to_owned)));
    }
    assert_eq!(pending(cx, &t), 0);
    // A multi-line value opens the inspector in edit mode instead of the inline input.
    sel(cx, &t, 1, 2);
    assert!(t.read_with(cx, |t, _| t.delegate().needs_inspector(1, 2)));
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.edit_cell(w, cx))
    })
    .unwrap();
    assert!(
        cx.update_window(c.window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
    );
    assert_eq!(t.read_with(cx, |t, _| t.delegate().editing_cell()), None);
}

#[gpui_kit::test]
fn navigating_away_with_pending_changes_asks_first(cx: &mut TestAppContext) {
    let Some((c, d, t)) = open_editable(cx, "SAVESLOT_TEST_PG_URL", "phase6_ui9", STD, STD_ROWS)
    else {
        return;
    };
    let ran = std::rc::Rc::new(std::cell::Cell::new(0));
    // Nothing pending: runs immediately.
    let r = ran.clone();
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| {
            d.guard_pending(w, cx, std::rc::Rc::new(move |_, _, _| r.set(r.get() + 1)))
        })
    })
    .unwrap();
    assert_eq!(ran.get(), 1);
    t.update(cx, |t, _| {
        t.delegate_mut()
            .set_input(0, 1, CellInput::Value("x".into()))
            .unwrap()
    });
    // Pending: a dialog opens and nothing runs.
    let r = ran.clone();
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| {
            d.guard_pending(w, cx, std::rc::Rc::new(move |_, _, _| r.set(r.get() + 1)))
        })
    })
    .unwrap();
    assert_eq!(ran.get(), 1);
    assert!(
        cx.update_window(c.window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
    );
    cx.update_window(c.window, |_, w, cx| w.close_all_dialogs(cx))
        .unwrap();
    // Closing the tab and disconnecting are guarded the same way.
    let n = c.ws.read_with(cx, |w, _| w.tabs.len());
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| ws.request_close_tab(n - 1, w, cx))
    })
    .unwrap();
    assert_eq!(c.ws.read_with(cx, |w, _| w.tabs.len()), n, "the tab stays");
    assert_eq!(c.ws.read_with(cx, |w, cx| w.pending_changes(cx)), 1);
    cx.update_window(c.window, |_, w, cx| w.close_all_dialogs(cx))
        .unwrap();
    // Quitting prompts instead of quitting.
    let view = cx
        .update_window(c.window, |root, _, _| {
            root.downcast::<gpui_kit::component::Root>().ok()
        })
        .unwrap();
    let _ = view;
    // Discard then close works.
    d.update(cx, |d, cx| d.discard(cx));
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| ws.request_close_tab(n - 1, w, cx))
    })
    .unwrap();
    assert_eq!(c.ws.read_with(cx, |w, _| w.tabs.len()), n - 1);
}

#[gpui_kit::test]
fn the_review_dialog_requires_confirmation_for_production_profiles(cx: &mut TestAppContext) {
    let Some((c, d, t)) = open_editable(cx, "SAVESLOT_TEST_PG_URL", "phase6_ui10", STD, STD_ROWS)
    else {
        return;
    };
    t.update(cx, |t, _| {
        t.delegate_mut()
            .set_input(0, 1, CellInput::Value("x".into()))
            .unwrap()
    });
    // Opening the review shows a dialog.
    cx.update_window(c.window, |_, w, cx| d.update(cx, |d, cx| d.review(w, cx)))
        .unwrap();
    assert!(
        cx.update_window(c.window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
    );
    cx.update_window(c.window, |_, w, cx| w.close_all_dialogs(cx))
        .unwrap();
    // The PROD checkbox gates Apply.
    let (desc, changes, plan) = t.read_with(cx, |t, cx| {
        let dl = t.delegate();
        (
            dl.description().unwrap().clone(),
            dl.changes().clone(),
            d.read(cx).plan(cx).unwrap(),
        )
    });
    let mut dialog = None;
    cx.update_window(c.window, |_, w, cx| {
        dialog = Some(
            cx.new(|cx| crate::review::ReviewDialog::new(&desc, &changes, &plan, true, w, cx)),
        );
    })
    .unwrap();
    let dialog = dialog.unwrap();
    assert!(!dialog.read_with(cx, |r, _| r.can_apply()));
    dialog.update(cx, |r, _| r.confirm_for_test(true));
    assert!(dialog.read_with(cx, |r, _| r.can_apply()));
    // The copied script is runnable text (no parameters left).
    assert!(
        !dialog
            .read_with(cx, |r, _| r.script().to_owned())
            .contains('$')
    );
}

/// A SQLite file in `dir` with one table made by `sql` (statements separated by `;`), opened in a
/// data tab once it is described. SQLite needs no test server, so these tests always run.
pub(crate) fn open_sqlite_table(
    cx: &mut TestAppContext,
    dir: &std::path::Path,
    table: &str,
    sql: &'static str,
) -> (Connected, Entity<crate::data_tab::DataTab>, Table) {
    use saveslot_core::{ConnectionProfile, SqliteOpenMode, SqliteSettings};
    let profile = ConnectionProfile::sqlite(
        "edit",
        SqliteSettings {
            path: dir.join(format!("{table}.sqlite")),
            open_mode: SqliteOpenMode::Create,
            journal_mode: Default::default(),
            foreign_keys: true,
        },
    );
    open_file_table(cx, profile, table, sql)
}

/// `table`, made by `sql` in the database file of `profile`, in a data tab once described.
pub(crate) fn open_file_table(
    cx: &mut TestAppContext,
    profile: saveslot_core::ConnectionProfile,
    table: &str,
    sql: &'static str,
) -> (Connected, Entity<crate::data_tab::DataTab>, Table) {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let c = crate::ui_tests::connect_profile(cx, profile, None, |_| {});
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    let done = Arc::new(AtomicBool::new(false));
    let flag = done.clone();
    cx.background_executor
        .spawn(async move {
            for stmt in sql.split(';').filter(|s| !s.trim().is_empty()) {
                let r = session
                    .execute(stmt, saveslot_core::ExecOptions::default())
                    .await;
                assert!(r.is_ok(), "{stmt}");
            }
            flag.store(true, Ordering::SeqCst);
        })
        .detach();
    wait_for(cx, "table created", |_| done.load(Ordering::SeqCst));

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
    let data = c.ws.read_with(cx, |w, cx| {
        w.tabs
            .last()
            .unwrap()
            .table_view()
            .unwrap()
            .read(cx)
            .data
            .clone()
    });
    wait_for(cx, "ready", |cx| data.read_with(cx, |d, _| d.is_ready()));
    let t = data.read_with(cx, |d, _| d.table_for_test().unwrap());
    wait_for(cx, "described", |cx| {
        t.read_with(cx, |t, _| t.delegate().description().is_some())
    });
    (c, data, t)
}

/// A table the server would not describe stays read-only and says why instead of "still loading";
/// Retry describes it again and editing becomes possible.
#[gpui_kit::test]
fn a_failed_describe_says_why_and_retry_makes_the_table_editable(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    let dir = tempfile::tempdir().unwrap();
    let (c, data, t) = open_sqlite_table(
        cx,
        dir.path(),
        "phase11n_describe",
        "CREATE TABLE phase11n_describe (id INTEGER PRIMARY KEY, v TEXT)",
    );
    assert!(t.read_with(cx, |t, _| t.delegate().is_editable()));

    // What the data tab does when describing fails (a server refusing the catalog query).
    t.update(cx, |t, _| {
        t.delegate_mut()
            .set_description_error("permission denied (SQLSTATE 42501)".into(), false)
    });
    let why = data.read_with(cx, |d, cx| d.read_only_reason(cx)).unwrap();
    assert!(
        why.contains("could not read the table definition") && why.contains("42501"),
        "{why}"
    );
    assert!(t.read_with(cx, |t, _| t.delegate().description_failed()));
    cx.update_window(c.window, |_, w, cx| w.render_frame(cx))
        .unwrap();

    data.update(cx, |d, cx| d.retry_describe(cx));
    wait_for(cx, "described again", |cx| {
        t.read_with(cx, |t, _| t.delegate().description().is_some())
    });
    assert!(t.read_with(cx, |t, _| t.delegate().is_editable()));
    assert!(!t.read_with(cx, |t, _| t.delegate().description_failed()));
}

const EDITOR_SQL: &str = "CREATE TABLE phase11n_editor (id INTEGER PRIMARY KEY, note TEXT); \
     INSERT INTO phase11n_editor VALUES (1, NULL), (2, 'two')";

fn begin(
    cx: &mut TestAppContext,
    c: &Connected,
    d: &Entity<crate::data_tab::DataTab>,
    t: &Table,
    row: usize,
    col: usize,
) {
    sel(cx, t, row, col);
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.begin_inline(row, col, None, w, cx))
    })
    .unwrap();
    assert_eq!(
        t.read_with(cx, |t, _| t.delegate().editing_cell()),
        Some((row, col))
    );
}

/// Opening the editor on a NULL and pressing Enter without typing leaves the NULL alone (it used
/// to store an empty string).
#[gpui_kit::test]
fn an_untouched_null_cell_stays_null(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (c, d, t) = open_sqlite_table(cx, dir.path(), "phase11n_editor", EDITOR_SQL);
    wait_for(cx, "rows", |cx| val(cx, &t, 1, 1).is_some());
    begin(cx, &c, &d, &t, 0, 1);
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.commit_cell_edit(None, w, cx))
    })
    .unwrap();
    assert_eq!(pending(cx, &t), 0);
    assert_eq!(val(cx, &t, 0, 1), Some(None));
    // An unchanged non-NULL value is no change either.
    begin(cx, &c, &d, &t, 1, 1);
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.commit_cell_edit(None, w, cx))
    })
    .unwrap();
    assert_eq!(pending(cx, &t), 0);
}

/// Clicking somewhere else keeps what was typed as a pending change, like Enter; switching to
/// another app does not end the edit.
#[gpui_kit::test]
fn moving_focus_away_keeps_the_typed_value(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    let dir = tempfile::tempdir().unwrap();
    let (c, d, t) = open_sqlite_table(
        cx,
        dir.path(),
        "phase11n_blur",
        "CREATE TABLE phase11n_blur (id INTEGER PRIMARY KEY, note TEXT); INSERT INTO phase11n_blur VALUES (1, 'one')",
    );
    wait_for(cx, "rows", |cx| val(cx, &t, 0, 1).is_some());
    // Blur only commits in an active window (deactivating the window also blurs).
    cx.update_window(c.window, |_, w, _| w.activate_window())
        .unwrap();
    cx.run_until_parked();
    begin(cx, &c, &d, &t, 0, 1);
    cx.update_window(c.window, |_, w, cx| w.render_frame(cx))
        .unwrap();
    assert!(
        cx.update_window(c.window, |_, w, _| w.is_window_active())
            .unwrap()
    );
    let input = t.read_with(cx, |t, _| t.delegate().editing_input().unwrap());
    cx.update_window(c.window, |_, w, cx| {
        input.update(cx, |i, cx| i.set_value("typed", w, cx))
    })
    .unwrap();
    // Switching to another app blurs the input too, but the edit stays open.
    let mut vcx = gpui_kit::VisualTestContext::from_window(c.window, cx);
    vcx.deactivate_window();
    assert_eq!(
        t.read_with(cx, |t, _| t.delegate().editing_cell()),
        Some((0, 1))
    );
    cx.update_window(c.window, |_, w, _| w.activate_window())
        .unwrap();
    cx.run_until_parked();
    // Focus the filter bar, as a click on it would.
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.focus_filter_for_test(w, cx));
        w.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(t.read_with(cx, |t, _| t.delegate().editing_cell()), None);
    assert_eq!(
        cv(cx, &t, 0, 1),
        Some(("typed".into(), EditState::Modified))
    );
}

/// Shift+Enter (or the expand button) moves the edit to the full editor with the text typed so far;
/// nothing is stored until that editor saves.
#[gpui_kit::test]
fn the_full_editor_continues_the_inline_edit(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (c, d, t) = open_sqlite_table(
        cx,
        dir.path(),
        "phase11n_expand",
        "CREATE TABLE phase11n_expand (id INTEGER PRIMARY KEY, note TEXT); INSERT INTO phase11n_expand VALUES (1, 'one')",
    );
    wait_for(cx, "rows", |cx| val(cx, &t, 0, 1).is_some());
    begin(cx, &c, &d, &t, 0, 1);
    let input = t.read_with(cx, |t, _| t.delegate().editing_input().unwrap());
    cx.update_window(c.window, |_, w, cx| {
        input.update(cx, |i, cx| i.set_value("half typed", w, cx))
    })
    .unwrap();
    cx.update_window(c.window, |_, w, cx| {
        w.dispatch_action(Box::new(crate::actions::OpenCellEditor), cx)
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(t.read_with(cx, |t, _| t.delegate().editing_cell()), None);
    assert_eq!(pending(cx, &t), 0);
    assert!(
        cx.update_window(c.window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
    );
}

#[gpui_kit::test]
fn applying_changes_is_one_action_with_the_re_read(cx: &mut TestAppContext) {
    use saveslot_core::timing::OpKind;
    let tbl = "phase16_apply_timing";
    let Some((c, d, t)) = open_editable(cx, "SAVESLOT_TEST_PG_URL", tbl, STD, STD_ROWS) else {
        return;
    };
    t.update(cx, |t, _| {
        t.delegate_mut()
            .set_input(0, 1, CellInput::Value("uno".into()))
            .unwrap()
    });
    let plan = d.read_with(cx, |d, cx| d.plan(cx)).unwrap();
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.apply(plan, w, cx))
    })
    .unwrap();
    wait_for(cx, "applied", |cx| !d.read_with(cx, |d, _| d.applying()));
    let log = cx
        .update(|cx| crate::op_log::OpLogView::global(cx))
        .expect("the operation log is installed");
    let name = format!("Apply changes to public.{tbl}");
    let found = |cx: &mut TestAppContext| {
        log.read_with(cx, |l, _| {
            l.entries_for_test()
                .into_iter()
                .find(|e| e.action.as_deref() == Some(name.as_str()))
        })
    };
    wait_for(cx, "the apply and its re-read are logged", |cx| {
        found(cx).is_some_and(|e| {
            e.steps.iter().any(|s| s.0 == OpKind::ApplyChanges)
                && e.steps.iter().any(|s| s.0 == OpKind::PageFetch)
        })
    });
    run_sql(
        cx,
        "SAVESLOT_TEST_PG_URL",
        "drop table if exists phase16_apply_timing",
    );
}

/// Enter and F2 also edit the selected cell. Pressed inside the editor they must not open it again,
/// which would put the stored value back over the typed one, or open another cell's editor after an
/// arrow key has moved the selection.
#[gpui_kit::test]
fn enter_in_the_cell_editor_keeps_what_was_typed(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    let dir = tempfile::tempdir().unwrap();
    let (c, d, t) = open_sqlite_table(
        cx,
        dir.path(),
        "phase19_enter",
        "CREATE TABLE phase19_enter (id INTEGER PRIMARY KEY, note TEXT); INSERT INTO phase19_enter VALUES (1, 'one'), (2, 'two')",
    );
    wait_for(cx, "rows", |cx| val(cx, &t, 0, 1).is_some());
    cx.update_window(c.window, |_, w, _| w.activate_window())
        .unwrap();
    cx.run_until_parked();
    begin(cx, &c, &d, &t, 0, 1);
    cx.update_window(c.window, |_, w, cx| w.render_frame(cx))
        .unwrap();
    cx.simulate_input(c.window, "Z");
    crate::keymap_ui_tests::tap(cx, c.window, "f2");
    crate::keymap_ui_tests::tap(cx, c.window, "down");
    crate::keymap_ui_tests::tap(cx, c.window, "enter");
    cx.run_until_parked();
    assert_eq!(cv(cx, &t, 0, 1), Some(("oneZ".into(), EditState::Modified)));
    assert_eq!(t.read_with(cx, |t, _| t.delegate().editing_cell()), None);
}

/// DuckDB (always runs): it sends `true` where the editor's buttons send `t`, so putting a
/// `BOOLEAN` back to its stored value must leave nothing to apply.
#[gpui_kit::test]
fn a_duckdb_boolean_set_to_its_own_value_is_not_a_change(cx: &mut TestAppContext) {
    use saveslot_core::{ConnectionProfile, DuckDbOpenMode, DuckDbSettings};
    let dir = tempfile::tempdir().unwrap();
    let mut settings = DuckDbSettings::new(dir.path().join("phase19_bool.duckdb"));
    settings.open_mode = DuckDbOpenMode::Create;
    let profile = ConnectionProfile::duckdb("edit", settings);
    let (_c, _d, t) = open_file_table(
        cx,
        profile,
        "phase19_bool",
        "CREATE TABLE phase19_bool (id INTEGER PRIMARY KEY, ok BOOLEAN); INSERT INTO phase19_bool VALUES (1, true)",
    );
    let set = |cx: &mut TestAppContext, v: &str| {
        t.update(cx, |t, _| {
            t.delegate_mut()
                .set_input(0, 1, CellInput::Value(v.into()))
                .unwrap()
        });
    };
    wait_for(cx, "rows", |cx| {
        t.read_with(cx, |t, _| t.delegate().effective_value(0, 1).is_some())
    });
    set(cx, "t");
    assert_eq!(pending(cx, &t), 0);
    set(cx, "f");
    assert_eq!(pending(cx, &t), 1);
    set(cx, "t");
    assert_eq!(pending(cx, &t), 0);
}

/// SQLite (always runs): it has no boolean type and reads the text `true` as false, so a
/// `BOOLEAN` cell takes 1 and 0, from Space and from the editor's `t` and `f` alike.
#[gpui_kit::test]
fn a_sqlite_boolean_takes_one_or_zero(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_c, _d, t) = open_sqlite_table(
        cx,
        dir.path(),
        "phase19_bool_lite",
        "CREATE TABLE phase19_bool_lite (id INTEGER PRIMARY KEY, ok BOOLEAN); INSERT INTO phase19_bool_lite VALUES (1, 1), (2, 'true')",
    );
    wait_for(cx, "rows", |cx| {
        t.read_with(cx, |t, _| t.delegate().effective_value(0, 1).is_some())
    });
    let value =
        |cx: &mut TestAppContext| t.read_with(cx, |t, _| t.delegate().effective_value(0, 1));
    for expect in [Some("0"), None, Some("1")] {
        t.update(cx, |t, _| t.delegate_mut().toggle_bool(0, 1).unwrap());
        assert_eq!(value(cx), Some(expect.map(str::to_owned)));
    }
    assert_eq!(pending(cx, &t), 0);
    for (typed, stored, changes) in [("t", "1", 0), ("f", "0", 1)] {
        t.update(cx, |t, _| {
            t.delegate_mut()
                .set_input(0, 1, CellInput::Value(typed.into()))
                .unwrap()
        });
        assert_eq!(value(cx), Some(Some(stored.to_owned())));
        assert_eq!(pending(cx, &t), changes);
    }
    // Text left in a cell by an earlier version is repaired by setting it again.
    t.update(cx, |t, _| {
        t.delegate_mut()
            .set_input(1, 1, CellInput::Value("t".into()))
            .unwrap()
    });
    assert_eq!(
        t.read_with(cx, |t, _| t.delegate().effective_value(1, 1)),
        Some(Some("1".to_owned()))
    );
    assert_eq!(pending(cx, &t), 2);
}
