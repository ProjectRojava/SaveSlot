//! The net under the ticks of a migration (ADR-068): what its statements would delete, with what
//! goes along on that engine, against what the user ticked and what is made again.
//!
//! It follows the ticked changes one by one through a copy of the left model. It must not read
//! `depends_on` or `together`, nor share code with what finds them: it is there for the day one of
//! those is missing. Pure: no I/O.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use saveslot_core::EngineKind;
use saveslot_model::{
    Body, Column, Constraint, ConstraintKind, DatabaseModel, Index, Object, ObjectKey, ObjectKind,
    TableBody, mentions,
};

use crate::ddl::{Loss, Written};
use crate::diff::{
    AlterOp, Change, ChangeKind, Side, Subject, attached_to, generated_name, identity_sequence,
    is_routine, made_of, members, uses_type,
};
use crate::migration::{describe, object_words};
use crate::names;
use crate::normalize::normalize_expression as norm;
use crate::{DdlError, DdlOptions};

mod replay;

/// `(schema, name)`.
type Name = (String, String);

/// Refuses `ticked` when it deletes what is not in it. `rows` are all changes of the comparison,
/// from which the advice is taken. `script` is what was written for `ticked`, or `None` to go by
/// the changes alone.
pub(crate) fn check(
    rows: &[Change],
    ticked: &[Change],
    left: Side<'_>,
    right: Side<'_>,
    options: &DdlOptions,
    script: Option<&Written>,
) -> Result<(), DdlError> {
    let engine = left.engine;
    let found = if engine == EngineKind::Sqlite {
        // It does not tell names apart by case, and may have one in two spellings.
        let fold = |changes: &[Change]| changes.iter().map(names::fold_change).collect::<Vec<_>>();
        let (rows, ticked) = (fold(rows), fold(ticked));
        let (a, b) = (
            names::fold_model(left.model),
            names::fold_model(right.model),
        );
        let script = script.map(|s| Written {
            statements: s.statements.clone(),
            target: names::fold_model(&s.target),
        });
        let (a, b) = (Side { model: &a, engine }, Side { model: &b, engine });
        let world = World::after(&ticked, a, b, options, script.as_ref());
        world.losses(&rows, &ticked, a).into_iter().next()
    } else {
        let world = World::after(ticked, left, right, options, script);
        world.losses(rows, ticked, left).into_iter().next()
    };
    let Some(found) = found else {
        return Ok(());
    };
    let (key, part) = found.as_written(engine, left.model);
    Err(DdlError::Loss(Loss {
        object: format!("{}.{}", key.schema, key.name),
        lost: lost(&key, part.as_ref()),
        by: ticked.get(found.by).map(describe).unwrap_or_default(),
        tick: found.tick.and_then(|row| rows.get(row)).map(describe),
        itself: found.itself,
    }))
}

/// What is lost, and by which ticked change.
#[derive(Debug, Clone)]
struct Found {
    key: ObjectKey,
    part: Option<Part>,
    by: usize,
    /// The row to tick as well.
    tick: Option<usize>,
    /// The change is there to delete it, but it is on the other side too.
    itself: bool,
}

impl Found {
    /// The names as `left` spells them.
    fn as_written(&self, engine: EngineKind, left: &DatabaseModel) -> (ObjectKey, Option<Part>) {
        let same = |a: &str, b: &str| names::same(engine, a, b);
        let objects = left.schemas.iter().flat_map(|s| {
            let key = move |o| (ObjectKey::of(&s.name, o), o);
            s.objects.iter().map(key)
        });
        let found = { objects }.find(|(key, _)| {
            key.kind == self.key.kind
                && same(&key.schema, &self.key.schema)
                && same(&key.name, &self.key.name)
                && same(&key.qualifier, &self.key.qualifier)
        });
        let Some((key, o)) = found else {
            return (self.key.clone(), self.part.clone());
        };
        let part = self.part.clone().map(|part| {
            let Some(t) = Parts::of(o) else { return part };
            let spelled = |names: Vec<&String>, name: String| {
                let mut names = names.into_iter();
                names.find(|n| same(n, &name)).cloned().unwrap_or(name)
            };
            match part {
                Part::Column(n) => {
                    Part::Column(spelled(t.columns.iter().map(|c| &c.name).collect(), n))
                }
                Part::Constraint(n) => {
                    Part::Constraint(spelled(t.constraints.iter().map(|c| &c.name).collect(), n))
                }
                Part::Index(n) => {
                    Part::Index(spelled(t.indexes.iter().map(|i| &i.name).collect(), n))
                }
            }
        });
        (key, part)
    }
}

/// A part of a table. A key and a unique constraint are one with the index of their name.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Column(String),
    Constraint(String),
    Index(String),
}

impl Part {
    /// The same by its name: a unique constraint is an index, and is listed as either.
    fn other(&self) -> Option<Self> {
        match self {
            Part::Column(_) => None,
            Part::Constraint(n) => Some(Part::Index(n.clone())),
            Part::Index(n) => Some(Part::Constraint(n.clone())),
        }
    }
}

/// The parts of a table that `change` is there to drop.
fn dropped_parts(change: &Change) -> impl Iterator<Item = (&ObjectKey, Part)> {
    let (key, ops) = match (&change.object, &change.kind) {
        (Subject::Object(key), ChangeKind::Alter(ops)) => (Some(key), ops.as_slice()),
        _ => (None, [].as_slice()),
    };
    ops.iter().filter_map(move |op| {
        let part = match op {
            AlterOp::DropColumn(n) => Part::Column(n.clone()),
            AlterOp::DropConstraint(n) => Part::Constraint(n.clone()),
            AlterOp::DropIndex(n) => Part::Index(n.clone()),
            _ => return None,
        };
        Some((key?, part))
    })
}

