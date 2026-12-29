//! The tables and references a diagram can draw, taken from the object model and the virtual
//! keys.

use std::collections::{BTreeMap, BTreeSet};

use saveslot_core::VirtualForeignKey;
use saveslot_model::{Body, ConstraintKind, ObjectKind, SchemaModel, TableBody};

/// A table by schema and name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TableId {
    pub schema: String,
    pub name: String,
}

impl TableId {
    pub fn new(schema: &str, name: &str) -> Self {
        Self {
            schema: schema.to_owned(),
            name: name.to_owned(),
        }
    }

    pub fn qualified(&self) -> String {
        format!("{}.{}", self.schema, self.name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    pub type_name: String,
    pub primary_key: bool,
    /// Part of a foreign key, real or virtual.
    pub foreign_key: bool,
    /// Unique on its own (and not the primary key).
    pub unique: bool,
    pub nullable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub id: TableId,
    pub columns: Vec<Column>,
    /// Column sets that hold each value once: the primary key, unique constraints and indexes.
    unique_sets: Vec<BTreeSet<String>>,
}

/// A reference from one table's columns to another's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub from: TableId,
    pub to: TableId,
    pub from_columns: Vec<String>,
    pub to_columns: Vec<String>,
    /// Declared in SaveSlot, not in the database.
    pub virtual_key: bool,
    /// At most one row of `from` references each row of `to`.
    pub one_to_one: bool,
    /// A row of `from` may reference nothing (a referencing column is nullable).
    pub optional: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Catalog {
    pub tables: BTreeMap<TableId, Table>,
    /// Only links whose two tables are both in `tables`.
    pub links: Vec<Link>,
}

impl Catalog {
    /// The tables of `schemas` (partitions are left to their parent) and the keys between them.
    /// `virtual_keys` are those of the same database.
    pub fn new(schemas: &[SchemaModel], virtual_keys: &[VirtualForeignKey]) -> Self {
        let mut tables = BTreeMap::new();
        // Cardinality is filled in once both tables are known.
        let mut declared: Vec<Link> = Vec::new();
        for schema in schemas {
            for object in &schema.objects {
                let Body::Table(body) = &object.body else {
                    continue;
                };
                if !matches!(
                    object.meta.kind,
                    ObjectKind::Table | ObjectKind::PartitionedTable | ObjectKind::ForeignTable
                ) || body.partition.as_ref().is_some_and(|p| p.parent.is_some())
                {
                    continue;
                }
                let id = TableId::new(&schema.name, &object.meta.name);
                for constraint in &body.constraints {
                    let Some(foreign) = &constraint.foreign else {
                        continue;
                    };
                    let to = TableId::new(&foreign.schema, &foreign.table);
                    declared.push(link(
                        id.clone(),
                        to,
                        &constraint.columns,
                        &foreign.columns,
                        false,
                    ));
                }
                tables.insert(id.clone(), table(id, body));
            }
        }
        declared.extend(virtual_keys.iter().map(|k| {
            link(
                TableId::new(&k.schema, &k.table),
                TableId::new(&k.ref_schema, &k.ref_table),
                &k.columns,
                &k.ref_columns,
                true,
            )
        }));

        let mut links = Vec::new();
        for mut link in declared {
            if !tables.contains_key(&link.to) {
                continue;
            }
            let Some(source) = tables.get_mut(&link.from) else {
                continue;
            };
            let set: BTreeSet<String> = link.from_columns.iter().cloned().collect();
            link.one_to_one = source.unique_sets.contains(&set);
            for column in &mut source.columns {
                if set.contains(&column.name) {
                    column.foreign_key = true;
                    link.optional |= column.nullable;
                }
            }
            links.push(link);
        }
        links.sort_by(|a, b| {
            (&a.from, &a.to, &a.from_columns).cmp(&(&b.from, &b.to, &b.from_columns))
        });
        Self { tables, links }
    }

    /// `roots` and every table within `depth` references of one, in either direction.
    pub fn related(&self, roots: &BTreeSet<TableId>, depth: usize) -> BTreeSet<TableId> {
        let mut seen: BTreeSet<TableId> = roots
            .iter()
            .filter(|t| self.tables.contains_key(*t))
            .cloned()
            .collect();
        let mut edge: BTreeSet<TableId> = seen.clone();
        for _ in 0..depth {
            let mut next = BTreeSet::new();
            for link in &self.links {
                for (a, b) in [(&link.from, &link.to), (&link.to, &link.from)] {
                    if edge.contains(a) && !seen.contains(b) {
                        next.insert(b.clone());
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            seen.extend(next.iter().cloned());
            edge = next;
        }
        seen
    }
}

fn link(from: TableId, to: TableId, columns: &[String], to_columns: &[String], v: bool) -> Link {
    Link {
        from,
        to,
        from_columns: columns.to_vec(),
        to_columns: to_columns.to_vec(),
        virtual_key: v,
        one_to_one: false,
        optional: false,
    }
}

fn table(id: TableId, body: &TableBody) -> Table {
    let mut primary = BTreeSet::new();
    let mut unique_sets = Vec::new();
    for constraint in &body.constraints {
        let set: BTreeSet<String> = constraint.columns.iter().cloned().collect();
        match constraint.kind {
            ConstraintKind::PrimaryKey => {
                primary.clone_from(&set);
                unique_sets.push(set);
            }
            ConstraintKind::Unique => unique_sets.push(set),
            _ => {}
        }
    }
    for index in &body.indexes {
        if index.unique && index.predicate.is_none() {
            // An expression key matches no column, so the set never equals a foreign key's.
            unique_sets.push(index.keys.iter().map(|k| k.expr.clone()).collect());
        }
    }
    let columns = body
        .columns
        .iter()
        .filter(|c| !c.hidden)
        .map(|c| {
            let primary_key = primary.contains(&c.name);
            Column {
                name: c.name.clone(),
                type_name: c.type_name.clone(),
                primary_key,
                foreign_key: false,
                unique: !primary_key
                    && unique_sets
                        .iter()
                        .any(|u| u.len() == 1 && u.contains(&c.name)),
                nullable: body.takes_null(c),
            }
        })
        .collect();
    Table {
        id,
        columns,
        unique_sets,
    }
}
