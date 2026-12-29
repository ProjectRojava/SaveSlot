//! SQLite (Phase 14f). What `ALTER TABLE` can do stays in place; every other change to a table is
//! the documented rebuild: a new table, the rows copied, the old one dropped, the new one renamed,
//! then its indexes, triggers and views again. Foreign keys are switched off outside the
//! transaction and checked inside it (ADR-060).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use saveslot_core::{EngineKind, Placement, SchemaStatement};
use saveslot_model::{Body, Column, ConstraintKind, ObjectKey, ObjectKind, TableBody, mentions};

use super::{
    DdlError, DdlOptions, Writer, backing, check_expression, column_of, find, key_text,
    reference_tail, table_of,
};
use crate::diff::{AlterOp, Change, ChangeKind, Side, Subject, constraints, plain_indexes};

/// `(schema, name)`.
type Name = (String, String);

pub(super) fn script(
    changes: &[Change],
    left: Side<'_>,
    right: Side<'_>,
    options: &DdlOptions,
) -> Result<Vec<SchemaStatement>, DdlError> {
    let mut g = Generator {
        w: Writer::new(EngineKind::Sqlite),
        left,
        right,
        options: *options,
    };
    g.script(changes)?;
    Ok(g.w.out)
}

struct Generator<'a> {
    w: Writer,
    left: Side<'a>,
    right: Side<'a>,
    options: DdlOptions,
}

fn name_of(key: &ObjectKey) -> Name {
    (key.schema.clone(), key.name.clone())
}

fn dotted(name: &Name) -> String {
    format!("{}.{}", name.0, name.1)
}

/// A default `ADD COLUMN` accepts: a constant, not `CURRENT_TIME` or an expression.
fn is_constant(default: &str) -> bool {
    let d = default.trim();
    d.parse::<f64>().is_ok()
        || (d.len() > 1 && d.starts_with('\'') && d.ends_with('\''))
        || (d.len() > 2 && d.starts_with(['x', 'X']) && d[1..].starts_with('\''))
        || ["null", "true", "false"]
            .iter()
            .any(|k| d.eq_ignore_ascii_case(k))
}

/// The stored text of a view or trigger, naming `schema` when it is not `main`: unqualified, it
/// would be created in `main`.
fn in_schema(sql: &str, schema: &str, quoted_schema: &str) -> String {
    let sql = sql.trim().trim_end_matches(';').trim_end();
    if schema == "main" {
        return sql.to_owned();
    }
    let tokens: Vec<_> = saveslot_core::sql::tokenize(sql)
        .into_iter()
        .filter(|t| {
            let text = &sql[t.range.clone()];
            !text.trim().is_empty() && !text.starts_with("--") && !text.starts_with("/*")
        })
        .collect();
    let skip = [
        "create",
        "temp",
        "temporary",
        "view",
        "trigger",
        "if",
        "not",
        "exists",
    ];
    let Some(at) = tokens.iter().position(|t| {
        !skip
            .iter()
            .any(|s| sql[t.range.clone()].eq_ignore_ascii_case(s))
    }) else {
        return sql.to_owned();
    };
    let qualified = tokens
        .get(at + 1)
        .is_some_and(|t| sql[t.range.clone()].starts_with('.'));
    if qualified {
        return sql.to_owned();
    }
    let start = tokens[at].range.start;
    format!("{}{quoted_schema}.{}", &sql[..start], &sql[start..])
}

impl<'a> Generator<'a> {
    fn unsupported(object: &str, reason: impl Into<String>) -> DdlError {
        DdlError::Unsupported {
            object: object.to_owned(),
            reason: reason.into(),
        }
    }

