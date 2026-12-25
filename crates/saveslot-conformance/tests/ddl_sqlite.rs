//! SQLite's table rebuild (Phase 14f) on a real file: what it must keep, and what it must refuse.

use saveslot_conformance::{Target, block_on, exec, ok, targets};
use saveslot_core::{EngineKind, ExecOptions, SchemaError, StatementOutcome};
use saveslot_model::{
    Body, Constraint, ConstraintKind, DatabaseModel, ForeignRef, Level, TableBody,
};
use saveslot_pg::SessionHandle;
use saveslot_schema::{
    Change, DdlFile, DdlOptions, DiffOptions, Migration, Side, TableDraft, describe_change, diff,
    migration, read_ddl,
};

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

/// The model of a file that holds `sql`.
fn file(t: &Target, sql: &str) -> DatabaseModel {
    let file = DdlFile {
        name: "t.sql".into(),
        text: sql.to_owned(),
    };
    let read = read_ddl(EngineKind::Sqlite, t.database(), None, &[file]);
    assert_eq!(read.reports, [], "{sql}");
    read.model
}

fn differences(from: &DatabaseModel, to: &DatabaseModel) -> Vec<Change> {
    let side = |model| Side {
        model,
        engine: EngineKind::Sqlite,
    };
    diff(side(from), side(to), &DiffOptions::default()).expect("comparable")
}

fn described(from: &DatabaseModel, to: &DatabaseModel) -> Vec<String> {
    differences(from, to).iter().map(describe_change).collect()
}

/// Runs what a comparison ticks at the start, and gives back its script.
fn migrate(s: &SessionHandle, from: &DatabaseModel, to: &DatabaseModel) -> String {
    let side = |model| Side {
        model,
        engine: EngineKind::Sqlite,
    };
    let script = Migration::new(differences(from, to))
        .script(side(from), side(to), &DdlOptions::default())
        .expect("writable");
    let text = script.iter().map(|s| format!("{};\n", s.sql)).collect();
    block_on(s.run_schema(script)).expect("runs");
    text
}

/// Every way a key is written that decides whether it can hold NULL.
const KEYS: [&str; 14] = [
    "(a TEXT PRIMARY KEY, b TEXT)",
    "(a TEXT NOT NULL PRIMARY KEY, b TEXT)",
    "(a TEXT PRIMARY KEY, b TEXT) WITHOUT ROWID",
    "(a TEXT PRIMARY KEY, b TEXT) STRICT",
    "(a INTEGER PRIMARY KEY, b TEXT)",
    "(a INTEGER, b TEXT, PRIMARY KEY (a))",
    "(a INTEGER, b TEXT, PRIMARY KEY (a DESC))",
    // Not the rowid, a quirk SQLite keeps for old files.
    "(a INTEGER PRIMARY KEY DESC, b TEXT)",
    "(a INTEGER PRIMARY KEY DESC, b TEXT) STRICT",
    "(a INTEGER PRIMARY KEY DESC, b TEXT) WITHOUT ROWID",
    "(a INT PRIMARY KEY, b TEXT)",
    "(a INTEGER, b TEXT, PRIMARY KEY (a, b))",
    "(a INTEGER NOT NULL, b TEXT, PRIMARY KEY (a, b))",
    "(a INTEGER, b TEXT, PRIMARY KEY (a, b)) STRICT",
];

#[test]
fn the_model_knows_which_keys_take_a_null() {
    for key in KEYS {
        let t = sqlite();
        let s = t.connect();
        let sql = format!("CREATE TABLE phase17_t {key}");
        ok(&t, &exec(&s, &sql), &sql);
        // Refused, given a number instead, or kept.
        exec(&s, "INSERT INTO phase17_t VALUES (NULL, 'x')");
        let holds = scalar(&s, "SELECT count(*) FROM phase17_t WHERE a IS NULL") == "1";
        for model in [read(&t, &s), file(&t, &sql)] {
            let Body::Table(body) = &model.schemas[0].objects[0].body else {
                panic!("{key}: not a table");
            };
            assert_eq!(body.takes_null(&body.columns[0]), holds, "{key}");
        }
    }
}

#[test]
fn a_key_reads_the_same_from_a_file_and_from_the_database() {
    for key in KEYS {
        let t = sqlite();
        let s = t.connect();
        let sql = format!("CREATE TABLE phase17_t {key}");
        ok(&t, &exec(&s, &sql), &sql);
        let (live, file) = (read(&t, &s), file(&t, &sql));
        assert_eq!(described(&live, &file), Vec::<String>::new(), "{key}");
        assert_eq!(described(&file, &live), Vec::<String>::new(), "{key}");
    }
}

#[test]
fn a_not_null_that_only_one_side_has_on_a_key_is_listed_and_the_rebuild_follows_the_target() {
    let t = sqlite();
    let s = t.connect();
    let sql = "CREATE TABLE phase17_t (code TEXT NOT NULL PRIMARY KEY, n INTEGER)";
    ok(&t, &exec(&s, sql), sql);
    let loose = "CREATE TABLE phase17_t (code TEXT PRIMARY KEY, n INTEGER DEFAULT 1)";
    let (live, wanted) = (read(&t, &s), file(&t, loose));
    let found = described(&live, &wanted);
    assert!(
        found
            .iter()
            .any(|c| c.contains("column code (nullability)")),
        "{found:?}"
    );
    migrate(&s, &live, &wanted);
    let written = scalar(&s, "SELECT sql FROM sqlite_schema WHERE name = 'phase17_t'");
    assert!(!written.contains("NOT NULL"), "{written}");
    assert_eq!(described(&read(&t, &s), &wanted), Vec::<String>::new());

    // Two files are told apart too.
    let strict = file(&t, sql);
    let bare = file(
        &t,
        "CREATE TABLE phase17_t (code TEXT PRIMARY KEY, n INTEGER)",
    );
    assert_eq!(described(&strict, &bare).len(), 1);
    assert_eq!(described(&bare, &strict).len(), 1);
}

