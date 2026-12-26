//! MySQL and MariaDB (phase 16h, ADR-083). One generator for both: the differences are the
//! `mariadb` flag (checks cannot be `NOT ENFORCED`, there are sequences, `DROP CONSTRAINT` drops a
//! check). Neither server has transactional DDL, so nothing here relies on a statement being
//! undone; the runner reports how far a script got.
//!
//! Views, routines, triggers and events are written from the server's own `SHOW CREATE` text
//! (the model keeps it whole, `DEFINER` included), with the object named by its schema so it lands
//! where the model says and not where the connection happens to be.

use std::collections::HashSet;

use saveslot_core::sql::{TokenKind, tokenize_dialect};
use saveslot_core::{EngineKind, SchemaStatement};
use saveslot_lang::sql_dialect;
use saveslot_model::{Body, ObjectKey, ObjectKind, SequenceBody};

use super::{DdlError, DdlOptions, Writer, find};
use crate::diff::{AlterOp, Change, ChangeKind, Side, Subject};

mod code;
mod table;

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
        mariadb: left.engine == EngineKind::MariaDb,
        replaced: replaced_views(changes, right),
        pending: Vec::new(),
    };
    for change in changes {
        g.change(change)?;
    }
    g.finish_alters(changes)?;
    Ok(g.w.out)
}

/// A column renamed with `CHANGE`, which restates its definition.
pub(super) fn change_column(
    side: Side<'_>,
    schema: &str,
    table: &str,
    old: &str,
    new: &str,
) -> Result<String, DdlError> {
    let key = ObjectKey {
        kind: ObjectKind::Table,
        schema: schema.to_owned(),
        name: table.to_owned(),
        qualifier: String::new(),
    };
    let object = format!("{schema}.{table}");
    let t = super::table_of(side, &key)?;
    let mut column = super::column_of(t, old, &object)?.clone();
    column.name = new.to_owned();
    let g = Generator {
        w: Writer::new(side.engine),
        left: side,
        right: side,
        options: DdlOptions::default(),
        mariadb: side.engine == EngineKind::MariaDb,
        replaced: HashSet::new(),
        pending: Vec::new(),
    };
    Ok(format!(
        "ALTER TABLE {} CHANGE COLUMN {} {}",
        g.w.qualified(schema, table)?,
        g.w.quote(old)?,
        g.column_definition(t, &column)?
    ))
}

/// Views that are dropped and created again: `CREATE OR REPLACE VIEW` does it in one statement
/// and leaves the views that read from it in place.
fn replaced_views(changes: &[Change], right: Side<'_>) -> HashSet<ObjectKey> {
    let of_kind = |kind: ChangeKind| -> HashSet<&ObjectKey> {
        changes
            .iter()
            .filter(|c| c.kind == kind)
            .filter_map(|c| match &c.object {
                Subject::Object(k) if k.kind == ObjectKind::View => Some(k),
                _ => None,
            })
            .collect()
    };
    let dropped = of_kind(ChangeKind::Drop);
    of_kind(ChangeKind::Create)
        .into_iter()
        .filter(|k| dropped.contains(*k) && find(right, k).is_ok())
        .cloned()
        .collect()
}

struct Generator<'a> {
    w: Writer,
    left: Side<'a>,
    right: Side<'a>,
    options: DdlOptions,
    mariadb: bool,
    replaced: HashSet<ObjectKey>,
    /// The `ALTER TABLE` of each table, collected from every change that touches it (the diff
    /// orders changes by kind, not by table) and written as one statement where its first
    /// change stood.
    pending: Vec<table::PendingAlter>,
}

