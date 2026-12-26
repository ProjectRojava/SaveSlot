//! PostgreSQL and CockroachDB. CockroachDB's differences (spike S26) are the branches on
//! `cockroach`: hidden keys, `ALTER PRIMARY KEY` in one statement, `table@index`, column families
//! and hash-sharded indexes.

use std::collections::HashSet;

use saveslot_core::{EngineKind, IndexKey, Placement, SchemaStatement};
use saveslot_model::{
    Body, Column, Constraint, ConstraintKind, Index, Object, ObjectKey, ObjectKind, SequenceBody,
    SequenceOptions, TableBody, ViewBody, mentions,
};

use super::{
    DdlError, DdlOptions, Writer, backing, check_expression, column_of, find, key_text,
    reference_tail, table_of,
};
use crate::diff::{
    AlterOp, Change, ChangeKind, ColumnChange, Side, Subject, dropped_along, index_reads,
    may_have_heirs, plain_indexes, uses_type,
};
use crate::normalize::view_query;

mod code;
mod types;

pub(super) fn script(
    changes: &[Change],
    left: Side<'_>,
    right: Side<'_>,
    options: &DdlOptions,
) -> Result<Vec<SchemaStatement>, DdlError> {
    let mut g = Generator {
        w: Writer::new(left.engine),
        left,
        right,
        options: *options,
        cockroach: left.engine == EngineKind::Cockroach,
        owned: Vec::new(),
        replaced: replaceable_views(changes, left, right),
        rekeyed: HashSet::new(),
        dropped: dropped_indexes(changes),
        added: Vec::new(),
        replaced_types: Vec::new(),
        made_again: made_again(changes),
        released: released_sequences(changes),
        dropped_along: dropped_along(changes, left.model),
    };
    if g.cockroach {
        g.rekeyed = replaced_primary_keys(changes, left, right);
    }
    for change in changes {
        g.change(change)?;
    }
    types::run_new_values_alone(&mut g.w.out, &g.added);
    // `OWNED BY` needs the table, which is created after its sequences.
    let owned = std::mem::take(&mut g.owned);
    g.w.out.extend(owned);
    Ok(g.w.out)
}

fn made_again(changes: &[Change]) -> HashSet<ObjectKey> {
    let of_kind = |kind: ChangeKind| -> HashSet<ObjectKey> {
        let changes = changes.iter().filter(|c| c.kind == kind);
        changes
            .filter_map(|c| match &c.object {
                Subject::Object(key) => Some(key.clone()),
                Subject::Schema(_) => None,
            })
            .collect()
    };
    &of_kind(ChangeKind::Drop) & &of_kind(ChangeKind::Create)
}

fn released_sequences(changes: &[Change]) -> HashSet<ObjectKey> {
    let changes = changes.iter().filter_map(|c| match (&c.object, &c.kind) {
        (Subject::Object(key), ChangeKind::Alter(ops)) => Some((key, ops)),
        _ => None,
    });
    changes
        .filter(|(_, ops)| ops.contains(&AlterOp::ReleaseSequence))
        .map(|(key, _)| key.clone())
        .collect()
}

fn dropped_indexes(changes: &[Change]) -> HashSet<(ObjectKey, String)> {
    let mut dropped = HashSet::new();
    for change in changes {
        if let (Subject::Object(key), ChangeKind::Alter(ops)) = (&change.object, &change.kind) {
            dropped.extend(ops.iter().filter_map(|op| match op {
                AlterOp::DropIndex(name) | AlterOp::DropConstraint(name) => {
                    Some((key.clone(), name.clone()))
                }
                _ => None,
            }));
        }
    }
    dropped
}

/// Tables whose primary key is dropped and another added: CockroachDB takes both at once.
fn replaced_primary_keys(
    changes: &[Change],
    left: Side<'_>,
    right: Side<'_>,
) -> HashSet<ObjectKey> {
    let primary = |side: Side<'_>, key: &ObjectKey, name: &str| {
        table_of(side, key).is_ok_and(|t| {
            t.constraints
                .iter()
                .any(|c| c.name == name && c.kind == ConstraintKind::PrimaryKey)
        })
    };
    let mut dropped = HashSet::new();
    let mut added = HashSet::new();
    for c in changes {
        let (Subject::Object(k), ChangeKind::Alter(ops)) = (&c.object, &c.kind) else {
            continue;
        };
        for op in ops {
            match op {
                AlterOp::DropConstraint(n) if primary(left, k, n) => dropped.insert(k.clone()),
                AlterOp::AddConstraint(n) if primary(right, k, n) => added.insert(k.clone()),
                _ => false,
            };
        }
    }
    dropped.intersection(&added).cloned().collect()
}

/// Views that are dropped and created again only because their text changed in a way
/// `CREATE OR REPLACE` allows: the same columns first, and nothing they read changes shape.
fn replaceable_views(changes: &[Change], left: Side<'_>, right: Side<'_>) -> HashSet<ObjectKey> {
    let dropped: HashSet<&ObjectKey> = changes
        .iter()
        .filter(|c| c.kind == ChangeKind::Drop)
        .filter_map(|c| match &c.object {
            Subject::Object(k) => Some(k),
            Subject::Schema(_) => None,
        })
        .collect();
    let definition = |side: Side<'_>, key: &ObjectKey| match &find(side, key).ok()?.body {
        Body::View(v) => Some(v.clone()),
        _ => None,
    };
    // Names whose columns go away or change type, and everything dropped.
    let mut shaky: Vec<&str> = dropped.iter().map(|k| k.name.as_str()).collect();
    for c in changes {
        let (Subject::Object(k), ChangeKind::Alter(ops)) = (&c.object, &c.kind) else {
            continue;
        };
        let reshaped = ops.iter().any(|op| match op {
            AlterOp::DropColumn(_) => true,
            AlterOp::AlterColumn { changes, .. } => {
                changes.contains(&ColumnChange::Type) || changes.contains(&ColumnChange::Generated)
            }
            _ => false,
        });
        if reshaped {
            shaky.push(&k.name);
        }
    }
    changes
        .iter()
        .filter(|c| c.kind == ChangeKind::Create)
        .filter_map(|c| match &c.object {
            Subject::Object(k) if k.kind == ObjectKind::View && dropped.contains(k) => Some(k),
            _ => None,
        })
        .filter(|k| {
            let (Some(old), Some(new)) = (definition(left, k), definition(right, k)) else {
                return false;
            };
            let columns_kept = !old.columns.is_empty()
                && old.columns.len() <= new.columns.len()
                && old
                    .columns
                    .iter()
                    .zip(&new.columns)
                    .all(|(a, b)| a.name == b.name && a.type_name == b.type_name);
            let reads_shaky = old.definition.as_deref().is_none_or(|text| {
                shaky
                    .iter()
                    .any(|name| *name != k.name && mentions(text, name))
            });
            columns_kept && !reads_shaky
        })
        .cloned()
        .collect()
}

