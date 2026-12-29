//! Phase 7 UI tests: exports end to end on real servers (file contents, cancel, failures, the
//! dialog entry points, the concurrency cap and the quit guard).

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_transfer::{ExportFormat, ExportOptions};

use crate::data_ui_tests::{open_table, run_sql};
use crate::export::{ExportJob, ExportStatus, ExportTarget, ExportTasks, MAX_CONCURRENT_EXPORTS};
use crate::query_tab::RunScope;
use crate::query_ui_tests::{finished, new_query, run, set_text};
use crate::ui_tests::{connect_main_window, profile_from, setup, wait_for};

fn temp_dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("saveslot-export-ui-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn job(sql: &str, path: &Path, options: ExportOptions) -> ExportJob {
    ExportJob {
        title: "test".into(),
        scope: "test scope".into(),
        sql: sql.into(),
        params: vec![],
        options,
        compression: saveslot_transfer::Compression::None,
        target: ExportTarget::File(path.to_owned()),
        relation: None,
        reveal: false,
        snapshot: false,
    }
}

fn tasks(cx: &mut TestAppContext) -> Entity<ExportTasks> {
    cx.update(ExportTasks::global)
}

fn start(
    cx: &mut TestAppContext,
    var: &str,
    j: ExportJob,
) -> Result<(Entity<ExportTasks>, u64), String> {
    let (p, pw) = profile_from(var).expect("server configured");
    let t = tasks(cx);
    let id = t.update(cx, |t, cx| t.start(j, p, pw, cx))?;
    Ok((t, id))
}

fn finish(cx: &mut TestAppContext, t: &Entity<ExportTasks>, id: u64) -> ExportStatus {
    wait_for(cx, "export finished", |cx| {
        !t.read_with(cx, |t, _| t.get(id).unwrap().status.is_running())
    });
    t.read_with(cx, |t, _| t.get(id).unwrap().status.clone())
}

/// Exports to a file that is gone again afterwards.
pub(crate) fn to_temp_file(cx: &mut TestAppContext, var: &str, sql: &str, options: ExportOptions) {
    let dir = temp_dir();
    let (t, id) = start(cx, var, job(sql, &dir.join("out.csv"), options)).unwrap();
    assert_eq!(finish(cx, &t, id), ExportStatus::Done, "{var}");
    std::fs::remove_dir_all(dir).ok();
}

fn servers() -> [&'static str; 2] {
    ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"]
}

fn has_server(var: &str) -> bool {
    std::env::var(var).is_ok_and(|v| !v.is_empty())
}

#[gpui_kit::test]
fn a_table_exports_to_csv_with_exact_content(cx: &mut TestAppContext) {
    setup(cx);
    cx.executor().allow_parking();
    for var in servers().into_iter().filter(|v| has_server(v)) {
        let dir = temp_dir();
        let path = dir.join("out.csv");
        let sql = "select g as id, case when g % 3 = 0 then null else 'v,' || g end as txt, \
                   'line' || chr(10) || 'two \"q\"' as multi from generate_series(1, 20000) g order by 1";
        let (t, id) = start(cx, var, job(sql, &path, ExportOptions::default())).unwrap();
        assert_eq!(finish(cx, &t, id), ExportStatus::Done, "{var}");
        let text = std::fs::read_to_string(&path).unwrap();
        let mut lines = text.split_inclusive('\n');
        assert_eq!(lines.next(), Some("id,txt,multi\n"));
        assert!(
            text.starts_with("id,txt,multi\n1,\"v,1\",\"line\ntwo \"\"q\"\"\"\n"),
            "{var}: {text:.120}"
        );
        assert_eq!(text.matches("line\ntwo").count(), 20000, "{var}");
        assert!(
            text.contains("\n3,,\"line"),
            "{var}: NULL is an empty field"
        );
        let (rows, bytes) = t.read_with(cx, |t, _| {
            let k = t.get(id).unwrap();
            (k.rows(), k.bytes())
        });
        assert_eq!(rows, 20000, "{var}");
        assert_eq!(
            bytes,
            text.len() as u64,
            "{var}: progress counts the bytes written"
        );
        assert!(!dir.join("out.csv.partial").exists());
        std::fs::remove_dir_all(dir).ok();
    }
}

