use saveslot_core::SchemaStatement;

use super::*;
use crate::{DdlFile, DdlOptions, DiffOptions, Migration, describe_change, diff, read_ddl, script};

fn model(engine: EngineKind, sql: &str) -> DatabaseModel {
    let file = DdlFile {
        name: "t.sql".into(),
        text: sql.to_owned(),
    };
    let schema = engine.is_mysql_family().then_some("db");
    let read = read_ddl(engine, "db", schema, &[file]);
    assert_eq!(read.reports, [], "{sql}");
    read.model
}

fn body(sql: &str) -> TableBody {
    let model = model(EngineKind::Sqlite, sql);
    match &model.schemas[0].objects[0].body {
        Body::Table(t) => t.clone(),
        other => panic!("not a table: {other:?}"),
    }
}

/// SQLite's `old` with `ops` made to it.
fn with(old: &str, new: &str, ops: &[AlterOp]) -> Result<TableBody, String> {
    let ops: Vec<&AlterOp> = ops.iter().collect();
    table_with("main.t", EngineKind::Sqlite, &body(old), &body(new), &ops)
        .map_err(|e| e.to_string())
}

fn names(t: &TableBody) -> Vec<&str> {
    t.columns.iter().map(|c| c.name.as_str()).collect()
}

fn add(name: &str) -> AlterOp {
    AlterOp::AddColumn(name.into())
}

fn drop(name: &str) -> AlterOp {
    AlterOp::DropColumn(name.into())
}

fn alter(name: &str, change: ColumnChange) -> AlterOp {
    AlterOp::AlterColumn {
        name: name.into(),
        changes: vec![change],
    }
}

/// The script with only the changes whose words contain one of `ticks`, and what they need.
fn ticked(
    engine: EngineKind,
    from: &str,
    to: &str,
    ticks: &[&str],
) -> Result<(Vec<String>, Vec<SchemaStatement>), DdlError> {
    let (left, right) = (model(engine, from), model(engine, to));
    let side = |model| Side { model, engine };
    let changes = diff(side(&left), side(&right), &DiffOptions::default()).expect("comparable");
    let mut m = Migration::new(changes);
    for i in 0..m.changes().len() {
        m.set(i, false);
    }
    for tick in ticks {
        let at = m
            .changes()
            .iter()
            .position(|c| describe_change(c).contains(tick));
        let words: Vec<String> = m.changes().iter().map(describe_change).collect();
        m.set(at.unwrap_or_else(|| panic!("{tick} in {words:?}")), true);
    }
    let words = m.ticked_changes().iter().map(describe_change).collect();
    let script = m.script(side(&left), side(&right), &DdlOptions::default())?;
    Ok((words, script))
}

fn text(engine: EngineKind, from: &str, to: &str, ticks: &[&str]) -> String {
    let (_, script) = ticked(engine, from, to, ticks).expect("writable");
    let sql: Vec<&str> = script.iter().map(|s| s.sql.as_str()).collect();
    sql.join(";\n")
}

// ---- the table -----------------------------------------------------------------------------------

const OLD: &str = "CREATE TABLE t (a TEXT, b TEXT, c TEXT, CONSTRAINT k CHECK (a <> ''));
                   CREATE INDEX i ON t (c);";
const NEW: &str = "CREATE TABLE t (d TEXT, b TEXT NOT NULL DEFAULT 'x', a TEXT, e TEXT,
                   CONSTRAINT k CHECK (d <> '')); CREATE INDEX j ON t (e);";

#[test]
fn no_change_leaves_the_old_table_and_every_change_makes_the_new_one() {
    assert_eq!(with(OLD, NEW, &[]).expect("fits"), body(OLD));
    let ops = [
        AlterOp::DropConstraint("k".into()),
        AlterOp::DropIndex("i".into()),
        drop("c"),
        add("d"),
        add("e"),
        AlterOp::AlterColumn {
            name: "b".into(),
            changes: vec![ColumnChange::Nullability, ColumnChange::Default],
        },
        AlterOp::ReorderColumns,
        AlterOp::AddConstraint("k".into()),
        AlterOp::AddIndex("j".into()),
    ];
    let t = with(OLD, NEW, &ops).expect("fits");
    let new = body(NEW);
    assert_eq!(t.columns, new.columns);
    assert_eq!(t.constraints, new.constraints);
    assert_eq!(t.indexes, new.indexes);
}

#[test]
fn a_ticked_default_leaves_the_other_columns_alone() {
    let new = "CREATE TABLE t (a TEXT, b TEXT DEFAULT 'x')";
    let t = with(OLD, new, &[alter("b", ColumnChange::Default)]).expect("fits");
    assert_eq!(names(&t), ["a", "b", "c"]);
    assert_eq!(t.columns[1].default.as_deref(), Some("'x'"));
    assert_eq!(t.constraints, body(OLD).constraints);
    assert_eq!(t.indexes, body(OLD).indexes);
}

#[test]
fn a_new_column_goes_after_the_one_before_it_that_is_there() {
    assert_eq!(
        names(&with(OLD, NEW, &[add("d")]).expect("fits")),
        ["d", "a", "b", "c"]
    );
    assert_eq!(
        names(&with(OLD, NEW, &[add("e")]).expect("fits")),
        ["a", "e", "b", "c"]
    );
    let order = with(OLD, NEW, &[AlterOp::ReorderColumns]).expect("fits");
    assert_eq!(names(&order), ["b", "a", "c"]);
}

