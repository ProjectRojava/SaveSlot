//! Random schemas of the kinds each engine has that are valid by construction: every reference resolves and
//! every name is unique. A `proptest` strategy, so failures shrink. Column types and clauses are
//! ones the engine accepts; DDL to create the schema on a server arrives with 14e.

mod code;

pub use code::ROLES;
use code::{CodePick, code_pick};
use proptest::prelude::*;
use saveslot_core::{EngineKind, IndexKey, dialect_for};
use saveslot_model::{
    Attribute, Body, Column, Constraint, ConstraintKind, DatabaseModel, DomainBody, ForeignRef,
    Index, Level, Object, ObjectId, ObjectKind, Partition, SchemaModel, SequenceBody,
    SequenceOptions, TableBody, TypeBody, TypeShape, ViewBody,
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
    /// 0 none, 1 a view, 2 a materialized view (servers).
    view: u8,
    /// A column of one of the schema's types, and whether it has a default (servers).
    typed: Option<(u8, bool)>,
    /// Storage parameters (PostgreSQL).
    fill: bool,
}

/// Raw picks for the types of a schema and its partitioned table.
#[derive(Debug, Clone)]
struct KindPick {
    /// Per enum: which of the labels, and whether their order is reversed.
    enums: Vec<(u8, bool)>,
    /// `(wider base, not null, check)`.
    domain: Option<(bool, bool, bool)>,
    /// Which attributes.
    composite: Option<(u8, bool)>,
    /// PostgreSQL: the subtype.
    range: Option<bool>,
    /// PostgreSQL: how many partitions.
    partitions: Option<u8>,
}

fn kind_pick() -> impl Strategy<Value = KindPick> {
    (
        prop::collection::vec((any::<u8>(), any::<bool>()), 0..3),
        prop::option::of((any::<bool>(), any::<bool>(), any::<bool>())),
        prop::option::of((any::<u8>(), any::<bool>())),
        prop::option::of(any::<bool>()),
        prop::option::of(0u8..3),
    )
        .prop_map(|(enums, domain, composite, range, partitions)| KindPick {
            enums,
            domain,
            composite,
            range,
            partitions,
        })
}

fn table_pick() -> impl Strategy<Value = TablePick> {
    (
        prop::collection::vec((any::<u8>(), any::<bool>(), any::<bool>()), 0..5),
        prop::option::of(any::<u8>()),
        any::<bool>(),
        prop::option::of((any::<u8>(), any::<bool>(), any::<bool>())),
        0u8..3,
        prop::option::of((any::<u8>(), any::<bool>())),
        any::<bool>(),
    )
        .prop_map(
            |(columns, foreign, check, index, view, typed, fill)| TablePick {
                columns,
                foreign,
                check,
                index,
                view,
                typed,
                fill,
            },
        )
}

fn types(engine: EngineKind) -> [&'static str; 4] {
    match engine {
        EngineKind::Sqlite => ["INTEGER", "TEXT", "REAL", "BLOB"],
        // `text` takes no literal default and `boolean` is `tinyint(1)`: these are the types whose
        // defaults and spelling read back as written.
        EngineKind::MySql | EngineKind::MariaDb => ["int", "varchar(40)", "bigint", "smallint"],
        // CockroachDB's `integer` means `int8`; `int4` is what it reports back as `integer`.
        EngineKind::Cockroach => ["int4", "text", "bigint", "boolean"],
        _ => ["integer", "text", "bigint", "boolean"],
    }
}

fn default_for(type_name: &str) -> &'static str {
    match type_name {
        "text" | "TEXT" | "varchar(40)" => "'x'",
        "boolean" => "false",
        "BLOB" => "x'00'",
        _ => "0",
    }
}

