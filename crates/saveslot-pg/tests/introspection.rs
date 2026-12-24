//! Phase 2: every dialect query against PG and CRDB, with assertions on the fixture objects.

mod common;

use std::time::{Duration, Instant};

use saveslot_core::{CoreError, EngineKind, RelationKind};
use saveslot_model::{Level, ObjectId};
use saveslot_pg::catalog::QueryId;
use saveslot_pg::{DriverRuntime, SessionHandle};

fn connect(url: &str) -> (DriverRuntime, SessionHandle) {
    let rt = DriverRuntime::with_defaults().unwrap();
    let s = common::block_on(common::connect_url(&rt, url)).unwrap();
    (rt, s)
}

/// Run every `QueryId` against the server: catches SQL that a server version rejects.
fn all_queries_execute(url: Option<String>) {
    let Some(url) = url else { return };
    let (_rt, s) = connect(&url);
    let d = s.catalog();
    // The object-model queries filter by the schema's oid (as text), not its name.
    let oid = common::block_on(s.query_params(d.sql(QueryId::NamespaceOid), vec!["public".into()]))
        .unwrap()
        .rows[0][0]
        .as_str()
        .unwrap()
        .to_owned();
    for id in QueryId::ALL {
        // `EnumLabels` and `OriginTable` take an oid too; the schema's oid is no enum and no
        // table, so they return no rows.
        let by_name = (!format!("{id:?}").starts_with("Model")
            || id == QueryId::ModelRelationStats)
            && id != QueryId::EnumLabels
            && id != QueryId::OriginTable;
        let params: Vec<String> = if id == QueryId::ModelScope {
            // A qualified table name, as the table form passes it.
            vec!["public.types_demo".into()]
        } else if by_name {
            ["public", "types_demo"]
                .iter()
                .take(id.param_count())
                .map(|s| s.to_string())
                .collect()
        } else {
            [oid.as_str(), "false"]
                .iter()
                .take(id.param_count())
                .map(|s| s.to_string())
                .collect()
        };
        common::block_on(s.query_params(d.sql(id), params))
            .unwrap_or_else(|e| panic!("{id:?} failed: {e}"));
    }
}

#[test]
fn every_query_executes_on_postgres() {
    all_queries_execute(common::pg_url());
}

#[test]
fn every_query_executes_on_cockroach() {
    all_queries_execute(common::crdb_url());
}

#[test]
fn postgres_databases_and_schemas() {
    let Some(url) = common::pg_url() else { return };
    let (_rt, s) = connect(&url);
    let dbs = common::block_on(s.list_databases()).unwrap();
    let get = |n: &str| {
        dbs.iter()
            .find(|d| d.name == n)
            .unwrap_or_else(|| panic!("missing db {n}: {dbs:?}"))
    };
    assert!(!get("saveslot").is_system);
    assert!(
        !get("postgres").is_system,
        "postgres is flagged as default, not hidden"
    );
    assert!(get("template1").is_system);
    assert_eq!(get("saveslot").owner.as_deref(), Some("saveslot"));

    let schemas = common::block_on(s.list_schemas()).unwrap();
    let sys = |n: &str| schemas.iter().find(|x| x.name == n).unwrap().is_system;
    assert!(!sys("public"));
    assert!(sys("pg_catalog") && sys("information_schema"));
}

#[test]
fn postgres_relations_kinds_partitions_and_estimates() {
    let Some(url) = common::pg_url() else { return };
    let (_rt, s) = connect(&url);
    let rels = common::block_on(s.list_relations("public")).unwrap();
    let get = |n: &str| {
        rels.iter()
            .find(|r| r.name == n)
            .unwrap_or_else(|| panic!("missing {n}: {rels:?}"))
    };
    assert_eq!(get("types_demo").kind, RelationKind::Table);
    assert_eq!(get("types_view").kind, RelationKind::View);
    assert_eq!(get("types_matview").kind, RelationKind::MaterializedView);
    assert_eq!(get("events").kind, RelationKind::PartitionedTable);
    assert_eq!(
        get("events_2024").parent,
        Some(("public".into(), "events".into()))
    );
    assert_eq!(get("events").parent, None);
    // Never-analyzed tables have an unknown estimate; after ANALYZE the estimate is real.
    common::block_on(s.query("analyze public.types_demo", 1)).unwrap();
    let est = common::block_on(s.estimate_rows("public", "types_demo")).unwrap();
    assert_eq!(est, Some(5));
    assert!(
        common::block_on(s.estimate_rows("public", "does_not_exist"))
            .unwrap()
            .is_none()
    );
}