    fn script(&mut self, changes: &[Change]) -> Result<(), DdlError> {
        let mut created = HashSet::new();
        let mut dropped = HashSet::new();
        let mut altered: BTreeMap<ObjectKey, Vec<(&AlterOp, &Change)>> = BTreeMap::new();
        let mut dropped_views = BTreeSet::new();
        let mut created_views = BTreeSet::new();
        let mut created_triggers = BTreeSet::new();
        let mut dropped_triggers = Vec::new();
        for c in changes {
            let key = match &c.object {
                Subject::Object(k) => k,
                Subject::Schema(name) => {
                    return Err(Self::unsupported(
                        name,
                        "SQLite databases are attached, not created or dropped",
                    ));
                }
            };
            match (&c.kind, key.kind) {
                (ChangeKind::Create, ObjectKind::View) => {
                    created_views.insert(name_of(key));
                }
                (ChangeKind::Drop, ObjectKind::View) => {
                    dropped_views.insert(name_of(key));
                }
                (ChangeKind::Create, ObjectKind::Table) => {
                    created.insert(key.clone());
                }
                (ChangeKind::Drop, ObjectKind::Table) => {
                    dropped.insert(key.clone());
                }
                (ChangeKind::Alter(ops), ObjectKind::Table) => {
                    let list = altered.entry(key.clone()).or_default();
                    list.extend(ops.iter().map(|op| (op, c)));
                }
                (ChangeKind::Alter(_), ObjectKind::View) => {}
                (ChangeKind::Create, ObjectKind::Trigger) => {
                    created_triggers.insert(name_of(key));
                }
                (ChangeKind::Drop, ObjectKind::Trigger) => dropped_triggers.push((key, c)),
                (_, other) => {
                    return Err(Self::unsupported(
                        &key.name,
                        format!("a {} cannot be changed here", other.label()),
                    ));
                }
            }
        }
        // The foreign keys of a new table are part of it; those of a dropped one go with it.
        altered.retain(|k, _| !created.contains(k) && !dropped.contains(k));

        let mut rebuilt = BTreeSet::new();
        for (key, ops) in &altered {
            if self.needs_rebuild(key, ops)? {
                rebuilt.insert(key.clone());
            }
        }
        let checked = !rebuilt.is_empty() || !dropped.is_empty();

        // Views that read a rebuilt table (or a view that does) must be gone while it is renamed.
        let mut shaky: BTreeSet<Name> = rebuilt.iter().map(name_of).collect();
        shaky.extend(dropped_views.iter().cloned());
        let views = self.views(self.left);
        loop {
            let more: Vec<Name> = views
                .iter()
                .filter(|(name, text)| {
                    !shaky.contains(*name)
                        && shaky.iter().any(|s| s.0 == name.0 && mentions(text, &s.1))
                })
                .map(|(name, _)| (*name).clone())
                .collect();
            if more.is_empty() {
                break;
            }
            shaky.extend(more);
        }
        let dropping: BTreeSet<Name> = shaky
            .iter()
            .filter(|n| views.contains_key(*n))
            .cloned()
            .collect();
        let new_views = self.views(self.right);
        let creating: BTreeSet<Name> = created_views
            .iter()
            .chain(&dropping)
            .filter(|n| new_views.contains_key(*n))
            .cloned()
            .collect();

        if checked {
            self.pragma("off", Placement::Before);
        }
        for (key, c) in dropped_triggers {
            let guard = if self.options.if_exists {
                "IF EXISTS "
            } else {
                ""
            };
            let qualified = self.w.qualified(&key.schema, &key.name)?;
            self.w.push_destructive(
                format!("DROP TRIGGER {guard}{qualified}"),
                &dotted(&name_of(key)),
                &c.destructive,
            );
        }
        for name in order(&dropping, &views).into_iter().rev() {
            let qualified = self.w.qualified(&name.0, &name.1)?;
            let guard = if self.options.if_exists {
                "IF EXISTS "
            } else {
                ""
            };
            self.w
                .push(format!("DROP VIEW {guard}{qualified}"), &dotted(&name));
        }

        let mut done = HashSet::new();
        for c in changes {
            let Subject::Object(key) = &c.object else {
                continue;
            };
            match (&c.kind, key.kind) {
                (ChangeKind::Create, ObjectKind::Table) => self.create_table(key)?,
                (ChangeKind::Drop, ObjectKind::Table) => {
                    let name = dotted(&name_of(key));
                    let qualified = self.w.qualified(&key.schema, &key.name)?;
                    let guard = if self.options.if_exists {
                        "IF EXISTS "
                    } else {
                        ""
                    };
                    self.w.push_destructive(
                        format!("DROP TABLE {guard}{qualified}"),
                        &name,
                        &c.destructive,
                    );
                }
                (ChangeKind::Alter(ops), ObjectKind::Table) if altered.contains_key(key) => {
                    if rebuilt.contains(key) {
                        if done.insert(key.clone()) {
                            let risks: Vec<&str> = altered[key]
                                .iter()
                                .filter_map(|(_, c)| c.destructive.as_deref())
                                .collect();
                            let mut risks: Vec<String> =
                                risks.into_iter().map(str::to_owned).collect();
                            risks.dedup();
                            let risk = (!risks.is_empty()).then(|| risks.join("; "));
                            self.rebuild(key, &risk)?;
                        }
                    } else {
                        for op in ops {
                            self.in_place(key, op, c)?;
                        }
                    }
                }
                _ => {}
            }
        }

        for name in order(&creating, &new_views) {
            let text = &new_views[&name];
            let create = text
                .trim_start()
                .get(..6)
                .is_some_and(|s| s.eq_ignore_ascii_case("create"));
            let sql = if create {
                in_schema(text, &name.0, &self.w.quote(&name.0)?)
            } else {
                format!(
                    "CREATE VIEW {} AS {}",
                    self.w.qualified(&name.0, &name.1)?,
                    text.trim().trim_end_matches(';')
                )
            };
            // The stored text is kept as it is: it is the user's.
            self.w.out.push(SchemaStatement::new(sql, dotted(&name)));
        }

        // Triggers went with their tables and views; they are created again as they should be,
        // along with the new ones.
        let mut gone: BTreeSet<Name> = rebuilt.iter().map(name_of).collect();
        gone.extend(dropping.iter().filter(|n| creating.contains(*n)).cloned());
        gone.extend(created.iter().map(name_of));
        gone.extend(created_views.iter().cloned());
        self.triggers(&gone, &created_triggers)?;

        if checked {
            self.foreign_key_checks(&rebuilt, &dropped)?;
            self.pragma("on", Placement::After);
        }
        Ok(())
    }

