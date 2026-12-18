//! Phase 12g (ADR-041): the value editor's enum dropdown reads an enum's labels in declared order;
//! other types have none, and SQLite has no enums. Type `phase12_mood`, table `phase12_enum`,
//! dropped at the end.

use saveslot_conformance::{MYSQL_FAMILY, block_on, exec, ok, targets_skipping};
use saveslot_core::EngineKind;

const SKIP_MYSQL: &str = "MySQL enums are inline in the column type, not types with an oid: the editor reads them in 16g";

#[test]
fn enum_labels_come_in_declared_order() {
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
        let s = t.connect();
        if t.engine == EngineKind::Sqlite {
            assert_eq!(
                block_on(s.enum_labels(25)).expect("labels"),
                Vec::<String>::new()
            );
            continue;
        }
        t.drop_table(&s, "phase12_enum");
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
