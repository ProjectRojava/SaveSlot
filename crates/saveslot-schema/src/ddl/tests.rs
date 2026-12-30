//! The DDL of every core kind and option, per dialect, against a reviewed snapshot
//! (`SAVESLOT_UPDATE_SNAPSHOTS=1` rewrites them), and the rules that are not visible in one.

use saveslot_core::{EngineKind, IndexKey, Placement, SchemaStatement};
use saveslot_model::{
    Body, Column, Constraint, ConstraintKind, DatabaseModel, ForeignRef, GeneratedColumn, Grant,
    Identity, Index, Level, Object, ObjectId, ObjectKind, SchemaModel, SequenceBody,
    SequenceOptions, TableBody, ViewBody,
};

use super::{DdlError, DdlOptions, migration};
use crate::diff::{DiffOptions, Side};

mod code;
mod kinds;
mod mysql;
mod mysql_alter;

fn column(name: &str, type_name: &str) -> Column {
    Column {
        auto_increment: false,
        on_update: None,
        invisible: false,
        unsigned: false,
        ordinal: 0,
        name: name.into(),
        type_name: type_name.into(),
        nullable: true,
        default: None,
        identity: None,
        generated: None,
        hidden: false,
        collation: None,
        comment: None,
    }
}

fn key(name: &str, kind: ConstraintKind, columns: &[&str]) -> Constraint {
    Constraint {
        name: name.into(),
        kind,
        columns: columns.iter().map(|c| (*c).to_owned()).collect(),
        definition: String::new(),
        foreign: None,
        deferrable: false,
        initially_deferred: false,
        validated: true,
        check_expr: None,
    }
}

fn index(name: &str, keys: &[&str]) -> Index {
    Index {
        name: name.into(),
        keys: keys
            .iter()
            .map(|k| IndexKey {
                expr: (*k).to_owned(),
                ..IndexKey::default()
            })
            .collect(),
        include: Vec::new(),
        unique: false,
        primary: false,
        method: "btree".into(),
        predicate: None,
        nulls_not_distinct: false,
        hash_buckets: None,
        definition: String::new(),
    }
}

fn object(name: &str, kind: ObjectKind, body: Body) -> Object {
    let mut o = Object::named(ObjectId::path(["s", name]), name, kind, Level::Sources);
    o.body = body;
    o
}

fn model(objects: Vec<Object>) -> DatabaseModel {
    let mut schema = SchemaModel::new("s", Level::Sources);
    // As a server says it when nothing is.
    schema.below = Some(Vec::new());
    schema.objects = objects;
    DatabaseModel {
        name: "db".into(),
        schemas: vec![schema],
        shared: Vec::new(),
    }
}

fn parent() -> Object {
    let mut id = column("id", "integer");
    id.nullable = false;
    object(
        "parent",
        ObjectKind::Table,
        Body::Table(TableBody {
            columns: vec![id],
            constraints: vec![key("parent_pkey", ConstraintKind::PrimaryKey, &["id"])],
            ..TableBody::default()
        }),
    )
}

