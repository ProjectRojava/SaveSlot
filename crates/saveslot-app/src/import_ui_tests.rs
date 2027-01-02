//! Phase 13e UI tests: the import wizard reads a file, builds the mapping and the `CREATE TABLE`,
//! highlights bad values in its preview and hands the job to a background task that loads the
//! rows, on real servers. The load paths themselves are tested in `saveslot-conformance` and
//! `saveslot-transfer`; these prove the wiring.

use std::path::{Path, PathBuf};

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::load::Transform;
use saveslot_core::{RelationKind, RelationRef};
use saveslot_pg::SessionHandle;

use crate::data_ui_tests::run_sql;
use crate::import::{ImportStatus, ImportTasks};
use crate::import_dialog::{ImportDialog, PolicyKind, open_import_dialog, request_for};
use crate::state::AppState;
use crate::ui_tests::{Connected, connect_main_window, profile_from, wait_for};

fn temp_dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("saveslot-import-ui-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn servers() -> [&'static str; 2] {
    ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"]
}

/// The first cell of `sql`'s first row.
fn query_one(cx: &mut TestAppContext, var: &str, sql: &str) -> Option<String> {
    let (p, pw) = profile_from(var).unwrap();
    let sql = sql.to_owned();
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    let rt2 = rt.clone();
    rt.spawn(async move {
        let s = SessionHandle::connect(&rt2, &p, pw).await.unwrap();
        let rs = s.query(&sql, 1).await.unwrap();
        let v = rs
            .rows
            .first()
            .and_then(|r| r.first())
            .and_then(|c| c.as_str().map(str::to_owned));
        let _ = tx.send(v);
    });
    let mut out = None;
    wait_for(cx, "query", |_| match rx.try_recv() {
        Ok(v) => {
            out = Some(v);
            true
        }
        Err(_) => false,
    });
    out.flatten()
}

fn open(cx: &mut TestAppContext, c: &Connected, table: Option<&str>) -> Entity<ImportDialog> {
    let db = c.conns.read_with(cx, |c, _| c.profile.database.clone());
    let table = table.map(|n| RelationRef {
        database: db.clone(),
        schema: "public".into(),
        name: n.into(),
        kind: RelationKind::Table,
    });
    let req = cx.read(|cx| request_for(&c.conns, &db, "public", table, cx));
    cx.update_window(c.window, |_, w, cx| open_import_dialog(req, w, cx))
        .unwrap()
        .expect("the dialog opens")
}

fn set_file(cx: &mut TestAppContext, c: &Connected, d: &Entity<ImportDialog>, path: &Path) {
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.set_path(path, w, cx))
    })
    .unwrap();
    wait_for(cx, "file read", |cx| {
        d.read_with(cx, |d, _| d.loaded_for_test())
    });
}

/// Start the import and wait for its end.
fn import(cx: &mut TestAppContext, c: &Connected, d: &Entity<ImportDialog>) -> ImportStatus {
    let id = cx
        .update_window(c.window, |_, _, cx| d.update(cx, |d, cx| d.start(cx)))
        .unwrap()
        .expect("the job is complete");
    let t = cx.update(ImportTasks::global);
    wait_for(cx, "import finished", |cx| {
        t.read_with(cx, |t, _| {
            t.get(id).is_some_and(|x| x.status != ImportStatus::Running)
        })
    });
    t.read_with(cx, |t, _| t.get(id).unwrap().status.clone())
}