fn lost(key: &ObjectKey, part: Option<&Part>) -> String {
    match part {
        None => {
            let what = match key.kind {
                ObjectKind::Table | ObjectKind::PartitionedTable => " and all its rows",
                ObjectKind::Sequence => " and its current value",
                _ => "",
            };
            format!("{}{what}", object_words(key))
        }
        Some(Part::Column(n)) => format!("column {n} and its data"),
        Some(Part::Constraint(n)) => format!("constraint {n}"),
        Some(Part::Index(n)) => format!("index {n}"),
    }
}

/// Something that went although the change is about something else.
#[derive(Debug)]
struct Taken {
    key: ObjectKey,
    /// `None` is the whole object.
    part: Option<Part>,
    /// The table is a partition, and its parent lost the same.
    from_parent: bool,
    /// Belongs to a relation or column, which went.
    owned: bool,
    /// Which ticked change did it.
    by: usize,
}

type Objects<'a> = BTreeMap<ObjectKey, Cow<'a, Object>>;

/// What a table has, or a materialized view: columns and indexes.
#[derive(Clone, Copy)]
struct Parts<'t> {
    columns: &'t [Column],
    constraints: &'t [Constraint],
    indexes: &'t [Index],
}

impl<'t> Parts<'t> {
    fn of(o: &'t Object) -> Option<Self> {
        match &o.body {
            Body::Table(t) => Some(t.into()),
            Body::View(v) => Some(Self {
                columns: &v.columns,
                constraints: &[],
                indexes: &v.indexes,
            }),
            _ => None,
        }
    }
}

impl<'t> From<&'t TableBody> for Parts<'t> {
    fn from(t: &'t TableBody) -> Self {
        Self {
            columns: &t.columns,
            constraints: &t.constraints,
            indexes: &t.indexes,
        }
    }
}

/// What is there while the ticked changes run.
struct World<'a> {
    objects: Objects<'a>,
    right: Objects<'a>,
    /// What may be on a relation: its partitions, triggers, rules, policies and sequences.
    on: BTreeMap<Name, BTreeSet<ObjectKey>>,
    taken: Vec<Taken>,
    /// The change that runs.
    by: usize,
    engine: EngineKind,
    cascade: bool,
    /// What was written for the changes.
    script: Option<&'a Written>,
}

fn all(model: &DatabaseModel) -> Objects<'_> {
    let mut out = BTreeMap::new();
    for schema in &model.schemas {
        let members = members(schema);
        for o in &schema.objects {
            if !members.contains(&o.meta.id) && !identity_sequence(schema, o) {
                out.insert(ObjectKey::of(&schema.name, o), Cow::Borrowed(o));
            }
        }
    }
    out
}

fn parent(o: &Object) -> Option<&Name> {
    match &o.body {
        Body::Table(t) => t.partition.as_ref()?.parent.as_ref(),
        _ => None,
    }
}

/// The relation `o` goes with, and the column if it is one's.
fn host<'a>(key: &'a ObjectKey, o: &'a Object) -> Option<(&'a str, &'a str, Option<&'a str>)> {
    if let Body::Sequence(q) = &o.body {
        let (schema, table, column) = q.owned_by.as_ref()?;
        return Some((schema, table, Some(column)));
    }
    if let Some((schema, table)) = parent(o) {
        return Some((schema, table, None));
    }
    attached_to(o).map(|table| (key.schema.as_str(), table, None))
}

fn table_in<'w>(objects: &'w Objects<'_>, schema: &str, name: &str) -> Option<&'w TableBody> {
    match &relation_in(objects, schema, name)?.1.body {
        Body::Table(t) => Some(t),
        _ => None,
    }
}

fn parts_in<'w>(objects: &'w Objects<'_>, schema: &str, name: &str) -> Option<Parts<'w>> {
    Parts::of(relation_in(objects, schema, name)?.1)
}

/// A trigger that fires for each row, which PostgreSQL also puts on each partition.
fn for_each_row(o: &Object) -> bool {
    match &o.body {
        Body::Trigger(t) => t.definition.as_deref().is_none_or(|text| {
            let text = text.to_ascii_uppercase();
            text.split_whitespace()
                .collect::<Vec<_>>()
                .windows(2)
                .any(|w| w == ["EACH", "ROW"])
        }),
        _ => false,
    }
}

fn trigger_on(schema: &str, table: &str, name: &str) -> ObjectKey {
    ObjectKey {
        kind: ObjectKind::Trigger,
        schema: schema.to_owned(),
        name: name.to_owned(),
        qualifier: table.to_owned(),
    }
}

fn relation_in<'w, 'a>(
    objects: &'w Objects<'a>,
    schema: &str,
    name: &str,
) -> Option<(&'w ObjectKey, &'w Cow<'a, Object>)> {
    [
        ObjectKind::Table,
        ObjectKind::PartitionedTable,
        ObjectKind::View,
        ObjectKind::MaterializedView,
        ObjectKind::ForeignTable,
        ObjectKind::VirtualTable,
    ]
    .into_iter()
    .find_map(|kind| {
        objects.get_key_value(&ObjectKey {
            kind,
            schema: schema.to_owned(),
            name: name.to_owned(),
            qualifier: String::new(),
        })
    })
}

/// What is in the place of `key`: a table can become a view, and a type a domain.
fn in_place<'w>(objects: &'w Objects<'_>, key: &ObjectKey) -> Option<&'w ObjectKey> {
    if key.kind.is_relation() {
        return relation_in(objects, &key.schema, &key.name).map(|(key, _)| key);
    }
    let other = match key.kind {
        ObjectKind::Type => Some(ObjectKind::Domain),
        ObjectKind::Domain => Some(ObjectKind::Type),
        _ => None,
    };
    let other = other.map(|kind| ObjectKey {
        kind,
        ..key.clone()
    });
    let found = [Some(key), other.as_ref()].into_iter().flatten();
    found
        .filter_map(|key| objects.get_key_value(key))
        .map(|(key, _)| key)
        .next()
}