#[gpui_kit::test]
fn json_and_ndjson_exports_are_valid_and_typed(cx: &mut TestAppContext) {
    setup(cx);
    cx.executor().allow_parking();
    for var in servers().into_iter().filter(|v| has_server(v)) {
        let dir = temp_dir();
        let sql = "select 1::int as n, true as b, '{\"a\":[1,2]}'::jsonb as j, 'é\"x' as s, null::text as z";
        for (format, name) in [
            (ExportFormat::Json, "o.json"),
            (ExportFormat::Ndjson, "o.ndjson"),
        ] {
            let path = dir.join(name);
            let opts = ExportOptions {
                format,
                json: saveslot_transfer::JsonOptions { typed: true },
                ..Default::default()
            };
            let (t, id) = start(cx, var, job(sql, &path, opts)).unwrap();
            assert_eq!(finish(cx, &t, id), ExportStatus::Done, "{var} {name}");
            let text = std::fs::read_to_string(&path).unwrap();
            let v: serde_json::Value = if format == ExportFormat::Json {
                serde_json::from_str::<serde_json::Value>(&text).unwrap()[0].clone()
            } else {
                serde_json::from_str(text.lines().next().unwrap()).unwrap()
            };
            assert_eq!(v["n"], 1, "{var} {name}");
            assert_eq!(v["b"], true);
            assert_eq!(v["j"]["a"][1], 2);
            assert_eq!(v["s"], "é\"x");
            assert!(v["z"].is_null());
        }
        std::fs::remove_dir_all(dir).ok();
    }
}

#[gpui_kit::test]
fn cancel_stops_the_statement_and_removes_the_partial_file(cx: &mut TestAppContext) {
    setup(cx);
    cx.executor().allow_parking();
    for var in servers().into_iter().filter(|v| has_server(v)) {
        let dir = temp_dir();
        let path = dir.join("big.csv");
        let sql = "select generate_series(1, 2000000000) as g";
        let (t, id) = start(cx, var, job(sql, &path, ExportOptions::default())).unwrap();
        wait_for(cx, "rows flowing", |cx| {
            t.read_with(cx, |t, _| t.get(id).unwrap().rows() > 10_000)
        });
        assert!(
            dir.join("big.csv.partial").exists(),
            "{var}: written to a partial file"
        );
        assert!(!path.exists());
        let started = std::time::Instant::now();
        t.update(cx, |t, cx| t.cancel(id, cx));
        assert_eq!(finish(cx, &t, id), ExportStatus::Cancelled, "{var}");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{var}: {:?}",
            started.elapsed()
        );
        assert!(
            !path.exists() && !dir.join("big.csv.partial").exists(),
            "{var}: nothing left behind"
        );
        std::fs::remove_dir_all(dir).ok();
    }
}

#[gpui_kit::test]
fn failures_are_reported_and_leave_no_file(cx: &mut TestAppContext) {
    setup(cx);
    cx.executor().allow_parking();
    for var in servers().into_iter().filter(|v| has_server(v)) {
        let dir = temp_dir();
        let path = dir.join("bad.csv");
        let (t, id) = start(
            cx,
            var,
            job(
                "select * from phase7_missing",
                &path,
                ExportOptions::default(),
            ),
        )
        .unwrap();
        let ExportStatus::Failed(m) = finish(cx, &t, id) else {
            panic!("{var}: expected a failure")
        };
        assert!(m.contains("42P01"), "{var}: {m}");
        assert!(!path.exists() && !dir.join("bad.csv.partial").exists());
        // An unwritable destination fails before any connection is made.
        let e = start(
            cx,
            var,
            job(
                "select 1",
                Path::new("/nonexistent-dir/x.csv"),
                ExportOptions::default(),
            ),
        )
        .err()
        .unwrap();
        assert!(e.contains("Cannot write"), "{e}");
        std::fs::remove_dir_all(dir).ok();
    }
}

