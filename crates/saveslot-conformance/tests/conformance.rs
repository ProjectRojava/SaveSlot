//! The conformance suite: each test runs against every available engine (see the crate docs).
//! Tables are prefixed `phase10_conf_` and dropped at the end of each test.

use std::time::Duration;

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets, targets_skipping};
use saveslot_core::{
    ApplyError, ApplyOptions, Capabilities, CellInput, ChangeSet, Dir, PageRequest, PlanOptions,
    RelationKind, RelationRef, RowIdentity, RowKey, StatementOutcome, StreamEvent, TxStatus, plan,
};
use saveslot_pg::SessionHandle;

fn relation(t: &Target, table: &str) -> RelationRef {
    RelationRef {
        database: t.database().to_owned(),
        schema: t.schema().to_owned(),
        name: table.to_owned(),
        kind: RelationKind::Table,
    }
}

/// The first column of every row, as text (`NULL` for null).
fn column(t: &Target, s: &SessionHandle, sql: &str) -> Vec<String> {
    let r = exec(s, sql);
    ok(t, &r, sql);
    let StatementOutcome::Rows(rs) = r.outcome else {
        panic!("{}: `{sql}` returned no rows", t.name());
    };
    rs.rows
        .iter()
        .map(|r| {
            r.first()
                .and_then(|c| c.as_str())
                .unwrap_or("NULL")
                .to_owned()
        })
        .collect()
}

#[test]
fn connect_reports_the_engine_and_its_capabilities() {
    for t in targets() {
        let s = t.connect();
        let info = s.info();
        assert_eq!(info.engine, t.engine, "{}", t.name());
        // `local_infile` is the server's setting, not the engine's.
        let read = if info.capabilities.contains(Capabilities::LOCAL_INFILE) {
            Capabilities::LOCAL_INFILE
        } else {
            Capabilities::NONE
        };
        assert_eq!(
            info.capabilities,
            t.engine.capabilities() | read,
            "{}",
            t.name()
        );
        assert!(!info.server_version.is_empty(), "{}", t.name());
        assert!(!info.read_only, "{}", t.name());
        assert!(block_on(s.ping()).is_ok(), "{}", t.name());
        assert_eq!(s.tx_status(), TxStatus::Idle, "{}", t.name());
    }
}

#[test]
fn introspection_describes_the_fixture_table() {
    const TABLE: &str = "phase10_conf_introspect";
    for t in targets_skipping(
        &MYSQL_FAMILY,
        "listing relations and a table's columns for the explorer arrive in 16f",
    ) {
        let s = t.connect();
        t.create_fixture(&s, TABLE);
        let n = t.name();

        let dbs = block_on(s.list_databases()).unwrap();
        assert!(dbs.iter().any(|d| d.name == t.database()), "{n}: {dbs:?}");
        let schemas = block_on(s.list_schemas()).unwrap();
        assert!(schemas.iter().any(|x| x.name == t.schema()), "{n}");
        let rels = block_on(s.list_relations(t.schema())).unwrap();
        let rel = rels.iter().find(|r| r.name == TABLE).expect(n);
        assert_eq!(rel.kind, RelationKind::Table, "{n}");

        let d = block_on(s.describe_table(t.database(), t.schema(), TABLE)).unwrap();
        assert_eq!(
            d.row_identity,
            RowIdentity::PrimaryKey(vec!["id".into()]),
            "{n}"
        );
        // The model as each engine reports it: names, nullability and the engine's type names.
        let snapshot: Vec<String> = d
            .columns
            .iter()
            .filter(|c| !c.hidden)
            .map(|c| {
                let null = if c.nullable { "null" } else { "not null" };
                format!("{} {} {null}", c.name, c.type_name)
            })
            .collect();
        let expected: &[&str] = match t.engine {
            saveslot_core::EngineKind::Sqlite => &[
                "id INTEGER not null",
                "name TEXT not null",
                "qty INTEGER null",
            ],
            saveslot_core::EngineKind::Cockroach => &[
                "id bigint not null",
                "name text not null",
                "qty bigint null",
            ],
            saveslot_core::EngineKind::DuckDb => &[
                "id INTEGER not null",
                "name VARCHAR not null",
                "qty INTEGER null",
            ],
            _ => &[
                "id integer not null",
                "name text not null",
                "qty integer null",
            ],
        };
        assert_eq!(snapshot, expected, "{n}");
        let cols = block_on(s.table_columns(t.schema(), TABLE)).unwrap();
        let id = cols.iter().find(|c| c.name == "id").expect(n);
        assert_eq!(id.pk_position, Some(1), "{n}");
        match block_on(s.table_ddl(&d)).unwrap() {
            saveslot_pg::TableDdl::Text(ddl) => assert!(ddl.contains(TABLE), "{n}: {ddl}"),
            saveslot_pg::TableDdl::Model(model) => assert!(
                model.objects.iter().any(|o| o.meta.name == TABLE),
                "{n}: the table is in the schema read"
            ),
        }
        t.drop_table(&s, TABLE);
    }
}

