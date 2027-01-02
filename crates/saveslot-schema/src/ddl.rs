//! DDL for the changes [`diff`] found (Phase 14e, ADR-059): [`script`] turns them into the
//! statements that make the left database look like the right one. A change that cannot be made is
//! an error naming the object and the reason, never a missing statement.
//!
//! The output goes through the Phase 11 formatter. PostgreSQL and CockroachDB are in `server`,
//! SQLite (with its table rebuild) in `sqlite`. Pure: no I/O.

use saveslot_core::{CoreError, EngineKind, SchemaStatement, dialect_for};
use saveslot_lang::{FormatStyle, format_text, sql_dialect};
use saveslot_model::{
    Body, Column, Constraint, ConstraintKind, DatabaseModel, ForeignRef, Index, Object, ObjectKey,
    TableBody,
};

use crate::applied::applied;
use crate::diff::{Change, DiffError, DiffOptions, Side, diff};
use crate::names::aligned;

mod mysql;
mod server;
mod sqlite;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, Default)]
pub struct DdlOptions {
    /// `IF EXISTS` on drops.
    pub if_exists: bool,
    /// `IF NOT EXISTS` on schemas, tables, sequences and indexes.
    pub if_not_exists: bool,
    /// `CASCADE` on drops, where the engine has it.
    pub cascade: bool,
    /// `CREATE INDEX CONCURRENTLY` on PostgreSQL; such a statement runs on its own.
    pub concurrently: bool,
    /// Set owners of created objects and apply owner changes.
    pub owners: bool,
    /// Give created objects their privileges.
    pub grants: bool,
    /// Create materialized views `WITH NO DATA`: they stay empty until refreshed.
    pub no_data: bool,
    /// The server refuses to change the type of a column that is in an index (CockroachDB before
    /// 26.4).
    pub fixed_indexed_types: bool,
    /// MySQL and MariaDB: `ALGORITHM=…` on an `ALTER TABLE`. `None` leaves it to the server.
    pub algorithm: Option<OnlineAlgorithm>,
    /// MySQL and MariaDB: `LOCK=…` on an `ALTER TABLE`. `None` leaves it to the server.
    pub lock: Option<OnlineLock>,
}

/// How the server may carry out an `ALTER TABLE`. A choice the change cannot honour is refused by
/// the server, and its message reaches the user unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnlineAlgorithm {
    Default,
    Instant,
    Inplace,
    Copy,
}

impl OnlineAlgorithm {
    pub fn keyword(self) -> &'static str {
        match self {
            Self::Default => "DEFAULT",
            Self::Instant => "INSTANT",
            Self::Inplace => "INPLACE",
            Self::Copy => "COPY",
        }
    }
}

/// What other sessions may do while an `ALTER TABLE` runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnlineLock {
    Default,
    None,
    Shared,
    Exclusive,
}

impl OnlineLock {
    pub fn keyword(self) -> &'static str {
        match self {
            Self::Default => "DEFAULT",
            Self::None => "NONE",
            Self::Shared => "SHARED",
            Self::Exclusive => "EXCLUSIVE",
        }
    }
}

/// `ALTER TABLE … CHANGE COLUMN old new <definition>`: how MySQL before 8.0 and MariaDB before
/// 10.5.2 rename a column. The column keeps the definition it has in `model`.
pub(crate) fn rename_column_with_change(
    engine: EngineKind,
    model: &DatabaseModel,
    schema: &str,
    table: &str,
    old: &str,
    new: &str,
) -> Result<String, DdlError> {
    mysql::change_column(Side { model, engine }, schema, table, old, new)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DdlError {
    Diff(DiffError),
    /// The engine cannot make this change (or SaveSlot cannot write it yet).
    Unsupported {
        object: String,
        reason: String,
    },
    /// A change names something the models do not have.
    Missing {
        object: String,
    },
    /// A name that cannot be written as SQL.
    Name(String),
    /// The ticked changes would delete something that no ticked change is about.
    Loss(Loss),
}

/// What a script would delete although nobody ticked that. The changes are named by their rows
/// in the comparison, see [`crate::describe_change`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loss {
    /// The object it is, or is part of, with its schema.
    pub object: String,
    /// `table x and all its rows`, `index i`, …
    pub lost: String,
    /// The ticked change that deletes it.
    pub by: String,
    /// The change to tick as well, if there is one.
    pub tick: Option<String>,
    /// `by` is there to delete it, but the other side has it too.
    pub itself: bool,
}

