//! The changes that turn the left model into the right one, in an order that can run.
//!
//! A new table's `Create` does not include its foreign keys: they follow as `AddConstraint`
//! changes, after both tables exist, which also breaks cycles. A dropped table loses its foreign
//! keys first for the same reason.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};

use saveslot_core::type_map::{canonical_type, widens};
use saveslot_core::{EngineKind, dialect_for};
use saveslot_model::{
    Body, Column, Constraint, ConstraintKind, DatabaseModel, DependencyKind, Index, Level,
    ModelIndex, Object, ObjectId, ObjectKey, ObjectKind, SchemaModel, TableBody, ViewBody,
    mentions,
};

use crate::names::{aligned, folded};
use crate::normalize::{normalize_expression as norm, normalize_view};
use mysql::mysql_aware;

mod below;
mod code;
mod halves;
mod mysql;
mod needs;
mod partitions;
mod types;

pub(crate) use below::may_have_heirs;
pub(crate) use code::{attached_to, grant_set, is_routine};
pub(crate) use halves::lost_with_parent;
pub(crate) use needs::index_reads;
pub(crate) use partitions::dropped_along;
pub(crate) use types::{columns_using, made_of, uses_type};

/// One of the two databases being compared.
#[derive(Debug, Clone, Copy)]
pub struct Side<'a> {
    pub model: &'a DatabaseModel,
    pub engine: EngineKind,
}

#[derive(Debug, Clone, Default)]
pub struct DiffOptions {
    pub ignore_owners: bool,
    pub ignore_comments: bool,
    pub ignore_grants: bool,
    /// Off by default: column order rarely matters and cannot be changed in place.
    pub compare_column_order: bool,
    /// Only these schemas; `None` compares all of both sides.
    pub schemas: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffError {
    /// Comparing these two engines is not supported (ADR-058 §7).
    Engines(EngineKind, EngineKind),
    /// A schema was not read deeply enough to compare; "no difference" would be a guess.
    NotLoaded { schema: String, needs: Level },
}

impl std::fmt::Display for DiffError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DiffError::Engines(a, b) => write!(
                f,
                "a {} schema cannot be compared with a {} schema",
                a.display_name(),
                b.display_name()
            ),
            DiffError::NotLoaded { schema, needs } => write!(
                f,
                "schema {schema} has not been read at the {} level",
                needs.label()
            ),
        }
    }
}

impl std::error::Error for DiffError {}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Subject {
    Schema(String),
    Object(ObjectKey),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnChange {
    Type,
    Nullability,
    Default,
    Identity,
    Generated,
    Collation,
    Comment,
    /// MySQL and MariaDB: `AUTO_INCREMENT`, `ON UPDATE`, `INVISIBLE`.
    Attributes,
}

/// Names refer to the left model for drops and to the right model for everything else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlterOp {
    AddColumn(String),
    DropColumn(String),
    AlterColumn {
        name: String,
        changes: Vec<ColumnChange>,
    },
    ReorderColumns,
    AddConstraint(String),
    DropConstraint(String),
    AddIndex(String),
    DropIndex(String),
    /// Unlogged, row security, partitioning, families, `STRICT`, `WITHOUT ROWID`, …
    TableOptions,
    SequenceOptions,
    /// The column that owns the sequence goes, and the sequence stays: it is taken from the column
    /// first, or it would go along.
    ReleaseSequence,
    /// A new enum value, before an existing one or at the end.
    AddValue {
        label: String,
        before: Option<String>,
    },
    /// A composite type's attributes, altered in place.
    Attributes,
    /// A domain's default, not-null and checks.
    Domain,
    /// The type is renamed out of the way, created again and its columns converted.
    ReplaceType,
    /// The renamed type goes once nothing uses it.
    DropReplaced,
    ExtensionVersion,
    AttachPartition,
    DetachPartition,
    /// `CREATE OR REPLACE` of a routine.
    Replace,
    Comment,
    Owner,
    Grants,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeKind {
    Create,
    Drop,
    Alter(Vec<AlterOp>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub kind: ChangeKind,
    pub object: Subject,
    /// What can be lost or can fail on existing data, in words for the user.
    pub destructive: Option<String>,
    /// Indexes (all smaller) of the changes that must run before this one.
    pub depends_on: Vec<usize>,
    /// The other half of what is replaced by a drop and a create: made with this change or not
    /// at all, so that nothing that exists on both sides is lost.
    pub together: Vec<usize>,
}

/// A drop and a create (or add) that look like one rename. Never applied by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rename {
    pub table: ObjectKey,
    /// Set for a column rename, else the table itself was renamed.
    pub column: bool,
    pub from: String,
    pub to: String,
}

// ---- ordering ------------------------------------------------------------------------------------

/// The order changes run in when nothing else decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Phase {
    DropTrigger,
    DropView,
    DropForeignKey,
    DropConstraint,
    DropTable,
    DropRoutine,
    CreateSchema,
    CreateExtension,
    CreateType,
    CreateSequence,
    CreateRoutine,
    CreateTable,
    AlterTable,
    AddConstraint,
    AddForeignKey,
    CreateView,
    AlterRoutine,
    CreateTrigger,
    AlterOther,
    DropSequence,
    DropType,
    DropExtension,
    DropSchema,
}

struct Pending {
    phase: Phase,
    change: Change,
}

#[derive(Default)]
struct Plan {
    changes: Vec<Pending>,
}

impl Plan {
    fn push(
        &mut self,
        phase: Phase,
        object: Subject,
        kind: ChangeKind,
        destructive: Option<String>,
    ) {
        self.changes.push(Pending {
            phase,
            change: Change {
                kind,
                object,
                destructive,
                depends_on: Vec::new(),
                together: Vec::new(),
            },
        });
    }

    /// Topological order, taking the earliest phase among what is ready. `edges` are
    /// `(before, after)`. A cycle (views that read each other cannot exist) falls back to phase.
    /// `halves` are `(drop, create)` of one thing. What is in `unchanged` is made again as it was,
    /// so its create half comes after the others but does not need them.
    fn ordered(
        self,
        edges: &BTreeSet<(usize, usize)>,
        halves: &BTreeSet<(usize, usize)>,
        unchanged: &HashSet<ObjectKey>,
    ) -> Vec<Change> {
        let n = self.changes.len();
        let mut waiting = vec![0usize; n];
        let mut next: Vec<Vec<usize>> = vec![Vec::new(); n];
        for &(a, b) in edges {
            next[a].push(b);
            waiting[b] += 1;
        }
        let key = |i: usize| (self.changes[i].phase, i);
        let mut ready: BTreeSet<(Phase, usize)> =
            (0..n).filter(|&i| waiting[i] == 0).map(key).collect();
        let mut order = Vec::with_capacity(n);
        let mut done = vec![false; n];
        while order.len() < n {
            let i = match ready.pop_first() {
                Some((_, i)) => i,
                None => match (0..n).filter(|&i| !done[i]).map(key).min() {
                    Some((_, i)) => i,
                    None => break,
                },
            };
            if done[i] {
                continue;
            }
            done[i] = true;
            order.push(i);
            for &j in &next[i] {
                waiting[j] = waiting[j].saturating_sub(1);
                if waiting[j] == 0 && !done[j] {
                    ready.insert(key(j));
                }
            }
        }
        let mut position = vec![0; n];
        for (new, &old) in order.iter().enumerate() {
            position[old] = new;
        }
        let mut changes: Vec<Option<Change>> =
            self.changes.into_iter().map(|p| Some(p.change)).collect();
        order
            .iter()
            .filter_map(|&old| {
                let mut c = changes[old].take()?;
                let new = position[old];
                let as_it_was = c.kind == ChangeKind::Create
                    && matches!(&c.object, Subject::Object(k) if unchanged.contains(k));
                c.depends_on = edges
                    .iter()
                    .filter(|&&(a, b)| b == old && position[a] < new)
                    .filter(|edge| !as_it_was || halves.contains(edge))
                    .map(|&(a, _)| position[a])
                    .collect();
                c.depends_on.sort_unstable();
                c.together = halves
                    .iter()
                    .filter_map(|&(a, b)| match old {
                        _ if a == old => Some(position[b]),
                        _ if b == old => Some(position[a]),
                        _ => None,
                    })
                    .collect();
                Some(c)
            })
            .collect()
    }
}