#[test]
fn pages_honour_sort_filter_limit_and_offset() {
    const TABLE: &str = "phase10_conf_paging";
    for t in targets() {
        let s = t.connect();
        t.create_fixture(&s, TABLE);
        let meta = block_on(s.table_columns(t.schema(), TABLE)).unwrap();
        // Sorting on a column without NULLs: engines order NULLs differently.
        let req = PageRequest {
            computed: Vec::new(),
            table: relation(&t, TABLE),
            columns: vec!["id".into(), "name".into(), "qty".into()],
            order: vec![("name".into(), Dir::Desc)],
            default_order: vec!["id".into()],
            filter: Some("qty IS NOT NULL".into()),
            value_filters: vec![],
            limit: 1,
            offset: 1,
        };
        let (rs, _) = block_on(s.fetch_page(&req, &meta)).unwrap();
        let row: Vec<_> = rs.rows[0].iter().map(|c| c.as_str()).collect();
        assert_eq!(row, [Some("1"), Some("a"), Some("10")], "{}", t.name());
        let count = block_on(s.count_exact(&req.table, &req.filter, &req.value_filters)).unwrap();
        assert_eq!(count, 2, "{}", t.name());
        t.drop_table(&s, TABLE);
    }
}

#[test]
fn a_script_runs_statement_by_statement_with_a_result_for_each() {
    const TABLE: &str = "phase10_conf_script";
    for t in targets() {
        let s = t.connect();
        t.create_fixture(&s, TABLE);
        let script = format!(
            "INSERT INTO {TABLE} VALUES (4, 'd', 40);\nSELECT count(*) FROM {TABLE};\nUPDATE {TABLE} SET qty = 0 WHERE id > 2"
        );
        let results: Vec<_> = saveslot_core::sql::split(&script)
            .iter()
            .map(|span| exec(&s, span.text(&script)).outcome)
            .collect();
        assert!(
            matches!(
                &results[0],
                StatementOutcome::Command {
                    rows_affected: 1,
                    ..
                }
            ),
            "{}: {:?}",
            t.name(),
            results[0]
        );
        let StatementOutcome::Rows(rs) = &results[1] else {
            panic!("{}: {:?}", t.name(), results[1]);
        };
        assert_eq!(rs.rows[0][0].as_str(), Some("4"), "{}", t.name());
        assert!(
            matches!(
                &results[2],
                StatementOutcome::Command {
                    rows_affected: 2,
                    ..
                }
            ),
            "{}: {:?}",
            t.name(),
            results[2]
        );
        t.drop_table(&s, TABLE);
    }
}

