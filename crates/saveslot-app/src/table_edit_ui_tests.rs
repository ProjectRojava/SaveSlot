//! "Modify table…" in the table's Structure tab (ADR-071), on every engine: it opens there and
//! not in a dialog, keeps its edits when asked again, asks before a tab with edits closes,
//! refuses while data edits wait, runs and shows the new structure, and follows a rename.

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::{ConnectionProfile, RelationKind, RelationRef, SqliteOpenMode, SqliteSettings};

use crate::sidebar::SidebarEvent;
use crate::structure::StructureTab;
use crate::table_dialog::{Field, TableDialog};
use crate::table_dialog_ui_tests::run_sql;
use crate::tabs::SubView;
use crate::ui_tests::{Connected, connect_main_window, connect_profile, wait_for};

fn relation(cx: &mut TestAppContext, c: &Connected, schema: &str, name: &str) -> RelationRef {
    RelationRef {
        database: c.conns.read_with(cx, |p, _| p.primary_database()),
        schema: schema.into(),
        name: name.into(),
        kind: RelationKind::Table,
    }
}

/// "Modify table…" from the explorer; the Structure view of the table's tab and its form.
fn modify(
    cx: &mut TestAppContext,
    c: &Connected,
    r: &RelationRef,
) -> (Entity<StructureTab>, Entity<TableDialog>) {
    let event = SidebarEvent::ModifyTable(r.clone());
    c.sidebar.update(cx, |_, cx| cx.emit(event));
    cx.run_until_parked();
    let structure = structure_of(cx, c, r).expect("the table's tab");
    let editor = structure
        .read_with(cx, |s, _| s.editor_for_test())
        .expect("the form in the Structure tab");
    draw(cx, c); // the loading view, when the schema is still being read
    wait_for(cx, "form", |cx| {
        editor.read_with(cx, |d, _| d.preview_for_test().is_some())
    });
    draw(cx, c);
    (structure, editor)
}

fn draw(cx: &mut TestAppContext, c: &Connected) {
    use gpui_kit::test::TestWindowExt as _;
    cx.update_window(c.window, |_, w, cx| w.render_frame(cx))
        .unwrap();
}

fn structure_of(
    cx: &mut TestAppContext,
    c: &Connected,
    r: &RelationRef,
) -> Option<Entity<StructureTab>> {
    c.ws.read_with(cx, |w, cx| {
        let t = w.tabs.iter().find(|t| t.object() == Some(r))?;
        let v = t.table_view()?.read(cx);
        (v.sub == SubView::Structure).then(|| v.structure.clone())
    })
}

fn dialog_open(cx: &mut TestAppContext, c: &Connected) -> bool {
    cx.update_window(c.window, |_, w, cx| w.has_active_dialog(cx))
        .unwrap()
}

fn execute(cx: &mut TestAppContext, c: &Connected, d: &Entity<TableDialog>) {
    d.update(cx, |d, _| d.confirm_for_test());
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.execute_for_test(w, cx))
    })
    .unwrap();
}

