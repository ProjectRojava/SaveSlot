//! What the explorer and the editor read of a DuckDB database (Phase 19, task 7).

mod common;

use common::{profile, run};
use saveslot_core::{DuckDbOpenMode, Generated, RowIdentity};
use saveslot_duckdb::Engine;
use saveslot_model::{Body, ConstraintKind, Level, Object, ObjectKind, SchemaModel, TypeShape};
use tempfile::TempDir;

/// A session on a new file, whose database DuckDB therefore calls `phase19`.
fn open() -> (TempDir, Engine) {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = reopen(&dir);
    (dir, engine)
}

fn reopen(dir: &TempDir) -> Engine {
    let path = dir.path().join("phase19.duckdb");
    Engine::open(&profile(&path, DuckDbOpenMode::Create)).expect("the file opens")
}

fn all(engine: &mut Engine, statements: &[&str]) {
    for sql in statements {
        run(engine, sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
}

fn attach(engine: &mut Engine, dir: &TempDir) {
    let other = dir.path().join("phase19_other.duckdb");
    let sql = format!("ATTACH '{}' AS phase19_other", other.display());
    all(engine, &[&sql]);
}

fn found<'a>(model: &'a SchemaModel, name: &str) -> &'a Object {
    let mut named = model.objects.iter().filter(|o| o.meta.name == name);
    let first = named.next().unwrap_or_else(|| panic!("no object {name}"));
    assert!(named.next().is_none(), "more than one {name}");
    first
}

/// The tables the fixtures of the next tests refer to and from.
const PARENT_AND_CHILD: &[&str] = &[
    "CREATE SEQUENCE phase19_ids",
    "CREATE TABLE phase19_parent (a INTEGER, b INTEGER, PRIMARY KEY (b, a))",
    "CREATE TABLE \"phase19 Child\" (id INTEGER PRIMARY KEY DEFAULT nextval('phase19_ids'), \
     pa INTEGER, pb INTEGER, code VARCHAR NOT NULL, twice INTEGER GENERATED ALWAYS AS (id * 2), \
     price DECIMAL(10,2) DEFAULT 1.5 CHECK (price > 0), UNIQUE (code), \
     FOREIGN KEY (pb, pa) REFERENCES PHASE19_PARENT (B, A))",
    "CREATE INDEX phase19_ix ON \"phase19 Child\" (pa, (pb + 1), lower(code))",
    "CREATE UNIQUE INDEX phase19_ux ON \"phase19 Child\" (price)",
    "COMMENT ON TABLE \"phase19 Child\" IS 'the child'",
    "COMMENT ON COLUMN \"phase19 Child\".price IS 'in euros'",
];

#[test]
fn attached_databases_are_databases_and_system_ones_are_left_out() {
    let (dir, mut engine) = open();
    attach(&mut engine, &dir);
    all(
        &mut engine,
        &[
            "CREATE SCHEMA phase19_s",
            "CREATE SCHEMA phase19_other.phase19_o",
            "CREATE TABLE phase19_other.main.phase19_t (x INTEGER)",
        ],
    );
    let databases = engine.list_databases().unwrap();
    let names: Vec<&str> = databases.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, ["phase19", "phase19_other"]);
    assert!(databases.iter().all(|d| !d.is_system));
    let schemas = engine.list_schemas().unwrap();
    let names: Vec<&str> = schemas.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["main", "phase19_s"]);
    assert!(schemas.iter().all(|s| !s.is_system));
    assert!(engine.list_relations("main").unwrap().is_empty());
    let model = engine
        .introspect_schema("main", Level::Structure, 0)
        .unwrap();
    assert!(model.objects.is_empty(), "{:?}", model.objects);
}

