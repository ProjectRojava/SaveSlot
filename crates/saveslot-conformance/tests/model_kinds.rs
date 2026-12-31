//! Every object kind, per engine (phase 10.10): the `model_kinds` / `model_other` fixture schemas
//! (`dev/fixtures/15_model_kinds.sql`, `dev/fixtures/crdb/…`) are introspected at `Sources` and
//! rendered to text, which is compared with `tests/snapshots/model_kinds_<engine>.txt`.
//!
//! Update the snapshots after an intended change with `SAVESLOT_UPDATE_SNAPSHOTS=1`, and read the
//! diff: the files are the readable record of what each engine reports. Oids, owners and
//! timestamps are left out so the text depends on the schema only. SQLite builds its own fixture.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets_skipping};
use saveslot_core::{EngineKind, dialect_for};
use saveslot_model::{Body, DatabaseModel, Level, ModelIndex, Object, ObjectId, SchemaModel};
use saveslot_pg::SessionHandle;

const SKIP_MYSQL: &str = "the snapshot fixture is PostgreSQL-shaped (types, sequences, policies); the MySQL kinds are tested in model_mysql.rs";

const SQLITE_FIXTURE: &[&str] = &[
    "CREATE TABLE account (id INTEGER PRIMARY KEY, region_id INTEGER REFERENCES region (code), email TEXT NOT NULL UNIQUE, balance REAL DEFAULT 0, CHECK (balance >= 0))",
    "CREATE TABLE region (code INTEGER PRIMARY KEY, name TEXT NOT NULL)",
    "CREATE INDEX account_region ON account (region_id) WHERE region_id IS NOT NULL",
    "CREATE VIEW rich_account AS SELECT id, email FROM account WHERE balance > 100",
    "CREATE TABLE audit (msg TEXT)",
    "CREATE TRIGGER account_audit AFTER INSERT ON account BEGIN INSERT INTO audit VALUES ('new'); END",
    "CREATE VIRTUAL TABLE note USING fts5(body)",
];

fn name_of(id: &ObjectId, names: &HashMap<ObjectId, String>) -> String {
    names
        .get(id)
        .cloned()
        .unwrap_or_else(|| "(not modeled)".into())
}