#[test]
fn what_reads_a_column_that_is_not_there_is_refused_by_name() {
    let index = with(OLD, NEW, &[AlterOp::AddIndex("j".into())]).unwrap_err();
    assert_eq!(
        index,
        "main.t: index j uses column e. Also tick \"add column e\"."
    );
    let gone = with(OLD, NEW, &[drop("c")]).unwrap_err();
    assert_eq!(
        gone,
        "main.t: index i uses column c, which is dropped. Also tick \"drop index i\"."
    );
    let twice = with(OLD, NEW, &[add("d"), AlterOp::AddConstraint("k".into())]).unwrap_err();
    assert_eq!(
        twice,
        "main.t: the old k is still there. Also tick \"drop constraint k\"."
    );
}

#[test]
fn a_column_holds_null_as_the_side_its_change_comes_from_says() {
    let old = "CREATE TABLE t (a TEXT, b TEXT, PRIMARY KEY (a)) STRICT";
    let new = "CREATE TABLE t (a TEXT, b TEXT, PRIMARY KEY (a))";
    // STRICT was what kept NULL out of the key.
    let t = with(old, new, &[AlterOp::TableOptions]).expect("fits");
    assert!(!t.strict && !t.takes_null(&t.columns[0]));
    let both = [AlterOp::TableOptions, alter("a", ColumnChange::Nullability)];
    let t = with(old, new, &both).expect("fits");
    assert!(t.takes_null(&t.columns[0]));
    // The other way round it cannot stay as it is.
    let error = with(new, old, &[AlterOp::TableOptions]).unwrap_err();
    assert!(
        error.contains("column a could no longer hold NULL"),
        "{error}"
    );
}

#[test]
fn a_table_without_rowid_is_not_left_without_a_key() {
    let old = "CREATE TABLE t (a TEXT NOT NULL, b TEXT NOT NULL, CONSTRAINT p PRIMARY KEY (a)) \
               WITHOUT ROWID";
    let new = "CREATE TABLE t (a TEXT NOT NULL, b TEXT NOT NULL, CONSTRAINT q PRIMARY KEY (b)) \
               WITHOUT ROWID";
    let error = with(old, new, &[AlterOp::DropConstraint("p".into())]).unwrap_err();
    assert_eq!(
        error,
        "main.t: a table WITHOUT ROWID needs a primary key. Also tick \"add constraint q\"."
    );
}

// ---- what a change needs -------------------------------------------------------------------------

#[test]
fn ticking_a_change_ticks_the_columns_it_reads_and_what_reads_a_column_that_goes() {
    let from = "CREATE TABLE t (a TEXT, c TEXT, CONSTRAINT k CHECK (c <> ''));
                CREATE INDEX i ON t (c);
                CREATE VIEW v AS SELECT c FROM t;
                CREATE TRIGGER r AFTER INSERT ON t BEGIN DELETE FROM t WHERE c = new.c; END;";
    let to = "CREATE TABLE t (a TEXT, d TEXT, CONSTRAINT n CHECK (d <> ''));
              CREATE INDEX i ON t (d);
              CREATE VIEW v AS SELECT d FROM t;";
    let words = |tick: &str| -> Vec<String> {
        let (words, _) = ticked(EngineKind::Sqlite, from, to, &[tick]).expect("writable");
        words
    };
    assert_eq!(
        words("add constraint n"),
        [
            "Change table t: add column d",
            "Change table t: add constraint n"
        ]
    );
    assert_eq!(
        words("add index i"),
        [
            "Change table t: drop index i",
            "Change table t: add column d",
            "Change table t: add index i"
        ]
    );
    // The index and the view are only replaced, so they are made again, with the column they read.
    assert_eq!(
        words("drop column c"),
        [
            "Drop trigger r on t",
            "Drop view v",
            "Change table t: drop constraint k",
            "Change table t: drop index i",
            "Change table t: drop column c",
            "Change table t: add column d",
            "Change table t: add index i",
            "Create view v",
        ]
    );
}

// ---- the statements ------------------------------------------------------------------------------

#[test]
fn a_sqlite_rebuild_makes_only_what_is_ticked() {
    let from = "CREATE TABLE t (a TEXT, b TEXT, c TEXT);
                CREATE INDEX i ON t (a);
                CREATE VIEW v AS SELECT a FROM t;
                CREATE TRIGGER r AFTER INSERT ON t BEGIN DELETE FROM t WHERE a = 'old'; END;";
    let to = "CREATE TABLE t (a TEXT NOT NULL, b TEXT DEFAULT 'x', d TEXT);
              CREATE INDEX i ON t (b);
              CREATE INDEX n ON t (b);
              CREATE VIEW v AS SELECT b FROM t;
              CREATE TRIGGER r AFTER INSERT ON t BEGIN DELETE FROM t WHERE a = 'new'; END;";
    let sql = text(EngineKind::Sqlite, from, to, &["column b (default)"]);
    assert!(
        sql.contains("(\n    \"a\" TEXT,\n    \"b\" TEXT DEFAULT 'x',\n    \"c\" TEXT\n)"),
        "{sql}"
    );
    assert!(sql.contains("SELECT rowid, \"a\", \"b\", \"c\""), "{sql}");
    assert!(
        sql.contains("INDEX \"main\".\"i\" ON \"t\" (\"a\")"),
        "{sql}"
    );
    assert!(
        sql.contains("VIEW \"main\".\"v\" AS SELECT a FROM t"),
        "{sql}"
    );
    assert!(sql.contains("a = 'old'"), "{sql}");
    for new in ["\"n\"", "'new'", "SELECT b", "\"d\"", "NOT NULL"] {
        assert!(!sql.contains(new), "{new} in {sql}");
    }
}