impl Generator<'_> {
    fn unsupported(object: &str, reason: impl Into<String>) -> DdlError {
        DdlError::Unsupported {
            object: object.to_owned(),
            reason: reason.into(),
        }
    }

    /// A statement is written as it is, never through the formatter: MySQL reads a space between
    /// a function name and its parenthesis as the end of the name (unless `IGNORE_SPACE` is on),
    /// and bodies of routines and the like are the server's own text.
    fn raw(&mut self, sql: &str, object: &str) {
        self.emit(sql, object, &None);
    }

    fn emit(&mut self, sql: &str, object: &str, destructive: &Option<String>) {
        let sql = sql.trim().trim_end_matches(';').trim_end();
        let mut statement = SchemaStatement::new(sql, object);
        statement.destructive = destructive.clone();
        statement.needs_delimiter = self.has_own_semicolon(sql);
        self.w.out.push(statement);
    }

    /// Whether `sql` has a `;` that ends nothing: the body of a routine, trigger or event.
    fn has_own_semicolon(&self, sql: &str) -> bool {
        tokenize_dialect(sql, sql_dialect(self.w.engine), None)
            .iter()
            .any(|t| t.kind == TokenKind::Semicolon)
    }

    fn if_exists(&self) -> &'static str {
        if self.options.if_exists {
            "IF EXISTS "
        } else {
            ""
        }
    }

    fn if_not_exists(&self) -> &'static str {
        if self.options.if_not_exists {
            "IF NOT EXISTS "
        } else {
            ""
        }
    }

    fn change(&mut self, change: &Change) -> Result<(), DdlError> {
        match (&change.object, &change.kind) {
            (Subject::Schema(name), ChangeKind::Create) => {
                let quoted = self.w.quote(name)?;
                let guard = self.if_not_exists();
                self.raw(&format!("CREATE DATABASE {guard}{quoted}"), name);
                Ok(())
            }
            (Subject::Schema(name), ChangeKind::Drop) => {
                let quoted = self.w.quote(name)?;
                let guard = self.if_exists();
                self.emit(
                    &format!("DROP DATABASE {guard}{quoted}"),
                    name,
                    &change.destructive,
                );
                Ok(())
            }
            // A schema has no owner and no privileges of its own in the model.
            (Subject::Schema(_), ChangeKind::Alter(ops)) => {
                match ops
                    .iter()
                    .find(|o| !matches!(o, AlterOp::Owner | AlterOp::Grants))
                {
                    None => Ok(()),
                    Some(_) => Err(Self::unsupported(
                        &subject_name(&change.object),
                        "a schema is not altered that way",
                    )),
                }
            }
            (Subject::Object(key), ChangeKind::Create) => self.create(key),
            (Subject::Object(key), ChangeKind::Drop) => {
                if self.replaced.contains(key) {
                    return Ok(());
                }
                self.drop(key, change)
            }
            (Subject::Object(key), ChangeKind::Alter(ops)) => {
                if matches!(key.kind, ObjectKind::Table) {
                    return self.alter_table(key, ops, change);
                }
                for op in ops {
                    self.alter_other(key, op)?;
                }
                Ok(())
            }
        }
    }

    fn drop(&mut self, key: &ObjectKey, change: &Change) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let qualified = self.w.qualified(&key.schema, &key.name)?;
        let noun = match key.kind {
            ObjectKind::Table => "TABLE",
            ObjectKind::View => "VIEW",
            ObjectKind::Function => "FUNCTION",
            ObjectKind::Procedure => "PROCEDURE",
            ObjectKind::Trigger => "TRIGGER",
            ObjectKind::Event => "EVENT",
            ObjectKind::Sequence if self.mariadb => "SEQUENCE",
            other => {
                return Err(Self::unsupported(
                    &name,
                    format!("a {} cannot be dropped here", other.label()),
                ));
            }
        };
        let guard = self.if_exists();
        self.emit(
            &format!("DROP {noun} {guard}{qualified}"),
            &name,
            &change.destructive,
        );
        Ok(())
    }

    fn create(&mut self, key: &ObjectKey) -> Result<(), DdlError> {
        let object = find(self.right, key)?;
        let name = format!("{}.{}", key.schema, key.name);
        match &object.body {
            Body::Table(t) if key.kind == ObjectKind::Table => self.create_table(key, object, t),
            Body::View(v) => self.create_view(key, v),
            Body::Routine(_) | Body::Trigger(_) | Body::Event(_) => self.create_code(key, object),
            Body::Sequence(q) if self.mariadb => self.create_sequence(key, q),
            _ => Err(Self::unsupported(
                &name,
                format!("a {} cannot be created here", key.kind.label()),
            )),
        }
    }

    fn alter_other(&mut self, key: &ObjectKey, op: &AlterOp) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        match (op, key.kind) {
            // MySQL has no `CREATE OR REPLACE` for these (MariaDB has it for routines only), so
            // the old one goes first. There is no way to make the two steps atomic.
            (
                AlterOp::Replace,
                ObjectKind::Function | ObjectKind::Procedure | ObjectKind::Trigger,
            ) => {
                self.drop_for_replace(key)?;
                let object = find(self.right, key)?;
                self.create_code(key, object)
            }
            (AlterOp::SequenceOptions, ObjectKind::Sequence) if self.mariadb => {
                self.alter_sequence(key)
            }
            // There are no owners or privileges in the model, and the comment of a routine, trigger
            // or event is part of its text, which is compared as a whole.
            (AlterOp::Owner | AlterOp::Grants | AlterOp::Comment, _) => Ok(()),
            _ => Err(Self::unsupported(
                &name,
                "this change cannot be written here",
            )),
        }
    }

    fn drop_for_replace(&mut self, key: &ObjectKey) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let qualified = self.w.qualified(&key.schema, &key.name)?;
        let noun = match key.kind {
            ObjectKind::Function => "FUNCTION",
            ObjectKind::Procedure => "PROCEDURE",
            ObjectKind::Trigger => "TRIGGER",
            _ => return Err(Self::unsupported(&name, "it is not replaced that way")),
        };
        self.raw(&format!("DROP {noun} {qualified}"), &name);
        Ok(())
    }

    fn create_sequence(&mut self, key: &ObjectKey, q: &SequenceBody) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let qualified = self.w.qualified(&key.schema, &key.name)?;
        let guard = self.if_not_exists();
        let sql = format!(
            "CREATE SEQUENCE {guard}{qualified} {}",
            sequence_options(&q.options)
        );
        self.raw(&sql, &name);
        Ok(())
    }

    fn alter_sequence(&mut self, key: &ObjectKey) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let qualified = self.w.qualified(&key.schema, &key.name)?;
        let Body::Sequence(q) = &find(self.right, key)?.body else {
            return Err(DdlError::Missing { object: name });
        };
        let sql = format!(
            "ALTER SEQUENCE {qualified} {}",
            sequence_options(&q.options)
        );
        self.raw(&sql, &format!("{}.{}", key.schema, key.name));
        Ok(())
    }
}

fn sequence_options(o: &saveslot_model::SequenceOptions) -> String {
    format!(
        "START WITH {} INCREMENT BY {} MINVALUE {} MAXVALUE {} CACHE {} {}",
        o.start,
        o.increment,
        o.min,
        o.max,
        o.cache,
        if o.cycle { "CYCLE" } else { "NOCYCLE" }
    )
}

fn subject_name(s: &Subject) -> String {
    match s {
        Subject::Schema(n) => n.clone(),
        Subject::Object(k) => format!("{}.{}", k.schema, k.name),
    }
}
