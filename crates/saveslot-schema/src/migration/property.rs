//! For any two schemas and any ticking and unticking, on every engine: what exists on both sides
//! is never dropped by the ticked changes without being made again by them. Read from the model
//! the changes leave, so nothing here knows which changes belong together.

use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;
use saveslot_core::EngineKind;
use saveslot_model::{
    Body, Constraint, ConstraintKind, DatabaseModel, Object, ObjectKind, TableBody,
};

use super::*;
use crate::applied::applied;
use crate::diff::{DiffOptions, diff, generated_name};
use crate::{DdlFile, read_ddl};

const ENGINES: [EngineKind; 5] = [
    EngineKind::Sqlite,
    EngineKind::Postgres,
    EngineKind::Cockroach,
    EngineKind::MySql,
    EngineKind::MariaDb,
];

/// `(there, type, NOT NULL, default)`.
type ColumnPick = (bool, u8, bool, bool);

/// What one side holds. The names are the same on both sides, what they stand for is not.
#[derive(Debug, Clone)]
struct Pick {
    /// Of `a` to `d` in `t` and in `u`. `a` is always there.
    columns: [Vec<ColumnPick>; 2],
    /// `(name, column)`; the name differs, a table has one key all the same.
    key: Option<(bool, u8)>,
    /// `(kind, column, named)`: unique, check, foreign key.
    constraints: Vec<(u8, u8, bool)>,
    /// `(name, column, unique, descending)`.
    indexes: Vec<(u8, u8, bool, bool)>,
    /// `(how it is written, column, materialized)`.
    view: Option<(u8, u8, bool)>,
    trigger: Option<(u8, bool)>,
    /// The function's argument type, and the type or domain `k`.
    function: u8,
    kind: Option<(bool, u8)>,
    /// A column of type `k`, and one with a sequence behind it.
    uses: (bool, bool),
}

fn pick() -> impl Strategy<Value = Pick> {
    let columns = || prop::collection::vec(any::<ColumnPick>(), 4);
    (
        (columns(), columns()),
        prop::option::of(any::<(bool, u8)>()),
        prop::collection::vec(any::<(u8, u8, bool)>(), 0..4),
        prop::collection::vec(any::<(u8, u8, bool, bool)>(), 0..3),
        prop::option::weighted(0.8, any::<(u8, u8, bool)>()),
        prop::option::weighted(0.8, any::<(u8, bool)>()),
        any::<u8>(),
        prop::option::of(any::<(bool, u8)>()),
        any::<(bool, bool)>(),
    )
        .prop_map(
            |((t, u), key, constraints, indexes, view, trigger, function, kind, uses)| Pick {
                columns: [t, u],
                key,
                constraints,
                indexes,
                view,
                trigger,
                function,
                kind,
                uses,
            },
        )
}

impl Pick {
    fn columns_of(&self, table: usize) -> Vec<(&'static str, &ColumnPick)> {
        ["a", "b", "c", "d"]
            .into_iter()
            .zip(&self.columns[table])
            .filter(|(n, c)| c.0 || *n == "a")
            .collect()
    }