#[test]
fn a_table_shows_columns_keys_checks_indexes_comments_and_generated_columns() {
    let (_dir, mut engine) = open();
    all(&mut engine, PARENT_AND_CHILD);
    let d = engine.describe("main", "phase19 Child").unwrap();
    assert_eq!(d.object.database, "phase19");
    assert_eq!(d.comment.as_deref(), Some("the child"));
    let names: Vec<&str> = d.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["id", "pa", "pb", "code", "twice", "price"]);
    let types: Vec<&str> = d.columns.iter().map(|c| c.type_name.as_str()).collect();
    assert_eq!(
        types,
        [
            "INTEGER",
            "INTEGER",
            "INTEGER",
            "VARCHAR",
            "INTEGER",
            "DECIMAL(10,2)"
        ]
    );
    let nullable: Vec<bool> = d.columns.iter().map(|c| c.nullable).collect();
    assert_eq!(nullable, [false, true, true, false, true, true]);
    let column = |name: &str| d.column(name).unwrap();
    assert_eq!(
        column("id").default.as_deref(),
        Some("nextval('phase19_ids')")
    );
    assert_eq!(column("price").default.as_deref(), Some("1.5"));
    assert_eq!(column("price").comment.as_deref(), Some("in euros"));
    assert_eq!(column("twice").default, None);
    assert!(
        matches!(&column("twice").generated, Generated::Virtual(e) if e.contains("id * 2")),
        "{:?}",
        column("twice").generated
    );

    assert_eq!(d.primary_key.as_ref().unwrap().columns, ["id"]);
    assert_eq!(d.unique_keys.len(), 1);
    assert_eq!(d.unique_keys[0].columns, ["code"]);
    let [fk] = d.foreign_keys.as_slice() else {
        panic!("{:?}", d.foreign_keys);
    };
    assert_eq!(fk.columns, ["pb", "pa"]);
    assert_eq!(fk.ref_schema, "main");
    // The name the table has, not the way the statement wrote it.
    assert_eq!(fk.ref_table, "phase19_parent");
    assert_eq!(fk.ref_columns, ["b", "a"]);
    assert_eq!(d.checks.len(), 1);
    assert!(d.checks[0].definition.contains("price > 0"));
    let indexes: Vec<&str> = d.indexes.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(indexes, ["phase19_ix", "phase19_ux"]);
    let keys = &d.indexes[0].columns;
    assert_eq!(keys.len(), 3, "{keys:?}");
    assert_eq!(keys[0], "pa");
    assert!(keys[1].contains("pb + 1"), "{keys:?}");
    assert!(keys[2].contains("lower(code)"), "{keys:?}");
    assert!(!d.indexes[0].unique && d.indexes[1].unique);
    assert_eq!(d.row_identity, RowIdentity::PrimaryKey(vec!["id".into()]));

    let parent = engine.describe("main", "phase19_parent").unwrap();
    assert_eq!(parent.primary_key.as_ref().unwrap().columns, ["b", "a"]);
    let [incoming] = parent.referenced_by.as_slice() else {
        panic!("{:?}", parent.referenced_by);
    };
    assert_eq!(incoming.table, "phase19 Child");
    let columns = engine.table_columns("main", "phase19_parent").unwrap();
    let positions: Vec<(&str, Option<u32>, bool)> = columns
        .iter()
        .map(|c| (c.name.as_str(), c.pk_position, c.not_null))
        .collect();
    assert_eq!(positions, [("a", Some(2), true), ("b", Some(1), true)]);

    all(
        &mut engine,
        &["INSERT INTO phase19_parent VALUES (1, 1), (2, 2)"],
    );
    assert_eq!(
        engine.estimate_rows("main", "phase19_parent").unwrap(),
        Some(2)
    );
    let relations = engine.list_relations("main").unwrap();
    let listed: Vec<(&str, Option<&str>)> = relations
        .iter()
        .map(|r| (r.name.as_str(), r.comment.as_deref()))
        .collect();
    assert_eq!(
        listed,
        [
            ("phase19 Child", Some("the child")),
            ("phase19_parent", None)
        ]
    );

    let model = engine
        .introspect_schema("main", Level::Structure, 7)
        .unwrap();
    let child = found(&model, "phase19 Child");
    assert_eq!(child.meta.kind, ObjectKind::Table);
    assert_eq!(child.meta.comment.as_deref(), Some("the child"));
    assert_eq!(child.meta.introspected_at, 7);
    assert_eq!(child.column_comment("price").as_deref(), Some("in euros"));
    let Body::Table(table) = &child.body else {
        panic!("{:?}", child.body);
    };
    for kind in [
        ConstraintKind::PrimaryKey,
        ConstraintKind::Unique,
        ConstraintKind::ForeignKey,
        ConstraintKind::Check,
    ] {
        assert!(table.constraints.iter().any(|c| c.kind == kind), "{kind:?}");
    }
    let check = table
        .constraints
        .iter()
        .find(|c| c.kind == ConstraintKind::Check)
        .unwrap();
    assert!(check.check_expr.as_deref().unwrap().contains("price > 0"));
    assert_eq!(table.indexes.len(), 2);
}