fn column(ordinal: usize, name: String, type_name: &str) -> Column {
    Column {
        auto_increment: false,
        on_update: None,
        invisible: false,
        unsigned: false,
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

const LABELS: [&str; 4] = ["a", "b", "c", "d"];

fn type_body(shape: TypeShape) -> Body {
    Body::Type(TypeBody {
        shape,
        source: None,
    })
}

/// The schema's types, and those a column can have as `(type, default)`.
fn types_of(
    engine: EngineKind,
    name: &str,
    pick: &KindPick,
    schema: &mut SchemaModel,
) -> Vec<(String, String)> {
    let mut usable = Vec::new();
    for (i, &(mask, reversed)) in pick.enums.iter().enumerate() {
        // `a` is always there, so a default never names a value the type does not have.
        let mut labels: Vec<String> = LABELS
            .iter()
            .enumerate()
            .filter(|(n, _)| *n == 0 || mask & (1 << n) != 0)
            .map(|(_, l)| (*l).to_owned())
            .collect();
        if reversed {
            labels.reverse();
        }
        let enum_name = format!("e{i}");
        schema.objects.push(object(
            name,
            &enum_name,
            ObjectKind::Type,
            type_body(TypeShape::Enum(labels)),
        ));
        usable.push((enum_name, "'a'".to_owned()));
    }
    if let Some((wide, not_null, check)) = pick.domain {
        let base = if wide { "bigint" } else { types(engine)[0] };
        let checks = check
            .then(|| ("d0_check".to_owned(), "CHECK ((VALUE > 0))".to_owned()))
            .into_iter()
            .collect();
        schema.objects.push(object(
            name,
            "d0",
            ObjectKind::Domain,
            Body::Domain(DomainBody {
                base_type: base.to_owned(),
                default: not_null.then(|| "1".to_owned()),
                not_null,
                checks,
                source: None,
            }),
        ));
        usable.push(("d0".to_owned(), "2".to_owned()));
    }
    if let Some((mask, wide)) = pick.composite {
        let attribute = |name: &str, type_name: &str| Attribute {
            name: name.to_owned(),
            type_name: type_name.to_owned(),
        };
        let mut attributes = vec![attribute(
            "x",
            if wide { "bigint" } else { types(engine)[0] },
        )];
        if mask & 1 != 0 {
            attributes.push(attribute("y", "text"));
        }
        if mask & 2 != 0 {
            attributes.push(attribute("z", "bigint"));
        }
        schema.objects.push(object(
            name,
            "k0",
            ObjectKind::Type,
            type_body(TypeShape::Composite(attributes)),
        ));
    }
    if engine == EngineKind::Postgres
        && let Some(wide) = pick.range
    {
        let subtype = if wide { "bigint" } else { "integer" };
        schema.objects.push(object(
            name,
            "r0",
            ObjectKind::Type,
            type_body(TypeShape::Range {
                subtype: subtype.to_owned(),
            }),
        ));
    }
    usable
}

/// `p0`, partitioned by list, with its partitions.
fn partitioned(name: &str, count: u8, schema: &mut SchemaModel) {
    let columns: Vec<Column> = ["id", "k"]
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let mut c = column(i + 1, (*n).to_owned(), "integer");
            c.nullable = false;
            c
        })
        .collect();
    let body = |partition: Partition, constraints: Vec<Constraint>| TableBody {
        columns: columns.clone(),
        constraints,
        partition: Some(partition),
        ..TableBody::default()
    };
    let parent = Partition {
        strategy: Some("list".into()),
        key: Some("(k)".into()),
        children: (0..count)
            .map(|i| (name.to_owned(), format!("p0_{i}")))
            .collect(),
        ..Partition::default()
    };
    let key = constraint(
        "p0_pkey".into(),
        ConstraintKind::PrimaryKey,
        vec!["id".into(), "k".into()],
    );
    schema.objects.push(object(
        name,
        "p0",
        ObjectKind::PartitionedTable,
        Body::Table(body(parent, vec![key])),
    ));
    for i in 0..count {
        let child = Partition {
            parent: Some((name.to_owned(), "p0".into())),
            bound: Some(format!("FOR VALUES IN ({i})")),
            ..Partition::default()
        };
        schema.objects.push(object(
            name,
            &format!("p0_{i}"),
            ObjectKind::Table,
            Body::Table(body(child, Vec::new())),
        ));
    }
}

fn build(
    engine: EngineKind,
    picks: &[TablePick],
    sequences: u8,
    kinds: &KindPick,
    code: &CodePick,
) -> DatabaseModel {
    let name = dialect_for(engine).default_schema();
    let types = types(engine);
    let mut schema = SchemaModel::new(name, Level::Sources);
    // MySQL and MariaDB: tables, keys, checks, indexes and views. Sequences are MariaDB's alone,
    // and the user types, partitions and code of the other generators do not exist there; routines
    // and triggers have their own conformance tests.
    let mysql = engine.is_mysql_family();
    if engine != EngineKind::Sqlite && !mysql {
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
    let usable = if engine == EngineKind::Sqlite || mysql {
        Vec::new()
    } else {
        types_of(engine, name, kinds, &mut schema)
    };
    if engine == EngineKind::Postgres
        && let Some(count) = kinds.partitions
    {
        partitioned(name, count, &mut schema);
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
        // After the index picks, so no index is on a type CockroachDB cannot convert under it.
        if let Some((which, default)) = pick.typed
            && !usable.is_empty()
        {
            let (type_name, value) = &usable[usize::from(which) % usable.len()];
            let mut c = column(body.columns.len() + 1, "typed".into(), type_name);
            c.default = default.then(|| value.clone());
            body.columns.push(c);
        }
        if pick.fill && engine == EngineKind::Postgres {
            body.storage.push("fillfactor=70".into());
        }
        let columns = body.columns.clone();
        schema
            .objects
            .push(object(name, &table, ObjectKind::Table, Body::Table(body)));
        let materialized = pick.view == 2 && engine != EngineKind::Sqlite && !mysql;
        if pick.view != 0 {
            let kind = if materialized {
                ObjectKind::MaterializedView
            } else {
                ObjectKind::View
            };
            schema.objects.push(object(
                name,
                &format!("v{n}"),
                kind,
                Body::View(ViewBody {
                    columns: columns.into_iter().take(1).collect(),
                    definition: Some(format!("SELECT id FROM {table}")),
                    ..ViewBody::default()
                }),
            ));
        }
    }
    if !mysql {
        code::add(engine, &mut schema, code);
    }
    DatabaseModel {
        name: "generated".into(),
        schemas: vec![schema],
        shared: Vec::new(),
    }
}

/// Schemas with up to five tables and their views; on servers also sequences, types, domains,
/// materialized views, routines, policies, owners and privileges, and (PostgreSQL) a partitioned
/// table, range types and rules. Triggers on all three. Extensions and
/// tablespaces are left out: they belong to the server, not to the schema.
pub fn database(engine: EngineKind) -> impl Strategy<Value = DatabaseModel> {
    (
        prop::collection::vec(table_pick(), 0..6),
        0u8..3,
        kind_pick(),
        code_pick(),
    )
        .prop_map(move |(picks, sequences, kinds, code)| {
            build(engine, &picks, sequences, &kinds, &code)
        })
}