    fn named(&self, table: usize, i: u8) -> &'static str {
        let there = self.columns_of(table);
        there[usize::from(i) % there.len()].0
    }

    fn sql(&self, engine: EngineKind) -> String {
        let server = matches!(engine, EngineKind::Postgres | EngineKind::Cockroach);
        let mysql = engine.is_mysql_family();
        let types = if mysql {
            ["int", "bigint", "varchar(40)"]
        } else if engine == EngineKind::Sqlite {
            ["INTEGER", "INT", "TEXT"]
        } else {
            ["integer", "bigint", "text"]
        };
        let mut out = Vec::new();
        if server {
            if let Some((domain, n)) = self.kind {
                out.push(match (domain, n % 2) {
                    (true, 0) => "CREATE DOMAIN k AS integer".to_owned(),
                    (true, _) => "CREATE DOMAIN k AS text".to_owned(),
                    (false, 0) => "CREATE TYPE k AS ENUM ('x', 'y')".to_owned(),
                    (false, _) => "CREATE TYPE k AS ENUM ('y', 'z')".to_owned(),
                });
            }
            if self.uses.1 {
                out.push("CREATE SEQUENCE q".to_owned());
            }
            let result = if self.function.is_multiple_of(2) {
                "trigger"
            } else {
                "integer"
            };
            out.push(format!(
                "CREATE FUNCTION f() RETURNS {result} LANGUAGE plpgsql AS $$ BEGIN \
                 RETURN NULL; END $$"
            ));
        }
        for (at, table) in ["u", "t"].into_iter().enumerate() {
            let mut lines: Vec<String> = self
                .columns_of(1 - at)
                .into_iter()
                .map(|(name, &(_, kind, not_null, default))| {
                    let kind = types[usize::from(kind) % 3];
                    let not_null = if not_null { " NOT NULL" } else { "" };
                    let default = match (default, kind) {
                        (false, _) => "",
                        (true, "TEXT" | "text" | "varchar(40)") => " DEFAULT 'x'",
                        (true, _) => " DEFAULT 7",
                    };
                    format!("{name} {kind}{not_null}{default}")
                })
                .collect();
            if table == "t" {
                if server && self.kind.is_some() && self.uses.0 {
                    lines.push("e k".to_owned());
                }
                if server && self.uses.1 {
                    lines.push("s bigint DEFAULT nextval('q'::regclass)".to_owned());
                }
                self.table_constraints(mysql, &mut lines);
            }
            out.push(format!("CREATE TABLE {table} ({})", lines.join(", ")));
        }
        for (i, &(name, on, unique, descending)) in self.indexes.iter().enumerate() {
            out.push(format!(
                "CREATE {}INDEX {}{i} ON t ({}{})",
                if unique { "UNIQUE " } else { "" },
                // Also the name a constraint may have, on the other side.
                if name.is_multiple_of(3) && !self.has_constraint(i) {
                    "n"
                } else {
                    "i"
                },
                self.named(0, on),
                if descending { " DESC" } else { "" }
            ));
        }
        self.code(engine, &mut out);
        out.join(";\n") + ";"
    }

    fn has_constraint(&self, i: usize) -> bool {
        self.constraints.len() > i
    }

    fn table_constraints(&self, mysql: bool, lines: &mut Vec<String>) {
        if let Some((name, on)) = self.key {
            let name = if name { "t_pkey" } else { "other_key" };
            lines.push(format!(
                "CONSTRAINT {name} PRIMARY KEY ({})",
                self.named(0, on)
            ));
        }
        for (i, &(kind, on, named)) in self.constraints.iter().enumerate() {
            let on = self.named(0, on);
            let name = if named {
                format!("CONSTRAINT n{i} ")
            } else {
                String::new()
            };
            lines.push(match kind % 3 {
                0 if mysql && !named => format!("UNIQUE KEY n{i} ({on})"),
                0 => format!("{name}UNIQUE ({on})"),
                1 => format!("{name}CHECK ({on} IS NOT NULL)"),
                _ => format!("{name}FOREIGN KEY ({on}) REFERENCES u (a)"),
            });
        }
    }

    fn code(&self, engine: EngineKind, out: &mut Vec<String>) {
        let server = matches!(engine, EngineKind::Postgres | EngineKind::Cockroach);
        if let Some((how, on, materialized)) = self.view {
            let (of_t, of_u) = (self.named(0, on), self.named(1, on));
            let query = match how % 5 {
                0 => format!("SELECT t.a, t.{of_t} AS z FROM t"),
                1 => format!("SELECT t.a, u.{of_u} AS z FROM t JOIN u ON t.a = u.a"),
                2 => format!("SELECT x.a, y.{of_u} AS z FROM t x JOIN u AS y ON x.a = y.a"),
                3 => format!("SELECT a, {of_t} AS z FROM t WHERE t.a IS NOT NULL"),
                _ => format!("SELECT a, {of_u} AS z FROM u"),
            };
            let kind = if materialized && server {
                "MATERIALIZED VIEW"
            } else {
                "VIEW"
            };
            out.push(format!("CREATE {kind} v AS {query}"));
            out.push("CREATE VIEW w AS SELECT v.a FROM v".to_owned());
        }
        if let Some((on, on_u)) = self.trigger {
            let table = usize::from(on_u);
            let on = self.named(table, on);
            let name = ["t", "u"][table];
            match engine {
                EngineKind::Sqlite => out.push(format!(
                    "CREATE TRIGGER r_{name} AFTER INSERT ON {name} WHEN new.{on} IS NOT NULL \
                     BEGIN DELETE FROM u WHERE u.a = 0; END"
                )),
                EngineKind::Postgres | EngineKind::Cockroach => {
                    out.push(format!(
                        "CREATE TRIGGER r_{name} AFTER INSERT ON {name} FOR EACH ROW \
                         WHEN (new.{on} IS NOT NULL) EXECUTE FUNCTION f()"
                    ));
                    out.push(format!(
                        "CREATE POLICY o_{name} ON {name} USING ({on} IS NOT NULL)"
                    ));
                }
                _ => {}
            }
        }
    }
}