    fn pragma(&mut self, state: &str, placement: Placement) {
        let mut statement =
            SchemaStatement::new(format!("PRAGMA foreign_keys = {state}"), "foreign keys");
        statement.placement = placement;
        self.w.out.push(statement);
    }

    fn views(&self, side: Side<'a>) -> BTreeMap<Name, String> {
        side.model
            .schemas
            .iter()
            .flat_map(|s| {
                s.objects.iter().filter_map(move |o| match &o.body {
                    Body::View(v) => {
                        Some(((s.name.clone(), o.meta.name.clone()), v.definition.clone()?))
                    }
                    _ => None,
                })
            })
            .collect()
    }

    /// Creates the right side's triggers that are in `new` or on a relation in `on`.
    fn triggers(&mut self, on: &BTreeSet<Name>, new: &BTreeSet<Name>) -> Result<(), DdlError> {
        let right = self.right;
        for schema in &right.model.schemas {
            for o in &schema.objects {
                let Body::Trigger(t) = &o.body else { continue };
                if !on.contains(&(schema.name.clone(), t.table.1.clone()))
                    && !new.contains(&(schema.name.clone(), o.meta.name.clone()))
                {
                    continue;
                }
                let name = format!("{}.{}", schema.name, o.meta.name);
                let Some(definition) = &t.definition else {
                    return Err(Self::unsupported(&name, "the trigger's text was not read"));
                };
                let quoted = self.w.quote(&schema.name)?;
                self.w.out.push(SchemaStatement::new(
                    in_schema(definition, &schema.name, &quoted),
                    name,
                ));
            }
        }
        Ok(())
    }