/// A table with every core feature an engine has.
fn child(engine: EngineKind) -> Object {
    let mut id = column("id", "integer");
    id.nullable = false;
    let mut qty = column("qty", "integer");
    qty.default = Some("1".into());
    let mut name = column("Full Name", "text");
    name.nullable = false;
    let mut twice = column("twice", "integer");
    twice.generated = Some(GeneratedColumn {
        expr: "qty * 2".into(),
        stored: true,
    });
    let mut parent_id = column("parent_id", "integer");
    if engine == EngineKind::Sqlite {
        name.collation = Some("NOCASE".into());
    } else {
        id.identity = Some(Identity {
            always: true,
            sequence: Some(SequenceOptions {
                data_type: "integer".into(),
                start: 10,
                increment: 5,
                min: 1,
                max: 1000,
                cache: 1,
                cycle: false,
            }),
        });
        name.comment = Some("it's a name".into());
        parent_id.comment = Some("a \\ b".into());
    }
    let mut fk = key("child_parent", ConstraintKind::ForeignKey, &["parent_id"]);
    fk.foreign = Some(ForeignRef {
        schema: "s".into(),
        table: "parent".into(),
        columns: vec!["id".into()],
        on_update: "NO ACTION".into(),
        on_delete: "CASCADE".into(),
        match_full: false,
    });
    fk.deferrable = true;
    fk.initially_deferred = true;
    let mut check = key("qty_positive", ConstraintKind::Check, &[]);
    check.check_expr = Some("qty > 0".into());
    let mut lower = index("child_name", &["lower(\"Full Name\")", "qty"]);
    lower.unique = true;
    lower.keys[1].descending = true;
    lower.predicate = Some("qty > 0".into());
    if engine != EngineKind::Sqlite {
        lower.include = vec!["parent_id".into()];
    }
    let mut table = object(
        "child",
        ObjectKind::Table,
        Body::Table(TableBody {
            columns: vec![id, qty, name, twice, parent_id],
            constraints: vec![
                key("child_pkey", ConstraintKind::PrimaryKey, &["id"]),
                key("child_qty_key", ConstraintKind::Unique, &["qty"]),
                check,
                fk,
            ],
            indexes: vec![lower],
            row_security: engine != EngineKind::Sqlite,
            strict: false,
            ..TableBody::default()
        }),
    );
    if engine != EngineKind::Sqlite {
        table.meta.comment = Some("children".into());
    }
    table
}

fn everything(engine: EngineKind) -> DatabaseModel {
    let mut objects = vec![parent(), child(engine)];
    objects.push(object(
        "v",
        ObjectKind::View,
        Body::View(ViewBody {
            columns: vec![column("id", "integer")],
            definition: Some("SELECT id FROM child WHERE qty > 0".into()),
            ..ViewBody::default()
        }),
    ));
    if engine != EngineKind::Sqlite {
        objects.push(object(
            "ids",
            ObjectKind::Sequence,
            Body::Sequence(SequenceBody {
                options: SequenceOptions {
                    data_type: "bigint".into(),
                    start: 1,
                    increment: 1,
                    min: 1,
                    max: 100,
                    cache: 1,
                    cycle: false,
                },
                owned_by: Some(("s".into(), "parent".into(), "id".into())),
            }),
        ));
    }
    model(objects)
}

fn run(
    engine: EngineKind,
    from: &DatabaseModel,
    to: &DatabaseModel,
    options: DdlOptions,
) -> Result<Vec<SchemaStatement>, DdlError> {
    migration(
        Side {
            model: from,
            engine,
        },
        Side { model: to, engine },
        &DiffOptions::default(),
        &options,
    )
}

fn render(statements: &[SchemaStatement]) -> String {
    let mut out = String::new();
    for s in statements {
        if s.placement != Placement::Transaction {
            out.push_str(&format!("[{:?}] ", s.placement));
        }
        if let Some(why) = &s.destructive {
            out.push_str(&format!("[destructive: {why}] "));
        }
        out.push_str(&s.sql);
        out.push_str(";\n");
    }
    out
}

fn assert_snapshot(name: &str, got: &str) {
    let path = format!(
        "{}/src/ddl/snapshots/{name}.sql",
        env!("CARGO_MANIFEST_DIR")
    );
    if std::env::var("SAVESLOT_UPDATE_SNAPSHOTS").is_ok() {
        std::fs::write(&path, got).expect("write the snapshot");
    }
    let want = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(got, want.replace("\r\n", "\n"), "differs from {path}");
}

/// Changes of most kinds at once: a column retyped, added and dropped, constraints and indexes
/// replaced, the view rewritten.
fn changed(engine: EngineKind) -> DatabaseModel {
    let mut m = everything(engine);
    for o in &mut m.schemas[0].objects {
        match &mut o.body {
            Body::Table(t) if o.meta.name == "child" => {
                t.columns[1].type_name = "bigint".into();
                t.columns[1].nullable = false;
                t.columns[1].default = Some("2".into());
                t.columns.retain(|c| c.name != "twice");
                t.columns.push(column("note", "text"));
                t.constraints.retain(|c| c.name != "qty_positive");
                t.indexes = vec![index("child_note", &["note"])];
            }
            Body::View(v) => v.definition = Some("SELECT id FROM child".into()),
            _ => {}
        }
    }
    m
}