fn model(engine: EngineKind, pick: &Pick) -> DatabaseModel {
    let file = DdlFile {
        name: "t.sql".into(),
        text: pick.sql(engine),
    };
    let schema = engine.is_mysql_family().then_some("db");
    let read = read_ddl(engine, "db", schema, &[file]);
    assert_eq!(read.reports, [], "{engine:?}: {}", pick.sql(engine));
    read.model
}

fn is_relation(o: &Object) -> bool {
    o.meta.kind.is_relation()
}

/// The names of what exists on both sides and not in `result`.
fn lost(left: &DatabaseModel, right: &DatabaseModel, result: &DatabaseModel) -> Vec<String> {
    let objects = |m: &DatabaseModel| -> Vec<(String, Object)> {
        let of = |s: &saveslot_model::SchemaModel| {
            let name = s.name.clone();
            let objects = s.objects.clone();
            objects.into_iter().map(move |o| (name.clone(), o))
        };
        m.schemas.iter().flat_map(of).collect()
    };
    let (old, new, now) = (objects(left), objects(right), objects(result));
    let same = |(s, a): &(String, Object), (t, b): &(String, Object)| {
        let types = |k| matches!(k, ObjectKind::Type | ObjectKind::Domain);
        let kind = a.meta.kind == b.meta.kind
            || (is_relation(a) && is_relation(b))
            || (types(a.meta.kind) && types(b.meta.kind));
        s == t && kind && a.meta.name == b.meta.name
    };
    let mut out = Vec::new();
    for o in &old {
        let Some(n) = new.iter().find(|n| same(o, n)) else {
            continue;
        };
        let Some(r) = now.iter().find(|r| same(o, r)) else {
            out.push(format!("{} {}", o.1.meta.kind.label(), o.1.meta.name));
            continue;
        };
        if let (Body::Table(o), Body::Table(n), Body::Table(r)) = (&o.1.body, &n.1.body, &r.1.body)
        {
            lost_in_table(o, n, r, &mut out);
        }
    }
    out
}