#[test]
fn a_view_that_is_not_ticked_comes_back_as_it_was_and_a_ticked_one_as_it_will_be() {
    let from = "CREATE TABLE t (a TEXT); CREATE VIEW gone AS SELECT a FROM t;
                CREATE VIEW v AS SELECT a FROM t;";
    let to = "CREATE TABLE t (a TEXT DEFAULT 'x'); CREATE VIEW v AS SELECT a, 1 FROM t;";
    let sql = text(EngineKind::Sqlite, from, to, &["column a", "Create view v"]);
    assert!(
        sql.contains("VIEW \"main\".\"gone\" AS SELECT a FROM t"),
        "{sql}"
    );
    assert!(
        sql.contains("VIEW \"main\".\"v\" AS SELECT a, 1 FROM t"),
        "{sql}"
    );
}

#[test]
fn a_new_sqlite_table_gets_only_the_foreign_keys_that_are_ticked() {
    let to = "CREATE TABLE p (id INTEGER PRIMARY KEY);
              CREATE TABLE t (x INTEGER, CONSTRAINT f FOREIGN KEY (x) REFERENCES p (id));";
    let alone = text(EngineKind::Sqlite, "", to, &["Create table t"]);
    assert!(!alone.contains("REFERENCES"), "{alone}");
    let both = text(EngineKind::Sqlite, "", to, &["add constraint f"]);
    assert!(both.contains("REFERENCES"), "{both}");
}

#[test]
fn a_mysql_column_is_added_after_one_that_is_there() {
    let from = "CREATE TABLE t (a int, z int) ENGINE=InnoDB;";
    let to = "CREATE TABLE t (a int, b int, c int, z int) ENGINE=InnoDB;";
    for engine in [EngineKind::MySql, EngineKind::MariaDb] {
        let sql = text(engine, from, to, &["add column c"]);
        assert!(sql.contains("AFTER `a`"), "{sql}");
    }
}

#[test]
fn a_mysql_column_made_again_gets_its_old_index_back_when_that_is_not_ticked() {
    let from = "CREATE TABLE t (a int, g int GENERATED ALWAYS AS (a + 1) VIRTUAL, KEY i (g));";
    let to = "CREATE TABLE t (a int, g int GENERATED ALWAYS AS (a + 2) VIRTUAL, KEY i (g, a));";
    for engine in [EngineKind::MySql, EngineKind::MariaDb] {
        let sql = text(engine, from, to, &["column g"]);
        assert!(sql.contains("ADD KEY `i` (`g`)"), "{sql}");
    }
}

#[test]
fn a_mysql_foreign_key_replaces_the_index_it_is_called_like() {
    let from = "CREATE TABLE p (id int PRIMARY KEY); CREATE TABLE t (x int, KEY f (x));";
    let to = "CREATE TABLE p (id int PRIMARY KEY); CREATE TABLE t (x int,
              CONSTRAINT f FOREIGN KEY (x) REFERENCES p (id));";
    for engine in [EngineKind::MySql, EngineKind::MariaDb] {
        let (words, _) = ticked(engine, from, to, &["add constraint f"]).expect("writable");
        // The key brings an index of its name, so that one goes with it or stays with it.
        assert_eq!(
            words,
            [
                "Change table t: drop index f",
                "Change table t: add constraint f"
            ]
        );
    }
}

#[test]
fn a_mysql_column_goes_with_the_index_of_its_foreign_key() {
    let from = "CREATE TABLE p (id int PRIMARY KEY); CREATE TABLE t (a int, x int, KEY f (x),
                CONSTRAINT f FOREIGN KEY (x) REFERENCES p (id));";
    let to = "CREATE TABLE p (id int PRIMARY KEY); CREATE TABLE t (a int);";
    for engine in [EngineKind::MySql, EngineKind::MariaDb] {
        let (words, _) = ticked(engine, from, to, &["drop column x"]).expect("writable");
        assert_eq!(
            words,
            [
                "Change table t: drop constraint f",
                "Change table t: drop column x"
            ]
        );
    }
}

#[test]
fn a_column_ticks_the_type_and_sequence_it_uses_and_they_outlive_it() {
    let none = "CREATE TABLE t (a int);";
    let used = "CREATE TYPE e AS ENUM ('x'); CREATE SEQUENCE q;
                CREATE TABLE t (a int, b e, c bigint DEFAULT nextval('q'::regclass));";
    for engine in [EngineKind::Postgres, EngineKind::Cockroach] {
        let words = |from, to, tick| ticked(engine, from, to, &[tick]).expect("writable").0;
        assert_eq!(
            words(none, used, "add column b"),
            ["Create type e", "Change table t: add column b"]
        );
        assert_eq!(
            words(none, used, "add column c"),
            ["Create sequence q", "Change table t: add column c"]
        );
        assert_eq!(
            words(used, none, "Drop type e"),
            ["Change table t: drop column b", "Drop type e"]
        );
        assert_eq!(
            words(used, none, "Drop sequence q"),
            ["Change table t: drop column c", "Drop sequence q"]
        );
    }
}

