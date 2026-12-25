//! A migration with only some of its changes ticked, on real SQLite files and on PostgreSQL: for
//! two random tables (with an index, triggers, views and a table that points at them) and random
//! ticks, the script makes the ticked changes and no other, keeps the rows, and leaves everything
//! there that exists on both sides.
//!
//! `SAVESLOT_DDL_PAIRS` sets the number of pairs (default 8): 25 times over on SQLite, 4 times on
//! PostgreSQL, where each is a schema of its own (`phase17_ticked_…`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;
use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets};
use saveslot_core::{EngineKind, ExecOptions, StatementOutcome};
use saveslot_model::{Body, DatabaseModel, Level, TableBody};
use saveslot_pg::SessionHandle;
use saveslot_schema::{
    AlterOp, Change, ChangeKind, DdlError, DdlOptions, DiffOptions, Migration, Side, Subject,
    describe_change, diff,
};

/// Which changes are ticked before the random ones.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Start {
    /// All, then some are unticked and ticked. Each must be possible with rows there.
    Everything,
    /// As the comparison opens, then some are unticked: a new column may be `NOT NULL` without a
    /// default, which starts unticked.
    Defaults,
}

/// Picks for one side; [`Pick::sql`] makes something valid of them.
#[derive(Debug, Clone)]
struct Pick {
    /// Of `a` to `e`: `(there, type, NOT NULL, default)`. `a` and `b` are always there.
    columns: Vec<(bool, u8, bool, bool)>,
    /// How many places the columns are rotated by.
    rotate: u8,
    /// `(which columns, written on the column, DESC, AUTOINCREMENT)`.
    key: Option<(u8, bool, bool, bool)>,
    unique: bool,
    check: Option<u8>,
    foreign: bool,
    /// `(column, DESC, partial)`.
    indexes: Vec<(u8, bool, bool)>,
    generated: Option<(u8, bool)>,
    strict: bool,
    without_rowid: bool,
    /// The column each reads: a view, a trigger on the table, one on the view.
    view: Option<u8>,
    trigger: Option<u8>,
    on_view: bool,
    /// A table with a foreign key to `a` or `b`, whichever is a key.
    child: bool,
}

fn pick() -> impl Strategy<Value = Pick> {
    let of = prop::option::of::<BoxedStrategy<u8>>;
    (
        (
            prop::collection::vec(any::<(bool, u8, bool, bool)>(), 5),
            0u8..3,
            prop::option::of(any::<(u8, bool, bool, bool)>()),
            any::<bool>(),
            of(any::<u8>().boxed()),
            any::<bool>(),
            prop::collection::vec(any::<(u8, bool, bool)>(), 0..3),
        ),
        (
            prop::option::of(any::<(u8, bool)>()),
            any::<bool>(),
            any::<bool>(),
            of(any::<u8>().boxed()),
            of(any::<u8>().boxed()),
            any::<bool>(),
            any::<bool>(),
        ),
    )
        .prop_map(
            |(
                (columns, rotate, key, unique, check, foreign, indexes),
                (generated, strict, without_rowid, view, trigger, on_view, child),
            )| Pick {
                columns,
                rotate,
                key,
                unique,
                check,
                foreign,
                indexes,
                generated,
                strict,
                without_rowid,
                view,
                trigger,
                on_view,
                child,
            },
        )
}