impl std::fmt::Display for DdlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DdlError::Diff(e) => e.fmt(f),
            DdlError::Unsupported { object, reason } => write!(f, "{object}: {reason}"),
            DdlError::Missing { object } => {
                write!(f, "{object} is not in the schema that was read")
            }
            DdlError::Name(e) => f.write_str(e),
            DdlError::Loss(Loss {
                object,
                lost,
                by,
                tick,
                itself,
            }) => {
                if *itself {
                    write!(
                        f,
                        "{object}: \"{by}\" deletes {lost}, which the other side has too, and no \
                         ticked change makes it again. "
                    )?;
                } else {
                    write!(f, "{object}: \"{by}\" would also delete {lost}. ")?;
                }
                match tick {
                    Some(tick) => write!(f, "Also tick \"{tick}\", or untick \"{by}\"."),
                    None => write!(f, "Untick \"{by}\"."),
                }
            }
        }
    }
}

impl std::error::Error for DdlError {}

impl From<DiffError> for DdlError {
    fn from(e: DiffError) -> Self {
        DdlError::Diff(e)
    }
}

impl From<CoreError> for DdlError {
    fn from(e: CoreError) -> Self {
        DdlError::Name(e.to_string())
    }
}

/// The statements for `changes`, which [`diff`] computed from the same `left` and `right`, or some
/// of them. The generators see the left side with those changes made as their right side, so
/// nothing they restate can hold a change that was left out.
pub fn script(
    changes: &[Change],
    left: Side<'_>,
    right: Side<'_>,
    options: &DdlOptions,
) -> Result<Vec<SchemaStatement>, DdlError> {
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
    Ok(written(changes, left, right, options)?.statements)
}

/// A script, and the model its statements were written towards.
pub(crate) struct Written {
    pub(crate) statements: Vec<SchemaStatement>,
    pub(crate) target: DatabaseModel,
}

/// [`script`] for sides whose names are [`aligned`].
pub(crate) fn written(
    changes: &[Change],
    left: Side<'_>,
    right: Side<'_>,
    options: &DdlOptions,
) -> Result<Written, DdlError> {
    let target = applied(changes, left, right)?;
    let right = Side {
        model: &target,
        engine: right.engine,
    };
    let statements = match left.engine {
        EngineKind::Sqlite => sqlite::script(changes, left, right, options),
        EngineKind::MySql | EngineKind::MariaDb => mysql::script(changes, left, right, options),
        EngineKind::DuckDb => Err(DdlError::Unsupported {
            object: left.model.name.clone(),
            reason: "writing its structure as SQL is not available for DuckDB yet".into(),
        }),
        _ => server::script(changes, left, right, options),
    }?;
    Ok(Written { statements, target })
}

/// Compares and writes the statements in one step.
pub fn migration(
    left: Side<'_>,
    right: Side<'_>,
    compare: &DiffOptions,
    options: &DdlOptions,
) -> Result<Vec<SchemaStatement>, DdlError> {
    let changes = diff(left, right, compare)?;
    script(&changes, left, right, options)
}

/// The statements that create `name` of `schema`, with what belongs to it: a table's indexes,
/// foreign keys, comments and the sequences it owns. Used by the DDL tab.
pub fn object_statements(
    model: &DatabaseModel,
    engine: EngineKind,
    schema: &str,
    name: &str,
    options: &DdlOptions,
) -> Result<Vec<SchemaStatement>, DdlError> {
    let missing = || DdlError::Missing {
        object: format!("{schema}.{name}"),
    };
    let found = model.schema(schema).ok_or_else(missing)?;
    let mut only = found.clone();
    only.objects.retain(|o| {
        o.meta.name == name && o.meta.kind.is_relation()
            || matches!(&o.body, Body::Sequence(q)
                if q.owned_by.as_ref().is_some_and(|(_, t, _)| t == name))
            || o.meta.name == name && matches!(o.body, Body::Sequence(_))
    });
    if only.objects.is_empty() {
        return Err(missing());
    }
    let mut empty = only.clone();
    empty.objects.clear();
    let one = |s| DatabaseModel {
        name: model.name.clone(),
        schemas: vec![s],
        shared: Vec::new(),
    };
    let (left, right) = (one(empty), one(only));
    migration(
        Side {
            model: &left,
            engine,
        },
        Side {
            model: &right,
            engine,
        },
        &DiffOptions {
            ignore_grants: !options.grants,
            ignore_owners: !options.owners,
            ..DiffOptions::default()
        },
        options,
    )
}

/// The text of the DDL tab for one relation.
pub fn ddl_text(
    model: &DatabaseModel,
    engine: EngineKind,
    schema: &str,
    name: &str,
) -> Result<String, DdlError> {
    let mut out = format!(
        "-- Generated by SaveSlot from {}; leaves out triggers, rules, policies, grants and \
         ownership\n",
        engine.display_name()
    );
    for s in object_statements(model, engine, schema, name, &DdlOptions::default())? {
        out.push_str(&s.sql);
        out.push_str(";\n");
    }
    Ok(out)
}

// ---- shared rendering ----------------------------------------------------------------------------