#[test]
fn a_new_table_ticks_the_type_of_its_columns_and_a_trigger_its_function() {
    let from = "CREATE TABLE t (a int);";
    let to = "CREATE TYPE e AS ENUM ('x'); CREATE TABLE t (a int); CREATE TABLE u (b e[]);
              CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$;
              CREATE TRIGGER g BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION f();";
    let words = |from, to, tick| {
        let ticked = ticked(EngineKind::Postgres, from, to, &[tick]);
        ticked.expect("writable").0
    };
    assert_eq!(
        words(from, to, "Create table u"),
        ["Create type e", "Create table u"]
    );
    assert_eq!(
        words(from, to, "Create trigger g on t"),
        ["Create function f", "Create trigger g on t"]
    );
    assert_eq!(
        words(to, from, "Drop type e"),
        ["Drop table u", "Drop type e"]
    );
    assert_eq!(
        words(to, from, "Drop function f"),
        ["Drop trigger g on t", "Drop function f"]
    );
}

#[test]
fn a_postgres_column_made_again_gets_back_what_was_on_it_and_no_more() {
    let from = "CREATE TABLE t (a integer, g integer GENERATED ALWAYS AS (a + 1) STORED,
                CONSTRAINT u UNIQUE (g)); CREATE INDEX i ON t (g);";
    let to = "CREATE TABLE t (a integer, g integer GENERATED ALWAYS AS (a + 2) STORED);
              CREATE INDEX i ON t (g, a);";
    let sql = text(EngineKind::Postgres, from, to, &["column g"]);
    assert!(sql.contains("ADD CONSTRAINT \"u\" UNIQUE (\"g\")"), "{sql}");
    assert!(sql.contains("ON \"public\".\"t\" (\"g\")"), "{sql}");
}

#[test]
fn replacing_a_type_converts_a_column_whose_own_change_is_not_ticked() {
    let from = "CREATE TYPE e AS ENUM ('a', 'b'); CREATE TABLE t (x e DEFAULT 'a');";
    let to = "CREATE TYPE e AS ENUM ('b', 'a'); CREATE TABLE t (x text DEFAULT 'z');";
    let sql = text(EngineKind::Postgres, from, to, &["drop the replaced type"]);
    assert!(
        sql.contains("ALTER COLUMN \"x\" TYPE \"public\".\"e\""),
        "{sql}"
    );
    assert!(sql.contains("SET DEFAULT 'a'"), "{sql}");
    assert!(!sql.contains("'z'"), "{sql}");
}

#[test]
fn a_script_of_changes_without_what_they_need_is_an_error_and_not_a_guess() {
    let (from, to) = (
        model(EngineKind::Sqlite, "CREATE TABLE t (a TEXT)"),
        model(
            EngineKind::Sqlite,
            "CREATE TABLE t (a TEXT, d TEXT, CONSTRAINT k CHECK (d <> ''))",
        ),
    );
    let side = |model| Side {
        model,
        engine: EngineKind::Sqlite,
    };
    let mut changes = diff(side(&from), side(&to), &DiffOptions::default()).expect("comparable");
    changes.retain(|c| describe_change(c).contains("add constraint"));
    let error = script(&changes, side(&from), side(&to), &DdlOptions::default()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "main.t: constraint k uses column d. Also tick \"add column d\"."
    );
}

// ---- replacing -----------------------------------------------------------------------------------

/// The changes ticked by default after unticking those whose words are in `off`, and the script.
fn by_default(engine: EngineKind, from: &str, to: &str, off: &[&str]) -> (Vec<String>, String) {
    let (left, right) = (model(engine, from), model(engine, to));
    let side = |model| Side { model, engine };
    let changes = diff(side(&left), side(&right), &DiffOptions::default()).expect("comparable");
    let mut m = Migration::new(changes);
    for off in off {
        let at = m.changes().iter().position(|c| describe_change(c) == *off);
        m.set(at.unwrap_or_else(|| panic!("no {off}")), false);
    }
    let script = m
        .script(side(&left), side(&right), &DdlOptions::default())
        .expect("writable");
    let sql: Vec<&str> = script.iter().map(|s| s.sql.as_str()).collect();
    (
        m.ticked_changes().iter().map(describe_change).collect(),
        sql.join(";\n"),
    )
}

/// `t` with a view and a trigger that read `column`, and an index on it.
fn read_by_all(engine: EngineKind, columns: &str, column: &str) -> String {
    let trigger = if engine == EngineKind::Sqlite {
        format!(
            "CREATE TRIGGER tr AFTER INSERT ON t WHEN new.{column} IS NOT NULL
             BEGIN DELETE FROM t WHERE a = 0; END;"
        )
    } else {
        format!(
            "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$;
             CREATE TRIGGER tr AFTER INSERT ON t FOR EACH ROW WHEN (new.{column} IS NOT NULL)
             EXECUTE FUNCTION f();"
        )
    };
    format!(
        "CREATE TABLE t ({columns}); CREATE INDEX i ON t ({column});
         CREATE VIEW v AS SELECT a, {column} AS z FROM t; {trigger}"
    )
}

#[test]
fn a_column_of_a_servers_key_is_not_null_as_long_as_the_key_is_there() {
    let from = "CREATE TABLE t (a int NOT NULL, b int, CONSTRAINT p PRIMARY KEY (a));";
    let to = "CREATE TABLE t (a int, b int NOT NULL, CONSTRAINT p PRIMARY KEY (b));";
    for engine in [
        EngineKind::Postgres,
        EngineKind::Cockroach,
        EngineKind::MySql,
        EngineKind::MariaDb,
    ] {
        let (words, script) = by_default(engine, from, to, &[]);
        assert_eq!(words, [""; 0], "{engine:?}: {script}");
        let key = "add constraint";
        let (words, _) = ticked(engine, from, to, &[key]).expect("writable");
        assert_eq!(words.len(), 3, "{engine:?}: {words:?}");
        assert!(words[1].contains("column b (nullability)"), "{words:?}");
    }
}

