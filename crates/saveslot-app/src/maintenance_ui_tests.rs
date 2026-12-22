//! Phase 15q: the maintenance dialog previews the statement it runs, runs it as a background task,
//! and refuses read-only connections and asks first on production ones.

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::tasks::{TaskKind, TaskState};
use saveslot_core::{RelationKind, RelationRef};

use crate::copy_ui_tests::query_one;
use crate::maintenance_dialog::{MaintenanceDialog, Origin, open_maintenance_dialog};
use crate::task_manager::TaskManager;
use crate::ui_tests::{Connected, connect_profile, profile_from, wait_for};

fn open(
    cx: &mut TestAppContext,
    c: &Connected,
    schema: &str,
    table: &str,
) -> Entity<MaintenanceDialog> {
    let db = c.conns.read_with(cx, |c, _| c.profile.database.clone());
    let target = RelationRef {
        database: db,
        schema: schema.to_owned(),
        name: table.to_owned(),
        kind: RelationKind::Table,
    };
    let conns = c.conns.clone();
    cx.update_window(c.window, |_, w, cx| {
        open_maintenance_dialog(conns, Origin::Relation(target), w, cx)
    })
    .unwrap()
}

fn run(cx: &mut TestAppContext, c: &Connected, d: &Entity<MaintenanceDialog>) {
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.run_for_test(w, cx))
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_previewed_statement_runs_as_a_background_task_on_every_server(cx: &mut TestAppContext) {
    for (profile, pw) in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"]
        .into_iter()
        .filter_map(profile_from)
    {
        let name = profile.name.clone();
        let c = connect_profile(cx, profile.clone(), pw.clone(), |_| {});
        query_one(
            cx,
            profile.clone(),
            pw.clone(),
            "DROP TABLE IF EXISTS phase15_maint_ui",
        );
        query_one(
            cx,
            profile.clone(),
            pw.clone(),
            "CREATE TABLE phase15_maint_ui (id INT PRIMARY KEY)",
        );
        let d = open(cx, &c, "public", "phase15_maint_ui");
        // The first action of a table: VACUUM on PostgreSQL, ANALYZE on CockroachDB.
        let previewed = cx.read(|cx| d.read(cx).statement(cx)).unwrap().sql;
        let m = cx.update(TaskManager::global);
        let before = m.read_with(cx, |m, _| m.tasks().len());
        run(cx, &c, &d);
        wait_for(cx, "the task finished", |cx| {
            m.read_with(cx, |m, _| {
                m.tasks()
                    .iter()
                    .skip(before)
                    .any(|t| t.kind == TaskKind::Maintenance && !t.state.is_active())
            })
        });
        let (state, title, log) = m.read_with(cx, |m, _| {
            let t = m
                .tasks()
                .iter()
                .skip(before)
                .find(|t| t.kind == TaskKind::Maintenance)
                .unwrap();
            (t.state.clone(), t.title.clone(), t.log.clone())
        });
        assert_eq!(state, TaskState::Done, "{name}: {log:?}");
        assert_eq!(title, format!("Maintenance: {previewed}"), "{name}");
        assert!(log.iter().any(|l| l == &previewed), "{name}: {log:?}");
        // The history line written as `unknown` ends up with the task's outcome.
        wait_for(cx, "the history outcome", |cx| {
            cx.read(|cx| {
                cx.global::<crate::state::AppState>()
                    .history
                    .search(&previewed, None, 20)
            })
            .iter()
            .any(|h| h.sql == previewed && h.outcome == "ok")
        });
        query_one(cx, profile, pw, "DROP TABLE phase15_maint_ui");
    }
}