#[test]
fn the_ddl_of_every_core_kind_is_as_reviewed() {
    for (engine, name) in [
        (EngineKind::Postgres, "postgres"),
        (EngineKind::Cockroach, "cockroach"),
        (EngineKind::Sqlite, "sqlite"),
    ] {
        let full = everything(engine);
        let mut empty = model(Vec::new());
        if engine != EngineKind::Sqlite {
            empty.schemas.clear();
        }
        let create = run(engine, &empty, &full, DdlOptions::default()).expect("create");
        assert_snapshot(&format!("create_{name}"), &render(&create));
        let alter = run(engine, &full, &changed(engine), DdlOptions::default()).expect("alter");
        assert_snapshot(&format!("alter_{name}"), &render(&alter));
        let mut none = model(Vec::new());
        if engine != EngineKind::Sqlite {
            none.schemas.clear();
        }
        let drop = run(
            engine,
            &full,
            &none,
            DdlOptions {
                if_exists: true,
                cascade: engine != EngineKind::Sqlite,
                ..DdlOptions::default()
            },
        )
        .expect("drop");
        assert_snapshot(&format!("drop_{name}"), &render(&drop));
    }
}

#[test]
fn concurrent_index_builds_run_on_their_own_and_new_tables_never_use_them() {
    let full = everything(EngineKind::Postgres);
    let mut without = full.clone();
    for o in &mut without.schemas[0].objects {
        if let Body::Table(t) = &mut o.body {
            t.indexes.clear();
        }
    }
    let options = DdlOptions {
        concurrently: true,
        ..DdlOptions::default()
    };
    let add = run(EngineKind::Postgres, &without, &full, options).expect("add");
    assert_eq!(add.len(), 1, "{add:?}");
    assert_eq!(add[0].placement, Placement::Alone);
    assert!(add[0].sql.contains("CONCURRENTLY"), "{}", add[0].sql);
    let new = run(EngineKind::Postgres, &model(Vec::new()), &full, options).expect("new");
    assert!(!new.iter().any(|s| s.sql.contains("CONCURRENTLY")));
}

#[test]
fn a_view_that_only_gains_a_column_is_replaced_in_place() {
    let old = everything(EngineKind::Postgres);
    let mut new = old.clone();
    for o in &mut new.schemas[0].objects {
        if let Body::View(v) = &mut o.body {
            v.columns.push(column("qty", "integer"));
            v.definition = Some("SELECT id, qty FROM child".into());
        }
    }
    let script = run(EngineKind::Postgres, &old, &new, DdlOptions::default()).expect("replace");
    assert_eq!(script.len(), 1, "{script:?}");
    assert!(script[0].sql.starts_with("CREATE OR REPLACE VIEW"));
    // The other way round a column goes away, which `OR REPLACE` cannot do.
    let back = run(EngineKind::Postgres, &new, &old, DdlOptions::default()).expect("recreate");
    assert_eq!(back.len(), 2, "{back:?}");
}

/// `CREATE OR REPLACE VIEW` keeps the comment and the privileges the view had, so what the new
/// one does not have must be taken away.
#[test]
fn a_view_replaced_in_place_loses_the_comment_and_privileges_it_should_not_have() {
    let grant = |grantee: &str, grantable: bool| Grant {
        grantee: grantee.into(),
        privilege: "SELECT".into(),
        grantable,
        column: None,
    };
    let with = |text: &str, comment: Option<&str>, grants: Vec<Grant>| {
        let mut m = everything(EngineKind::Postgres);
        for o in &mut m.schemas[0].objects {
            if let Body::View(v) = &mut o.body {
                v.definition = Some(text.into());
                o.meta.comment = comment.map(str::to_owned);
                o.meta.grants = grants.clone();
            }
        }
        m
    };
    let old = with(
        "SELECT id FROM child",
        Some("old"),
        vec![
            grant("gone", false),
            grant("kept", false),
            grant("less", true),
        ],
    );
    let new = with(
        "SELECT id FROM child WHERE id > 0",
        None,
        vec![grant("kept", false), grant("less", false)],
    );
    let options = DdlOptions {
        grants: true,
        ..DdlOptions::default()
    };
    let script = run(EngineKind::Postgres, &old, &new, options).expect("replace");
    let sql: Vec<&str> = script.iter().map(|s| s.sql.as_str()).collect();
    assert!(sql[0].starts_with("CREATE OR REPLACE VIEW"), "{sql:?}");
    assert_eq!(
        sql[1..],
        [
            "COMMENT ON VIEW \"s\".\"v\" IS NULL",
            "REVOKE SELECT ON TABLE \"s\".\"v\" FROM \"gone\"",
            "REVOKE SELECT ON TABLE \"s\".\"v\" FROM \"less\"",
            "GRANT SELECT ON TABLE \"s\".\"v\" TO \"less\"",
        ]
    );
}

