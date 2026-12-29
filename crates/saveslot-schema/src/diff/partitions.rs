//! What a partition has from its parent. PostgreSQL puts each row trigger of a partitioned table
//! on its partitions, lists it there like one of their own (from version 15 on), and takes it back
//! when a partition is detached.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use saveslot_core::EngineKind;
use saveslot_model::{Body, DatabaseModel, Object, ObjectKey, ObjectKind};

use super::{AlterOp, Change, ChangeKind, Compare, Phase, Plan, Side, Subject, table};

type Name = (String, String);
type Pairs = BTreeSet<(usize, usize)>;

fn parent(model: &DatabaseModel, (schema, name): &Name) -> Option<Name> {
    let partition = table(model, schema, name)?.partition.as_ref()?;
    partition.parent.clone()
}

/// The names of the triggers on `table` that fire for each row.
pub(super) fn row_triggers(model: &DatabaseModel, (schema, name): &Name) -> BTreeSet<String> {
    let for_each_row = |o: &&Object| match &o.body {
        Body::Trigger(t) if t.table.1 == *name => t.definition.as_deref().is_none_or(|text| {
            let words: Vec<String> = text.split_whitespace().map(str::to_uppercase).collect();
            { words.windows(2) }.any(|w| w[1] == "ROW" && (w[0] == "EACH" || w[0] == "FOR"))
        }),
        _ => false,
    };
    let objects = model.schema(schema).into_iter().flat_map(|s| &s.objects);
    let triggers = objects.filter(for_each_row);
    triggers.map(|o| o.meta.name.clone()).collect()
}

/// The partitions of `of`, and theirs.
fn below(model: &DatabaseModel, of: &Name) -> Vec<Name> {
    let mut out = vec![of.clone()];
    let mut at = 0;
    while let Some(of) = out.get(at).cloned() {
        for schema in &model.schemas {
            let partitions = schema.objects.iter().filter(|o| match &o.body {
                Body::Table(t) => {
                    let partition = t.partition.as_ref();
                    partition.and_then(|p| p.parent.as_ref()) == Some(&of)
                }
                _ => false,
            });
            let names = partitions.map(|o| (schema.name.clone(), o.meta.name.clone()));
            let new: Vec<Name> = names.filter(|name| !out.contains(name)).collect();
            out.extend(new);
        }
        at += 1;
    }
    out.remove(0);
    out
}

fn trigger(table: &Name, name: &str) -> ObjectKey {
    ObjectKey {
        kind: ObjectKind::Trigger,
        schema: table.0.clone(),
        name: name.to_owned(),
        qualifier: table.1.clone(),
    }
}

/// The triggers in `changes` that are dropped with something else: a table had them from its
/// parent, and is detached from that or the parent's is dropped. They cannot be dropped by
/// themselves before, and are gone after.
pub(crate) fn dropped_along(changes: &[Change], left: &DatabaseModel) -> HashSet<ObjectKey> {
    let objects = |is: &dyn Fn(&ChangeKind) -> bool| -> HashSet<&ObjectKey> {
        let changes = changes.iter().filter(|c| is(&c.kind));
        changes
            .filter_map(|c| match &c.object {
                Subject::Object(key) => Some(key),
                Subject::Schema(_) => None,
            })
            .collect()
    };
    let detached = objects(
        &|kind| matches!(kind, ChangeKind::Alter(ops) if ops.contains(&AlterOp::DetachPartition)),
    );
    let mut dropped = objects(&|kind| *kind == ChangeKind::Drop);
    dropped.retain(|key| key.kind == ObjectKind::Trigger);
    let is_detached =
        |on: &Name| { detached.iter() }.any(|k| (&k.schema, &k.name) == (&on.0, &on.1));
    let along = |key: &&&ObjectKey| {
        let mut on = (key.schema.clone(), key.qualifier.clone());
        while let Some(from) = parent(left, &on) {
            if !row_triggers(left, &from).contains(&key.name) {
                return false;
            }
            if is_detached(&on) || dropped.contains(&trigger(&from, &key.name)) {
                return true;
            }
            on = from;
        }
        false
    };
    dropped
        .iter()
        .filter(along)
        .map(|key| (*key).clone())
        .collect()
}

/// Where a table leaves its parent, joins one, or both.
#[derive(Default)]
struct Move {
    detach: Option<usize>,
    attach: Option<usize>,
}

