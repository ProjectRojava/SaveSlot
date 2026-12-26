//! The left model with the given changes made to it, and nothing else (ADR-060). The generators
//! read what is new from it, not from the right model: a statement that restates a whole column,
//! table or view then never carries along a change that is not ticked. Pure: no I/O.

use std::collections::{BTreeMap, HashMap, HashSet};

use saveslot_core::type_map::canonical_type;
use saveslot_core::{EngineKind, IndexKey};
use saveslot_model::{
    Body, Column, Constraint, ConstraintKind, DatabaseModel, Index, Object, ObjectKey, ObjectKind,
    SchemaModel, TableBody, TypeShape, ViewBody, mentions,
};

use crate::DdlError;
use crate::diff::{
    AlterOp, Change, ChangeKind, ColumnChange, Side, Subject, attached_to, lost_with_parent,
};
use crate::names::unquoted;
use crate::normalize::normalize_expression as norm;

fn unsupported(object: &str, reason: String) -> DdlError {
    DdlError::Unsupported {
        object: object.to_owned(),
        reason,
    }
}

fn missing(object: String) -> DdlError {
    DdlError::Missing { object }
}

fn dotted(key: &ObjectKey) -> String {
    format!("{}.{}", key.schema, key.name)
}

/// Schema and position of every object. A model can hold many thousands.
fn places(model: &DatabaseModel) -> HashMap<ObjectKey, (usize, usize)> {
    let mut out = HashMap::new();
    for (s, schema) in model.schemas.iter().enumerate() {
        for (i, o) in schema.objects.iter().enumerate() {
            out.entry(ObjectKey::of(&schema.name, o)).or_insert((s, i));
        }
    }
    out
}

