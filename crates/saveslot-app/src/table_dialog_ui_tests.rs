//! The table dialog on a SQLite file, so it runs everywhere: what runs is what was previewed, a
//! table that changed on the server is not touched, production asks first, read-only refuses.

use std::sync::{Arc, Mutex};

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, Entity, ParentElement as _, TestAppContext};
use saveslot_core::{
    ConnectionProfile, EnvTag, ExecOptions, SqliteOpenMode, SqliteSettings, StatementOutcome,
};
use saveslot_model::ConstraintKind;
use saveslot_pg::{DriverRuntime, SessionHandle};
use saveslot_schema::{new_constraint, new_index};

use crate::table_dialog::{Field, Tab, TableDialog, TableTarget};
use crate::ui_tests::{Connected, connect_profile, has_label, rows, wait_for};

struct Fixture {
    c: Connected,
    session: SessionHandle,
    _dir: tempfile::TempDir,
}

/// Run `sql` on `session` from the test thread; whether the engine accepted it.
pub(crate) fn run_sql(cx: &mut TestAppContext, session: &SessionHandle, sql: &str) -> bool {
    let result = Arc::new(Mutex::new(None));
    let (slot, s, sql) = (result.clone(), session.clone(), sql.to_owned());
    cx.background_executor
        .spawn(async move {
            let ok = s
                .execute(&sql, ExecOptions::default())
                .await
                .is_ok_and(|r| !matches!(r.outcome, StatementOutcome::Error(_)));
            *slot.lock().expect("no panics hold the lock") = Some(ok);
        })
        .detach();
    wait_for(cx, "sql", |_| {
        result.lock().expect("no panics hold the lock").is_some()
    });
    result
        .lock()
        .expect("no panics hold the lock")
        .take()
        .expect("just waited for")
}

fn connect(cx: &mut TestAppContext, tag: EnvTag, read_only: bool) -> Fixture {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().expect("tempdir");
    let mut settings = SqliteSettings::new(dir.path().join("phase14_table.sqlite"));
    settings.open_mode = SqliteOpenMode::Create;
    // A writable session of its own makes the fixture, also for the read-only case.
    let writer = ConnectionProfile::sqlite("phase14 writer", settings.clone());
    let rt = Arc::new(DriverRuntime::new(1).expect("runtime"));
    let slot = Arc::new(Mutex::new(None));
    let (out, rt2) = (slot.clone(), rt.clone());
    cx.background_executor
        .spawn(async move {
            let s = SessionHandle::connect(&rt2, &writer, None).await;
            *out.lock().expect("no panics hold the lock") = Some(s);
        })
        .detach();
    wait_for(cx, "writer", |_| {
        slot.lock().expect("no panics hold the lock").is_some()
    });
    let session = slot
        .lock()
        .expect("no panics hold the lock")
        .take()
        .expect("just waited for")
        .expect("connects");
    for sql in [
        "CREATE TABLE phase14_p (id INTEGER PRIMARY KEY)",
        "CREATE TABLE phase14_t (id INTEGER PRIMARY KEY, name TEXT)",
    ] {
        assert!(run_sql(cx, &session, sql), "{sql}");
    }
    settings.open_mode = if read_only {
        SqliteOpenMode::ReadOnly
    } else {
        SqliteOpenMode::ReadWrite
    };
    let mut profile = ConnectionProfile::sqlite("phase14", settings);
    profile.color = tag;
    profile.read_only = read_only;
    let c = connect_profile(cx, profile, None, |_| {});
    wait_for(cx, "tables listed", |cx| {
        has_label(&rows(cx, &c), "phase14_t")
    });
    Fixture {
        c,
        session,
        _dir: dir,
    }
}