impl Pick {
    fn sql(&self, engine: EngineKind, start: Start) -> Vec<String> {
        let sqlite = engine == EngineKind::Sqlite;
        let types = if sqlite {
            ["INTEGER", "INT", "TEXT", "BIGINT"]
        } else {
            ["integer", "bigint", "text", "smallint"]
        };
        let there: Vec<(&str, &str, bool, bool)> = ["a", "b", "c", "d", "e"]
            .into_iter()
            .zip(&self.columns)
            .filter(|(n, c)| c.0 || matches!(*n, "a" | "b"))
            .map(|(n, c)| (n, types[usize::from(c.1) % types.len()], c.2, c.3))
            .collect();
        let named = |i: u8| there[usize::from(i) % there.len()].0;
        let strict = sqlite && self.strict && there.iter().all(|c| c.1 != "BIGINT");
        // Only of columns both sides have and whose values differ.
        let key: Vec<&str> = match self.key {
            None => Vec::new(),
            Some((0..=99, ..)) => vec!["a"],
            Some((100..=170, ..)) => vec!["tag"],
            Some(_) => vec!["a", "tag"],
        };
        let (_, on_column, descending, counted) = self.key.unwrap_or_default();
        let without_rowid = sqlite && self.without_rowid && !key.is_empty();
        let integer = there.iter().any(|c| [c.0] == key[..] && c.1 == "INTEGER");
        let counted = sqlite && counted && integer && !without_rowid;
        let on_column = key.len() == 1 && (on_column || counted);
        let direction = if sqlite && descending && !counted {
            " DESC"
        } else {
            ""
        };

        let mut lines: Vec<String> = vec![format!("tag TEXT{}", {
            if on_column && key == ["tag"] {
                format!(" PRIMARY KEY{direction}")
            } else {
                String::new()
            }
        })];
        for (name, type_name, not_null, default) in &there {
            let mut line = format!("{name} {type_name}");
            if on_column && key == [*name] {
                line += &format!(" PRIMARY KEY{direction}");
                line += if counted { " AUTOINCREMENT" } else { "" };
            }
            if *not_null {
                line += " NOT NULL";
            }
            // A new column that is NOT NULL needs one, as there are rows.
            if *default || (*not_null && start == Start::Everything) {
                line += if type_name.eq_ignore_ascii_case("text") {
                    " DEFAULT 'y'"
                } else {
                    " DEFAULT 7"
                };
            }
            lines.push(line);
        }
        if let Some((of, stored)) = self.generated {
            let kind = if stored { "STORED" } else { "VIRTUAL" };
            lines.push(if sqlite {
                format!("g TEXT GENERATED ALWAYS AS ({} || 'x') {kind}", named(of))
            } else {
                // The server refuses another type for a column that is read here, or compared
                // with a value of its old type in a check that stays.
                "g boolean GENERATED ALWAYS AS (tag IS NULL) STORED".to_owned()
            });
        }
        let turn = usize::from(self.rotate) % lines.len();
        lines.rotate_left(turn);
        if !key.is_empty() && !on_column {
            lines.push(format!("PRIMARY KEY ({}{direction})", key.join(", ")));
        }
        // Never of the key's columns: SQLite keeps one index for the two.
        if self.unique {
            lines.push("CONSTRAINT phase17_u UNIQUE (b)".to_owned());
        }
        if let Some(on) = self.check {
            let on = named(on);
            let other = if sqlite {
                format!("{on} <> 99")
            } else {
                "tag <> 'x'".to_owned()
            };
            lines.push(format!(
                "CONSTRAINT phase17_k CHECK ({on} IS NULL OR {other})"
            ));
        }
        // PostgreSQL compares the types of the two columns.
        let numbers = |name: &str| sqlite || there.iter().any(|c| c.0 == name && c.1 != "text");
        if self.foreign && numbers("b") {
            lines.push("CONSTRAINT phase17_f FOREIGN KEY (b) REFERENCES phase17_p (id)".to_owned());
        }
        let options = match (strict, without_rowid) {
            (true, true) => " STRICT, WITHOUT ROWID",
            (true, false) => " STRICT",
            (false, true) => " WITHOUT ROWID",
            (false, false) => "",
        };
        let mut out = vec![
            "CREATE TABLE phase17_p (id INTEGER PRIMARY KEY)".to_owned(),
            "CREATE TABLE phase17_log (what TEXT)".to_owned(),
            format!("CREATE TABLE phase17_t ({}){options}", lines.join(", ")),
        ];
        if !sqlite {
            out.push(
                "CREATE FUNCTION phase17_fn() RETURNS trigger LANGUAGE plpgsql AS \
                 $$ BEGIN RETURN new; END $$"
                    .to_owned(),
            );
        }
        for (n, (on, descending, partial)) in self.indexes.iter().enumerate() {
            let on = named(*on);
            let direction = if *descending { " DESC" } else { "" };
            let part = if *partial {
                format!(" WHERE {on} IS NOT NULL")
            } else {
                String::new()
            };
            out.push(format!(
                "CREATE INDEX phase17_i{n} ON phase17_t ({on}{direction}){part}"
            ));
        }
        if let Some(on) = self.view {
            let on = named(on);
            out.push(format!(
                "CREATE VIEW phase17_v AS SELECT tag, {on} FROM phase17_t"
            ));
            out.push("CREATE VIEW phase17_w AS SELECT tag FROM phase17_v".to_owned());
            if self.on_view {
                let body = if sqlite {
                    "BEGIN INSERT INTO phase17_log VALUES (new.tag); END"
                } else {
                    "FOR EACH ROW EXECUTE FUNCTION phase17_fn()"
                };
                out.push(format!(
                    "CREATE TRIGGER phase17_s INSTEAD OF INSERT ON phase17_v {body}"
                ));
            }
        }
        if let Some(on) = self.trigger {
            let on = named(on);
            let body = if sqlite {
                format!("BEGIN INSERT INTO phase17_log VALUES (new.{on}); END")
            } else {
                format!("FOR EACH ROW WHEN (new.{on} IS NOT NULL) EXECUTE FUNCTION phase17_fn()")
            };
            out.push(format!(
                "CREATE TRIGGER phase17_r AFTER INSERT ON phase17_t {body}"
            ));
        }
        if self.child && (key == ["a"] || self.unique) {
            let to = if key == ["a"] { "a" } else { "b" };
            if numbers(to) {
                out.push(format!(
                    "CREATE TABLE phase17_c (x INTEGER, CONSTRAINT phase17_cf FOREIGN KEY (x) \
                     REFERENCES phase17_t ({to}))"
                ));
            }
        }
        out
    }
}

/// The old side with a session on it, and both sides as the server reports them.
struct Pair {
    session: SessionHandle,
    /// The servers: the schema, or for MySQL and MariaDB the database, to drop.
    schema: Option<String>,
    live: DatabaseModel,
    wanted: DatabaseModel,
    /// Keeps the files.
    targets: Vec<Target>,
}

impl Drop for Pair {
    fn drop(&mut self) {
        let target = &self.targets[0];
        if let Some(schema) = &self.schema {
            if MYSQL_FAMILY.contains(&target.engine) {
                return target.drop_private_database(schema);
            }
            let _ = exec(
                &self.session,
                &format!("DROP SCHEMA IF EXISTS {schema} CASCADE"),
            );
        }
    }
}

fn target(engine: EngineKind) -> Option<Target> {
    targets().into_iter().find(|t| t.engine == engine)
}

impl Pair {
    /// `None` when there is no server for `engine`.
    fn open(engine: EngineKind, from: &[String], to: &[String]) -> Option<Self> {
        let t = target(engine)?;
        let s = t.connect();
        let create = |t: &Target, s: &SessionHandle, side: &[String]| {
            for sql in side {
                ok(t, &exec(s, sql), sql);
            }
        };
        if engine == EngineKind::Sqlite {
            let u = target(engine)?;
            let other = u.connect();
            create(&t, &s, from);
            create(&u, &other, to);
            return Some(Self {
                live: read(&t, &s, "main"),
                wanted: read(&u, &other, "main"),
                session: s,
                schema: None,
                targets: vec![t, u],
            });
        }
        // Both sides have one name, so they are made one after the other.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let schema = format!("phase17_ticked_{}_{n}", std::process::id());
        if MYSQL_FAMILY.contains(&engine) {
            let made = |side: &[String]| {
                let s = t.create_private_database(&schema);
                create(&t, &s, side);
                let model = read(&t, &s, &schema);
                (s, model)
            };
            let (_, wanted) = made(to);
            let (session, live) = made(from);
            return Some(Self {
                session,
                live,
                wanted,
                schema: Some(schema),
                targets: vec![t],
            });
        }
        let made = |side: &[String]| {
            let sql = [
                format!("DROP SCHEMA IF EXISTS {schema} CASCADE"),
                format!("CREATE SCHEMA {schema}"),
                format!("SET search_path TO {schema}"),
            ];
            create(&t, &s, &sql);
            create(&t, &s, side);
            read(&t, &s, &schema)
        };
        let wanted = made(to);
        let live = made(from);
        Some(Self {
            live,
            wanted,
            session: s,
            schema: Some(schema),
            targets: vec![t],
        })
    }

    fn read(&self) -> DatabaseModel {
        let schema = self.schema.as_deref().unwrap_or("main");
        read(&self.targets[0], &self.session, schema)
    }
}