#[test]
fn a_foreign_key_ticks_the_types_of_the_columns_it_joins() {
    let from = "CREATE TABLE p (id text, CONSTRAINT k UNIQUE (id)); CREATE TABLE t (x text);";
    let to = "CREATE TABLE p (id bigint, CONSTRAINT k UNIQUE (id));
              CREATE TABLE t (x bigint, CONSTRAINT f FOREIGN KEY (x) REFERENCES p (id));";
    let (words, _) =
        ticked(EngineKind::Postgres, from, to, &["add constraint f"]).expect("writable");
    assert_eq!(
        words,
        [
            "Change table p: column id (type)",
            "Change table t: column x (type)",
            "Change table t: add constraint f"
        ]
    );
}

const REPLACING: [EngineKind; 3] = [
    EngineKind::Sqlite,
    EngineKind::Postgres,
    EngineKind::Cockroach,
];

#[test]
fn what_would_read_a_column_that_starts_unticked_stays_as_it_is() {
    for engine in REPLACING {
        let from = read_by_all(engine, "a INTEGER, b TEXT, c TEXT", "c");
        let to = read_by_all(engine, "a INTEGER, b TEXT, c TEXT, d TEXT NOT NULL", "d");
        let (words, script) = by_default(engine, &from, &to, &[]);
        assert_eq!(words, [""; 0], "{engine:?}: {script}");
        assert_eq!(script, "");
    }
}

#[test]
fn unticking_a_column_leaves_what_would_read_it_as_it_is() {
    for engine in REPLACING {
        let from = read_by_all(engine, "a INTEGER, b TEXT, c TEXT", "c");
        let to = read_by_all(engine, "a INTEGER, b TEXT, c TEXT, d TEXT", "d");
        let (words, _) = by_default(engine, &from, &to, &[]);
        assert_eq!(words.len(), 7, "{engine:?}: {words:?}");
        let (words, script) = by_default(engine, &from, &to, &["Change table t: add column d"]);
        assert_eq!(words, [""; 0], "{engine:?}: {script}");
        // Either half of a replaced view takes the other along.
        for half in ["Drop view v", "Create view v"] {
            let (words, _) = by_default(engine, &from, &to, &[half]);
            assert!(!words.iter().any(|w| w.ends_with("view v")), "{words:?}");
            assert_eq!(words.len(), 5, "{engine:?}: {words:?}");
        }
    }
}

#[test]
fn a_changed_constraint_or_unique_index_stays_until_its_new_version_is_ticked() {
    let from = "CREATE TABLE t (a int, b int, c int, CONSTRAINT k CHECK (a > 0),
                CONSTRAINT p PRIMARY KEY (a)); CREATE UNIQUE INDEX i ON t (b);";
    let to = "CREATE TABLE t (a int, b int, c int, CONSTRAINT k CHECK (a > 1),
              CONSTRAINT p2 PRIMARY KEY (b)); CREATE UNIQUE INDEX i ON t (c);";
    for engine in [
        EngineKind::Sqlite,
        EngineKind::Postgres,
        EngineKind::Cockroach,
        EngineKind::MySql,
        EngineKind::MariaDb,
    ] {
        let (words, script) = by_default(engine, from, to, &[]);
        let dropped = words.iter().any(|w| w.contains(": drop "));
        assert!(!dropped, "{engine:?}: {words:?}\n{script}");
        let (words, _) = ticked(engine, from, to, &["drop index i"]).expect("writable");
        assert_eq!(
            words,
            [
                "Change table t: drop index i",
                "Change table t: add index i"
            ],
            "{engine:?}"
        );
    }
}

#[test]
fn a_view_that_is_the_same_on_both_sides_is_made_again_whatever_else_is_unticked() {
    // `v` reads `d` of `u`; the new `d` of `t` is another column.
    let views = "CREATE VIEW v AS SELECT x.a, y.d FROM t x JOIN u AS y ON x.a = y.a;";
    let from = format!("CREATE TABLE t (a int, c int4); CREATE TABLE u (a int, d int); {views}");
    let to = format!(
        "CREATE TABLE t (a int, c bigint, d int NOT NULL); CREATE TABLE u (a int, d int); {views}"
    );
    for engine in [EngineKind::Postgres, EngineKind::Cockroach] {
        let (words, _) = by_default(engine, &from, &to, &[]);
        assert_eq!(
            words,
            [
                "Drop view v",
                "Change table t: column c (type)",
                "Create view v"
            ],
            "{engine:?}"
        );
    }
}

#[test]
fn a_changed_view_goes_by_the_table_a_column_is_read_from() {
    let side = |t: &str, query: &str| {
        format!(
            "CREATE TABLE t (a int{t}); CREATE TABLE u (a int, d int);
             CREATE VIEW v AS SELECT {query};"
        )
    };
    let from = side("", "x.a FROM t x JOIN u y ON x.a = y.a");
    for (query, reads) in [
        ("x.a, y.d FROM t x JOIN u AS y ON x.a = y.a", false),
        ("t.a, u.d FROM t JOIN u ON t.a = u.a", false),
        ("t.a, u.d FROM t, u", false),
        ("x.a, x.d FROM t x JOIN u y ON x.a = y.a", true),
        ("t.a, t.d FROM t JOIN u ON t.a = u.a", true),
        // Nothing says whose column it is, so it may be the new one.
        ("t.a, d FROM t JOIN u ON t.a = u.a", true),
        (
            "z.a, z.d FROM (SELECT * FROM t) z JOIN u ON z.a = u.a",
            true,
        ),
    ] {
        let to = side(", d int NOT NULL", query);
        let (words, _) = by_default(EngineKind::Postgres, &from, &to, &[]);
        let expected: &[&str] = if reads {
            &[]
        } else {
            &["Drop view v", "Create view v"]
        };
        assert_eq!(words, expected, "{query}");
    }
}

