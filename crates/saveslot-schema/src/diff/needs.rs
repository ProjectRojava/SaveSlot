//! What a change to a table needs beside it, so that ticking it ticks what it cannot be made
//! without: a column that is read is there, and nothing reads a column that goes.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use saveslot_core::EngineKind;
use saveslot_core::sql::tokenize;
use saveslot_model::{
    Body, Column, Constraint, ConstraintKind, DatabaseModel, Index, ModelIndex, ObjectKey,
    ObjectKind, TableBody, bare_word, mentioned, mentions,
};

use crate::applied::strict_type;

use super::{
    AlterOp, ChangeKind, ColumnChange, Plan, Side, Subject, below, code, generated_name, is_table,
    is_view, table,
};

type Name = (String, String);
type Edges = BTreeSet<(usize, usize)>;

/// Where the changes to one table are in the plan, by the name they are about.
#[derive(Default)]
struct Ops<'a> {
    add_column: BTreeMap<&'a str, usize>,
    drop_column: BTreeMap<&'a str, usize>,
    alter_column: BTreeMap<&'a str, (usize, &'a [ColumnChange])>,
    add_constraint: BTreeMap<&'a str, usize>,
    drop_constraint: BTreeMap<&'a str, usize>,
    add_index: BTreeMap<&'a str, usize>,
    drop_index: BTreeMap<&'a str, usize>,
    options: Option<usize>,
}

/// A view, or a trigger, rule or policy, that is dropped (as it was) or created (as it will be).
struct Reader<'a> {
    at: usize,
    key: &'a ObjectKey,
    /// The names in its text, see [`mentioned`].
    names: HashSet<String>,
    columns: Columns,
    /// The relation it is on.
    on: Option<&'a str>,
}

impl Reader<'_> {
    fn reads(&self, relation: &Name, column: &str) -> bool {
        let names = |name: &str| self.names.contains(&name.to_ascii_lowercase());
        let near = self.key.schema == relation.0 || names(&relation.0);
        near && (self.on == Some(&relation.1) || names(&relation.1))
            && self.columns.may_be_of(&relation.1, column, self.on)
    }
}

/// Where a text takes its columns from, as far as it says so. All in ASCII lower case.
#[derive(Default)]
struct Columns {
    /// Every name in the text, with what stands before its dot.
    named: HashMap<String, Vec<Option<String>>>,
    /// The relations a name or alias stands for.
    stands_for: HashMap<String, HashSet<String>>,
    /// Names of subqueries, whose columns can be anyone's.
    subqueries: HashSet<String>,
    /// Nothing it says about its columns can be relied on.
    unclear: bool,
}

impl Columns {
    /// `relations` are the names of all there are, on either side.
    fn of(text: &str, relations: &HashSet<String>) -> Self {
        let tokens: Vec<String> = tokenize(text)
            .iter()
            .filter(|t| !t.kind.is_trivia())
            .map(|t| bare_word(&text[t.range.clone()]).unwrap_or("''"))
            .map(str::to_ascii_lowercase)
            .collect();
        let mut out = Self::default();
        let at = |i: usize| tokens.get(i).map_or("", String::as_str);
        // The name after `[AS]`.
        let alias = |i: usize| at(if at(i) == "as" { i + 1 } else { i }).to_owned();
        for (i, token) in tokens.iter().enumerate() {
            let owner = (i > 1 && at(i - 1) == ".").then(|| at(i - 2).to_owned());
            out.named.entry(token.clone()).or_default().push(owner);
            if relations.contains(token) {
                for name in [token.clone(), alias(i + 1)] {
                    let relations = out.stands_for.entry(name).or_default();
                    relations.insert(token.clone());
                }
            }
            if token == ")" {
                out.subqueries.insert(alias(i + 1));
            }
            // A common table expression can have the name of a relation.
            out.unclear |= token == "with";
        }
        out
    }