#[gpui_kit::test]
fn a_semicolon_file_imports_into_a_new_table_with_inferred_types(cx: &mut TestAppContext) {
    for var in servers() {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        let table = "phase13e_ui_new";
        run_sql(cx, var, &format!("drop table if exists {table}"));
        let dir = temp_dir();
        let path = dir.join("people.csv");
        std::fs::write(
            &path,
            "Id;Full Name;Joined;Score\n1;Ada;2026-01-31;1.5\n2;\"Bob; Jr\";2026-02-01;2\n3;Cy;;3.25\n",
        )
        .unwrap();
        let d = open(cx, &c, None);
        set_file(cx, &c, &d, &path);
        cx.update_window(c.window, |_, w, cx| {
            d.update(cx, |d, cx| d.set_new_table_for_test(table, w, cx))
        })
        .unwrap();
        let ddl = cx.read(|cx| d.read(cx).ddl_for_test(cx));
        for part in [
            "CREATE TABLE \"public\".\"phase13e_ui_new\"",
            "\"id\" integer",
            "\"full_name\" text",
            "\"joined\" date",
            "\"score\" numeric",
        ] {
            assert!(ddl.contains(part), "{var}: {part} in {ddl}");
        }
        assert_eq!(
            d.read_with(cx, |d, _| d.mapped_for_test().len()),
            3,
            "{var}: the preview shows every row"
        );
        // Without "empty → NULL" the empty date would be refused by the server.
        cx.update_window(c.window, |_, w, cx| {
            d.update(cx, |d, cx| {
                let t = Transform {
                    empty_as_null: true,
                    ..Transform::default()
                };
                d.set_transform_for_test(2, t, w, cx)
            })
        })
        .unwrap();
        match import(cx, &c, &d) {
            ImportStatus::Done(o) => {
                let s = o.summary;
                assert_eq!((s.loaded, s.rejected), (3, 0), "{var}")
            }
            other => panic!("{var}: {other:?}"),
        }
        assert_eq!(
            query_one(cx, var, &format!(
                "select string_agg(id || ':' || full_name || ':' || coalesce(joined::text, '-') || ':' || score, ',' order by id) from {table}"
            ))
            .as_deref(),
            Some("1:Ada:2026-01-31:1.5,2:Bob; Jr:2026-02-01:2,3:Cy:-:3.25"),
            "{var}"
        );
        cx.update_window(c.window, |_, w, cx| w.close_all_dialogs(cx))
            .unwrap();
        run_sql(cx, var, &format!("drop table {table}"));
        std::fs::remove_dir_all(dir).ok();
    }
}