// ---- what goes along with something else ---------------------------------------------------------

const ENGINES: [EngineKind; 5] = [
    EngineKind::Sqlite,
    EngineKind::Postgres,
    EngineKind::Cockroach,
    EngineKind::MySql,
    EngineKind::MariaDb,
];

#[test]
fn dropping_the_old_parent_detaches_a_partition_that_stays() {
    let parent = |name: &str| format!("CREATE TABLE {name} (a int) PARTITION BY LIST (a);");
    let child = |of: &str| format!("CREATE TABLE x PARTITION OF {of} FOR VALUES IN (1);");
    let from = parent("p1") + &child("p1");
    let plain = "CREATE TABLE x (a int);".to_owned();
    for to in [parent("p2") + &child("p2"), plain] {
        let script = text(
            EngineKind::Postgres,
            &from,
            &to,
            &["Drop partitioned table p1"],
        );
        let at = |sql: &str| {
            script
                .find(sql)
                .unwrap_or_else(|| panic!("{sql} in {script}"))
        };
        assert!(at("DETACH PARTITION \"public\".\"x\"") < at("DROP TABLE \"public\".\"p1\""));
    }
}

#[test]
fn a_table_that_is_made_again_gets_back_what_was_on_it() {
    let side = |scheme: &str| {
        format!(
            "CREATE FUNCTION fn() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN new; END $$;
             CREATE TABLE p (id int PRIMARY KEY);
             CREATE TABLE t (a int PRIMARY KEY, x int,
                             CONSTRAINT f FOREIGN KEY (x) REFERENCES p (id)) {scheme};
             CREATE TABLE c (y int, CONSTRAINT g FOREIGN KEY (y) REFERENCES t (a));
             CREATE SEQUENCE q OWNED BY t.a;
             CREATE TRIGGER r AFTER INSERT ON t FOR EACH ROW EXECUTE FUNCTION fn();
             CREATE POLICY o ON t USING (a > 0);
             CREATE VIEW v AS SELECT a FROM t;"
        )
    };
    let (from, to) = (side(""), side("PARTITION BY LIST (a)"));
    let (words, script) = by_default(EngineKind::Postgres, &from, &to, &[]);
    assert_eq!(words, [""; 0], "{script}");
    let script = text(EngineKind::Postgres, &from, &to, &["Drop table t"]);
    let (before, after) = script.split_once("CREATE TABLE").expect(&script);
    for gone in ["\"r\"", "\"o\"", "\"v\"", "\"f\"", "\"g\"", "OWNED BY NONE"] {
        assert!(before.contains(gone), "{gone} before the table: {script}");
    }
    for back in [
        "TRIGGER r",
        "POLICY o",
        "VIEW",
        "\"f\"",
        "\"g\"",
        "OWNED BY \"public\".\"t\".\"a\"",
    ] {
        assert!(after.contains(back), "{back} after the table: {script}");
    }
}

#[test]
fn a_constraint_or_unique_index_under_another_name_stays_until_the_new_one_is_ticked() {
    let from = "CREATE TABLE p (id int PRIMARY KEY);
                CREATE TABLE t (a int, b int, c int, d int, CONSTRAINT u_old UNIQUE (a),
                    CONSTRAINT c_old CHECK (b > 0),
                    CONSTRAINT f_old FOREIGN KEY (c) REFERENCES p (id));
                CREATE UNIQUE INDEX i_old ON t (d);";
    let named = from.replace("_old", "_new");
    let unnamed = "CREATE TABLE p (id int PRIMARY KEY);
                   CREATE TABLE t (a int, b int, c int, d int, UNIQUE (a), CHECK (b > 0),
                       FOREIGN KEY (c) REFERENCES p (id));
                   CREATE UNIQUE INDEX i_new ON t (d);";
    for engine in ENGINES {
        for to in [named.as_str(), unnamed] {
            let (words, script) = by_default(engine, from, to, &[]);
            assert_eq!(words, [""; 0], "{engine:?}: {script}");
            // One that the other side does not name is the same, except where a unique constraint is
            // an index, which always has a name.
            let olds: &[&str] = match to == unnamed {
                false => &["u_old", "c_old", "f_old", "i_old"],
                true if engine.is_mysql_family() || engine == EngineKind::Cockroach => {
                    &["u_old", "i_old"]
                }
                true => &["i_old"],
            };
            for old in olds {
                let (words, _) = ticked(engine, from, to, &[old]).expect("writable");
                let adds = words.iter().filter(|w| w.contains(": add ")).count();
                assert_eq!((words.len(), adds), (2, 1), "{engine:?}: {words:?}");
            }
        }
    }
}

#[test]
fn a_new_sqlite_table_has_its_foreign_key_whatever_the_types_are() {
    let from = "CREATE TABLE p (id TEXT PRIMARY KEY);";
    let to = "CREATE TABLE p (id INT PRIMARY KEY);
              CREATE TABLE t (x INT, CONSTRAINT f FOREIGN KEY (x) REFERENCES p (id));";
    let (words, script) = by_default(EngineKind::Sqlite, from, to, &[]);
    assert_eq!(
        words,
        ["Create table t", "Change table t: add constraint f"]
    );
    assert!(script.contains("REFERENCES"), "{script}");
}