    /// Whether the text can read `column` of `relation`: when it does not say whose column it
    /// is, it can. `on` is the table of a trigger.
    fn may_be_of(&self, relation: &str, column: &str, on: Option<&str>) -> bool {
        let relation = relation.to_ascii_lowercase();
        let named = self.named.get(&column.to_ascii_lowercase());
        named.into_iter().flatten().any(|owner| {
            let Some(owner) = owner else { return true };
            if self.unclear || self.subqueries.contains(owner) {
                return true;
            }
            match (self.stands_for.get(owner), on) {
                (Some(relations), _) => relations.contains(&relation),
                (None, Some(on)) if owner == "new" || owner == "old" => {
                    on.eq_ignore_ascii_case(&relation)
                }
                (None, _) => true,
            }
        })
    }
}

fn constraint_reads(c: &Constraint, column: &str) -> bool {
    let text = match (&c.check_expr, c.kind) {
        (Some(e), _) => Some(e),
        (None, ConstraintKind::Check | ConstraintKind::Exclusion) => Some(&c.definition),
        _ => None,
    };
    c.columns.iter().any(|n| n == column) || text.is_some_and(|t| mentions(t, column))
}

pub(crate) fn index_reads(i: &Index, column: &str) -> bool {
    i.keys
        .iter()
        .any(|k| k.expr == column || mentions(&k.expr, column))
        || i.include.iter().any(|n| n == column)
        || i.predicate.as_deref().is_some_and(|p| mentions(p, column))
}

fn generated_reads(c: &Column, column: &str) -> bool {
    c.generated
        .as_ref()
        .is_some_and(|g| mentions(&g.expr, column))
}

fn primary_key(t: &TableBody) -> Option<&Constraint> {
    t.constraints
        .iter()
        .find(|c| c.kind == ConstraintKind::PrimaryKey)
}

/// The types, sequences and routines the plan creates, or those it drops, by name.
#[derive(Default)]
struct Things<'a> {
    types: HashMap<&'a str, Vec<(&'a str, usize)>>,
    sequences: HashMap<&'a str, Vec<(&'a str, usize)>>,
    /// In lower case, as in [`mentioned`].
    routines: HashMap<String, Vec<usize>>,
}

impl<'a> Things<'a> {
    fn of(plan: &'a Plan, kind: &ChangeKind) -> Self {
        let mut out = Self::default();
        for (i, p) in plan.changes.iter().enumerate() {
            let Subject::Object(k) = &p.change.object else {
                continue;
            };
            if p.change.kind != *kind {
                continue;
            }
            let named = match k.kind {
                ObjectKind::Type | ObjectKind::Domain => &mut out.types,
                ObjectKind::Sequence => &mut out.sequences,
                kind if code::is_routine(kind) => {
                    let name = k.name.to_ascii_lowercase();
                    out.routines.entry(name).or_default().push(i);
                    continue;
                }
                _ => continue,
            };
            named.entry(&k.name).or_default().push((&k.schema, i));
        }
        out
    }

    /// The type of a column, and the sequence its default takes numbers from.
    fn used_by(&self, c: &Column) -> impl Iterator<Item = usize> {
        let sequence = c
            .default
            .as_deref()
            .filter(|d| d.contains("nextval"))
            .and_then(|d| d.split('\'').nth(1));
        let of_type = Self::named(&self.types, &c.type_name);
        of_type.chain(Self::named(&self.sequences, sequence.unwrap_or_default()))
    }

    /// `written` may name its schema; without one it came from the search path.
    fn named(
        things: &HashMap<&'a str, Vec<(&'a str, usize)>>,
        written: &str,
    ) -> impl Iterator<Item = usize> {
        let bare = written.trim_end_matches("[]").replace('"', "");
        let found = things.get(bare.rsplit('.').next().unwrap_or_default());
        found
            .into_iter()
            .flatten()
            .filter(move |(schema, _)| bare.split_once('.').is_none_or(|(s, _)| s == *schema))
            .map(|(_, i)| *i)
    }

    /// The routines a trigger or policy names.
    fn called_by(&self, r: &Reader<'_>) -> impl Iterator<Item = usize> {
        let names = r.on.is_some().then_some(&r.names).into_iter().flatten();
        names
            .filter_map(|n| self.routines.get(n))
            .flatten()
            .copied()
    }
}