// ---- comparing -----------------------------------------------------------------------------------

fn is_table_kind(kind: ObjectKind) -> bool {
    matches!(kind, ObjectKind::Table | ObjectKind::PartitionedTable)
}

fn is_table(o: &Object) -> bool {
    is_table_kind(o.meta.kind)
}

fn is_view(o: &Object) -> bool {
    matches!(o.meta.kind, ObjectKind::View | ObjectKind::MaterializedView)
}

/// The sequence behind an identity column belongs to the column, not to the schema.
pub(crate) fn identity_sequence(schema: &SchemaModel, o: &Object) -> bool {
    let Body::Sequence(q) = &o.body else {
        return false;
    };
    q.owned_by.as_ref().is_some_and(|(_, table, column)| {
        schema.objects.iter().any(|t| {
            t.meta.name == *table
                && matches!(&t.body, Body::Table(b) if b
                    .columns
                    .iter()
                    .any(|c| c.name == *column && c.identity.is_some()))
        })
    })
}

/// What an extension brought, which comes and goes with it, and the constructor functions a range
/// type brings.
pub(crate) fn members(schema: &SchemaModel) -> HashSet<&ObjectId> {
    let routine = |id: &_| {
        schema
            .objects
            .iter()
            .any(|o| o.meta.id == *id && code::is_routine(o.meta.kind))
    };
    schema
        .dependencies
        .iter()
        .filter(|d| {
            d.kind == DependencyKind::Extension
                || (d.kind == DependencyKind::Internal && routine(&d.from))
        })
        .map(|d| &d.from)
        .collect()
}

/// The compared objects of a schema, by key.
fn objects(schema: Option<&SchemaModel>) -> BTreeMap<ObjectKey, &Object> {
    let Some(schema) = schema else {
        return BTreeMap::new();
    };
    let member = members(schema);
    schema
        .objects
        .iter()
        .filter(|o| !member.contains(&o.meta.id))
        .filter(|o| {
            is_table(o)
                || is_view(o)
                || (o.meta.kind == ObjectKind::Sequence && !identity_sequence(schema, o))
                || matches!(o.body, Body::Type(_) | Body::Domain(_))
                || code::is_code(o.meta.kind)
                || o.meta.kind == ObjectKind::Extension
        })
        .map(|o| (ObjectKey::of(&schema.name, o), o))
        .collect()
}

fn visible(columns: &[Column]) -> impl Iterator<Item = &Column> {
    columns.iter().filter(|c| !c.hidden)
}