fn read(t: &Target, s: &SessionHandle, schema: &str) -> DatabaseModel {
    let mut schema = block_on(s.introspect_schema(schema, Level::Sources, 1)).expect("introspect");
    block_on(s.read_create_details(&mut schema)).expect("details");
    DatabaseModel {
        name: t.database().to_owned(),
        schemas: vec![schema],
        shared: Vec::new(),
    }
}

/// Every object, and every index and constraint somebody named.
fn there(model: &DatabaseModel) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for o in &model.schemas[0].objects {
        out.insert(format!("{} {}", o.meta.kind.label(), o.meta.name));
        let Body::Table(t) = &o.body else { continue };
        let indexes = t.indexes.iter().map(|i| &i.name);
        for name in t.constraints.iter().map(|c| &c.name).chain(indexes) {
            if name.starts_with("phase17_") {
                out.insert(format!("{name} on {}", o.meta.name));
            }
        }
    }
    out
}

fn table(model: &DatabaseModel) -> &TableBody {
    let found = model.schemas[0].objects.iter().find_map(|o| match &o.body {
        Body::Table(t) if o.meta.name == "phase17_t" => Some(t),
        _ => None,
    });
    found.expect("the table is always there")
}

/// What a comparison says of one object, by what it is about.
fn definition(model: &DatabaseModel, name: &str) -> Option<String> {
    let o = model.schemas[0]
        .objects
        .iter()
        .find(|o| o.meta.name == name)?;
    match &o.body {
        Body::View(v) => v.definition.clone(),
        _ => o.source().map(str::to_owned),
    }
}

/// The columns a foreign key points at.
fn foreign(model: &DatabaseModel, name: &str) -> Option<Vec<String>> {
    model.schemas[0].objects.iter().find_map(|o| {
        let Body::Table(t) = &o.body else { return None };
        let c = t.constraints.iter().find(|c| c.name == name)?;
        Some(c.foreign.as_ref()?.columns.clone())
    })
}

/// The changes in words, without those that only carry along something that is the same on both
/// sides: it is dropped and created again when what it hangs on changes, and only then.
fn listed(
    changes: &[Change],
    left: &DatabaseModel,
    right: &DatabaseModel,
    order: bool,
) -> Vec<String> {
    let mut words: Vec<String> = changes.iter().map(describe_change).collect();
    let mut carried: Vec<(String, String)> = Vec::new();
    for c in changes.iter().filter(|c| c.kind == ChangeKind::Create) {
        if let Subject::Object(k) = &c.object
            && definition(left, &k.name) == definition(right, &k.name)
        {
            let create = describe_change(c);
            carried.push((create.replacen("Create", "Drop", 1), create));
        }
    }
    for (table, key) in [("phase17_t", "phase17_f"), ("phase17_c", "phase17_cf")] {
        if foreign(left, key) == foreign(right, key) {
            carried.push((
                format!("Change table {table}: drop constraint {key}"),
                format!("Change table {table}: add constraint {key}"),
            ));
        }
    }
    for (drop, create) in carried {
        if words.contains(&drop) && words.contains(&create) {
            words.retain(|w| *w != drop && *w != create);
        }
    }
    words.retain(|w| order || !w.ends_with("column order"));
    // SQLite numbers the indexes of a table's keys again when it is rebuilt.
    for w in &mut words {
        if w.contains("sqlite_autoindex_") {
            w.truncate(w.trim_end_matches(|c: char| c.is_ascii_digit()).len());
        }
    }
    words.sort();
    words
}

/// Every row by its tag, each value as text.
fn rows(s: &SessionHandle, columns: &[String]) -> BTreeMap<String, Vec<Option<String>>> {
    let list: Vec<String> = columns
        .iter()
        .map(|c| format!("CAST({c} AS TEXT)"))
        .collect();
    let sql = format!("SELECT tag, {} FROM phase17_t", list.join(", "));
    match block_on(s.execute(&sql, ExecOptions::default()))
        .expect("open")
        .outcome
    {
        StatementOutcome::Rows(r) => r
            .rows
            .iter()
            .map(|row| {
                let text = |i: usize| row[i].as_str().map(str::to_owned);
                (
                    text(0).unwrap_or_default(),
                    (1..=columns.len()).map(text).collect(),
                )
            })
            .collect(),
        other => panic!("{sql}: {other:?}"),
    }
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Made,
    /// Two changes need each other, or (PostgreSQL) the server refused the script.
    Refused,
    NoServer,
}