// ---- parts of a table ----------------------------------------------------------------------------

fn is_key(c: &Constraint) -> bool {
    matches!(c.kind, ConstraintKind::PrimaryKey | ConstraintKind::Unique)
}

fn text(c: &Constraint) -> &str {
    match (&c.check_expr, c.kind) {
        (Some(e), _) => e,
        (None, ConstraintKind::Check | ConstraintKind::Exclusion) => &c.definition,
        _ => "",
    }
}

fn constraint_uses(c: &Constraint, column: &str) -> bool {
    c.columns.iter().any(|n| n == column) || mentions(text(c), column)
}

fn index_uses(i: &Index, column: &str) -> bool {
    let named = |text: &String| text == column || mentions(text, column);
    i.keys.iter().any(|k| named(&k.expr)) || i.include.iter().chain(&i.predicate).any(named)
}

/// The plain columns an index is on, sorted; `None` if it is on anything else or on some rows.
fn index_columns<'t>(columns: &'t [Column], i: &Index) -> Option<Vec<&'t str>> {
    let keys = i.keys.iter().map(|k| names::key_column(columns, &k.expr));
    let mut columns = keys.collect::<Option<Vec<_>>>()?;
    columns.sort_unstable();
    i.predicate.is_none().then_some(columns)
}

fn sorted(columns: &[String]) -> Vec<&str> {
    let mut out: Vec<&str> = columns.iter().map(String::as_str).collect();
    out.sort_unstable();
    out
}

/// One of the constraints and indexes of a table, or of the indexes of a materialized view.
#[derive(Clone, Copy)]
enum Held<'t> {
    /// With the index behind it, when it is a key that the table lists one for.
    Constraint(&'t Constraint, Option<&'t Index>),
    Index(&'t [Column], &'t Index),
}

impl<'t> Held<'t> {
    fn all(t: impl Into<Parts<'t>>) -> impl Iterator<Item = Self> {
        let t = t.into();
        // The index behind a key is the key.
        let own = move |i: &&Index| {
            !i.primary && !t.constraints.iter().any(|c| is_key(c) && c.name == i.name)
        };
        let constraints = t.constraints.iter().map(move |c| {
            let behind = t.indexes.iter().find(|i| is_key(c) && i.name == c.name);
            Held::Constraint(c, behind)
        });
        constraints.chain(
            t.indexes
                .iter()
                .filter(own)
                .map(move |i| Held::Index(t.columns, i)),
        )
    }

    fn named(t: impl Into<Parts<'t>>, name: &str) -> impl Iterator<Item = Self> {
        Self::all(t).filter(move |h| h.name() == name)
    }

    fn name(self) -> &'t str {
        match self {
            Held::Constraint(c, _) => &c.name,
            Held::Index(_, i) => &i.name,
        }
    }

    fn part(self) -> Part {
        match self {
            Held::Constraint(c, _) => Part::Constraint(c.name.clone()),
            Held::Index(_, i) => Part::Index(i.name.clone()),
        }
    }

    /// The columns whose values it makes unique together.
    fn unique(self) -> Option<Vec<&'t str>> {
        match self {
            Held::Constraint(c, _) => is_key(c).then(|| sorted(&c.columns)),
            Held::Index(columns, i) => index_columns(columns, i).filter(|_| i.unique),
        }
    }

    /// The columns of which only the first characters count, with how many.
    fn lengths(self) -> Vec<(String, &'t str)> {
        match self {
            Held::Constraint(_, behind) => behind.map(names::lengths).unwrap_or_default(),
            Held::Index(_, i) => names::lengths(i),
        }
    }

    /// Whether both do the same, whatever they are called.
    fn does_the_same(self, other: Held<'_>) -> bool {
        if let (Some(a), Some(b)) = (self.unique(), other.unique()) {
            return a == b && self.lengths() == other.lengths();
        }
        match (self, other) {
            (Held::Constraint(c, _), Held::Constraint(d, _)) if c.kind == d.kind => {
                match (&c.foreign, &d.foreign) {
                    (Some(f), Some(g)) => {
                        c.columns == d.columns
                            && (&f.schema, &f.table, &f.columns)
                                == (&g.schema, &g.table, &g.columns)
                    }
                    _ => !is_key(c) && norm(text(c)) == norm(text(d)),
                }
            }
            (Held::Index(_, i), Held::Index(_, j)) => {
                let keys = |i: &Index| i.keys.iter().map(|k| norm(&k.expr)).collect::<Vec<_>>();
                let predicate = |i: &Index| i.predicate.as_deref().map(norm);
                i.unique == j.unique && keys(i) == keys(j) && predicate(i) == predicate(j)
            }
            _ => false,
        }
    }

    /// Whether `other`, of the other side, is what this one is there: by its name, by what it
    /// does, or because a table has one primary key.
    fn is(self, other: Held<'_>) -> bool {
        let primary = |h: Held<'_>| matches!(h, Held::Constraint(c, _) if c.kind == ConstraintKind::PrimaryKey);
        // A check or foreign key and an index have nothing in common but the name.
        let alike =
            !matches!((self, other), (Held::Constraint(c, _), Held::Index(..)) if !is_key(c));
        alike && self.name() == other.name() && !generated_name(self.name())
            || primary(self) && primary(other)
            || self.does_the_same(other)
    }
}

