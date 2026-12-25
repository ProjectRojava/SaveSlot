//! What is replaced is a drop and a create, two changes of the plan. One without the other would
//! lose what exists on both sides, so they are ticked and unticked together.

use std::collections::{BTreeMap, BTreeSet};

use saveslot_model::{Constraint, ConstraintKind, Index, ObjectKey, ObjectKind, TableBody};

use super::{
    AlterOp, ChangeKind, Plan, Side, Subject, constraint_shape, generated_name, index_shape, table,
};

/// `(drop, create)` of everything the plan replaces. One change can be in several: a key can give
/// its name to an index and its place to another key.
pub(super) fn halves(plan: &Plan, left: Side<'_>, right: Side<'_>) -> BTreeSet<(usize, usize)> {
    let mut out = BTreeSet::new();
    let mut dropped: BTreeMap<Place<'_>, Vec<usize>> = BTreeMap::new();
    let mut created: BTreeMap<Place<'_>, Vec<usize>> = BTreeMap::new();
    // By name: a table that is dropped and made again as another kind has its foreign keys in
    // both changes.
    let mut tables: BTreeMap<(&str, &str), Ops<'_>> = BTreeMap::new();
    for (i, p) in plan.changes.iter().enumerate() {
        let Subject::Object(key) = &p.change.object else {
            continue;
        };
        match &p.change.kind {
            ChangeKind::Drop => dropped.entry(Place::of(key)).or_default().push(i),
            ChangeKind::Create => created.entry(Place::of(key)).or_default().push(i),
            ChangeKind::Alter(ops) => {
                let entry = tables.entry((&key.schema, &key.name)).or_default();
                ops.iter().for_each(|op| entry.add(i, op));
            }
        }
    }
    for (place, drops) in &dropped {
        for &drop in drops {
            out.extend(created.get(place).into_iter().flatten().map(|&c| (drop, c)));
        }
    }
    let mysql = left.engine.is_mysql_family();
    for ((schema, name), ops) in &tables {
        if let (Some(a), Some(b)) = (
            table(left.model, schema, name),
            table(right.model, schema, name),
        ) {
            out.append(&mut ops.halves(a, b, mysql));
            // The foreign keys of a table that is made again go when it does, not before, and one
            // that has a name from before comes back with it.
            let place = Place::Relation(schema, name);
            if let (Some(gone), Some(new)) = (dropped.get(&place), created.get(&place)) {
                let drops = ops.drop_constraint.values();
                out.extend(drops.flat_map(|&drop| new.iter().map(move |&new| (drop, new))));
                let had = |n: &str| find(a, n).is_some() || a.indexes.iter().any(|i| i.name == n);
                let named = ops.add_constraint.iter().filter(|(n, _)| had(n));
                out.extend(named.flat_map(|(_, &add)| gone.iter().map(move |&gone| (gone, add))));
            }
        }
        out.extend(ops.detach.zip(ops.attach));
        out.extend(ops.release.zip(ops.sequence));
    }
    out
}

/// Where only one object can be: a table can be replaced by a view, and a type by a domain.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Place<'a> {
    Relation(&'a str, &'a str),
    Type(&'a str, &'a str),
    Other(&'a ObjectKey),
}

impl<'a> Place<'a> {
    fn of(key: &'a ObjectKey) -> Self {
        match key.kind {
            kind if kind.is_relation() => Self::Relation(&key.schema, &key.name),
            ObjectKind::Type | ObjectKind::Domain => Self::Type(&key.schema, &key.name),
            _ => Self::Other(key),
        }
    }
}

/// What a constraint or index is for, whatever it is called.
#[derive(PartialEq)]
enum Content {
    /// Columns whose values are unique together: a key, a unique constraint or a unique index.
    Unique(BTreeSet<String>),
    Foreign(Vec<String>, (String, String, Vec<String>)),
    /// The text of a check or an exclusion.
    Text(ConstraintKind, String),
    /// Keys, predicate, unique.
    Index(Vec<String>, Option<String>, bool),
}

impl Content {
    fn of_constraint(c: &Constraint, mysql: bool) -> Self {
        let (kind, columns, foreign, .., text) = constraint_shape(c, mysql);
        match (kind, foreign) {
            (_, Some((schema, table, on, ..))) => Self::Foreign(columns, (schema, table, on)),
            (ConstraintKind::PrimaryKey | ConstraintKind::Unique, _) => {
                Self::Unique(columns.into_iter().collect())
            }
            _ => Self::Text(kind, text),
        }
    }

    fn of_index(t: &TableBody, i: &Index, mysql: bool) -> Self {
        let (keys, _, unique, _, predicate, ..) = index_shape(i, mysql);
        let is_column = |expr: &String| t.columns.iter().any(|c| c.name == *expr);
        if unique && predicate.is_none() && i.keys.iter().all(|k| is_column(&k.expr)) {
            return Self::Unique(i.keys.iter().map(|k| k.expr.clone()).collect());
        }
        Self::Index(keys.into_iter().map(|k| k.0).collect(), predicate, unique)
    }
}

/// The constraints and indexes of one table that go and come.
#[derive(Default)]
struct Ops<'a> {
    drop_constraint: BTreeMap<&'a str, usize>,
    add_constraint: BTreeMap<&'a str, usize>,
    drop_index: BTreeMap<&'a str, usize>,
    add_index: BTreeMap<&'a str, usize>,
    detach: Option<usize>,
    attach: Option<usize>,
    /// Of a sequence: taken from its column, and given its options and owner.
    release: Option<usize>,
    sequence: Option<usize>,
}