#[test]
fn cockroach_databases_schemas_and_relations() {
    let Some(url) = common::crdb_url() else {
        return;
    };
    let (_rt, s) = connect(&url);
    assert_eq!(s.info().engine, EngineKind::Cockroach);
    let dbs = common::block_on(s.list_databases()).unwrap();
    let sys = |n: &str| {
        dbs.iter()
            .find(|d| d.name == n)
            .unwrap_or_else(|| panic!("{dbs:?}"))
            .is_system
    };
    assert!(sys("system") && sys("defaultdb") && sys("postgres"));

    let schemas = common::block_on(s.list_schemas()).unwrap();
    for n in [
        "crdb_internal",
        "pg_catalog",
        "information_schema",
        "pg_extension",
    ] {
        assert!(
            schemas.iter().any(|x| x.name == n && x.is_system),
            "{n} must be a system schema"
        );
    }
    assert!(schemas.iter().any(|x| x.name == "public" && !x.is_system));

    // Automatic statistics run in the background and may have sampled the table while it was still
    // empty. Collect them now, then wait for the statistics cache to serve the new ones.
    common::block_on(s.query("analyze public.types_demo", 1)).unwrap();
    let mut rels = common::block_on(s.list_relations("public")).unwrap();
    for _ in 0..30 {
        if rels
            .iter()
            .any(|r| r.name == "types_demo" && r.estimated_rows == Some(4))
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        rels = common::block_on(s.list_relations("public")).unwrap();
    }
    let get = |n: &str| {
        rels.iter()
            .find(|r| r.name == n)
            .unwrap_or_else(|| panic!("missing {n}: {rels:?}"))
    };
    assert_eq!(get("types_demo").kind, RelationKind::Table);
    assert_eq!(get("types_view").kind, RelationKind::View);
    assert!(
        rels.iter().all(|r| r.parent.is_none()),
        "CRDB partitioning is not inheritance based"
    );
    assert_eq!(get("types_demo").estimated_rows, Some(4));
    assert_eq!(get("types_view").estimated_rows, None);
    // Hidden `rowid` primary-key indexes are not relations.
    assert!(!rels.iter().any(|r| r.name.ends_with("_pkey")));
}

fn many_tables(url: Option<String>) {
    let Some(url) = url else { return };
    let (_rt, s) = connect(&url);
    let t = Instant::now();
    let rels = common::block_on(s.list_relations("many")).unwrap();
    assert_eq!(rels.len(), 502);
    assert!(rels.iter().any(|r| r.name == "orders") && rels.iter().any(|r| r.name == "tbl_0500"));
    assert!(
        t.elapsed() < Duration::from_secs(3),
        "listing 500 tables took {:?}",
        t.elapsed()
    );
}

#[test]
fn five_hundred_tables_list_quickly_on_postgres() {
    many_tables(common::pg_url());
}

#[test]
fn five_hundred_tables_list_quickly_on_cockroach() {
    many_tables(common::crdb_url());
}

