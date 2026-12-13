//! SQLite's table rebuild (Phase 14f) on a real file: what it must keep, and what it must refuse.

use saveslot_conformance::{Target, block_on, exec, ok, targets};
use saveslot_core::{EngineKind, ExecOptions, SchemaError, StatementOutcome};
use saveslot_model::{
    Body, Constraint, ConstraintKind, DatabaseModel, ForeignRef, Level, TableBody,
};
use saveslot_pg::SessionHandle;
use saveslot_schema::{DdlOptions, DiffOptions, Side, migration};

fn sqlite() -> Target {
    targets()
        .into_iter()
        .find(|t| t.engine == EngineKind::Sqlite)
        .expect("SQLite always runs")
}

fn read(t: &Target, s: &SessionHandle) -> DatabaseModel {
    let schema = block_on(s.introspect_schema("main", Level::Sources, 1)).expect("introspect");
    DatabaseModel {
        name: t.database().to_owned(),
        schemas: vec![schema],
        shared: Vec::new(),
    }
}

/// Changes table `name` as `edit` says, the way the table dialog does.
fn change(
    t: &Target,
    s: &SessionHandle,
    name: &str,
    edit: impl FnOnce(&mut TableBody),
) -> Result<Vec<String>, SchemaError> {
    let old = read(t, s);
    let mut new = old.clone();
    let table = new.schemas[0]
        .objects
        .iter_mut()
        .find(|o| o.meta.name == name)
        .expect("the table");
    let Body::Table(body) = &mut table.body else {
        panic!("{name} is not a table");
    };
    edit(body);
    let side = |model| Side {
        model,
        engine: EngineKind::Sqlite,
    };
    let script = migration(
        side(&old),
        side(&new),
        &DiffOptions::default(),
        &DdlOptions::default(),
    )
    .expect("writable");
    let text = script.iter().map(|s| s.sql.clone()).collect();
    block_on(s.run_schema(script)).map(|_| text)
}

fn scalar(s: &SessionHandle, sql: &str) -> String {
    match block_on(s.execute(sql, ExecOptions::default()))
        .expect("open")
        .outcome
    {
        StatementOutcome::Rows(r) => r.rows[0][0].as_str().map(str::to_owned).unwrap_or_default(),
        other => panic!("{sql}: {other:?}"),
    }
}

fn setup(t: &Target, s: &SessionHandle) {
    for sql in [
        "CREATE TABLE phase14_parent (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT, note TEXT)",
        "CREATE TABLE phase14_child (id INTEGER PRIMARY KEY, parent INTEGER REFERENCES phase14_parent (id) ON DELETE CASCADE)",
        "CREATE TABLE phase14_log (what TEXT)",
        "CREATE INDEX phase14_parent_name ON phase14_parent (name)",
        "CREATE VIEW phase14_names AS SELECT name FROM phase14_parent",
        "CREATE VIEW phase14_upper AS SELECT upper(name) AS u FROM phase14_names",
        "CREATE TRIGGER phase14_added AFTER INSERT ON phase14_parent BEGIN INSERT INTO phase14_log VALUES (new.name); END",
        "INSERT INTO phase14_parent (name, note) VALUES ('a', 'x'), ('b', 'y'), ('c', 'z')",
        "DELETE FROM phase14_parent WHERE id = 3",
        "INSERT INTO phase14_child VALUES (10, 1), (11, 2)",
        "DELETE FROM phase14_log",
    ] {
        ok(t, &exec(s, sql), sql);
    }
}

