//! Dropping with a dependency preview, and the schema change runner, on every engine
//! (Phase 14b). Objects are prefixed `phase14_drop_` and dropped at the end of each test.

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets};
use saveslot_core::{
    Capabilities, EngineKind, SchemaError, SchemaStatement, StatementOutcome, dialect_for,
};
use saveslot_model::{
    DatabaseModel, Dependent, Effect, Level, ModelIndex, ObjectId, drop_preview, drop_statement,
};
use saveslot_pg::SessionHandle;

/// SQLite has the one schema `main`, and on MySQL and MariaDB a schema is a database, which the
/// test user may not create: both work in the profile's own schema with prefixed names and drop
/// their objects one by one at the end.
fn schemaless(t: &Target) -> bool {
    t.engine == EngineKind::Sqlite || MYSQL_FAMILY.contains(&t.engine)
}

/// The schema a test works in: its own on servers, `main` on SQLite.
fn setup(t: &Target, s: &SessionHandle, p: &str, statements: &[String]) -> String {
    let mut all = Vec::new();
    let schema = if schemaless(t) {
        t.schema().to_owned()
    } else {
        all.push(format!("DROP SCHEMA IF EXISTS {p} CASCADE"));
        all.push(format!("CREATE SCHEMA {p}"));
        all.push(format!("SET search_path TO {p}"));
        p.to_owned()
    };
    for sql in all.iter().chain(statements) {
        ok(t, &exec(s, sql), sql);
    }
    schema
}

fn teardown(t: &Target, s: &SessionHandle, p: &str, sqlite: &[String]) {
    let drops = if schemaless(t) {
        sqlite.to_vec()
    } else {
        vec![format!("DROP SCHEMA IF EXISTS {p} CASCADE")]
    };
    for sql in drops {
        ok(t, &exec(s, &sql), &sql);
    }
}

fn exists(s: &SessionHandle, relation: &str) -> bool {
    let r = exec(s, &format!("SELECT * FROM {relation} LIMIT 0"));
    !matches!(r.outcome, StatementOutcome::Error(_))
}

/// The preview of dropping `name` and the statement to run.
fn plan(
    t: &Target,
    s: &SessionHandle,
    schema: &str,
    name: &str,
    cascade: bool,
) -> (Vec<Dependent>, SchemaStatement) {
    let level = if schemaless(t) {
        Level::Sources
    } else {
        Level::Structure
    };
    let model = DatabaseModel {
        name: t.database().to_owned(),
        schemas: vec![block_on(s.introspect_schema(schema, level, 1)).expect("introspection")],
        shared: Vec::new(),
    };
    let dialect = dialect_for(t.engine);
    let index = ModelIndex::build(&model, dialect);
    let object = model.schemas[0]
        .objects
        .iter()
        .find(|o| o.meta.name == name)
        .unwrap_or_else(|| panic!("{}: {name} is not in the model", t.name()));
    let id: ObjectId = object.meta.id.clone();
    let statement = drop_statement(dialect, schema, object, cascade)
        .expect("quoting")
        .expect("a droppable kind");
    (drop_preview(&model, &index, dialect, &id), statement)
}

#[test]
fn dropping_a_table_with_three_dependent_views_lists_all_three() {
    for t in targets() {
        if t.engine == EngineKind::DuckDb {
            eprintln!("SKIP DuckDB: what depends on what arrives in DuckDB plan 5");
            continue;
        }
        let s = t.connect();
        let p = "phase14_drop_views";
        let views: Vec<String> = [3, 2, 1]
            .map(|n| format!("DROP VIEW IF EXISTS {p}_v{n}"))
            .into_iter()
            .chain([format!("DROP TABLE IF EXISTS {p}_base")])
            .collect();
        let create = views
            .iter()
            .filter(|_| schemaless(&t))
            .cloned()
            .chain([
                format!("CREATE TABLE {p}_base (id INTEGER PRIMARY KEY, a TEXT)"),
                format!("CREATE VIEW {p}_v1 AS SELECT id FROM {p}_base"),
                format!("CREATE VIEW {p}_v2 AS SELECT a FROM {p}_base"),
                format!("CREATE VIEW {p}_v3 AS SELECT id FROM {p}_v1"),
            ])
            .collect::<Vec<_>>();
        let schema = setup(&t, &s, p, &create);
        let base = format!("{p}_base");
        let all = [1, 2, 3].map(|n| format!("{p}_v{n}"));

        let (dependents, restrict) = plan(&t, &s, &schema, &base, false);
        let mut names: Vec<&str> = dependents.iter().map(|d| d.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, all, "{}", t.name());

        if s.info().capabilities.contains(Capabilities::DROP_CASCADE) {
            assert!(dependents.iter().all(|d| d.effect == Effect::Dropped));
            let err = block_on(s.run_schema(vec![restrict])).expect_err("RESTRICT refuses");
            assert!(
                matches!(&err, SchemaError::Db { error, applied: 0, .. } if error.sqlstate == "2BP01"),
                "{}: {err:?}",
                t.name()
            );
            for r in all.iter().chain([&base]) {
                assert!(exists(&s, r), "{}: {r} is gone", t.name());
            }
            let (_, cascade) = plan(&t, &s, &schema, &base, true);
            block_on(s.run_schema(vec![cascade])).expect("CASCADE drops");
            for r in all.iter().chain([&base]) {
                assert!(!exists(&s, r), "{}: {r} is still there", t.name());
            }
        } else {
            assert!(dependents.iter().all(|d| d.effect == Effect::MayBreak));
            block_on(s.run_schema(vec![restrict])).expect("drops");
            assert!(!exists(&s, &base));
        }
        teardown(&t, &s, p, &views);
    }
}