#[test]
fn errors_carry_a_sqlstate_and_a_position_and_leave_the_session_usable() {
    const TABLE: &str = "phase10_conf_errors";
    for t in targets() {
        let s = t.connect();
        t.create_fixture(&s, TABLE);
        let n = t.name();
        let StatementOutcome::Error(e) = exec(&s, "selec 1").outcome else {
            panic!("{n}: a typo ran");
        };
        // The same three failures, in each family's SQLSTATEs.
        let (syntax, unknown_column, duplicate) = match t.engine {
            saveslot_core::EngineKind::MySql | saveslot_core::EngineKind::MariaDb => {
                ("42000", "42S22", "23000")
            }
            _ => ("42601", "42703", "23505"),
        };
        assert_eq!((e.sqlstate.as_str(), e.position), (syntax, Some(1)), "{n}");
        let sql = format!("SELECT nosuch FROM {TABLE}");
        let StatementOutcome::Error(e) = exec(&s, &sql).outcome else {
            panic!("{n}: an unknown column ran");
        };
        assert_eq!(e.sqlstate, unknown_column, "{n}: {}", e.message);
        let sql = format!("INSERT INTO {TABLE} VALUES (1, 'dup', 0)");
        let StatementOutcome::Error(e) = exec(&s, &sql).outcome else {
            panic!("{n}: a duplicate key was inserted");
        };
        assert_eq!(e.sqlstate, duplicate, "{n}: {}", e.message);
        assert_eq!(column(&t, &s, "SELECT 1"), ["1"], "{n}");
        t.drop_table(&s, TABLE);
    }
}

#[test]
fn transactions_are_tracked_and_rollback_discards_the_change() {
    const TABLE: &str = "phase10_conf_tx";
    for t in targets() {
        let s = t.connect();
        t.create_fixture(&s, TABLE);
        assert_eq!(
            exec(&s, "BEGIN").tx,
            TxStatus::InTransaction,
            "{}",
            t.name()
        );
        ok(&t, &exec(&s, &format!("DELETE FROM {TABLE}")), "DELETE");
        assert_eq!(s.tx_status(), TxStatus::InTransaction, "{}", t.name());
        assert_eq!(exec(&s, "ROLLBACK").tx, TxStatus::Idle, "{}", t.name());
        assert_eq!(
            column(&t, &s, &format!("SELECT count(*) FROM {TABLE}")),
            ["3"],
            "{}",
            t.name()
        );
        t.drop_table(&s, TABLE);
    }
}

#[test]
fn cancel_stops_a_running_statement_and_the_session_stays_usable() {
    for t in targets() {
        let s = t.connect();
        let runner = s.clone();
        let sql = t.endless_query();
        let running = std::thread::spawn(move || exec(&runner, sql));
        // Let the statement start; `cancel_until_idle` re-sends a cancel that arrives too early.
        std::thread::sleep(Duration::from_millis(300));
        block_on(s.cancel_until_idle(&t.rt, Duration::from_secs(10))).unwrap();
        let r = running.join().unwrap();
        assert!(r.is_cancelled(), "{}: {:?}", t.name(), r.outcome);
        assert_eq!(column(&t, &s, "SELECT 1"), ["1"], "{}", t.name());
    }
}

/// Stopping a slow sort in the grid and filtering at once: the filter is a new statement and must
/// not be what the cancel hits (ADR-092).
#[test]
fn a_statement_sent_right_after_a_cancel_is_not_cancelled() {
    for t in targets() {
        let s = t.connect();
        // Long enough for a late cancel to land in it.
        let short = match s.info().engine {
            saveslot_core::EngineKind::Sqlite => {
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 20000) \
                 SELECT count(*) FROM n"
            }
            saveslot_core::EngineKind::MySql | saveslot_core::EngineKind::MariaDb => {
                "SELECT SLEEP(0.005)"
            }
            _ => "SELECT pg_sleep(0.005)",
        };
        for i in 0..50 {
            s.cancel_in_background(&t.rt, Duration::from_secs(5));
            let r = exec(&s, short);
            assert!(
                !r.is_cancelled(),
                "{}: statement {i} was cancelled",
                t.name()
            );
        }
        // The same with a statement that really is running when the cancel is sent.
        for i in 0..5 {
            let (runner, sql) = (s.clone(), t.endless_query());
            let running = std::thread::spawn(move || exec(&runner, sql));
            std::thread::sleep(Duration::from_millis(100));
            s.cancel_in_background(&t.rt, Duration::from_secs(10));
            let r = exec(&s, short);
            assert!(
                !r.is_cancelled(),
                "{}: statement {i} was cancelled",
                t.name()
            );
            assert!(running.join().unwrap().is_cancelled(), "{}", t.name());
        }
    }
}