#[gpui_kit::test]
fn an_existing_table_gets_matched_columns_and_bad_rows_are_skipped(cx: &mut TestAppContext) {
    for var in servers() {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        let table = "phase13e_ui_existing";
        run_sql(cx, var, &format!("drop table if exists {table}"));
        run_sql(
            cx,
            var,
            &format!(
                "create table {table} (id int primary key, born date, note text default 'none')"
            ),
        );
        let dir = temp_dir();
        let path = dir.join("rows.csv");
        // Columns in another order and case; one date in the wrong format.
        std::fs::write(&path, "BORN,ID\n31.01.2026,1\n2026-02-30,2\n01.03.2026,3\n").unwrap();
        let d = open(cx, &c, Some(table));
        wait_for(cx, "table columns read", |cx| {
            d.read_with(cx, |d, _| d.table_columns_for_test() == 3)
        });
        set_file(cx, &c, &d, &path);
        // Mapped by name: id ← ID, born ← BORN, note not loaded. Before the date pattern every
        // date is flagged.
        let flagged = |cx: &mut TestAppContext| {
            d.read_with(cx, |d, _| {
                d.mapped_for_test()
                    .iter()
                    .map(|r| r.iter().filter(|(_, p)| p.is_some()).count())
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(flagged(cx), vec![1, 1, 1], "{var}");
        cx.update_window(c.window, |_, w, cx| {
            d.update(cx, |d, cx| {
                let t = Transform {
                    date_pattern: Some("%d.%m.%Y".into()),
                    ..Transform::default()
                };
                d.set_transform_for_test(1, t, w, cx)
            })
        })
        .unwrap();
        assert_eq!(
            flagged(cx),
            vec![0, 1, 0],
            "{var}: only the impossible date is left"
        );
        // Stopping at the bad row loads nothing.
        assert!(
            matches!(import(cx, &c, &d), ImportStatus::Failed(m) if m.contains("line 3")),
            "{var}"
        );
        assert_eq!(
            query_one(cx, var, &format!("select count(*) from {table}")).as_deref(),
            Some("0")
        );
        d.update(cx, |d, _| d.policy = PolicyKind::Skip);
        match import(cx, &c, &d) {
            ImportStatus::Done(o) => {
                let s = o.summary;
                assert_eq!((s.loaded, s.rejected), (2, 1), "{var}")
            }
            other => panic!("{var}: {other:?}"),
        }
        assert_eq!(
            query_one(cx, var, &format!(
                "select string_agg(id || ':' || born || ':' || note, ',' order by id) from {table}"
            ))
            .as_deref(),
            Some("1:2026-01-31:none,3:2026-03-01:none"),
            "{var}: unmapped columns get their default"
        );
        // Emptying the table first must be confirmed.
        d.update(cx, |d, _| d.truncate = true);
        let err = cx.read(|cx| d.read(cx).job(cx).err());
        assert!(err.is_some_and(|e| e.contains("Confirm")), "{var}");
        cx.update_window(c.window, |_, w, cx| w.close_all_dialogs(cx))
            .unwrap();
        run_sql(cx, var, &format!("drop table {table}"));
        std::fs::remove_dir_all(dir).ok();
    }
}

#[gpui_kit::test]
fn read_only_connections_cannot_open_the_wizard(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let db = c.conns.read_with(cx, |c, _| c.profile.database.clone());
    let mut req = cx.read(|cx| request_for(&c.conns, &db, "public", None, cx));
    req.profile.read_only = true;
    let opened = cx
        .update_window(c.window, |_, w, cx| open_import_dialog(req, w, cx))
        .unwrap();
    assert!(opened.is_none());
    assert!(
        !cx.update_window(c.window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
    );
}

/// DuckDB (always runs): a CSV becomes a new table with DuckDB's own type names.
#[gpui_kit::test]
fn a_csv_file_imports_into_a_new_duckdb_table(cx: &mut TestAppContext) {
    use saveslot_core::{ConnectionProfile, DuckDbOpenMode, DuckDbSettings};
    let dir = tempfile::tempdir().unwrap();
    let mut settings = DuckDbSettings::new(dir.path().join("phase19_import.duckdb"));
    settings.open_mode = DuckDbOpenMode::Create;
    let profile = ConnectionProfile::duckdb("import", settings);
    let c = crate::ui_tests::connect_profile(cx, profile, None, |_| {});
    let path = dir.path().join("people.csv");
    std::fs::write(
        &path,
        "id,price,tags,joined\n1,12.50,\"[1, 2]\",2026-01-31\n2,0.125,[],2024-02-29\n",
    )
    .unwrap();
    let db = c.conns.read_with(cx, |c, _| c.primary_database());
    let req = cx.read(|cx| request_for(&c.conns, &db, "main", None, cx));
    let d = cx
        .update_window(c.window, |_, w, cx| open_import_dialog(req, w, cx))
        .unwrap()
        .expect("the dialog opens");
    set_file(cx, &c, &d, &path);
    let table = "phase19_ui_import";
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.set_new_table_for_test(table, w, cx))
    })
    .unwrap();
    let ddl = cx.read(|cx| d.read(cx).ddl_for_test(cx));
    for part in [
        "\"id\" integer",
        "\"price\" DECIMAL(38,10)",
        "\"tags\" JSON",
        "\"joined\" date",
    ] {
        assert!(ddl.contains(part), "{part} in {ddl}");
    }
    match import(cx, &c, &d) {
        ImportStatus::Done(o) => assert_eq!((o.summary.loaded, o.summary.rejected), (2, 0)),
        other => panic!("{other:?}"),
    }
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    let sql = format!("SELECT id, price, tags, joined FROM {table} ORDER BY id");
    cx.background_executor
        .spawn(async move {
            let _ = tx.send(session.query(&sql, 10).await);
        })
        .detach();
    let mut result = None;
    wait_for(cx, "rows read back", |_| {
        result = rx.try_recv().ok();
        result.is_some()
    });
    let rows: Vec<Vec<String>> = result
        .unwrap()
        .unwrap()
        .rows
        .iter()
        .map(|r| {
            r.iter()
                .map(|c| c.as_str().unwrap_or("-").to_owned())
                .collect()
        })
        .collect();
    assert_eq!(
        rows,
        [
            ["1", "12.5000000000", "[1, 2]", "2026-01-31"],
            ["2", "0.1250000000", "[]", "2024-02-29"]
        ]
    );
}