/// What both generators need to write SQL.
struct Writer {
    engine: EngineKind,
    style: FormatStyle,
    out: Vec<SchemaStatement>,
}

impl Writer {
    fn new(engine: EngineKind) -> Self {
        Self {
            engine,
            style: FormatStyle::default(),
            out: Vec::new(),
        }
    }

    fn quote(&self, name: &str) -> Result<String, DdlError> {
        Ok(dialect_for(self.engine).quote_ident(name)?)
    }

    fn qualified(&self, schema: &str, name: &str) -> Result<String, DdlError> {
        Ok(format!("{}.{}", self.quote(schema)?, self.quote(name)?))
    }

    fn list(&self, names: &[String]) -> Result<String, DdlError> {
        let quoted: Result<Vec<_>, _> = names.iter().map(|n| self.quote(n)).collect();
        Ok(quoted?.join(", "))
    }

    fn statement(&self, sql: &str, object: &str) -> SchemaStatement {
        let formatted = format_text(sql, sql_dialect(self.engine), &self.style);
        let trimmed = formatted.trim_end().trim_end_matches(';').trim_end();
        SchemaStatement::new(trimmed, object)
    }

    fn push(&mut self, sql: String, object: &str) {
        let statement = self.statement(&sql, object);
        self.out.push(statement);
    }

    /// [`Writer::push`] for the statement that destroys something.
    fn push_destructive(&mut self, sql: String, object: &str, destructive: &Option<String>) {
        let mut statement = self.statement(&sql, object);
        statement.destructive = destructive.clone();
        self.out.push(statement);
    }
}

fn find<'a>(side: Side<'a>, key: &ObjectKey) -> Result<&'a Object, DdlError> {
    side.model
        .schema(&key.schema)
        .and_then(|s| s.objects.iter().find(|o| ObjectKey::of(&s.name, o) == *key))
        .ok_or_else(|| DdlError::Missing {
            object: format!("{}.{}", key.schema, key.name),
        })
}

fn table_of<'a>(side: Side<'a>, key: &ObjectKey) -> Result<&'a TableBody, DdlError> {
    match &find(side, key)?.body {
        Body::Table(t) => Ok(t),
        _ => Err(DdlError::Missing {
            object: format!("{}.{}", key.schema, key.name),
        }),
    }
}

fn column_of<'a>(t: &'a TableBody, name: &str, object: &str) -> Result<&'a Column, DdlError> {
    t.columns
        .iter()
        .find(|c| c.name == name)
        .ok_or_else(|| DdlError::Missing {
            object: format!("{object}.{name}"),
        })
}

/// The index behind a key constraint: it carries direction, `INCLUDE` and hashing.
fn backing<'a>(t: &'a TableBody, c: &Constraint) -> Option<&'a Index> {
    t.indexes.iter().find(|i| {
        i.name == c.name
            || (c.kind == ConstraintKind::PrimaryKey && i.primary)
            || (i.name.starts_with("sqlite_autoindex_")
                && i.unique
                && i.keys.len() == c.columns.len()
                && i.keys.iter().zip(&c.columns).all(|(k, n)| k.expr == *n))
    })
}

/// The text inside `CHECK ( … )`, for a constraint read without its expression.
fn check_expression(c: &Constraint) -> Option<String> {
    if let Some(e) = &c.check_expr {
        return Some(e.clone());
    }
    let definition = c.definition.trim();
    let rest = definition.strip_prefix("CHECK")?.trim();
    let rest = rest.strip_suffix("NOT VALID").unwrap_or(rest).trim();
    let rest = rest.strip_suffix("NO INHERIT").unwrap_or(rest).trim();
    Some(rest.strip_prefix('(')?.strip_suffix(')')?.to_owned())
}

/// `ON UPDATE … ON DELETE …`, `MATCH FULL` and deferrability of a foreign key.
fn reference_tail(c: &Constraint, f: &ForeignRef) -> String {
    let mut out = String::new();
    if f.match_full {
        out.push_str(" MATCH FULL");
    }
    for (event, action) in [("UPDATE", &f.on_update), ("DELETE", &f.on_delete)] {
        if !action.is_empty() && action != "NO ACTION" {
            out.push_str(&format!(" ON {event} {action}"));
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

/// A key of an index: a column name is quoted, anything already written as SQL is kept, and an
/// expression is parenthesised.
fn key_text(w: &Writer, columns: &[Column], expr: &str) -> Result<String, DdlError> {
    if columns.iter().any(|c| c.name == expr) {
        return w.quote(expr);
    }
    let bare = !expr.is_empty() && expr.chars().all(|c| c.is_alphanumeric() || c == '_');
    let quoted = expr.len() > 1 && expr.starts_with('"') && expr.ends_with('"');
    Ok(if bare || quoted {
        expr.to_owned()
    } else {
        format!("({expr})")
    })
}