#[test]
fn edit_plans_apply_atomically_and_a_stale_row_is_a_conflict() {
    const TABLE: &str = "phase10_conf_apply";
    for t in targets() {
        let s = t.connect();
        t.create_fixture(&s, TABLE);
        let n = t.name();
        let d = block_on(s.describe_table(t.database(), t.schema(), TABLE)).unwrap();
        let opts = PlanOptions {
            read_only: false,
            engine: s.info().engine,
        };

        let mut cs = ChangeSet::default();
        cs.set_cell(
            &RowKey(vec!["1".into()]),
            "qty",
            Some("10".into()),
            CellInput::Value("11".into()),
        )
        .unwrap();
        cs.mark_delete(
            &RowKey(vec!["2".into()]),
            [
                ("name".to_owned(), Some("b".to_owned())),
                ("qty".to_owned(), Some("20".to_owned())),
            ]
            .into(),
        );
        let new = cs.add_row();
        cs.set_new_cell(new, "id", Some(CellInput::Value("9".into())))
            .unwrap();
        cs.set_new_cell(new, "name", Some(CellInput::Value("z".into())))
            .unwrap();
        let p = plan(&d, &cs, opts).unwrap();
        let out = block_on(s.apply(p, ApplyOptions::default())).unwrap();
        assert_eq!(out.inserted.len(), 1, "{n}");
        assert_eq!(
            column(
                &t,
                &s,
                &if MYSQL_FAMILY.contains(&t.engine) {
                    format!(
                        "SELECT CONCAT(id, ':', coalesce(CAST(qty AS CHAR), '-')) FROM {TABLE} ORDER BY id"
                    )
                } else {
                    format!(
                        "SELECT CAST(id AS TEXT) || ':' || coalesce(CAST(qty AS TEXT), '-') FROM {TABLE} ORDER BY id"
                    )
                }
            ),
            ["1:11", "3:-", "9:-"],
            "{n}"
        );

        // The same update again: row 1 no longer holds 10. Nothing of the plan is applied.
        let mut stale = ChangeSet::default();
        stale
            .set_cell(
                &RowKey(vec!["1".into()]),
                "qty",
                Some("10".into()),
                CellInput::Value("12".into()),
            )
            .unwrap();
        let other = stale.add_row();
        stale
            .set_new_cell(other, "id", Some(CellInput::Value("10".into())))
            .unwrap();
        stale
            .set_new_cell(other, "name", Some(CellInput::Value("y".into())))
            .unwrap();
        let p = plan(&d, &stale, opts).unwrap();
        let err = block_on(s.apply(p, ApplyOptions::default())).unwrap_err();
        assert!(matches!(err, ApplyError::Conflict { .. }), "{n}: {err:?}");
        assert_eq!(
            column(
                &t,
                &s,
                &format!("SELECT count(*) FROM {TABLE} WHERE id = 10")
            ),
            ["0"],
            "{n}: the conflict rolled the whole plan back"
        );
        assert_eq!(s.tx_status(), TxStatus::Idle, "{n}");
        t.drop_table(&s, TABLE);
    }
}