    /// Only the rebuilt tables and those that point at what changed: rows that were already
    /// broken elsewhere do not stop the change.
    fn foreign_key_checks(
        &mut self,
        rebuilt: &BTreeSet<ObjectKey>,
        dropped: &HashSet<ObjectKey>,
    ) -> Result<(), DdlError> {
        let touched: HashSet<Name> = rebuilt.iter().chain(dropped).map(name_of).collect();
        let right = self.right;
        for schema in &right.model.schemas {
            for o in &schema.objects {
                let Body::Table(t) = &o.body else { continue };
                let name = (schema.name.clone(), o.meta.name.clone());
                let points = t.constraints.iter().any(|c| {
                    c.foreign
                        .as_ref()
                        .is_some_and(|f| touched.contains(&(schema.name.clone(), f.table.clone())))
                });
                if !points && !touched.contains(&name) {
                    continue;
                }
                let mut check = SchemaStatement::new(
                    format!(
                        "PRAGMA {}.foreign_key_check({})",
                        self.w.quote(&name.0)?,
                        self.w.quote(&name.1)?
                    ),
                    dotted(&name),
                );
                check.must_return_nothing = true;
                self.w.out.push(check);
            }
        }
        Ok(())
    }

    fn needs_rebuild(
        &self,
        key: &ObjectKey,
        ops: &[(&AlterOp, &Change)],
    ) -> Result<bool, DdlError> {
        let name = dotted(&name_of(key));
        for (op, _) in ops {
            let in_place = match op {
                AlterOp::AddColumn(c) => {
                    let c = column_of(table_of(self.right, key)?, c, &name)?;
                    let default = c.default.as_deref();
                    c.identity.is_none()
                        && c.generated.as_ref().is_none_or(|g| !g.stored)
                        && default.is_none_or(is_constant)
                        && (c.nullable
                            || c.generated.is_some()
                            || default.is_some_and(|d| !d.eq_ignore_ascii_case("null")))
                }
                AlterOp::DropColumn(c) => !self.column_is_used(key, c)?,
                AlterOp::AddIndex(_) | AlterOp::DropIndex(_) => true,
                // SQLite stores neither.
                AlterOp::Comment | AlterOp::Owner | AlterOp::Grants => true,
                AlterOp::AlterColumn { .. }
                | AlterOp::ReorderColumns
                | AlterOp::AddConstraint(_)
                | AlterOp::DropConstraint(_)
                | AlterOp::TableOptions
                | AlterOp::SequenceOptions
                | AlterOp::ReleaseSequence => false,
                // SQLite has no types, extensions or partitions to differ in.
                AlterOp::AddValue { .. }
                | AlterOp::Attributes
                | AlterOp::Domain
                | AlterOp::ReplaceType
                | AlterOp::DropReplaced
                | AlterOp::ExtensionVersion
                | AlterOp::AttachPartition
                | AlterOp::DetachPartition
                | AlterOp::Replace => false,
            };
            if !in_place {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether `DROP COLUMN` would be refused: the column is part of a key, an index, an
    /// expression or a trigger.
    fn column_is_used(&self, key: &ObjectKey, column: &str) -> Result<bool, DdlError> {
        let t = table_of(self.left, key)?;
        let named = |list: &[String]| list.iter().any(|c| c.eq_ignore_ascii_case(column));
        let in_constraint = t.constraints.iter().any(|c| {
            named(&c.columns) || c.check_expr.as_deref().is_some_and(|e| mentions(e, column))
        });
        let in_index = t.indexes.iter().any(|i| {
            i.keys.iter().any(|k| mentions(&k.expr, column))
                || i.predicate.as_deref().is_some_and(|p| mentions(p, column))
        });
        let in_column = t.columns.iter().any(|c| {
            c.generated
                .as_ref()
                .is_some_and(|g| mentions(&g.expr, column))
        });
        let in_trigger = self.left.model.schema(&key.schema).is_some_and(|s| {
            s.objects.iter().any(|o| {
                matches!(&o.body, Body::Trigger(tr) if tr.table.1 == key.name
                    && tr.definition.as_deref().is_some_and(|d| mentions(d, column)))
            })
        });
        Ok(in_constraint || in_index || in_column || in_trigger)
    }

    fn in_place(&mut self, key: &ObjectKey, op: &AlterOp, change: &Change) -> Result<(), DdlError> {
        let name = dotted(&name_of(key));
        let qualified = self.w.qualified(&key.schema, &key.name)?;
        match op {
            AlterOp::AddColumn(column) => {
                let c = column_of(table_of(self.right, key)?, column, &name)?;
                let definition = self.column_definition(c, None)?;
                self.w.push_destructive(
                    format!("ALTER TABLE {qualified} ADD COLUMN {definition}"),
                    &name,
                    &change.destructive,
                );
            }
            AlterOp::DropColumn(column) => {
                let column = self.w.quote(column)?;
                self.w.push_destructive(
                    format!("ALTER TABLE {qualified} DROP COLUMN {column}"),
                    &name,
                    &change.destructive,
                );
            }
            AlterOp::AddIndex(index) => {
                let t = table_of(self.right, key)?;
                self.create_indexes(key, t, Some(index), &change.destructive)?;
            }
            AlterOp::DropIndex(index) => {
                let guard = if self.options.if_exists {
                    "IF EXISTS "
                } else {
                    ""
                };
                let index = self.w.qualified(&key.schema, index)?;
                self.w.push(format!("DROP INDEX {guard}{index}"), &name);
            }
            _ => {}
        }
        Ok(())
    }

    /// All plain indexes of `t`, or only `only`.
    fn create_indexes(
        &mut self,
        key: &ObjectKey,
        t: &TableBody,
        only: Option<&str>,
        destructive: &Option<String>,
    ) -> Result<(), DdlError> {
        let name = dotted(&name_of(key));
        for i in plain_indexes(t, false, EngineKind::Sqlite) {
            if only.is_some_and(|n| n != i.name) {
                continue;
            }
            let unique = if i.unique { "UNIQUE " } else { "" };
            let guard = if self.options.if_not_exists {
                "IF NOT EXISTS "
            } else {
                ""
            };
            let mut keys = Vec::with_capacity(i.keys.len());
            for k in &i.keys {
                let mut text = key_text(&self.w, &t.columns, &k.expr)?;
                if let Some(collation) = &k.collation {
                    text.push_str(&format!(" COLLATE {collation}"));
                }
                if k.descending {
                    text.push_str(" DESC");
                }
                keys.push(text);
            }
            // The schema goes on the index; its table is always in the same one.
            let mut sql = format!(
                "CREATE {unique}INDEX {guard}{} ON {} ({})",
                self.w.qualified(&key.schema, &i.name)?,
                self.w.quote(&key.name)?,
                keys.join(", ")
            );
            if let Some(predicate) = &i.predicate {
                sql.push_str(&format!(" WHERE {predicate}"));
            }
            self.w.push_destructive(sql, &name, destructive);
        }
        Ok(())
    }

    /// `inline_key` is the rest of a `PRIMARY KEY` written on the column.
    fn column_definition(&self, c: &Column, inline_key: Option<&str>) -> Result<String, DdlError> {
        let mut out = self.w.quote(&c.name)?;
        if c.identity.is_some() {
            return Err(Self::unsupported(
                &c.name,
                "SQLite has no identity columns; an INTEGER PRIMARY KEY numbers itself",
            ));
        }
        if !c.type_name.is_empty() {
            out.push_str(&format!(" {}", c.type_name));
        }
        if let Some(rest) = inline_key {
            out.push_str(&format!(" PRIMARY KEY {rest}"));
        }
        if let Some(collation) = &c.collation {
            out.push_str(&format!(" COLLATE {collation}"));
        }
        if let Some(g) = &c.generated {
            let storage = if g.stored { "STORED" } else { "VIRTUAL" };
            out.push_str(&format!(" GENERATED ALWAYS AS ({}) {storage}", g.expr));
        } else if let Some(default) = &c.default {
            let bare = is_constant(default) || default.to_ascii_uppercase().starts_with("CURRENT_");
            if bare {
                out.push_str(&format!(" DEFAULT {default}"));
            } else {
                out.push_str(&format!(" DEFAULT ({default})"));
            }
        }
        if !c.nullable {
            out.push_str(" NOT NULL");
        }
        Ok(out)
    }

    /// The `( … ) options` of a `CREATE TABLE` for `t`, which is (or will be) called `table`.
    fn table_body(&self, table: &str, t: &TableBody) -> Result<String, DdlError> {
        let visible: Vec<&Column> = t.columns.iter().filter(|c| !c.hidden).collect();
        let key = t
            .constraints
            .iter()
            .find(|c| c.kind == ConstraintKind::PrimaryKey);
        // `(column, what follows PRIMARY KEY)` of a key that must be written on its column.
        let inline: Option<(&str, &str)> = key.and_then(|k| {
            let [only] = k.columns.as_slice() else {
                return None;
            };
            if t.autoincrement {
                return Some((only.as_str(), "AUTOINCREMENT"));
            }
            // Written after the columns, a descending INTEGER key would become the rowid, and
            // the NULLs in it numbers.
            let integer = visible
                .iter()
                .any(|c| c.name == *only && c.type_name.eq_ignore_ascii_case("integer"));
            let descending = backing(t, k).is_some_and(|i| i.keys.iter().any(|key| key.descending));
            (integer && descending && !t.without_rowid).then_some((only.as_str(), "DESC"))
        });
        let mut lines = Vec::new();
        for c in &visible {
            let rest = inline.filter(|(n, _)| *n == c.name).map(|(_, rest)| rest);
            lines.push(self.column_definition(c, rest)?);
        }
        for c in constraints(t, false) {
            // Names SaveSlot or SQLite made up are left out, so the engine makes them again.
            let made_up = c.name.is_empty()
                || c.name.starts_with("sqlite_autoindex_")
                || (c.kind == ConstraintKind::PrimaryKey && c.name == format!("{table}_pkey"))
                || c.name
                    .strip_prefix(table)
                    .and_then(|n| n.strip_prefix("_fk").or_else(|| n.strip_prefix("_check")))
                    .is_some_and(|n| !n.is_empty() && n.chars().all(|d| d.is_ascii_digit()));
            let clause = match c.kind {
                ConstraintKind::PrimaryKey | ConstraintKind::Unique => {
                    if c.kind == ConstraintKind::PrimaryKey && inline.is_some() {
                        continue;
                    }
                    let index = backing(t, c);
                    let mut keys = Vec::new();
                    for name in &c.columns {
                        let mut key = self.w.quote(name)?;
                        if index
                            .is_some_and(|i| i.keys.iter().any(|k| k.expr == *name && k.descending))
                        {
                            key.push_str(" DESC");
                        }
                        keys.push(key);
                    }
                    let word = if c.kind == ConstraintKind::PrimaryKey {
                        "PRIMARY KEY"
                    } else {
                        "UNIQUE"
                    };
                    format!("{word} ({})", keys.join(", "))
                }
                ConstraintKind::ForeignKey => {
                    let Some(f) = &c.foreign else {
                        return Err(Self::unsupported(table, "the foreign key has no target"));
                    };
                    // A foreign key cannot leave its database, so no schema is written.
                    format!(
                        "FOREIGN KEY ({}) REFERENCES {} ({}){}",
                        self.w.list(&c.columns)?,
                        self.w.quote(&f.table)?,
                        self.w.list(&f.columns)?,
                        reference_tail(c, f),
                    )
                }
                ConstraintKind::Check => {
                    let Some(expr) = check_expression(c) else {
                        return Err(Self::unsupported(table, "the check has no expression"));
                    };
                    format!("CHECK ({expr})")
                }
                ConstraintKind::Exclusion => {
                    return Err(Self::unsupported(
                        table,
                        "SQLite has no exclusion constraints",
                    ));
                }
            };
            lines.push(if made_up {
                clause
            } else {
                format!("CONSTRAINT {} {clause}", self.w.quote(&c.name)?)
            });
        }
        let mut options = Vec::new();
        if t.without_rowid {
            options.push("WITHOUT ROWID");
        }
        if t.strict {
            options.push("STRICT");
        }
        let mut out = format!("({})", lines.join(", "));
        if !options.is_empty() {
            out.push_str(&format!(" {}", options.join(", ")));
        }
        Ok(out)
    }

    fn create_table(&mut self, key: &ObjectKey) -> Result<(), DdlError> {
        let name = dotted(&name_of(key));
        let t = table_of(self.right, key)?;
        let guard = if self.options.if_not_exists {
            "IF NOT EXISTS "
        } else {
            ""
        };
        let sql = format!(
            "CREATE TABLE {guard}{} {}",
            self.w.qualified(&key.schema, &key.name)?,
            self.table_body(&key.name, t)?
        );
        self.w.push(sql, &name);
        self.create_indexes(key, t, None, &None)
    }

    fn rebuild(&mut self, key: &ObjectKey, risk: &Option<String>) -> Result<(), DdlError> {
        let name = dotted(&name_of(key));
        find(self.right, key)?;
        let old = table_of(self.left, key)?;
        let new = table_of(self.right, key)?;
        let temporary = format!("saveslot_new_{}", key.name);
        let qualified = self.w.qualified(&key.schema, &key.name)?;
        let next = self.w.qualified(&key.schema, &temporary)?;
        let mut columns: Vec<String> = Vec::new();
        for c in new
            .columns
            .iter()
            .filter(|c| !c.hidden && c.generated.is_none())
        {
            let kept = old
                .columns
                .iter()
                .any(|o| !o.hidden && o.name.eq_ignore_ascii_case(&c.name));
            if kept {
                columns.push(self.w.quote(&c.name)?);
            }
        }
        // Rows keep their rowid unless a column of the new table is the rowid.
        let aliased = new.rowid_column().is_some();
        let shadowed = new
            .columns
            .iter()
            .any(|c| !c.hidden && c.name.eq_ignore_ascii_case("rowid"));
        if !old.without_rowid && !new.without_rowid && !aliased && !shadowed {
            columns.insert(0, "rowid".to_owned());
        }

        let mut steps: Vec<(String, String, bool)> = vec![(
            "create the new table".to_owned(),
            format!("CREATE TABLE {next} {}", self.table_body(&key.name, new)?),
            false,
        )];
        if !columns.is_empty() {
            let list = columns.join(", ");
            steps.push((
                "copy the rows".to_owned(),
                format!("INSERT INTO {next} ({list}) SELECT {list} FROM {qualified}"),
                false,
            ));
        }
        if old.autoincrement && new.autoincrement {
            // The counter must not go back, or deleted ids would be handed out again.
            let sequence = format!("{}.sqlite_sequence", self.w.quote(&key.schema)?);
            let (from, to) = (
                saveslot_core::quote_literal(&key.name),
                saveslot_core::quote_literal(&temporary),
            );
            steps.push((
                "keep the id counter".to_owned(),
                format!(
                    "INSERT INTO {sequence} (name, seq) SELECT {to}, 0 WHERE NOT EXISTS \
                     (SELECT 1 FROM {sequence} WHERE name = {to})"
                ),
                false,
            ));
            steps.push((
                "keep the id counter".to_owned(),
                format!(
                    "UPDATE {sequence} SET seq = max(seq, coalesce((SELECT seq FROM {sequence} \
                     WHERE name = {from}), 0)) WHERE name = {to}"
                ),
                false,
            ));
        }
        steps.push((
            "drop the old table".to_owned(),
            format!("DROP TABLE {qualified}"),
            true,
        ));
        steps.push((
            "give the new table its name".to_owned(),
            format!("ALTER TABLE {next} RENAME TO {}", self.w.quote(&key.name)?),
            false,
        ));
        let total = steps.len();
        for (n, (label, sql, destroys)) in steps.into_iter().enumerate() {
            let mut statement = self.w.statement(&sql, &name);
            statement.sql = format!(
                "-- Rebuild {name}, step {} of {total}: {label}\n{}",
                n + 1,
                statement.sql
            );
            if destroys {
                statement.destructive = risk.clone();
            }
            self.w.out.push(statement);
        }
        self.create_indexes(key, new, None, &None)
    }
}

/// `names` so that a view comes after the views it reads.
fn order(names: &BTreeSet<Name>, text: &BTreeMap<Name, String>) -> Vec<Name> {
    let mut left: Vec<&Name> = names.iter().collect();
    let mut out: Vec<Name> = Vec::with_capacity(left.len());
    while !left.is_empty() {
        let ready = left.iter().position(|name| {
            text.get(*name).is_none_or(|t| {
                !left
                    .iter()
                    .any(|other| other != name && other.0 == name.0 && mentions(t, &other.1))
            })
        });
        // Views cannot read each other in a circle; names that look like it keep their order.
        out.push(left.remove(ready.unwrap_or(0)).clone());
    }
    out
}