/// Names SaveSlot or SQLite made up, which say nothing about which constraint is which.
pub(crate) fn generated_name(name: &str) -> bool {
    let numbered = |mark: &str| {
        name.rsplit_once(mark)
            .is_some_and(|(_, n)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    };
    name.starts_with("sqlite_autoindex_")
        || numbered("_fk")
        || numbered("_check")
        // MySQL and MariaDB: a primary key is always `PRIMARY`, and the server names the foreign
        // keys and checks nobody named.
        || name == "PRIMARY"
        || numbered("_ibfk_")
        || numbered("_chk_")
        || name.strip_prefix("CONSTRAINT_").is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
}

type ConstraintShape = (
    ConstraintKind,
    Vec<String>,
    Option<(String, String, Vec<String>, String, String, bool)>,
    bool,
    bool,
    bool,
    String,
);

/// `mysql`: the constraint is MySQL's or MariaDB's, where identifiers are quoted in what the
/// server reports and a foreign key without an action is `RESTRICT`, which `NO ACTION` is too.
fn constraint_shape(c: &Constraint, mysql: bool) -> ConstraintShape {
    let norm = |text: &str| mysql_aware(text, mysql);
    let text = match (&c.check_expr, c.kind) {
        (Some(e), _) => norm(e),
        (None, ConstraintKind::Check | ConstraintKind::Exclusion) => norm(&c.definition),
        _ => String::new(),
    };
    let action = |a: &str| {
        if mysql && matches!(a, "" | "NO ACTION") {
            "RESTRICT".to_owned()
        } else {
            a.to_owned()
        }
    };
    let foreign = c.foreign.as_ref().map(|f| {
        (
            f.schema.clone(),
            f.table.clone(),
            f.columns.clone(),
            action(&f.on_update),
            action(&f.on_delete),
            f.match_full,
        )
    });
    // A check's column list is derived from its expression, and not every engine gives it.
    let columns = if c.kind == ConstraintKind::Check {
        Vec::new()
    } else {
        c.columns.clone()
    };
    (
        c.kind,
        columns,
        foreign,
        c.deferrable,
        c.initially_deferred,
        c.validated,
        text,
    )
}

type IndexShape = (
    Vec<(String, bool, bool, Option<String>, Option<String>)>,
    Vec<String>,
    bool,
    String,
    Option<String>,
    bool,
    Option<u32>,
);

fn index_shape(i: &Index, mysql: bool) -> IndexShape {
    let norm = |text: &str| mysql_aware(text, mysql);
    let keys = i
        .keys
        .iter()
        .map(|k| {
            (
                norm(&k.expr),
                k.descending,
                // PostgreSQL's default is nulls last ascending, first descending.
                k.nulls_first.unwrap_or(k.descending),
                k.opclass.clone(),
                k.collation.clone(),
            )
        })
        .collect();
    // `prefix` is CockroachDB's name for its ordinary index.
    let lower = i.method.to_ascii_lowercase();
    let method = match lower.as_str() {
        "prefix" => "btree",
        // The catalog says RTREE for what is declared `SPATIAL`.
        "rtree" => "spatial",
        other => other,
    };
    (
        keys,
        i.include.clone(),
        i.unique,
        method.to_owned(),
        i.predicate.as_deref().map(norm),
        i.nulls_not_distinct,
        i.hash_buckets,
    )
}

/// The constraints a schema really declares. CockroachDB's key over its hidden `rowid` column is
/// not one. With `fold_unique` (a CockroachDB or MySQL-family side), unique constraints count as
/// the unique indexes they are there.
pub(crate) fn constraints(t: &TableBody, fold_unique: bool) -> Vec<&Constraint> {
    let hidden = |name: &String| t.columns.iter().any(|c| c.hidden && c.name == *name);
    t.constraints
        .iter()
        .filter(|c| !(fold_unique && c.kind == ConstraintKind::Unique))
        .filter(|c| c.columns.is_empty() || !c.columns.iter().all(hidden))
        .collect()
}

/// Indexes that exist without a constraint of the same name.
pub(crate) fn plain_indexes(t: &TableBody, fold_unique: bool, engine: EngineKind) -> Vec<&Index> {
    let declared = constraints(t, fold_unique);
    // A foreign key or check has none, though one can be called like it. Only MySQL and MariaDB
    // make one for a foreign key, with its name. In SQLite a key's can be another one's name too.
    let has_index = |c: &Constraint, i: &Index| match c.kind {
        ConstraintKind::ForeignKey | ConstraintKind::Check => engine.is_mysql_family(),
        _ => engine != EngineKind::Sqlite || i.keys.iter().map(|k| &k.expr).eq(&c.columns),
    };
    t.indexes
        .iter()
        .filter(|i| {
            // SQLite's automatic indexes belong to a constraint but never share its name.
            !i.primary
                && !i.name.starts_with("sqlite_autoindex_")
                && !declared.iter().any(|c| c.name == i.name && has_index(c, i))
        })
        .collect()
}

/// `(left only, right only)` after matching by name (same shape), then generated names by shape.
/// An item whose shape changed appears on both sides: it is dropped and added again.
fn unmatched<'a, T, S: PartialEq>(
    left: &[&'a T],
    right: &[&'a T],
    name: fn(&T) -> &str,
    shape: impl Fn(&T) -> S,
) -> (Vec<&'a T>, Vec<&'a T>) {
    let mut used = vec![false; right.len()];
    let mut only_left = Vec::new();
    for &l in left {
        // Its name is needed if something else has it on the right.
        let renamed = right.iter().any(|r| name(l) == name(r));
        let found = right.iter().enumerate().position(|(i, r)| {
            let unnamed = generated_name(name(l)) || generated_name(name(r)) && !renamed;
            !used[i] && shape(l) == shape(r) && (name(l) == name(r) || unnamed)
        });
        match found {
            Some(i) => used[i] = true,
            None => only_left.push(l),
        }
    }
    let only_right = right
        .iter()
        .zip(used)
        .filter(|(_, u)| !u)
        .map(|(r, _)| *r)
        .collect();
    (only_left, only_right)
}

struct Compare<'a> {
    left: Side<'a>,
    right: Side<'a>,
    options: &'a DiffOptions,
    plan: Plan,
    /// Relations whose columns change type or disappear: views over them are recreated.
    reshaped: HashSet<(String, String)>,
    /// What is the same on both sides and only dropped and created because of something else.
    unchanged: HashSet<ObjectKey>,
    /// Relations made again as another kind (a table that is partitioned now, or a view of its
    /// name), and the views only made again for one of those: `(schema, name)`. What is on them
    /// waits for them: until they are made again, it can stay as it is.
    replaced: HashSet<(String, String)>,
}

impl<'a> Compare<'a> {
    /// CockroachDB and the MySQL family have no unique constraint apart from the unique index:
    /// what a server lists as both is one thing, and `CREATE UNIQUE INDEX` in a script is the
    /// same as `UNIQUE KEY` in a table.
    fn fold_unique(&self) -> bool {
        self.left.engine == EngineKind::Cockroach
            || self.right.engine == EngineKind::Cockroach
            || self.mysql()
    }

    fn same_type(&self, a: &str, b: &str) -> bool {
        canonical_type(self.left.engine, a) == canonical_type(self.right.engine, b)
    }

    /// MySQL or MariaDB on both sides (a comparison across engines is refused).
    fn mysql(&self) -> bool {
        matches!(self.left.engine, EngineKind::MySql | EngineKind::MariaDb)
    }

    fn column_changes(
        &self,
        schema: &str,
        tables: (&TableBody, &TableBody),
        a: &Column,
        b: &Column,
    ) -> Vec<ColumnChange> {
        if self.mysql() {
            return self.mysql_column_changes(tables, a, b);
        }
        let mut out = Vec::new();
        let local = |text: &str| types::unqualified(text, schema);
        if !self.same_type(&local(&a.type_name), &local(&b.type_name)) {
            out.push(ColumnChange::Type);
        }
        // What each side allows, not how it is written.
        if tables.0.takes_null(a) != tables.1.takes_null(b) {
            out.push(ColumnChange::Nullability);
        }
        let identity = a.identity.is_some() || b.identity.is_some();
        if !identity
            && a.default.as_deref().map(|d| norm(&local(d)))
                != b.default.as_deref().map(|d| norm(&local(d)))
        {
            out.push(ColumnChange::Default);
        }
        let options = |c: &Column| {
            c.identity.as_ref().map(|i| {
                (
                    i.always,
                    i.sequence
                        .as_ref()
                        .map(|s| (s.start, s.increment, s.min, s.max, s.cycle)),
                )
            })
        };
        let (x, y) = (options(a), options(b));
        // An engine that does not report the sequence cannot be said to differ in it.
        let identity_differs = match (x, y) {
            (Some((p, Some(s))), Some((q, Some(t)))) => p != q || s != t,
            (Some((p, _)), Some((q, _))) => p != q,
            (x, y) => x.is_some() != y.is_some(),
        };
        if identity_differs {
            out.push(ColumnChange::Identity);
        }
        let generated = |c: &Column| c.generated.as_ref().map(|g| (norm(&g.expr), g.stored));
        if generated(a) != generated(b) {
            out.push(ColumnChange::Generated);
        }
        if a.collation != b.collation {
            out.push(ColumnChange::Collation);
        }
        if !self.options.ignore_comments && a.comment != b.comment {
            out.push(ColumnChange::Comment);
        }
        out
    }

    /// `on` is the table on the left, and `takes_null` is about `b`.
    fn column_risk(
        &self,
        on: (&ObjectKey, &TableBody),
        a: &Column,
        b: &Column,
        takes_null: bool,
        changes: &[ColumnChange],
    ) -> Option<String> {
        let mut why = Vec::new();
        if changes.contains(&ColumnChange::Type)
            && !widens(
                (self.left.engine, &a.type_name),
                (self.right.engine, &b.type_name),
            )
        {
            why.push(format!(
                "changing {} from {} to {} can fail or lose data{}",
                a.name,
                a.type_name,
                b.type_name,
                self.also_in(on.0, on.1)
            ));
        }
        if changes.contains(&ColumnChange::Nullability) && !takes_null {
            why.push(format!("NOT NULL on {} fails if it holds NULLs", a.name));
        }
        if changes.contains(&ColumnChange::Generated) && b.generated.is_some() {
            let also = self.also_in(on.0, on.1);
            why.push(format!("the values of {} are replaced{also}", a.name));
        }
        (!why.is_empty()).then(|| why.join("; "))
    }

    fn meta_changes(&mut self, key: &ObjectKey, a: &Object, b: &Object) {
        let mut ops = Vec::new();
        if !self.options.ignore_comments && a.meta.comment != b.meta.comment {
            ops.push(AlterOp::Comment);
        }
        // A trigger, rule or policy has its table's owner, and an extension keeps its own.
        let owned = !code::is_attached(key.kind) && key.kind != ObjectKind::Extension;
        if owned && !self.options.ignore_owners && a.meta.owner != b.meta.owner {
            ops.push(AlterOp::Owner);
        }
        // The owner's privileges follow the owner: nothing is granted to or taken from them.
        let others = |o: &Object| {
            let mut grants = o.meta.grants.clone();
            grants.retain(|g| Some(&g.grantee) != b.meta.owner.as_ref());
            grants
        };
        if !self.options.ignore_grants && grant_set(&others(a)) != grant_set(&others(b)) {
            ops.push(AlterOp::Grants);
        }
        if !ops.is_empty() {
            self.plan.push(
                Phase::AlterOther,
                Subject::Object(key.clone()),
                ChangeKind::Alter(ops),
                None,
            );
        }
    }

    fn alter(&mut self, phase: Phase, key: &ObjectKey, op: AlterOp, risk: Option<String>) {
        self.plan.push(
            phase,
            Subject::Object(key.clone()),
            ChangeKind::Alter(vec![op]),
            risk,
        );
    }

    fn add_constraint(&mut self, key: &ObjectKey, c: &Constraint, existing_table: bool) {
        let phase = if c.kind == ConstraintKind::ForeignKey {
            Phase::AddForeignKey
        } else {
            Phase::AddConstraint
        };
        let risk =
            existing_table.then(|| format!("adding {} fails if existing rows break it", c.name));
        self.alter(phase, key, AlterOp::AddConstraint(c.name.clone()), risk);
    }

    fn drop_constraint(&mut self, key: &ObjectKey, c: &Constraint) {
        let phase = if c.kind == ConstraintKind::ForeignKey {
            Phase::DropForeignKey
        } else {
            Phase::DropConstraint
        };
        self.alter(phase, key, AlterOp::DropConstraint(c.name.clone()), None);
    }

    fn create_table(&mut self, key: &ObjectKey, t: &TableBody) {
        self.plan.push(
            Phase::CreateTable,
            Subject::Object(key.clone()),
            ChangeKind::Create,
            None,
        );
        for c in constraints(t, self.fold_unique()) {
            if c.kind == ConstraintKind::ForeignKey && !t.inherited.contains(&c.name) {
                self.add_constraint(key, c, false);
            }
        }
    }

    fn drop_table(&mut self, key: &ObjectKey, t: &TableBody) {
        for c in &t.constraints {
            if c.kind == ConstraintKind::ForeignKey && !t.inherited.contains(&c.name) {
                self.drop_constraint(key, c);
            }
        }
        let risk = self.drop_table_risk(key, t);
        self.plan.push(
            Phase::DropTable,
            Subject::Object(key.clone()),
            ChangeKind::Drop,
            Some(risk),
        );
    }

    fn tables<'b>(&mut self, key: &ObjectKey, a: &'b TableBody, b: &'b TableBody) {
        let relation = (key.schema.clone(), key.name.clone());
        let place = |t: &TableBody| {
            t.partition
                .as_ref()
                .and_then(|p| Some((p.parent.clone()?, p.bound.clone())))
        };
        let (from, to) = (place(a), place(b));
        // A partition that stays where it is has its columns, and much else, from its parent:
        // only what is its own is compared.
        let stays = matches!((&from, &to), (Some((p, _)), Some((q, _))) if p == q);
        if from != to {
            if from.is_some() {
                self.alter(Phase::DropForeignKey, key, AlterOp::DetachPartition, None);
            }
            if to.is_some() {
                let risk = Some("attaching fails if rows do not fit the bound".into());
                self.alter(Phase::AddConstraint, key, AlterOp::AttachPartition, risk);
            }
        }
        for c in visible(&a.columns).filter(|_| !stays) {
            if !visible(&b.columns).any(|d| d.name == c.name) {
                self.reshaped.insert(relation.clone());
                let risk = Some(self.drop_column_risk(key, a, &c.name));
                let op = AlterOp::DropColumn(c.name.clone());
                self.alter(Phase::AlterTable, key, op, risk);
            }
        }
        for d in visible(&b.columns).filter(|_| !stays) {
            match visible(&a.columns).find(|c| c.name == d.name) {
                None => {
                    // SQLite numbers the rows itself for a column that is the rowid.
                    let numbered =
                        self.left.engine == EngineKind::Sqlite && b.rowid_column() == Some(&d.name);
                    let required = !b.takes_null(d)
                        && !numbered
                        && d.default.is_none()
                        && d.identity.is_none()
                        && d.generated.is_none();
                    self.alter(
                        Phase::AlterTable,
                        key,
                        AlterOp::AddColumn(d.name.clone()),
                        required.then(|| {
                            format!(
                                "{} is NOT NULL with no default: fails if rows exist",
                                d.name
                            )
                        }),
                    );
                }
                Some(c) => {
                    let changes = self.column_changes(&key.schema, (a, b), c, d);
                    if changes.is_empty() {
                        continue;
                    }
                    // A generated column is replaced, so what reads it is rebuilt too.
                    if changes.contains(&ColumnChange::Type)
                        || changes.contains(&ColumnChange::Generated)
                    {
                        self.reshaped.insert(relation.clone());
                    }
                    let risk = self.column_risk((key, a), c, d, b.takes_null(d), &changes);
                    self.alter(
                        Phase::AlterTable,
                        key,
                        AlterOp::AlterColumn {
                            name: d.name.clone(),
                            changes,
                        },
                        risk,
                    );
                }
            }
        }
        if self.options.compare_column_order {
            let shared = |x: &TableBody, y: &TableBody| {
                visible(&x.columns)
                    .filter(|c| visible(&y.columns).any(|d| d.name == c.name))
                    .map(|c| c.name.clone())
                    .collect::<Vec<_>>()
            };
            if shared(a, b) != shared(b, a) {
                self.alter(Phase::AlterTable, key, AlterOp::ReorderColumns, None);
            }
        }
        let fold = self.fold_unique();
        let mysql = self.mysql();
        // What the parent gives is not compared where the partition stays. Attaching one brings
        // it too, so the new side never asks for it; detaching leaves it behind, to be kept.
        let own = |t: &TableBody, name: &str, filter: bool| {
            !filter || !t.inherited.iter().any(|n| n == name)
        };
        // A check is the exception: a table is only attached if it has those of its parent.
        let joins = from != to && to.is_some();
        let own_constraints = |t: &'b TableBody, filter: bool| {
            let mut list = constraints(t, fold);
            list.retain(|c| {
                own(t, &c.name, filter) || joins && !stays && c.kind == ConstraintKind::Check
            });
            list
        };
        let engine = self.left.engine;
        let own_indexes = |t: &'b TableBody, filter: bool| {
            let mut list = plain_indexes(t, fold, engine);
            list.retain(|i| own(t, &i.name, filter));
            list
        };
        let (gone, new) = unmatched(
            &own_constraints(a, stays),
            &own_constraints(b, true),
            |c: &Constraint| &c.name,
            |c: &Constraint| constraint_shape(c, mysql),
        );
        for c in gone {
            self.drop_constraint(key, c);
        }
        for c in new {
            self.add_constraint(key, c, true);
        }
        let (gone, new) = unmatched(
            &own_indexes(a, stays),
            &own_indexes(b, true),
            |i: &Index| &i.name,
            |i: &Index| index_shape(i, mysql),
        );
        for i in gone {
            self.alter(
                Phase::DropConstraint,
                key,
                AlterOp::DropIndex(i.name.clone()),
                None,
            );
        }
        for i in new {
            let risk = i
                .unique
                .then(|| format!("unique index {} fails if values repeat", i.name));
            self.alter(
                Phase::AddConstraint,
                key,
                AlterOp::AddIndex(i.name.clone()),
                risk,
            );
        }
        let options = |t: &TableBody| {
            (
                t.unlogged,
                t.row_security,
                t.force_row_security,
                t.partition
                    .as_ref()
                    .and_then(|p| Some((p.strategy.clone()?, p.key.clone()))),
                t.storage.clone(),
                t.tablespace.clone(),
                t.families.clone(),
                t.strict,
                t.without_rowid,
                t.autoincrement,
            )
        };
        if options(a) != options(b) || (mysql && mysql::options_differ(a, b)) {
            self.alter(Phase::AlterTable, key, AlterOp::TableOptions, None);
        }
    }

    /// The names of relations that are dropped as one kind and created as another.
    fn replaced_relations(&self) -> HashSet<(String, String)> {
        let of_kind = |kind: ChangeKind| -> HashSet<(String, String)> {
            let changes = self.plan.changes.iter().map(|p| &p.change);
            changes
                .filter(|c| c.kind == kind)
                .filter_map(|c| match &c.object {
                    Subject::Object(k) if k.kind.is_relation() => {
                        Some((k.schema.clone(), k.name.clone()))
                    }
                    _ => None,
                })
                .collect()
        };
        let dropped = of_kind(ChangeKind::Drop);
        &dropped & &of_kind(ChangeKind::Create)
    }

    /// A sequence goes with the column that owns it. One that both sides have is released before
    /// that, and gets its owner after.
    fn release_sequences(&mut self) {
        let mut released = Vec::new();
        for schema in &self.left.model.schemas {
            for o in &schema.objects {
                let Body::Sequence(old) = &o.body else {
                    continue;
                };
                let Some((owner_schema, table, column)) = &old.owned_by else {
                    continue;
                };
                let goes = self.plan.changes.iter().any(|p| {
                    let Subject::Object(k) = &p.change.object else {
                        return false;
                    };
                    k.schema == *owner_schema
                        && k.name == *table
                        && match &p.change.kind {
                            ChangeKind::Drop => k.kind.is_relation(),
                            ChangeKind::Alter(ops) => {
                                ops.contains(&AlterOp::DropColumn(column.clone()))
                            }
                            ChangeKind::Create => false,
                        }
                });
                let key = ObjectKey::of(&schema.name, o);
                let kept = objects(self.right.model.schema(&schema.name)).remove(&key);
                let Some(Body::Sequence(new)) = kept.map(|o| &o.body).filter(|_| goes) else {
                    continue;
                };
                // An owner the new side does not have goes, and the sequence with it.
                let owner_is_there = new.owned_by.as_ref().is_none_or(|(schema, name, column)| {
                    table_columns(self.right.model, schema, name)
                        .iter()
                        .any(|c| c.name == *column)
                });
                if owner_is_there && !identity_sequence(schema, o) {
                    released.push(key);
                }
            }
        }
        for key in released {
            self.alter(Phase::DropForeignKey, &key, AlterOp::ReleaseSequence, None);
            let options = ChangeKind::Alter(vec![AlterOp::SequenceOptions]);
            let subject = Subject::Object(key.clone());
            let changes = self.plan.changes.iter().map(|p| &p.change);
            if !{ changes }.any(|c| c.object == subject && c.kind == options) {
                self.alter(Phase::AlterOther, &key, AlterOp::SequenceOptions, None);
            }
        }
    }

    /// A key that is dropped and added again (or just dropped) cannot keep the foreign keys that
    /// point at it: those that stay are dropped before it and added back after. So are those that
    /// point at a table that is made again.
    fn rekey(&mut self) {
        let mysql = self.mysql();
        let mut gone: HashSet<(String, String, Vec<String>)> = HashSet::new();
        for p in &self.plan.changes {
            let (Subject::Object(k), ChangeKind::Alter(ops)) = (&p.change.object, &p.change.kind)
            else {
                continue;
            };
            let Some(t) = table(self.left.model, &k.schema, &k.name) else {
                continue;
            };
            for op in ops {
                let columns = match op {
                    AlterOp::DropConstraint(n) => t
                        .constraints
                        .iter()
                        .find(|c| {
                            c.name == *n
                                && matches!(
                                    c.kind,
                                    ConstraintKind::PrimaryKey | ConstraintKind::Unique
                                )
                        })
                        .map(|c| c.columns.clone()),
                    AlterOp::DropIndex(n) => t
                        .indexes
                        .iter()
                        .find(|i| i.name == *n && i.unique)
                        .map(|i| i.keys.iter().map(|k| k.expr.clone()).collect()),
                    _ => None,
                };
                if let Some(mut columns) = columns {
                    columns.sort();
                    gone.insert((k.schema.clone(), k.name.clone(), columns));
                }
            }
        }
        if gone.is_empty() && self.replaced.is_empty() {
            return;
        }
        let mut again = Vec::new();
        for schema in &self.left.model.schemas {
            for o in &schema.objects {
                let Body::Table(t) = &o.body else { continue };
                let key = ObjectKey::of(&schema.name, o);
                // One that is made again gets its foreign keys with that.
                if self
                    .replaced
                    .contains(&(key.schema.clone(), key.name.clone()))
                {
                    continue;
                }
                let Some(kept) = table(self.right.model, &schema.name, &o.meta.name) else {
                    continue;
                };
                for c in &t.constraints {
                    let Some(f) = &c.foreign else { continue };
                    let mut columns = f.columns.clone();
                    columns.sort();
                    let stays = kept.constraints.iter().find(|d| {
                        constraint_shape(d, mysql) == constraint_shape(c, mysql) && d.name == c.name
                    });
                    let target = (f.schema.clone(), f.table.clone());
                    if let Some(d) = stays
                        && (self.replaced.contains(&target)
                            || gone.contains(&(target.0, target.1, columns)))
                    {
                        again.push((key.clone(), c.clone(), d.clone()));
                    }
                }
            }
        }
        for (key, old, new) in again {
            self.drop_constraint(&key, &old);
            self.add_constraint(&key, &new, false);
        }
    }

    /// The indexes of a materialized view, which are made and dropped by themselves.
    fn view_indexes(&mut self, key: &ObjectKey, a: &ViewBody, b: &ViewBody) {
        let (old, new): (Vec<&Index>, Vec<&Index>) =
            (a.indexes.iter().collect(), b.indexes.iter().collect());
        let (gone, new) = unmatched(
            &old,
            &new,
            |i: &Index| &i.name,
            |i: &Index| index_shape(i, false),
        );
        for i in gone {
            let op = AlterOp::DropIndex(i.name.clone());
            self.alter(Phase::DropConstraint, key, op, None);
        }
        for i in new {
            let risk = i
                .unique
                .then(|| format!("unique index {} fails if values repeat", i.name));
            let op = AlterOp::AddIndex(i.name.clone());
            self.alter(Phase::AlterOther, key, op, risk);
        }
    }

    fn view_changed(&self, schema: &str, a: &ViewBody, b: &ViewBody) -> bool {
        let text = |v: &ViewBody, side: &Side<'_>| {
            v.definition
                .as_deref()
                .map(|d| normalize_view(d, &side.model.name, schema))
        };
        // The query is compared without its `CREATE VIEW` head, so the column names it may
        // have declared are compared as columns.
        // A CockroachDB materialized view has a hidden row id of its own.
        let columns = |v: &ViewBody| {
            visible(&v.columns)
                .map(|c| c.name.clone())
                .collect::<Vec<_>>()
        };
        let renamed = !a.columns.is_empty() && !b.columns.is_empty() && columns(a) != columns(b);
        text(a, &self.left) != text(b, &self.right)
            || renamed
            || a.check_option != b.check_option
            || a.security_barrier != b.security_barrier
            || a.storage != b.storage
            || a.tablespace != b.tablespace
    }
}

