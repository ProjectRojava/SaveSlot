//! The table form's narrowed read (ADR-072) is enough: for each kind of change, a form filled
//! from the table and what depends on it writes the same statements as one filled from the whole
//! schema, and two narrowed reads of an unchanged schema do not differ.

use saveslot_conformance::{DUCKDB_DDL, MYSQL_FAMILY, Target, block_on, exec, ok, targets};
use saveslot_core::EngineKind;
use saveslot_model::{Level, SchemaModel};
use saveslot_pg::SessionHandle;
use saveslot_schema::TableDraft;

const SCHEMA: &str = "phase14_narrow";

fn run(t: &Target, s: &SessionHandle, sql: &str) {
    ok(t, &exec(s, sql), sql);
}

fn whole(s: &SessionHandle, schema: &str) -> SchemaModel {
    let mut model = block_on(s.introspect_schema(schema, Level::Sources, 1)).expect("introspect");
    block_on(s.read_create_details(&mut model)).expect("details");
    model
}

fn narrow(s: &SessionHandle, schema: &str, table: &str) -> SchemaModel {
    block_on(s.read_table_form_schema(schema, Some(table), 1)).expect("narrowed read")
}

type Edit = (&'static str, fn(&mut TableDraft));

/// The edits compared, each on a fresh form.
const EDITS: [Edit; 6] = [
    ("add a column", |d| d.add_column()),
    ("change a column's type", |d| {
        d.columns[1].column.type_name = "smallint".into();
    }),
    ("rename a column", |d| d.rename_column(1, "renamed_a")),
    ("rename the table", |d| d.name = "phase14_moved".into()),
    ("drop a column no view reads", |d| d.remove_column(2)),
    ("make a column not null", |d| {
        d.columns[2].column.nullable = false
    }),
];

fn statements(t: &Target, draft: &TableDraft) -> Result<Vec<String>, String> {
    draft
        .statements()
        .map(|s| s.into_iter().map(|s| s.sql).collect())
        .map_err(|e| format!("{}: {e}", t.name()))
}

fn compare(t: &Target, s: &SessionHandle, schema: &str, table: &str, edits: &[Edit]) {
    let narrowed = narrow(s, schema, table);
    let full = whole(s, schema);
    for (what, edit) in edits {
        let mut a = TableDraft::modify(t.engine, t.database(), full.clone(), table).expect("table");
        let mut b =
            TableDraft::modify(t.engine, t.database(), narrowed.clone(), table).expect("table");
        edit(&mut a);
        edit(&mut b);
        assert_eq!(
            statements(t, &b),
            statements(t, &a),
            "{}: {what} on {table}",
            t.name()
        );
    }
    let form = TableDraft::modify(t.engine, t.database(), narrowed, table).expect("table");
    let again = narrow(s, schema, table);
    assert_eq!(
        form.changed_on_server(&again).expect("compared"),
        Vec::<String>::new(),
        "{}: two reads of {table}",
        t.name()
    );
}

#[test]
fn a_form_filled_from_the_table_and_its_dependents_writes_what_the_whole_schema_would() {
    // MySQL and MariaDB read the whole schema, which is what this test compares against.
    for t in targets()
        .into_iter()
        .filter(|t| !MYSQL_FAMILY.contains(&t.engine))
        .filter(|t| {
            let duckdb = t.engine == EngineKind::DuckDb;
            if duckdb {
                eprintln!("SKIP DuckDB: {DUCKDB_DDL}");
            }
            !duckdb
        })
    {
        let s = t.connect();
        let server = t.engine != EngineKind::Sqlite;
        let schema = if server { SCHEMA } else { t.schema() };
        if server {
            run(&t, &s, &format!("DROP SCHEMA IF EXISTS {SCHEMA} CASCADE"));
            run(&t, &s, &format!("CREATE SCHEMA {SCHEMA}"));
            run(&t, &s, &format!("SET search_path TO {SCHEMA}"));
        }
        let mut fixture = vec![
            "CREATE TABLE phase14_parent (id INTEGER PRIMARY KEY)",
            "CREATE TABLE phase14_t (id INTEGER PRIMARY KEY, a INTEGER, b TEXT, \
             p INTEGER REFERENCES phase14_parent (id))",
            "CREATE TABLE phase14_child (id INTEGER PRIMARY KEY, \
             t_id INTEGER REFERENCES phase14_t (id))",
            "CREATE VIEW phase14_v1 AS SELECT id, a FROM phase14_t",
            "CREATE VIEW phase14_v2 AS SELECT id FROM phase14_v1",
            "CREATE TABLE phase14_other (id INTEGER PRIMARY KEY)",
            "CREATE VIEW phase14_vo AS SELECT id FROM phase14_other",
        ];
        if server {
            fixture.extend([
                "CREATE SEQUENCE phase14_seq OWNED BY phase14_t.id",
                "COMMENT ON TABLE phase14_t IS 'narrowed'",
                "GRANT SELECT ON phase14_v1 TO public",
                "CREATE FUNCTION phase14_tf() RETURNS trigger LANGUAGE plpgsql AS \
                 $$ BEGIN RETURN NEW; END $$",
                "CREATE TRIGGER phase14_tr BEFORE INSERT ON phase14_t \
                 FOR EACH ROW EXECUTE FUNCTION phase14_tf()",
            ]);
        } else {
            fixture.push(
                "CREATE TRIGGER phase14_tr AFTER INSERT ON phase14_t \
                 BEGIN SELECT 1; END",
            );
        }
        for sql in fixture {
            run(&t, &s, sql);
        }
        if server {
            let names: Vec<String> = narrow(&s, schema, "phase14_t")
                .objects
                .iter()
                .map(|o| o.meta.name.clone())
                .collect();
            let mut wanted = vec!["phase14_t", "phase14_v1", "phase14_v2", "phase14_child"];
            wanted.push("phase14_tr");
            if t.engine == EngineKind::Postgres {
                wanted.push("phase14_seq");
            }
            for name in wanted {
                assert!(
                    names.iter().any(|n| n == name),
                    "{}: {name} in {names:?}",
                    t.name()
                );
            }
            for name in [
                "phase14_other",
                "phase14_vo",
                "phase14_parent",
                "phase14_tf",
            ] {
                assert!(
                    !names.iter().any(|n| n == name),
                    "{}: {name} in {names:?}",
                    t.name()
                );
            }
            // The comparison is about something: a new type rebuilds both views.
            let mut form = TableDraft::modify(
                t.engine,
                t.database(),
                narrow(&s, schema, "phase14_t"),
                "phase14_t",
            )
            .expect("table");
            (EDITS[1].1)(&mut form);
            let sql = statements(&t, &form).expect("statements").join(";\n");
            assert!(sql.contains("phase14_v2"), "{}: {sql}", t.name());
        }
        // The table, and a table only referenced by it.
        compare(&t, &s, schema, "phase14_t", &EDITS);
        compare(&t, &s, schema, "phase14_parent", &EDITS[..1]);

        if t.engine == EngineKind::Postgres {
            for sql in [
                "CREATE TABLE phase14_pt (id INTEGER, k INTEGER, b TEXT) PARTITION BY RANGE (k)",
                "CREATE TABLE phase14_pt_1 PARTITION OF phase14_pt FOR VALUES FROM (0) TO (10)",
            ] {
                run(&t, &s, sql);
            }
            compare(&t, &s, schema, "phase14_pt", &EDITS[..1]);
        }

        if server {
            run(&t, &s, &format!("DROP SCHEMA {SCHEMA} CASCADE"));
        } else {
            for sql in [
                "DROP VIEW phase14_v2",
                "DROP VIEW phase14_v1",
                "DROP VIEW phase14_vo",
                "DROP TABLE phase14_child",
                "DROP TABLE phase14_t",
                "DROP TABLE phase14_parent",
                "DROP TABLE phase14_other",
            ] {
                run(&t, &s, sql);
            }
        }
    }
}

#[test]
fn a_new_table_reads_nothing() {
    for t in targets()
        .into_iter()
        .filter(|t| t.engine != EngineKind::Sqlite)
    {
        let s = t.connect();
        let read = block_on(s.read_table_form_schema(t.schema(), None, 1)).expect("read");
        assert!(read.objects.is_empty(), "{}", t.name());
    }
}

#[test]
fn the_form_of_a_mysql_table_reads_the_schema_it_is_in() {
    for t in targets()
        .into_iter()
        .filter(|t| MYSQL_FAMILY.contains(&t.engine))
    {
        let name = format!("phase16h_form_{}", std::process::id());
        let s = t.create_private_database(&name);
        for sql in [
            "CREATE TABLE phase16_parent (id INT PRIMARY KEY)",
            "CREATE TABLE phase16_t (id INT PRIMARY KEY, a INT, p INT, \
             CONSTRAINT phase16_t_p FOREIGN KEY (p) REFERENCES phase16_parent (id))",
            "CREATE VIEW phase16_v AS SELECT id, a FROM phase16_t",
        ] {
            run(&t, &s, sql);
        }
        let read = block_on(s.read_table_form_schema(&name, Some("phase16_t"), 1)).expect("read");
        let names: Vec<&str> = read.objects.iter().map(|o| o.meta.name.as_str()).collect();
        for want in ["phase16_parent", "phase16_t", "phase16_v"] {
            assert!(names.contains(&want), "{}: {want} in {names:?}", t.name());
        }
        // Filled from what was read, the form has nothing to do; one change is one `ALTER TABLE`.
        let mut form =
            TableDraft::modify(t.engine, t.database(), read, "phase16_t").expect("table");
        assert!(
            form.statements().expect("statements").is_empty(),
            "{}",
            t.name()
        );
        form.add_column();
        form.columns[3].column.name = "note".into();
        form.columns[3].column.type_name = "text".into();
        let sql: Vec<String> = form
            .statements()
            .expect("statements")
            .into_iter()
            .map(|s| s.sql)
            .collect();
        assert_eq!(sql.len(), 1, "{}: {sql:?}", t.name());
        assert!(sql[0].starts_with(&format!(
            "ALTER TABLE `{name}`.`phase16_t` ADD COLUMN `note`"
        )));
        t.drop_private_database(&name);
    }
}
