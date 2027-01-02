//! Changes to types, domains, partitions, extensions and materialized views against live servers
//! (Phase 14h), with rows in place: the statements run, the values survive, and nothing is left to
//! change. The random pairs of `ddl_property` have no rows.

use saveslot_conformance::{DUCKDB_DDL, MYSQL_FAMILY, Target, block_on, exec, ok, targets};
use saveslot_core::{EngineKind, SchemaStatement};
use saveslot_model::{DatabaseModel, Level};
use saveslot_pg::SessionHandle;
use saveslot_schema::{DdlOptions, DiffOptions, Side, migration};

fn run_all(t: &Target, s: &SessionHandle, statements: &[&str]) {
    for sql in statements {
        ok(t, &exec(s, sql), sql);
    }
}

fn read(t: &Target, s: &SessionHandle, schema: &str) -> DatabaseModel {
    let mut read = block_on(s.introspect_schema(schema, Level::Sources, 1))
        .unwrap_or_else(|e| panic!("{}: {e}", t.name()));
    block_on(s.read_create_details(&mut read)).unwrap_or_else(|e| panic!("{}: {e}", t.name()));
    DatabaseModel {
        name: t.database().to_owned(),
        schemas: vec![read],
        shared: Vec::new(),
    }
}

fn statements(t: &Target, from: &DatabaseModel, to: &DatabaseModel) -> Vec<SchemaStatement> {
    let side = |model| Side {
        model,
        engine: t.engine,
    };
    let compare = DiffOptions {
        ignore_owners: true,
        ..DiffOptions::default()
    };
    migration(side(from), side(to), &compare, &DdlOptions::default())
        .unwrap_or_else(|e| panic!("{}: {e}", t.name()))
}

/// Turn what `before` makes into what `after` makes, then run `check`. Both are SQL for an empty
/// schema on the search path; `rows` go in between.
fn change(t: &Target, label: &str, before: &[&str], rows: &[&str], after: &[&str], check: &[&str]) {
    let s = t.connect();
    let schema = format!("phase14_kind_{}_{label}", std::process::id());
    let drop = format!("DROP SCHEMA IF EXISTS {schema} CASCADE");
    let create = [
        format!("CREATE SCHEMA {schema}"),
        format!("SET search_path TO {schema}"),
    ];
    let fresh = || {
        ok(t, &exec(&s, &drop), &drop);
        run_all(t, &s, &[&create[0], &create[1]]);
    };
    fresh();
    run_all(t, &s, after);
    let wanted = read(t, &s, &schema);
    fresh();
    run_all(t, &s, before);
    run_all(t, &s, rows);
    let script = statements(t, &read(t, &s, &schema), &wanted);
    let text: Vec<&str> = script.iter().map(|s| s.sql.as_str()).collect();
    let text = text.join(";\n");
    let ran = block_on(s.run_schema(script));
    let left_over: Vec<String> = match &ran {
        Ok(_) => statements(t, &read(t, &s, &schema), &wanted)
            .into_iter()
            .map(|s| s.sql)
            .collect(),
        Err(_) => Vec::new(),
    };
    let checked: Vec<_> = check.iter().map(|sql| (sql, exec(&s, sql))).collect();
    ok(t, &exec(&s, &drop), &drop);
    ran.unwrap_or_else(|e| panic!("{}: {e}\nrunning:\n{text}", t.name()));
    assert!(
        left_over.is_empty(),
        "{}: after\n{text}\nwould still need {left_over:#?}",
        t.name()
    );
    for (sql, result) in checked {
        ok(t, &result, sql);
    }
}

/// The servers with user types and domains: PostgreSQL and CockroachDB. MySQL and MariaDB have
/// their own cases below.
fn servers() -> impl Iterator<Item = Target> {
    targets()
        .into_iter()
        .filter(|t| t.engine != EngineKind::Sqlite && !MYSQL_FAMILY.contains(&t.engine))
        .filter(|t| {
            let duckdb = t.engine == EngineKind::DuckDb;
            if duckdb {
                eprintln!("SKIP DuckDB: {DUCKDB_DDL}");
            }
            !duckdb
        })
}