/// The dialog, loaded and shown in the window so it is drawn too.
fn dialog(cx: &mut TestAppContext, c: &Connected, table: Option<&str>) -> Entity<TableDialog> {
    let target = TableTarget {
        database: c.conns.read_with(cx, |p, _| p.primary_database()),
        schema: "main".into(),
        table: table.map(str::to_owned),
    };
    let conns = c.conns.clone();
    let d = cx
        .update_window(c.window, |_, w, cx| {
            let d = cx.new(|cx| TableDialog::new(conns, target, w, cx));
            let shown = d.clone();
            w.open_dialog(cx, move |dialog, _, _| dialog.child(shown.clone()));
            d
        })
        .unwrap();
    wait_for(cx, "form", |cx| {
        d.read_with(cx, |d, _| d.preview_for_test().is_some())
    });
    d
}

fn type_in(
    cx: &mut TestAppContext,
    c: &Connected,
    d: &Entity<TableDialog>,
    field: Field,
    text: &str,
) {
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.type_for_test(field, text, w, cx))
    })
    .unwrap();
}

/// Add a column called `name` of type TEXT.
fn add_column(cx: &mut TestAppContext, c: &Connected, d: &Entity<TableDialog>, name: &str) {
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| {
            d.edit_for_test(|draft| draft.add_column(), w, cx)
        })
    })
    .unwrap();
    let last = d.read_with(cx, |d, _| d.column_count_for_test()) - 1;
    type_in(cx, c, d, Field::ColumnName(last), name);
    type_in(cx, c, d, Field::ColumnType(last), "TEXT");
}

fn preview(cx: &mut TestAppContext, d: &Entity<TableDialog>) -> Vec<String> {
    d.read_with(cx, |d, _| d.preview_for_test())
        .expect("ready")
        .expect("statements")
}

fn execute(cx: &mut TestAppContext, c: &Connected, d: &Entity<TableDialog>) {
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.execute_for_test(w, cx))
    })
    .unwrap();
}

fn ran(cx: &mut TestAppContext, sql: &str) -> bool {
    cx.read(|cx| {
        cx.global::<crate::state::AppState>()
            .history
            .search("", None, 20)
    })
    .iter()
    .any(|h| h.sql == sql && h.outcome == "ok")
}

#[gpui_kit::test]
fn what_runs_is_what_was_previewed(cx: &mut TestAppContext) {
    let f = connect(cx, EnvTag::None, false);
    let d = dialog(cx, &f.c, Some("phase14_t"));
    assert!(preview(cx, &d).is_empty());
    assert!(!d.read_with(cx, |d, cx| d.can_run_for_test(cx)));
    add_column(cx, &f.c, &d, "added");
    let sql = preview(cx, &d).join(";\n");
    assert!(sql.contains("added"), "{sql}");
    d.update(cx, |d, _| d.confirm_for_test());
    execute(cx, &f.c, &d);
    wait_for(cx, "history", |cx| ran(cx, &sql));
    assert!(run_sql(cx, &f.session, "SELECT added FROM phase14_t"));
}

#[gpui_kit::test]
fn a_table_changed_on_the_server_is_not_touched(cx: &mut TestAppContext) {
    let f = connect(cx, EnvTag::None, false);
    let d = dialog(cx, &f.c, Some("phase14_t"));
    add_column(cx, &f.c, &d, "mine");
    assert!(run_sql(
        cx,
        &f.session,
        "ALTER TABLE phase14_t ADD COLUMN theirs TEXT"
    ));
    d.update(cx, |d, _| d.confirm_for_test());
    execute(cx, &f.c, &d);
    wait_for(cx, "the change to be noticed", |cx| {
        d.read_with(cx, |d, _| d.outcome_for_test().2.is_some())
    });
    assert!(!run_sql(cx, &f.session, "SELECT mine FROM phase14_t"));
    // The edits now sit on top of the other change, ready to be looked at and run again.
    let sql = preview(cx, &d).join(";\n");
    assert!(sql.contains("mine") && !sql.contains("DROP"), "{sql}");
    d.update(cx, |d, _| d.confirm_for_test());
    execute(cx, &f.c, &d);
    wait_for(cx, "history", |cx| ran(cx, &sql));
    assert!(run_sql(
        cx,
        &f.session,
        "SELECT mine, theirs FROM phase14_t"
    ));
}