#[test]
fn a_key_that_holds_a_null_is_not_made_not_null_without_a_warning() {
    let t = sqlite();
    let s = t.connect();
    for sql in [
        "CREATE TABLE phase17_t (code TEXT PRIMARY KEY)",
        "INSERT INTO phase17_t VALUES (NULL)",
    ] {
        ok(&t, &exec(&s, sql), sql);
    }
    let live = read(&t, &s);
    for wanted in [
        "CREATE TABLE phase17_t (code TEXT NOT NULL PRIMARY KEY)",
        "CREATE TABLE phase17_t (code TEXT PRIMARY KEY) STRICT",
        "CREATE TABLE phase17_t (code TEXT PRIMARY KEY) WITHOUT ROWID",
    ] {
        let changes = differences(&live, &file(&t, wanted));
        let warned = |c: &Change| {
            let why = c.destructive.as_deref().unwrap_or_default();
            why.contains("NOT NULL on code fails if it holds NULLs")
        };
        assert!(changes.iter().any(warned), "{wanted}: {changes:?}");
        // What has a warning is not ticked.
        let at = changes.iter().position(warned).expect("just seen");
        assert!(!Migration::new(changes).is_ticked(at), "{wanted}");
    }
}

#[test]
fn a_table_made_from_another_has_the_not_null_of_its_source_and_no_more() {
    let t = sqlite();
    let s = t.connect();
    let sql = "CREATE TABLE phase17_t (code TEXT PRIMARY KEY, n INTEGER)";
    ok(&t, &exec(&s, sql), sql);
    let live = read(&t, &s);
    let mut empty = live.clone();
    empty.schemas[0].objects.clear();
    let new = sqlite();
    let other = new.connect();
    let script = migrate(&other, &empty, &live);
    assert!(!script.contains("NOT NULL"), "{script}");
}

#[test]
fn a_rebuild_keeps_a_descending_integer_key_that_is_not_the_rowid() {
    let t = sqlite();
    let s = t.connect();
    for sql in [
        "CREATE TABLE phase17_t (a INTEGER PRIMARY KEY DESC, b TEXT)",
        "INSERT INTO phase17_t VALUES (NULL, 'x')",
    ] {
        ok(&t, &exec(&s, sql), sql);
    }
    let live = read(&t, &s);
    let wanted = file(
        &t,
        "CREATE TABLE phase17_t (a INTEGER PRIMARY KEY DESC, b TEXT DEFAULT 'y')",
    );
    migrate(&s, &live, &wanted);
    assert_eq!(
        scalar(&s, "SELECT count(*) FROM phase17_t WHERE a IS NULL"),
        "1"
    );
    assert_eq!(described(&read(&t, &s), &wanted), Vec::<String>::new());
}

#[test]
fn a_null_in_a_descending_integer_key_survives_a_rename_of_the_column() {
    for reference in ["", " REFERENCES phase17_p (id)"] {
        let t = sqlite();
        let s = t.connect();
        for sql in [
            "CREATE TABLE phase17_p (id INTEGER PRIMARY KEY)".to_owned(),
            format!("CREATE TABLE phase17_t (a INTEGER PRIMARY KEY DESC{reference}, b TEXT)"),
            "INSERT INTO phase17_t VALUES (NULL, 'x')".to_owned(),
        ] {
            ok(&t, &exec(&s, &sql), &sql);
        }
        let schema = read(&t, &s).schemas.remove(0);
        let mut form = TableDraft::modify(EngineKind::Sqlite, t.database(), schema, "phase17_t")
            .expect("a table");
        form.rename_column(0, "z");
        let script = form.statements().expect("writable");
        assert_eq!(script.len(), 1, "{script:?}");
        block_on(s.run_schema(script)).expect("renames");
        let kept = "SELECT count(*) FROM phase17_t WHERE z IS NULL AND b = 'x'";
        assert_eq!(scalar(&s, kept), "1");
    }
}

#[test]
fn a_default_that_is_ticked_does_not_drop_a_column_that_is_not() {
    let t = sqlite();
    let s = t.connect();
    for sql in [
        "CREATE TABLE phase17_t (a TEXT, b TEXT, c TEXT)",
        "INSERT INTO phase17_t VALUES ('1', '2', 'kept')",
    ] {
        ok(&t, &exec(&s, sql), sql);
    }
    let live = read(&t, &s);
    let wanted = file(&t, "CREATE TABLE phase17_t (a TEXT, b TEXT DEFAULT 'x')");
    // Dropping `c` loses data, so it starts unticked.
    migrate(&s, &live, &wanted);
    assert_eq!(scalar(&s, "SELECT c FROM phase17_t"), "kept");
    assert_eq!(
        described(&read(&t, &s), &wanted),
        ["Change table phase17_t: drop column c"]
    );
}