fn table<'a>(model: &'a DatabaseModel, schema: &str, name: &str) -> Option<&'a TableBody> {
    model
        .schema(schema)?
        .objects
        .iter()
        .find_map(|o| match &o.body {
            Body::Table(t) if o.meta.name == name => Some(t),
            _ => None,
        })
}

/// The columns, constraints and indexes of a table, or the columns and indexes of a materialized
/// view.
fn table_or_view<'a>(
    model: &'a DatabaseModel,
    schema: &str,
    name: &str,
) -> Option<Cow<'a, TableBody>> {
    let objects = &model.schema(schema)?.objects;
    objects.iter().find_map(|o| match &o.body {
        Body::Table(t) if o.meta.name == name => Some(Cow::Borrowed(t)),
        Body::View(v) if o.meta.name == name => Some(Cow::Owned(TableBody {
            columns: v.columns.clone(),
            indexes: v.indexes.clone(),
            ..TableBody::default()
        })),
        _ => None,
    })
}

fn table_columns<'a>(model: &'a DatabaseModel, schema: &str, name: &str) -> &'a [Column] {
    table(model, schema, name).map_or(&[], |t| &t.columns)
}

/// A sequence owned by a column that is going away goes with it, also when the table is made
/// again as another kind.
fn dropped_with_owner(o: &Object, old: Option<&SchemaModel>, new: Option<&SchemaModel>) -> bool {
    let Body::Sequence(q) = &o.body else {
        return false;
    };
    let Some((_, owner, column)) = &q.owned_by else {
        return false;
    };
    let kind = |s: &SchemaModel| {
        let found = s
            .objects
            .iter()
            .find(|t| t.meta.name == *owner && is_table(t));
        found.map(|t| t.meta.kind)
    };
    let kind = old.and_then(kind);
    !new.is_some_and(|s| {
        s.objects.iter().any(|t| {
            t.meta.name == *owner
                && kind.is_none_or(|kind| kind == t.meta.kind)
                && matches!(&t.body, Body::Table(b) if b.columns.iter().any(|c| c.name == *column))
        })
    })
}