fn mysql() -> impl Iterator<Item = Target> {
    targets()
        .into_iter()
        .filter(|t| MYSQL_FAMILY.contains(&t.engine))
}

/// MySQL and MariaDB: the schema is a database, which the test user may not create, so each case
/// makes a private one (and again for the "after" half), and drops it however the case ends.
fn mysql_change(
    t: &Target,
    label: &str,
    before: &[&str],
    rows: &[&str],
    after: &[&str],
    check: &[&str],
) {
    struct Drop<'a>(&'a Target, String);
    impl std::ops::Drop for Drop<'_> {
        fn drop(&mut self) {
            self.0.drop_private_database(&self.1);
        }
    }
    let name = format!("phase16h_kind_{}_{label}", std::process::id());
    let _drop = Drop(t, name.clone());
    let s = t.create_private_database(&name);
    run_all(t, &s, after);
    let wanted = read(t, &s, &name);
    let s = t.create_private_database(&name);
    run_all(t, &s, before);
    run_all(t, &s, rows);
    let script = statements(t, &read(t, &s, &name), &wanted);
    let text = script
        .iter()
        .map(|s| s.sql.as_str())
        .collect::<Vec<_>>()
        .join(";\n");
    block_on(s.run_schema(script))
        .unwrap_or_else(|e| panic!("{}: {e}\nrunning:\n{text}", t.name()));
    let left_over: Vec<String> = statements(t, &read(t, &s, &name), &wanted)
        .into_iter()
        .map(|s| s.sql)
        .collect();
    assert!(
        left_over.is_empty(),
        "{}: after\n{text}\nwould still need {left_over:#?}",
        t.name()
    );
    for sql in check {
        ok(t, &exec(&s, sql), sql);
    }
}

fn postgres() -> impl Iterator<Item = Target> {
    targets()
        .into_iter()
        .filter(|t| t.engine == EngineKind::Postgres)
}

#[test]
fn a_new_enum_value_can_be_the_new_default_in_the_same_change() {
    for t in servers() {
        change(
            &t,
            "add",
            &[
                "CREATE TYPE mood AS ENUM ('sad')",
                "CREATE TABLE d (id int PRIMARY KEY, m mood DEFAULT 'sad')",
            ],
            &["INSERT INTO d VALUES (1)"],
            &[
                "CREATE TYPE mood AS ENUM ('sad', 'happy')",
                "CREATE TABLE d (id int PRIMARY KEY, m mood DEFAULT 'happy')",
            ],
            &[],
        );
    }
}

#[test]
fn an_enum_can_lose_a_value_no_row_uses() {
    for t in servers() {
        change(
            &t,
            "remove",
            &[
                "CREATE TYPE mood AS ENUM ('sad', 'calm', 'happy')",
                "CREATE TABLE d (id int PRIMARY KEY, m mood DEFAULT 'sad')",
            ],
            &["INSERT INTO d VALUES (1, 'happy')"],
            &[
                "CREATE TYPE mood AS ENUM ('happy', 'sad')",
                "CREATE TABLE d (id int PRIMARY KEY, m mood DEFAULT 'sad')",
            ],
            &["SELECT 1 / count(*) FROM d WHERE m = 'happy'"],
        );
    }
}

#[test]
fn a_domains_default_and_rules_change_in_place() {
    for t in servers() {
        change(
            &t,
            "domain",
            &[
                "CREATE DOMAIN amount AS int DEFAULT 1 CONSTRAINT low CHECK (VALUE > 0)",
                "CREATE TABLE d (id int PRIMARY KEY, a amount)",
            ],
            &["INSERT INTO d VALUES (1, 5)"],
            &[
                "CREATE DOMAIN amount AS int DEFAULT 2 NOT NULL CONSTRAINT high CHECK (VALUE < 100)",
                "CREATE TABLE d (id int PRIMARY KEY, a amount)",
            ],
            &["SELECT 1 / count(*) FROM d WHERE a = 5"],
        );
    }
}