/// `part` of the table `key`, if it is a constraint or index.
fn held<'w>(objects: &'w Objects<'_>, key: &ObjectKey, part: Option<&Part>) -> Option<Held<'w>> {
    let t = parts_in(objects, &key.schema, &key.name)?;
    Held::all(t).find(|h| Some(&h.part()) == part)
}

/// Takes the constraint or index out of `t`, with the index or constraint that is the same thing.
fn take_out(t: &mut TableBody, part: &Part) {
    let (Part::Constraint(name) | Part::Index(name)) = part else {
        return;
    };
    let is_index = matches!(part, Part::Index(_));
    let primary = t
        .constraints
        .iter()
        .any(|c| !is_index && c.name == *name && c.kind == ConstraintKind::PrimaryKey);
    let key = t.constraints.iter().any(|c| c.name == *name && is_key(c));
    t.indexes
        .retain(|i| !(i.name == *name && (is_index || key)) && !(primary && i.primary));
    t.constraints
        .retain(|c| c.name != *name || is_index && c.kind != ConstraintKind::Unique);
}

/// Puts what `part` names in `from` into `t`, with the index or constraint that is the same thing.
fn put_in(t: &mut TableBody, from: &TableBody, name: &str) {
    let constraints = from.constraints.iter().filter(|c| c.name == name);
    t.constraints.extend(constraints.cloned());
    let indexes = from.indexes.iter().filter(|i| i.name == name);
    t.indexes.extend(indexes.cloned());
}

/// The indexes of the materialized view `key` in `model`.
fn view_indexes<'m>(model: &'m DatabaseModel, key: &ObjectKey) -> Option<&'m Vec<Index>> {
    let objects = &model.schema(&key.schema)?.objects;
    objects.iter().find_map(|o| match &o.body {
        Body::View(v) if o.meta.kind == key.kind && o.meta.name == key.name => Some(&v.indexes),
        _ => None,
    })
}

// ---- running the changes -------------------------------------------------------------------------

impl<'a> World<'a> {
    /// The left side after `ticked`, and what went along on the way.
    fn after(
        ticked: &[Change],
        left: Side<'a>,
        right: Side<'a>,
        options: &DdlOptions,
        script: Option<&'a Written>,
    ) -> Self {
        let mut world = Self {
            objects: BTreeMap::new(),
            right: all(right.model),
            on: BTreeMap::new(),
            taken: Vec::new(),
            by: 0,
            engine: left.engine,
            cascade: options.cascade,
            script,
        };
        for (key, o) in all(left.model) {
            world.put(key, o);
        }
        for (by, change) in ticked.iter().enumerate() {
            world.by = by;
            world.run(change);
        }
        world
    }

    fn put(&mut self, key: ObjectKey, o: Cow<'a, Object>) {
        if let Some((schema, table, _)) = host(&key, &o) {
            let on = self.on.entry((schema.to_owned(), table.to_owned()));
            on.or_default().insert(key.clone());
        }
        self.objects.insert(key, o);
    }

    /// The table `key`, to change it.
    fn table(&mut self, key: &ObjectKey) -> Option<&mut TableBody> {
        match &mut self.objects.get_mut(key)?.to_mut().body {
            Body::Table(t) => Some(t),
            _ => None,
        }
    }

    fn indexes_of_view(&mut self, key: &ObjectKey) -> Option<&mut Vec<Index>> {
        match &mut self.objects.get_mut(key)?.to_mut().body {
            Body::View(v) => Some(&mut v.indexes),
            _ => None,
        }
    }

    fn table_there(&self, key: &ObjectKey) -> Option<&TableBody> {
        match &self.objects.get(key)?.body {
            Body::Table(t) => Some(t),
            _ => None,
        }
    }

    /// What goes with the relation, or only with one of its columns.
    fn hosted(&self, relation: (&str, &str), column: Option<&str>) -> Vec<ObjectKey> {
        let name = (relation.0.to_owned(), relation.1.to_owned());
        let on = self.on.get(&name).into_iter().flatten();
        let still = on.filter(|key| {
            let host = self.objects.get(*key).and_then(|o| host(key, o));
            host.is_some_and(|(schema, table, of)| {
                (schema, table) == relation && column.is_none_or(|c| of == Some(c))
            })
        });
        still.cloned().collect()
    }

    fn partitions(&self, key: &ObjectKey) -> Vec<ObjectKey> {
        let mut out = self.hosted((&key.schema, &key.name), None);
        out.retain(|key| self.objects.get(key).is_some_and(|o| parent(o).is_some()));
        out
    }

    /// The triggers the partitions of `table` have because it has the trigger `name`.
    fn on_partitions(&self, table: &ObjectKey, name: &str) -> Vec<ObjectKey> {
        let partitions = self.partitions(table).into_iter();
        let keys = partitions.map(|x| trigger_on(&x.schema, &x.name, name));
        keys.filter(|key| self.objects.get(key).is_some_and(|o| for_each_row(o)))
            .collect()
    }

    /// Gives the partitions of the relation `on` its trigger `name`.
    fn hand_down(&mut self, on: (&str, &str), name: &str) {
        let table = relation_in(&self.objects, on.0, on.1).map(|(key, _)| key.clone());
        for x in table
            .iter()
            .flat_map(|t| self.partitions(t))
            .collect::<Vec<_>>()
        {
            let key = trigger_on(&x.schema, &x.name, name);
            if self.objects.contains_key(&key) {
                continue;
            }
            let new = self.right.get(&key).cloned();
            let of_parent = self.objects.get(&trigger_on(on.0, on.1, name));
            let Some(mut new) = new.or_else(|| of_parent.cloned()) else {
                continue;
            };
            if attached_to(&new) != Some(&x.name)
                && let Body::Trigger(t) = &mut new.to_mut().body
            {
                t.table = (x.schema.clone(), x.name.clone());
            }
            self.put(key, new);
            self.hand_down((&x.schema, &x.name), name);
        }
    }

