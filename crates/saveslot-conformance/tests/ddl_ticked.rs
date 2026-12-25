//! A migration with only some of its changes ticked, on real SQLite files: for two random tables
//! (with an index, triggers, views and a table that points at them) and random ticks, the script
//! makes the ticked changes and no other, and keeps the rows.
//!
//! `SAVESLOT_DDL_PAIRS` sets the number of pairs, 25 times over (default 8, so 200 pairs).

use std::collections::BTreeMap;

use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;
use saveslot_conformance::{Target, block_on, exec, ok, targets};
use saveslot_core::{EngineKind, ExecOptions, StatementOutcome};
use saveslot_model::{Body, DatabaseModel, Level, TableBody};
use saveslot_pg::SessionHandle;
use saveslot_schema::{
    AlterOp, Change, ChangeKind, DdlError, DdlOptions, DiffOptions, Migration, Side, Subject,
    describe_change, diff,
};

const TYPES: [&str; 4] = ["INTEGER", "INT", "TEXT", "BIGINT"];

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
    fn sql(&self) -> Vec<String> {
        let there: Vec<(&str, &str, bool, bool)> = ["a", "b", "c", "d", "e"]
            .into_iter()
            .zip(&self.columns)
            .filter(|(n, c)| c.0 || matches!(*n, "a" | "b"))
            .map(|(n, c)| (n, TYPES[usize::from(c.1) % TYPES.len()], c.2, c.3))
            .collect();
        let named = |i: u8| there[usize::from(i) % there.len()].0;
        let strict = self.strict && there.iter().all(|c| c.1 != "BIGINT");
        // Only of columns both sides have and whose values differ.
        let key: Vec<&str> = match self.key {
            None => Vec::new(),
            Some((0..=99, ..)) => vec!["a"],
            Some((100..=170, ..)) => vec!["tag"],
            Some(_) => vec!["a", "tag"],
        };
        let (_, on_column, descending, counted) = self.key.unwrap_or_default();
        let without_rowid = self.without_rowid && !key.is_empty();
        let integer = there.iter().any(|c| [c.0] == key[..] && c.1 == "INTEGER");
        let counted = counted && integer && !without_rowid;
        let on_column = key.len() == 1 && (on_column || counted);
        let direction = if descending && !counted { " DESC" } else { "" };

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
            if *not_null || *default {
                line += if *type_name == "TEXT" {
                    " DEFAULT 'y'"
                } else {
                    " DEFAULT 7"
                };
            }
            lines.push(line);
        }
        if let Some((of, stored)) = self.generated {
            let kind = if stored { "STORED" } else { "VIRTUAL" };
            lines.push(format!(
                "g TEXT GENERATED ALWAYS AS ({} || 'x') {kind}",
                named(of)
            ));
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
            lines.push(format!(
                "CONSTRAINT phase17_k CHECK ({on} IS NULL OR {on} <> 99)"
            ));
        }
        if self.foreign {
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
                out.push(
                    "CREATE TRIGGER phase17_s INSTEAD OF INSERT ON phase17_v BEGIN \
                     INSERT INTO phase17_log VALUES (new.tag); END"
                        .to_owned(),
                );
            }
        }
        if let Some(on) = self.trigger {
            out.push(format!(
                "CREATE TRIGGER phase17_r AFTER INSERT ON phase17_t BEGIN \
                 INSERT INTO phase17_log VALUES (new.{}); END",
                named(on)
            ));
        }
        if self.child && (key == ["a"] || self.unique) {
            let to = if key == ["a"] { "a" } else { "b" };
            out.push(format!(
                "CREATE TABLE phase17_c (x INTEGER, CONSTRAINT phase17_cf FOREIGN KEY (x) \
                 REFERENCES phase17_t ({to}))"
            ));
        }
        out
    }
}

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

fn side(model: &DatabaseModel) -> Side<'_> {
    Side {
        model,
        engine: EngineKind::Sqlite,
    }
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

/// Runs the ticked changes of one pair. `false` when the script was refused because two changes
/// need each other.
fn check(from: &Pick, to: &Pick, ticks: &[(u8, bool)], order: bool) -> bool {
    let (t, u) = (sqlite(), sqlite());
    let (s, other) = (t.connect(), u.connect());
    for sql in from.sql() {
        ok(&t, &exec(&s, &sql), &sql);
    }
    for sql in to.sql() {
        ok(&u, &exec(&other, &sql), &sql);
    }
    let (live, wanted) = (read(&t, &s), read(&u, &other));
    let (old, new) = (table(&live), table(&wanted));

    // Three rows; the last holds NULL wherever both sides take one.
    ok(
        &t,
        &exec(&s, "INSERT INTO phase17_p VALUES (1), (2), (3)"),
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
        ok(&t, &exec(&s, &sql), &sql);
    }
    if from.sql().iter().any(|sql| sql.contains("phase17_c ")) {
        ok(&t, &exec(&s, "INSERT INTO phase17_c VALUES (1)"), "child");
    }

    let options = DiffOptions {
        compare_column_order: order,
        ..DiffOptions::default()
    };
    let compare = |from| diff(side(from), side(&wanted), &options).expect("comparable");
    let mut m = Migration::new(compare(&live));
    for i in 0..m.changes().len() {
        m.set(i, true);
    }
    for (at, on) in ticks {
        if !m.changes().is_empty() {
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
            from.sql().join(";\n"),
            to.sql().join(";\n"),
            words(&ticked),
            words(&rest)
        )
    };
    let script = match m.script(side(&live), side(&wanted), &DdlOptions::default()) {
        Ok(script) => script,
        Err(DdlError::Unsupported { reason, .. }) if reason.contains("Also tick") => {
            assert!(!rest.is_empty(), "{reason}\n{}", context());
            return false;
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
    let before = rows(&s, &kept);
    assert_eq!(before.len(), 3);
    block_on(s.run_schema(script)).unwrap_or_else(|e| panic!("{e}\n{}", context()));
    assert_eq!(rows(&s, &kept), before, "{}", context());

    // A new column goes last when the table is not rebuilt, which can be another order.
    let order = order && !op(&|op| matches!(op, AlterOp::AddColumn(_)));
    let after = read(&t, &s);
    assert_eq!(
        listed(&compare(&after), &after, &wanted, order),
        listed(&rest, &live, &wanted, order),
        "{}",
        context()
    );
    true
}

#[test]
fn a_script_makes_the_ticked_changes_and_no_other() {
    let pairs = std::env::var("SAVESLOT_DDL_PAIRS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8usize)
        * 25;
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
        if !check(&case.0, &case.1, &case.2, case.3) {
            refused += 1;
        }
    }
    eprintln!("{pairs} pairs, {refused} refused");
    // Refusing is for the few changes that need each other, not a way out.
    assert!(refused * 10 < pairs, "{refused} of {pairs} refused");
}