fn check(cx: &mut TestAppContext, c: &Connected, schema: &str, name: &str) {
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    let q = |t: &str| format!("{schema}.phase14_te_{t}");
    for sql in [
        format!("DROP TABLE IF EXISTS {}", q("t")),
        format!("DROP TABLE IF EXISTS {}", q("renamed")),
        format!("CREATE TABLE {} (id INT PRIMARY KEY, name TEXT)", q("t")),
        format!("INSERT INTO {} VALUES (1, 'one')", q("t")),
    ] {
        assert!(run_sql(cx, &session, &sql), "{name}: {sql}");
    }
    let r = relation(cx, c, schema, "phase14_te_t");

    // Opens in the tab, not in a dialog; a clean form closes without asking.
    let (structure, editor) = modify(cx, c, &r);
    assert!(!dialog_open(cx, c), "{name}: no dialog");
    assert!(!editor.read_with(cx, |d, _| d.dirty()), "{name}");
    cx.update_window(c.window, |_, w, cx| {
        editor.update(cx, |d, cx| d.cancel_for_test(w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    assert!(
        structure.read_with(cx, |s, _| s.editor_for_test().is_none()),
        "{name}: cancelled"
    );

    // An edit makes it dirty; asking again keeps the same form and its edit.
    let (structure, editor) = modify(cx, c, &r);
    cx.update_window(c.window, |_, w, cx| {
        editor.update(cx, |d, cx| {
            d.edit_for_test(|draft| draft.add_column(), w, cx)
        })
    })
    .unwrap();
    let last = editor.read_with(cx, |d, _| d.column_count_for_test()) - 1;
    cx.update_window(c.window, |_, w, cx| {
        editor.update(cx, |d, cx| {
            d.type_for_test(Field::ColumnName(last), "added", w, cx);
            d.type_for_test(Field::ColumnType(last), "TEXT", w, cx);
        })
    })
    .unwrap();
    assert!(editor.read_with(cx, |d, _| d.dirty()), "{name}");
    // The new column's details, open, are drawn too.
    editor.update(cx, |d, cx| d.expand_for_test(last, cx));
    draw(cx, c);
    let (_, again) = modify(cx, c, &r);
    assert_eq!(again, editor, "{name}: the same form");
    assert_eq!(c.ws.read_with(cx, |w, cx| w.table_edits(cx)), 1, "{name}");

    // Closing the tab asks first and closes nothing yet.
    let ix =
        c.ws.read_with(cx, |w, _| {
            w.tabs.iter().position(|t| t.object() == Some(&r))
        })
        .expect("the tab");
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| ws.request_close_tab(ix, w, cx))
    })
    .unwrap();
    assert!(dialog_open(cx, c), "{name}: asked before closing");
    assert!(structure_of(cx, c, &r).is_some(), "{name}: still open");
    cx.update_window(c.window, |_, w, cx| w.close_all_dialogs(cx))
        .unwrap();

    // Data edits made meanwhile, in the same tab, stop it from running.
    let data = c.ws.read_with(cx, |w, cx| {
        let t = w.tabs.iter().find(|t| t.object() == Some(&r)).expect("tab");
        t.table_view().expect("table").read(cx).data.clone()
    });
    wait_for(cx, "rows loaded and editable", |cx| {
        data.read_with(cx, |d, cx| {
            d.table_for_test()
                .is_some_and(|t| t.read(cx).delegate().is_editable())
        })
    });
    let table = data.read_with(cx, |d, _| d.table_for_test()).expect("rows");
    wait_for(cx, "a row marked for deletion", |cx| {
        table.update(cx, |t, _| t.delegate_mut().delete_row(0).is_ok())
    });
    execute(cx, c, &editor);
    cx.run_until_parked();
    let (running, error, _) = editor.read_with(cx, |d, _| d.outcome_for_test());
    assert!(
        !running && error.is_some_and(|e| e.contains("pending data changes")),
        "{name}: refused"
    );
    data.update(cx, |d, cx| d.discard(cx));

    // Runs, closes the form and shows the new column.
    execute(cx, c, &editor);
    wait_for(cx, "the form to close", |cx| {
        structure.read_with(cx, |s, _| s.editor_for_test().is_none())
    });
    wait_for(cx, "the new column", |cx| {
        structure.read_with(cx, |s, _| {
            s.description()
                .is_some_and(|d| d.columns.iter().any(|c| c.name == "added"))
        })
    });
    assert_eq!(c.ws.read_with(cx, |w, cx| w.table_edits(cx)), 0, "{name}");

    // A rename opens the table under its new name.
    let (_, editor) = modify(cx, c, &r);
    cx.update_window(c.window, |_, w, cx| {
        editor.update(cx, |d, cx| {
            d.type_for_test(Field::Name, "phase14_te_renamed", w, cx)
        })
    })
    .unwrap();
    execute(cx, c, &editor);
    let renamed = relation(cx, c, schema, "phase14_te_renamed");
    wait_for(cx, "the renamed table's tab", |cx| {
        structure_of(cx, c, &renamed).is_some() && structure_of(cx, c, &r).is_none()
    });

    assert!(
        run_sql(cx, &session, &format!("DROP TABLE {}", q("renamed"))),
        "{name}"
    );
}

#[gpui_kit::test]
fn a_table_is_changed_in_its_structure_tab_on_both_servers(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            eprintln!("SKIP: {var} not set");
            continue;
        };
        let session = c.conns.read_with(cx, |p, _| p.session.clone());
        assert!(run_sql(
            cx,
            &session,
            "CREATE SCHEMA IF NOT EXISTS phase14_te"
        ));
        check(cx, &c, "phase14_te", var);
        assert!(run_sql(cx, &session, "DROP SCHEMA phase14_te"), "{var}");
    }
}

#[gpui_kit::test]
fn a_table_is_changed_in_its_structure_tab_on_sqlite(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let profile = ConnectionProfile::sqlite(
        "table edit",
        SqliteSettings {
            path: dir.path().join("table_edit.sqlite"),
            open_mode: SqliteOpenMode::Create,
            journal_mode: Default::default(),
            foreign_keys: true,
        },
    );
    let c = connect_profile(cx, profile, None, |_| {});
    check(cx, &c, "main", "sqlite");
}