#[test]
fn streaming_sends_columns_then_batches_then_done() {
    const TABLE: &str = "phase10_conf_stream";
    for t in targets() {
        let s = t.connect();
        t.create_fixture(&s, TABLE);
        // A dedicated session, as the export uses.
        let export = t.connect();
        let mut rx = block_on(export.stream(
            &format!("SELECT id FROM {TABLE} ORDER BY id"),
            vec![],
            2,
            false,
        ))
        .unwrap();
        let mut seen = vec![];
        loop {
            match block_on(rx.next()) {
                StreamEvent::Columns(c) => seen.push(format!("cols {}", c.len())),
                StreamEvent::Rows(r) => seen.push(format!("rows {}", r.len())),
                StreamEvent::Done => {
                    seen.push("done".into());
                    break;
                }
                StreamEvent::Failed(e) => panic!("{}: {e}", t.name()),
            }
        }
        assert_eq!(seen, ["cols 1", "rows 2", "rows 1", "done"], "{}", t.name());
        export.close();
        t.drop_table(&s, TABLE);
    }
}

#[test]
fn a_read_only_session_refuses_writes_and_edit_plans() {
    const TABLE: &str = "phase10_conf_readonly";
    for t in targets() {
        let s = t.connect();
        t.create_fixture(&s, TABLE);
        let n = t.name();
        let ro = t.connect_read_only();
        assert!(ro.info().read_only, "{n}");
        let sql = format!("INSERT INTO {TABLE} VALUES (7, 'x', 0)");
        let StatementOutcome::Error(e) = exec(&ro, &sql).outcome else {
            panic!("{n}: the insert ran on a read-only session");
        };
        assert_eq!(e.sqlstate, "25006", "{n}: {}", e.message);
        assert_eq!(
            column(&t, &ro, &format!("SELECT count(*) FROM {TABLE}")),
            ["3"],
            "{n}: reads still work"
        );

        let d = block_on(ro.describe_table(t.database(), t.schema(), TABLE)).unwrap();
        let mut cs = ChangeSet::default();
        cs.set_cell(
            &RowKey(vec!["1".into()]),
            "qty",
            Some("10".into()),
            CellInput::Value("0".into()),
        )
        .unwrap();
        let p = plan(
            &d,
            &cs,
            PlanOptions {
                read_only: false,
                engine: ro.info().engine,
            },
        )
        .unwrap();
        assert!(
            matches!(
                block_on(ro.apply(p, ApplyOptions::default())),
                Err(ApplyError::ReadOnly)
            ),
            "{n}"
        );
        ro.close();
        t.drop_table(&s, TABLE);
    }
}

fn run_bound(
    s: &SessionHandle,
    sql: &str,
    values: &[Option<&str>],
    hints: &[Option<&str>],
) -> saveslot_core::ExecResult {
    let binds = saveslot_core::Binds {
        values: values.iter().map(|v| v.map(str::to_owned)).collect(),
        hints: hints.iter().map(|v| v.map(str::to_owned)).collect(),
    };
    block_on(s.execute_bound(sql, binds, saveslot_core::ExecOptions::default()))
        .expect("the session is open")
}

fn rows_of(t: &Target, r: saveslot_core::ExecResult, sql: &str) -> Vec<Vec<String>> {
    ok(t, &r, sql);
    let StatementOutcome::Rows(rs) = r.outcome else {
        panic!("{}: `{sql}` returned no rows", t.name());
    };
    rs.rows
        .iter()
        .map(|r| {
            r.iter()
                .map(|c| c.as_str().unwrap_or("NULL").to_owned())
                .collect()
        })
        .collect()
}