#[gpui_kit::test]
fn a_new_table_is_created_on_production_only_after_confirming(cx: &mut TestAppContext) {
    let f = connect(cx, EnvTag::Prod, false);
    let d = dialog(cx, &f.c, None);
    type_in(cx, &f.c, &d, Field::Name, "phase14_new");
    cx.update_window(f.c.window, |_, w, cx| {
        d.update(cx, |d, cx| {
            d.edit_for_test(
                |draft| {
                    // A new table starts with an `id` key column (and constraint 0 for it).
                    draft.add_column();
                    draft
                        .constraints
                        .push(new_constraint(ConstraintKind::ForeignKey));
                    draft
                        .constraints
                        .push(new_constraint(ConstraintKind::Check));
                    draft.indexes.push(new_index());
                },
                w,
                cx,
            )
        })
    })
    .unwrap();
    type_in(cx, &f.c, &d, Field::ColumnName(1), "parent");
    type_in(cx, &f.c, &d, Field::ColumnType(1), "INTEGER");
    type_in(cx, &f.c, &d, Field::ConstraintColumns(1), "parent");
    type_in(cx, &f.c, &d, Field::ForeignTable(1), "phase14_p");
    type_in(cx, &f.c, &d, Field::ForeignColumns(1), "id");
    type_in(cx, &f.c, &d, Field::Check(2), "parent > 0");
    type_in(cx, &f.c, &d, Field::IndexKeys(0), "parent desc");
    type_in(cx, &f.c, &d, Field::IndexWhere(0), "parent > 1");
    // Draw every section, with the suggestions of a field of each.
    for (tab, focused) in [
        (Tab::Columns, Field::ColumnType(0)),
        (Tab::Keys, Field::Name),
        (Tab::ForeignKeys, Field::ForeignColumns(1)),
        (Tab::Checks, Field::Check(2)),
        (Tab::Indexes, Field::IndexKeys(0)),
        (Tab::Comment, Field::Comment),
    ] {
        d.update(cx, |d, cx| d.show_for_test(tab, Some(focused), cx));
        cx.run_until_parked();
    }
    let sql = preview(cx, &d).join(";\n");
    for part in [
        "phase14_new",
        "phase14_p",
        "parent > 0",
        "CREATE INDEX",
        "parent > 1",
    ] {
        assert!(sql.contains(part), "{part}: {sql}");
    }
    assert!(!d.read_with(cx, |d, cx| d.can_run_for_test(cx)));
    execute(cx, &f.c, &d);
    cx.run_until_parked();
    assert!(!run_sql(cx, &f.session, "SELECT * FROM phase14_new"));
    d.update(cx, |d, _| d.confirm_for_test());
    execute(cx, &f.c, &d);
    wait_for(cx, "the table in the explorer", |cx| {
        has_label(&rows(cx, &f.c), "phase14_new")
    });
    assert!(ran(cx, &sql));
}

#[gpui_kit::test]
fn a_read_only_connection_cannot_change_a_table(cx: &mut TestAppContext) {
    let f = connect(cx, EnvTag::None, true);
    let d = dialog(cx, &f.c, Some("phase14_t"));
    add_column(cx, &f.c, &d, "added");
    d.update(cx, |d, _| d.confirm_for_test());
    assert!(!d.read_with(cx, |d, cx| d.can_run_for_test(cx)));
    execute(cx, &f.c, &d);
    cx.run_until_parked();
    assert!(!run_sql(cx, &f.session, "SELECT added FROM phase14_t"));
}

const MYSQL_SERVERS: [&str; 2] = ["SAVESLOT_TEST_MYSQL_URL", "SAVESLOT_TEST_MARIADB_URL"];

