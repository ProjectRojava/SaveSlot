//! The DDL generators against live engines (Phase 14e, 14f): for a random pair of schemas
//! (a, b), create `a`, apply what the diff says turns it into `b`, read the database back and
//! compare. An empty comparison is the proof. PostgreSQL and CockroachDB use a schema of their
//! own per pair (`phase14_prop_…`), SQLite a file of its own.
//!
//! `SAVESLOT_DDL_PAIRS` sets the number of pairs per engine (default 8; the weekly CI run
//! uses 1,000 on PostgreSQL and 100 on CockroachDB, where a pair takes many seconds).

use proptest::strategy::{Strategy, ValueTree};
use proptest::test_runner::TestRunner;
use saveslot_conformance::{DUCKDB_DDL, MYSQL_FAMILY, Target, block_on, exec, ok, targets};
use saveslot_core::{Capabilities, EngineKind, SchemaStatement};
use saveslot_model::{Body, DatabaseModel, Level, ObjectKind, SchemaModel};
use saveslot_pg::SessionHandle;
use saveslot_schema::generate::{ROLES, database};
use saveslot_schema::{DdlError, DdlOptions, DiffOptions, Side, Subject, ddl_text, diff, script};

fn pairs() -> usize {
    std::env::var("SAVESLOT_DDL_PAIRS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8)
}

/// The generated schema, moved to `schema`.
fn moved(mut model: DatabaseModel, database: &str, schema: &str) -> DatabaseModel {
    model.name = database.to_owned();
    for s in &mut model.schemas {
        s.name = schema.to_owned();
        for o in &mut s.objects {
            if let Body::Sequence(q) = &mut o.body
                && let Some((owner, ..)) = &mut q.owned_by
            {
                *owner = schema.to_owned();
            }
            if let Body::Table(t) = &mut o.body {
                for f in t.constraints.iter_mut().filter_map(|c| c.foreign.as_mut()) {
                    f.schema = schema.to_owned();
                }
                if let Some(partition) = &mut t.partition {
                    for (parent, _) in partition.parent.iter_mut().chain(&mut partition.children) {
                        *parent = schema.to_owned();
                    }
                }
            }
        }
    }
    model
}

fn read(t: &Target, s: &SessionHandle, schema: &str) -> DatabaseModel {
    let mut read: SchemaModel = block_on(s.introspect_schema(schema, Level::Sources, 1))
        .unwrap_or_else(|e| panic!("{}: {e}", t.name()));
    block_on(s.read_create_details(&mut read)).unwrap_or_else(|e| panic!("{}: {e}", t.name()));
    DatabaseModel {
        name: t.database().to_owned(),
        schemas: vec![read],
        shared: Vec::new(),
    }
}

/// Kinds defined by text, which a server writes its own way.
fn is_code(kind: ObjectKind) -> bool {
    matches!(
        kind,
        ObjectKind::Function
            | ObjectKind::Procedure
            | ObjectKind::Trigger
            | ObjectKind::Rule
            | ObjectKind::Policy
    )
}

/// The statements that turn `from` into `to`. A schema as generated (`written` = false) names
/// no owners and spells definitions its own way, so neither is compared against it.
fn statements(
    t: &Target,
    from: &DatabaseModel,
    to: &DatabaseModel,
    as_read: bool,
    caps: Capabilities,
) -> Result<Vec<SchemaStatement>, DdlError> {
    let side = |model| Side {
        model,
        engine: t.engine,
    };
    let options = DiffOptions {
        ignore_owners: !as_read,
        ..DiffOptions::default()
    };
    let mut changes = diff(side(from), side(to), &options).expect("comparable");
    if !as_read {
        // `depends_on` is not used by `script`.
        // A MySQL or MariaDB view is stored as the server rewrote it (`select `t`.`id` AS `id` …`).
        let unspelled =
            |kind| is_code(kind) || (t.engine.is_mysql_family() && kind == ObjectKind::View);
        changes.retain(|c| {
            !matches!(&c.object, Subject::Object(k) if unspelled(k.kind)
                && from.schemas.iter().any(|s| s.objects.iter().any(|o| o.meta.name == k.name)))
        });
    }
    let options = DdlOptions {
        owners: true,
        grants: true,
        fixed_indexed_types: !caps.contains(Capabilities::RETYPE_INDEXED_COLUMN),
        ..DdlOptions::default()
    };
    script(&changes, side(from), side(to), &options)
}

fn apply(t: &Target, s: &SessionHandle, from: &DatabaseModel, to: &DatabaseModel, as_read: bool) {
    let caps = s.info().capabilities;
    let unwritable = |from: &DatabaseModel, e: DdlError| -> Vec<SchemaStatement> {
        panic!("{}: {e}\nfrom {from:#?}\nto {to:#?}", t.name())
    };
    let script = match statements(t, from, to, true, caps) {
        // CockroachDB before 26.4 refuses this change, and so does the generator.
        Err(DdlError::Unsupported { object, reason })
            if !caps.contains(Capabilities::RETYPE_INDEXED_COLUMN)
                && reason.contains("while the index") =>
        {
            eprintln!("{}: not applied: {object}: {reason}", t.name());
            return;
        }
        script => script.unwrap_or_else(|e| unwritable(from, e)),
    };
    if script.is_empty() {
        return;
    }
    let text: Vec<&str> = script.iter().map(|s| s.sql.as_str()).collect();
    block_on(s.run_schema(script.clone()))
        .unwrap_or_else(|e| panic!("{}: {e}\nrunning:\n{}", t.name(), text.join(";\n")));
    let got = read(t, s, &to.schemas[0].name);
    let left_over = statements(t, &got, to, as_read, caps).unwrap_or_else(|e| unwritable(&got, e));
    let left_over: Vec<&str> = left_over.iter().map(|s| s.sql.as_str()).collect();
    assert!(
        left_over.is_empty(),
        "{}: still different after\n{}\nwould need:\n{}",
        t.name(),
        text.join(";\n"),
        left_over.join(";\n")
    );
}

/// Drops the schema even when the test fails.
struct Cleanup<'a> {
    session: &'a SessionHandle,
    schema: Option<String>,
}

impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        if let Some(schema) = &self.schema {
            let _ = exec(
                self.session,
                &format!("DROP SCHEMA IF EXISTS {schema} CASCADE"),
            );
        }
    }
}

/// Drops the private database of a MySQL or MariaDB pair even when the test fails.
struct DropDatabase<'a> {
    target: &'a Target,
    name: String,
}

impl Drop for DropDatabase<'_> {
    fn drop(&mut self) {
        self.target.drop_private_database(&self.name);
    }
}

/// MySQL and MariaDB: the schema is a database, which the test user may not create, so a private
/// one is made for the pair (and again between its two halves).
fn mysql_pair(t: &Target, n: usize, a: DatabaseModel, b: DatabaseModel) {
    let name = format!("phase16h_prop_{}_{n}", std::process::id());
    let _drop = DropDatabase {
        target: t,
        name: name.clone(),
    };
    let (a, b) = (moved(a, t.database(), &name), moved(b, t.database(), &name));
    let empty = DatabaseModel {
        name: t.database().to_owned(),
        schemas: vec![SchemaModel::new(&name, Level::Sources)],
        shared: Vec::new(),
    };
    let s = t.create_private_database(&name);
    apply(t, &s, &empty, &b, false);
    let wanted = read(t, &s, &name);
    let s = t.create_private_database(&name);
    apply(t, &s, &empty, &a, false);
    let got = read(t, &s, &name);
    apply(t, &s, &got, &wanted, true);
}

fn pair(t: &Target, n: usize, a: DatabaseModel, b: DatabaseModel) {
    if t.engine == EngineKind::DuckDb {
        eprintln!("SKIP DuckDB: {DUCKDB_DDL}");
        return;
    }
    if MYSQL_FAMILY.contains(&t.engine) {
        return mysql_pair(t, n, a, b);
    }
    let s = t.connect();
    let server = t.engine != EngineKind::Sqlite;
    let schema = if server {
        format!("phase14_prop_{}_{n}", std::process::id())
    } else {
        t.schema().to_owned()
    };
    let _cleanup = Cleanup {
        session: &s,
        schema: server.then(|| schema.clone()),
    };
    let mut empty = DatabaseModel {
        name: t.database().to_owned(),
        schemas: Vec::new(),
        shared: Vec::new(),
    };
    if !server {
        empty
            .schemas
            .push(SchemaModel::new(&schema, Level::Sources));
    }
    let a = moved(a, t.database(), &schema);
    let b = moved(b, t.database(), &schema);
    if server {
        for role in ROLES {
            // It stays on the test server; a second creation is refused, which is fine.
            let _ = exec(&s, &format!("CREATE ROLE {role}"));
        }
    }
    let fresh = |s: &SessionHandle| {
        if server {
            let drop = format!("DROP SCHEMA IF EXISTS {schema} CASCADE");
            ok(t, &exec(s, &drop), &drop);
            let path = format!("SET search_path TO {schema}");
            ok(t, &exec(s, &path), &path);
        }
    };
    // Both are built from nothing and read back, so that the change from one to the other is
    // between definitions as the server writes them. SQLite gets a second file for that.
    fresh(&s);
    apply(t, &s, &empty, &b, false);
    let wanted = read(t, &s, &schema);
    let other;
    let s2 = if server {
        fresh(&s);
        &s
    } else {
        other = targets()
            .into_iter()
            .find(|o| o.engine == t.engine)
            .expect("the engine is configured");
        &other.connect()
    };
    apply(t, s2, &empty, &a, false);
    let got = read(t, s2, &schema);
    apply(t, s2, &got, &wanted, true);
}

