//! What is replaced is a drop and a create, two changes of the plan. One without the other would
//! lose what exists on both sides, so they are ticked and unticked together.

use std::collections::{BTreeMap, BTreeSet};

use saveslot_model::{Constraint, ConstraintKind, ObjectKey, ObjectKind, TableBody};

use super::{AlterOp, ChangeKind, Plan, Side, Subject, generated_name, table};

/// `(drop, create)` of everything the plan replaces. One change can be in several: a key can give
/// its name to an index and its place to another key.
pub(super) fn halves(plan: &Plan, left: Side<'_>, right: Side<'_>) -> BTreeSet<(usize, usize)> {
    let mut out = BTreeSet::new();
    let mut dropped: BTreeMap<Place<'_>, Vec<usize>> = BTreeMap::new();
    let mut created: BTreeMap<Place<'_>, Vec<usize>> = BTreeMap::new();
    let mut tables: BTreeMap<&ObjectKey, Ops<'_>> = BTreeMap::new();
    for (i, p) in plan.changes.iter().enumerate() {
        let Subject::Object(key) = &p.change.object else {
            continue;
        };
        match &p.change.kind {
            ChangeKind::Drop => dropped.entry(Place::of(key)).or_default().push(i),
            ChangeKind::Create => created.entry(Place::of(key)).or_default().push(i),
            ChangeKind::Alter(ops) => {
                let entry = tables.entry(key).or_default();
                ops.iter().for_each(|op| entry.add(i, op));
            }
        }
    }
    for (place, drops) in &dropped {
        for &drop in drops {
            out.extend(created.get(place).into_iter().flatten().map(|&c| (drop, c)));
        }
    }
    for (key, ops) in &tables {
        if let (Some(a), Some(b)) = (
            table(left.model, &key.schema, &key.name),
            table(right.model, &key.schema, &key.name),
        ) {
            out.append(&mut ops.halves(a, b));
        }
        out.extend(ops.detach.zip(ops.attach));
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

/// The constraints and indexes of one table that go and come.
#[derive(Default)]
struct Ops<'a> {
    drop_constraint: BTreeMap<&'a str, usize>,
    add_constraint: BTreeMap<&'a str, usize>,
    drop_index: BTreeMap<&'a str, usize>,
    add_index: BTreeMap<&'a str, usize>,
    detach: Option<usize>,
    attach: Option<usize>,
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
            _ => return,
        };
        list.insert(name, at);
    }

    fn halves(&self, a: &TableBody, b: &TableBody) -> BTreeSet<(usize, usize)> {
        let mut out = BTreeSet::new();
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
}

fn find<'a>(t: &'a TableBody, name: &str) -> Option<&'a Constraint> {
    t.constraints.iter().find(|c| c.name == name)
}

/// A key or unique constraint, which has an index of its name.
fn is_key(c: &Constraint) -> bool {
    matches!(c.kind, ConstraintKind::PrimaryKey | ConstraintKind::Unique)
}