#[test]
fn what_is_only_made_again_keeps_its_privileges_and_comment() {
    let side = |kind: &str| {
        format!("CREATE TABLE t (a int, c {kind}); CREATE VIEW v AS SELECT a, c FROM t;")
    };
    for engine in [EngineKind::Postgres, EngineKind::Cockroach] {
        let mut left = model(engine, &side("int4"));
        let mut right = model(engine, &side("bigint"));
        let view = |m: &mut DatabaseModel, comment: &str, grantee: &str| {
            let mut objects = m.schemas[0].objects.iter_mut();
            let v = objects.find(|o| o.meta.name == "v").expect("the view");
            v.meta.comment = Some(comment.into());
            v.meta.grants = vec![saveslot_model::Grant {
                grantee: grantee.into(),
                privilege: "SELECT".into(),
                grantable: false,
                column: None,
            }];
        };
        view(&mut left, "old", "reader");
        view(&mut right, "new", "writer");
        let side = |model| Side { model, engine };
        let script = |ignore_grants: bool, untick: &[&str]| {
            let options = DiffOptions {
                ignore_grants,
                ..DiffOptions::default()
            };
            let changes = diff(side(&left), side(&right), &options).expect("comparable");
            let mut m = Migration::new(changes);
            for word in untick {
                let at = m.changes().iter().position(|c| describe_change(c) == *word);
                m.set(at.expect("a row"), false);
            }
            let script = m.script(side(&left), side(&right), &DdlOptions::default());
            let sql: Vec<String> = script
                .expect("writable")
                .into_iter()
                .map(|s| s.sql)
                .collect();
            sql.join(";\n")
        };
        // Privileges are not compared, so nobody is told that they would go.
        let kept = script(true, &["Change view v: comment"]);
        assert!(kept.contains("DROP VIEW"), "{kept}");
        assert!(
            kept.contains("GRANT SELECT ON TABLE \"public\".\"v\" TO \"reader\""),
            "{kept}"
        );
        assert!(
            kept.contains("IS 'old'") && !kept.contains("writer"),
            "{kept}"
        );
        let both = "Change view v: comment, privileges";
        let kept = script(false, &[both]);
        assert!(
            kept.contains("\"reader\"") && !kept.contains("\"writer\""),
            "{kept}"
        );
        let changed = script(false, &[]);
        assert!(
            changed.contains("\"writer\"") && !changed.contains("\"reader\""),
            "{changed}"
        );
        assert_eq!(changed.matches("IS 'new'").count(), 1, "{changed}");
        assert_eq!(changed.matches("GRANT").count(), 1, "{changed}");
    }
}

#[test]
fn a_replaced_generated_column_keeps_an_index_that_only_mentions_it() {
    let side = |expr: &str| {
        format!(
            "CREATE TABLE t (a int, b int, g int GENERATED ALWAYS AS ({expr}) STORED);
             CREATE INDEX i ON t (a) WHERE g > 0;"
        )
    };
    let script = text(
        EngineKind::Postgres,
        &side("b + 1"),
        &side("b + 2"),
        &["column g"],
    );
    assert!(script.contains("CREATE INDEX \"i\""), "{script}");
}

#[test]
fn a_detach_is_ticked_with_the_triggers_it_takes() {
    let trigger = "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN new; \
                   END $$;";
    let on = |table: &str| {
        format!("CREATE TRIGGER r AFTER INSERT ON {table} FOR EACH ROW EXECUTE FUNCTION f();")
    };
    let parent = "CREATE TABLE p (a int) PARTITION BY LIST (a);";
    let part = "CREATE TABLE x PARTITION OF p FOR VALUES IN (1);";
    let from = format!("{trigger} {parent} {part} {} {}", on("p"), on("x"));
    let plain = format!("{trigger} CREATE TABLE x (a int);");
    let postgres = EngineKind::Postgres;
    let detach = "Change table x: detach from its parent";
    for tick in ["detach", "Drop trigger r on x"] {
        let (words, sql) = ticked(postgres, &from, &plain, &[tick]).expect("writable");
        assert_eq!(words, [detach, "Drop trigger r on x"]);
        // The server refuses to drop it while the table is attached, and has no such trigger after.
        assert_eq!(sql.len(), 1, "{sql:#?}");
    }
    let to = format!("{plain} {}", on("x"));
    let (words, sql) = ticked(postgres, &from, &to, &["detach"]).expect("writable");
    assert_eq!(
        words,
        [detach, "Drop trigger r on x", "Create trigger r on x"]
    );
    assert_eq!(sql.len(), 2, "{sql:#?}");
}

#[test]
fn a_detach_says_so_when_the_trigger_it_takes_is_not_listed_on_the_partition() {
    let from =
        "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN new; END $$;
                CREATE TABLE p (a int) PARTITION BY LIST (a);
                CREATE TABLE x PARTITION OF p FOR VALUES IN (1);
                CREATE TRIGGER r AFTER INSERT ON p FOR EACH ROW EXECUTE FUNCTION f();";
    let to = "CREATE TABLE x (a int);";
    let engine = EngineKind::Postgres;
    let (left, right) = (model(engine, from), model(engine, to));
    let side = |model| Side { model, engine };
    let changes = diff(side(&left), side(&right), &DiffOptions::default()).expect("comparable");
    let detach = changes
        .iter()
        .find(|c| describe_change(c).contains("detach"));
    let why = detach.and_then(|c| c.destructive.as_deref());
    assert_eq!(why, Some("x no longer has trigger r of its parent"));
}