#[gpui_kit::test]
fn only_a_few_exports_run_at_once(cx: &mut TestAppContext) {
    setup(cx);
    cx.executor().allow_parking();
    let Some(var) = servers().into_iter().find(|v| has_server(v)) else {
        return;
    };
    let dir = temp_dir();
    let mut running = vec![];
    for i in 0..MAX_CONCURRENT_EXPORTS {
        let p = dir.join(format!("{i}.csv"));
        running.push(
            start(
                cx,
                var,
                job(
                    "select generate_series(1, 2000000000) as g",
                    &p,
                    ExportOptions::default(),
                ),
            )
            .unwrap(),
        );
    }
    // A third export waits instead of being refused ...
    let (t3, queued) = start(
        cx,
        var,
        job("select 1", &dir.join("x.csv"), ExportOptions::default()),
    )
    .unwrap();
    assert_eq!(
        t3.read_with(cx, |t, _| t.get(queued).unwrap().status.clone()),
        ExportStatus::Queued
    );
    for (t, id) in &running {
        t.update(cx, |t, cx| t.cancel(*id, cx));
        finish(cx, t, *id);
    }
    // ... and starts by itself when a slot frees up.
    assert_eq!(finish(cx, &t3, queued), ExportStatus::Done);
    // Slots free up again.
    let (t, id) = start(
        cx,
        var,
        job("select 1", &dir.join("y.csv"), ExportOptions::default()),
    )
    .unwrap();
    assert_eq!(finish(cx, &t, id), ExportStatus::Done);
    std::fs::remove_dir_all(dir).ok();
}

#[gpui_kit::test]
fn the_data_tab_exports_with_its_filter_and_sort(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    run_sql(cx, "SAVESLOT_TEST_PG_URL", "drop table if exists phase7_t");
    run_sql(
        cx,
        "SAVESLOT_TEST_PG_URL",
        "create table phase7_t (id int primary key, status text)",
    );
    run_sql(
        cx,
        "SAVESLOT_TEST_PG_URL",
        "insert into phase7_t select g, case when g % 2 = 0 then 'open' else 'closed' end from generate_series(1, 10) g",
    );
    let (d, table) = open_table(cx, &c, "phase7_t");
    table.update(cx, |t, _| {
        t.delegate_mut().filter = Some("status = 'open'".into());
        t.delegate_mut().order = vec![("id".into(), saveslot_core::Dir::Desc)];
    });
    cx.update_window(c.window, |_, w, cx| d.update(cx, |d, cx| d.export(w, cx)))
        .unwrap();
    assert!(
        cx.update_window(c.window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap(),
        "the export dialog opens"
    );
    // The dialog's request carries the table, filter and sort.
    let (columns, order, filter) = table.read_with(cx, |t, _| {
        let dl = t.delegate();
        (dl.export_columns(), dl.order.clone(), dl.filter.clone())
    });
    let q = saveslot_core::build_export_query(
        saveslot_core::dialect_for(saveslot_core::EngineKind::Postgres),
        &saveslot_core::RelationRef {
            database: String::new(),
            schema: "public".into(),
            name: "phase7_t".into(),
            kind: saveslot_core::RelationKind::Table,
        },
        &columns,
        &order,
        &filter,
        &[],
    )
    .unwrap();
    let sql = q.sql;
    let dir = temp_dir();
    let path = dir.join("t.csv");
    let (t, id) = start(
        cx,
        "SAVESLOT_TEST_PG_URL",
        job(&sql, &path, ExportOptions::default()),
    )
    .unwrap();
    assert_eq!(finish(cx, &t, id), ExportStatus::Done);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "id,status\n10,open\n8,open\n6,open\n4,open\n2,open\n"
    );
    std::fs::remove_dir_all(dir).ok();
}

#[gpui_kit::test]
fn a_truncated_query_result_exports_in_full_and_loaded_rows_copy(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let q = new_query(
        cx,
        c.window,
        &c.ws,
        Some("select g from generate_series(1, 1500) g"),
    );
    q.update(cx, |q, _| q.max_rows = 100);
    run(cx, c.window, &q, RunScope::Statement);
    finished(cx, &q);
    set_text(
        cx,
        c.window,
        &q,
        "select g from generate_series(1, 1500) g",
        0,
    );
    // The grid holds 100 rows; "Copy as CSV" copies exactly those.
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| q.copy_result_as(0, ExportFormat::Csv, w, cx))
    })
    .unwrap();
    let copied = cx.read_from_clipboard().and_then(|i| i.text()).unwrap();
    assert_eq!(copied.lines().count(), 101, "header + the 100 loaded rows");
    // Export… re-runs the statement without the limit.
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| q.export_result(0, w, cx))
    })
    .unwrap();
    assert!(
        cx.update_window(c.window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
    );
    let sql = q.read_with(cx, |q, _| q.result_sql_for_test(0)).unwrap();
    let dir = temp_dir();
    let path = dir.join("q.csv");
    let (t, id) = start(
        cx,
        "SAVESLOT_TEST_PG_URL",
        job(&sql, &path, ExportOptions::default()),
    )
    .unwrap();
    assert_eq!(finish(cx, &t, id), ExportStatus::Done);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap().lines().count(),
        1501,
        "all rows, not the 100 shown"
    );
    std::fs::remove_dir_all(dir).ok();
}