#[test]
fn the_ddl_of_a_table_creates_it_again() {
    let (_dir, mut engine) = open();
    all(&mut engine, PARENT_AND_CHILD);
    let described = engine.describe("main", "phase19 Child").unwrap();
    let ddl = engine.ddl("main", "phase19 Child").unwrap();
    all(&mut engine, &["DROP TABLE \"phase19 Child\""]);
    for statement in saveslot_core::duckdb::statements(&ddl) {
        all(&mut engine, &[&ddl[statement.range]]);
    }
    assert_eq!(
        engine.describe("main", "phase19 Child").unwrap(),
        described,
        "{ddl}"
    );

    all(
        &mut engine,
        &[
            "CREATE SCHEMA \"phase19 S\"",
            "CREATE TABLE \"phase19 S\".phase19_t (a INTEGER PRIMARY KEY, b VARCHAR)",
            "CREATE INDEX phase19_si ON \"phase19 S\".phase19_t (b)",
            "COMMENT ON COLUMN \"phase19 S\".phase19_t.b IS 'it''s b'",
        ],
    );
    let described = engine.describe("phase19 S", "phase19_t").unwrap();
    let ddl = engine.ddl("phase19 S", "phase19_t").unwrap();
    all(&mut engine, &["DROP TABLE \"phase19 S\".phase19_t"]);
    for statement in saveslot_core::duckdb::statements(&ddl) {
        all(&mut engine, &[&ddl[statement.range]]);
    }
    assert_eq!(
        engine.describe("phase19 S", "phase19_t").unwrap(),
        described,
        "{ddl}"
    );
}

const OTHER_KINDS: &[&str] = &[
    "CREATE TABLE phase19_t (a INTEGER)",
    "CREATE VIEW phase19_v AS SELECT a FROM phase19_t",
    "COMMENT ON VIEW phase19_v IS 'a view'",
    "CREATE SEQUENCE phase19_seq INCREMENT BY 2 MINVALUE 1 MAXVALUE 100 START 5 CYCLE",
    "COMMENT ON SEQUENCE phase19_seq IS 'counts'",
    "CREATE SCHEMA \"phase19 S\"",
    "CREATE TYPE phase19_mood AS ENUM ('sad', 'it''s ok')",
    "COMMENT ON TYPE phase19_mood IS 'how'",
    "CREATE TYPE \"phase19 S\".phase19_pair AS STRUCT(\"a b\" INTEGER, b VARCHAR)",
    "CREATE TYPE phase19_money AS DECIMAL(10,2)",
    "CREATE MACRO phase19_add(x, y := 2) AS x + y",
    "COMMENT ON MACRO phase19_add IS 'adds'",
    "CREATE MACRO phase19_rows(x) AS TABLE SELECT x",
    "CREATE MACRO phase19_over(a INTEGER) AS a, (a, b) AS a + b",
];