#[test]
fn a_partition_is_detached_and_another_attached() {
    for t in postgres() {
        let parent = "CREATE TABLE log (id int, k int, PRIMARY KEY (id, k)) PARTITION BY LIST (k)";
        change(
            &t,
            "partition",
            &[
                parent,
                "CREATE TABLE old PARTITION OF log FOR VALUES IN (1)",
                "CREATE TABLE new (id int NOT NULL, k int NOT NULL)",
            ],
            &[
                "INSERT INTO log VALUES (1, 1)",
                "INSERT INTO new VALUES (2, 2)",
            ],
            &[
                parent,
                "CREATE TABLE old (id int NOT NULL, k int NOT NULL, CONSTRAINT old_pkey PRIMARY KEY (id, k))",
                "CREATE TABLE new PARTITION OF log FOR VALUES IN (2)",
            ],
            &[
                "SELECT 1 / count(*) FROM old",
                "SELECT 1 / count(*) FROM log WHERE k = 2",
            ],
        );
    }
}

#[test]
fn storage_and_materialized_views_change() {
    for t in postgres() {
        change(
            &t,
            "storage",
            &[
                "CREATE UNLOGGED TABLE d (id int PRIMARY KEY) WITH (fillfactor = 70)",
                "CREATE MATERIALIZED VIEW m AS SELECT id FROM d",
            ],
            &["INSERT INTO d VALUES (1)"],
            &[
                "CREATE TABLE d (id int PRIMARY KEY) WITH (autovacuum_enabled = false)",
                "CREATE MATERIALIZED VIEW m WITH (fillfactor = 80) AS SELECT id FROM d",
                "CREATE INDEX m_id ON m (id)",
            ],
            // The view is filled again when it is recreated.
            &["SELECT 1 / count(*) FROM m"],
        );
    }
}

/// Extensions belong to the database, not the schema: this is skipped where someone already has
/// `citext`.
#[test]
fn an_extension_is_updated() {
    for t in postgres() {
        let s = t.connect();
        let taken = "SELECT 1 / (1 - count(*)) FROM pg_extension WHERE extname = 'citext'";
        if !matches!(
            exec(&s, taken).outcome,
            saveslot_core::StatementOutcome::Rows(_)
        ) {
            eprintln!("skipped: citext is already installed");
            continue;
        }
        change(
            &t,
            "extension",
            &["CREATE EXTENSION citext VERSION '1.6'"],
            &[],
            &["CREATE EXTENSION citext VERSION '1.8'"],
            &[],
        );
    }
}

#[test]
fn a_function_and_a_trigger_with_a_body_are_replaced_on_mysql() {
    for t in mysql() {
        mysql_change(
            &t,
            "code",
            &[
                "CREATE TABLE d (id int PRIMARY KEY, a int)",
                "CREATE FUNCTION twice(n int) RETURNS int DETERMINISTIC RETURN n * 2",
                "CREATE TRIGGER d_bi BEFORE INSERT ON d FOR EACH ROW BEGIN SET NEW.a = twice(NEW.id); END",
            ],
            &["INSERT INTO d (id) VALUES (1)"],
            &[
                "CREATE TABLE d (id int PRIMARY KEY, a int)",
                "CREATE FUNCTION twice(n int) RETURNS int DETERMINISTIC RETURN n * 3",
                "CREATE TRIGGER d_bi BEFORE INSERT ON d FOR EACH ROW BEGIN\n  DECLARE x int;\n  SET x = twice(NEW.id);\n  SET NEW.a = x + 1;\nEND",
            ],
            // The row from before stays; a new one goes through the new trigger and function.
            &[
                "INSERT INTO d (id) VALUES (2)",
                "SELECT 1 / count(*) FROM d WHERE id = 2 AND a = 7",
                "SELECT 1 / count(*) FROM d WHERE id = 1 AND a = 2",
            ],
        );
    }
}