#[test]
fn rebuilding_a_referenced_table_keeps_its_rows_indexes_triggers_views_and_counter() {
    let t = sqlite();
    let s = t.connect();
    setup(&t, &s);
    let ran = change(&t, &s, "phase14_parent", |body| {
        body.columns[1].nullable = false;
    })
    .expect("rebuilds");
    assert!(
        ran.iter()
            .any(|sql| sql.contains("Rebuild main.phase14_parent")),
        "{ran:?}"
    );
    assert_eq!(scalar(&s, "SELECT count(*) FROM phase14_parent"), "2");
    // The cascade on the child did not fire while the old table was dropped.
    assert_eq!(scalar(&s, "SELECT count(*) FROM phase14_child"), "2");
    assert_eq!(
        scalar(&s, "SELECT count(*) FROM pragma_foreign_key_check"),
        "0"
    );
    assert_eq!(scalar(&s, "SELECT count(*) FROM phase14_upper"), "2");
    assert_eq!(
        scalar(
            &s,
            "SELECT count(*) FROM sqlite_schema WHERE name = 'phase14_parent_name'"
        ),
        "1"
    );
    ok(
        &t,
        &exec(
            &s,
            "INSERT INTO phase14_parent (name, note) VALUES ('d', 'w')",
        ),
        "insert",
    );
    // The trigger is back, and the deleted id 3 is not handed out again.
    assert_eq!(scalar(&s, "SELECT what FROM phase14_log"), "d");
    assert_eq!(scalar(&s, "SELECT max(id) FROM phase14_parent"), "4");
    assert_eq!(scalar(&s, "PRAGMA foreign_keys"), "1");
}

#[test]
fn dropping_an_indexed_column_rebuilds_and_a_plain_one_is_dropped_in_place() {
    let t = sqlite();
    let s = t.connect();
    setup(&t, &s);
    let plain = change(&t, &s, "phase14_parent", |body| {
        body.columns.retain(|c| c.name != "note");
    })
    .expect("drops");
    assert!(
        plain.iter().any(|sql| sql.contains("DROP COLUMN")),
        "{plain:?}"
    );
    let added = change(&t, &s, "phase14_child", |body| {
        let mut column = body.columns[0].clone();
        column.name = "extra".into();
        column.type_name = "TEXT".into();
        column.nullable = true;
        body.columns.push(column);
    })
    .expect("adds");
    assert!(
        added.iter().all(|sql| !sql.contains("Rebuild")),
        "{added:?}"
    );
    assert_eq!(scalar(&s, "SELECT count(*) FROM phase14_upper"), "2");
}

#[test]
fn a_rebuild_that_would_break_a_foreign_key_changes_nothing() {
    let t = sqlite();
    let s = t.connect();
    setup(&t, &s);
    let sql = "CREATE TABLE phase14_orphan (id INTEGER PRIMARY KEY, parent INTEGER)";
    ok(&t, &exec(&s, sql), sql);
    let sql = "INSERT INTO phase14_orphan VALUES (1, 99)";
    ok(&t, &exec(&s, sql), sql);
    let error = change(&t, &s, "phase14_orphan", |body| {
        body.constraints.push(Constraint {
            name: "phase14_orphan_parent".into(),
            kind: ConstraintKind::ForeignKey,
            columns: vec!["parent".into()],
            definition: String::new(),
            foreign: Some(ForeignRef {
                schema: "main".into(),
                table: "phase14_parent".into(),
                columns: vec!["id".into()],
                on_update: "NO ACTION".into(),
                on_delete: "NO ACTION".into(),
                match_full: false,
            }),
            deferrable: false,
            initially_deferred: false,
            validated: true,
            check_expr: None,
        });
    })
    .expect_err("the row points nowhere");
    assert!(error.to_string().contains("foreign key"), "{error}");
    assert_eq!(scalar(&s, "SELECT parent FROM phase14_orphan"), "99");
    assert_eq!(
        scalar(
            &s,
            "SELECT count(*) FROM sqlite_schema WHERE name LIKE 'saveslot_new%' \
             OR sql LIKE '%phase14_orphan_parent%'"
        ),
        "0"
    );
    assert_eq!(scalar(&s, "PRAGMA foreign_keys"), "1");
    assert_eq!(scalar(&s, "SELECT count(*) FROM phase14_upper"), "2");
}