#[test]
fn an_index_called_like_a_check_or_foreign_key_is_built_again_with_the_table() {
    let from = "CREATE TABLE p (id INTEGER PRIMARY KEY);
                CREATE TABLE t (a INT, b INT, CONSTRAINT f FOREIGN KEY (a) REFERENCES p (id),
                                CONSTRAINT k CHECK (a > 0));
                CREATE INDEX f ON t (a); CREATE INDEX k ON t (b);";
    let to = &from.replace("a > 0", "a > 1");
    let sql = text(EngineKind::Sqlite, from, to, &["add constraint k"]);
    for index in ["\"f\" ON \"t\" (\"a\")", "\"k\" ON \"t\" (\"b\")"] {
        assert!(sql.contains(index), "{sql}");
    }
}

#[test]
fn a_column_named_in_another_case_is_the_same_column() {
    for (engine, in_lower) in [
        (EngineKind::Sqlite, true),
        (EngineKind::MySql, true),
        (EngineKind::MariaDb, true),
        (EngineKind::Postgres, false),
    ] {
        let sql =
            "CREATE TABLE t (a int, b int, CONSTRAINT k CHECK (b > 0)); CREATE INDEX i ON t (a);";
        let left = model(engine, sql);
        let mut right = left.clone();
        for o in &mut right.schemas[0].objects {
            if let Body::Table(t) = &mut o.body {
                t.columns[0].name = "A".into();
                t.indexes[0].keys[0].expr = "A".into();
            }
        }
        let side = |model| Side { model, engine };
        let changes = diff(side(&left), side(&right), &DiffOptions::default());
        assert_eq!(
            changes.expect("comparable").is_empty(),
            in_lower,
            "{engine:?}"
        );
    }
}

/// The keys of every index as the driver for MySQL and MariaDB stores them.
fn as_the_driver_stores_them(model: &mut DatabaseModel) {
    for o in model.schemas.iter_mut().flat_map(|s| &mut s.objects) {
        let Body::Table(t) = &mut o.body else {
            continue;
        };
        for key in t.indexes.iter_mut().flat_map(|i| &mut i.keys) {
            key.expr = match key.expr.split_once('(') {
                Some((name, length)) => format!("`{name}`({length}"),
                None => format!("`{}`", key.expr),
            };
        }
    }
}

#[test]
fn a_mysql_key_keeps_its_column_whatever_its_case() {
    let from =
        "CREATE TABLE t (Id int NOT NULL, Name varchar(40), PRIMARY KEY (Id), KEY g (Name));";
    let to = |keys: &str| format!("CREATE TABLE t (id int NOT NULL, name varchar(40), {keys});");
    for engine in [EngineKind::MySql, EngineKind::MariaDb] {
        for (keys, wanted) in [
            ("PRIMARY KEY (id), KEY g (name)", None),
            (
                "PRIMARY KEY (id), KEY g (name), KEY i (name)",
                Some("ADD KEY `i` (`Name`)"),
            ),
            (
                "PRIMARY KEY (id), KEY g (name), UNIQUE KEY i (name(10) DESC, id)",
                Some("ADD UNIQUE KEY `i` (`Name`(10) DESC, `Id`)"),
            ),
            (
                "PRIMARY KEY (id), KEY g (name, id)",
                Some("ADD KEY `g` (`Name`, `Id`)"),
            ),
            (
                "PRIMARY KEY (id, name), KEY g (name)",
                Some("ADD PRIMARY KEY (`Id`, `Name`)"),
            ),
        ] {
            let (mut left, mut right) = (model(engine, from), model(engine, &to(keys)));
            as_the_driver_stores_them(&mut left);
            as_the_driver_stores_them(&mut right);
            let side = |model| Side { model, engine };
            let (left, right) = (side(&left), side(&right));
            let rows = diff(left, right, &DiffOptions::default()).expect("comparable");
            let script = script(&rows, left, right, &DdlOptions::default()).expect("writable");
            let sql: Vec<&str> = script.iter().map(|s| s.sql.as_str()).collect();
            match wanted {
                Some(wanted) => assert!(sql.concat().contains(wanted), "{wanted}: {sql:#?}"),
                None => assert_eq!(sql, [""; 0]),
            }
        }
    }
}

#[test]
fn a_mysql_unique_key_under_another_name_is_replaced_whichever_side_quotes_its_column() {
    let side = |key: &str| format!("CREATE TABLE t (a varchar(40), UNIQUE KEY {key});");
    let engine = EngineKind::MySql;
    for (from, to) in [("n (a)", "m (a)"), ("n (a)", "m (a(10))")] {
        for quoted in [[true, false], [false, true], [true, true]] {
            let mut models = [model(engine, &side(from)), model(engine, &side(to))];
            for (model, quoted) in models.iter_mut().zip(quoted) {
                if quoted {
                    as_the_driver_stores_them(model);
                }
            }
            let [left, right] = models.each_ref().map(|model| Side { model, engine });
            let rows = diff(left, right, &DiffOptions::default()).expect("comparable");
            let mut m = Migration::new(rows);
            for on in [false, true] {
                m.set(0, on);
                let ticked = m.ticked_changes().len();
                assert_eq!(ticked, if on { 2 } else { 0 }, "{quoted:?} {to}");
                let script = m.script(left, right, &DdlOptions::default());
                assert!(script.is_ok(), "{quoted:?} {to}: {script:?}");
            }
        }
    }
}
