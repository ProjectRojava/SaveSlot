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
    // The view is dropped only for the column, so it is made again, with the column it reads.
    assert_eq!(
        words("drop column c"),
        [
            "Drop trigger r",
            "Drop view v",
            "Change table t: drop constraint k",
            "Change table t: drop index i",
            "Change table t: drop column c",
            "Change table t: add column d",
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
fn a_mysql_foreign_key_may_be_called_like_the_index_that_stays() {
    let from = "CREATE TABLE p (id int PRIMARY KEY); CREATE TABLE t (x int, KEY f (x));";
    let to = "CREATE TABLE p (id int PRIMARY KEY); CREATE TABLE t (x int,
              CONSTRAINT f FOREIGN KEY (x) REFERENCES p (id));";
    for engine in [EngineKind::MySql, EngineKind::MariaDb] {
        let (words, _) = ticked(engine, from, to, &["add constraint f"]).expect("writable");
        assert_eq!(words, ["Change table t: add constraint f"]);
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
        words(from, to, "Create trigger g"),
        ["Create function f", "Create trigger g"]
    );
    assert_eq!(
        words(to, from, "Drop type e"),
        ["Drop table u", "Drop type e"]
    );
    assert_eq!(
        words(to, from, "Drop function f"),
        ["Drop trigger g", "Drop function f"]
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