/// Each side with its index.
pub(super) fn table_edges(
    plan: &Plan,
    (left, left_index): (Side<'_>, &ModelIndex),
    (right, right_index): (Side<'_>, &ModelIndex),
    out: &mut Edges,
) {
    let schemas_of = left.model.schemas.iter().chain(&right.model.schemas);
    let names_of_relations: HashSet<String> = schemas_of
        .flat_map(|s| &s.objects)
        .filter(|o| o.meta.kind.is_relation())
        .map(|o| o.meta.name.to_ascii_lowercase())
        .collect();
    let mut tables: BTreeMap<Name, Ops<'_>> = BTreeMap::new();
    let mut dropped: Vec<Reader<'_>> = Vec::new();
    let mut created: Vec<Reader<'_>> = Vec::new();
    let mut created_relations: BTreeMap<Name, usize> = BTreeMap::new();
    let mut dropped_relations: BTreeMap<Name, usize> = BTreeMap::new();
    let mut schemas: BTreeMap<(&str, bool), usize> = BTreeMap::new();
    for (i, p) in plan.changes.iter().enumerate() {
        let key = match &p.change.object {
            Subject::Object(key) => key,
            Subject::Schema(name) => {
                match p.change.kind {
                    ChangeKind::Create => schemas.insert((name, true), i),
                    ChangeKind::Drop => schemas.insert((name, false), i),
                    ChangeKind::Alter(_) => None,
                };
                continue;
            }
        };
        let name = (key.schema.clone(), key.name.clone());
        let (object, readers, relations) = match &p.change.kind {
            ChangeKind::Alter(ops) => {
                if left_index.by_key(left.model, key).is_none_or(is_table) {
                    let entry = tables.entry(name).or_default();
                    ops.iter().for_each(|op| entry.add(i, op));
                }
                continue;
            }
            ChangeKind::Drop => (
                left_index.by_key(left.model, key),
                &mut dropped,
                &mut dropped_relations,
            ),
            ChangeKind::Create => (
                right_index.by_key(right.model, key),
                &mut created,
                &mut created_relations,
            ),
        };
        if key.kind.is_relation() {
            relations.insert(name, i);
        }
        if let Some(o) = object
            && (is_view(o) || code::is_attached(key.kind))
            && let Some(text) = match &o.body {
                Body::View(v) => v.definition.as_deref(),
                _ => o.source(),
            }
        {
            readers.push(Reader {
                at: i,
                key,
                names: mentioned(text),
                columns: Columns::of(text, &names_of_relations),
                on: code::attached_to(o),
            });
        }
    }

    // A schema is there before what is made in it, and empty before it goes.
    for (i, p) in plan.changes.iter().enumerate() {
        let Subject::Object(key) = &p.change.object else {
            continue;
        };
        if p.change.kind == ChangeKind::Create
            && let Some(&s) = schemas.get(&(key.schema.as_str(), true))
        {
            out.insert((s, i));
        }
        if p.change.kind == ChangeKind::Drop
            && let Some(&s) = schemas.get(&(key.schema.as_str(), false))
        {
            out.insert((i, s));
        }
    }
    // What is on a relation comes after it, and goes before it.
    for r in &created {
        let on = r.on.map(|on| (r.key.schema.clone(), on.to_owned()));
        if let Some(&c) = on.and_then(|on| created_relations.get(&on)) {
            out.insert((c, r.at));
        }
    }
    for r in &dropped {
        let on = r.on.map(|on| (r.key.schema.clone(), on.to_owned()));
        if let Some(&d) = on.and_then(|on| dropped_relations.get(&on)) {
            out.insert((r.at, d));
        }
    }

    foreign_keys(&tables, &dropped_relations, left, right.model, out);
    owned_sequences(
        plan,
        &tables,
        (&dropped_relations, &created_relations),
        (left.model, left_index),
        (right.model, right_index),
        out,
    );
    let created_things = Things::of(plan, &ChangeKind::Create);
    let dropped_things = Things::of(plan, &ChangeKind::Drop);
    for r in &created {
        out.extend(created_things.called_by(r).map(|i| (i, r.at)));
    }
    for r in &dropped {
        out.extend(dropped_things.called_by(r).map(|i| (r.at, i)));
    }
    for (relation, &at) in &created_relations {
        let columns = table(right.model, &relation.0, &relation.1).map(|t| &t.columns);
        for c in columns.into_iter().flatten() {
            out.extend(created_things.used_by(c).map(|i| (i, at)));
        }
    }
    for (relation, &at) in &dropped_relations {
        let columns = table(left.model, &relation.0, &relation.1).map(|t| &t.columns);
        for c in columns.into_iter().flatten() {
            out.extend(dropped_things.used_by(c).map(|i| (at, i)));
        }
    }
    let server = matches!(left.engine, EngineKind::Postgres | EngineKind::Cockroach);
    for (name, ops) in &tables {
        let (Some(a), Some(b)) = (
            table(left.model, &name.0, &name.1),
            table(right.model, &name.0, &name.1),
        ) else {
            continue;
        };
        for c in &b.columns {
            for at in ops.makes(&c.name, &ops.add_column) {
                out.extend(created_things.used_by(c).map(|i| (i, at)));
            }
        }
        for c in &a.columns {
            for at in ops.makes(&c.name, &ops.drop_column) {
                out.extend(dropped_things.used_by(c).map(|i| (at, i)));
            }
        }
        ops.added_columns(b, out);
        ops.dropped_columns(a, out);
        ops.names(a, b, out);
        for (column, &add) in &ops.add_column {
            let readers = created.iter().filter(|r| r.reads(name, column));
            out.extend(readers.map(|r| (add, r.at)));
        }
        for (column, &gone) in &ops.drop_column {
            let readers = dropped.iter().filter(|r| r.reads(name, column));
            out.extend(readers.map(|r| (r.at, gone)));
        }
        // A column that is inherited cannot be dropped until the parent's is.
        if left.engine == EngineKind::Postgres {
            for heir in below::heirs(left.model, name) {
                let Some(its) = tables.get(heir) else {
                    continue;
                };
                for (column, &gone) in &ops.drop_column {
                    out.extend(its.drop_column.get(column).map(|&i| (gone, i)));
                }
            }
        }
        // PostgreSQL and CockroachDB refuse a new type while something reads the column.
        for (column, &(alter, changes)) in ops.alter_column.iter().filter(|_| server) {
            if changes.contains(&ColumnChange::Type) || changes.contains(&ColumnChange::Generated) {
                let readers = dropped.iter().filter(|r| r.reads(name, column));
                out.extend(readers.map(|r| (r.at, alter)));
            }
        }
        if left.engine == EngineKind::Sqlite {
            ops.sqlite(a, b, out);
        } else {
            ops.not_null_keys(a, b, out);
        }
    }
}

/// A foreign key goes before the key or table it points at, and comes after the columns it does.
fn foreign_keys(
    tables: &BTreeMap<Name, Ops<'_>>,
    dropped: &BTreeMap<Name, usize>,
    left: Side<'_>,
    right: &DatabaseModel,
    out: &mut Edges,
) {
    let typed = left.engine != EngineKind::Sqlite;
    let left = left.model;
    let foreign = |model, name: &Name, constraint: &str| {
        let t: &TableBody = table(model, &name.0, &name.1)?;
        let c = t.constraints.iter().find(|c| c.name == *constraint)?;
        c.foreign.clone()
    };
    for (name, ops) in tables {
        for (constraint, &gone) in &ops.drop_constraint {
            let Some(f) = foreign(left, name, constraint) else {
                continue;
            };
            let target = (f.schema.clone(), f.table.clone());
            // Its own table takes it along.
            for relation in [&target, name] {
                if let Some(&d) = dropped.get(relation) {
                    out.insert((gone, d));
                }
            }
            let (Some(key), Some(t)) = (tables.get(&target), table(left, &target.0, &target.1))
            else {
                continue;
            };
            let points_at = |columns: &mut dyn Iterator<Item = &String>| {
                let columns: BTreeSet<&String> = columns.collect();
                columns == f.columns.iter().collect()
            };
            for c in &t.constraints {
                let unique = matches!(c.kind, ConstraintKind::PrimaryKey | ConstraintKind::Unique);
                if unique
                    && let Some(&k) = key.drop_constraint.get(c.name.as_str())
                    && points_at(&mut c.columns.iter())
                {
                    out.insert((gone, k));
                }
            }
            for i in t.indexes.iter().filter(|i| i.unique) {
                if let Some(&k) = key.drop_index.get(i.name.as_str())
                    && points_at(&mut i.keys.iter().map(|k| &k.expr))
                {
                    out.insert((gone, k));
                }
            }
        }
        for (constraint, &new) in &ops.add_constraint {
            let Some(f) = foreign(right, name, constraint) else {
                continue;
            };
            // The columns it points at are there, and both ends have the type they will have,
            // which SQLite does not ask for.
            if let Some(target) = tables.get(&(f.schema.clone(), f.table.clone())) {
                let added = f.columns.iter();
                out.extend(added.filter_map(|c| Some((*target.add_column.get(c.as_str())?, new))));
                let retyped = f.columns.iter().filter(|_| typed);
                out.extend(retyped.filter_map(|c| Some((target.retyped(c)?, new))));
            }
            let own = table(right, &name.0, &name.1)
                .and_then(|t| t.constraints.iter().find(|c| c.name == *constraint));
            for c in own.into_iter().flat_map(|c| &c.columns).filter(|_| typed) {
                out.extend(ops.retyped(c).map(|alter| (alter, new)));
            }
        }
    }
}

/// A sequence is released before the column that owns it goes, and gets its new owner once that is
/// there.
fn owned_sequences(
    plan: &Plan,
    tables: &BTreeMap<Name, Ops<'_>>,
    (dropped, created): (&BTreeMap<Name, usize>, &BTreeMap<Name, usize>),
    left: (&DatabaseModel, &ModelIndex),
    right: (&DatabaseModel, &ModelIndex),
    out: &mut Edges,
) {
    let mut released: BTreeMap<&ObjectKey, usize> = BTreeMap::new();
    let mut owned: BTreeMap<&ObjectKey, usize> = BTreeMap::new();
    for (i, p) in plan.changes.iter().enumerate() {
        let (Subject::Object(key), ChangeKind::Alter(ops)) = (&p.change.object, &p.change.kind)
        else {
            continue;
        };
        for op in ops {
            match op {
                AlterOp::ReleaseSequence => released.insert(key, i),
                AlterOp::SequenceOptions => owned.insert(key, i),
                _ => None,
            };
        }
    }
    let owner = |(model, index): (&DatabaseModel, &ModelIndex), key: &ObjectKey| match &index
        .by_key(model, key)?
        .body
    {
        Body::Sequence(q) => q.owned_by.clone(),
        _ => None,
    };
    for (key, &release) in &released {
        if let Some((schema, table, column)) = owner(left, key) {
            let table = (schema, table);
            let of_column = tables.get(&table);
            let of_column = of_column.and_then(|ops| ops.drop_column.get(column.as_str()));
            let gone = dropped.get(&table).into_iter().chain(of_column);
            out.extend(gone.map(|&gone| (release, gone)));
        }
        out.extend(owned.get(key).map(|&options| (release, options)));
    }
    for (key, &options) in &owned {
        if let Some((schema, table, column)) = owner(right, key) {
            let table = (schema, table);
            let of_column = tables.get(&table);
            let of_column = of_column.and_then(|ops| ops.add_column.get(column.as_str()));
            let new = created.get(&table).into_iter().chain(of_column);
            out.extend(new.map(|&new| (new, options)));
        }
    }
}

impl<'a> Ops<'a> {
    fn add(&mut self, at: usize, op: &'a AlterOp) {
        match op {
            AlterOp::AddColumn(n) => {
                self.add_column.insert(n, at);
            }
            AlterOp::DropColumn(n) => {
                self.drop_column.insert(n, at);
            }
            AlterOp::AlterColumn { name, changes } => {
                self.alter_column.insert(name, (at, changes));
            }
            AlterOp::AddConstraint(n) => {
                self.add_constraint.insert(n, at);
            }
            AlterOp::DropConstraint(n) => {
                self.drop_constraint.insert(n, at);
            }
            AlterOp::AddIndex(n) => {
                self.add_index.insert(n, at);
            }
            AlterOp::DropIndex(n) => {
                self.drop_index.insert(n, at);
            }
            AlterOp::TableOptions => self.options = Some(at),
            _ => {}
        }
    }

    /// The change of the type of `column`.
    fn retyped(&self, column: &str) -> Option<usize> {
        let (at, changes) = self.alter_column.get(column)?;
        changes.contains(&ColumnChange::Type).then_some(*at)
    }

    /// The changes that give `column` its type and default, or take them: the one in `whole`,
    /// which adds or drops it, or the one that alters it.
    fn makes(&self, column: &str, whole: &BTreeMap<&str, usize>) -> impl Iterator<Item = usize> {
        let altered = self.alter_column.get(column).filter(|(_, changes)| {
            changes.contains(&ColumnChange::Type) || changes.contains(&ColumnChange::Default)
        });
        let whole = whole.get(column).copied();
        whole.into_iter().chain(altered.map(|(i, _)| *i))
    }

    /// What reads a new column comes after it.
    fn added_columns(&self, b: &TableBody, out: &mut Edges) {
        for (column, &add) in &self.add_column {
            for c in b.constraints.iter().filter(|c| constraint_reads(c, column)) {
                out.extend(self.add_constraint.get(c.name.as_str()).map(|&i| (add, i)));
            }
            for x in b.indexes.iter().filter(|i| index_reads(i, column)) {
                out.extend(self.add_index.get(x.name.as_str()).map(|&i| (add, i)));
            }
            for c in b.columns.iter().filter(|c| generated_reads(c, column)) {
                let name = c.name.as_str();
                let added = self.add_column.get(name).copied();
                let changed = self.alter_column.get(name).map(|(i, _)| *i);
                let readers = added.into_iter().chain(changed).filter(|&i| i != add);
                out.extend(readers.map(|i| (add, i)));
            }
        }
    }

    /// What reads a column that goes is changed or gone before it.
    fn dropped_columns(&self, a: &TableBody, out: &mut Edges) {
        for (column, &gone) in &self.drop_column {
            for c in a.constraints.iter().filter(|c| constraint_reads(c, column)) {
                out.extend(
                    self.drop_constraint
                        .get(c.name.as_str())
                        .map(|&i| (i, gone)),
                );
                // A unique index is listed as an index where it is a constraint too.
                out.extend(self.drop_index.get(c.name.as_str()).map(|&i| (i, gone)));
            }
            for x in a.indexes.iter().filter(|i| index_reads(i, column)) {
                out.extend(self.drop_index.get(x.name.as_str()).map(|&i| (i, gone)));
            }
            for c in a.columns.iter().filter(|c| generated_reads(c, column)) {
                let name = c.name.as_str();
                let dropped = self.drop_column.get(name).copied();
                let changed = self.alter_column.get(name).map(|(i, _)| *i);
                let readers = dropped.into_iter().chain(changed).filter(|&i| i != gone);
                out.extend(readers.map(|i| (i, gone)));
            }
        }
    }

    /// A constraint or index that changed is dropped before the new one takes its name, and a
    /// table has one primary key.
    fn names(&self, a: &TableBody, b: &TableBody, out: &mut Edges) {
        // Only a key shares its name with an index: MySQL calls the index it makes for a foreign
        // key like the foreign key, and keeps both.
        let unique = |t: &TableBody, name: &str| {
            t.constraints.iter().any(|c| {
                c.name == name
                    && matches!(c.kind, ConstraintKind::PrimaryKey | ConstraintKind::Unique)
            })
        };
        let mut replaces = |drop: usize, add: Option<&usize>| {
            out.extend(add.map(|&add| (drop, add)));
        };
        for (name, &drop) in self
            .drop_constraint
            .iter()
            .filter(|(n, _)| !generated_name(n))
        {
            replaces(drop, self.add_constraint.get(name));
            replaces(drop, self.add_index.get(name).filter(|_| unique(a, name)));
        }
        for (name, &drop) in &self.drop_index {
            replaces(drop, self.add_index.get(name));
            let key = self.add_constraint.get(name);
            replaces(drop, key.filter(|_| unique(b, name)));
        }
        if let (Some(drop), Some(add)) = (self.dropped_key(a), self.added_key(b)) {
            out.insert((drop, add));
        }
    }

    fn dropped_key(&self, a: &TableBody) -> Option<usize> {
        let key = primary_key(a)?;
        self.drop_constraint.get(key.name.as_str()).copied()
    }

    fn added_key(&self, b: &TableBody) -> Option<usize> {
        let key = primary_key(b)?;
        self.add_constraint.get(key.name.as_str()).copied()
    }

    /// The servers make the columns of a primary key NOT NULL, and refuse to take that off while
    /// the key is there.
    fn not_null_keys(&self, a: &TableBody, b: &TableBody, out: &mut Edges) {
        let in_key = |t: &TableBody, name: &str| {
            primary_key(t).is_some_and(|k| k.columns.iter().any(|c| c == name))
        };
        let (dropped, added) = (self.dropped_key(a), self.added_key(b));
        for (name, &(alter, changes)) in &self.alter_column {
            if !changes.contains(&ColumnChange::Nullability) {
                continue;
            }
            if in_key(b, name) {
                out.extend(added.map(|key| (alter, key)));
            } else if in_key(a, name) {
                out.extend(dropped.map(|key| (key, alter)));
            }
        }
    }

    /// In SQLite the key, the options and the types decide together which columns hold NULL and
    /// which is the rowid, so one of them often cannot change without another. A few pairs need
    /// each other, which an order cannot say: the generator refuses one without the other.
    fn sqlite(&self, a: &TableBody, b: &TableBody, out: &mut Edges) {
        let fits = |t: &TableBody, name: &str| {
            t.columns
                .iter()
                .any(|c| c.name == name && strict_type(&c.type_name))
        };
        let key = |t: &TableBody| {
            primary_key(t)
                .map(|k| k.columns.clone())
                .unwrap_or_default()
        };
        let (old_key, new_key) = (key(a), key(b));
        let (dropped, added) = (self.dropped_key(a), self.added_key(b));
        let takes = |t: &TableBody, name: &str| {
            t.columns
                .iter()
                .find(|c| c.name == name)
                .map(|c| t.takes_null(c))
        };
        // Holds NULL on both sides, so nothing in between may forbid it.
        let free = |name: &String| takes(a, name) == Some(true) && takes(b, name) == Some(true);
        let on = |f: fn(&TableBody) -> bool| !f(a) && f(b);
        let off = |f: fn(&TableBody) -> bool| f(a) && !f(b);
        let (strict, keyed, counted) = (
            |t: &TableBody| t.strict,
            |t: &TableBody| t.without_rowid,
            |t: &TableBody| t.autoincrement,
        );
        let mut before = |first: Option<usize>, then: Option<usize>| {
            if let (Some(first), Some(then)) = (first, then)
                && first != then
            {
                out.insert((first, then));
            }
        };

        for (name, &(alter, changes)) in &self.alter_column {
            let alter = Some(alter);
            let is = |c: ColumnChange| changes.contains(&c);
            let in_key = |key: &[String]| key.iter().any(|n| n == name);
            let nullability = is(ColumnChange::Nullability);
            if in_key(&new_key) && (is(ColumnChange::Type) || nullability) {
                before(alter, added);
            }
            if in_key(&old_key) && is(ColumnChange::Type) {
                before(dropped, alter);
                if off(counted) {
                    before(self.options, alter);
                }
            }
            if nullability && takes(b, name) == Some(true) && in_key(&old_key) {
                before(dropped, alter);
                if off(strict) || off(keyed) {
                    before(self.options, alter);
                }
            }
            if nullability && takes(b, name) == Some(false) && (on(strict) || on(keyed)) {
                before(alter, self.options);
            }
            if on(counted) && in_key(&new_key) {
                before(alter, self.options);
            }
            if is(ColumnChange::Type) && on(strict) && !fits(a, name) {
                before(alter, self.options);
            }
            if is(ColumnChange::Type) && off(strict) && !fits(b, name) {
                before(self.options, alter);
            }
        }
        for (name, &gone) in &self.drop_column {
            if on(strict) && !fits(a, name) {
                before(Some(gone), self.options);
            }
        }
        for (name, &add) in &self.add_column {
            if off(strict) && !fits(b, name) {
                before(self.options, Some(add));
            }
        }
        if on(keyed) || on(counted) {
            before(added, self.options);
        }
        if (on(strict) || on(keyed)) && old_key.iter().any(free) {
            before(dropped, self.options);
        }
        if (off(strict) || off(keyed)) && new_key.iter().any(free) {
            before(self.options, added);
        }
        if off(keyed) || off(counted) {
            before(self.options, dropped);
        }
    }
}