#[gpui_kit::test]
fn read_only_connections_refuse_and_production_ones_need_confirming(cx: &mut TestAppContext) {
    let Some((profile, pw)) = profile_from("SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let c = connect_profile(cx, profile, pw, |_| {});
    let d = open(cx, &c, "public", "phase15_maint_none");
    let m = cx.update(TaskManager::global);
    let before = m.read_with(cx, |m, _| m.tasks().len());
    c.conns.update(cx, |p, _| p.profile.read_only = true);
    run(cx, &c, &d);
    assert!(d.read_with(cx, |d, _| {
        d.message_for_test()
            .is_some_and(|m| m.contains("read-only"))
    }));
    c.conns.update(cx, |p, _| {
        p.profile.read_only = false;
        p.profile.color = saveslot_core::EnvTag::Prod;
    });
    run(cx, &c, &d);
    assert!(d.read_with(cx, |d, _| {
        d.message_for_test()
            .is_some_and(|m| m.contains("production"))
    }));
    assert_eq!(
        m.read_with(cx, |m, _| m.tasks().len()),
        before,
        "nothing was started"
    );
}

#[gpui_kit::test]
fn cancelling_a_long_maintenance_statement_stops_it_on_the_server(cx: &mut TestAppContext) {
    use crate::dump_dialog::{RunJob, ToolJob, ToolRuns};
    for (profile, pw) in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"]
        .into_iter()
        .filter_map(profile_from)
    {
        let name = profile.name.clone();
        let c = connect_profile(cx, profile.clone(), pw.clone(), |_| {});
        let database = c.conns.read_with(cx, |c, _| c.profile.database.clone());
        // A statement that would run for a minute stands for a VACUUM FULL on a big table: the
        // cancel path is the same, only the server's work differs.
        let job = ToolJob {
            kind: TaskKind::Maintenance,
            title: "Maintenance: long".into(),
            database,
            result: None,
            run: RunJob::Statements {
                profile,
                password: pw,
                statements: vec!["SELECT pg_sleep(60)".into()],
            },
        };
        let m = cx.update(TaskManager::global);
        let before = m.read_with(cx, |m, _| m.tasks().len());
        let runs = cx.update(ToolRuns::global);
        let started = std::time::Instant::now();
        let id = runs.update(cx, |r, cx| r.start(job, cx));
        wait_for(cx, "the task is running", |cx| {
            m.read_with(cx, |m, _| {
                // The statement is logged once the job's own session is connected.
                m.tasks()
                    .iter()
                    .skip(before)
                    .any(|t| t.state.is_active() && t.log.iter().any(|l| l.contains("pg_sleep")))
            })
        });
        let task_id = m.read_with(cx, |m, _| m.tasks().get(before).map(|t| t.id));
        let _ = id;
        m.update(cx, |m, cx| m.cancel(task_id.unwrap(), cx));
        wait_for(cx, "the task ended", |cx| {
            m.read_with(cx, |m, _| {
                m.tasks().iter().skip(before).any(|t| !t.state.is_active())
            })
        });
        let state = m.read_with(cx, |m, _| m.tasks().get(before).unwrap().state.clone());
        assert_eq!(state, TaskState::Cancelled, "{name}");
        assert!(
            started.elapsed().as_secs() < 30,
            "{name}: the sleep was interrupted"
        );
    }
}

#[gpui_kit::test]
fn a_schema_an_index_and_the_database_open_the_dialog_with_their_own_statement(
    cx: &mut TestAppContext,
) {
    for (profile, pw) in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"]
        .into_iter()
        .filter_map(profile_from)
    {
        let c = connect_profile(cx, profile, pw, |_| {});
        let database = c.conns.read_with(cx, |c, _| c.profile.database.clone());
        let conns = c.conns.clone();
        for (origin, starts_with) in [
            (
                Origin::Schema {
                    database: database.clone(),
                    schema: "public".into(),
                },
                "REINDEX SCHEMA",
            ),
            (
                Origin::Index {
                    database: database.clone(),
                    schema: "public".into(),
                    table: "t".into(),
                    name: "t_pkey".into(),
                },
                "REINDEX INDEX",
            ),
        ] {
            let conns = conns.clone();
            let d = cx
                .update_window(c.window, |_, w, cx| {
                    open_maintenance_dialog(conns, origin, w, cx)
                })
                .unwrap();
            let sql = cx.read(|cx| d.read(cx).statement(cx));
            // CockroachDB has no REINDEX to offer here; then the dialog shows a refusal, not SQL.
            if let Ok(st) = sql {
                assert!(st.sql.starts_with(starts_with), "{}", st.sql);
            }
        }
    }
}

#[gpui_kit::test]
fn mysql_maintenance_runs_on_the_table_and_an_error_row_fails_the_task(cx: &mut TestAppContext) {
    for (var, table) in [
        ("SAVESLOT_TEST_MYSQL_URL", "phase16k_maint_my"),
        ("SAVESLOT_TEST_MARIADB_URL", "phase16k_maint_maria"),
    ] {
        let Some((profile, pw)) = profile_from(var) else {
            continue;
        };
        let c = connect_profile(cx, profile, pw, |_| {});
        let session = c.conns.read_with(cx, |c, _| c.session.clone());
        for sql in [
            format!("DROP TABLE IF EXISTS {table}"),
            format!("CREATE TABLE {table} (id INT PRIMARY KEY)"),
        ] {
            assert!(crate::table_dialog_ui_tests::run_sql(cx, &session, &sql));
        }
        let schema = c.conns.read_with(cx, |c, _| c.profile.database.clone());
        let database = c.conns.read_with(cx, |c, _| c.primary_database());
        let m = cx.update(TaskManager::global);
        // The table is there, then gone: the server answers the second run with an error row.
        for gone in [false, true] {
            let target = RelationRef {
                database: database.clone(),
                schema: schema.clone(),
                name: table.to_owned(),
                kind: RelationKind::Table,
            };
            let conns = c.conns.clone();
            let d = cx
                .update_window(c.window, |_, w, cx| {
                    open_maintenance_dialog(conns, Origin::Relation(target), w, cx)
                })
                .unwrap();
            let sql = d.read_with(cx, |d, cx| d.statement(cx).unwrap().sql);
            assert_eq!(sql, format!("ANALYZE TABLE `{schema}`.`{table}`"), "{var}");
            assert_eq!(d.read_with(cx, |d, _| d.scopes_for_test()), ["This table"]);
            if gone {
                assert!(crate::table_dialog_ui_tests::run_sql(
                    cx,
                    &session,
                    &format!("DROP TABLE {table}")
                ));
            }
            let before = m.read_with(cx, |m, _| m.tasks().len());
            run(cx, &c, &d);
            wait_for(cx, "the task ended", |cx| {
                m.read_with(cx, |m, _| {
                    m.tasks().iter().skip(before).any(|t| !t.state.is_active())
                })
            });
            let (state, log) = m.read_with(cx, |m, _| {
                let t = m.tasks().get(before).unwrap();
                (t.state.clone(), t.log.join("\n"))
            });
            if gone {
                assert!(matches!(state, TaskState::Failed(_)), "{var}: {state:?}");
            } else {
                assert_eq!(state, TaskState::Done, "{var}");
                assert!(log.contains("status: OK"), "{var}: {log}");
            }
        }
    }
}