fn render_object(out: &mut String, o: &Object) {
    let _ = writeln!(out, "  {} {}", o.meta.kind.label(), o.meta.name);
    if let Some(c) = &o.meta.comment {
        let _ = writeln!(out, "    comment: {c}");
    }
    match &o.body {
        // Every sequence field is checked in `model_core`.
        Body::Sequence(_) => {}
        Body::None => {}
        Body::Table(t) => {
            for c in &t.columns {
                let mut line = format!("    column {} {}", c.name, c.type_name);
                if !c.nullable {
                    line.push_str(" not null");
                }
                if let Some(d) = &c.default {
                    let _ = write!(line, " default {d}");
                }
                if let Some(g) = c.generation_text() {
                    let _ = write!(line, " {g}");
                }
                if c.hidden {
                    line.push_str(" hidden");
                }
                if let Some(co) = &c.collation {
                    let _ = write!(line, " collate {co}");
                }
                if let Some(cm) = &c.comment {
                    let _ = write!(line, " -- {cm}");
                }
                let _ = writeln!(out, "{line}");
            }
            for c in &t.constraints {
                let _ = writeln!(
                    out,
                    "    constraint {} {:?}: {}",
                    c.name, c.kind, c.definition
                );
            }
            for i in &t.indexes {
                let _ = writeln!(
                    out,
                    "    index {} ({}){}{}{}",
                    i.name,
                    i.keys
                        .iter()
                        .map(|k| k.expr.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    if i.unique { " unique" } else { "" },
                    if i.primary { " primary" } else { "" },
                    i.predicate
                        .as_ref()
                        .map(|p| format!(" where {p}"))
                        .unwrap_or_default()
                );
            }
            if let Some(p) = &t.partition {
                let _ = writeln!(
                    out,
                    "    partition strategy={:?} key={:?} parent={:?} bound={:?} children={:?}",
                    p.strategy, p.key, p.parent, p.bound, p.children
                );
            }
            // The owner's and the administrators' privileges depend on the test server's roles.
            for g in o.meta.grants.iter().filter(|g| {
                o.meta.owner.as_deref() != Some(g.grantee.as_str())
                    && !matches!(g.grantee.as_str(), "admin" | "root" | "saveslot")
            }) {
                let _ = writeln!(
                    out,
                    "    grant {} to {}{}",
                    g.privilege,
                    g.grantee,
                    if g.grantable {
                        " with grant option"
                    } else {
                        ""
                    }
                );
            }
            if t.row_security {
                let _ = writeln!(out, "    row security");
            }
            if t.unlogged {
                let _ = writeln!(out, "    unlogged");
            }
        }
        Body::View(v) => {
            for c in &v.columns {
                let _ = writeln!(out, "    column {} {}", c.name, c.type_name);
            }
            for i in &v.indexes {
                let _ = writeln!(
                    out,
                    "    index {} ({})",
                    i.name,
                    i.keys
                        .iter()
                        .map(|k| k.expr.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            if let Some(d) = &v.definition {
                for l in d.lines() {
                    let _ = writeln!(out, "    | {}", l.trim_end());
                }
            }
        }
        Body::Routine(r) => {
            let _ = writeln!(
                out,
                "    {} returns {:?} language {:?}",
                r.arguments, r.returns, r.language
            );
            if let Some(s) = &r.source {
                for l in s.lines() {
                    let _ = writeln!(out, "    | {}", l.trim_end());
                }
            }
        }
        Body::Trigger(t) => {
            let _ = writeln!(
                out,
                "    on {}.{} {} {}{}",
                t.table.0,
                t.table.1,
                t.timing,
                t.events.join(" OR "),
                if t.enabled { "" } else { " (disabled)" }
            );
            if let Some(d) = &t.definition {
                let _ = writeln!(out, "    | {}", d.replace('\n', " "));
            }
        }
        Body::Type(t) => {
            let _ = writeln!(out, "    {:?}", t.shape);
            for l in t.source.iter().flat_map(|s| s.lines()) {
                let _ = writeln!(out, "    | {}", l.trim_end());
            }
        }
        Body::Domain(d) => {
            let _ = writeln!(
                out,
                "    {} default {:?} not null {} checks {:?}",
                d.base_type, d.default, d.not_null, d.checks
            );
            for l in d.source.iter().flat_map(|s| s.lines()) {
                let _ = writeln!(out, "    | {}", l.trim_end());
            }
        }
        Body::Event(e) => {
            let _ = writeln!(
                out,
                "    event {} {} by {}",
                e.schedule, e.status, e.definer
            );
        }
        Body::Generic(g) => {
            for (k, v) in &g.attrs {
                let _ = writeln!(out, "    {k}: {v}");
            }
            if let Some(s) = &g.source {
                for l in s.lines() {
                    let _ = writeln!(out, "    | {}", l.trim_end());
                }
            }
        }
    }
}

fn render(db: &DatabaseModel, dialect: &dyn saveslot_core::Dialect) -> String {
    let index = ModelIndex::build(db, dialect);
    let names: HashMap<ObjectId, String> = db
        .schemas
        .iter()
        .flat_map(|s| {
            s.objects
                .iter()
                .map(move |o| (o.meta.id.clone(), format!("{}.{}", s.name, o.meta.name)))
        })
        .collect();
    let mut out = String::new();
    for s in &db.schemas {
        let _ = writeln!(out, "schema {} ({})", s.name, s.level.label());
        // Members of extensions and server-made helpers are counted, not listed (what the
        // explorer hides by default).
        let (members, shown): (Vec<&Object>, Vec<&Object>) = s
            .objects
            .iter()
            .partition(|o| index.is_member(db, &o.meta.id));
        if !members.is_empty() {
            let _ = writeln!(
                out,
                "  ({} extension members and helpers hidden)",
                members.len()
            );
        }
        let mut objects = shown;
        objects.sort_by(|a, b| (a.meta.kind, &a.meta.name).cmp(&(b.meta.kind, &b.meta.name)));
        for o in objects {
            render_object(&mut out, o);
        }
        let mut deps: Vec<String> = s
            .dependencies
            .iter()
            .map(|d| {
                format!(
                    "  {} -> {} ({:?})",
                    name_of(&d.from, &names),
                    name_of(&d.to, &names),
                    d.kind
                )
            })
            .collect();
        deps.sort();
        deps.dedup();
        if !deps.is_empty() {
            let _ = writeln!(out, " dependencies:");
            for d in deps {
                let _ = writeln!(out, "{d}");
            }
        }
    }
    if !db.shared.is_empty() {
        let _ = writeln!(out, "shared (database level):");
    }
    for o in &db.shared {
        render_object(&mut out, o);
    }
    out
}

fn snapshot_path(engine: EngineKind) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots")
        .join(format!(
            "model_kinds_{}.txt",
            engine.display_name().to_lowercase()
        ))
}

fn check_snapshot(t: &Target, text: &str) {
    let path = snapshot_path(t.engine);
    if std::env::var_os("SAVESLOT_UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&path, text).expect("the snapshot is writable");
        return;
    }
    // Git may check the snapshot out with CRLF endings on Windows; the model text always uses LF.
    let want = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| {
            panic!(
                "{}: no snapshot at {} (run with SAVESLOT_UPDATE_SNAPSHOTS=1)",
                t.name(),
                path.display()
            )
        })
        .replace("\r\n", "\n");
    assert_eq!(
        text,
        want,
        "{}: the model differs from {} (SAVESLOT_UPDATE_SNAPSHOTS=1 updates it after review)",
        t.name(),
        path.display()
    );
}

fn introspect(s: &SessionHandle, schema: &str) -> SchemaModel {
    block_on(s.introspect_schema(schema, Level::Sources, 0)).expect("introspection succeeds")
}

#[test]
fn every_object_kind_is_modeled_as_the_snapshot_says() {
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
        if t.engine == EngineKind::DuckDb {
            eprintln!("SKIP DuckDB: its kinds are tested in saveslot-duckdb's model tests");
            continue;
        }
        let s = t.connect();
        let schemas: Vec<&str> = if t.engine == EngineKind::Sqlite {
            for sql in SQLITE_FIXTURE {
                ok(&t, &exec(&s, sql), sql);
            }
            vec!["main"]
        } else {
            let have = block_on(s.list_schemas()).expect("schemas");
            if !have.iter().any(|x| x.name == "model_kinds") {
                eprintln!(
                    "SKIP {}: the model_kinds fixture is not loaded (dev/fixtures/15_model_kinds.sql)",
                    t.name()
                );
                continue;
            }
            vec!["model_kinds", "model_other"]
        };
        let db = DatabaseModel {
            name: t.database().to_owned(),
            schemas: schemas.iter().map(|n| introspect(&s, n)).collect(),
            shared: if t.engine == EngineKind::Sqlite {
                vec![]
            } else {
                block_on(s.introspect_shared(0)).expect("shared objects")
            },
        };
        check_snapshot(&t, &render(&db, dialect_for(t.engine)));
    }
}