#[gpui_kit::test]
fn the_table_dialog_creates_a_table_with_engine_charset_and_algorithm(cx: &mut TestAppContext) {
    use crate::ui_tests::connect_main_window;
    for var in MYSQL_SERVERS {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        let session = c.conns.read_with(cx, |p, _| p.session.clone());
        let ddl = |cx: &mut TestAppContext, sql: &str| {
            assert!(run_sql(cx, &session, sql), "{var}: {sql}");
        };
        ddl(cx, "DROP TABLE IF EXISTS phase16_dialog");
        let (database, schema) = c.conns.read_with(cx, |p, _| {
            (p.primary_database(), p.profile.database.clone())
        });
        let target = TableTarget {
            database,
            schema,
            table: None,
        };
        let conns = c.conns.clone();
        let d = cx
            .update_window(c.window, |_, w, cx| {
                let d = cx.new(|cx| TableDialog::new(conns, target, w, cx));
                let shown = d.clone();
                w.open_dialog(cx, move |dialog, _, _| dialog.child(shown.clone()));
                d
            })
            .unwrap();
        wait_for(cx, "form", |cx| {
            d.read_with(cx, |d, _| d.preview_for_test().is_some())
        });
        type_in(cx, &c, &d, Field::Name, "phase16_dialog");
        type_in(cx, &c, &d, Field::MysqlEngine, "InnoDB");
        type_in(cx, &c, &d, Field::MysqlCharset, "utf8mb4");
        type_in(cx, &c, &d, Field::MysqlCollation, "utf8mb4_bin");
        let created = preview(cx, &d);
        assert_eq!(created.len(), 1, "{var}: {created:?}");
        for want in [
            "ENGINE=InnoDB",
            "DEFAULT CHARSET=utf8mb4",
            "COLLATE=utf8mb4_bin",
        ] {
            assert!(created[0].contains(want), "{var}: {want} in {created:?}");
        }
        d.update(cx, |d, _| d.confirm_for_test());
        execute(cx, &c, &d);
        wait_for(cx, "created", |cx| ran(cx, &created[0]));
        // Now change it on the server's terms: an algorithm the change cannot honour reaches the
        // user with the server's own words.
        let target = TableTarget {
            database: c.conns.read_with(cx, |p, _| p.primary_database()),
            schema: c.conns.read_with(cx, |p, _| p.profile.database.clone()),
            table: Some("phase16_dialog".into()),
        };
        let conns = c.conns.clone();
        let m = cx
            .update_window(c.window, |_, w, cx| {
                let d = cx.new(|cx| TableDialog::new(conns, target, w, cx));
                let shown = d.clone();
                w.open_dialog(cx, move |dialog, _, _| dialog.child(shown.clone()));
                d
            })
            .unwrap();
        wait_for(cx, "form", |cx| {
            m.read_with(cx, |d, _| d.preview_for_test().is_some())
        });
        add_column(cx, &c, &m, "note");
        cx.update_window(c.window, |_, w, cx| {
            m.update(cx, |d, cx| {
                d.edit_for_test(
                    |draft| {
                        // Changing the type of a column (the new table's key is a bigint) cannot be INSTANT.
                        draft.columns[0].column.type_name = "int".into();
                        draft.algorithm = Some(saveslot_schema::OnlineAlgorithm::Instant);
                    },
                    w,
                    cx,
                )
            })
        })
        .unwrap();
        let alter = preview(cx, &m);
        assert!(
            alter[0].ends_with(", ALGORITHM=INSTANT"),
            "{var}: {alter:?}"
        );
        m.update(cx, |d, _| d.confirm_for_test());
        execute(cx, &c, &m);
        wait_for(cx, "refused", |cx| {
            m.read_with(cx, |d, _| d.outcome_for_test().1.is_some())
        });
        let error = m
            .read_with(cx, |d, _| d.outcome_for_test().1)
            .unwrap_or_default();
        assert!(
            error.to_ascii_uppercase().contains("ALGORITHM"),
            "{var}: the server's refusal reaches the user unchanged: {error}"
        );
        ddl(cx, "DROP TABLE IF EXISTS phase16_dialog");
    }
}