fn moves(plan: &Plan) -> BTreeMap<Name, Move> {
    let mut out: BTreeMap<Name, Move> = BTreeMap::new();
    for (i, p) in plan.changes.iter().enumerate() {
        let (Subject::Object(key), ChangeKind::Alter(ops)) = (&p.change.object, &p.change.kind)
        else {
            continue;
        };
        let name = || (key.schema.clone(), key.name.clone());
        if ops.contains(&AlterOp::DetachPartition) {
            out.entry(name()).or_default().detach = Some(i);
        }
        if ops.contains(&AlterOp::AttachPartition) {
            out.entry(name()).or_default().attach = Some(i);
        }
    }
    out
}

impl Compare<'_> {
    /// The triggers of partitions. One that a table has from its old parent goes with the detach,
    /// and is made again if it is there on the right. One that its new parent has is not made on
    /// the table as well. When a parent loses its trigger, a table that stays gets it by itself if
    /// it has it so on the right.
    pub(super) fn partition_triggers(&mut self) {
        if self.left.engine != EngineKind::Postgres {
            return;
        }
        let (left, right) = (self.left.model, self.right.model);
        for (_, y, name) in kept_from_parents(&self.plan, left, right) {
            self.keeps_trigger(&y, &name);
        }
        for (x, moved) in moves(&self.plan) {
            let of = |model, is: Option<usize>| {
                let from = is.and_then(|_| parent(model, &x));
                from.map(|p| row_triggers(model, &p)).unwrap_or_default()
            };
            let (taken, given) = (of(left, moved.detach), of(right, moved.attach));
            let (had, wanted) = (row_triggers(left, &x), row_triggers(right, &x));
            for name in &taken - &given {
                if wanted.contains(&name) {
                    // Older servers do not list it on the partition: then it is only made.
                    if had.contains(&name) {
                        self.keeps_trigger(&x, &name);
                    }
                } else if !had.contains(&name) {
                    // Looked up again: the plan has changed since.
                    let detach = moves(&self.plan).remove(&x).and_then(|moved| moved.detach);
                    if let Some(p) = detach.and_then(|i| self.plan.changes.get_mut(i)) {
                        let why = format!("{} no longer has trigger {name} of its parent", x.1);
                        p.change.destructive.get_or_insert(why);
                    }
                }
            }
            for name in &given {
                let key = trigger(&x, name);
                if taken.contains(name) {
                    self.leave_out(&key, &[ChangeKind::Drop, ChangeKind::Create]);
                } else {
                    // Attaching is refused while it has one of that name.
                    if had.contains(name) && !self.has(&key, &ChangeKind::Drop) {
                        self.recreate_code(&key);
                    }
                    self.leave_out(&key, &[ChangeKind::Create]);
                }
            }
        }
    }

    /// `y` keeps the trigger `name`, which it had from what is above it, as its own: it is made on
    /// it again, and with that on its partitions.
    fn keeps_trigger(&mut self, y: &Name, name: &str) {
        let key = trigger(y, name);
        let made = [ChangeKind::Drop, ChangeKind::Create];
        if !made.iter().any(|kind| self.has(&key, kind)) {
            self.recreate_code(&key);
            self.unchanged.insert(key);
        }
        for z in below(self.left.model, y) {
            if parent(self.left.model, &z) == parent(self.right.model, &z) {
                self.leave_out(&trigger(&z, name), &made);
            }
        }
    }

    fn has(&self, key: &ObjectKey, kind: &ChangeKind) -> bool {
        at(&self.plan, key, kind).is_some()
    }

    fn leave_out(&mut self, key: &ObjectKey, kinds: &[ChangeKind]) {
        self.plan.changes.retain(|p| {
            let is = matches!(&p.change.object, Subject::Object(k) if k == key);
            !(is && kinds.contains(&p.change.kind))
        });
    }
}