#[test]
fn applying_the_difference_of_two_random_schemas_turns_one_into_the_other() {
    let count = pairs();
    let engines: Vec<EngineKind> = targets().iter().map(|t| t.engine).collect();
    for engine in engines {
        let strategy = database(engine);
        let mut runner = TestRunner::deterministic();
        for n in 0..count {
            let mut next = || {
                strategy
                    .new_tree(&mut runner)
                    .expect("a schema is generated")
                    .current()
            };
            let (a, b) = (next(), next());
            // A fresh target per pair gives SQLite an empty file.
            let t = targets()
                .into_iter()
                .find(|t| t.engine == engine)
                .expect("the engine is configured");
            pair(&t, n, a, b);
        }
        eprintln!("{engine:?}: {count} schema pairs applied");
    }
}

/// What the DDL tab shows for PostgreSQL, run on an empty schema, gives the same model (14e
/// acceptance 2). The other engines show their own `CREATE` text.
#[test]
fn the_ddl_tab_text_recreates_the_relations_of_a_schema() {
    for t in targets()
        .into_iter()
        .filter(|t| t.engine == EngineKind::Postgres)
    {
        let s = t.connect();
        let (from, to) = (
            format!("phase14_tab_{}", std::process::id()),
            format!("phase14_tab_copy_{}", std::process::id()),
        );
        let _a = Cleanup {
            session: &s,
            schema: Some(from.clone()),
        };
        let _b = Cleanup {
            session: &s,
            schema: Some(to.clone()),
        };
        for sql in [
            format!("CREATE SCHEMA {from}"),
            format!("SET search_path TO {from}"),
            "CREATE TABLE parent (id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY, code text NOT NULL UNIQUE)".into(),
            "CREATE TABLE child (id serial PRIMARY KEY, \"Full Name\" text COLLATE \"C\" DEFAULT 'n/a', qty integer DEFAULT 1 CHECK (qty >= 0), twice integer GENERATED ALWAYS AS (qty * 2) STORED, parent integer REFERENCES parent (id) ON DELETE CASCADE)".into(),
            "CREATE INDEX child_name ON child (lower(\"Full Name\") DESC) INCLUDE (qty) WHERE qty > 0".into(),
            "COMMENT ON TABLE child IS 'it''s the child'".into(),
            "COMMENT ON COLUMN child.qty IS 'how many'".into(),
            "CREATE TABLE events (at date NOT NULL, note text) PARTITION BY RANGE (at)".into(),
            "CREATE TABLE events_2026 PARTITION OF events FOR VALUES FROM ('2026-01-01') TO ('2027-01-01')".into(),
            "CREATE VIEW busy AS SELECT id, qty FROM child WHERE qty > 1".into(),
        ] {
            ok(&t, &exec(&s, &sql), &sql);
        }
        let original = read(&t, &s, &from);
        let path = format!("CREATE SCHEMA {to}");
        ok(&t, &exec(&s, &path), &path);
        let path = format!("SET search_path TO {to}");
        ok(&t, &exec(&s, &path), &path);
        for name in ["parent", "child", "events", "events_2026", "busy"] {
            let text = ddl_text(&original, t.engine, &from, name)
                .unwrap_or_else(|e| panic!("{name}: {e}"))
                .replace(&format!("\"{from}\""), &format!("\"{to}\""))
                .replace(&format!("{from}."), &format!("{to}."));
            for statement in saveslot_core::sql::split(&text) {
                let sql = statement.text(&text);
                ok(&t, &exec(&s, sql), sql);
            }
        }
        let copy = read(&t, &s, &to);
        let left_over: Vec<String> = statements(
            &t,
            &moved(original, t.database(), &to),
            &copy,
            false,
            s.info().capabilities,
        )
        .expect("writable")
        .into_iter()
        .map(|s| s.sql)
        .collect();
        assert!(left_over.is_empty(), "{left_over:#?}");
    }
}