/// The columns and indexes of a table or materialized view.
fn indexed<'a>(side: Side<'a>, key: &ObjectKey) -> Result<(&'a [Column], &'a [Index]), DdlError> {
    match &find(side, key)?.body {
        Body::View(v) => Ok((&v.columns, &v.indexes)),
        _ => table_of(side, key).map(|t| (t.columns.as_slice(), t.indexes.as_slice())),
    }
}

struct Generator<'a> {
    w: Writer,
    left: Side<'a>,
    right: Side<'a>,
    options: DdlOptions,
    cockroach: bool,
    /// `ALTER SEQUENCE … OWNED BY` for created sequences, run last.
    owned: Vec<SchemaStatement>,
    replaced: HashSet<ObjectKey>,
    rekeyed: HashSet<ObjectKey>,
    /// Tables with the indexes and unique constraints that go before any column is altered.
    dropped: HashSet<(ObjectKey, String)>,
    /// Where each new enum value is added, and its literal.
    added: Vec<(usize, String)>,
    /// Range types replaced by dropping them first: there is nothing left to drop after.
    replaced_types: Vec<ObjectKey>,
    /// What is dropped and created: its comment, owner and privileges are written with it.
    made_again: HashSet<ObjectKey>,
    released: HashSet<ObjectKey>,
    /// Triggers of partitions that go with a statement about something else.
    dropped_along: HashSet<ObjectKey>,
}