/// The triggers that partitioned tables lose and a partition that stays has by itself on the
/// right: the change that drops it, the partition and the name.
fn kept_from_parents(
    plan: &Plan,
    left: &DatabaseModel,
    right: &DatabaseModel,
) -> Vec<(usize, Name, String)> {
    let mut out = Vec::new();
    for (i, p) in plan.changes.iter().enumerate() {
        let Subject::Object(key) = &p.change.object else {
            continue;
        };
        if key.kind != ObjectKind::Trigger || p.change.kind != ChangeKind::Drop {
            continue;
        }
        let from = (key.schema.clone(), key.qualifier.clone());
        let is_there = |model, table: &Name| row_triggers(model, table).contains(&key.name);
        if !is_there(left, &from) || is_there(right, &from) {
            continue;
        }
        for y in below(left, &from) {
            let of = |model| parent(model, &y).is_some_and(|p| p == from);
            let stays = of(left) && of(right);
            if stays && is_there(left, &y) && is_there(right, &y) {
                out.push((i, y, key.name.clone()));
            }
        }
    }
    out
}

fn at(plan: &Plan, key: &ObjectKey, kind: &ChangeKind) -> Option<usize> {
    plan.changes.iter().position(|p| {
        p.change.kind == *kind && matches!(&p.change.object, Subject::Object(k) if k == key)
    })
}

/// What a move needs beside it, and what it is one with: `edges` are `(before, after)`, `halves`
/// are ticked together.
pub(super) fn ties(
    plan: &Plan,
    left: Side<'_>,
    right: Side<'_>,
    edges: &mut Pairs,
    halves: &mut Pairs,
) {
    let (left, right) = (left.model, right.model);
    let row = |table: &Name, name: &str, kind: ChangeKind| at(plan, &trigger(table, name), &kind);
    for (gone, y, name) in kept_from_parents(plan, left, right) {
        for kind in [ChangeKind::Drop, ChangeKind::Create] {
            let change = row(&y, &name, kind).filter(|i| *i != gone);
            edges.extend(change.map(|i| (gone, i)));
            halves.extend(change.map(|i| (gone, i)));
        }
    }
    for (x, moved) in moves(plan) {
        let new = moved.attach.and_then(|_| parent(right, &x));
        let given = new.as_ref().map(|p| row_triggers(right, p));
        let given = given.unwrap_or_default();
        // The new parent has to have it before the old one's is let go.
        for name in &given & &row_triggers(left, &x) {
            let made = new.as_ref().and_then(|p| row(p, &name, ChangeKind::Create));
            halves.extend(moved.attach.zip(made));
            if let (Some(own), Some(attach)) = (row(&x, &name, ChangeKind::Drop), moved.attach) {
                edges.insert((own, attach));
                halves.insert((own, attach));
            }
        }
        let Some(detach) = moved.detach else { continue };
        if let Some(from) = parent(left, &x) {
            for name in row_triggers(left, &from) {
                if given.contains(&name) {
                    continue;
                }
                for table in std::iter::once(x.clone()).chain(below(left, &x)) {
                    for kind in [ChangeKind::Drop, ChangeKind::Create] {
                        let change = row(&table, &name, kind);
                        edges.extend(change.map(|i| (detach, i)));
                        halves.extend(change.map(|i| (detach, i)));
                    }
                }
            }
        }
        // It cannot lose by itself what its parent gives it.
        let Some(t) = table(left, &x.0, &x.1) else {
            continue;
        };
        for (i, p) in plan.changes.iter().enumerate() {
            let (Subject::Object(key), ChangeKind::Alter(ops)) = (&p.change.object, &p.change.kind)
            else {
                continue;
            };
            let from_parent = |op: &AlterOp| {
                matches!(op, AlterOp::DropConstraint(n) | AlterOp::DropIndex(n)
                    if t.inherited.contains(n))
            };
            if (&key.schema, &key.name) == (&x.0, &x.1) && ops.iter().any(from_parent) {
                edges.insert((detach, i));
            }
        }
    }
    // A check of the parent has to be on a table before it can be attached.
    for (x, moved) in moves(plan) {
        let (Some(attach), Some(t)) = (moved.attach, table(right, &x.0, &x.1)) else {
            continue;
        };
        for (i, p) in plan.changes.iter().enumerate() {
            let (Subject::Object(key), ChangeKind::Alter(ops)) = (&p.change.object, &p.change.kind)
            else {
                continue;
            };
            let given =
                |op: &AlterOp| matches!(op, AlterOp::AddConstraint(n) if t.inherited.contains(n));
            if (&key.schema, &key.name) == (&x.0, &x.1)
                && p.phase == Phase::AddConstraint
                && ops.iter().any(given)
            {
                edges.insert((i, attach));
            }
        }
    }
}