#[test]
fn what_an_engine_cannot_do_is_refused_with_the_reason() {
    let old = everything(EngineKind::Cockroach);
    let mut new = old.clone();
    for o in &mut new.schemas[0].objects {
        if let Body::Table(t) = &mut o.body
            && o.meta.name == "child"
        {
            t.constraints
                .retain(|c| c.kind != ConstraintKind::PrimaryKey);
        }
    }
    let error = run(EngineKind::Cockroach, &old, &new, DdlOptions::default())
        .expect_err("a primary key cannot simply be dropped");
    assert!(
        matches!(&error, DdlError::Unsupported { object, .. } if object == "s.child"),
        "{error}"
    );
}

/// `s.t (id, code, note)` with the primary key `id`, and `indexes`.
fn retyped(code: &str, id: &str, indexes: Vec<Index>) -> DatabaseModel {
    let mut t = TableBody {
        columns: vec![
            column("id", id),
            column("code", code),
            column("note", "text"),
        ],
        constraints: vec![key("t_pkey", ConstraintKind::PrimaryKey, &["id"])],
        indexes,
        ..TableBody::default()
    };
    t.columns[0].nullable = false;
    model(vec![object("t", ObjectKind::Table, Body::Table(t))])
}

#[test]
fn an_older_cockroachdb_does_not_change_the_type_of_a_column_that_stays_in_an_index() {
    let engine = EngineKind::Cockroach;
    let old_server = DdlOptions {
        fixed_indexed_types: true,
        ..DdlOptions::default()
    };
    let by_code = || vec![index("t_code", &["code"])];
    let old = retyped("bigint", "bigint", by_code());
    let new = retyped("text", "bigint", by_code());
    let error = run(engine, &old, &new, old_server).expect_err("the server refuses it");
    let text = error.to_string();
    assert!(text.contains("code") && text.contains("t_code"), "{text}");
    // Newer servers take it, and so does an older one when the index is not there meanwhile.
    run(engine, &old, &new, DdlOptions::default()).expect("a newer server");
    for (what, indexes) in [
        ("the index is dropped", vec![]),
        (
            "the index is made again",
            vec![index("t_code", &["code", "note"])],
        ),
    ] {
        let new = retyped("text", "bigint", indexes);
        run(engine, &old, &new, old_server).unwrap_or_else(|e| panic!("{what}: {e}"));
    }
    let elsewhere = || vec![index("t_note", &["note"])];
    let (old, new) = (
        retyped("bigint", "bigint", elsewhere()),
        retyped("text", "bigint", elsewhere()),
    );
    run(engine, &old, &new, old_server).expect("an index on another column");
}

#[test]
fn cockroachdb_never_changes_the_type_of_a_primary_key_column() {
    let (old, new) = (
        retyped("bigint", "bigint", vec![]),
        retyped("bigint", "text", vec![]),
    );
    let error = run(EngineKind::Cockroach, &old, &new, DdlOptions::default())
        .expect_err("the server refuses it");
    assert!(error.to_string().contains("primary key"), "{error}");
    run(EngineKind::Postgres, &old, &new, DdlOptions::default()).expect("PostgreSQL does");
}

#[test]
fn duckdb_ddl_is_refused_rather_than_written_as_postgresql() {
    let model = DatabaseModel {
        name: "sales".into(),
        schemas: Vec::new(),
        shared: Vec::new(),
    };
    let side = Side {
        model: &model,
        engine: EngineKind::DuckDb,
    };
    let refused = super::script(&[], side, side, &DdlOptions::default()).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "sales: writing its structure as SQL is not available for DuckDB yet"
    );
}
