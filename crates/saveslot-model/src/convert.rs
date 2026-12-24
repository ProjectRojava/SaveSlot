//! `TableDescription` (what the explorer's structure view uses today) to model bodies, so a driver
//! that already describes tables can fill the model without a second code path.

use saveslot_core::{Generated, IndexKey, RelationKind, TableDescription};

use crate::types::{
    Body, Column, Constraint, ConstraintKind, ForeignRef, GeneratedColumn, Identity, Index,
    ObjectKind, Partition, TableBody, ViewBody,
};

pub fn kind_of(k: RelationKind) -> ObjectKind {
    match k {
        RelationKind::Table => ObjectKind::Table,
        RelationKind::PartitionedTable => ObjectKind::PartitionedTable,
        RelationKind::View => ObjectKind::View,
        RelationKind::MaterializedView => ObjectKind::MaterializedView,
        RelationKind::ForeignTable => ObjectKind::ForeignTable,
        RelationKind::VirtualTable => ObjectKind::VirtualTable,
    }
}

fn columns(d: &TableDescription) -> Vec<Column> {
    d.columns
        .iter()
        .map(|c| Column {
            auto_increment: false,
            on_update: None,
            invisible: false,
            unsigned: false,
            ordinal: u32::try_from(c.ordinal).unwrap_or(0),
            name: c.name.clone(),
            type_name: c.type_name.clone(),
            nullable: c.nullable,
            default: c.default.clone(),
            identity: match &c.generated {
                Generated::IdentityAlways => Some(Identity {
                    always: true,
                    sequence: None,
                }),
                Generated::IdentityByDefault => Some(Identity {
                    always: false,
                    sequence: None,
                }),
                _ => None,
            },
            generated: match &c.generated {
                Generated::Stored(e) => Some(GeneratedColumn {
                    expr: e.clone(),
                    stored: true,
                }),
                Generated::Virtual(e) => Some(GeneratedColumn {
                    expr: e.clone(),
                    stored: false,
                }),
                _ => None,
            },
            hidden: c.hidden,
            collation: c.collation.clone(),
            comment: c.comment.clone(),
        })
        .collect()
}

fn indexes(d: &TableDescription) -> Vec<Index> {
    d.indexes
        .iter()
        .map(|i| Index {
            name: i.name.clone(),
            keys: i
                .columns
                .iter()
                .map(|c| IndexKey {
                    expr: c.clone(),
                    ..Default::default()
                })
                .collect(),
            include: i.include.clone(),
            nulls_not_distinct: false,
            hash_buckets: None,
            unique: i.unique,
            primary: i.primary,
            method: i.method.clone(),
            predicate: i.predicate.clone(),
            definition: i.definition.clone(),
        })
        .collect()
}

fn constraints(d: &TableDescription) -> Vec<Constraint> {
    let key = |k: &saveslot_core::KeyDef, kind| Constraint {
        name: k.name.clone(),
        kind,
        columns: k.columns.clone(),
        definition: k.definition.clone(),
        foreign: None,
        deferrable: false,
        initially_deferred: false,
        validated: true,
        check_expr: None,
    };
    let mut out: Vec<Constraint> = d
        .primary_key
        .iter()
        .map(|k| key(k, ConstraintKind::PrimaryKey))
        .collect();
    out.extend(d.unique_keys.iter().map(|k| key(k, ConstraintKind::Unique)));
    out.extend(d.foreign_keys.iter().map(|f| Constraint {
        name: f.name.clone(),
        kind: ConstraintKind::ForeignKey,
        columns: f.columns.clone(),
        definition: f.definition.clone(),
        foreign: Some(ForeignRef {
            schema: f.ref_schema.clone(),
            table: f.ref_table.clone(),
            columns: f.ref_columns.clone(),
            on_update: f.on_update.clone(),
            on_delete: f.on_delete.clone(),
            match_full: false,
        }),
        deferrable: false,
        initially_deferred: false,
        validated: true,
        check_expr: None,
    }));
    out.extend(d.checks.iter().map(|c| Constraint {
        name: c.name.clone(),
        kind: ConstraintKind::Check,
        columns: vec![],
        definition: c.definition.clone(),
        foreign: None,
        deferrable: false,
        initially_deferred: false,
        validated: true,
        check_expr: None,
    }));
    out
}

fn partition(d: &TableDescription) -> Option<Partition> {
    if d.partition.is_none() && d.partition_of.is_none() {
        return None;
    }
    Some(Partition {
        strategy: d
            .partition
            .as_ref()
            .and_then(|p| p.key.split_whitespace().next().map(|s| s.to_lowercase())),
        key: d.partition.as_ref().map(|p| p.key.clone()),
        parent: d
            .partition_of
            .as_ref()
            .map(|p| (p.schema.clone(), p.table.clone())),
        bound: d.partition_of.as_ref().map(|p| p.bound.clone()),
        children: d
            .partition
            .iter()
            .flat_map(|p| p.children.iter())
            .map(|c| (d.object.schema.clone(), c.name.clone()))
            .collect(),
    })
}

/// The body of a relation described at structure level. Views carry their definition when the
/// description has it (`Sources` level).
pub fn body_from_description(d: &TableDescription, with_sources: bool) -> Body {
    match d.kind {
        RelationKind::View | RelationKind::MaterializedView => Body::View(ViewBody {
            storage: Default::default(),
            tablespace: Default::default(),
            columns: columns(d),
            indexes: indexes(d),
            definition: with_sources.then(|| d.view_definition.clone()).flatten(),
            check_option: None,
            security_barrier: false,
        }),
        _ => Body::Table(TableBody {
            mysql: None,
            inherited: Default::default(),
            storage: Default::default(),
            tablespace: Default::default(),
            columns: columns(d),
            constraints: constraints(d),
            indexes: indexes(d),
            partition: partition(d),
            row_security: false,
            force_row_security: false,
            unlogged: false,
            hidden_row_id: d
                .columns
                .iter()
                .find(|c| {
                    c.hidden
                        && d.row_identity
                            .columns()
                            .is_some_and(|k| k == [c.name.clone()])
                })
                .map(|c| c.name.clone()),
            families: vec![],
            strict: false,
            without_rowid: false,
            autoincrement: false,
            create_sql: None,
        }),
    }
}

/// The relation kind of an object that holds rows (the grid opens these), else `None`.
pub fn relation_kind_of(kind: ObjectKind) -> Option<RelationKind> {
    Some(match kind {
        ObjectKind::Table => RelationKind::Table,
        ObjectKind::PartitionedTable => RelationKind::PartitionedTable,
        ObjectKind::View => RelationKind::View,
        ObjectKind::MaterializedView => RelationKind::MaterializedView,
        ObjectKind::ForeignTable => RelationKind::ForeignTable,
        ObjectKind::VirtualTable => RelationKind::VirtualTable,
        _ => return None,
    })
}