#[test]
fn a_view_and_an_event_change_on_mysql() {
    for t in mysql() {
        mysql_change(
            &t,
            "view",
            &[
                "CREATE TABLE d (id int PRIMARY KEY, qty int)",
                "CREATE VIEW busy AS SELECT id FROM d WHERE qty > 1",
                "CREATE EVENT sweep ON SCHEDULE EVERY 1 DAY DO DELETE FROM d WHERE qty < 0",
            ],
            &["INSERT INTO d VALUES (1, 5), (2, 0)"],
            &[
                "CREATE TABLE d (id int PRIMARY KEY, qty int)",
                "CREATE VIEW busy AS SELECT id, qty FROM d WHERE qty > 3",
                "CREATE EVENT sweep ON SCHEDULE EVERY 2 DAY DO DELETE FROM d WHERE qty < -1",
            ],
            &["SELECT 1 / count(*) FROM busy WHERE qty = 5"],
        );
    }
}

#[test]
fn a_generated_column_and_its_key_are_recreated_together_on_mysql() {
    for t in mysql() {
        mysql_change(
            &t,
            "generated",
            &[
                "CREATE TABLE d (id int PRIMARY KEY, qty int, twice int GENERATED ALWAYS AS (qty * 2) VIRTUAL, KEY d_twice (twice))",
            ],
            &["INSERT INTO d (id, qty) VALUES (1, 3)"],
            &[
                "CREATE TABLE d (id int PRIMARY KEY, qty int, twice int GENERATED ALWAYS AS (qty * 3) VIRTUAL, KEY d_twice (twice))",
            ],
            // The rows keep their data and the key works on the new expression.
            &["SELECT 1 / count(*) FROM d WHERE twice = 9"],
        );
    }
}

#[test]
fn engine_columns_keys_and_a_foreign_key_change_in_one_pass_on_mysql() {
    for t in mysql() {
        mysql_change(
            &t,
            "table",
            &[
                "CREATE TABLE p (id int PRIMARY KEY)",
                "CREATE TABLE d (id int PRIMARY KEY, p int, name varchar(20), qty int, KEY d_qty (qty)) ENGINE=InnoDB",
            ],
            &[
                "INSERT INTO p VALUES (1)",
                "INSERT INTO d VALUES (1, 1, 'a', 2)",
            ],
            &[
                "CREATE TABLE p (id int PRIMARY KEY)",
                "CREATE TABLE d (id int PRIMARY KEY, note text, p int, name varchar(40) NOT NULL DEFAULT 'x', qty bigint UNSIGNED, UNIQUE KEY d_qty (qty, name), CONSTRAINT d_p FOREIGN KEY (p) REFERENCES p (id) ON DELETE CASCADE, CONSTRAINT d_pos CHECK (id > 0)) ENGINE=InnoDB",
            ],
            &[
                "SELECT 1 / count(*) FROM d WHERE name = 'a' AND qty = 2",
                "INSERT INTO d (id, p, qty) VALUES (2, 1, 3)",
            ],
        );
    }
}

/// `t` with a foreign key to itself. Without `own_index` the server makes one, called like the
/// foreign key, which no comparison lists.
fn self_reference(own_index: &str, note: &str) -> String {
    format!(
        "CREATE TABLE t (id int PRIMARY KEY, parent int, note {note}{own_index}, \
         CONSTRAINT t_parent FOREIGN KEY (parent) REFERENCES t (id) ON DELETE CASCADE)"
    )
}