#[test]
fn views_sequences_enums_and_macros_are_listed() {
    let (_dir, mut engine) = open();
    all(&mut engine, OTHER_KINDS);
    let model = engine.introspect_schema("main", Level::Sources, 0).unwrap();

    let view = found(&model, "phase19_v");
    assert_eq!(view.meta.kind, ObjectKind::View);
    assert_eq!(view.meta.comment.as_deref(), Some("a view"));
    assert!(view.source().unwrap().starts_with("CREATE VIEW phase19_v"));
    let Body::View(body) = &view.body else {
        panic!("{:?}", view.body);
    };
    assert_eq!(body.columns.len(), 1);

    let sequence = found(&model, "phase19_seq");
    assert_eq!(sequence.meta.comment.as_deref(), Some("counts"));
    let Body::Sequence(body) = &sequence.body else {
        panic!("{:?}", sequence.body);
    };
    let o = &body.options;
    assert_eq!(
        (o.start, o.increment, o.min, o.max, o.cycle),
        (5, 2, 1, 100, true)
    );

    let mood = found(&model, "phase19_mood");
    assert_eq!(mood.meta.kind, ObjectKind::Type);
    assert_eq!(mood.meta.comment.as_deref(), Some("how"));
    let Body::Type(body) = &mood.body else {
        panic!("{:?}", mood.body);
    };
    assert_eq!(
        body.shape,
        TypeShape::Enum(vec!["sad".into(), "it's ok".into()])
    );

    let money = found(&model, "phase19_money");
    let Body::Generic(body) = &money.body else {
        panic!("{:?}", money.body);
    };
    assert_eq!(
        body.attrs,
        [("base type".to_owned(), "DECIMAL(10,2)".to_owned())]
    );

    let routine = |name: &str| {
        let o = found(&model, name);
        assert_eq!(o.meta.kind, ObjectKind::Function);
        match &o.body {
            Body::Routine(r) => (o, r),
            other => panic!("{other:?}"),
        }
    };
    let (add, body) = routine("phase19_add");
    assert_eq!(add.meta.comment.as_deref(), Some("adds"));
    assert_eq!(body.arguments, "(x, y)");
    assert_eq!(body.returns, None);
    let source = add.source().unwrap();
    assert!(source.contains("x + y"), "{source}");
    // DuckDB does not tell the default of `y`, and the text must not look complete.
    assert!(source.starts_with("-- "), "{source}");
    assert_eq!(routine("phase19_rows").1.returns.as_deref(), Some("TABLE"));
    let over: Vec<&Object> = model
        .objects
        .iter()
        .filter(|o| o.meta.name == "phase19_over")
        .collect();
    let arguments: Vec<&str> = over
        .iter()
        .map(|o| match &o.body {
            Body::Routine(r) => r.arguments.as_str(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(arguments, ["(a INTEGER)", "(a, b)"]);
    let mut ids: Vec<_> = model.objects.iter().map(|o| &o.meta.id).collect();
    let count = ids.len();
    ids.sort_by_key(|id| format!("{id:?}"));
    ids.dedup();
    assert_eq!(ids.len(), count, "ids repeat");

    let other = engine
        .introspect_schema("phase19 S", Level::Sources, 0)
        .unwrap();
    let pair = found(&other, "phase19_pair");
    let Body::Type(body) = &pair.body else {
        panic!("{:?}", pair.body);
    };
    let TypeShape::Composite(fields) = &body.shape else {
        panic!("{:?}", body.shape);
    };
    let fields: Vec<(&str, &str)> = fields
        .iter()
        .map(|a| (a.name.as_str(), a.type_name.as_str()))
        .collect();
    assert_eq!(fields, [("a b", "INTEGER"), ("b", "VARCHAR")]);

    let names = engine.introspect_schema("main", Level::Names, 0).unwrap();
    assert_eq!(names.objects.len(), model.objects.len());
    assert!(names.objects.iter().all(|o| o.body == Body::None));
}

#[test]
fn the_source_of_a_type_or_macro_creates_it() {
    let (_dir, mut engine) = open();
    all(&mut engine, OTHER_KINDS);
    let sources: Vec<(String, String)> = ["main", "phase19 S"]
        .into_iter()
        .flat_map(|schema| {
            let model = engine.introspect_schema(schema, Level::Sources, 0).unwrap();
            model.objects
        })
        .filter(|o| matches!(o.meta.kind, ObjectKind::Type | ObjectKind::Function))
        // One statement makes both overloads; each shows its own.
        .filter(|o| o.meta.name != "phase19_over")
        .map(|o| (o.meta.name.clone(), o.source().unwrap().to_owned()))
        .collect();
    assert_eq!(sources.len(), 5, "{sources:?}");
    let (_other, mut fresh) = open();
    all(&mut fresh, &["CREATE SCHEMA \"phase19 S\""]);
    for (_, source) in &sources {
        for statement in saveslot_core::duckdb::statements(source) {
            all(&mut fresh, &[&source[statement.range]]);
        }
    }
}

#[test]
fn a_table_without_a_key_says_why_it_is_read_only() {
    let (_dir, mut engine) = open();
    all(
        &mut engine,
        &[
            "CREATE TABLE phase19_nokey (a INTEGER)",
            "CREATE TABLE phase19_nullable (a INTEGER UNIQUE)",
            "CREATE TABLE phase19_unique (a INTEGER NOT NULL UNIQUE)",
            "CREATE TABLE phase19_indexed (a INTEGER NOT NULL)",
            "CREATE UNIQUE INDEX phase19_only ON phase19_indexed (a)",
            "CREATE VIEW phase19_view AS SELECT a FROM phase19_unique",
        ],
    );
    let identity = |table: &str| engine.describe("main", table).unwrap().row_identity;
    let none = |reason: &str| RowIdentity::None {
        reason: reason.into(),
    };
    let no_key = "no primary key or NOT NULL unique constraint";
    assert_eq!(identity("phase19_nokey"), none(no_key));
    assert_eq!(identity("phase19_nullable"), none(no_key));
    assert_eq!(
        identity("phase19_unique"),
        RowIdentity::UniqueNotNull(vec!["a".into()])
    );
    // A unique index is not a constraint (ADR-109).
    assert_eq!(identity("phase19_indexed"), none(no_key));
    assert_eq!(identity("phase19_view"), none("views are read-only"));
    // DuckDB's `rowid` is never offered as a key.
    let columns = engine.table_columns("main", "phase19_nokey").unwrap();
    assert_eq!(columns.len(), 1);
}

#[test]
fn a_view_whose_table_was_dropped_is_still_listed() {
    let (dir, mut engine) = open();
    all(
        &mut engine,
        &[
            "CREATE TABLE phase19_t (a INTEGER)",
            "CREATE VIEW phase19_v AS SELECT a FROM phase19_t",
            "DROP TABLE phase19_t",
        ],
    );
    drop(engine);
    let engine = reopen(&dir);
    let model = engine.introspect_schema("main", Level::Sources, 0).unwrap();
    assert_eq!(found(&model, "phase19_v").meta.kind, ObjectKind::View);
    assert!(engine.describe("main", "phase19_v").is_ok());
}

#[test]
fn every_schema_change_changes_the_fingerprint() {
    let (dir, mut engine) = open();
    attach(&mut engine, &dir);
    let mut last = engine.schema_fingerprint("main").unwrap();
    assert!(last.starts_with("1:"), "{last}");
    for sql in [
        "CREATE TABLE phase19_a (x INTEGER PRIMARY KEY)",
        "CREATE SEQUENCE phase19_seq",
        "ALTER TABLE phase19_a ADD COLUMN y VARCHAR",
        "COMMENT ON TABLE phase19_a IS 'c'",
        "COMMENT ON COLUMN phase19_a.y IS 'c'",
        "ALTER TABLE phase19_a RENAME TO phase19_b",
        "CREATE INDEX phase19_i ON phase19_b (y)",
        "COMMENT ON INDEX phase19_i IS 'c'",
        "CREATE VIEW phase19_v AS SELECT x FROM phase19_b",
        "COMMENT ON VIEW phase19_v IS 'c'",
        "CREATE OR REPLACE VIEW phase19_v AS SELECT y FROM phase19_b",
        "CREATE TYPE phase19_e AS ENUM ('a')",
        "COMMENT ON TYPE phase19_e IS 'c'",
        "CREATE OR REPLACE TYPE phase19_e AS ENUM ('a', 'b')",
        "CREATE TYPE phase19_p AS STRUCT(a INTEGER)",
        "CREATE OR REPLACE TYPE phase19_p AS STRUCT(a VARCHAR)",
        "CREATE MACRO phase19_m(x) AS x",
        "CREATE OR REPLACE MACRO phase19_m(x) AS x + 1",
        "COMMENT ON MACRO phase19_m IS 'c'",
        "COMMENT ON SEQUENCE phase19_seq IS 'c'",
        "CREATE OR REPLACE SEQUENCE phase19_seq INCREMENT BY 5",
        "DROP INDEX phase19_i",
        "DROP VIEW phase19_v",
        "DROP MACRO phase19_m",
        "DROP TYPE phase19_p",
        "DROP SEQUENCE phase19_seq",
        "DROP TABLE phase19_b",
    ] {
        all(&mut engine, &[sql]);
        let next = engine.schema_fingerprint("main").unwrap();
        assert_ne!(next, last, "unchanged by {sql}");
        last = next;
    }

    all(
        &mut engine,
        &[
            "CREATE SEQUENCE phase19_seq",
            "CREATE TABLE phase19_c (x INTEGER PRIMARY KEY DEFAULT nextval('phase19_seq'), y INTEGER)",
        ],
    );
    let settled = engine.schema_fingerprint("main").unwrap();
    for sql in [
        "INSERT INTO phase19_c (y) VALUES (1), (2)",
        "UPDATE phase19_c SET y = 3 WHERE x = 1",
        "DELETE FROM phase19_c WHERE x = 2",
        "SELECT nextval('phase19_seq')",
        "CHECKPOINT",
        "ANALYZE",
        "CREATE SCHEMA phase19_s",
        "CREATE TABLE phase19_s.phase19_d (x INTEGER)",
        "CREATE TABLE phase19_other.main.phase19_e (x INTEGER)",
    ] {
        all(&mut engine, &[sql]);
        assert_eq!(
            engine.schema_fingerprint("main").unwrap(),
            settled,
            "changed by {sql}"
        );
    }
}

#[test]
fn the_fingerprint_is_the_same_when_the_file_is_opened_again() {
    let (dir, mut engine) = open();
    all(&mut engine, OTHER_KINDS);
    let before = engine.schema_fingerprint("main").unwrap();
    drop(engine);
    assert_eq!(reopen(&dir).schema_fingerprint("main").unwrap(), before);
}

#[test]
fn a_schema_that_is_not_there_is_an_error() {
    let (_dir, engine) = open();
    assert!(engine.schema_fingerprint("phase19_missing").is_err());
    assert!(
        engine
            .introspect_schema("phase19_missing", Level::Names, 0)
            .is_err()
    );
    assert!(engine.describe("main", "phase19_missing").is_err());
}