/// The relations a view reads, from the recorded dependencies and, where the engine records none
/// (SQLite), from the names in its text.
fn view_reads(
    model: &DatabaseModel,
    index: &ModelIndex,
    schema: &str,
    view: &Object,
) -> HashSet<(String, String)> {
    let mut out: HashSet<(String, String)> = index
        .depends_on(&view.meta.id)
        .iter()
        .filter_map(|d| index.locate(model, &d.to))
        .filter(|(_, o)| o.meta.kind.is_relation())
        .map(|(s, o)| (s.to_owned(), o.meta.name.clone()))
        .collect();
    if let Body::View(v) = &view.body
        && let Some(text) = &v.definition
    {
        for s in model.schemas.iter().filter(|s| s.name == schema) {
            for o in &s.objects {
                if o.meta.kind.is_relation()
                    && o.meta.name != view.meta.name
                    && mentions(text, &o.meta.name)
                {
                    out.insert((s.name.clone(), o.meta.name.clone()));
                }
            }
        }
    }
    out
}

fn loaded(schema: &SchemaModel) -> Result<(), DiffError> {
    let text = |o: &Object| is_view(o) || code::is_code(o.meta.kind);
    let needs = if schema.objects.iter().any(text) {
        Level::Sources
    } else {
        Level::Structure
    };
    if schema.level < needs {
        return Err(DiffError::NotLoaded {
            schema: schema.name.clone(),
            needs,
        });
    }
    Ok(())
}

