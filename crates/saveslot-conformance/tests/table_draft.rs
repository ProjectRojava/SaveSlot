//! The table dialog's statements on live engines (Phase 14g): a column, a foreign key and a
//! partial index are added, renames keep the data, and a failing change leaves nothing behind
//! where DDL is transactional.

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets_skipping};
use saveslot_core::{Capabilities, EngineKind, IndexKey};
use saveslot_model::{ConstraintKind, Level, SchemaModel};
use saveslot_pg::SessionHandle;
use saveslot_schema::{TableDraft, new_constraint, new_index};

const SKIP_MYSQL: &str =
    "schema DDL and diff for MySQL and MariaDB arrive in 16h (they read the object model from 16d)";

const SCHEMA: &str = "phase14_draft";

fn read(s: &SessionHandle, schema: &str) -> SchemaModel {
    let mut model = block_on(s.introspect_schema(schema, Level::Sources, 1)).expect("introspect");
    block_on(s.read_create_details(&mut model)).expect("details");
    model
}

fn draft(t: &Target, s: &SessionHandle, schema: &str, table: &str) -> TableDraft {
    TableDraft::modify(t.engine, t.database(), read(s, schema), table).expect("a table")
}

fn apply(t: &Target, s: &SessionHandle, draft: &TableDraft) -> Vec<String> {
    let statements = draft
        .statements()
        .unwrap_or_else(|e| panic!("{}: {e}", t.name()));
    let text: Vec<String> = statements.iter().map(|s| s.sql.clone()).collect();
    if !statements.is_empty() {
        block_on(s.run_schema(statements))
            .unwrap_or_else(|e| panic!("{}: {e}\n{}", t.name(), text.join(";\n")));
    }
    text
}

fn run(t: &Target, s: &SessionHandle, sql: &str) {
    ok(t, &exec(s, sql), sql);
}

#[test]
fn a_column_a_foreign_key_and_a_partial_index_are_added_and_renames_keep_the_rows() {
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
        let s = t.connect();
        let server = t.engine != EngineKind::Sqlite;
        let schema = if server { SCHEMA } else { t.schema() };
        if server {
            run(&t, &s, &format!("DROP SCHEMA IF EXISTS {SCHEMA} CASCADE"));
            run(&t, &s, &format!("CREATE SCHEMA {SCHEMA}"));
            run(&t, &s, &format!("SET search_path TO {SCHEMA}"));
        }
        for sql in [
            "CREATE TABLE phase14_customer (id INTEGER PRIMARY KEY)",
            "CREATE TABLE phase14_order (id INTEGER PRIMARY KEY, qty INTEGER CHECK (qty > 0))",
            "CREATE VIEW phase14_big AS SELECT id, qty FROM phase14_order WHERE qty > 5",
            "INSERT INTO phase14_customer VALUES (1)",
            "INSERT INTO phase14_order VALUES (10, 7), (11, 2)",
        ] {
            run(&t, &s, sql);
        }

        let mut form = draft(&t, &s, schema, "phase14_order");
        form.add_column();
        form.rename_column(2, "customer");
        form.columns[2].column.type_name = "integer".into();
        let mut key = new_constraint(ConstraintKind::ForeignKey);
        key.columns = vec!["customer".into()];
        if let Some(f) = &mut key.foreign {
            f.schema = schema.to_owned();
            f.table = "phase14_customer".into();
            f.columns = vec!["id".into()];
        }
        form.constraints.push(key);
        let mut index = new_index();
        index.keys = vec![IndexKey {
            expr: "customer".into(),
            ..IndexKey::default()
        }];
        index.predicate = Some("qty > 0".into());
        form.indexes.push(index);
        apply(&t, &s, &form);
        // Read again, the form has nothing left to do.
        assert_eq!(
            apply(&t, &s, &draft(&t, &s, schema, "phase14_order")),
            Vec::<String>::new(),
            "{}",
            t.name()
        );
        run(
            &t,
            &s,
            "UPDATE phase14_order SET customer = 1 WHERE id = 10",
        );

        // Rename the table and a column: the row is still there under the new names.
        let mut form = draft(&t, &s, schema, "phase14_order");
        form.name = "phase14_sale".into();
        form.rename_column(1, "amount");
        if t.engine == EngineKind::Cockroach {
            let refused = form.statements().expect_err("a view uses the table");
            assert!(refused.to_string().contains("view"), "{refused}");
            run(&t, &s, "DROP VIEW phase14_big");
            form = draft(&t, &s, schema, "phase14_order");
            form.name = "phase14_sale".into();
            form.rename_column(1, "amount");
        }
        apply(&t, &s, &form);
        run(&t, &s, "SELECT amount FROM phase14_sale WHERE customer = 1");
        assert_eq!(
            apply(&t, &s, &draft(&t, &s, schema, "phase14_sale")),
            Vec::<String>::new(),
            "{}",
            t.name()
        );

        // A change that cannot work on the rows there leaves the table as it was.
        if s.info()
            .capabilities
            .contains(Capabilities::TRANSACTIONAL_DDL)
        {
            let mut form = draft(&t, &s, schema, "phase14_sale");
            form.add_column();
            form.columns[3].column.name = "extra".into();
            form.columns[2].column.nullable = false;
            let statements = form.statements().expect("writable");
            assert!(statements.len() >= 2);
            block_on(s.run_schema(statements)).expect_err("a customer is missing");
            let after = draft(&t, &s, schema, "phase14_sale");
            assert_eq!(after.columns.len(), 3, "{}", t.name());
        }
        if server {
            run(&t, &s, &format!("DROP SCHEMA {SCHEMA} CASCADE"));
        }
    }
}