#[test]
fn bound_values_reach_the_server_as_values_and_never_as_sql() {
    const TABLE: &str = "phase11_conf_bound";
    for t in targets() {
        let s = t.connect();
        t.create_fixture(&s, TABLE);
        let n = t.name();

        // The server infers integer for `id`; the text value is cast to it.
        let sql = format!("SELECT name FROM {TABLE} WHERE id = $1");
        let r = run_bound(&s, &sql, &[Some("2")], &[]);
        assert_eq!(rows_of(&t, r, &sql), [["b"]], "{n}");

        // A value that looks like SQL is data: nothing matches and nothing is dropped.
        let evil = "1; DROP TABLE phase11_conf_bound; --";
        let r = run_bound(&s, &sql, &[Some(evil)], &[]);
        match r.outcome {
            // MySQL and MariaDB read text as the number it starts with (here 1, with a warning):
            // the row for id 1 comes back, and the value is still only data.
            StatementOutcome::Rows(rs) if MYSQL_FAMILY.contains(&t.engine) => {
                assert_eq!(rs.rows.len(), 1, "{n}");
            }
            StatementOutcome::Rows(rs) => assert!(rs.rows.is_empty(), "{n}"),
            StatementOutcome::Error(_) => {} // not a valid integer: refused, still inert
            other => panic!("{n}: unexpected {other:?}"),
        }
        assert_eq!(
            column(&t, &s, &format!("SELECT count(*) FROM {TABLE}")),
            ["3"],
            "{n}"
        );

        // The same placeholder twice binds one value; NULL is bindable.
        // DuckDB does not infer a parameter's type from the arithmetic it is in.
        let next = match t.engine {
            saveslot_core::EngineKind::DuckDb => "CAST($1 AS INTEGER) + 1",
            _ => "$1 + 1",
        };
        let sql = format!("SELECT id FROM {TABLE} WHERE id = $1 OR id = {next} ORDER BY id");
        let r = run_bound(&s, &sql, &[Some("1")], &[]);
        assert_eq!(rows_of(&t, r, &sql), [["1"], ["2"]], "{n}");
        // MySQL and MariaDB spell it `<=>`; the edit planner's form is 16e's.
        let null_safe = match t.engine {
            saveslot_core::EngineKind::MySql | saveslot_core::EngineKind::MariaDb => "<=>",
            _ => "IS NOT DISTINCT FROM",
        };
        let sql = format!("SELECT id FROM {TABLE} WHERE qty {null_safe} $1");
        let r = run_bound(&s, &sql, &[None], &[]);
        assert_eq!(rows_of(&t, r, &sql), [["3"]], "{n}");

        // Data-changing statements report their command tag; values are bound there too.
        let sql = format!("UPDATE {TABLE} SET name = $1 WHERE id = $2");
        let r = run_bound(&s, &sql, &[Some("x'; --"), Some("1")], &[]);
        ok(&t, &r, &sql);
        assert!(
            matches!(
                &r.outcome,
                StatementOutcome::Command {
                    rows_affected: 1,
                    ..
                }
            ),
            "{n}: {:?}",
            r.outcome
        );
        assert_eq!(
            column(&t, &s, &format!("SELECT name FROM {TABLE} WHERE id = 1")),
            ["x'; --"],
            "{n}"
        );

        t.drop_table(&s, TABLE);
    }
}

#[test]
fn a_bound_statement_with_a_bad_value_reports_the_server_error() {
    const TABLE: &str = "phase11_conf_bound_err";
    for t in targets() {
        let s = t.connect();
        t.create_fixture(&s, TABLE);
        let sql = format!("INSERT INTO {TABLE} VALUES ($1, $2, $3)");
        let r = run_bound(&s, &sql, &[Some("9"), Some("z"), Some("5")], &[]);
        ok(&t, &r, &sql);
        let r = run_bound(&s, &sql, &[Some("abc"), Some("z"), Some("5")], &[]);
        if t.engine != saveslot_core::EngineKind::Sqlite {
            assert!(
                matches!(r.outcome, StatementOutcome::Error(_)),
                "{}",
                t.name()
            );
        }
        assert_eq!(
            column(&t, &s, &format!("SELECT count(*) FROM {TABLE}")),
            ["4"],
            "{}",
            t.name()
        );
        t.drop_table(&s, TABLE);
    }
}