#[test]
fn what_uses_a_sequence_or_a_referenced_table_is_listed() {
    for t in targets() {
        if t.engine == EngineKind::DuckDb {
            eprintln!("SKIP DuckDB: what depends on what arrives in DuckDB plan 5");
            continue;
        }
        if t.engine == EngineKind::Sqlite || MYSQL_FAMILY.contains(&t.engine) {
            // SQLite has no sequences and MySQL no user types; foreign keys are covered by the
            // model's derived edges.
            continue;
        }
        let s = t.connect();
        let p = "phase14_drop_uses";
        let schema = setup(
            &t,
            &s,
            p,
            &[
                format!("CREATE SEQUENCE {p}_seq"),
                format!("CREATE TYPE {p}_mood AS ENUM ('a')"),
                format!("CREATE TABLE {p}_parent (id INTEGER PRIMARY KEY)"),
                format!(
                    "CREATE TABLE {p}_child (id INTEGER PRIMARY KEY DEFAULT nextval('{p}.{p}_seq'), parent INTEGER REFERENCES {p}_parent (id), m {p}_mood)"
                ),
            ],
        );
        for (target, effect) in [
            ("seq", Effect::TableChanged),
            ("parent", Effect::TableChanged),
            ("mood", Effect::LosesColumns),
        ] {
            let name = format!("{p}_{target}");
            let (dependents, cascade) = plan(&t, &s, &schema, &name, true);
            assert!(
                dependents
                    .iter()
                    .any(|d| d.name == format!("{p}_child") && d.effect == effect),
                "{} {target}: {dependents:?}",
                t.name()
            );
            block_on(s.run_schema(vec![cascade]))
                .unwrap_or_else(|e| panic!("{} {target}: {e}", t.name()));
            // What was listed is what changed: the table stays, with or without the column.
            assert!(exists(&s, &format!("{p}_child")), "{}", t.name());
            let column = exec(&s, &format!("SELECT m FROM {p}_child LIMIT 0"));
            assert_eq!(
                matches!(column.outcome, StatementOutcome::Error(_)),
                target == "mood",
                "{} {target}",
                t.name()
            );
        }
        teardown(&t, &s, p, &[]);
    }
}

#[test]
fn a_failing_change_leaves_nothing_behind_where_ddl_is_transactional() {
    for t in targets() {
        let s = t.connect();
        let p = "phase14_drop_atomic";
        let drops = vec![format!("DROP TABLE IF EXISTS {p}_a")];
        let before: Vec<String> = if schemaless(&t) {
            drops.clone()
        } else {
            Vec::new()
        };
        setup(&t, &s, p, &before);
        let create = SchemaStatement::new(format!("CREATE TABLE {p}_a (id INTEGER)"), "a");
        let err = block_on(s.run_schema(vec![create.clone(), create])).expect_err("fails");
        let atomic = s
            .info()
            .capabilities
            .contains(Capabilities::TRANSACTIONAL_DDL);
        let SchemaError::Db {
            statement, applied, ..
        } = err
        else {
            panic!("{}: {err:?}", t.name());
        };
        assert_eq!(statement, 1, "{}", t.name());
        assert_eq!(applied, usize::from(!atomic), "{}", t.name());
        assert_eq!(exists(&s, &format!("{p}_a")), !atomic, "{}", t.name());
        teardown(&t, &s, p, &drops);
    }
}

#[test]
fn a_read_only_session_runs_nothing() {
    for t in targets() {
        // A read-only SQLite session needs the file to exist.
        let _writer = t.connect();
        let s = t.connect_read_only();
        let st = SchemaStatement::new("CREATE TABLE phase14_drop_ro (id INTEGER)", "ro");
        assert!(
            matches!(block_on(s.run_schema(vec![st])), Err(SchemaError::ReadOnly)),
            "{}",
            t.name()
        );
    }
}
