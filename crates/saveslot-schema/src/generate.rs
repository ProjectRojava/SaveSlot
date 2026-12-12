//! Random schemas of the core kinds that are valid by construction: every reference resolves and
//! every name is unique. A `proptest` strategy, so failures shrink. Column types and clauses are
//! ones the engine accepts; DDL to create the schema on a server arrives with 14e.

use proptest::prelude::*;
use saveslot_core::{EngineKind, IndexKey, dialect_for};
use saveslot_model::{
    Body, Column, Constraint, ConstraintKind, DatabaseModel, ForeignRef, Index, Level, Object,
    ObjectId, ObjectKind, SchemaModel, SequenceBody, SequenceOptions, TableBody, ViewBody,
};

/// Raw picks for one table; turned into something consistent by [`build`].
#[derive(Debug, Clone)]
struct TablePick {
    /// `(type, nullable, has default)` of each column after the key.
    columns: Vec<(u8, bool, bool)>,
    /// Which earlier table (or this one) to reference.
    foreign: Option<u8>,
    check: bool,
    index: Option<(u8, bool, bool)>,
    view: bool,
}

fn table_pick() -> impl Strategy<Value = TablePick> {
    (
        prop::collection::vec((any::<u8>(), any::<bool>(), any::<bool>()), 0..5),
        prop::option::of(any::<u8>()),
        any::<bool>(),
        prop::option::of((any::<u8>(), any::<bool>(), any::<bool>())),
        any::<bool>(),
    )
        .prop_map(|(columns, foreign, check, index, view)| TablePick {
            columns,
            foreign,
            check,
            index,
            view,
        })
}

fn types(engine: EngineKind) -> [&'static str; 4] {
    match engine {
        EngineKind::Sqlite => ["INTEGER", "TEXT", "REAL", "BLOB"],
        _ => ["integer", "text", "bigint", "boolean"],
    }
}

fn default_for(type_name: &str) -> &'static str {
    match type_name {
        "text" | "TEXT" => "'x'",
        "boolean" => "false",
        "BLOB" => "x'00'",
        _ => "0",
    }
}

fn column(ordinal: usize, name: String, type_name: &str) -> Column {
    Column {
        ordinal: u32::try_from(ordinal).unwrap_or(u32::MAX),
        name,
        type_name: type_name.to_owned(),
        nullable: true,
        default: None,
        identity: None,
        generated: None,
        hidden: false,
        collation: None,
        comment: None,
    }
}

fn constraint(name: String, kind: ConstraintKind, columns: Vec<String>) -> Constraint {
    Constraint {
        name,
        kind,
        columns,
        definition: String::new(),
        foreign: None,
        deferrable: false,
        initially_deferred: false,
        validated: true,
        check_expr: None,
    }
}

fn object(schema: &str, name: &str, kind: ObjectKind, body: Body) -> Object {
    let mut o = Object::named(ObjectId::path([schema, name]), name, kind, Level::Sources);
    o.body = body;
    o
}

fn build(engine: EngineKind, picks: &[TablePick], sequences: u8) -> DatabaseModel {
    let name = dialect_for(engine).default_schema();
    let types = types(engine);
    let mut schema = SchemaModel::new(name, Level::Sources);
    if engine != EngineKind::Sqlite {
        for i in 0..sequences {
            schema.objects.push(object(
                name,
                &format!("seq{i}"),
                ObjectKind::Sequence,
                Body::Sequence(SequenceBody {
                    options: SequenceOptions {
                        data_type: "bigint".into(),
                        start: 1,
                        increment: 1,
                        min: 1,
                        max: i64::MAX,
                        cache: 1,
                        cycle: false,
                    },
                    owned_by: None,
                }),
            ));
        }
    }
    for (n, pick) in picks.iter().enumerate() {
        let table = format!("t{n}");
        let mut id = column(1, "id".into(), types[0]);
        id.nullable = false;
        let mut body = TableBody {
            columns: vec![id],
            ..TableBody::default()
        };
        for (i, &(kind, nullable, default)) in pick.columns.iter().enumerate() {
            let type_name = types[usize::from(kind) % types.len()];
            let mut c = column(i + 2, format!("c{i}"), type_name);
            c.nullable = nullable;
            c.default = default.then(|| default_for(type_name).to_owned());
            body.columns.push(c);
        }
        body.constraints.push(constraint(
            format!("{table}_pkey"),
            ConstraintKind::PrimaryKey,
            vec!["id".into()],
        ));
        if let Some(to) = pick.foreign {
            // Any table up to this one, so cycles through itself are possible.
            let target = format!("t{}", usize::from(to) % (n + 1));
            let mut c = column(body.columns.len() + 1, "parent".into(), types[0]);
            c.nullable = true;
            body.columns.push(c);
            let mut fk = constraint(
                format!("{table}_parent_fkey"),
                ConstraintKind::ForeignKey,
                vec!["parent".into()],
            );
            fk.foreign = Some(ForeignRef {
                schema: name.to_owned(),
                table: target,
                columns: vec!["id".into()],
                on_update: "NO ACTION".into(),
                on_delete: "CASCADE".into(),
                match_full: false,
            });
            body.constraints.push(fk);
        }
        if pick.check {
            let mut c = constraint(format!("{table}_positive"), ConstraintKind::Check, vec![]);
            c.check_expr = Some("id > 0".into());
            body.constraints.push(c);
        }
        if let Some((on, unique, descending)) = pick.index {
            let on = &body.columns[usize::from(on) % body.columns.len()].name;
            body.indexes.push(Index {
                name: format!("{table}_idx"),
                keys: vec![IndexKey {
                    expr: on.clone(),
                    descending,
                    ..IndexKey::default()
                }],
                include: vec![],
                unique,
                primary: false,
                method: "btree".into(),
                predicate: None,
                nulls_not_distinct: false,
                hash_buckets: None,
                definition: String::new(),
            });
        }
        let columns = body.columns.clone();
        schema
            .objects
            .push(object(name, &table, ObjectKind::Table, Body::Table(body)));
        if pick.view {
            schema.objects.push(object(
                name,
                &format!("v{n}"),
                ObjectKind::View,
                Body::View(ViewBody {
                    columns: columns.into_iter().take(1).collect(),
                    definition: Some(format!("SELECT id FROM {table}")),
                    ..ViewBody::default()
                }),
            ));
        }
    }
    DatabaseModel {
        name: "generated".into(),
        schemas: vec![schema],
        shared: Vec::new(),
    }
}

/// Schemas with up to five tables, their views and (on servers) sequences.
pub fn database(engine: EngineKind) -> impl Strategy<Value = DatabaseModel> {
    (prop::collection::vec(table_pick(), 0..6), 0u8..3)
        .prop_map(move |(picks, sequences)| build(engine, &picks, sequences))
}