/// Runs the ticked changes of one pair.
fn check(
    engine: EngineKind,
    (from, to): (&Pick, &Pick),
    start: Start,
    ticks: &[(u8, bool)],
    order: bool,
) -> Outcome {
    // The order of columns can only be changed by building the table again.
    let order = order && engine == EngineKind::Sqlite;
    let (from, to) = (from.sql(engine, start), to.sql(engine, start));
    let Some(pair) = Pair::open(engine, &from, &to) else {
        return Outcome::NoServer;
    };
    let (t, s) = (&pair.targets[0], &pair.session);
    let (live, wanted) = (&pair.live, &pair.wanted);
    let side = |model| Side { model, engine };
    let (old, new) = (table(live), table(wanted));

    // Three rows; the last holds NULL wherever both sides take one.
    ok(
        t,
        &exec(s, "INSERT INTO phase17_p VALUES (1), (2), (3)"),
        "parents",
    );
    let plain: Vec<String> = old
        .columns
        .iter()
        .filter(|c| c.generated.is_none() && !c.hidden && c.name != "tag")
        .map(|c| c.name.clone())
        .collect();
    for n in 1..=3 {
        let value = |name: &String| {
            let takes = |t: &TableBody| {
                let c = t.columns.iter().find(|c| c.name == *name);
                c.is_none_or(|c| t.takes_null(c))
            };
            if n == 3 && takes(old) && takes(new) {
                "NULL".to_owned()
            } else {
                n.to_string()
            }
        };
        let values: Vec<String> = plain.iter().map(value).collect();
        let sql = format!(
            "INSERT INTO phase17_t (tag, {}) VALUES ('r{n}', {})",
            plain.join(", "),
            values.join(", ")
        );
        ok(t, &exec(s, &sql), &sql);
    }
    if from.iter().any(|sql| sql.contains("phase17_c ")) {
        ok(t, &exec(s, "INSERT INTO phase17_c VALUES (1)"), "child");
    }

    let options = DiffOptions {
        compare_column_order: order,
        ..DiffOptions::default()
    };
    let compare = |from| diff(side(from), side(wanted), &options).expect("comparable");
    let mut m = Migration::new(compare(live));
    if start == Start::Everything {
        for i in 0..m.changes().len() {
            m.set(i, true);
        }
    }
    for (at, on) in ticks {
        // What starts unticked can fail with rows there.
        if !m.changes().is_empty() && (start == Start::Everything || !on) {
            m.set(usize::from(*at) % m.changes().len(), *on);
        }
    }
    let (ticked, rest): (Vec<_>, Vec<_>) = (0..m.changes().len()).partition(|&i| m.is_ticked(i));
    let of =
        |list: &[usize]| -> Vec<Change> { list.iter().map(|&i| m.changes()[i].clone()).collect() };
    let (ticked, rest) = (of(&ticked), of(&rest));
    let words = |list: &[Change]| list.iter().map(describe_change).collect::<Vec<_>>();
    let context = || {
        format!(
            "from\n{};\nto\n{};\nticked {:#?}\nnot ticked {:#?}",
            from.join(";\n"),
            to.join(";\n"),
            words(&ticked),
            words(&rest)
        )
    };
    let script = match m.script(side(live), side(wanted), &DdlOptions::default()) {
        Ok(script) => script,
        Err(DdlError::Unsupported { reason, .. }) if reason.contains("Also tick") => {
            assert!(!rest.is_empty(), "{reason}\n{}", context());
            return Outcome::Refused;
        }
        Err(e) => panic!("{e}\n{}", context()),
    };
    let text: Vec<String> = script.iter().map(|s| s.sql.clone()).collect();
    let context = || format!("{}\nscript\n{}", context(), text.join(";\n"));

    let op = |wanted: &dyn Fn(&AlterOp) -> bool| {
        ticked.iter().any(|c| {
            matches!((&c.object, &c.kind), (Subject::Object(k), ChangeKind::Alter(ops))
                if k.name == "phase17_t" && ops.iter().any(wanted))
        })
    };
    let kept: Vec<String> = plain
        .iter()
        .filter(|c| !op(&|op| matches!(op, AlterOp::DropColumn(n) if n == *c)))
        .cloned()
        .collect();
    let before = rows(s, &kept);
    assert_eq!(before.len(), 3);
    let ran = block_on(s.run_schema(script));
    let after = pair.read();
    let still = there(&after);
    let (before_it, after_it) = (there(live), there(wanted));
    let lost: Vec<&String> = before_it
        .intersection(&after_it)
        .filter(|name| !still.contains(*name))
        .collect();
    assert!(lost.is_empty(), "lost {lost:?}\n{}", context());
    match ran {
        Ok(_) => {}
        // It runs in a transaction, so nothing of it is left.
        Err(e) if engine == EngineKind::Postgres => {
            eprintln!("refused: {e}\n{}", context());
            return Outcome::Refused;
        }
        Err(e) => panic!("{e}\n{}", context()),
    }
    assert_eq!(rows(s, &kept), before, "{}", context());

    // A new column goes last when the table is not rebuilt, which can be another order.
    let order = order && !op(&|op| matches!(op, AlterOp::AddColumn(_)));
    assert_eq!(
        listed(&compare(&after), &after, wanted, order),
        listed(&rest, live, wanted, order),
        "{}",
        context()
    );
    Outcome::Made
}