    /// Takes from the new partition `t` what its parent does not have yet, and cannot give it.
    fn as_the_parent_is(&self, t: &mut TableBody) {
        let of = t.partition.as_ref().and_then(|p| p.parent.as_ref());
        let Some(parent) = of.and_then(|(schema, name)| table_in(&self.objects, schema, name))
        else {
            return;
        };
        let given = |h: &Held<'_>| Held::all(parent).any(|p| p.does_the_same(*h));
        let not_yet: Vec<Part> = Held::all(&*t)
            .filter(|h| t.inherited.iter().any(|n| n == h.name()) && !given(h))
            .map(Held::part)
            .collect();
        for part in not_yet {
            take_out(t, &part);
            if let Part::Constraint(name) | Part::Index(name) = &part {
                t.inherited.retain(|n| n != name);
            }
        }
    }

    fn run(&mut self, change: &Change) {
        match (&change.object, &change.kind) {
            (Subject::Schema(name), ChangeKind::Drop) => {
                // The others refuse to drop a schema that holds something.
                if self.engine.is_mysql_family() || self.cascade {
                    let of_schema = self.objects.keys().filter(|k| k.schema == *name);
                    for key in of_schema.cloned().collect::<Vec<_>>() {
                        self.take(&key, false, false);
                    }
                }
            }
            (Subject::Schema(_), _) => {}
            (Subject::Object(key), ChangeKind::Drop) => self.delete(key),
            (Subject::Object(key), ChangeKind::Create) => {
                let Some(mut new) = self.right.get(key).cloned() else {
                    return;
                };
                // Its foreign keys are changes of their own.
                if let Body::Table(t) = &new.body
                    && t.constraints.iter().any(|c| c.foreign.is_some())
                    && let Body::Table(t) = &mut new.to_mut().body
                {
                    let inherited = &t.inherited;
                    t.constraints
                        .retain(|c| c.foreign.is_none() || inherited.contains(&c.name));
                }
                if let Body::Table(t) = &new.body
                    && !t.inherited.is_empty()
                    && let Body::Table(t) = &mut new.to_mut().body
                {
                    self.as_the_parent_is(t);
                }
                // A view that is made again has the indexes that were written for it.
                let written = self.script.and_then(|s| view_indexes(&s.target, key));
                if let (Some(indexes), Body::View(v)) = (written, &new.body)
                    && v.indexes != *indexes
                    && let Body::View(v) = &mut new.to_mut().body
                {
                    v.indexes.clone_from(indexes);
                }
                let of_rows = for_each_row(&new);
                self.put(key.clone(), new);
                if of_rows {
                    self.hand_down((&key.schema, &key.qualifier), &key.name);
                }
            }
            (Subject::Object(key), ChangeKind::Alter(ops)) => {
                for op in ops {
                    self.alter(key, op);
                }
            }
        }
    }

    /// [`Self::delete`] of what no change is about by itself.
    fn take(&mut self, key: &ObjectKey, owned: bool, from_parent: bool) {
        if self.objects.contains_key(key) {
            self.taken.push(Taken {
                key: key.clone(),
                part: None,
                from_parent,
                owned,
                by: self.by,
            });
            self.delete(key);
        }
    }

    /// `key` and everything that goes with it.
    fn delete(&mut self, key: &ObjectKey) {
        let Some(gone) = self.objects.remove(key) else {
            return;
        };
        if key.kind.is_relation() {
            for on in self.hosted((&key.schema, &key.name), None) {
                let partition = self.objects.get(&on).is_some_and(|o| parent(o).is_some());
                self.take(&on, !partition, false);
            }
        }
        if for_each_row(&gone) {
            let on = relation_in(&self.objects, &key.schema, &key.qualifier);
            for trigger in on
                .map(|(table, _)| self.on_partitions(table, &key.name))
                .unwrap_or_default()
            {
                self.take(&trigger, false, true);
            }
        }
        if self.cascade && matches!(self.engine, EngineKind::Postgres | EngineKind::Cockroach) {
            self.cascade(key, &gone);
        }
    }

    /// What `DROP … CASCADE` takes beyond what always goes along.
    fn cascade(&mut self, gone: &ObjectKey, o: &Object) {
        let relation = gone.kind.is_relation();
        let of_type = matches!(o.body, Body::Type(_) | Body::Domain(_));
        // CockroachDB has no `CASCADE` for routines.
        let routine = is_routine(gone.kind) && self.engine == EngineKind::Postgres;
        let mut objects = Vec::new();
        let mut parts = Vec::new();
        for (key, o) in &self.objects {
            let source = match &o.body {
                Body::View(v) => v.definition.as_deref(),
                _ if attached_to(o).is_some() && routine => o.source(),
                _ => None,
            };
            let reads = (relation || routine) && source.is_some_and(|t| mentions(t, &gone.name));
            let made = made_of(o);
            let holds = |t: &str| of_type && uses_type(t, &gone.schema, &gone.name);
            if reads || made.into_iter().any(holds) {
                objects.push(key.clone());
            }
            let Body::Table(t) = &o.body else { continue };
            for c in t.columns.iter().filter(|c| holds(&c.type_name)) {
                parts.push((key.clone(), Part::Column(c.name.clone())));
            }
            for c in &t.constraints {
                let points = |f: &saveslot_model::ForeignRef| {
                    relation && f.schema == gone.schema && f.table == gone.name
                };
                if c.foreign.as_ref().is_some_and(points) {
                    parts.push((key.clone(), Part::Constraint(c.name.clone())));
                }
            }
        }
        for key in objects {
            self.take(&key, false, false);
        }
        for (key, part) in parts {
            self.take_part(&key, part, false);
        }
    }