/// `left` with `changes`, which [`crate::diff`] computed from the same two sides.
pub(crate) fn applied(
    changes: &[Change],
    left: Side<'_>,
    right: Side<'_>,
) -> Result<DatabaseModel, DdlError> {
    let mut out = left.model.clone();
    let mut dropped: HashSet<&ObjectKey> = HashSet::new();
    let mut altered: BTreeMap<&ObjectKey, Vec<&AlterOp>> = BTreeMap::new();
    for c in changes {
        match (&c.object, &c.kind) {
            (Subject::Object(key), ChangeKind::Drop) => {
                dropped.insert(key);
            }
            (Subject::Object(key), ChangeKind::Alter(ops)) => {
                altered.entry(key).or_default().extend(ops);
            }
            (Subject::Schema(name), kind) => {
                change_schema(&mut out, name, kind, right.model)?;
            }
            (Subject::Object(_), ChangeKind::Create) => {}
        }
    }
    let mut had = HashMap::new();
    for schema in &mut out.schemas {
        let name = schema.name.clone();
        schema.objects.retain(|o| {
            let key = ObjectKey::of(&name, o);
            let stays = !dropped.contains(&key);
            if !stays {
                let indexes = match &o.body {
                    Body::View(v) => Some((v.columns.clone(), v.indexes.clone())),
                    _ => None,
                };
                had.insert(key, (o.meta.clone(), indexes));
            }
            stays
        });
    }
    let wanted = places(right.model);
    let wanted = |key: &ObjectKey| {
        let &(s, i) = wanted.get(key)?;
        right.model.schemas[s].objects.get(i)
    };
    let mut there = places(&out);
    let mut created = HashSet::new();
    for c in changes {
        let (Subject::Object(key), ChangeKind::Create) = (&c.object, &c.kind) else {
            continue;
        };
        let mut new = wanted(key).ok_or_else(|| missing(dotted(key)))?.clone();
        // Its foreign keys are changes of their own.
        if let Body::Table(t) = &mut new.body {
            let inherited = std::mem::take(&mut t.inherited);
            t.constraints
                .retain(|c| c.kind != ConstraintKind::ForeignKey || inherited.contains(&c.name));
            t.inherited = inherited;
        }
        // What is dropped and made again keeps what was said about it and who may use it: a
        // difference there is a change of its own.
        if let Some((had, indexes)) = had.remove(key) {
            // So does a materialized view its indexes. A file does not say which columns it has.
            if let (Some((columns, indexes)), Body::View(v)) = (indexes, &mut new.body) {
                v.indexes = indexes;
                if v.columns.is_empty() {
                    v.columns = columns;
                }
            }
            new.meta.comment = had.comment;
            new.meta.owner = had.owner;
            new.meta.grants = had.grants;
        }
        if there.contains_key(key) {
            return Err(unsupported(
                &dotted(key),
                format!("it is there already. Also tick \"Drop {}\".", key.name),
            ));
        }
        let at = out.schemas.iter().position(|s| s.name == key.schema);
        let at = at.ok_or_else(|| {
            let reason = format!(
                "its schema is not there. Also tick \"Create schema {}\".",
                key.schema
            );
            unsupported(&dotted(key), reason)
        })?;
        there.insert(key.clone(), (at, out.schemas[at].objects.len()));
        out.schemas[at].objects.push(new);
        created.insert(key);
    }
    let parents = altered.keys().copied();
    for key in parents.filter(|key| key.kind == ObjectKind::PartitionedTable) {
        let ops = altered.get(key).into_iter().flatten();
        let gone: Vec<&AlterOp> = ops.copied().collect();
        let moved = |x: &ObjectKey| {
            let ops = altered.get(x).into_iter().flatten();
            { ops }.any(|op| **op == AlterOp::DetachPartition)
        };
        take_from_partitions(&mut out, left.model, key, &gone, &moved);
    }
    for (key, ops) in altered {
        if dropped.contains(key) && !created.contains(key) {
            continue;
        }
        let &(s, i) = there.get(key).ok_or_else(|| missing(dotted(key)))?;
        let o = &mut out.schemas[s].objects[i];
        change_object(o, wanted(key), &ops, left.engine, &dotted(key))?;
    }
    // A new sequence belongs to its column once that is there: until then the comparison lists it.
    for key in created {
        let &(s, i) = there.get(key).ok_or_else(|| missing(dotted(key)))?;
        let owner = match &out.schemas[s].objects[i].body {
            Body::Sequence(q) => q.owned_by.as_ref(),
            _ => None,
        };
        let owned = owner.is_none_or(|(schema, table, column)| {
            out.schema(schema).is_some_and(|s| {
                s.objects.iter().any(|o| {
                    o.meta.name == *table
                        && matches!(&o.body, Body::Table(t) if has(&t.columns, column))
                })
            })
        });
        if !owned && let Body::Sequence(q) = &mut out.schemas[s].objects[i].body {
            q.owned_by = None;
        }
    }
    for schema in &mut out.schemas {
        without_their_relation(schema);
    }
    Ok(out)
}

