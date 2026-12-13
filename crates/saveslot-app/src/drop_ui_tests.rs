//! The drop dialog on a SQLite file, so it runs everywhere: what runs is what was previewed,
//! production asks first, read-only refuses.

use std::sync::{Arc, Mutex};

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::{
    ConnectionProfile, EnvTag, ExecOptions, RelationKind, RelationRef, SqliteOpenMode,
    SqliteSettings, StatementOutcome,
};
use saveslot_model::ObjectKind;
use saveslot_pg::{DriverRuntime, SessionHandle};

use crate::drop_dialog::DropDialog;
use crate::sidebar::ObjectRef;
use crate::tabs::SubView;
use crate::ui_tests::{Connected, connect_profile, has_label, rows, wait_for};

struct Fixture {
    c: Connected,
    session: SessionHandle,
    _dir: tempfile::TempDir,
}

/// Run `sql` on `session` from the test thread; whether the engine accepted it.
fn run_sql(cx: &mut TestAppContext, session: &SessionHandle, sql: &str) -> bool {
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
    let mut settings = SqliteSettings::new(dir.path().join("phase14_drop.sqlite"));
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
        "CREATE TABLE phase14_t (id INTEGER PRIMARY KEY)",
        "CREATE VIEW phase14_v AS SELECT id FROM phase14_t",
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

fn dialog(cx: &mut TestAppContext, c: &Connected) -> Entity<DropDialog> {
    let database = c.conns.read_with(cx, |p, _| p.primary_database());
    let row = rows(cx, c)
        .into_iter()
        .find(|r| r.label == "phase14_t")
        .expect("the table row");
    let target = ObjectRef {
        database,
        schema: "main".into(),
        name: "phase14_t".into(),
        kind: ObjectKind::Table,
        id: row.object.expect("an object row"),
    };
    let conns = c.conns.clone();
    let d = cx.update(|cx| cx.new(|cx| DropDialog::new(conns, target, cx)));
    wait_for(cx, "preview", |cx| {
        d.read_with(cx, |d, _| d.preview_for_test().is_some())
    });
    d
}

const PROBE: &str = "SELECT * FROM phase14_t LIMIT 0";

fn open_tab(cx: &mut TestAppContext, c: &Connected, name: &str, kind: RelationKind) {
    let relation = RelationRef {
        database: c.conns.read_with(cx, |p, _| p.primary_database()),
        schema: "main".into(),
        name: name.into(),
        kind,
    };
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| {
            ws.open_relation(relation, SubView::Data, w, cx)
        })
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_production_drop_asks_first_then_runs_the_previewed_statement(cx: &mut TestAppContext) {
    let f = connect(cx, EnvTag::Prod, false);
    open_tab(cx, &f.c, "phase14_t", RelationKind::Table);
    open_tab(cx, &f.c, "phase14_v", RelationKind::View);
    let d = dialog(cx, &f.c);
    let (sql, dependents) = d.read_with(cx, |d, _| d.preview_for_test()).expect("ready");
    assert_eq!(sql, r#"DROP TABLE "main"."phase14_t""#);
    assert_eq!(dependents.len(), 1);
    assert_eq!(dependents[0].name, "phase14_v");
    assert!(!d.read_with(cx, |d, _| d.can_run_for_test()));
    d.update(cx, |d, _| d.confirm_for_test());
    cx.update_window(f.c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.run_for_test(w, cx))
    })
    .unwrap();
    wait_for(cx, "table gone from the explorer", |cx| {
        !has_label(&rows(cx, &f.c), "phase14_t")
    });
    assert!(!run_sql(cx, &f.session, PROBE));
    // The dropped table's tab goes; the view still exists on SQLite, so its tab stays.
    wait_for(cx, "the table's tab to close", |cx| {
        f.c.ws.read_with(cx, |w, _| {
            w.tabs.iter().map(|t| t.title.as_str()).collect::<Vec<_>>() == ["phase14_v"]
        })
    });
    let history = cx.read(|cx| {
        cx.global::<crate::state::AppState>()
            .history
            .search("", None, 10)
    });
    assert!(history.iter().any(|h| h.sql == sql && h.outcome == "ok"));
}

#[gpui_kit::test]
fn a_read_only_connection_cannot_drop(cx: &mut TestAppContext) {
    let f = connect(cx, EnvTag::None, true);
    let d = dialog(cx, &f.c);
    assert!(!d.read_with(cx, |d, _| d.can_run_for_test()));
    cx.update_window(f.c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.run_for_test(w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    assert!(run_sql(cx, &f.session, PROBE));
}

#[gpui_kit::test]
fn pending_edits_block_the_drop_dialog(cx: &mut TestAppContext) {
    let f = connect(cx, EnvTag::None, false);
    assert!(run_sql(cx, &f.session, "INSERT INTO phase14_t VALUES (1)"));
    let database = f.c.conns.read_with(cx, |p, _| p.primary_database());
    let relation = RelationRef {
        database: database.clone(),
        schema: "main".into(),
        name: "phase14_t".into(),
        kind: RelationKind::Table,
    };
    cx.update_window(f.c.window, |_, w, cx| {
        f.c.ws.update(cx, |ws, cx| {
            ws.open_relation(relation, SubView::Data, w, cx)
        })
    })
    .unwrap();
    let data = f.c.ws.read_with(cx, |w, cx| {
        let view = w.tabs.last().expect("a tab").table_view().expect("a table");
        view.read(cx).data.clone()
    });
    wait_for(cx, "rows loaded and editable", |cx| {
        data.read_with(cx, |d, cx| {
            d.table_for_test()
                .is_some_and(|t| t.read(cx).delegate().is_editable())
        })
    });
    let table = data
        .read_with(cx, |d, _| d.table_for_test())
        .expect("loaded");
    wait_for(cx, "a row marked for deletion", |cx| {
        table.update(cx, |t, _| t.delegate_mut().delete_row(0).is_ok())
    });
    let database = f.c.conns.read_with(cx, |p, _| p.primary_database());
    let target = ObjectRef {
        database,
        schema: "main".into(),
        name: "phase14_t".into(),
        kind: ObjectKind::Table,
        id: saveslot_model::ObjectId::path(["main", "phase14_t"]),
    };
    cx.update_window(f.c.window, |_, w, cx| {
        f.c.ws.update(cx, |ws, cx| ws.drop_object(target, w, cx));
        assert!(!w.has_active_dialog(cx), "the drop dialog must not open");
    })
    .unwrap();
}
