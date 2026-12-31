//! An object's source text is read on demand when its schema was read below `Sources` (large
//! schemas are, by default), so "View source" and "Copy DDL" work for types, routines and
//! triggers whatever the level. Objects `test_objsrc_*`, dropped before and after.

use saveslot_conformance::{Target, block_on, exec, ok, targets};
use saveslot_core::EngineKind;
use saveslot_model::{Level, Object, ObjectId, ObjectKind, SchemaModel};
use saveslot_pg::SessionHandle;

fn structure(s: &SessionHandle, t: &Target) -> SchemaModel {
    block_on(s.introspect_schema(t.schema(), Level::Structure, 0)).expect("introspection succeeds")
}

fn find<'a>(m: &'a SchemaModel, name: &str, kind: ObjectKind) -> &'a Object {
    m.objects
        .iter()
        .find(|o| o.meta.name == name && o.meta.kind == kind)
        .unwrap_or_else(|| panic!("{name} is in the model"))
}

/// The model read at `Structure` has no text for `o`, and the on-demand read finds it.
fn source_on_demand(t: &Target, s: &SessionHandle, o: &Object) -> String {
    assert_eq!(
        o.source(),
        None,
        "{}: {} has no source at Structure",
        t.name(),
        o.meta.name
    );
    block_on(s.object_source(t.schema(), &o.meta.id))
        .expect("the source query succeeds")
        .unwrap_or_else(|| panic!("{}: {} has a source", t.name(), o.meta.name))
}

fn run_all(t: &Target, s: &SessionHandle, sql: &[&str]) {
    for q in sql {
        ok(t, &exec(s, q), q);
    }
}

#[test]
fn a_source_missing_from_the_model_is_read_from_the_server() {
    for t in targets() {
        let s = t.connect();
        if t.engine == EngineKind::Sqlite {
            run_all(
                &t,
                &s,
                &[
                    "DROP TRIGGER IF EXISTS test_objsrc_audit",
                    "DROP TABLE IF EXISTS test_objsrc_log",
                    "DROP TABLE IF EXISTS test_objsrc_item",
                    "CREATE TABLE test_objsrc_item (id INTEGER PRIMARY KEY)",
                    "CREATE TABLE test_objsrc_log (msg TEXT)",
                    "CREATE TRIGGER test_objsrc_audit AFTER INSERT ON test_objsrc_item BEGIN INSERT INTO test_objsrc_log VALUES ('new'); END",
                ],
            );
            let m = structure(&s, &t);
            let text = source_on_demand(&t, &s, find(&m, "test_objsrc_audit", ObjectKind::Trigger));
            assert!(text.contains("CREATE TRIGGER test_objsrc_audit"), "{text}");
            run_all(
                &t,
                &s,
                &[
                    "DROP TRIGGER test_objsrc_audit",
                    "DROP TABLE test_objsrc_log",
                    "DROP TABLE test_objsrc_item",
                ],
            );
            continue;
        }
        if t.engine == EngineKind::DuckDb {
            let drop = [
                "DROP MACRO IF EXISTS test_objsrc_double",
                "DROP TYPE IF EXISTS test_objsrc_status",
            ];
            run_all(&t, &s, &drop);
            run_all(
                &t,
                &s,
                &[
                    "CREATE TYPE test_objsrc_status AS ENUM ('new', 'done')",
                    "CREATE MACRO test_objsrc_double(x) AS x * 2",
                ],
            );
            let m = structure(&s, &t);
            let text = source_on_demand(&t, &s, find(&m, "test_objsrc_status", ObjectKind::Type));
            assert!(text.contains("AS ENUM ('new', 'done')"), "{text}");
            let text =
                source_on_demand(&t, &s, find(&m, "test_objsrc_double", ObjectKind::Function));
            assert!(
                text.contains("CREATE MACRO") && text.contains("test_objsrc_double"),
                "{text}"
            );
            let gone = ObjectId::path([t.schema(), "function", "test_objsrc_gone", "()"]);
            assert_eq!(
                block_on(s.object_source(t.schema(), &gone)).expect("not an error"),
                None
            );
            run_all(&t, &s, &drop);
            continue;
        }
        if matches!(t.engine, EngineKind::MySql | EngineKind::MariaDb) {
            run_all(
                &t,
                &s,
                &[
                    "DROP TRIGGER IF EXISTS test_objsrc_audit",
                    "DROP FUNCTION IF EXISTS test_objsrc_double",
                    "DROP TABLE IF EXISTS test_objsrc_item",
                    "CREATE TABLE test_objsrc_item (id INT PRIMARY KEY)",
                    "CREATE FUNCTION test_objsrc_double(x INT) RETURNS INT DETERMINISTIC RETURN x * 2",
                    "CREATE TRIGGER test_objsrc_audit BEFORE INSERT ON test_objsrc_item FOR EACH ROW SET @n = 1",
                ],
            );
            let m = structure(&s, &t);
            let text =
                source_on_demand(&t, &s, find(&m, "test_objsrc_double", ObjectKind::Function));
            assert!(
                text.contains("FUNCTION") && text.contains("test_objsrc_double"),
                "{}: {text}",
                t.name()
            );
            let text = source_on_demand(&t, &s, find(&m, "test_objsrc_audit", ObjectKind::Trigger));
            assert!(
                text.contains("TRIGGER") && text.contains("test_objsrc_audit"),
                "{}: {text}",
                t.name()
            );
            let gone = ObjectId::path([t.schema(), "function", "test_objsrc_gone"]);
            assert_eq!(
                block_on(s.object_source(t.schema(), &gone)).expect("not an error"),
                None
            );
            run_all(
                &t,
                &s,
                &[
                    "DROP TRIGGER test_objsrc_audit",
                    "DROP FUNCTION test_objsrc_double",
                    "DROP TABLE test_objsrc_item",
                ],
            );
            continue;
        }
        let drop = [
            "DROP FUNCTION IF EXISTS test_objsrc_double(INT)",
            "DROP TYPE IF EXISTS test_objsrc_status",
        ];
        run_all(&t, &s, &drop);
        run_all(
            &t,
            &s,
            &[
                "CREATE TYPE test_objsrc_status AS ENUM ('new', 'done')",
                "CREATE FUNCTION test_objsrc_double(x INT) RETURNS INT LANGUAGE SQL AS 'SELECT x * 2'",
            ],
        );
        let m = structure(&s, &t);

        let text = source_on_demand(&t, &s, find(&m, "test_objsrc_status", ObjectKind::Type));
        assert!(
            text.contains("CREATE TYPE") && text.contains("AS ENUM ('new', 'done')"),
            "{}: {text}",
            t.name()
        );
        let text = source_on_demand(&t, &s, find(&m, "test_objsrc_double", ObjectKind::Function));
        assert!(
            text.contains("FUNCTION") && text.contains("test_objsrc_double"),
            "{}: {text}",
            t.name()
        );

        // An object that is gone has no source, and that is not an error.
        let gone = ObjectId::Oid {
            class: 1247,
            oid: u32::MAX,
        };
        assert_eq!(
            block_on(s.object_source(t.schema(), &gone)).expect("the source query succeeds"),
            None
        );
        run_all(&t, &s, &drop);
    }
}