fn change_schema(
    out: &mut DatabaseModel,
    name: &str,
    kind: &ChangeKind,
    right: &DatabaseModel,
) -> Result<(), DdlError> {
    match kind {
        ChangeKind::Drop => out.schemas.retain(|s| s.name != name),
        ChangeKind::Create => {
            let new = right.schema(name).ok_or_else(|| missing(name.to_owned()))?;
            out.schemas.push(SchemaModel {
                owner: new.owner.clone(),
                grants: new.grants.clone(),
                ..SchemaModel::new(name, new.level)
            });
        }
        ChangeKind::Alter(ops) => {
            let new = right.schema(name).ok_or_else(|| missing(name.to_owned()))?;
            let old = out
                .schemas
                .iter_mut()
                .find(|s| s.name == name)
                .ok_or_else(|| missing(name.to_owned()))?;
            for op in ops {
                match op {
                    AlterOp::Owner => old.owner = new.owner.clone(),
                    AlterOp::Grants => old.grants = new.grants.clone(),
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

/// Triggers, rules and policies go with the relation they are on.
fn without_their_relation(schema: &mut SchemaModel) {
    let relations: HashSet<String> = schema
        .objects
        .iter()
        .filter(|o| o.meta.kind.is_relation())
        .map(|o| o.meta.name.clone())
        .collect();
    schema
        .objects
        .retain(|o| attached_to(o).is_none_or(|on| relations.contains(on)));
}

/// What the partitions of `key` have from it goes from them with the drops in `ops`.
fn take_from_partitions(
    out: &mut DatabaseModel,
    left: &DatabaseModel,
    key: &ObjectKey,
    ops: &[&AlterOp],
    moved: &dyn Fn(&ObjectKey) -> bool,
) {
    let objects = left
        .schema(&key.schema)
        .into_iter()
        .flat_map(|s| &s.objects);
    let parent = { objects }.find_map(|o| match &o.body {
        Body::Table(t) if o.meta.name == key.name => Some(t),
        _ => None,
    });
    let Some(parent) = parent else { return };
    let name = (key.schema.clone(), key.name.clone());
    let mut below = Vec::new();
    for schema in &mut out.schemas {
        for o in &mut schema.objects {
            let x = ObjectKey::of(&schema.name, o);
            let Body::Table(t) = &mut o.body else {
                continue;
            };
            let of = t.partition.as_ref().and_then(|p| p.parent.as_ref());
            // One that is detached keeps it.
            if of != Some(&name) || moved(&x) {
                continue;
            }
            for op in ops {
                for name in lost_with_parent(t, parent, op) {
                    t.constraints.retain(|c| c.name != name);
                    t.indexes.retain(|i| i.name != name);
                    t.inherited.retain(|n| *n != name);
                    below.push((x.clone(), AlterOp::DropConstraint(name.clone())));
                    below.push((x.clone(), AlterOp::DropIndex(name)));
                }
            }
        }
    }
    for (x, op) in below {
        take_from_partitions(out, left, &x, &[&op], moved);
    }
}

fn change_object(
    o: &mut Object,
    new: Option<&Object>,
    ops: &[&AlterOp],
    engine: EngineKind,
    name: &str,
) -> Result<(), DdlError> {
    if let Body::Table(old) = &o.body {
        // A table that is to be dropped, but not yet: only its foreign keys go.
        let wanted = match new.map(|n| &n.body) {
            Some(Body::Table(t)) => t,
            _ => old,
        };
        o.body = Body::Table(table_with(name, engine, old, wanted, ops)?);
    }
    if let Body::View(v) = &mut o.body {
        let wanted = match new.map(|n| &n.body) {
            Some(Body::View(w)) => w.indexes.as_slice(),
            _ => &[],
        };
        view_indexes(name, v, wanted, ops)?;
    }
    for op in ops {
        let from = || new.ok_or_else(|| missing(name.to_owned()));
        match op {
            AlterOp::Comment => o.meta.comment = from()?.meta.comment.clone(),
            AlterOp::Owner => o.meta.owner = from()?.meta.owner.clone(),
            AlterOp::Grants => o.meta.grants = from()?.meta.grants.clone(),
            // One change per label, so the others may not be ticked.
            AlterOp::AddValue { label, before } => {
                if let Body::Type(t) = &mut o.body
                    && let TypeShape::Enum(labels) = &mut t.shape
                {
                    let at = before
                        .as_ref()
                        .and_then(|b| labels.iter().position(|l| l == b))
                        .unwrap_or(labels.len());
                    labels.insert(at, label.clone());
                }
            }
            AlterOp::ReleaseSequence => {
                if let Body::Sequence(q) = &mut o.body {
                    q.owned_by = None;
                }
            }
            AlterOp::SequenceOptions
            | AlterOp::Attributes
            | AlterOp::Domain
            | AlterOp::ReplaceType
            | AlterOp::ExtensionVersion
            | AlterOp::Replace => o.body = from()?.body.clone(),
            _ => {}
        }
    }
    Ok(())
}

/// Makes the changes in `ops` to the indexes of the materialized view `object`.
fn view_indexes(
    object: &str,
    v: &mut ViewBody,
    wanted: &[Index],
    ops: &[&AlterOp],
) -> Result<(), DdlError> {
    for op in ops {
        if let AlterOp::DropIndex(name) = op {
            v.indexes.retain(|i| i.name != *name);
        }
    }
    for op in ops {
        let AlterOp::AddIndex(name) = op else {
            continue;
        };
        if v.indexes.iter().any(|i| i.name == *name) {
            let reason = format!("the old {name} is still there. Also tick \"drop index {name}\".");
            return Err(unsupported(object, reason));
        }
        let new = wanted.iter().find(|i| i.name == *name);
        let new = new.ok_or_else(|| missing(format!("{object}.{name}")))?;
        v.indexes.push(new.clone());
    }
    // As the new side lists them, so that a view with every change made reads like it.
    v.indexes.sort_by_key(|i| {
        let at = wanted.iter().position(|j| j.name == i.name);
        at.unwrap_or(usize::MAX)
    });
    Ok(())
}

// ---- tables --------------------------------------------------------------------------------------

fn has(columns: &[Column], name: &str) -> bool {
    columns.iter().any(|c| c.name == name)
}

fn column<'a>(t: &'a TableBody, name: &str) -> Option<&'a Column> {
    t.columns.iter().find(|c| c.name == name)
}

fn primary_key(t: &TableBody) -> Option<&Constraint> {
    t.constraints
        .iter()
        .find(|c| c.kind == ConstraintKind::PrimaryKey)
}

/// Position of the index behind a primary or unique key.
fn index_behind(t: &TableBody, c: &Constraint) -> Option<usize> {
    let at = |f: &dyn Fn(&Index) -> bool| t.indexes.iter().position(f);
    match c.kind {
        ConstraintKind::PrimaryKey => at(&|i| i.primary),
        ConstraintKind::Unique => at(&|i| !i.primary && i.name == c.name).or_else(|| {
            at(&|i| {
                !i.primary
                    && i.name.starts_with("sqlite_autoindex_")
                    && i.keys.iter().map(|k| &k.expr).eq(&c.columns)
            })
        }),
        _ => None,
    }
}

/// Whether the index `name` is the one MySQL makes for a foreign key, called like it. A comparison
/// counts it as part of the foreign key, so there is no change to tick for it.
pub(crate) fn behind_foreign_key(t: &TableBody, name: &str) -> bool {
    t.constraints
        .iter()
        .any(|c| c.kind == ConstraintKind::ForeignKey && c.name == name)
}

/// Whether MySQL or MariaDB can check a foreign key on `columns` with an index of `t`: they come
/// first in it, whole and in this order. Only MariaDB also takes them descending.
pub(crate) fn has_index_for(engine: EngineKind, t: &TableBody, columns: &[String]) -> bool {
    let is_column = |k: &IndexKey, column: &String| {
        (k.expr == *column || unquoted(&k.expr).as_ref() == Some(column))
            && (engine == EngineKind::MariaDb || !k.descending)
    };
    let by_index = t.indexes.iter().any(|i| {
        let method = i.method.to_ascii_uppercase();
        !matches!(method.as_str(), "FULLTEXT" | "SPATIAL" | "RTREE")
            && i.keys.len() >= columns.len()
            && i.keys.iter().zip(columns).all(|(k, c)| is_column(k, c))
    });
    // A key read from a file has no index of its own.
    by_index
        || t.constraints.iter().any(|c| {
            matches!(c.kind, ConstraintKind::PrimaryKey | ConstraintKind::Unique)
                && index_behind(t, c).is_none()
                && c.columns.starts_with(columns)
        })
}

/// `old` with `ops` made to it, reading what is new from `new`. `object` names the table in an
/// error, which says what has to be ticked too.
pub(crate) fn table_with(
    object: &str,
    engine: EngineKind,
    old: &TableBody,
    new: &TableBody,
    ops: &[&AlterOp],
) -> Result<TableBody, DdlError> {
    let mut t = old.clone();
    let named = |name: &str| missing(format!("{object}.{name}"));

    for op in ops {
        match op {
            AlterOp::DropConstraint(name) => {
                let at = t.constraints.iter().position(|c| c.name == *name);
                let c = t.constraints.remove(at.ok_or_else(|| named(name))?);
                if let Some(i) = index_behind(&t, &c) {
                    t.indexes.remove(i);
                }
            }
            AlterOp::DropIndex(name) => {
                t.indexes.retain(|i| i.name != *name);
                // CockroachDB and MySQL list a unique index as a constraint too.
                t.constraints
                    .retain(|c| c.kind != ConstraintKind::Unique || c.name != *name);
            }
            AlterOp::DropColumn(name) => {
                t.columns.retain(|c| c.name != *name);
                for f in &mut t.families {
                    f.columns.retain(|c| c != name);
                }
            }
            AlterOp::DetachPartition => {
                if let Some(p) = &mut t.partition {
                    p.parent = None;
                    p.bound = None;
                }
                t.inherited.clear();
            }
            _ => {}
        }
    }

    for op in ops {
        if let AlterOp::AlterColumn { name, changes } = op {
            let wanted = column(new, name).ok_or_else(|| named(name))?;
            let c = t
                .columns
                .iter_mut()
                .find(|c| c.name == *name)
                .ok_or_else(|| named(name))?;
            let was = std::mem::replace(c, wanted.clone());
            // A comparison may leave comments out; every other difference is in `changes`.
            if !changes.contains(&ColumnChange::Comment) {
                c.comment = was.comment;
            }
        }
    }
    if ops.contains(&&AlterOp::ReorderColumns) {
        reorder(&mut t.columns, &new.columns);
    }
    for wanted in &new.columns {
        let added = |op: &&AlterOp| matches!(op, AlterOp::AddColumn(n) if *n == wanted.name);
        if ops.iter().any(added) {
            insert(&mut t.columns, &new.columns, wanted);
        }
    }
    let moved = |op: &&AlterOp| {
        matches!(
            op,
            AlterOp::AddColumn(_) | AlterOp::DropColumn(_) | AlterOp::ReorderColumns
        )
    };
    if ops.iter().any(moved) {
        for (c, ordinal) in t.columns.iter_mut().zip(1..) {
            c.ordinal = ordinal;
        }
    }
    // A partition that stays where it is has the columns its parent gives it.
    let parent = |t: &TableBody| t.partition.as_ref().and_then(|p| p.parent.clone());
    let follows = parent(old).is_some() && parent(old) == parent(new);
    if follows {
        for c in &new.columns {
            if !has(&t.columns, &c.name) {
                t.columns.push(c.clone());
            }
        }
    }

    for op in ops {
        match op {
            AlterOp::AddConstraint(name) => {
                let c = new.constraints.iter().find(|c| c.name == *name);
                add_constraint(object, &mut t, new, c.ok_or_else(|| named(name))?)?;
            }
            AlterOp::AddIndex(name) => {
                let i = new.indexes.iter().find(|i| i.name == *name);
                let i = i.ok_or_else(|| named(name))?;
                if behind_foreign_key(old, name) {
                    t.indexes.retain(|i| i.name != *name);
                }
                name_is_free(object, &t, name, false, true)?;
                t.indexes.push(i.clone());
                let listed = |c: &&Constraint| c.kind == ConstraintKind::Unique && c.name == *name;
                t.constraints
                    .extend(new.constraints.iter().find(listed).cloned());
            }
            AlterOp::TableOptions => options(&mut t, new),
            AlterOp::AttachPartition => {
                t.partition = new.partition.clone();
                t.inherited = new.inherited.clone();
            }
            _ => {}
        }
    }
    // The server makes an index of its name for a new foreign key that no other can serve. One that
    // is left of an old foreign key of that name gives way to it.
    for op in ops {
        if engine.is_mysql_family()
            && let AlterOp::AddConstraint(name) = op
            && behind_foreign_key(old, name)
            && let Some(c) = t.constraints.iter().find(|c| c.name == *name)
            && c.kind == ConstraintKind::ForeignKey
            && !has_index_for(engine, &t, &c.columns)
        {
            t.indexes.retain(|i| i.name != *name);
            t.indexes
                .extend(new.indexes.iter().find(|i| i.name == *name).cloned());
        }
    }
    // As the new side lists them, so that a table with every change made reads like it.
    t.constraints.sort_by_key(|c| {
        let at = new.constraints.iter().position(|d| d.name == c.name);
        at.unwrap_or(usize::MAX)
    });
    t.indexes.sort_by_key(|i| {
        let at = new.indexes.iter().position(|d| d.name == i.name);
        at.unwrap_or(usize::MAX)
    });

    if !follows {
        columns_are_there(object, &t, old, new)?;
    }
    if engine == EngineKind::Sqlite {
        settle_sqlite(object, &mut t, old, new, ops)?;
    }
    Ok(t)
}

/// The columns both have, in the order of `new`; the others keep their places.
fn reorder(columns: &mut [Column], new: &[Column]) {
    let places: Vec<usize> = (0..columns.len())
        .filter(|&i| has(new, &columns[i].name))
        .collect();
    let sorted: Vec<Column> = new
        .iter()
        .filter_map(|n| columns.iter().find(|c| c.name == n.name).cloned())
        .collect();
    for (at, c) in places.into_iter().zip(sorted) {
        columns[at] = c;
    }
}

/// Puts `wanted` after the nearest column that comes before it in `new` and is there.
fn insert(columns: &mut Vec<Column>, new: &[Column], wanted: &Column) {
    let at = new
        .iter()
        .take_while(|n| n.name != wanted.name)
        .filter_map(|n| columns.iter().position(|c| c.name == n.name))
        .last()
        .map_or(0, |before| before + 1);
    columns.insert(at, wanted.clone());
}

/// Refuses a second constraint, or a second index, of one name. A foreign key or check may be
/// called what an index is called: MySQL names the index it makes for a foreign key like the key.
/// Names SQLite or SaveSlot made up for what has none are not written, so they do not clash.
fn name_is_free(
    object: &str,
    t: &TableBody,
    name: &str,
    constraint: bool,
    index: bool,
) -> Result<(), DdlError> {
    let what = if constraint && t.constraints.iter().any(|c| c.name == name) {
        "constraint"
    } else if index && t.indexes.iter().any(|i| i.name == name) {
        "index"
    } else {
        return Ok(());
    };
    if crate::diff::generated_name(name) {
        return Ok(());
    }
    Err(unsupported(
        object,
        format!("the old {name} is still there. Also tick \"drop {what} {name}\"."),
    ))
}

fn add_constraint(
    object: &str,
    t: &mut TableBody,
    new: &TableBody,
    c: &Constraint,
) -> Result<(), DdlError> {
    if c.kind == ConstraintKind::PrimaryKey {
        // CockroachDB's key over its hidden row id gives way to a real one.
        let hidden = |t: &TableBody, k: &Constraint| {
            k.columns
                .iter()
                .all(|n| t.columns.iter().any(|c| c.hidden && c.name == *n))
        };
        if let Some(k) = primary_key(t) {
            if !hidden(t, k) {
                return Err(unsupported(
                    object,
                    format!(
                        "it has a primary key already. Also tick \"drop constraint {}\".",
                        k.name
                    ),
                ));
            }
            t.constraints
                .retain(|c| c.kind != ConstraintKind::PrimaryKey);
            t.indexes.retain(|i| !i.primary);
        }
    } else {
        name_is_free(object, t, &c.name, true, c.kind == ConstraintKind::Unique)?;
    }
    t.constraints.push(c.clone());
    if let Some(i) = index_behind(new, c) {
        t.indexes.push(new.indexes[i].clone());
    }
    Ok(())
}

fn options(t: &mut TableBody, new: &TableBody) {
    t.unlogged = new.unlogged;
    t.row_security = new.row_security;
    t.force_row_security = new.force_row_security;
    t.storage = new.storage.clone();
    t.tablespace = new.tablespace.clone();
    t.families = new.families.clone();
    t.strict = new.strict;
    t.without_rowid = new.without_rowid;
    t.autoincrement = new.autoincrement;
    t.mysql = new.mysql.clone();
    let scheme = new.partition.as_ref();
    let (strategy, key) = (
        scheme.and_then(|p| p.strategy.clone()),
        scheme.and_then(|p| p.key.clone()),
    );
    if t.partition.is_some() || strategy.is_some() {
        let p = t.partition.get_or_insert_default();
        p.strategy = strategy;
        p.key = key;
    }
}

/// Refuses a constraint, index or generated column that reads a column the ticked changes leave
/// out: one whose "add" is not ticked, or one that is dropped while its reader stays.
fn columns_are_there(
    object: &str,
    t: &TableBody,
    old: &TableBody,
    new: &TableBody,
) -> Result<(), DdlError> {
    let absent = |from: &TableBody, other: &TableBody| -> Vec<String> {
        from.columns
            .iter()
            .filter(|c| !c.hidden && !has(&t.columns, &c.name) && !has(&other.columns, &c.name))
            .map(|c| c.name.clone())
            .collect()
    };
    let (not_added, gone) = (absent(new, old), absent(old, new));
    if not_added.is_empty() && gone.is_empty() {
        return Ok(());
    }
    // `both`: the new side has the same text, so a dropped column's name in it is not the column.
    let check = |what: String, texts: &[&str], both: bool, drop: String| {
        let reads = |list: &[String]| {
            list.iter()
                .find(|n| texts.iter().any(|x| *x == n.as_str() || mentions(x, n)))
                .cloned()
        };
        if let Some(n) = reads(&not_added) {
            let reason = format!("{what} uses column {n}. Also tick \"add column {n}\".");
            return Err(unsupported(object, reason));
        }
        match reads(&gone).filter(|_| !both) {
            Some(n) => Err(unsupported(
                object,
                format!("{what} uses column {n}, which is dropped. Also tick \"{drop}\"."),
            )),
            None => Ok(()),
        }
    };
    fn constraint_texts(c: &Constraint) -> Vec<&str> {
        let mut texts: Vec<&str> = c.columns.iter().map(String::as_str).collect();
        match (&c.check_expr, c.kind) {
            (Some(e), _) => texts.push(e),
            (None, ConstraintKind::Check | ConstraintKind::Exclusion) => texts.push(&c.definition),
            _ => {}
        }
        texts
    }
    fn index_texts(i: &Index) -> Vec<&str> {
        let keys = i.keys.iter().map(|k| k.expr.as_str());
        keys.chain(i.include.iter().map(String::as_str))
            .chain(i.predicate.as_deref())
            .collect()
    }
    let same = |a: &[&str], b: &[&str]| a.iter().map(|x| norm(x)).eq(b.iter().map(|x| norm(x)));
    for c in &t.constraints {
        let texts = constraint_texts(c);
        let both = new
            .constraints
            .iter()
            .any(|d| d.kind == c.kind && same(&constraint_texts(d), &texts));
        let drop = format!("drop constraint {}", c.name);
        check(format!("constraint {}", c.name), &texts, both, drop)?;
    }
    let listed = |i: &&Index| !behind_foreign_key(old, &i.name);
    for i in t.indexes.iter().filter(listed) {
        let texts = index_texts(i);
        let both = new.indexes.iter().any(|j| same(&index_texts(j), &texts));
        let drop = format!("drop index {}", i.name);
        check(format!("index {}", i.name), &texts, both, drop)?;
    }
    for c in &t.columns {
        let Some(g) = &c.generated else { continue };
        let wanted = column(new, &c.name).and_then(|d| d.generated.as_ref());
        let both = wanted.is_some_and(|w| norm(&w.expr) == norm(&g.expr));
        let drop = match column(new, &c.name) {
            Some(_) => format!("column {} (generation)", c.name),
            None => format!("drop column {}", c.name),
        };
        check(format!("column {}", c.name), &[&g.expr], both, drop)?;
    }
    Ok(())
}

/// A type SQLite takes in a `STRICT` table.
pub(crate) fn strict_type(name: &str) -> bool {
    ["int", "integer", "real", "text", "blob", "any"]
        .iter()
        .any(|t| name.eq_ignore_ascii_case(t))
}

/// In SQLite the key, the options and a column's type together decide what the table is: whether
/// a column holds NULL, and whether one is the rowid. Each column takes NULL afterwards if it does
/// on the side its own change is taken from.
fn settle_sqlite(
    object: &str,
    t: &mut TableBody,
    old: &TableBody,
    new: &TableBody,
    ops: &[&AlterOp],
) -> Result<(), DdlError> {
    let together = |what: String| {
        unsupported(
            object,
            format!("{what}. Also tick the other changes to the key and options of this table."),
        )
    };
    let keys = |t: &TableBody| {
        primary_key(t)
            .map(|k| k.columns.clone())
            .unwrap_or_default()
    };
    let optioned = ops.contains(&&AlterOp::TableOptions);
    let rekeyed = ops
        .iter()
        .any(|op| matches!(op, AlterOp::AddConstraint(n) if primary_key(new).is_some_and(|k| k.name == *n)));
    let nullability = |name: &str| {
        ops.iter().any(|op| {
            matches!(op, AlterOp::AlterColumn { name: n, changes }
                if n == name && changes.contains(&ColumnChange::Nullability))
        })
    };
    // `INT`, `INTEGER` and `BIGINT` are no difference, but one can be the rowid and two `STRICT`:
    // the new spelling comes with a change of the key or the options.
    let same_type = |a: &Column, b: &Column| {
        canonical_type(EngineKind::Sqlite, &a.type_name)
            == canonical_type(EngineKind::Sqlite, &b.type_name)
    };
    let key = keys(t);
    for c in &mut t.columns {
        if let Some(n) = column(new, &c.name)
            && (optioned || rekeyed && key.contains(&c.name))
            && same_type(c, n)
        {
            c.type_name = n.type_name.clone();
        }
    }
    // Nor is the direction of a key, which decides the same.
    if !rekeyed
        && !key.is_empty()
        && key == keys(new)
        && (optioned || key.iter().any(|n| nullability(n)))
    {
        t.indexes.retain(|i| !i.primary);
        t.indexes
            .extend(new.indexes.iter().find(|i| i.primary).cloned());
    }

    let sound = |t: &TableBody| {
        let keyed = primary_key(t).is_some();
        (!t.without_rowid || keyed) && (!t.autoincrement || t.rowid_column().is_some())
    };
    if !sound(t) && sound(old) && sound(new) {
        let what = if t.without_rowid {
            "a table WITHOUT ROWID needs a primary key"
        } else {
            "AUTOINCREMENT needs an INTEGER primary key"
        };
        if let (None, Some(k)) = (primary_key(t), primary_key(new)) {
            let reason = format!("{what}. Also tick \"add constraint {}\".", k.name);
            return Err(unsupported(object, reason));
        }
        return Err(together(what.to_owned()));
    }
    let misfit = |t: &TableBody, name: &str| {
        t.strict && column(t, name).is_some_and(|c| !strict_type(&c.type_name))
    };
    for i in 0..t.columns.len() {
        let name = t.columns[i].name.clone();
        let was = column(old, &name);
        // An added column is as it is declared.
        let takes = was.map(|was| match column(new, &name) {
            Some(n) if nullability(&name) => new.takes_null(n),
            _ => old.takes_null(was),
        });
        let wrong = |t: &TableBody| {
            let nullable = Column {
                nullable: true,
                ..t.columns[i].clone()
            };
            if misfit(t, &name) && !misfit(old, &name) && !misfit(new, &name) {
                let type_name = &t.columns[i].type_name;
                Some(format!(
                    "a STRICT table cannot have column {name} of type {type_name}"
                ))
            } else if takes == Some(true) && !t.takes_null(&nullable) {
                Some(format!("column {name} could no longer hold NULL"))
            } else {
                None
            }
        };
        if wrong(t).is_some()
            && let Some(was) = was.filter(|was| same_type(was, &t.columns[i]))
        {
            t.columns[i].type_name = was.type_name.clone();
        }
        if let Some(what) = wrong(t) {
            return Err(together(what));
        }
        if let Some(takes) = takes.filter(|takes| *takes != t.takes_null(&t.columns[i])) {
            t.columns[i].nullable = takes;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