impl Generator<'_> {
    fn unsupported(object: &str, reason: impl Into<String>) -> DdlError {
        DdlError::Unsupported {
            object: object.to_owned(),
            reason: reason.into(),
        }
    }

    fn change(&mut self, change: &Change) -> Result<(), DdlError> {
        match (&change.object, &change.kind) {
            (Subject::Schema(name), ChangeKind::Create) => self.create_schema(name),
            (Subject::Schema(name), ChangeKind::Drop) => self.drop("SCHEMA", None, name, change),
            (Subject::Schema(name), ChangeKind::Alter(ops)) => self.alter_schema(name, ops),
            (Subject::Object(key), ChangeKind::Create) => self.create(key),
            (Subject::Object(key), ChangeKind::Drop) => {
                if self.replaced.contains(key) {
                    return Ok(());
                }
                if matches!(
                    key.kind,
                    ObjectKind::Function
                        | ObjectKind::Procedure
                        | ObjectKind::Trigger
                        | ObjectKind::Rule
                        | ObjectKind::Policy
                ) {
                    return self.drop_code(key, &change.destructive);
                }
                let noun = match key.kind {
                    ObjectKind::Table | ObjectKind::PartitionedTable => "TABLE",
                    ObjectKind::View => "VIEW",
                    ObjectKind::MaterializedView => "MATERIALIZED VIEW",
                    ObjectKind::Sequence => "SEQUENCE",
                    ObjectKind::Type => "TYPE",
                    ObjectKind::Domain => "DOMAIN",
                    // Extensions are named without a schema.
                    ObjectKind::Extension => {
                        return self.drop("EXTENSION", None, &key.name, change);
                    }
                    other => {
                        return Err(Self::unsupported(
                            &key.name,
                            format!("a {} cannot be dropped here yet", other.label()),
                        ));
                    }
                };
                self.drop(noun, Some(&key.schema), &key.name, change)
            }
            (Subject::Object(key), ChangeKind::Alter(ops)) => {
                for op in ops {
                    self.alter(key, op, change)?;
                }
                Ok(())
            }
        }
    }

    fn create_schema(&mut self, name: &str) -> Result<(), DdlError> {
        let guard = if self.options.if_not_exists {
            "IF NOT EXISTS "
        } else {
            ""
        };
        let quoted = self.w.quote(name)?;
        self.w.push(format!("CREATE SCHEMA {guard}{quoted}"), name);
        let owner = self.right.model.schema(name).and_then(|s| s.owner.clone());
        if let Some(owner) = owner.filter(|_| self.options.owners) {
            let owner = self.w.quote(&owner)?;
            self.w
                .push(format!("ALTER SCHEMA {quoted} OWNER TO {owner}"), name);
        }
        if self.options.grants {
            let grants = self.right.model.schema(name).map(|s| s.grants.clone());
            self.grants("SCHEMA", &quoted, &[], &grants.unwrap_or_default(), name)?;
        }
        Ok(())
    }

    fn alter_schema(&mut self, name: &str, ops: &[AlterOp]) -> Result<(), DdlError> {
        let missing = || DdlError::Missing {
            object: name.to_owned(),
        };
        let (left, right) = (self.left.model, self.right.model);
        let old = left.schema(name).ok_or_else(missing)?;
        let new = right.schema(name).ok_or_else(missing)?;
        let quoted = self.w.quote(name)?;
        for op in ops {
            match op {
                AlterOp::Owner => {
                    if let Some(owner) = new.owner.as_ref().filter(|_| self.options.owners) {
                        let owner = self.w.quote(owner)?;
                        self.w
                            .push(format!("ALTER SCHEMA {quoted} OWNER TO {owner}"), name);
                    }
                }
                AlterOp::Grants => {
                    self.grants("SCHEMA", &quoted, &old.grants, &new.grants, name)?
                }
                _ => return Err(Self::unsupported(name, "schemas are not altered that way")),
            }
        }
        Ok(())
    }

    fn drop(
        &mut self,
        noun: &str,
        schema: Option<&str>,
        name: &str,
        change: &Change,
    ) -> Result<(), DdlError> {
        let (qualified, object) = match schema {
            Some(s) => (self.w.qualified(s, name)?, format!("{s}.{name}")),
            None => (self.w.quote(name)?, name.to_owned()),
        };
        let guard = if self.options.if_exists {
            "IF EXISTS "
        } else {
            ""
        };
        let cascade = if self.options.cascade { " CASCADE" } else { "" };
        self.w.push_destructive(
            format!("DROP {noun} {guard}{qualified}{cascade}"),
            &object,
            &change.destructive,
        );
        Ok(())
    }

    fn create(&mut self, key: &ObjectKey) -> Result<(), DdlError> {
        let object = find(self.right, key)?;
        let qualified = self.w.qualified(&key.schema, &key.name)?;
        let name = format!("{}.{}", key.schema, key.name);
        let noun = match &object.body {
            Body::Table(t) => {
                self.create_table(key, t)?;
                "TABLE"
            }
            Body::View(v) => {
                let materialized = key.kind == ObjectKind::MaterializedView;
                self.create_view(key, v, materialized)?;
                if materialized {
                    "MATERIALIZED VIEW"
                } else {
                    "VIEW"
                }
            }
            Body::Sequence(q) => {
                self.create_sequence(key, q)?;
                "SEQUENCE"
            }
            Body::Type(_) => {
                self.create_type(key, object)?;
                "TYPE"
            }
            Body::Domain(_) => {
                self.create_type(key, object)?;
                "DOMAIN"
            }
            // Its comment and owner are the extension's own business.
            Body::Generic(_) if key.kind == ObjectKind::Extension => {
                return self.create_type(key, object);
            }
            Body::Routine(_) if !code::noun(key.kind).is_empty() => {
                self.create_code(key, object)?;
                code::noun(key.kind)
            }
            Body::Trigger(_) => {
                self.create_code(key, object)?;
                code::noun(key.kind)
            }
            Body::Generic(_) if matches!(key.kind, ObjectKind::Rule | ObjectKind::Policy) => {
                self.create_code(key, object)?;
                code::noun(key.kind)
            }
            _ => {
                return Err(Self::unsupported(
                    &name,
                    format!("a {} cannot be created here yet", key.kind.label()),
                ));
            }
        };
        self.describe(key, noun, qualified, object)
    }

    /// The comment, owner and privileges of an object that was just created. `CREATE OR REPLACE
    /// VIEW` leaves the ones the view had, so there the difference is written.
    fn describe(
        &mut self,
        key: &ObjectKey,
        noun: &str,
        qualified: String,
        object: &Object,
    ) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let attached = matches!(
            key.kind,
            ObjectKind::Trigger | ObjectKind::Rule | ObjectKind::Policy
        );
        let target = if attached || matches!(object.body, Body::Routine(_)) {
            self.target(key, object)?
        } else {
            qualified
        };
        let kept = if self.replaced.contains(key) {
            Some(find(self.left, key)?)
        } else {
            None
        };
        let comment = object.meta.comment.as_deref();
        if comment.is_some() || kept.is_some_and(|o| o.meta.comment.is_some()) {
            self.comment(noun, &target, comment, &name);
        }
        let owner = object.meta.owner.as_ref().filter(|_| !attached);
        if let Some(owner) = owner.filter(|_| self.options.owners) {
            let owner = self.w.quote(owner)?;
            self.w
                .push(format!("ALTER {noun} {target} OWNER TO {owner}"), &name);
        }
        let had = kept.map_or_else(|| code::built_in(key.kind), |o| o.meta.grants.clone());
        self.new_grants(key, object, &had)
    }

    fn comment(&mut self, noun: &str, target: &str, comment: Option<&str>, object: &str) {
        let text = comment.map_or_else(|| "NULL".to_owned(), saveslot_core::sql_literal);
        // Not formatted: the formatter has nothing to lay out, and a comment is data.
        self.w.out.push(SchemaStatement::new(
            format!("COMMENT ON {noun} {target} IS {text}"),
            object,
        ));
    }

    /// CockroachDB's `integer` is `int8`, while it reports `int4` columns as `integer`.
    fn type_name(&self, t: &str) -> String {
        match (self.cockroach, t) {
            (true, "integer") => "int4".to_owned(),
            (true, "integer[]") => "int4[]".to_owned(),
            _ => t.to_owned(),
        }
    }

    fn sequence_options(&self, o: &SequenceOptions, identity: bool) -> Vec<String> {
        let mut out = vec![
            format!("INCREMENT BY {}", o.increment),
            format!("MINVALUE {}", o.min),
            format!("MAXVALUE {}", o.max),
            format!("START WITH {}", o.start),
            format!("CACHE {}", o.cache.max(1)),
        ];
        if o.cycle {
            out.push("CYCLE".to_owned());
        } else if !self.cockroach && !identity {
            out.push("NO CYCLE".to_owned());
        }
        out
    }

    fn check_sequence(&self, o: &SequenceOptions, object: &str) -> Result<(), DdlError> {
        if self.cockroach && o.cycle {
            return Err(Self::unsupported(
                object,
                "CockroachDB has no cycling sequences",
            ));
        }
        Ok(())
    }

    fn create_sequence(&mut self, key: &ObjectKey, q: &SequenceBody) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        self.check_sequence(&q.options, &name)?;
        let qualified = self.w.qualified(&key.schema, &key.name)?;
        let guard = if self.options.if_not_exists {
            "IF NOT EXISTS "
        } else {
            ""
        };
        let kind = match self.type_name(&q.options.data_type) {
            t if t.is_empty() => String::new(),
            t => format!(" AS {t}"),
        };
        self.w.push(
            format!(
                "CREATE SEQUENCE {guard}{qualified}{kind} {}",
                self.sequence_options(&q.options, false).join(" ")
            ),
            &name,
        );
        if let Some((schema, table, column)) = &q.owned_by {
            let target = format!(
                "{}.{}",
                self.w.qualified(schema, table)?,
                self.w.quote(column)?
            );
            self.owned.push(self.w.statement(
                &format!("ALTER SEQUENCE {qualified} OWNED BY {target}"),
                &name,
            ));
        }
        Ok(())
    }

    fn identity_clause(&self, c: &Column, object: &str) -> Result<String, DdlError> {
        let Some(identity) = &c.identity else {
            return Ok(String::new());
        };
        let when = if identity.always {
            "ALWAYS"
        } else {
            "BY DEFAULT"
        };
        let options = match &identity.sequence {
            Some(o) => {
                self.check_sequence(o, object)?;
                format!(" ({})", self.sequence_options(o, true).join(" "))
            }
            None => String::new(),
        };
        Ok(format!("GENERATED {when} AS IDENTITY{options}"))
    }

    fn column_definition(&self, c: &Column, object: &str) -> Result<String, DdlError> {
        let mut out = format!(
            "{} {}",
            self.w.quote(&c.name)?,
            self.type_name(&c.type_name)
        );
        if let Some(collation) = &c.collation {
            out.push_str(&format!(" COLLATE {}", self.w.quote(collation)?));
        }
        if let Some(g) = &c.generated {
            let storage = if g.stored { "STORED" } else { "VIRTUAL" };
            out.push_str(&format!(" GENERATED ALWAYS AS ({}) {storage}", g.expr));
        } else if c.identity.is_some() {
            out.push(' ');
            out.push_str(&self.identity_clause(c, object)?);
        } else if let Some(default) = &c.default {
            out.push_str(&format!(" DEFAULT {default}"));
        }
        if !c.nullable {
            out.push_str(" NOT NULL");
        }
        Ok(out)
    }

    /// `CONSTRAINT name …`, built from the fields so that a constraint made in a form, which has
    /// no definition text, is written the same way as one read from a server.
    fn constraint_clause(
        &self,
        t: &TableBody,
        c: &Constraint,
        object: &str,
    ) -> Result<String, DdlError> {
        let body = match c.kind {
            ConstraintKind::PrimaryKey | ConstraintKind::Unique => {
                let index = backing(t, c);
                let primary = c.kind == ConstraintKind::PrimaryKey;
                let mut out = String::from(if primary { "PRIMARY KEY" } else { "UNIQUE" });
                if index.is_some_and(|i| i.nulls_not_distinct) {
                    out.push_str(" NULLS NOT DISTINCT");
                }
                let keys = c
                    .columns
                    .iter()
                    .map(|name| {
                        let mut key = self.w.quote(name)?;
                        let descending = self.cockroach
                            && index.is_some_and(|i| {
                                i.keys.iter().any(|k| k.expr == *name && k.descending)
                            });
                        if descending {
                            key.push_str(" DESC");
                        }
                        Ok(key)
                    })
                    .collect::<Result<Vec<_>, DdlError>>()?;
                out.push_str(&format!(" ({})", keys.join(", ")));
                if let Some(i) = index {
                    if let Some(buckets) = i.hash_buckets {
                        out.push_str(&format!(" USING HASH WITH (bucket_count={buckets})"));
                    }
                    if !i.include.is_empty() {
                        out.push_str(&format!(" INCLUDE ({})", self.w.list(&i.include)?));
                    }
                }
                if c.deferrable {
                    out.push_str(" DEFERRABLE");
                    if c.initially_deferred {
                        out.push_str(" INITIALLY DEFERRED");
                    }
                }
                out
            }
            ConstraintKind::ForeignKey => {
                let Some(f) = &c.foreign else {
                    return Err(Self::unsupported(object, "the foreign key has no target"));
                };
                format!(
                    "FOREIGN KEY ({}) REFERENCES {} ({}){}",
                    self.w.list(&c.columns)?,
                    self.w.qualified(&f.schema, &f.table)?,
                    self.w.list(&f.columns)?,
                    reference_tail(c, f),
                )
            }
            ConstraintKind::Check => {
                let Some(expr) = check_expression(c) else {
                    return Err(Self::unsupported(object, "the check has no expression"));
                };
                format!("CHECK ({expr})")
            }
            // Exclusion constraints have no structured form: the server's own text is used.
            ConstraintKind::Exclusion => {
                if c.definition.is_empty() {
                    return Err(Self::unsupported(
                        object,
                        "an exclusion constraint needs its definition",
                    ));
                }
                c.definition.clone()
            }
        };
        let not_valid = if !c.validated && !body.ends_with("NOT VALID") {
            " NOT VALID"
        } else {
            ""
        };
        Ok(format!(
            "CONSTRAINT {} {body}{not_valid}",
            self.w.quote(&c.name)?
        ))
    }

    fn create_table(&mut self, key: &ObjectKey, t: &TableBody) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let qualified = self.w.qualified(&key.schema, &key.name)?;
        let partition = t.partition.as_ref();
        let parent = partition.and_then(|p| Some((p.parent.as_ref()?, p.bound.as_deref()?)));
        let guard = if self.options.if_not_exists {
            "IF NOT EXISTS "
        } else {
            ""
        };
        let unlogged = if t.unlogged { "UNLOGGED " } else { "" };
        let mut sql = format!("CREATE {unlogged}TABLE {guard}{qualified}");
        // Constraints NOT VALID cannot be declared with the table on every server.
        let mut later = Vec::new();
        if let Some(((schema, table), bound)) = parent {
            sql.push_str(&format!(
                " PARTITION OF {} {bound}",
                self.w.qualified(schema, table)?
            ));
        } else {
            let mut lines = Vec::new();
            for c in t.columns.iter().filter(|c| !c.hidden) {
                lines.push(self.column_definition(c, &name)?);
            }
            for c in crate::diff::constraints(t, false) {
                if c.kind == ConstraintKind::ForeignKey {
                    continue;
                }
                if !c.validated {
                    later.push(c);
                    continue;
                }
                lines.push(self.constraint_clause(t, c, &name)?);
            }
            if self.cockroach {
                for family in &t.families {
                    lines.push(format!(
                        "FAMILY {} ({})",
                        self.w.quote(&family.name)?,
                        self.w.list(&family.columns)?
                    ));
                }
            }
            sql.push_str(&format!(" ({})", lines.join(", ")));
        }
        if let Some((strategy, key)) =
            partition.and_then(|p| p.strategy.as_deref().zip(p.key.as_deref()))
        {
            sql.push_str(&format!(
                " PARTITION BY {} {key}",
                strategy.to_ascii_uppercase()
            ));
        }
        if !t.storage.is_empty() {
            sql.push_str(&format!(" WITH ({})", t.storage.join(", ")));
        }
        if let Some(tablespace) = &t.tablespace {
            sql.push_str(&format!(" TABLESPACE {}", self.w.quote(tablespace)?));
        }
        self.w.push(sql, &name);
        // What a partition declares itself, beyond what its parent gives it.
        if parent.is_some() {
            for c in crate::diff::constraints(t, false) {
                if c.kind != ConstraintKind::ForeignKey && !t.inherited.contains(&c.name) {
                    later.push(c);
                }
            }
        }
        for c in later {
            let clause = self.constraint_clause(t, c, &name)?;
            self.w
                .push(format!("ALTER TABLE {qualified} ADD {clause}"), &name);
        }
        // Unique constraints are declared above, so nothing is folded here.
        for i in plain_indexes(t, false, self.left.engine) {
            if parent.is_none() || !t.inherited.contains(&i.name) {
                self.create_index(key, &t.columns, i, false, &None)?;
            }
        }
        if t.row_security {
            self.w.push(
                format!("ALTER TABLE {qualified} ENABLE ROW LEVEL SECURITY"),
                &name,
            );
        }
        if t.force_row_security {
            self.w.push(
                format!("ALTER TABLE {qualified} FORCE ROW LEVEL SECURITY"),
                &name,
            );
        }
        for c in t.columns.iter().filter(|c| !c.hidden) {
            if let Some(comment) = &c.comment {
                let target = format!("{qualified}.{}", self.w.quote(&c.name)?);
                self.comment("COLUMN", &target, Some(comment), &name);
            }
        }
        Ok(())
    }

    fn index_key(&self, columns: &[Column], k: &IndexKey) -> Result<String, DdlError> {
        let mut out = key_text(&self.w, columns, &k.expr)?;
        if let Some(collation) = &k.collation {
            out.push_str(&format!(" COLLATE {}", self.w.quote(collation)?));
        }
        if let Some(opclass) = &k.opclass {
            out.push_str(&format!(" {opclass}"));
        }
        if k.descending {
            out.push_str(" DESC");
        }
        match k.nulls_first {
            Some(true) => out.push_str(" NULLS FIRST"),
            Some(false) => out.push_str(" NULLS LAST"),
            None => {}
        }
        Ok(out)
    }

    /// `existing` indexes may be built `CONCURRENTLY`; those of a new table never are.
    fn create_index(
        &mut self,
        key: &ObjectKey,
        columns: &[Column],
        i: &Index,
        existing: bool,
        destructive: &Option<String>,
    ) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let concurrently = existing && self.options.concurrently && !self.cockroach;
        let mut sql = String::from("CREATE ");
        if i.unique {
            sql.push_str("UNIQUE ");
        }
        sql.push_str("INDEX ");
        if concurrently {
            sql.push_str("CONCURRENTLY ");
        }
        if self.options.if_not_exists {
            sql.push_str("IF NOT EXISTS ");
        }
        sql.push_str(&format!(
            "{} ON {}",
            self.w.quote(&i.name)?,
            self.w.qualified(&key.schema, &key.name)?
        ));
        let method = i.method.as_str();
        if !matches!(method, "" | "btree" | "prefix") {
            sql.push_str(&format!(" USING {method}"));
        }
        let keys = i
            .keys
            .iter()
            .map(|k| self.index_key(columns, k))
            .collect::<Result<Vec<_>, _>>()?;
        sql.push_str(&format!(" ({})", keys.join(", ")));
        if let Some(buckets) = i.hash_buckets {
            sql.push_str(&format!(" USING HASH WITH (bucket_count={buckets})"));
        }
        if !i.include.is_empty() {
            sql.push_str(&format!(" INCLUDE ({})", self.w.list(&i.include)?));
        }
        if i.nulls_not_distinct {
            sql.push_str(" NULLS NOT DISTINCT");
        }
        if let Some(predicate) = &i.predicate {
            sql.push_str(&format!(" WHERE {predicate}"));
        }
        let mut statement = self.w.statement(&sql, &name);
        statement.destructive = destructive.clone();
        if concurrently {
            statement.placement = Placement::Alone;
        }
        self.w.out.push(statement);
        Ok(())
    }

    fn create_view(
        &mut self,
        key: &ObjectKey,
        v: &ViewBody,
        materialized: bool,
    ) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let qualified = self.w.qualified(&key.schema, &key.name)?;
        let Some(definition) = &v.definition else {
            return Err(Self::unsupported(&name, "the view's text was not read"));
        };
        let body = view_query(definition);
        let replace = if self.replaced.contains(key) {
            "OR REPLACE "
        } else {
            ""
        };
        let kind = if materialized {
            "MATERIALIZED VIEW"
        } else {
            "VIEW"
        };
        let mut sql = format!("CREATE {replace}{kind} {qualified}");
        if v.security_barrier {
            sql.push_str(" WITH (security_barrier = true)");
        }
        if !v.storage.is_empty() {
            sql.push_str(&format!(" WITH ({})", v.storage.join(", ")));
        }
        if let Some(tablespace) = &v.tablespace {
            sql.push_str(&format!(" TABLESPACE {}", self.w.quote(tablespace)?));
        }
        sql.push_str(&format!(" AS {body}"));
        if let Some(option) = &v.check_option {
            sql.push_str(&format!(
                " WITH {} CHECK OPTION",
                option.to_ascii_uppercase()
            ));
        }
        let empty = materialized && self.options.no_data;
        if empty {
            if self.cockroach && !v.indexes.is_empty() {
                return Err(Self::unsupported(
                    &name,
                    "CockroachDB cannot index a materialized view that has no data",
                ));
            }
            sql.push_str(" WITH NO DATA");
        }
        self.w.push(sql, &name);
        if materialized {
            for i in &v.indexes {
                self.create_index(key, &v.columns, i, false, &None)?;
            }
        }
        Ok(())
    }

    fn alter(&mut self, key: &ObjectKey, op: &AlterOp, change: &Change) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let qualified = self.w.qualified(&key.schema, &key.name)?;
        let risk = &change.destructive;
        let table = format!("ALTER TABLE {qualified}");
        match op {
            AlterOp::AddColumn(column) => {
                let t = table_of(self.right, key)?;
                let c = column_of(t, column, &name)?;
                let definition = self.column_definition(c, &name)?;
                self.w
                    .push_destructive(format!("{table} ADD COLUMN {definition}"), &name, risk);
                if let Some(comment) = &c.comment {
                    let target = format!("{qualified}.{}", self.w.quote(column)?);
                    self.comment("COLUMN", &target, Some(comment), &name);
                }
            }
            AlterOp::DropColumn(column) => {
                let column = self.w.quote(column)?;
                // Only what is ticked goes: a table that inherits the column keeps it (ADR-098).
                let only = if !self.cockroach && may_have_heirs(self.left.model, key) {
                    "ONLY "
                } else {
                    ""
                };
                let sql = format!("ALTER TABLE {only}{qualified} DROP COLUMN {column}");
                self.w.push_destructive(sql, &name, risk);
            }
            AlterOp::AlterColumn {
                name: column,
                changes,
            } => self.alter_column(key, column, changes, risk)?,
            AlterOp::ReorderColumns => {
                return Err(Self::unsupported(
                    &name,
                    "columns cannot be reordered without recreating the table",
                ));
            }
            AlterOp::AddConstraint(constraint) => {
                let t = table_of(self.right, key)?;
                let c = t
                    .constraints
                    .iter()
                    .find(|c| c.name == *constraint)
                    .ok_or_else(|| DdlError::Missing {
                        object: format!("{name}.{constraint}"),
                    })?;
                if c.kind == ConstraintKind::PrimaryKey && self.rekeyed.contains(key) {
                    return Ok(());
                }
                let clause = self.constraint_clause(t, c, &name)?;
                self.w
                    .push_destructive(format!("{table} ADD {clause}"), &name, risk);
            }
            AlterOp::DropConstraint(constraint) => {
                self.drop_constraint(key, constraint, &table, risk)?;
            }
            // A materialized view that is made again is written with its indexes.
            AlterOp::AddIndex(_) | AlterOp::DropIndex(_)
                if key.kind == ObjectKind::MaterializedView && self.made_again.contains(key) => {}
            AlterOp::AddIndex(index) => {
                let (columns, indexes) = indexed(self.right, key)?;
                let i =
                    indexes
                        .iter()
                        .find(|i| i.name == *index)
                        .ok_or_else(|| DdlError::Missing {
                            object: format!("{name}.{index}"),
                        })?;
                self.create_index(key, columns, i, true, risk)?;
            }
            AlterOp::DropIndex(index) => {
                let guard = if self.options.if_exists {
                    "IF EXISTS "
                } else {
                    ""
                };
                if self.cockroach {
                    let unique = indexed(self.left, key)?
                        .1
                        .iter()
                        .any(|i| i.name == *index && i.unique);
                    // A unique index also backs a constraint, which only `CASCADE` removes.
                    let cascade = if unique { " CASCADE" } else { "" };
                    // Not formatted: `table@index` is one name to CockroachDB.
                    let sql = format!(
                        "DROP INDEX {guard}{qualified}@{}{cascade}",
                        self.w.quote(index)?
                    );
                    let mut statement = SchemaStatement::new(sql, &name);
                    statement.destructive = risk.clone();
                    self.w.out.push(statement);
                } else {
                    let index = self.w.qualified(&key.schema, index)?;
                    self.w
                        .push_destructive(format!("DROP INDEX {guard}{index}"), &name, risk);
                }
            }
            AlterOp::TableOptions => self.table_options(key, &table)?,
            AlterOp::AddValue { label, before } => {
                self.add_value(key, label, before.as_deref())?;
            }
            AlterOp::Attributes => self.alter_attributes(key)?,
            AlterOp::Domain => self.alter_domain(key, risk)?,
            AlterOp::ReplaceType => self.replace_type(key, risk)?,
            AlterOp::DropReplaced => self.drop_replaced(key)?,
            AlterOp::ExtensionVersion => self.update_extension(key)?,
            AlterOp::AttachPartition => self.move_partition(key, true, risk)?,
            AlterOp::DetachPartition => self.move_partition(key, false, risk)?,
            AlterOp::SequenceOptions => self.alter_sequence(key)?,
            AlterOp::ReleaseSequence => self
                .w
                .push(format!("ALTER SEQUENCE {qualified} OWNED BY NONE"), &name),
            AlterOp::Comment | AlterOp::Owner | AlterOp::Grants
                if self.made_again.contains(key) => {}
            AlterOp::Replace => self.replace_routine(key)?,
            AlterOp::Comment => {
                let (noun, target) = self.named(key)?;
                let comment = find(self.right, key)?.meta.comment.clone();
                self.comment(noun, &target, comment.as_deref(), &name);
            }
            AlterOp::Owner => {
                if !self.options.owners {
                    return Ok(());
                }
                let (noun, target) = self.named(key)?;
                let Some(owner) = find(self.right, key)?.meta.owner.clone() else {
                    return Ok(());
                };
                let owner = self.w.quote(&owner)?;
                self.w
                    .push(format!("ALTER {noun} {target} OWNER TO {owner}"), &name);
            }
            AlterOp::Grants => {
                let Some(noun) = self.grant_noun(key.kind) else {
                    return Err(Self::unsupported(&name, "it takes no privileges"));
                };
                let (old, new) = (find(self.left, key)?, find(self.right, key)?);
                let target = self.target(key, new)?;
                let others = |o: &Object| {
                    let mut grants = o.meta.grants.clone();
                    grants.retain(|g| Some(&g.grantee) != new.meta.owner.as_ref());
                    grants
                };
                self.grants(noun, &target, &others(old), &others(new), &name)?;
            }
        }
        Ok(())
    }

    /// What `COMMENT ON` and `ALTER … OWNER TO` call an object, and how they name it.
    fn named(&self, key: &ObjectKey) -> Result<(&'static str, String), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let noun = match code::noun(key.kind) {
            "" => noun_of(key, &name)?,
            noun => noun,
        };
        Ok((noun, self.target(key, find(self.right, key)?)?))
    }

    fn drop_constraint(
        &mut self,
        key: &ObjectKey,
        constraint: &str,
        table: &str,
        risk: &Option<String>,
    ) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let kind = table_of(self.left, key)?
            .constraints
            .iter()
            .find(|c| c.name == constraint)
            .map(|c| c.kind)
            .ok_or_else(|| DdlError::Missing {
                object: format!("{name}.{constraint}"),
            })?;
        let quoted = self.w.quote(constraint)?;
        if self.cockroach && kind == ConstraintKind::PrimaryKey {
            if !self.rekeyed.contains(key) {
                return Err(Self::unsupported(
                    &name,
                    "CockroachDB cannot drop a primary key without adding another",
                ));
            }
            let t = table_of(self.right, key)?;
            let new = t
                .constraints
                .iter()
                .find(|c| c.kind == ConstraintKind::PrimaryKey)
                .ok_or_else(|| DdlError::Missing {
                    object: format!("{name} primary key"),
                })?;
            let clause = self.constraint_clause(t, new, &name)?;
            self.w.push_destructive(
                format!("{table} DROP CONSTRAINT {quoted}, ADD {clause}"),
                &name,
                risk,
            );
            return Ok(());
        }
        self.w
            .push_destructive(format!("{table} DROP CONSTRAINT {quoted}"), &name, risk);
        Ok(())
    }

    /// CockroachDB refuses `ALTER COLUMN … TYPE … USING` (0A000) on a primary key column, and
    /// before 26.4 on a column of any index. Said here, before anything runs: it commits each
    /// statement by itself, so the ones before the refused one would stay applied.
    fn check_retype(&self, key: &ObjectKey, column: &str) -> Result<(), DdlError> {
        if !self.cockroach {
            return Ok(());
        }
        let name = format!("{}.{}", key.schema, key.name);
        let (old, new) = (table_of(self.left, key)?, table_of(self.right, key)?);
        let keyed = |t: &TableBody| {
            t.constraints.iter().any(|c| {
                c.kind == ConstraintKind::PrimaryKey && c.columns.iter().any(|n| n == column)
            })
        };
        if keyed(old) && keyed(new) {
            return Err(Self::unsupported(
                &name,
                format!(
                    "CockroachDB cannot change the type of {column}, which is in the primary key. \
                     Create a new table with the type you want and copy the rows into it."
                ),
            ));
        }
        if !self.options.fixed_indexed_types {
            return Ok(());
        }
        let unique = old
            .constraints
            .iter()
            .filter(|c| c.kind == ConstraintKind::Unique && c.columns.iter().any(|n| n == column));
        let indexed = old.indexes.iter().filter(|i| {
            !i.primary
                && i.keys
                    .iter()
                    .any(|k| k.expr == column || self.w.quote(column).is_ok_and(|q| k.expr == q))
        });
        let stays = unique
            .map(|c| &c.name)
            .chain(indexed.map(|i| &i.name))
            .find(|n| !self.dropped.contains(&(key.clone(), (*n).clone())));
        match stays {
            Some(index) => Err(Self::unsupported(
                &name,
                format!(
                    "this CockroachDB version cannot change the type of {column} while the index \
                     {index} uses it. Drop the index, change the type, then create the index \
                     again. CockroachDB 26.4 and newer can do it in one step."
                ),
            )),
            None => Ok(()),
        }
    }

    fn alter_column(
        &mut self,
        key: &ObjectKey,
        column: &str,
        changes: &[ColumnChange],
        risk: &Option<String>,
    ) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let qualified = self.w.qualified(&key.schema, &key.name)?;
        let t = table_of(self.right, key)?;
        let old = column_of(table_of(self.left, key)?, column, &name)?;
        let new = column_of(t, column, &name)?;
        let quoted = self.w.quote(column)?;
        let table = format!("ALTER TABLE {qualified}");
        let alter = format!("{table} ALTER COLUMN {quoted}");
        let has = |c: ColumnChange| changes.contains(&c);

        // A generated column cannot be changed in place: it is replaced, and with it the indexes
        // and constraints the server drops along with the column.
        let regenerated = has(ColumnChange::Generated) && new.generated.is_some();
        if regenerated {
            let definition = self.column_definition(new, &name)?;
            self.w
                .push_destructive(format!("{table} DROP COLUMN {quoted}"), &name, risk);
            self.w
                .push(format!("{table} ADD COLUMN {definition}"), &name);
            let old_table = table_of(self.left, key)?;
            for c in crate::diff::constraints(t, false) {
                let unchanged = old_table.constraints.iter().any(|o| o.name == c.name);
                if unchanged && c.columns.iter().any(|n| n == column) {
                    let clause = self.constraint_clause(t, c, &name)?;
                    self.w.push(format!("{table} ADD {clause}"), &name);
                }
            }
            for i in plain_indexes(t, false, self.left.engine) {
                let unchanged = old_table.indexes.iter().any(|o| o.name == i.name);
                if unchanged && index_reads(i, column) {
                    self.create_index(key, &t.columns, i, false, &None)?;
                }
            }
        } else {
            if has(ColumnChange::Generated) {
                self.w.push(format!("{alter} DROP EXPRESSION"), &name);
            }
            let retype = has(ColumnChange::Type) || has(ColumnChange::Collation);
            // A default may not convert to the new type by itself, and identity excludes one.
            let becomes_identity = old.identity.is_none() && new.identity.is_some();
            let lift = old.default.is_some() && (retype || becomes_identity);
            if lift {
                self.w.push(format!("{alter} DROP DEFAULT"), &name);
            }
            if old.identity.is_some() && new.identity.is_none() {
                self.w.push(format!("{alter} DROP IDENTITY"), &name);
            }
            if retype {
                let kind = self.type_name(&new.type_name);
                let collate = match &new.collation {
                    Some(c) => format!(" COLLATE {}", self.w.quote(c)?),
                    None => String::new(),
                };
                let using = if has(ColumnChange::Type) && new.generated.is_none() {
                    self.check_retype(key, column)?;
                    let user = |side: Side<'_>, column: &str| {
                        side.model.schemas.iter().any(|s| {
                            s.objects.iter().any(|o| {
                                matches!(o.body, Body::Type(_) | Body::Domain(_))
                                    && uses_type(column, &s.name, &o.meta.name)
                            })
                        })
                    };
                    // A user type casts to and from text, not to most other types.
                    if user(self.left, &old.type_name) || user(self.right, &new.type_name) {
                        let array = if kind.ends_with("[]") { "[]" } else { "" };
                        format!(" USING {quoted}::text{array}::{kind}")
                    } else {
                        format!(" USING {}", conversion(&quoted, &old.type_name, &kind))
                    }
                } else {
                    String::new()
                };
                self.w.push_destructive(
                    format!("{alter} TYPE {kind}{collate}{using}"),
                    &name,
                    risk,
                );
            }
            if has(ColumnChange::Nullability) {
                let action = if new.nullable { "DROP" } else { "SET" };
                self.w.push_destructive(
                    format!("{alter} {action} NOT NULL"),
                    &name,
                    if new.nullable { &None } else { risk },
                );
            }
            if new.identity.is_none()
                && new.generated.is_none()
                && (has(ColumnChange::Default) || lift || old.identity.is_some())
            {
                match &new.default {
                    Some(d) => self.w.push(format!("{alter} SET DEFAULT {d}"), &name),
                    None if has(ColumnChange::Default) && !lift => {
                        self.w.push(format!("{alter} DROP DEFAULT"), &name);
                    }
                    None => {}
                }
            }
            if has(ColumnChange::Identity) && new.identity.is_some() {
                if becomes_identity {
                    let clause = self.identity_clause(new, &name)?;
                    self.w.push(format!("{alter} ADD {clause}"), &name);
                } else {
                    self.change_identity(&alter, new, &name)?;
                }
            }
        }
        if has(ColumnChange::Comment) || (regenerated && new.comment.is_some()) {
            let target = format!("{qualified}.{quoted}");
            self.comment("COLUMN", &target, new.comment.as_deref(), &name);
        }
        Ok(())
    }

    fn change_identity(&mut self, alter: &str, new: &Column, object: &str) -> Result<(), DdlError> {
        let Some(identity) = &new.identity else {
            return Ok(());
        };
        let when = if identity.always {
            "ALWAYS"
        } else {
            "BY DEFAULT"
        };
        let mut sql = format!("{alter} SET GENERATED {when}");
        if let Some(o) = &identity.sequence {
            self.check_sequence(o, object)?;
            for option in self.sequence_options(o, true) {
                sql.push_str(&format!(" SET {option}"));
            }
        }
        self.w.push(sql, object);
        Ok(())
    }

    fn table_options(&mut self, key: &ObjectKey, table: &str) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let (old, new) = (table_of(self.left, key)?, table_of(self.right, key)?);
        // Being a partition is not partitioning: that is attached and detached.
        let scheme = |t: &TableBody| {
            let p = t.partition.as_ref()?;
            Some((p.strategy.clone()?, p.key.clone()))
        };
        if scheme(old) != scheme(new) {
            return Err(Self::unsupported(
                &name,
                "partitioning cannot be changed in place",
            ));
        }
        if old.families != new.families {
            return Err(Self::unsupported(
                &name,
                "column families cannot be changed in place",
            ));
        }
        if old.unlogged != new.unlogged {
            let action = if new.unlogged { "UNLOGGED" } else { "LOGGED" };
            self.w.push(format!("{table} SET {action}"), &name);
        }
        let parameter = |o: &str| o.split('=').next().unwrap_or(o).to_owned();
        let set: Vec<_> = new
            .storage
            .iter()
            .filter(|o| !old.storage.contains(o))
            .cloned()
            .collect();
        if !set.is_empty() {
            self.w
                .push(format!("{table} SET ({})", set.join(", ")), &name);
        }
        let reset: Vec<_> = old
            .storage
            .iter()
            .map(|o| parameter(o))
            .filter(|p| new.storage.iter().all(|o| parameter(o) != *p))
            .collect();
        if !reset.is_empty() {
            self.w
                .push(format!("{table} RESET ({})", reset.join(", ")), &name);
        }
        if old.tablespace != new.tablespace {
            let tablespace = self
                .w
                .quote(new.tablespace.as_deref().unwrap_or("pg_default"))?;
            self.w
                .push(format!("{table} SET TABLESPACE {tablespace}"), &name);
        }
        if old.force_row_security != new.force_row_security {
            let force = if new.force_row_security {
                "FORCE"
            } else {
                "NO FORCE"
            };
            self.w
                .push(format!("{table} {force} ROW LEVEL SECURITY"), &name);
        }
        if old.row_security != new.row_security {
            let action = if new.row_security {
                "ENABLE"
            } else {
                "DISABLE"
            };
            self.w
                .push(format!("{table} {action} ROW LEVEL SECURITY"), &name);
        }
        Ok(())
    }

    fn alter_sequence(&mut self, key: &ObjectKey) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let qualified = self.w.qualified(&key.schema, &key.name)?;
        let body = |side| match &find(side, key)?.body {
            Body::Sequence(q) => Ok(q.clone()),
            _ => Err(DdlError::Missing {
                object: name.clone(),
            }),
        };
        let (mut old, new) = (body(self.left)?, body(self.right)?);
        if self.released.contains(key) {
            old.owned_by = None;
        }
        if old.options != new.options {
            self.check_sequence(&new.options, &name)?;
            let mut sql = format!("ALTER SEQUENCE {qualified}");
            if old.options.data_type != new.options.data_type && !new.options.data_type.is_empty() {
                sql.push_str(&format!(" AS {}", self.type_name(&new.options.data_type)));
            }
            sql.push(' ');
            sql.push_str(&self.sequence_options(&new.options, false).join(" "));
            self.w.push(sql, &name);
        }
        if old.owned_by != new.owned_by {
            let target = match &new.owned_by {
                Some((s, t, c)) => format!("{}.{}", self.w.qualified(s, t)?, self.w.quote(c)?),
                None => "NONE".to_owned(),
            };
            self.w.push(
                format!("ALTER SEQUENCE {qualified} OWNED BY {target}"),
                &name,
            );
        }
        Ok(())
    }
}

/// The expression that converts a column's values. Booleans and numbers have no direct cast in
/// either direction (except to `integer`), so they go by way of `int`.
fn conversion(column: &str, from: &str, to: &str) -> String {
    let number = |t: &str| {
        matches!(
            t,
            "smallint" | "integer" | "int4" | "bigint" | "numeric" | "real" | "double precision"
        )
    };
    if from == "boolean" && number(to) {
        format!("{column}::int::{to}")
    } else if number(from) && to == "boolean" {
        format!("{column} <> 0")
    } else {
        format!("{column}::{to}")
    }
}

fn noun_of(key: &ObjectKey, object: &str) -> Result<&'static str, DdlError> {
    Ok(match key.kind {
        ObjectKind::Table | ObjectKind::PartitionedTable => "TABLE",
        ObjectKind::View => "VIEW",
        ObjectKind::MaterializedView => "MATERIALIZED VIEW",
        ObjectKind::Sequence => "SEQUENCE",
        ObjectKind::Type => "TYPE",
        ObjectKind::Domain => "DOMAIN",
        other => {
            return Err(Generator::unsupported(
                object,
                format!("a {} cannot be altered here yet", other.label()),
            ));
        }
    })
}