    fn take_part(&mut self, key: &ObjectKey, part: Part, from_parent: bool) {
        self.taken.push(Taken {
            key: key.clone(),
            part: Some(part.clone()),
            from_parent,
            owned: false,
            by: self.by,
        });
        self.delete_part(key, &part);
    }

    /// The column, constraint or index and what goes with it, here and in the partitions.
    fn delete_part(&mut self, key: &ObjectKey, part: &Part) {
        let Some(old) = self.objects.get(key).cloned() else {
            return;
        };
        let Some(old) = Parts::of(&old) else { return };
        let partitions = self.partitions(key);
        match part {
            Part::Column(column) => {
                if let Some(t) = self.table(key) {
                    t.columns.retain(|c| c.name != *column);
                }
                let uses = |h: &Held<'_>| match h {
                    Held::Constraint(c, _) => constraint_uses(c, column),
                    Held::Index(_, i) => index_uses(i, column),
                };
                for h in Held::all(old).filter(uses) {
                    self.take_part(key, h.part(), false);
                }
                for on in self.hosted((&key.schema, &key.name), Some(column)) {
                    self.take(&on, true, false);
                }
                for x in partitions {
                    self.take_part(&x, part.clone(), true);
                }
            }
            Part::Constraint(name) | Part::Index(name) => {
                if let Some(t) = self.table(key) {
                    take_out(t, part);
                } else if let Some(indexes) = self.indexes_of_view(key) {
                    indexes.retain(|i| i.name != *name);
                }
                for h in Held::named(old, name).filter(|h| h.part() == *part) {
                    for x in &partitions {
                        for part in self.parts_from_parent(x, h) {
                            self.take_part(x, part, true);
                        }
                    }
                    // Its `DROP INDEX` of a unique index is a `CASCADE`.
                    if self.engine == EngineKind::Cockroach
                        && let Some(columns) = h.unique()
                    {
                        self.unpointed(key, &columns);
                    }
                }
            }
        }
    }

    /// What the partition `x` has because its parent has `h`.
    fn parts_from_parent(&self, x: &ObjectKey, h: Held<'_>) -> Vec<Part> {
        let Some(t) = self.table_there(x) else {
            return Vec::new();
        };
        let same = Held::all(t).filter(|c| t.inherited.iter().any(|n| n == c.name()));
        same.filter(|c| c.does_the_same(h))
            .map(Held::part)
            .collect()
    }

    /// The foreign keys that point at a key `key` had, unless another one is on its columns.
    fn unpointed(&mut self, key: &ObjectKey, columns: &[&str]) {
        let there = self.table_there(key);
        if there.is_some_and(|t| Held::all(t).any(|h| h.unique().as_deref() == Some(columns))) {
            return;
        }
        let mut gone = Vec::new();
        for (from, o) in &self.objects {
            let Body::Table(t) = &o.body else { continue };
            for c in &t.constraints {
                if c.foreign.as_ref().is_some_and(|f| {
                    f.schema == key.schema && f.table == key.name && sorted(&f.columns) == columns
                }) {
                    gone.push((from.clone(), Part::Constraint(c.name.clone())));
                }
            }
        }
        for (from, part) in gone {
            self.take_part(&from, part, false);
        }
    }

    fn alter(&mut self, key: &ObjectKey, op: &AlterOp) {
        match op {
            AlterOp::DropColumn(n) => self.delete_part(key, &Part::Column(n.clone())),
            AlterOp::DropConstraint(n) => self.delete_part(key, &Part::Constraint(n.clone())),
            AlterOp::DropIndex(n) => self.delete_part(key, &Part::Index(n.clone())),
            AlterOp::AddConstraint(n) | AlterOp::AddIndex(n) => self.add(key, n),
            AlterOp::AddColumn(n) => {
                let new = table_in(&self.right, &key.schema, &key.name);
                let new = new.and_then(|t| t.columns.iter().find(|c| c.name == *n));
                let new = new.cloned();
                if let Some(t) = self.table(key) {
                    t.columns.extend(new);
                }
            }
            AlterOp::DetachPartition => {
                let from = self.objects.get(key).and_then(|o| parent(o).cloned());
                if let Some((schema, table)) = from {
                    for on in self.hosted((&key.schema, &key.name), None) {
                        let of_parent = trigger_on(&schema, &table, &on.name);
                        let given = |key| self.objects.get(key).is_some_and(|o| for_each_row(o));
                        if on.kind == ObjectKind::Trigger && given(&on) && given(&of_parent) {
                            self.take(&on, false, true);
                        }
                    }
                }
                if let Some(t) = self.table(key) {
                    t.inherited.clear();
                    if let Some(p) = &mut t.partition {
                        p.parent = None;
                    }
                }
            }
            AlterOp::AttachPartition => {
                let new = table_in(&self.right, &key.schema, &key.name).cloned();
                let (Some(mut new), Some(o)) = (new, self.objects.remove(key)) else {
                    return;
                };
                let to = new.partition.as_ref().and_then(|p| p.parent.clone());
                self.as_the_parent_is(&mut new);
                let mut o = o.into_owned();
                if let Body::Table(t) = &mut o.body {
                    t.partition.clone_from(&new.partition);
                    for name in &new.inherited {
                        if Held::named(&*t, name).next().is_none() {
                            put_in(t, &new, name);
                        }
                    }
                    t.inherited = new.inherited;
                }
                self.put(key.clone(), Cow::Owned(o));
                if let Some((schema, table)) = to {
                    let on = self.hosted((&schema, &table), None);
                    for trigger in on.into_iter().filter(|k| k.kind == ObjectKind::Trigger) {
                        if self.objects.get(&trigger).is_some_and(|o| for_each_row(o)) {
                            self.hand_down((&schema, &table), &trigger.name);
                        }
                    }
                }
            }
            AlterOp::ReleaseSequence | AlterOp::SequenceOptions => {
                let new = self.right.get(key).and_then(|o| match &o.body {
                    Body::Sequence(q) => q.owned_by.clone(),
                    _ => None,
                });
                let Some(o) = self.objects.remove(key) else {
                    return;
                };
                let mut o = o.into_owned();
                if let Body::Sequence(q) = &mut o.body {
                    q.owned_by = new.filter(|_| *op == AlterOp::SequenceOptions);
                }
                self.put(key.clone(), Cow::Owned(o));
            }
            // Nothing goes. PostgreSQL replaces a generated column, and the generator makes again
            // what was on it.
            _ => {}
        }
    }

    /// Adds a constraint or index of the right side, here and in the partitions.
    fn add(&mut self, key: &ObjectKey, name: &str) {
        let of_view = self.right.get(key).and_then(|o| match &o.body {
            Body::View(v) => v.indexes.iter().find(|i| i.name == name).cloned(),
            _ => None,
        });
        if let Some(new) = of_view {
            if let Some(indexes) = self.indexes_of_view(key)
                && !indexes.iter().any(|i| i.name == name)
            {
                indexes.push(new);
            }
            return;
        }
        let Some(new) = table_in(&self.right, &key.schema, &key.name).cloned() else {
            return;
        };
        if let Some(t) = self.table(key) {
            put_in(t, &new, name);
        }
        for x in self.partitions(key) {
            let Some(right) = table_in(&self.right, &x.schema, &x.name).cloned() else {
                continue;
            };
            let Some(t) = self.table(&x) else { continue };
            for h in Held::named(&new, name) {
                let same =
                    Held::all(&right).filter(|c| right.inherited.iter().any(|n| n == c.name()));
                for c in same.filter(|c| c.does_the_same(h)) {
                    put_in(t, &right, c.name());
                    t.inherited.push(c.name().to_owned());
                }
            }
        }
    }

    // ---- what is lost ----------------------------------------------------------------------------

    fn losses(&self, rows: &[Change], ticked: &[Change], left: Side<'_>) -> Vec<Found> {
        let old = all(left.model);
        let is = |a: &Change, b: &Change| a.object == b.object && a.kind == b.kind;
        let found = |key: &ObjectKey, part: Option<&Part>, by: usize, itself: bool| {
            let instead = self.instead(key, part, held(&old, key, part));
            let mut open = instead.iter().filter_map(|c| {
                let row = rows.iter().position(|row| is(row, c))?;
                (!ticked.iter().any(|t| is(t, c))).then_some(row)
            });
            Found {
                key: key.clone(),
                part: part.cloned(),
                by,
                tick: open.next(),
                itself,
            }
        };
        let dropped: BTreeSet<&ObjectKey> = ticked
            .iter()
            .filter(|c| c.kind == ChangeKind::Drop)
            .filter_map(|c| match &c.object {
                Subject::Object(key) => Some(key),
                Subject::Schema(_) => None,
            })
            .collect();
        let parts: Vec<(&ObjectKey, Part)> = ticked.iter().flat_map(dropped_parts).collect();
        let is_named = |key: &ObjectKey, part: &Part| {
            parts.iter().any(|(of, p)| {
                (&of.schema, &of.name) == (&key.schema, &key.name)
                    && (p == part || part.other().as_ref() == Some(p))
            })
        };
        let mut out = Vec::new();
        for t in &self.taken {
            let part = t.part.as_ref();
            let named = part.map_or_else(|| dropped.contains(&t.key), |p| is_named(&t.key, p));
            if !named
                && !self.goes_with_its_host(t, held(&old, &t.key, part))
                && !self.made_again(t, held(&old, &t.key, part))
            {
                out.push(found(&t.key, part, t.by, false));
            }
        }
        // What is replaced is deleted by a change of its own, and there again after another.
        for (by, c) in ticked.iter().enumerate() {
            let Subject::Object(key) = &c.object else {
                continue;
            };
            let whole = c.kind == ChangeKind::Drop;
            if whole
                && in_place(&self.right, key).is_some()
                && in_place(&self.objects, key).is_none()
            {
                out.push(found(key, None, by, true));
            }
            if whole && !key.kind.is_relation() {
                continue;
            }
            let Some(t) = parts_in(&old, &key.schema, &key.name) else {
                continue;
            };
            // Dropping a view says nothing of its indexes, when it is there again.
            let again = self.objects.get(key).filter(|_| whole);
            let again = again.filter(|o| matches!(o.body, Body::View(_)));
            let again = again.and_then(|o| Parts::of(o));
            let its: Vec<Part> = dropped_parts(c).map(|(_, part)| part).collect();
            for h in Held::all(t) {
                let part = h.part();
                let goes = whole
                    || its
                        .iter()
                        .any(|p| *p == part || part.other().as_ref() == Some(p));
                let left_out = again.is_some_and(|now| {
                    !is_named(key, &part) && !Held::all(now).any(|n| n.does_the_same(h))
                });
                if goes && (left_out || self.is_missing(key, h)) {
                    out.push(found(key, Some(&part), by, !whole));
                }
            }
        }
        if let Some(script) = self.script.filter(|_| self.engine == EngineKind::Sqlite) {
            for (key, part, by) in self.left_out_by(script, ticked, left.model) {
                out.push(found(&key, part.as_ref(), by, false));
            }
        }
        out
    }

    /// Whether the right side has `h` and the table, which is there, does not.
    fn is_missing(&self, key: &ObjectKey, h: Held<'_>) -> bool {
        let table = |objects| parts_in(objects, &key.schema, &key.name);
        let (Some(new), Some(now)) = (table(&self.right), table(&self.objects)) else {
            return false;
        };
        let mut wanted = Held::all(new).filter(|d| h.is(*d)).peekable();
        wanted.peek().is_some()
            && !wanted.any(|d| Held::all(now).any(|n| n.name() == d.name() || n.does_the_same(d)))
    }

    /// What nobody was shown a change for, because it goes with something else on both sides.
    fn goes_with_its_host(&self, t: &Taken, old: Option<Held<'_>>) -> bool {
        let table = parts_in(&self.right, &t.key.schema, &t.key.name);
        match &t.part {
            // The trigger of a partition's parent goes from the partition with either of them. Not
            // from one that is by itself on the right.
            None if t.from_parent => {
                let relation = |objects| relation_in(objects, &t.key.schema, &t.key.qualifier);
                !self.right.contains_key(&t.key)
                    && (relation(&self.right).is_none()
                        || relation(&self.objects)
                            .is_none_or(|(table, _)| self.stays_with_its_parent(table)))
            }
            // A sequence with its column, a trigger with its table.
            None if t.owned => match self.right.get(&t.key) {
                Some(_) => false,
                None => match &t.key.qualifier {
                    on if on.is_empty() => true,
                    on => relation_in(&self.right, &t.key.schema, on).is_none(),
                },
            },
            None => false,
            Some(_) if !t.from_parent => false,
            Some(part) => table.is_none_or(|new| match part {
                _ if self.stays_with_its_parent(&t.key) => {
                    // The right side can have it by itself, and not from the parent.
                    let right = table_in(&self.right, &t.key.schema, &t.key.name);
                    let inherited = right.map_or(&[][..], |r| &r.inherited);
                    let own = |n: &Held<'_>| !inherited.iter().any(|i| i == n.name());
                    !Held::all(new)
                        .filter(own)
                        .any(|n| old.is_some_and(|h| h.is(n)))
                }
                Part::Column(n) => !new.columns.iter().any(|c| c.name == *n),
                Part::Constraint(n) | Part::Index(n) => Held::named(new, n).next().is_none(),
            }),
        }
    }

    /// Whether the table is still a partition of what it is one of on the right.
    fn stays_with_its_parent(&self, key: &ObjectKey) -> bool {
        let parent = |objects: &Objects<'_>| objects.get(key).and_then(|o| parent(o).cloned());
        let now = parent(&self.objects);
        now.is_some() && now == parent(&self.right)
    }

    /// Whether it is there again. What held data is not: only its name is.
    fn made_again(&self, t: &Taken, old: Option<Held<'_>>) -> bool {
        match &t.part {
            None => {
                let holds_data = matches!(
                    t.key.kind,
                    ObjectKind::Table
                        | ObjectKind::PartitionedTable
                        | ObjectKind::ForeignTable
                        | ObjectKind::Sequence
                );
                !holds_data && in_place(&self.objects, &t.key).is_some()
            }
            Some(Part::Column(_)) => false,
            Some(_) => {
                let now = parts_in(&self.objects, &t.key.schema, &t.key.name);
                old.zip(now)
                    .is_some_and(|(h, now)| Held::all(now).any(|n| h.is(n)))
            }
        }
    }

    /// The changes that would keep it, or that are about its loss: the first one there is, is the
    /// advice.
    fn instead(&self, key: &ObjectKey, part: Option<&Part>, old: Option<Held<'_>>) -> Vec<Change> {
        let change = |key: &ObjectKey, kind| Change {
            kind,
            object: Subject::Object(key.clone()),
            destructive: None,
            depends_on: Vec::new(),
            together: Vec::new(),
        };
        let alter = |op| change(key, ChangeKind::Alter(vec![op]));
        let mut out = Vec::new();
        let new = in_place(&self.right, key);
        match part {
            None => {
                if let Some(new) = new {
                    out.push(alter(AlterOp::DetachPartition));
                    out.push(alter(AlterOp::ReleaseSequence));
                    out.push(change(new, ChangeKind::Create));
                }
                out.push(change(key, ChangeKind::Drop));
            }
            Some(part) => {
                out.push(alter(AlterOp::DetachPartition));
                let new = new.zip(parts_in(&self.right, &key.schema, &key.name));
                if let (Some(old), Some((place, new))) = (old, new) {
                    for d in Held::all(new).filter(|d| old.is(*d)) {
                        for op in [AlterOp::AddConstraint, AlterOp::AddIndex] {
                            let op = ChangeKind::Alter(vec![op(d.name().to_owned())]);
                            out.push(change(place, op));
                        }
                    }
                }
                out.push(alter(match part {
                    Part::Column(n) => AlterOp::DropColumn(n.clone()),
                    Part::Constraint(n) => AlterOp::DropConstraint(n.clone()),
                    Part::Index(n) => AlterOp::DropIndex(n.clone()),
                }));
            }
        }
        out
    }
}

/// The left side after `ticked`, with what went along gone.
#[cfg(test)]
pub(crate) fn left_by(
    ticked: &[Change],
    left: Side<'_>,
    right: Side<'_>,
    script: Option<&Written>,
) -> DatabaseModel {
    let world = World::after(ticked, left, right, &DdlOptions::default(), script);
    let mut out = DatabaseModel {
        name: left.model.name.clone(),
        schemas: Vec::new(),
        shared: Vec::new(),
    };
    for (key, o) in world.objects {
        let at = out.schemas.iter().position(|s| s.name == key.schema);
        let at = at.unwrap_or_else(|| {
            let new = saveslot_model::SchemaModel::new(&key.schema, saveslot_model::Level::Sources);
            out.schemas.push(new);
            out.schemas.len() - 1
        });
        out.schemas[at].objects.push(o.into_owned());
    }
    out
}

#[cfg(test)]
mod tests;