#[test]
fn names_are_bound_as_parameters_not_concatenated() {
    let Some(url) = common::pg_url() else { return };
    let (_rt, s) = connect(&url);
    // A hostile schema name is just an unknown schema: no injection, no error.
    let rels = common::block_on(s.list_relations("public'; drop table types_demo; --")).unwrap();
    assert!(rels.is_empty());
    assert!(
        !common::block_on(s.list_relations("public"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_second_database_has_its_own_session() {
    for url in [common::pg_url(), common::crdb_url()].into_iter().flatten() {
        let rt = DriverRuntime::with_defaults().unwrap();
        let (mut p, pw) = common::profile(&url);
        p.database = "saveslot_two".into();
        let s = common::block_on(SessionHandle::connect(&rt, &p, pw)).unwrap();
        assert_eq!(s.info().current_database, "saveslot_two");
        // The new database has none of the fixtures.
        let rels = common::block_on(s.list_relations("public")).unwrap();
        assert!(rels.is_empty(), "{rels:?}");
    }
}

#[test]
fn introspection_errors_are_reported_not_swallowed() {
    let Some(url) = common::pg_url() else { return };
    let (_rt, s) = connect(&url);
    // A broken statement surfaces as a database error the UI can show inline.
    let r =
        common::block_on(s.query_params("select nope from nowhere where x = $1", vec!["a".into()]));
    assert!(matches!(r, Err(CoreError::Db(_))), "{r:?}");
}

// ---- Phase 3: columns, paging, golden types ------------------------------------------------------

use saveslot_core::{Dir, PageRequest, RelationRef, TableColumn, primary_key};

fn rel(name: &str) -> RelationRef {
    RelationRef {
        database: "x".into(),
        schema: "public".into(),
        name: name.into(),
        kind: RelationKind::Table,
    }
}

fn request(table: &str, cols: &[TableColumn], limit: u32, offset: u64) -> PageRequest {
    PageRequest {
        computed: Vec::new(),
        table: rel(table),
        columns: cols
            .iter()
            .filter(|c| !c.hidden)
            .map(|c| c.name.clone())
            .collect(),
        order: vec![],
        default_order: primary_key(cols).iter().map(|c| c.name.clone()).collect(),
        filter: None,
        value_filters: vec![],
        limit,
        offset,
    }
}

fn paging_works(url: Option<String>) {
    let Some(url) = url else { return };
    let (rt, s) = connect(&url);
    let cols = common::block_on(s.table_columns("public", "big")).unwrap();
    assert_eq!(primary_key(&cols).len(), 1);
    let t = Instant::now();
    let (p0, _) = common::block_on(s.fetch_page(&request("big", &cols, 500, 0), &cols)).unwrap();
    eprintln!("first page of 1M-row table: {:?}", t.elapsed());
    assert_eq!(p0.rows.len(), 500);
    assert_eq!(p0.rows[0][0].as_str(), Some("1"));
    assert_eq!(p0.columns[1].type_name.as_deref(), Some("text"));
    let (mid, _) =
        common::block_on(s.fetch_page(&request("big", &cols, 500, 500_000), &cols)).unwrap();
    assert_eq!(mid.rows[0][0].as_str(), Some("500001"));
    // Sort by a non-key column, descending, plus a filter.
    let mut r = request("big", &cols, 5, 0);
    r.order = vec![("id".into(), Dir::Desc)];
    let (d, _) = common::block_on(s.fetch_page(&r, &cols)).unwrap();
    assert_eq!(d.rows[0][0].as_str(), Some("1000000"));
    let mut r = request("big", &cols, 10, 0);
    r.filter = Some("email is null".into());
    let (f, _) = common::block_on(s.fetch_page(&r, &cols)).unwrap();
    assert!(f.rows.iter().all(|row| row[1].as_str().is_none()));
    assert_eq!(
        common::block_on(s.count_exact(&rel("big"), &Some("email is null".into()), &[])).unwrap(),
        100_000
    );
    // Invalid filter: a database error with a position, not a panic.
    let mut r = request("big", &cols, 10, 0);
    r.filter = Some("nope =".into());
    assert!(matches!(
        common::block_on(s.fetch_page(&r, &cols)),
        Err(CoreError::Db(_))
    ));
    drop(rt);
}

#[test]
fn paging_filtering_and_counting_on_postgres() {
    paging_works(common::pg_url());
}

#[test]
fn paging_filtering_and_counting_on_cockroach() {
    paging_works(common::crdb_url());
}

#[test]
fn composite_primary_key_order_and_cockroach_hidden_rowid() {
    if let Some(url) = common::pg_url() {
        let (_rt, s) = connect(&url);
        let cols = common::block_on(s.table_columns("public", "cpk")).unwrap();
        let pk: Vec<&str> = primary_key(&cols).iter().map(|c| c.name.as_str()).collect();
        assert_eq!(pk, ["c", "a"]);
        assert!(cols.iter().all(|c| !c.hidden));
        let no_pk = common::block_on(s.table_columns("public", "no_pk")).unwrap();
        assert!(primary_key(&no_pk).is_empty());
    }
    if let Some(url) = common::crdb_url() {
        let (_rt, s) = connect(&url);
        let cols = common::block_on(s.table_columns("public", "no_pk")).unwrap();
        let rowid = cols
            .iter()
            .find(|c| c.name == "rowid")
            .expect("rowid is listed");
        assert!(rowid.hidden && rowid.pk_position == Some(1));
        // Requests built from the visible columns never select it.
        let r = request("no_pk", &cols, 10, 0);
        assert!(!r.columns.contains(&"rowid".to_owned()));
        assert_eq!(
            r.default_order,
            ["rowid"],
            "the hidden rowid still gives a stable order"
        );
        let (rs, _) = common::block_on(s.fetch_page(&r, &cols)).unwrap();
        assert_eq!(rs.columns.len(), 2);
        assert_eq!(rs.rows.len(), 3);
    }
}

#[test]
fn sorting_a_million_rows_can_be_cancelled() {
    for url in [common::pg_url(), common::crdb_url()].into_iter().flatten() {
        let rt = std::sync::Arc::new(DriverRuntime::with_defaults().unwrap());
        let s = common::block_on(common::connect_url(&rt, &url)).unwrap();
        let cols = common::block_on(s.table_columns("public", "big")).unwrap();
        let mut r = request("big", &cols, 500, 900_000);
        r.order = vec![("payload".into(), Dir::Desc), ("email".into(), Dir::Asc)];
        let s2 = s.clone();
        let cols2 = cols.clone();
        let h = std::thread::spawn(move || common::block_on(s2.fetch_page(&r, &cols2)));
        std::thread::sleep(Duration::from_millis(150));
        let t = Instant::now();
        common::block_on(s.cancel(&rt)).unwrap();
        match h.join().unwrap() {
            Err(CoreError::Db(e)) => assert_eq!(e.sqlstate, "57014"),
            Ok(_) => eprintln!("sort finished before the cancel arrived (fast machine)"),
            Err(e) => panic!("{e:?}"),
        }
        assert!(t.elapsed() < Duration::from_secs(5));
    }
}

/// CockroachDB's `pg_get_viewdef(oid)` can answer with a same-named view of another schema.
#[test]
fn a_views_definition_is_its_own_when_another_schema_has_that_name() {
    for url in [common::pg_url(), common::crdb_url()].into_iter().flatten() {
        let (_rt, s) = connect(&url);
        let run = |sql: &str| {
            common::block_on(s.query(sql, 1)).unwrap_or_else(|e| panic!("{sql}: {e}"));
        };
        let schemas = ["phase14_vd_a", "phase14_vd_b"];
        for schema in schemas {
            run(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE"));
            run(&format!("CREATE SCHEMA {schema}"));
            run(&format!("CREATE TABLE {schema}.t (n int)"));
            run(&format!(
                "CREATE VIEW {schema}.v AS SELECT n FROM {schema}.t"
            ));
            run(&format!(
                "CREATE MATERIALIZED VIEW {schema}.m AS SELECT n FROM {schema}.t"
            ));
        }
        for schema in schemas {
            let model = common::block_on(s.introspect_schema(schema, Level::Sources, 1)).unwrap();
            for name in ["v", "m"] {
                let view = model
                    .objects
                    .iter()
                    .find(|o| o.meta.name == name)
                    .unwrap_or_else(|| panic!("{schema}.{name}"));
                let text = view.source().expect("a definition");
                assert!(
                    text.contains(&format!("{schema}.t")),
                    "{schema}.{name}: {text}"
                );
                let db = &s.info().current_database;
                let shown = common::block_on(s.describe_table(db, schema, name)).unwrap();
                let shown = shown.view_definition.expect("a definition");
                assert!(shown.contains("t"), "{shown}");
                if url.contains("26258") {
                    assert!(shown.contains(&format!("{schema}.t")), "{shown}");
                }
            }
        }
        for schema in schemas {
            run(&format!("DROP SCHEMA {schema} CASCADE"));
        }
    }
}

/// `pg_get_indexdef` looks at the live catalog, not at the query's snapshot: a table dropped
/// after the query listed its index made the whole read fail with `XX000` (ADR-095).
#[test]
fn a_table_dropped_while_its_schema_is_read_does_not_fail_the_read() {
    let Some(url) = common::pg_url() else { return };
    let (_rt, dropper) = connect(&url);
    let (_rt2, reader) = connect(&url);
    let (_rt3, watcher) = connect(&url);
    let rows = |s: &SessionHandle, sql: &str| {
        common::block_on(s.query_params(sql, vec![]))
            .unwrap_or_else(|e| panic!("{sql}: {e}"))
            .rows
            .clone()
    };
    let run = |sql: &str| {
        common::block_on(dropper.query(sql, 1)).unwrap_or_else(|e| panic!("{sql}: {e}"));
    };
    run("DROP SCHEMA IF EXISTS phase16_dropped CASCADE");
    run("CREATE SCHEMA phase16_dropped");
    for table in ["gone", "kept"] {
        run(&format!("CREATE TABLE phase16_dropped.{table} (id int)"));
        run(&format!(
            "CREATE INDEX {table}_id ON phase16_dropped.{table} (id)"
        ));
    }
    let oid = rows(
        &watcher,
        "SELECT 'phase16_dropped.gone'::regclass::oid::text",
    )[0][0]
        .as_str()
        .unwrap()
        .to_owned();
    // The uncommitted drop holds the table's lock, so the read stops at the index until the commit.
    run("BEGIN");
    run("DROP TABLE phase16_dropped.gone");
    let model = std::thread::scope(|scope| {
        let read = scope.spawn(|| {
            common::block_on(reader.introspect_schema("phase16_dropped", Level::Structure, 1))
        });
        let waiting =
            format!("SELECT 1::text FROM pg_locks WHERE NOT granted AND relation = {oid}");
        let start = Instant::now();
        while rows(&watcher, &waiting).is_empty() && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(10));
        }
        run("COMMIT");
        read.join().unwrap()
    });
    run("DROP SCHEMA phase16_dropped CASCADE");
    let model = model.expect("the schema is read");
    assert!(model.objects.iter().any(|o| o.meta.name == "kept"));
}

/// CockroachDB lists a function it is dropping and then refuses to describe it with `42883`
/// (ADR-095). About one read in 200 met it, so the schema is read for a few seconds.
#[test]
fn a_function_dropped_while_cockroach_reads_its_schema_does_not_fail_the_read() {
    let Some(url) = common::crdb_url() else {
        return;
    };
    let (rt, dropper) = connect(&url);
    let run = |sql: &str| {
        common::block_on(dropper.query(sql, 1)).unwrap_or_else(|e| panic!("{sql}: {e}"));
    };
    run("DROP SCHEMA IF EXISTS phase16_dropping CASCADE");
    run("CREATE SCHEMA phase16_dropping");
    let start = Instant::now();
    let going = || start.elapsed() < Duration::from_secs(6);
    let failed: Vec<String> = std::thread::scope(|scope| {
        let readers: Vec<_> = (0..4)
            .map(|_| {
                let reader = common::block_on(common::connect_url(&rt, &url)).unwrap();
                scope.spawn(move || {
                    let mut failed = Vec::new();
                    while going() {
                        // Runs the one query of a schema read that describes functions.
                        let any = ObjectId::Oid {
                            class: 1255,
                            oid: 1,
                        };
                        let source = reader.object_source("phase16_dropping", &any);
                        if let Err(e) = common::block_on(source) {
                            failed.push(e.to_string());
                        }
                    }
                    failed
                })
            })
            .collect();
        for i in 0..3 {
            let dropper = common::block_on(common::connect_url(&rt, &url)).unwrap();
            scope.spawn(move || {
                let name = format!("phase16_dropping.gone{i}");
                while going() {
                    for sql in [
                        format!(
                            "CREATE FUNCTION {name}(a int) RETURNS int LANGUAGE SQL AS $$ SELECT a $$"
                        ),
                        format!("DROP FUNCTION {name}"),
                    ] {
                        // The droppers may get in each other's way (`40001`); the next round goes on.
                        let _ = common::block_on(dropper.query(&sql, 1));
                    }
                }
            });
        }
        readers
            .into_iter()
            .flat_map(|r| r.join().unwrap())
            .collect()
    });
    run("DROP SCHEMA phase16_dropping CASCADE");
    assert!(failed.is_empty(), "{} failed: {}", failed.len(), failed[0]);
}