/// Whether schemas of these two engines can be compared.
pub fn comparable(left: EngineKind, right: EngineKind) -> Result<(), DiffError> {
    let server = |e| matches!(e, EngineKind::Postgres | EngineKind::Cockroach);
    if left == right || (server(left) && server(right)) {
        Ok(())
    } else {
        Err(DiffError::Engines(left, right))
    }
}

/// The changes that turn `left` into `right`.
pub fn diff(
    left: Side<'_>,
    right: Side<'_>,
    options: &DiffOptions,
) -> Result<Vec<Change>, DiffError> {
    comparable(left.engine, right.engine)?;
    let (old, new) = aligned(left, right);
    let (left, right) = (
        Side {
            model: &old,
            ..left
        },
        Side {
            model: &new,
            ..right
        },
    );
    let names: BTreeSet<&str> = left
        .model
        .schemas
        .iter()
        .chain(&right.model.schemas)
        .map(|s| s.name.as_str())
        .filter(|n| {
            options
                .schemas
                .as_ref()
                .is_none_or(|only| only.iter().any(|o| o == n))
        })
        .collect();
    let mut c = Compare {
        left,
        right,
        options,
        plan: Plan::default(),
        reshaped: HashSet::new(),
        unchanged: HashSet::new(),
        replaced: HashSet::new(),
    };
    let mut recreated_routines: HashSet<(String, String)> = HashSet::new();
    // Views present on both sides are decided last, once it is known which tables change shape.
    let mut views: Vec<(ObjectKey, &Object, &Object)> = Vec::new();
    for name in names {
        let (a, b) = (left.model.schema(name), right.model.schema(name));
        for schema in a.iter().chain(&b) {
            loaded(schema)?;
        }
        match (a, b) {
            (None, Some(_)) => c.plan.push(
                Phase::CreateSchema,
                Subject::Schema(name.to_owned()),
                ChangeKind::Create,
                None,
            ),
            (Some(_), None) => c.plan.push(
                Phase::DropSchema,
                Subject::Schema(name.to_owned()),
                ChangeKind::Drop,
                Some(format!("schema {name} is deleted")),
            ),
            (Some(x), Some(y)) => c.schema_metadata(x, y),
            (None, None) => {}
        }
        let (old, new) = (objects(a), objects(b));
        for (key, o) in &old {
            if new.contains_key(key) || dropped_with_owner(o, a, b) {
                continue;
            }
            let stays = attached_to(o).is_some_and(|t| {
                b.is_some_and(|s| {
                    s.objects
                        .iter()
                        .any(|r| r.meta.kind.is_relation() && r.meta.name == t)
                })
            });
            if c.drop_other(key) || c.drop_code(key, stays) {
                continue;
            }
            match &o.body {
                Body::Table(t) => c.drop_table(key, t),
                _ if is_view(o) => c.plan.push(
                    Phase::DropView,
                    Subject::Object(key.clone()),
                    ChangeKind::Drop,
                    None,
                ),
                _ => c.plan.push(
                    Phase::DropSequence,
                    Subject::Object(key.clone()),
                    ChangeKind::Drop,
                    Some("the sequence and its current value are deleted".into()),
                ),
            }
        }
        for (key, n) in &new {
            let Some(o) = old.get(key) else {
                if c.create_other(key) || c.create_code(key) {
                    continue;
                }
                match &n.body {
                    Body::Table(t) => c.create_table(key, t),
                    _ => c.plan.push(
                        if is_view(n) {
                            Phase::CreateView
                        } else {
                            Phase::CreateSequence
                        },
                        Subject::Object(key.clone()),
                        ChangeKind::Create,
                        None,
                    ),
                }
                continue;
            };
            match (&o.body, &n.body) {
                (Body::Table(x), Body::Table(y)) => c.tables(key, x, y),
                (Body::View(_), Body::View(_)) => views.push((key.clone(), o, n)),
                (Body::Sequence(x), Body::Sequence(y)) => {
                    // The type is compared by meaning: `int4` is `integer`.
                    let shape = |q: &saveslot_model::SequenceBody, e| {
                        let o = &q.options;
                        (
                            canonical_type(e, &o.data_type),
                            (o.start, o.increment, o.min, o.max, o.cache, o.cycle),
                            q.owned_by.clone(),
                        )
                    };
                    if shape(x, left.engine) != shape(y, right.engine) {
                        c.alter(Phase::AlterOther, key, AlterOp::SequenceOptions, None);
                    }
                }
                _ if code::is_code(key.kind) => {
                    if c.code(key, o, n) && code::is_routine(key.kind) {
                        recreated_routines.insert((key.schema.clone(), key.name.clone()));
                    }
                }
                _ => c.types(key, o, n),
            }
            if !is_view(n) {
                c.meta_changes(key, o, n);
            }
        }
    }

    c.replaced = c.replaced_relations();
    c.rekey();
    c.release_sequences();

    // A view is recreated when its text changed, or when what it reads changes shape (directly
    // or through another recreated view).
    let left_index = ModelIndex::build(left.model, dialect_for(left.engine));
    let right_index = ModelIndex::build(right.model, dialect_for(right.engine));
    let mut recreate: Vec<bool> = views
        .iter()
        .map(|(key, a, b)| match (&a.body, &b.body) {
            (Body::View(x), Body::View(y)) => {
                c.view_changed(&key.schema, x, y)
                    || x.definition.as_deref().is_some_and(|text| {
                        recreated_routines.iter().any(|(_, n)| mentions(text, n))
                    })
            }
            _ => false,
        })
        .collect();
    let reads: Vec<HashSet<(String, String)>> = views
        .iter()
        .map(|(k, a, _)| view_reads(left.model, &left_index, &k.schema, a))
        .collect();
    let mut changed = true;
    let mut shaky = &c.reshaped | &c.replaced;
    for (i, (key, ..)) in views.iter().enumerate() {
        if recreate[i] {
            shaky.insert((key.schema.clone(), key.name.clone()));
        }
    }
    while changed {
        changed = false;
        for (i, (key, ..)) in views.iter().enumerate() {
            if !recreate[i] && reads[i].iter().any(|r| shaky.contains(r)) {
                recreate[i] = true;
                changed = true;
                shaky.insert((key.schema.clone(), key.name.clone()));
            }
        }
    }
    loop {
        let more: Vec<_> = (views.iter().zip(&recreate).zip(&reads))
            .filter(|((_, again), reads)| **again && !reads.is_disjoint(&c.replaced))
            .map(|(((key, ..), _), _)| (key.schema.clone(), key.name.clone()))
            .filter(|name| !c.replaced.contains(name))
            .collect();
        if more.is_empty() {
            break;
        }
        c.replaced.extend(more);
    }
    for (i, (key, a, b)) in views.iter().enumerate() {
        if recreate[i] {
            if let (Body::View(x), Body::View(y)) = (&a.body, &b.body)
                && !c.view_changed(&key.schema, x, y)
                && !c.replaced.contains(&(key.schema.clone(), key.name.clone()))
            {
                c.unchanged.insert(key.clone());
            }
            for (phase, kind) in [
                (Phase::DropView, ChangeKind::Drop),
                (Phase::CreateView, ChangeKind::Create),
            ] {
                c.plan.push(phase, Subject::Object(key.clone()), kind, None);
            }
        }
        if let (Body::View(x), Body::View(y)) = (&a.body, &b.body) {
            c.view_indexes(key, x, y);
        }
        c.meta_changes(key, a, b);
    }

    c.carry_along(&shaky, &recreated_routines);
    c.partition_triggers();

    let mut edges = edges(
        left.engine,
        &c.plan,
        (left.model, &left_index),
        (right.model, &right_index),
    );
    needs::table_edges(
        &c.plan,
        (left, &left_index),
        (right, &right_index),
        &mut edges,
    );
    let mut halves = halves::halves(&c.plan, left, right);
    partitions::ties(&c.plan, left, right, &mut edges, &mut halves);
    view_index_edges(&c.plan, left.model, right.model, &mut edges);
    Ok(c.plan.ordered(&edges, &halves, &c.unchanged))
}