#[gpui_kit::test]
fn statements_that_cannot_be_exported_are_refused_with_a_reason(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    for sql in ["select 1; select 2", "delete from phase7_t", "  "] {
        let req = cx.read(|cx| {
            crate::export_dialog::request_for(
                &c.conns,
                "saveslot",
                "x".into(),
                "x".into(),
                sql.into(),
                cx,
            )
        });
        cx.update_window(c.window, |_, w, cx| {
            crate::export_dialog::open_export_dialog(req.clone(), w, cx)
        })
        .unwrap();
        assert!(
            !cx.update_window(c.window, |_, w, cx| w.has_active_dialog(cx))
                .unwrap(),
            "`{sql}` opens no dialog"
        );
    }
}

#[gpui_kit::test]
fn quitting_during_an_export_asks_first(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    // Nothing running: quitting is allowed.
    assert!(
        cx.update_window(c.window, |_, w, cx| c
            .view
            .update(cx, |v, cx| v.guard_quit(w, cx)))
            .unwrap()
    );
    let dir = temp_dir();
    let (t, id) = start(
        cx,
        "SAVESLOT_TEST_PG_URL",
        job(
            "select generate_series(1, 2000000000) as g",
            &dir.join("q.csv"),
            ExportOptions::default(),
        ),
    )
    .unwrap();
    assert!(
        !cx.update_window(c.window, |_, w, cx| c
            .view
            .update(cx, |v, cx| v.guard_quit(w, cx)))
            .unwrap(),
        "a running export blocks the quit"
    );
    assert!(
        cx.update_window(c.window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
    );
    cx.update_window(c.window, |_, w, cx| w.close_all_dialogs(cx))
        .unwrap();
    t.update(cx, |t, cx| t.cancel(id, cx));
    finish(cx, &t, id);
    std::fs::remove_dir_all(dir).ok();
}

#[gpui_kit::test]
fn three_tables_export_to_a_folder_compressed(cx: &mut TestAppContext) {
    use std::io::Read as _;
    for var in servers().into_iter().filter(|v| has_server(v)) {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        let names = ["phase13c_ui_a", "phase13c_ui_b", "phase13c_ui_c"];
        for (i, n) in names.iter().enumerate() {
            run_sql(cx, var, &format!("drop table if exists {n}"));
            run_sql(
                cx,
                var,
                &format!("create table {n} (id int primary key, v text)"),
            );
            run_sql(
                cx,
                var,
                &format!(
                    "insert into {n} select g, 'x' || g from generate_series(1, {}) g",
                    10 * (i + 1)
                ),
            );
        }
        let db = c.conns.read_with(cx, |c, _| c.profile.database.clone());
        let tables: Vec<saveslot_core::RelationRef> = names
            .iter()
            .map(|n| saveslot_core::RelationRef {
                database: db.clone(),
                schema: "public".into(),
                name: (*n).into(),
                kind: saveslot_core::RelationKind::Table,
            })
            .collect();
        let req = cx.read(|cx| {
            crate::export_dialog::request_for_tables(&c.conns, &db, "public", tables, cx)
        });
        let dialog = cx
            .update_window(c.window, |_, w, cx| {
                crate::export_dialog::open_export_dialog(req, w, cx)
            })
            .unwrap()
            .expect("the dialog opens");
        let dir = temp_dir();
        let path = dir.to_string_lossy().into_owned();
        let t = tasks(cx);
        let before: Vec<u64> = t.read_with(cx, |t, _| t.tasks.iter().map(|x| x.id).collect());
        cx.update_window(c.window, |_, w, cx| {
            dialog.update(cx, |d, cx| {
                assert_eq!(d.destination, crate::export_dialog::Destination::Folder);
                d.set_compression(saveslot_transfer::Compression::Gzip, w, cx);
                d.set_path_for_test(&path, w, cx);
                d.start(cx)
            })
        })
        .unwrap()
        .unwrap();
        let ids: Vec<u64> = t.read_with(cx, |t, _| {
            t.tasks
                .iter()
                .map(|x| x.id)
                .filter(|id| !before.contains(id))
                .collect()
        });
        assert_eq!(ids.len(), 3, "{var}: one export per table");
        // Two run at a time; the third waits its turn, so wait for all to leave the queue too.
        wait_for(cx, "three exports finished", |cx| {
            t.read_with(cx, |t, _| {
                ids.iter().all(|id| !t.get(*id).unwrap().status.is_active())
            })
        });
        for id in ids {
            let status = t.read_with(cx, |t, _| t.get(id).unwrap().status.clone());
            assert_eq!(status, ExportStatus::Done, "{var}");
        }
        for (i, n) in names.iter().enumerate() {
            let file = dir.join(format!("public.{n}.csv.gz"));
            let mut text = String::new();
            saveslot_transfer::compress::decompress(
                std::fs::File::open(&file).unwrap(),
                saveslot_transfer::Compression::Gzip,
            )
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
            assert_eq!(text.lines().count(), 10 * (i + 1) + 1, "{var} {n}");
            run_sql(cx, var, &format!("drop table {n}"));
        }
        cx.update_window(c.window, |_, w, cx| w.close_all_dialogs(cx))
            .unwrap();
        std::fs::remove_dir_all(dir).ok();
    }
}

#[gpui_kit::test]
fn a_table_exports_as_upsert_to_the_clipboard_with_its_key(cx: &mut TestAppContext) {
    for var in servers().into_iter().filter(|v| has_server(v)) {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        run_sql(cx, var, "drop table if exists phase13c_clip");
        run_sql(
            cx,
            var,
            "create table phase13c_clip (k text, n int, v text, primary key (k, n))",
        );
        run_sql(
            cx,
            var,
            "insert into phase13c_clip values ('a', 1, 'it''s')",
        );
        let db = c.conns.read_with(cx, |c, _| c.profile.database.clone());
        let rel = saveslot_core::RelationRef {
            database: db.clone(),
            schema: "public".into(),
            name: "phase13c_clip".into(),
            kind: saveslot_core::RelationKind::Table,
        };
        let req = cx.read(|cx| {
            crate::export_dialog::request_for(
                &c.conns,
                &db,
                "public.phase13c_clip".into(),
                "Table public.phase13c_clip".into(),
                rel.export_all_sql(saveslot_core::dialect_for(
                    saveslot_core::EngineKind::Postgres,
                )),
                cx,
            )
            .with_relation(rel.clone())
        });
        let dialog = cx
            .update_window(c.window, |_, w, cx| {
                crate::export_dialog::open_export_dialog(req, w, cx)
            })
            .unwrap()
            .expect("the dialog opens");
        let t = tasks(cx);
        let before: Vec<u64> = t.read_with(cx, |t, _| t.tasks.iter().map(|x| x.id).collect());
        cx.update_window(c.window, |_, w, cx| {
            dialog.update(cx, |d, cx| {
                d.set_format(saveslot_transfer::ExportFormat::SqlUpsert, w, cx);
                d.set_destination(crate::export_dialog::Destination::Clipboard, w, cx);
                d.start(cx)
            })
        })
        .unwrap()
        .unwrap();
        let id = t
            .read_with(cx, |t, _| {
                t.tasks.iter().map(|x| x.id).find(|id| !before.contains(id))
            })
            .unwrap();
        wait_for(cx, "clipboard export finished", |cx| {
            t.read_with(cx, |t, _| !t.get(id).unwrap().status.is_active())
        });
        assert_eq!(
            t.read_with(cx, |t, _| t.get(id).unwrap().status.clone()),
            ExportStatus::Done,
            "{var}"
        );
        let text = cx
            .read_from_clipboard()
            .and_then(|c| c.text())
            .unwrap_or_default();
        // The default schema is left out so the SQL also runs elsewhere; the key is the table's.
        let want = if var.contains("CRDB") {
            "UPSERT INTO \"phase13c_clip\" (\"k\", \"n\", \"v\") VALUES\n  ('a', 1, 'it''s');"
        } else {
            "INSERT INTO \"phase13c_clip\" (\"k\", \"n\", \"v\") VALUES\n  ('a', 1, 'it''s')\n\
             ON CONFLICT (\"k\", \"n\") DO UPDATE SET \"v\" = EXCLUDED.\"v\";"
        };
        assert_eq!(text.trim_end(), want, "{var}");
        run_sql(cx, var, "drop table phase13c_clip");
        cx.update_window(c.window, |_, w, cx| w.close_all_dialogs(cx))
            .unwrap();
    }
}

#[gpui_kit::test]
fn a_selection_copies_through_a_template_and_the_editor_previews_it(cx: &mut TestAppContext) {
    for var in servers().into_iter().filter(|v| has_server(v)) {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        run_sql(cx, var, "drop table if exists phase13d_copy");
        run_sql(
            cx,
            var,
            "create table phase13d_copy (id int primary key, ok bool, t text)",
        );
        run_sql(
            cx,
            var,
            "insert into phase13d_copy values (1, true, 'it''s'), (2, null, null)",
        );
        let (data, table) = crate::data_ui_tests::open_table(cx, &c, "phase13d_copy");
        wait_for(cx, "rows", |cx| {
            table.read_with(cx, |t, _| t.delegate().raw_value(1, 0).is_some())
        });
        table.update(cx, |t, cx| {
            t.delegate_mut().select_cell(0, 0, false);
            t.delegate_mut().select_cell(1, 2, true);
            cx.notify();
        });
        cx.update_window(c.window, |_, w, cx| {
            data.update(cx, |d, cx| {
                d.copy_with_template("Python list of dicts", w, cx)
            })
        })
        .unwrap();
        let clip = cx
            .read_from_clipboard()
            .and_then(|c| c.text())
            .unwrap_or_default();
        assert_eq!(
            clip,
            "rows = [\n    {\"id\": 1, \"ok\": True, \"t\": \"it's\"},\n    \
             {\"id\": 2, \"ok\": None, \"t\": None},\n]\n",
            "{var}"
        );

        // The editor previews the table's rows; an error names its line; saving lists the file.
        cx.update_window(c.window, |_, w, cx| {
            c.ws.update(cx, |ws, cx| ws.open_templates(w, cx))
        })
        .unwrap();
        let tab = c.ws.read_with(cx, |ws, _| {
            ws.tabs.iter().find_map(|t| match &t.view {
                crate::main_window::TabView::Template(v) => Some(v.clone()),
                _ => None,
            })
        });
        let tab = tab.expect("the template tab opened");
        cx.update_window(c.window, |_, w, cx| {
            tab.update(cx, |t, cx| {
                t.set_name_for_test("phase13d mine", w, cx);
                t.set_source_for_test(
                    "{% macro row(row) %}{{ row[0] }}|{{ row[2] | quote_literal }}\n{% endmacro %}",
                    w,
                    cx,
                );
            })
        })
        .unwrap();
        assert_eq!(
            tab.read_with(cx, |t, cx| t.preview_for_test(cx)),
            "1|'it''s'\n2|NULL\n",
            "{var}"
        );
        cx.update_window(c.window, |_, w, cx| {
            tab.update(cx, |t, cx| {
                t.set_source_for_test(
                    "{% macro row(row) %}\n{{ row.nope.deeper }}\n{% endmacro %}",
                    w,
                    cx,
                );
            })
        })
        .unwrap();
        let line = tab.read_with(cx, |t, _| t.error_for_test().and_then(|e| e.line));
        assert_eq!(line, Some(2), "{var}");
        cx.update_window(c.window, |_, w, cx| {
            tab.update(cx, |t, cx| {
                t.set_source_for_test("{% macro row(row) %}x\n{% endmacro %}", w, cx);
                t.save(w, cx);
            })
        })
        .unwrap();
        let listed = cx.update(|cx| crate::extractors::Extractors::find(cx, "phase13d mine"));
        assert!(listed.is_some(), "{var}");
        cx.update(|cx| {
            cx.global::<crate::state::AppState>()
                .store
                .delete_extractor("phase13d mine")
                .unwrap()
        });
        run_sql(cx, var, "drop table phase13d_copy");
    }
}
