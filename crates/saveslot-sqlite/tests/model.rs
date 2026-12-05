//! SQLite introspection into the object model: levels, sources, fingerprints and edges.

use saveslot_core::{
    ConnectionProfile, EngineKind, ExecOptions, SqliteOpenMode, SqliteSettings, StatementOutcome,
    dialect_for,
};
use saveslot_model::{
    Body, ConstraintKind, DatabaseModel, Level, ModelIndex, ObjectKind, decode_schema,
    encode_schema,
};
use saveslot_sqlite::Engine;

/// One statement each: a trigger body contains `;`, which the editor's splitter would cut.
const SETUP: &[&str] = &[
    "CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE)",
    "CREATE TABLE orders (id INTEGER PRIMARY KEY, customer_id INTEGER NOT NULL REFERENCES customers(id), note TEXT)",
    "CREATE INDEX orders_customer ON orders(customer_id)",
    "CREATE TABLE audit (msg TEXT)",
    "CREATE VIEW big_orders AS SELECT * FROM orders WHERE id > 1",
    "CREATE TRIGGER orders_audit AFTER INSERT ON orders BEGIN INSERT INTO audit VALUES ('x'); END",
    "CREATE VIRTUAL TABLE docs USING fts5(body)",
];

fn engine() -> (tempfile::TempDir, Engine) {
    open_with(SETUP)
}

fn open_with(setup: &[&str]) -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let mut s = SqliteSettings::new(dir.path().join("m.db"));
    s.open_mode = SqliteOpenMode::Create;
    let mut e = Engine::open(&ConnectionProfile::sqlite("m", s)).unwrap();
    for sql in setup {
        if let StatementOutcome::Error(err) = e.execute(sql, ExecOptions::default()).outcome {
            panic!("{}", err.message);
        }
    }
    (dir, e)
}

#[test]
fn names_level_lists_kinds_and_structure_adds_columns_and_keys() {
    let (_d, e) = engine();
    let names = e.introspect_schema("main", Level::Names, 100).unwrap();
    let kinds: Vec<_> = names
        .objects
        .iter()
        .map(|o| (o.meta.name.as_str(), o.meta.kind))
        .collect();
    assert!(kinds.contains(&("orders", ObjectKind::Table)));
    assert!(kinds.contains(&("big_orders", ObjectKind::View)));
    assert!(kinds.contains(&("docs", ObjectKind::VirtualTable)));
    assert!(kinds.contains(&("orders_audit", ObjectKind::Trigger)));
    assert!(
        names.objects.iter().all(|o| matches!(o.body, Body::None)),
        "names only"
    );
    assert_eq!(names.introspected_at, 100);

    let s = e.introspect_schema("main", Level::Structure, 100).unwrap();
    let orders = s.objects.iter().find(|o| o.meta.name == "orders").unwrap();
    let Body::Table(t) = &orders.body else {
        panic!("{:?}", orders.body)
    };
    assert_eq!(t.columns.len(), 3);
    assert!(
        t.constraints
            .iter()
            .any(|c| c.kind == ConstraintKind::PrimaryKey)
    );
    assert!(
        t.constraints
            .iter()
            .any(|c| c.kind == ConstraintKind::ForeignKey)
    );
    assert!(t.indexes.iter().any(|i| i.name == "orders_customer"));
    let view = s
        .objects
        .iter()
        .find(|o| o.meta.name == "big_orders")
        .unwrap();
    assert!(view.source().is_none(), "sources come with level 3");
    let trg = s
        .objects
        .iter()
        .find(|o| o.meta.name == "orders_audit")
        .unwrap();
    let Body::Trigger(tb) = &trg.body else {
        panic!()
    };
    assert_eq!(
        (tb.timing.as_str(), tb.events.as_slice()),
        ("AFTER", &["INSERT".to_owned()][..])
    );
    assert!(tb.definition.is_none());
}

#[test]
fn sources_level_adds_view_and_trigger_text() {
    let (_d, e) = engine();
    let s = e.introspect_schema("main", Level::Sources, 1).unwrap();
    let view = s
        .objects
        .iter()
        .find(|o| o.meta.name == "big_orders")
        .unwrap();
    assert!(view.source().unwrap().contains("CREATE VIEW big_orders"));
    let trg = s
        .objects
        .iter()
        .find(|o| o.meta.name == "orders_audit")
        .unwrap();
    assert!(trg.source().unwrap().contains("INSERT INTO audit"));
}

#[test]
fn the_fingerprint_changes_with_the_schema_and_not_with_data() {
    let (_d, mut e) = engine();
    let before = e.schema_fingerprint("main").unwrap();
    e.execute("INSERT INTO audit VALUES ('row')", ExecOptions::default());
    assert_eq!(
        e.schema_fingerprint("main").unwrap(),
        before,
        "data is not schema"
    );
    e.execute(
        "ALTER TABLE audit ADD COLUMN at TEXT",
        ExecOptions::default(),
    );
    assert_ne!(e.schema_fingerprint("main").unwrap(), before);
    assert!(e.schema_fingerprint("nope").is_err());
}

#[test]
fn foreign_keys_and_triggers_are_dependencies_of_the_table_they_point_at() {
    let (_d, e) = engine();
    let s = e.introspect_schema("main", Level::Structure, 1).unwrap();
    let db = DatabaseModel {
        name: "main".into(),
        schemas: vec![s],
        shared: vec![],
    };
    let d = dialect_for(EngineKind::Sqlite);
    let ix = ModelIndex::build(&db, d);
    let orders = ix.find(&db, d, "main", "orders")[0];
    let customers = ix.find(&db, d, "main", "customers")[0];
    let from: Vec<&str> = ix
        .used_by(&customers.meta.id, None)
        .iter()
        .filter_map(|dep| ix.get(&db, &dep.from).map(|o| o.meta.name.as_str()))
        .collect();
    assert_eq!(from, ["orders"]);
    let on_orders: Vec<&str> = ix
        .used_by(&orders.meta.id, None)
        .iter()
        .filter_map(|dep| ix.get(&db, &dep.from).map(|o| o.meta.name.as_str()))
        .collect();
    assert!(on_orders.contains(&"orders_audit"), "{on_orders:?}");
}

#[test]
fn an_introspected_schema_survives_the_codec() {
    let (_d, e) = engine();
    let s = e.introspect_schema("main", Level::Sources, 5).unwrap();
    let blob = encode_schema(&s).unwrap();
    assert_eq!(decode_schema(&blob).unwrap(), Some(s));
}

#[test]
fn a_view_whose_table_was_dropped_is_listed_without_columns() {
    let (_dir, engine) = open_with(&[
        "CREATE TABLE phase10_gone (id INTEGER PRIMARY KEY)",
        "CREATE VIEW phase10_orphan AS SELECT id FROM phase10_gone",
        "DROP TABLE phase10_gone",
    ]);
    let model = engine
        .introspect_schema("main", Level::Structure, 0)
        .expect("a broken view does not fail the schema");
    let view = model
        .objects
        .iter()
        .find(|o| o.meta.name == "phase10_orphan")
        .expect("the view is listed");
    assert!(matches!(&view.body, Body::View(v) if v.columns.is_empty()));
}