/// What must come before what, beyond the phases.
fn edges(
    engine: EngineKind,
    plan: &Plan,
    left: (&DatabaseModel, &ModelIndex),
    right: (&DatabaseModel, &ModelIndex),
) -> BTreeSet<(usize, usize)> {
    let mut drops: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut creates: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut keys_of: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
    for (i, p) in plan.changes.iter().enumerate() {
        let Subject::Object(k) = &p.change.object else {
            continue;
        };
        if code::is_code(k.kind) {
            continue;
        }
        let name = (k.schema.clone(), k.name.clone());
        match &p.change.kind {
            ChangeKind::Drop => {
                drops.insert(name, i);
            }
            ChangeKind::Create => {
                creates.insert(name, i);
            }
            ChangeKind::Alter(_) if p.phase == Phase::AddConstraint => {
                keys_of.entry(name).or_default().push(i);
            }
            ChangeKind::Alter(_) => {}
        }
    }
    let mut out = BTreeSet::new();
    // A name is free before something else takes it.
    let place = |(schema, name): &(String, String)| (folded(engine, schema), folded(engine, name));
    let new: BTreeMap<_, usize> = creates.iter().map(|(name, &c)| (place(name), c)).collect();
    for (name, &d) in &drops {
        out.extend(new.get(&place(name)).map(|&c| (d, c)));
    }
    let object =
        |side: (&DatabaseModel, &ModelIndex), key: &ObjectKey| side.1.by_key(side.0, key).cloned();
    code_edges(plan, right.0, &mut out);
    // The old type is only there to drop once the new one has taken its place.
    let mut replaced: BTreeMap<&Subject, usize> = BTreeMap::new();
    for (i, p) in plan.changes.iter().enumerate() {
        let ChangeKind::Alter(ops) = &p.change.kind else {
            continue;
        };
        if ops.contains(&AlterOp::ReplaceType) {
            replaced.insert(&p.change.object, i);
        } else if ops.contains(&AlterOp::DropReplaced)
            && let Some(&r) = replaced.get(&p.change.object)
        {
            out.insert((r, i));
        }
    }
    // A type exists before what is made of it, and outlives it.
    for (i, p) in plan.changes.iter().enumerate() {
        let (side, names) = match (&p.change.kind, p.phase) {
            (ChangeKind::Create, Phase::CreateType) => (right, &creates),
            (ChangeKind::Drop, Phase::DropType) => (left, &drops),
            _ => continue,
        };
        let Subject::Object(k) = &p.change.object else {
            continue;
        };
        let Some(o) = object(side, k) else { continue };
        for part in made_of(&o) {
            for ((schema, name), &other) in names {
                if other != i && uses_type(part, schema, name) {
                    out.insert(if p.phase == Phase::CreateType {
                        (other, i)
                    } else {
                        (i, other)
                    });
                }
            }
        }
    }
    // What a partitioned table loses, its partitions lose with it: one that is no partition of it on
    // the right leaves it first.
    let leaves_first = |i: usize, from: &(String, String), out: &mut BTreeSet<(usize, usize)>| {
        let triggers = partitions::row_triggers(left.0, from);
        let takes = |c: &Change| {
            let Subject::Object(k) = &c.object else {
                return false;
            };
            if k.kind == ObjectKind::Trigger {
                let of_parent = k.schema == from.0 && k.qualifier == from.1;
                return of_parent && c.kind == ChangeKind::Drop && triggers.contains(&k.name);
            }
            let of_parent = is_table_kind(k.kind) && k.schema == from.0 && k.name == from.1;
            of_parent
                && match &c.kind {
                    ChangeKind::Drop => true,
                    ChangeKind::Alter(ops) => ops.iter().any(reaches_partitions),
                    ChangeKind::Create => false,
                }
        };
        let others = plan.changes.iter().map(|p| &p.change).enumerate();
        out.extend(
            others
                .filter(|(_, c)| takes(c))
                .map(|(other, _)| (i, other)),
        );
    };
    for (i, p) in plan.changes.iter().enumerate() {
        let Subject::Object(k) = &p.change.object else {
            continue;
        };
        let parent = |side: (&DatabaseModel, &ModelIndex)| {
            let o = object(side, k)?;
            let Body::Table(t) = o.body else { return None };
            t.partition?.parent
        };
        match (&p.change.kind, p.phase) {
            (ChangeKind::Create, Phase::CreateTable) => {
                if let Some(&c) = parent(right).and_then(|p| creates.get(&p)) {
                    out.insert((c, i));
                }
            }
            (ChangeKind::Drop, Phase::DropTable) => {
                let from = parent(left);
                if let Some(&d) = from.as_ref().and_then(|p| drops.get(p)) {
                    out.insert((i, d));
                }
                // Made again as another kind of table.
                if let (Some(from), Some(new)) = (from, table(right.0, &k.schema, &k.name))
                    && new.partition.as_ref().and_then(|p| p.parent.as_ref()) != Some(&from)
                {
                    leaves_first(i, &from, &mut out);
                }
            }
            // A view goes before what it reads is dropped, and comes after what it reads exists.
            (ChangeKind::Drop, Phase::DropView) => {
                let Some(view) = object(left, k) else {
                    continue;
                };
                for read in view_reads(left.0, left.1, &k.schema, &view) {
                    if let Some(&d) = drops.get(&read) {
                        out.insert((i, d));
                    }
                }
            }
            (ChangeKind::Create, Phase::CreateView) => {
                let Some(view) = object(right, k) else {
                    continue;
                };
                for read in view_reads(right.0, right.1, &k.schema, &view) {
                    if let Some(&c) = creates.get(&read)
                        && c != i
                    {
                        out.insert((c, i));
                    }
                }
            }
            (ChangeKind::Alter(ops), _) if ops.contains(&AlterOp::AttachPartition) => {
                if let Some(&c) = parent(right).and_then(|p| creates.get(&p)) {
                    out.insert((c, i));
                }
            }
            (ChangeKind::Alter(ops), _) if ops.contains(&AlterOp::DetachPartition) => {
                if let Some(from) = parent(left) {
                    leaves_first(i, &from, &mut out);
                }
            }
            (ChangeKind::Alter(ops), Phase::AddForeignKey) => {
                let Some(Object {
                    body: Body::Table(t),
                    ..
                }) = object(right, k)
                else {
                    continue;
                };
                for op in ops {
                    let AlterOp::AddConstraint(name) = op else {
                        continue;
                    };
                    let Some(f) = t
                        .constraints
                        .iter()
                        .find(|c| c.name == *name)
                        .and_then(|c| c.foreign.as_ref())
                    else {
                        continue;
                    };
                    let target = (f.schema.clone(), f.table.clone());
                    for table in [&target, &(k.schema.clone(), k.name.clone())] {
                        if let Some(&c) = creates.get(table) {
                            out.insert((c, i));
                        }
                    }
                    for &key in keys_of.get(&target).into_iter().flatten() {
                        out.insert((key, i));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// A materialized view that is made again gets the indexes it had. One that reads a column which
/// the new view does not have goes first, and one on a new column needs the new view.
fn view_index_edges(
    plan: &Plan,
    left: &DatabaseModel,
    right: &DatabaseModel,
    out: &mut BTreeSet<(usize, usize)>,
) {
    let of_views = |p: &Pending| matches!(&p.change.object, Subject::Object(k) if k.kind == ObjectKind::MaterializedView);
    let views: Vec<usize> = (0..plan.changes.len())
        .filter(|&i| of_views(&plan.changes[i]))
        .collect();
    for &i in &views {
        let change = &plan.changes[i].change;
        let (Subject::Object(k), ChangeKind::Alter(ops)) = (&change.object, &change.kind) else {
            continue;
        };
        let (Some(a), Some(b)) = (
            table_or_view(left, &k.schema, &k.name),
            table_or_view(right, &k.schema, &k.name),
        ) else {
            continue;
        };
        let of_same = |kind: &ChangeKind| {
            let same = |j: &&usize| {
                let other = &plan.changes[**j].change;
                other.object == change.object && other.kind == *kind
            };
            views.iter().find(same).copied()
        };
        let made = of_same(&ChangeKind::Create);
        // Files do not say which columns a view has.
        let reads_one_of = |i: Option<&Index>, t: &TableBody, other: &TableBody| {
            let mut only = t.columns.iter().filter(|c| {
                !other.columns.is_empty() && !other.columns.iter().any(|d| d.name == c.name)
            });
            i.is_some_and(|i| only.any(|c| index_reads(i, &c.name)))
        };
        let find = |t: &TableBody, name: &str| t.indexes.iter().find(|i| i.name == *name).cloned();
        for op in ops {
            match op {
                AlterOp::DropIndex(n) => {
                    if reads_one_of(find(&a, n).as_ref(), &a, &b) {
                        out.extend(made.map(|made| (i, made)));
                    }
                    let again = ChangeKind::Alter(vec![AlterOp::AddIndex(n.clone())]);
                    out.extend(of_same(&again).map(|add| (i, add)));
                }
                AlterOp::AddIndex(n) if reads_one_of(find(&b, n).as_ref(), &b, &a) => {
                    out.extend(made.map(|made| (made, i)));
                }
                _ => {}
            }
        }
    }
}

/// Whether a partitioned table hands the loss of something, or a conversion, on to its partitions.
fn reaches_partitions(op: &AlterOp) -> bool {
    match op {
        AlterOp::DropColumn(_) | AlterOp::DropConstraint(_) | AlterOp::DropIndex(_) => true,
        AlterOp::AlterColumn { changes, .. } => {
            changes.contains(&ColumnChange::Type) || changes.contains(&ColumnChange::Generated)
        }
        _ => false,
    }
}

/// A routine, trigger or policy is gone before it is made again, and a new routine comes after
/// the relations and routines its definition names.
fn code_edges(plan: &Plan, right: &DatabaseModel, out: &mut BTreeSet<(usize, usize)>) {
    let subject = |p: &Pending| match &p.change.object {
        Subject::Object(k) => Some(k.clone()),
        Subject::Schema(_) => None,
    };
    for (i, p) in plan.changes.iter().enumerate() {
        let Some(k) = subject(p).filter(|k| code::is_code(k.kind)) else {
            continue;
        };
        if p.change.kind != ChangeKind::Create {
            continue;
        }
        let definition = right
            .schema(&k.schema)
            .and_then(|s| s.objects.iter().find(|o| ObjectKey::of(&s.name, o) == k))
            .and_then(Object::source);
        for (j, q) in plan.changes.iter().enumerate() {
            let Some(other) = subject(q) else { continue };
            if other == k && q.change.kind == ChangeKind::Drop {
                out.insert((j, i));
                continue;
            }
            let needed = code::is_routine(k.kind)
                && other.name != k.name
                && match &q.change.kind {
                    ChangeKind::Create => other.kind.is_relation() || code::is_routine(other.kind),
                    ChangeKind::Alter(_) => q.phase == Phase::AlterTable,
                    ChangeKind::Drop => false,
                };
            if needed && definition.is_some_and(|text| mentions(text, &other.name)) {
                out.insert((j, i));
            }
        }
    }
}

// ---- renames -------------------------------------------------------------------------------------

/// Drops and creates in `changes` that look like renames (ADR-058 §3). Suggestions only.
pub fn renames(changes: &[Change], left: Side<'_>, right: Side<'_>) -> Vec<Rename> {
    let left_index = ModelIndex::build(left.model, dialect_for(left.engine));
    let right_index = ModelIndex::build(right.model, dialect_for(right.engine));
    let columns = |o: Option<&Object>| match o.map(|o| &o.body) {
        Some(Body::Table(t)) => t.columns.clone(),
        _ => Vec::new(),
    };
    let shape = |columns: &[Column], e| {
        columns
            .iter()
            .map(|c| (c.name.clone(), canonical_type(e, &c.type_name)))
            .collect::<Vec<_>>()
    };
    let tables = |kind: &ChangeKind| {
        changes
            .iter()
            .filter(|c| c.kind == *kind)
            .filter_map(|c| match &c.object {
                Subject::Object(k) if k.kind == ObjectKind::Table => Some(k),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let mut out = Vec::new();
    let mut taken = HashSet::new();
    for gone in tables(&ChangeKind::Drop) {
        let old = shape(&columns(left_index.by_key(left.model, gone)), left.engine);
        let found = tables(&ChangeKind::Create).into_iter().find(|new| {
            new.schema == gone.schema
                && !taken.contains(*new)
                && !old.is_empty()
                && shape(&columns(right_index.by_key(right.model, new)), right.engine) == old
        });
        if let Some(new) = found {
            taken.insert(new);
            out.push(Rename {
                table: gone.clone(),
                column: false,
                from: gone.name.clone(),
                to: new.name.clone(),
            });
        }
    }
    let ops = changes.iter().filter_map(|c| match (&c.object, &c.kind) {
        (Subject::Object(k), ChangeKind::Alter(ops)) => Some((k, ops)),
        _ => None,
    });
    let mut dropped: BTreeMap<&ObjectKey, Vec<&String>> = BTreeMap::new();
    let mut added: BTreeMap<&ObjectKey, Vec<&String>> = BTreeMap::new();
    for (key, list) in ops {
        for op in list {
            match op {
                AlterOp::DropColumn(n) => dropped.entry(key).or_default().push(n),
                AlterOp::AddColumn(n) => added.entry(key).or_default().push(n),
                _ => {}
            }
        }
    }
    for (key, gone) in dropped {
        let old = columns(left_index.by_key(left.model, key));
        let new = columns(right_index.by_key(right.model, key));
        let mut taken = HashSet::new();
        for from in gone {
            let Some(a) = old.iter().find(|c| c.name == *from) else {
                continue;
            };
            let to = added.get(key).into_iter().flatten().find(|to| {
                !taken.contains(**to)
                    && new.iter().any(|b| {
                        b.name == ***to
                            && b.ordinal == a.ordinal
                            && canonical_type(left.engine, &a.type_name)
                                == canonical_type(right.engine, &b.type_name)
                    })
            });
            if let Some(&to) = to {
                taken.insert(to);
                out.push(Rename {
                    table: key.clone(),
                    column: true,
                    from: from.clone(),
                    to: to.clone(),
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