fn lost_in_table(old: &TableBody, new: &TableBody, now: &TableBody, out: &mut Vec<String>) {
    let has = |t: &TableBody, name: &str| t.constraints.iter().any(|c| c.name == name);
    // MySQL makes the index of a foreign key itself, with the key's name.
    let index =
        |t: &TableBody, name: &str| t.indexes.iter().any(|i| i.name == name) || has(t, name);
    // What nobody named has a number, so it can be there under another name.
    let there = |c: &Constraint| {
        let shape = |c: &Constraint| (c.kind, c.columns.clone(), c.check_expr.clone());
        now.constraints.iter().any(|d| shape(d) == shape(c))
    };
    let gone = |name: &str| {
        let wanted = new.constraints.iter().find(|d| d.name == *name);
        wanted.is_some_and(|d| !there(d)) && !index(now, name)
    };
    for c in old.constraints.iter().filter(|c| !generated_name(&c.name)) {
        if gone(&c.name) {
            out.push(format!("constraint {}", c.name));
        }
    }
    for i in old.indexes.iter().filter(|i| !generated_name(&i.name)) {
        let wanted = new.indexes.iter().any(|j| j.name == i.name);
        if (wanted && !index(now, &i.name)) || gone(&i.name) {
            out.push(format!("index {}", i.name));
        }
    }
    // A key is the table's, and a check nobody named is one of so many.
    let count = |t: &TableBody, kind: ConstraintKind, any: bool| {
        let of = |c: &&Constraint| c.kind == kind && (any || generated_name(&c.name));
        t.constraints.iter().filter(of).count()
    };
    for (kind, any) in [
        (ConstraintKind::PrimaryKey, true),
        (ConstraintKind::Check, false),
    ] {
        if count(now, kind, true) < count(old, kind, any).min(count(new, kind, any)) {
            out.push(format!("a {kind:?}"));
        }
    }
}

/// Whether the ticked changes can be made; `false` when they are refused.
fn holds(
    engine: EngineKind,
    m: &Migration,
    left: &DatabaseModel,
    right: &DatabaseModel,
    context: &dyn Fn() -> String,
) -> bool {
    let side = |model| Side { model, engine };
    match applied(&m.ticked_changes(), side(left), side(right)) {
        Ok(result) => {
            let ticked: Vec<String> = m.ticked_changes().iter().map(describe).collect();
            let lost = lost(left, right, &result);
            assert!(
                lost.is_empty(),
                "{lost:?} lost by {ticked:#?}\n{}",
                context()
            );
            true
        }
        Err(DdlError::Unsupported { reason, .. }) if reason.contains("Also tick") => false,
        Err(e) => panic!("{e}\n{}", context()),
    }
}

/// Checks the default ticks and every step of `ticks` for each pair of schemas `sides` makes, and
/// that a script is seldom refused.
fn check_all<S: Strategy>(
    engine: EngineKind,
    sides: &S,
    model: impl Fn(&S::Value) -> DatabaseModel,
) {
    let pairs = std::env::var("SAVESLOT_DDL_PAIRS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8usize)
        * 25;
    let strategy = (
        sides,
        sides,
        prop::collection::vec(any::<(u8, bool)>(), 0..10),
    );
    let mut runner = TestRunner::deterministic();
    let (mut made, mut refused) = (0, 0);
    for _ in 0..pairs {
        let (from, to, ticks) = strategy.new_tree(&mut runner).expect("a pair").current();
        let (left, right) = (model(&from), model(&to));
        let context = || format!("{engine:?} from\n{from:#?}\nto\n{to:#?}");
        let side = |model| Side { model, engine };
        let changes = diff(side(&left), side(&right), &DiffOptions::default());
        let mut m = Migration::new(changes.expect("comparable"));
        let mut check = |m: &Migration| {
            made += 1;
            refused += usize::from(!holds(engine, m, &left, &right, &context));
        };
        check(&m);
        for (at, on) in ticks {
            if !m.changes().is_empty() {
                m.set(usize::from(at) % m.changes().len(), on);
                check(&m);
            }
        }
    }
    assert!(
        refused * 50 < made,
        "{engine:?}: {refused} of {made} refused"
    );
}

#[test]
fn nothing_that_exists_on_both_sides_is_dropped_and_not_made_again() {
    for engine in ENGINES {
        check_all(engine, &pick(), |pick| model(engine, pick));
    }
}

#[test]
fn nor_is_a_type_a_partition_or_another_kind_of_object() {
    for engine in ENGINES {
        check_all(engine, &crate::generate::database(engine), Clone::clone);
    }
}
