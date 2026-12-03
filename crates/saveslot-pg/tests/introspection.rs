//! Phase 2: every dialect query against PG and CRDB, with assertions on the fixture objects.

mod common;

use std::time::{Duration, Instant};

use saveslot_core::{CoreError, RelationKind, ServerFlavor};
use saveslot_pg::dialect::QueryId;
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
    let d = s.dialect();
    for id in QueryId::ALL {
        let params: Vec<String> = ["public", "types_demo"]
            .iter()
            .take(id.param_count())
            .map(|s| s.to_string())
            .collect();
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
    assert_eq!(s.info().flavor, ServerFlavor::Cockroach);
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

    let rels = common::block_on(s.list_relations("public")).unwrap();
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