/// `each` pairs for one of `SAVESLOT_DDL_PAIRS`.
fn check_all(engine: EngineKind, start: Start, each: usize) {
    let pairs = std::env::var("SAVESLOT_DDL_PAIRS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8usize)
        * each;
    let strategy = (
        pick(),
        pick(),
        prop::collection::vec(any::<(u8, bool)>(), 0..12),
        any::<bool>(),
    );
    let mut runner = TestRunner::deterministic();
    let mut refused = 0;
    for _ in 0..pairs {
        let case = strategy.new_tree(&mut runner).expect("a pair").current();
        match check(engine, (&case.0, &case.1), start, &case.2, case.3) {
            Outcome::Made => {}
            Outcome::Refused => refused += 1,
            Outcome::NoServer => return,
        }
    }
    eprintln!("{engine:?}, {start:?}: {pairs} pairs, {refused} refused");
    // Refusing is for the few changes that need each other, not a way out.
    assert!(refused * 10 < pairs, "{refused} of {pairs} refused");
}

#[test]
fn a_script_makes_the_ticked_changes_and_no_other() {
    check_all(EngineKind::Sqlite, Start::Everything, 25);
}

#[test]
fn a_script_of_the_default_ticks_loses_nothing_that_both_sides_have() {
    check_all(EngineKind::Sqlite, Start::Defaults, 25);
}

#[test]
fn postgres_makes_the_ticked_changes_and_loses_nothing() {
    check_all(EngineKind::Postgres, Start::Everything, 4);
    check_all(EngineKind::Postgres, Start::Defaults, 4);
}

/// A table with a view, a trigger and an index that read its last column.
fn read_by_all(engine: EngineKind, columns: &str, column: &str) -> Vec<String> {
    let trigger = if engine == EngineKind::Sqlite {
        format!("BEGIN INSERT INTO phase17_log VALUES (new.{column}); END")
    } else {
        format!("FOR EACH ROW WHEN (new.{column} IS NOT NULL) EXECUTE FUNCTION phase17_fn()")
    };
    let mut out = vec![
        "CREATE TABLE phase17_log (what TEXT)".to_owned(),
        format!("CREATE TABLE phase17_t ({columns})"),
        format!("CREATE INDEX phase17_i ON phase17_t ({column})"),
        format!("CREATE VIEW phase17_v AS SELECT a, {column} AS z FROM phase17_t"),
    ];
    if engine != EngineKind::Sqlite {
        out.push(
            "CREATE FUNCTION phase17_fn() RETURNS trigger LANGUAGE plpgsql AS \
             $$ BEGIN RETURN new; END $$"
                .to_owned(),
        );
    }
    out.push(format!(
        "CREATE TRIGGER phase17_r AFTER INSERT ON phase17_t {trigger}"
    ));
    out
}

#[test]
fn a_view_a_trigger_and_an_index_stay_while_the_column_they_would_read_is_not_ticked() {
    for engine in [EngineKind::Sqlite, EngineKind::Postgres] {
        // A required column starts unticked; one that takes NULL is unticked here.
        for (new, off) in [("d TEXT NOT NULL", None), ("d TEXT", Some("add column d"))] {
            let from = read_by_all(engine, "a INTEGER, b TEXT, c TEXT", "c");
            let to = read_by_all(
                engine,
                &format!("a INTEGER, b TEXT DEFAULT 'x', c TEXT, {new}"),
                "d",
            );
            let Some(pair) = Pair::open(engine, &from, &to) else {
                continue;
            };
            let side = |model| Side { model, engine };
            let compare = |live| {
                diff(side(live), side(&pair.wanted), &DiffOptions::default()).expect("comparable")
            };
            let mut m = Migration::new(compare(&pair.live));
            if let Some(off) = off {
                let at = m
                    .changes()
                    .iter()
                    .position(|c| describe_change(c).contains(off));
                m.set(at.expect("a new column"), false);
            }
            let ticked: Vec<String> = m.ticked_changes().iter().map(describe_change).collect();
            assert_eq!(ticked, ["Change table phase17_t: column b (default)"]);
            let script = m
                .script(side(&pair.live), side(&pair.wanted), &DdlOptions::default())
                .expect("writable");
            block_on(pair.session.run_schema(script)).expect("it runs");
            let after = pair.read();
            assert_eq!(there(&after), there(&pair.live), "{engine:?}");
            for name in ["phase17_v", "phase17_r"] {
                assert_eq!(definition(&after, name), definition(&pair.live, name));
            }
        }
    }
}

fn count(s: &SessionHandle, sql: &str) -> usize {
    let done = block_on(s.execute(sql, ExecOptions::default())).expect("open");
    match done.outcome {
        StatementOutcome::Rows(r) => r.rows.len(),
        other => panic!("{sql}: {other:?}"),
    }
}

/// Ticks every change.
const EVERYTHING: &str = "*";

/// Runs the script of `tick` and what it takes along (or of the default ticks), with `rows`
/// inserted first. `None` when there is no server for `engine`.
fn run_ticked(
    engine: EngineKind,
    (from, to): (&[&str], &[&str]),
    rows: &[&str],
    tick: Option<&str>,
) -> Option<(Pair, DatabaseModel)> {
    let owned = |side: &[&str]| -> Vec<String> { side.iter().map(|&s| s.to_owned()).collect() };
    let pair = Pair::open(engine, &owned(from), &owned(to))?;
    for sql in rows {
        ok(&pair.targets[0], &exec(&pair.session, sql), sql);
    }
    let side = |model| Side { model, engine };
    let changes = diff(
        side(&pair.live),
        side(&pair.wanted),
        &DiffOptions::default(),
    );
    let mut m = Migration::new(changes.expect("comparable"));
    if tick == Some(EVERYTHING) {
        (0..m.changes().len()).for_each(|i| m.set(i, true));
    } else if let Some(tick) = tick {
        (0..m.changes().len()).for_each(|i| m.set(i, false));
        let at = m.changes().iter().position(|c| describe_change(c) == tick);
        m.set(at.unwrap_or_else(|| panic!("no row {tick}")), true);
    }
    let script = m
        .script(side(&pair.live), side(&pair.wanted), &DdlOptions::default())
        .expect("writable");
    let text: Vec<String> = script.iter().map(|s| s.sql.clone()).collect();
    if let Err(e) = block_on(pair.session.run_schema(script)) {
        panic!("{engine:?}: {e}\n{}", text.join(";\n"));
    }
    let after = pair.read();
    Some((pair, after))
}

#[test]
fn a_partition_keeps_its_rows_when_only_its_old_parent_is_ticked() {
    let from = [
        "CREATE TABLE phase17_p1 (a int, b text) PARTITION BY LIST (a)",
        "CREATE TABLE phase17_x PARTITION OF phase17_p1 FOR VALUES IN (1)",
    ];
    let moved = [
        "CREATE TABLE phase17_p2 (a int, b text) PARTITION BY LIST (a)",
        "CREATE TABLE phase17_x PARTITION OF phase17_p2 FOR VALUES IN (1)",
    ];
    let plain = ["CREATE TABLE phase17_x (a int, b text)"];
    let rows = ["INSERT INTO phase17_p1 VALUES (1, 'one'), (1, 'two')"];
    for to in [&moved[..], &plain[..]] {
        let tick = Some("Drop partitioned table phase17_p1");
        let Some((pair, after)) = run_ticked(EngineKind::Postgres, (&from, to), &rows, tick) else {
            return;
        };
        let there = there(&after);
        assert!(there.contains("table phase17_x"), "{there:?}");
        assert!(!there.iter().any(|o| o.contains("phase17_p1")), "{there:?}");
        assert_eq!(count(&pair.session, "SELECT * FROM phase17_x"), 2);
    }
}

#[test]
fn a_table_that_becomes_partitioned_has_all_that_was_on_it_again() {
    let side = |scheme: &str| {
        [
            "CREATE FUNCTION phase17_fn() RETURNS trigger LANGUAGE plpgsql AS \
             $$ BEGIN RETURN new; END $$"
                .to_owned(),
            "CREATE TABLE phase17_p (id int PRIMARY KEY)".to_owned(),
            format!(
                "CREATE TABLE phase17_t (a int PRIMARY KEY, x int, CONSTRAINT phase17_f \
                 FOREIGN KEY (x) REFERENCES phase17_p (id)) {scheme}"
            ),
            "CREATE TABLE phase17_c (y int, CONSTRAINT phase17_g FOREIGN KEY (y) \
             REFERENCES phase17_t (a))"
                .to_owned(),
            "CREATE SEQUENCE phase17_q OWNED BY phase17_t.a".to_owned(),
            "CREATE TRIGGER phase17_r AFTER INSERT ON phase17_t FOR EACH ROW \
             EXECUTE FUNCTION phase17_fn()"
                .to_owned(),
            "CREATE POLICY phase17_o ON phase17_t USING (a > 0)".to_owned(),
            "CREATE VIEW phase17_v AS SELECT a FROM phase17_t".to_owned(),
        ]
    };
    let (from, to) = (side(""), side("PARTITION BY LIST (a)"));
    let (from, to) = (
        from.each_ref().map(String::as_str),
        to.each_ref().map(String::as_str),
    );
    let rows = [
        "INSERT INTO phase17_p VALUES (1), (2)",
        "INSERT INTO phase17_t VALUES (1, 1), (2, 2)",
        "SELECT setval('phase17_q', 40)",
    ];
    // Nothing is ticked by itself, so the table keeps its rows and its foreign key.
    let Some((pair, after)) = run_ticked(EngineKind::Postgres, (&from, &to), &rows, None) else {
        return;
    };
    assert_eq!(there(&after), there(&pair.live));
    assert_eq!(count(&pair.session, "SELECT * FROM phase17_t"), 2);
    drop(pair);

    let tick = Some("Drop table phase17_t");
    let (pair, after) =
        run_ticked(EngineKind::Postgres, (&from, &to), &rows, tick).expect("a server");
    assert_eq!(there(&after), there(&pair.wanted));
    assert_eq!(foreign(&after, "phase17_f"), Some(vec!["id".to_owned()]));
    assert_eq!(foreign(&after, "phase17_g"), Some(vec!["a".to_owned()]));
    let s = &pair.session;
    assert_eq!(count(s, "SELECT * FROM phase17_p"), 2);
    assert_eq!(
        count(s, "SELECT 1 FROM phase17_q WHERE last_value = 40"),
        1,
        "the sequence keeps its value"
    );
}

#[test]
fn a_constraint_under_another_name_is_never_only_dropped() {
    let from = [
        "CREATE TABLE phase17_t (a int, b int, CONSTRAINT phase17_u_old UNIQUE (a), \
         CONSTRAINT phase17_c_old CHECK (b > 0))",
    ];
    let to = [
        "CREATE TABLE phase17_t (a int, b int, CONSTRAINT phase17_u_new UNIQUE (a), \
         CONSTRAINT phase17_c_new CHECK (b > 0))",
    ];
    let rows = ["INSERT INTO phase17_t VALUES (1, 1), (2, 2)"];
    for engine in [
        EngineKind::Sqlite,
        EngineKind::Postgres,
        EngineKind::Cockroach,
    ] {
        let Some((pair, after)) = run_ticked(engine, (&from, &to), &rows, None) else {
            continue;
        };
        assert_eq!(there(&after), there(&pair.live), "{engine:?}");
        assert_eq!(count(&pair.session, "SELECT * FROM phase17_t"), 2);
    }
}

#[test]
fn an_index_that_mentions_a_replaced_generated_column_is_there_again() {
    let side = |expr: &str| {
        [
            format!(
                "CREATE TABLE phase17_t (a int, b int, g int GENERATED ALWAYS AS ({expr}) STORED)"
            ),
            "CREATE INDEX phase17_i ON phase17_t (a) WHERE g > 0".to_owned(),
            "CREATE INDEX phase17_j ON phase17_t (a) INCLUDE (g)".to_owned(),
        ]
    };
    let (from, to) = (side("b + 1"), side("b + 2"));
    let (from, to) = (
        from.each_ref().map(String::as_str),
        to.each_ref().map(String::as_str),
    );
    let rows = ["INSERT INTO phase17_t (a, b) VALUES (1, 1)"];
    let tick = Some("Change table phase17_t: column g (generation)");
    if let Some((pair, after)) = run_ticked(EngineKind::Postgres, (&from, &to), &rows, tick) {
        assert_eq!(there(&after), there(&pair.live));
        let new = "SELECT 1 FROM phase17_t WHERE g = 3";
        assert_eq!(count(&pair.session, new), 1);
    }
}

const TRIGGER_FUNCTION: &str = "CREATE FUNCTION phase17_fn() RETURNS trigger LANGUAGE plpgsql AS \
                                $$ BEGIN RETURN new; END $$";

/// The tables a trigger of this name is on, on PostgreSQL.
fn triggers(s: &SessionHandle, name: &str) -> usize {
    let sql = format!(
        "SELECT 1 FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid \
         WHERE t.tgname = '{name}' AND c.relnamespace = current_schema()::regnamespace \
         AND c.relname LIKE 'phase17_x%'"
    );
    count(s, &sql)
}

#[test]
fn a_detached_partition_has_the_trigger_of_its_old_parent_if_both_sides_have_it() {
    let trigger = |on: &str| {
        format!(
            "CREATE TRIGGER phase17_r AFTER INSERT ON {on} FOR EACH ROW \
             EXECUTE FUNCTION phase17_fn()"
        )
    };
    let (of_parent, own) = (trigger("phase17_p1"), trigger("phase17_x"));
    let from = [
        TRIGGER_FUNCTION,
        "CREATE TABLE phase17_p1 (a int, b text) PARTITION BY LIST (a)",
        &of_parent,
        "CREATE TABLE phase17_x PARTITION OF phase17_p1 FOR VALUES IN (1) PARTITION BY LIST (a)",
        "CREATE TABLE phase17_xs PARTITION OF phase17_x FOR VALUES IN (1)",
    ];
    let plain = [
        TRIGGER_FUNCTION,
        "CREATE TABLE phase17_x (a int, b text) PARTITION BY LIST (a)",
        "CREATE TABLE phase17_xs PARTITION OF phase17_x FOR VALUES IN (1)",
        &own,
    ];
    let rows = ["INSERT INTO phase17_p1 VALUES (1, 'one')"];
    let postgres = EngineKind::Postgres;
    for tick in [None, Some("Drop partitioned table phase17_p1")] {
        let Some((pair, after)) = run_ticked(postgres, (&from, &plain), &rows, tick) else {
            return;
        };
        let s = &pair.session;
        assert_eq!(triggers(s, "phase17_r"), 2, "on it and its partition");
        assert_eq!(count(s, "SELECT * FROM phase17_x"), 1);
        let parent = there(&after).iter().any(|o| o.contains("phase17_p1"));
        assert_eq!(parent, tick.is_none());
    }

    // With the trigger on the left only, it is lost when that is ticked and not before.
    let without = &plain[..3];
    let (pair, _) = run_ticked(postgres, (&from, without), &rows, None).expect("a server");
    assert_eq!(triggers(&pair.session, "phase17_r"), 2);
    drop(pair);
    let tick = Some("Drop trigger phase17_r on phase17_x");
    let (pair, _) = run_ticked(postgres, (&from, without), &rows, tick).expect("a server");
    assert_eq!(triggers(&pair.session, "phase17_r"), 0);
}

#[test]
fn a_partition_that_stays_keeps_what_only_its_parent_loses() {
    let parent = "CREATE TABLE phase17_p1 (a int) PARTITION BY LIST (a)";
    let x = "CREATE TABLE phase17_x PARTITION OF phase17_p1 FOR VALUES IN (1)";
    let trigger = |on: &str| {
        format!(
            "CREATE TRIGGER phase17_r AFTER INSERT ON {on} FOR EACH ROW \
             EXECUTE FUNCTION phase17_fn()"
        )
    };
    let (of_parent, own) = (trigger("phase17_p1"), trigger("phase17_x"));
    let check = "ADD CONSTRAINT phase17_k CHECK (a > 0)";
    let checks = ["phase17_p1", "phase17_x"].map(|on| format!("ALTER TABLE {on} {check}"));
    let from = [TRIGGER_FUNCTION, parent, x, &of_parent, &checks[0]];
    let to = [TRIGGER_FUNCTION, parent, x, &own, &checks[1]];
    let rows = ["INSERT INTO phase17_p1 VALUES (1)"];
    let has_check = "SELECT 1 FROM pg_constraint WHERE conname = 'phase17_k' \
                     AND conrelid = 'phase17_x'::regclass";
    for tick in [
        None,
        Some("Drop trigger phase17_r on phase17_p1"),
        Some("Change partitioned table phase17_p1: drop constraint phase17_k"),
    ] {
        let postgres = EngineKind::Postgres;
        let Some((pair, _)) = run_ticked(postgres, (&from, &to), &rows, tick) else {
            return;
        };
        assert_eq!(triggers(&pair.session, "phase17_r"), 1, "{tick:?}");
        assert_eq!(count(&pair.session, has_check), 1, "{tick:?}");
    }
}

#[test]
fn a_partition_moves_to_a_parent_with_the_same_check_and_index_by_other_names() {
    let parent = |n: u8| {
        [
            format!(
                "CREATE TABLE phase17_p{n} (a int, CONSTRAINT phase17_k{n} CHECK (a > 0), \
                 CONSTRAINT phase17_u{n} UNIQUE (a)) PARTITION BY LIST (a)"
            ),
            format!("CREATE INDEX phase17_i{n} ON phase17_p{n} (a DESC)"),
        ]
    };
    let x = |n: u8| format!("CREATE TABLE phase17_x PARTITION OF phase17_p{n} FOR VALUES IN (1)");
    let [p1, i1] = parent(1);
    let [p2, i2] = parent(2);
    let (x1, x2) = (x(1), x(2));
    let own = "CREATE INDEX phase17_xi ON phase17_x (a DESC)";
    let to = [p1.as_str(), &p2, &i1, &i2, &x2];
    let moves = [p1.as_str(), &p2, &i1, &i2, &x1];
    let joins = [
        p1.as_str(),
        &p2,
        &i1,
        &i2,
        "CREATE TABLE phase17_x (a int)",
        own,
    ];
    // The new parent gets its index and its check by changes of their own.
    let bare = "CREATE TABLE phase17_p2 (a int) PARTITION BY LIST (a)";
    let gets = [p1.as_str(), bare, &i1, &x1];
    let rows = ["INSERT INTO phase17_x VALUES (1)"];
    for from in [&moves[..], &joins, &gets] {
        for tick in [None, Some("Change table phase17_x: attach as a partition")] {
            let postgres = EngineKind::Postgres;
            let Some((pair, _)) = run_ticked(postgres, (from, &to), &rows, tick) else {
                return;
            };
            let s = &pair.session;
            assert_eq!(count(s, "SELECT * FROM phase17_x"), 1);
            let of_p2 = "SELECT 1 FROM pg_inherits WHERE inhparent = 'phase17_p2'::regclass";
            assert_eq!(count(s, of_p2), usize::from(tick.is_some()));
            let index = "SELECT 1 FROM pg_index WHERE indrelid = 'phase17_x'::regclass \
                         AND NOT indisunique";
            assert_eq!(count(s, index), 1, "{from:?} {tick:?}");
        }
    }
}

#[test]
fn an_index_of_a_materialized_view_is_there_again_unless_its_drop_is_ticked() {
    let side = |kind: &str, index: bool| {
        let mut out = vec![
            format!("CREATE TABLE phase17_t (a {kind})"),
            "CREATE MATERIALIZED VIEW phase17_m AS SELECT a FROM phase17_t".to_owned(),
        ];
        out.extend(index.then(|| "CREATE UNIQUE INDEX phase17_mi ON phase17_m (a)".to_owned()));
        out
    };
    let rows = ["INSERT INTO phase17_t VALUES (1), (2)"];
    let has_index = "SELECT 1 FROM pg_indexes WHERE indexname = 'phase17_mi' \
                     AND schemaname = current_schema()";
    let retyped = "Change table phase17_t: column a (type)";
    let dropped = "Change materialized view phase17_m: drop index phase17_mi";
    for (to, tick, there) in [
        (side("bigint", true), None, 1),
        (side("bigint", false), Some(retyped), 1),
        (side("bigint", false), None, 0),
        (side("bigint", false), Some(dropped), 0),
        (side("int", false), Some(dropped), 0),
    ] {
        let from = side("int", true);
        let from: Vec<&str> = from.iter().map(String::as_str).collect();
        let to: Vec<&str> = to.iter().map(String::as_str).collect();
        let Some((pair, _)) = run_ticked(EngineKind::Postgres, (&from, &to), &rows, tick) else {
            return;
        };
        assert_eq!(count(&pair.session, has_index), there, "{to:?} {tick:?}");
    }
    // One that only the other side has is added without making the view again.
    let (from, to) = (side("int", false), side("int", true));
    let from: Vec<&str> = from.iter().map(String::as_str).collect();
    let to: Vec<&str> = to.iter().map(String::as_str).collect();
    let tick = Some("Change materialized view phase17_m: add index phase17_mi");
    let (pair, _) = run_ticked(EngineKind::Postgres, (&from, &to), &[], tick).expect("a server");
    assert_eq!(count(&pair.session, has_index), 1);
}

#[test]
fn a_sqlite_trigger_that_writes_its_table_in_another_case_is_there_again() {
    let side = |check: &str, column: &str| {
        [
            "CREATE TABLE phase17_p (id INTEGER PRIMARY KEY)".to_owned(),
            "CREATE TABLE phase17_log (what TEXT)".to_owned(),
            format!(
                "CREATE TABLE phase17_t (a INT, b INT, CONSTRAINT phase17_f FOREIGN KEY (B) \
                 REFERENCES PHASE17_P (ID){check})"
            ),
            "CREATE INDEX phase17_i ON PHASE17_T (B)".to_owned(),
            format!("CREATE VIEW phase17_v AS SELECT a{column} FROM PHASE17_T"),
            "CREATE TRIGGER phase17_r AFTER INSERT ON Phase17_T \
             BEGIN INSERT INTO phase17_log VALUES ('table'); END"
                .to_owned(),
            "CREATE TRIGGER phase17_s INSTEAD OF INSERT ON PHASE17_V \
             BEGIN INSERT INTO phase17_log VALUES ('view'); END"
                .to_owned(),
        ]
    };
    let check = ", CONSTRAINT phase17_k CHECK (a > 0)";
    for (from, to, tick) in [
        // The view changes, then the table is built again.
        (side("", ""), side("", ", b"), None),
        (side(check, ""), side("", ", b"), None),
        (
            side("", ""),
            side(check, ""),
            Some("Change table phase17_t: add constraint phase17_k"),
        ),
    ] {
        let from: Vec<&str> = from.iter().map(String::as_str).collect();
        let to: Vec<&str> = to.iter().map(String::as_str).collect();
        let (pair, after) =
            run_ticked(EngineKind::Sqlite, (&from, &to), &[], tick).expect("a file");
        assert_eq!(there(&after), there(&pair.wanted), "{tick:?}");
        let s = &pair.session;
        for sql in [
            "INSERT INTO phase17_t (a) VALUES (1)",
            "INSERT INTO phase17_v (a) VALUES (1)",
        ] {
            ok(&pair.targets[0], &exec(s, sql), sql);
        }
        assert_eq!(count(s, "SELECT * FROM phase17_log"), 2, "{tick:?}");
        let of_table = "SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = 'phase17_i'";
        assert_eq!(count(s, of_table), 1);
    }
}

/// What still differs from the new side.
fn left_to_do(pair: &Pair, after: &DatabaseModel) -> Vec<String> {
    let engine = pair.targets[0].engine;
    let side = |model| Side { model, engine };
    let changes = diff(side(after), side(&pair.wanted), &DiffOptions::default());
    let changes = changes.expect("comparable");
    changes.iter().map(describe_change).collect()
}

#[test]
fn a_sqlite_name_in_any_quotes_is_there_again() {
    let quotings: [fn(&str) -> String; 4] = [
        |name| format!("[{name}]"),
        |name| format!("`{}`", name.replace('`', "``")),
        |name| format!("'{}'", name.replace('\'', "''")),
        |name| format!("\"{}\"", name.replace('"', "\"\"")),
    ];
    for quote in quotings {
        for end in ["", "\"", "\"\"", "`", "'", " on x"] {
            let name = |name: &str| quote(&format!("phase17_{name}{end}"));
            let side = |check: &str, new: bool| {
                let (t, v) = (quote("phase17_t"), quote("phase17_v"));
                let mut out = vec![
                    format!("CREATE TABLE {t} (a INT, {} INT{check})", quote("on")),
                    format!("CREATE INDEX {} ON {t} (a)", name("i")),
                    format!("CREATE VIEW {v} AS SELECT a FROM phase17_t"),
                    format!(
                        "CREATE TRIGGER {} AFTER UPDATE OF {} ON {t} BEGIN SELECT {}; END",
                        name("r"),
                        quote("on"),
                        if new { 1 } else { 2 }
                    ),
                    format!(
                        "CREATE TRIGGER {} INSTEAD OF INSERT ON {v} BEGIN SELECT 1; END",
                        name("s")
                    ),
                ];
                out.extend(
                    new.then(|| format!("CREATE VIEW {} AS SELECT a FROM phase17_t", name("w"))),
                );
                out
            };
            let check = ", CHECK (a > 0)";
            for (from, to) in [
                (side(check, false), side("", false)),
                (side("", false), side("", true)),
                (side(check, false), side("", true)),
            ] {
                let from: Vec<&str> = from.iter().map(String::as_str).collect();
                let to: Vec<&str> = to.iter().map(String::as_str).collect();
                let (pair, after) =
                    run_ticked(EngineKind::Sqlite, (&from, &to), &[], None).expect("a file");
                assert_eq!(there(&after), there(&pair.wanted), "{to:#?}");
                assert_eq!(left_to_do(&pair, &after), Vec::<String>::new(), "{to:#?}");
            }
        }
    }
}

#[test]
fn a_mysql_key_of_a_column_in_another_case_is_written_as_a_column() {
    let from = [
        "CREATE TABLE phase17_p (id INT PRIMARY KEY, other INT NOT NULL UNIQUE)",
        "CREATE TABLE phase17_t (Id INT NOT NULL, Name VARCHAR(40) NOT NULL, `Q``ty` INT NOT NULL, \
         PRIMARY KEY (Id), KEY phase17_g (Name), KEY phase17_h (`Q``ty`), \
         CONSTRAINT phase17_f FOREIGN KEY (`Q``ty`) REFERENCES phase17_p (id))",
    ];
    let columns = "id INT NOT NULL, name VARCHAR(40) NOT NULL, `q``ty` INT NOT NULL";
    let key = "PRIMARY KEY (id)";
    let old = "KEY phase17_g (name), KEY phase17_h (`q``ty`)";
    let refers = "CONSTRAINT phase17_f FOREIGN KEY (`q``ty`) REFERENCES phase17_p";
    let rows = [
        "INSERT INTO phase17_p VALUES (1, 1)",
        "INSERT INTO phase17_t VALUES (1, 'x', 1)",
    ];
    for engine in MYSQL_FAMILY {
        for keys in [
            format!("{key}, {old}, KEY phase17_i (name), {refers} (id)"),
            format!("{key}, {old}, KEY phase17_i (name(10), `q``ty` DESC), {refers} (other)"),
            format!("{key}, {old}, UNIQUE KEY phase17_i (name(10)), {refers} (id)"),
            format!("{key}, {old}, UNIQUE KEY phase17_i (name, `q``ty`), {refers} (id)"),
            format!(
                "{key}, KEY phase17_g (name, id), KEY phase17_h (`q``ty`, name(5)), {refers} (id)"
            ),
            format!("PRIMARY KEY (id, name), {old}, {refers} (id)"),
            format!("PRIMARY KEY (id, name(10)), {old}, {refers} (other)"),
        ] {
            let to = [
                from[0],
                &format!("CREATE TABLE phase17_t ({columns}, {keys})"),
            ];
            let ticks = Some(EVERYTHING);
            let Some((pair, after)) = run_ticked(engine, (&from, &to), &rows, ticks) else {
                break;
            };
            assert_eq!(
                left_to_do(&pair, &after),
                Vec::<String>::new(),
                "{engine:?} {keys}"
            );
            assert_eq!(count(&pair.session, "SELECT * FROM phase17_t"), 1);
        }
    }
}