impl<'a> Ops<'a> {
    fn add(&mut self, at: usize, op: &'a AlterOp) {
        let (list, name) = match op {
            AlterOp::DropConstraint(n) => (&mut self.drop_constraint, n),
            AlterOp::AddConstraint(n) => (&mut self.add_constraint, n),
            AlterOp::DropIndex(n) => (&mut self.drop_index, n),
            AlterOp::AddIndex(n) => (&mut self.add_index, n),
            AlterOp::DetachPartition => {
                self.detach = Some(at);
                return;
            }
            AlterOp::AttachPartition => {
                self.attach = Some(at);
                return;
            }
            AlterOp::ReleaseSequence => {
                self.release = Some(at);
                return;
            }
            AlterOp::SequenceOptions => {
                self.sequence = Some(at);
                return;
            }
            _ => return,
        };
        list.insert(name, at);
    }

    fn halves(&self, a: &TableBody, b: &TableBody, mysql: bool) -> BTreeSet<(usize, usize)> {
        let mut out = BTreeSet::new();
        // Attaching a partition gives it what its new parent has.
        if let Some(attach) = self.attach {
            for (name, &drop) in self.drop_constraint.iter().chain(&self.drop_index) {
                if b.inherited.iter().any(|n| n == name) {
                    out.insert((drop, attach));
                }
            }
        }
        for (name, &drop) in &self.drop_index {
            // Also a foreign key's: MySQL makes an index for it, with its name.
            for list in [&self.add_index, &self.add_constraint] {
                out.extend(list.get(name).map(|&add| (drop, add)));
            }
        }
        // Those whose name says nothing, until it is known what they turned into.
        let mut gone: Vec<(usize, &Constraint)> = Vec::new();
        let mut new: Vec<(usize, &Constraint)> = Vec::new();
        for (name, &drop) in &self.drop_constraint {
            let Some(c) = find(a, name) else { continue };
            // CockroachDB and MySQL add a unique constraint as its index.
            if is_key(c) || find(b, name).is_some() {
                out.extend(self.add_index.get(name).map(|&add| (drop, add)));
            }
            if c.kind != ConstraintKind::PrimaryKey {
                match self.add_constraint.get(name) {
                    Some(&add) if !generated_name(name) => {
                        out.insert((drop, add));
                    }
                    _ => gone.push((drop, c)),
                }
            } else {
                // A table has one, whatever it is called.
                for (name, &add) in &self.add_constraint {
                    let key = find(b, name).is_some_and(|d| d.kind == c.kind);
                    if key || (*name == c.name && !generated_name(name)) {
                        out.insert((drop, add));
                    }
                }
            }
        }
        for (name, &add) in &self.add_constraint {
            if let Some(c) = find(b, name)
                && c.kind != ConstraintKind::PrimaryKey
                && !out.iter().any(|(_, taken)| *taken == add)
            {
                new.push((add, c));
            }
        }
        self.same_content(a, b, mysql, &mut out);
        gone.retain(|(drop, _)| !out.iter().any(|(taken, _)| taken == drop));
        new.retain(|(add, _)| !out.iter().any(|(_, taken)| taken == add));
        // By what they are on, by the number in the name, and then, for checks, any: which one
        // became which cannot be told, and none may be lost.
        let rules: [fn(&Constraint, &Constraint) -> bool; 3] = [
            |c, d| c.kind == d.kind && !c.columns.is_empty() && c.columns == d.columns,
            |c, d| c.name == d.name,
            |c, d| c.kind == ConstraintKind::Check && d.kind == c.kind,
        ];
        for same in rules {
            gone.retain(|&(drop, c)| {
                let found = new.iter().position(|(_, d)| {
                    (generated_name(&c.name) || generated_name(&d.name)) && same(c, d)
                });
                if let Some(at) = found {
                    out.insert((drop, new.remove(at).0));
                }
                found.is_none()
            });
        }
        out
    }

    /// Those that have another name now. Rather one that nothing turned into yet, but two that did
    /// the same can both have become one.
    fn same_content(
        &self,
        a: &TableBody,
        b: &TableBody,
        mysql: bool,
        out: &mut BTreeSet<(usize, usize)>,
    ) {
        type List<'a> = BTreeMap<&'a str, usize>;
        let contents = |t: &TableBody, constraints: &List<'_>, indexes: &List<'_>| {
            let constraints = constraints.iter().filter_map(|(name, &at)| {
                Some((at, Content::of_constraint(find(t, name)?, mysql)))
            });
            let indexes = indexes.iter().filter_map(|(name, &at)| {
                let i = t.indexes.iter().find(|i| i.name == *name)?;
                Some((at, Content::of_index(t, i, mysql)))
            });
            constraints.chain(indexes).collect::<Vec<_>>()
        };
        let new = contents(b, &self.add_constraint, &self.add_index);
        for (drop, content) in contents(a, &self.drop_constraint, &self.drop_index) {
            if out.iter().any(|(found, _)| *found == drop) {
                continue;
            }
            let same = new
                .iter()
                .filter(|(_, d)| *d == content)
                .map(|(add, _)| *add);
            let taken = |add: &usize| out.iter().any(|(_, taken)| taken == add);
            if let Some(add) = same.min_by_key(taken) {
                out.insert((drop, add));
            }
        }
    }
}

fn find<'a>(t: &'a TableBody, name: &str) -> Option<&'a Constraint> {
    t.constraints.iter().find(|c| c.name == name)
}

/// A key or unique constraint, which has an index of its name.
fn is_key(c: &Constraint) -> bool {
    matches!(c.kind, ConstraintKind::PrimaryKey | ConstraintKind::Unique)
}
