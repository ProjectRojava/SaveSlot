//! Phase 12g (ADR-041): the value editor's enum dropdown reads an enum's labels in declared order;
//! other types have none, and SQLite has no enums. Type `phase12_mood`, table `phase12_enum`,
//! dropped at the end.

use saveslot_conformance::{block_on, exec, ok, targets_skipping};
use saveslot_core::value::{Scalar, TypeCategory};
use saveslot_core::value_edit::{EditorKind, editor_kind};
use saveslot_core::{EngineKind, classify};

#[test]
fn enum_labels_come_in_declared_order() {
    for t in targets_skipping(
        &[EngineKind::DuckDb],
        "the value editor gets DuckDB's enum labels in DuckDB plan 2",
    ) {
        let s = t.connect();
        if t.engine == EngineKind::Sqlite {
            assert_eq!(
                block_on(s.enum_labels(25)).expect("labels"),
                Vec::<String>::new()
            );
            continue;
        }
        t.drop_table(&s, "phase12_enum");
        if matches!(t.engine, EngineKind::MySql | EngineKind::MariaDb) {
            // MySQL keeps the labels in the column's type, so the editor reads them from there.
            let sql = "CREATE TABLE phase12_enum (id INT PRIMARY KEY, m ENUM('it''s','a,b','',\'x\\\\y\'), \
                 f SET('p','q r'))";
            ok(&t, &exec(&s, sql), sql);
            let cols = block_on(s.table_columns(t.schema(), "phase12_enum")).expect("columns");
            let kind = |name: &str| {
                let c = cols.iter().find(|c| c.name == name).expect("column");
                editor_kind(
                    t.engine,
                    classify(&c.type_name),
                    TypeCategory::Scalar(Scalar::Other),
                    &c.type_name,
                    &[],
                    None,
                )
            };
            assert_eq!(
                kind("m"),
                EditorKind::Enum(vec![
                    "it's".into(),
                    "a,b".into(),
                    String::new(),
                    "x\\y".into()
                ]),
                "{}",
                t.name()
            );
            assert_eq!(
                kind("f"),
                EditorKind::Set(vec!["p".into(), "q r".into()]),
                "{}",
                t.name()
            );
            assert_eq!(kind("id"), EditorKind::Text, "{}", t.name());
            t.drop_table(&s, "phase12_enum");
            continue;
        }
        for sql in [
            "DROP TYPE IF EXISTS phase12_mood",
            "CREATE TYPE phase12_mood AS ENUM ('sad', 'ok', 'happy')",
            "CREATE TABLE phase12_enum (id INT PRIMARY KEY, m phase12_mood)",
        ] {
            ok(&t, &exec(&s, sql), sql);
        }
        let cols = block_on(s.table_columns(t.schema(), "phase12_enum")).expect("columns");
        let m = cols.iter().find(|c| c.name == "m").expect("column m");
        assert_eq!(
            block_on(s.enum_labels(m.type_oid)).expect("labels"),
            ["sad", "ok", "happy"],
            "{}",
            t.name()
        );
        let id = cols.iter().find(|c| c.name == "id").expect("column id");
        assert!(
            block_on(s.enum_labels(id.type_oid))
                .expect("labels")
                .is_empty()
        );
        t.drop_table(&s, "phase12_enum");
        ok(&t, &exec(&s, "DROP TYPE phase12_mood"), "drop type");
    }
}