/// Both servers refuse the statement with 1553, "Cannot drop index", unless it brings the index
/// that takes over.
#[test]
fn the_only_index_behind_a_foreign_key_that_stays_can_go_on_mysql() {
    for t in mysql() {
        for (label, own) in [("fk_index", ""), ("fk_index_desc", " DESC")] {
            mysql_change(
                &t,
                label,
                &[&self_reference(
                    &format!(", KEY t_idx (parent{own})"),
                    "int",
                )],
                &["INSERT INTO t VALUES (1, NULL, 5), (2, 1, 6)"],
                &[&self_reference("", "int")],
                &["DELETE FROM t WHERE id = 1"],
            );
        }
        mysql_change(
            &t,
            "fk_index_moved",
            &[&self_reference(", KEY t_idx (parent)", "int")],
            &["INSERT INTO t VALUES (1, NULL, 5), (2, 1, 6)"],
            &[&self_reference(", UNIQUE KEY t_idx (note)", "int")],
            &["DELETE FROM t WHERE id = 1"],
        );
    }
}

/// A new column type makes MariaDB copy the table, and then the missing index is only noticed at
/// the end: errno 150, "Foreign key constraint is incorrectly formed".
#[test]
fn the_index_behind_a_foreign_key_can_go_while_a_column_changes_type_on_mysql() {
    for t in mysql() {
        mysql_change(
            &t,
            "fk_index_copy",
            &[&self_reference(", KEY t_idx (parent)", "int")],
            &["INSERT INTO t VALUES (1, NULL, 5), (2, 1, 6)"],
            &[&self_reference("", "bigint")],
            &["DELETE FROM t WHERE id = 1"],
        );
    }
}

/// The index the server made for a foreign key outlives it and keeps its name, so the next thing
/// of that name is refused with 1061, "Duplicate key name", unless that index goes first.
#[test]
fn a_foreign_key_moves_to_another_column_under_its_name_on_mysql() {
    let on = |columns: &str, rest: &str| {
        format!(
            "CREATE TABLE t (id int PRIMARY KEY, {columns}{rest}, \
             CONSTRAINT t_parent FOREIGN KEY (b) REFERENCES t (id) ON DELETE CASCADE)"
        )
    };
    let before = "CREATE TABLE t (id int PRIMARY KEY, a int, b int, \
                  CONSTRAINT t_parent FOREIGN KEY (a) REFERENCES t (id) ON DELETE CASCADE)";
    // Another foreign key uses the index called like the one that moves.
    let shared = "CREATE TABLE t (id int PRIMARY KEY, a int, b int, KEY t_parent (a), \
                  CONSTRAINT t_parent FOREIGN KEY (a) REFERENCES t (id) ON DELETE CASCADE, \
                  CONSTRAINT t_other FOREIGN KEY (a) REFERENCES t (id))";
    let other = ", CONSTRAINT t_other FOREIGN KEY (a) REFERENCES t (id)";
    let rows = ["INSERT INTO t (id, a, b) VALUES (1, NULL, NULL), (2, 1, 1)"];
    for t in mysql() {
        for (label, before, after) in [
            ("fk_moved", before, on("a int, b int", "")),
            ("fk_moved_gone", before, on("b int", "")),
            (
                "fk_moved_index",
                before,
                on("a int, b int", ", KEY t_b (b)"),
            ),
            ("fk_moved_shared", shared, on("a int, b int", other)),
        ] {
            mysql_change(&t, label, &[before], &rows, &[&after], &[]);
        }
    }
}

#[test]
fn an_index_takes_the_name_of_a_foreign_key_that_goes_on_mysql() {
    for t in mysql() {
        for (label, own_index, column) in [
            ("fk_to_index", "", "parent"),
            ("fk_to_other", "", "note"),
            // The servers replace the same index by themselves only if they made it.
            ("fk_to_same", ", KEY t_parent (parent)", "parent"),
        ] {
            mysql_change(
                &t,
                label,
                &[&self_reference(own_index, "int")],
                &["INSERT INTO t VALUES (1, NULL, 5), (2, 1, 6)"],
                &[&format!(
                    "CREATE TABLE t (id int PRIMARY KEY, parent int, note int, \
                     KEY t_parent ({column}))"
                )],
                &["INSERT INTO t VALUES (3, 99, 7)"],
            );
        }
    }
}
