//! Data editing model: the buffered `ChangeSet`, the pure planner that turns it into parameterised
//! statements, and the literal "Copy SQL" script (design §10).
//!
//! Changes are keyed by [`RowKey`] (the identity column values of the loaded row), never by grid
//! index, so paging and re-sorting cannot misattribute an edit. Nothing here talks to a database.

use std::collections::BTreeMap;

use crate::describe::{ColumnDef, Generated, RowIdentity, TableDescription};
use crate::sql::{TokenKind, tokenize};

// ---- model -----------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CellInput {
    Value(String),
    Null,
    Default,
}

/// Identity column values (as text) of one loaded row, in `RowIdentity::columns()` order.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RowKey(pub Vec<String>);

/// Which change a planned statement belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ChangeRef {
    Update(RowKey),
    Delete(RowKey),
    /// A new row, by the id `add_row` gave it.
    Insert(u64),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdateChange {
    /// Original text of every edited column (for the optimistic check and for reverting).
    pub original: BTreeMap<String, Option<String>>,
    pub set: BTreeMap<String, CellInput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeleteChange {
    /// Original text of the columns the optimistic check compares.
    pub originals: BTreeMap<String, Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InsertChange {
    /// Only explicit values: an unset column is omitted from the `INSERT` (the server default applies).
    pub values: BTreeMap<String, CellInput>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    /// The row is marked for deletion; revert that first.
    RowDeleted,
    UnknownNewRow,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangeSet {
    updates: BTreeMap<RowKey, UpdateChange>,
    deletes: BTreeMap<RowKey, DeleteChange>,
    inserts: BTreeMap<u64, InsertChange>,
    next_id: u64,
}

impl ChangeSet {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of pending changes: one per edited cell, per inserted row and per deleted row.
    pub fn len(&self) -> usize {
        self.updates.values().map(|u| u.set.len()).sum::<usize>()
            + self.deletes.len()
            + self.inserts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.updates.is_empty() && self.deletes.is_empty() && self.inserts.is_empty()
    }

    // -- existing rows

    /// Set a cell of a loaded row. Editing a cell back to its original value removes the edit.
    /// Changing an identity column is allowed: the `WHERE` uses the original key.
    pub fn set_cell(
        &mut self,
        key: &RowKey,
        col: &str,
        original: Option<String>,
        input: CellInput,
    ) -> Result<(), EditError> {
        if self.deletes.contains_key(key) {
            return Err(EditError::RowDeleted);
        }
        let same = match &input {
            CellInput::Value(v) => original.as_deref() == Some(v.as_str()),
            CellInput::Null => original.is_none(),
            CellInput::Default => false,
        };
        if same {
            self.revert_cell(key, col);
            return Ok(());
        }
        let u = self.updates.entry(key.clone()).or_default();
        u.original.entry(col.to_owned()).or_insert(original);
        u.set.insert(col.to_owned(), input);
        Ok(())
    }

    pub fn revert_cell(&mut self, key: &RowKey, col: &str) {
        if let Some(u) = self.updates.get_mut(key) {
            u.set.remove(col);
            u.original.remove(col);
            if u.set.is_empty() {
                self.updates.remove(key);
            }
        }
    }

    pub fn revert_row(&mut self, key: &RowKey) {
        self.updates.remove(key);
        self.deletes.remove(key);
    }

    /// Mark a loaded row for deletion (its pending edits are dropped). `originals` are the values the
    /// optimistic check compares.
    pub fn mark_delete(&mut self, key: &RowKey, originals: BTreeMap<String, Option<String>>) {
        self.updates.remove(key);
        self.deletes.insert(key.clone(), DeleteChange { originals });
    }

    pub fn unmark_delete(&mut self, key: &RowKey) {
        self.deletes.remove(key);
    }

    pub fn is_deleted(&self, key: &RowKey) -> bool {
        self.deletes.contains_key(key)
    }

    pub fn update(&self, key: &RowKey) -> Option<&UpdateChange> {
        self.updates.get(key)
    }

    pub fn pending_value(&self, key: &RowKey, col: &str) -> Option<&CellInput> {
        self.updates.get(key)?.set.get(col)
    }

    pub fn updates(&self) -> impl Iterator<Item = (&RowKey, &UpdateChange)> {
        self.updates.iter()
    }

    pub fn deletes(&self) -> impl Iterator<Item = (&RowKey, &DeleteChange)> {
        self.deletes.iter()
    }

    // -- new rows

    /// Add an empty new row; it is pinned at the top of the grid by the UI.
    pub fn add_row(&mut self) -> u64 {
        self.next_id += 1;
        self.inserts.insert(self.next_id, InsertChange::default());
        self.next_id
    }

    /// `Default` (or an empty clear) means "not set": the column is left out of the `INSERT`... except
    /// that an explicit `Default` is kept so the UI can show the placeholder it chose.
    pub fn set_new_cell(
        &mut self,
        id: u64,
        col: &str,
        input: Option<CellInput>,
    ) -> Result<(), EditError> {
        let row = self.inserts.get_mut(&id).ok_or(EditError::UnknownNewRow)?;
        match input {
            Some(i) => {
                row.values.insert(col.to_owned(), i);
            }
            None => {
                row.values.remove(col);
            }
        }
        Ok(())
    }

    /// Put a new row back under its id (a one-row copy for auto-submit, `bulk::only`).
    pub fn restore_new_row(&mut self, id: u64, row: InsertChange) {
        self.next_id = self.next_id.max(id);
        self.inserts.insert(id, row);
    }

    pub fn remove_new_row(&mut self, id: u64) {
        self.inserts.remove(&id);
    }

    pub fn new_row(&self, id: u64) -> Option<&InsertChange> {
        self.inserts.get(&id)
    }

    /// New rows in creation order (oldest first).
    pub fn inserts(&self) -> impl Iterator<Item = (u64, &InsertChange)> {
        self.inserts.iter().map(|(k, v)| (*k, v))
    }

    pub fn new_row_count(&self) -> usize {
        self.inserts.len()
    }

    pub fn discard_all(&mut self) {
        self.updates.clear();
        self.deletes.clear();
        self.inserts.clear();
    }

    /// Invariants (checked by the property tests): no empty update, an `original` for every edited
    /// column, no row both updated and deleted.
    pub fn is_consistent(&self) -> bool {
        self.updates.values().all(|u| {
            !u.set.is_empty()
                && u.set.keys().all(|c| u.original.contains_key(c))
                && u.original.len() == u.set.len()
        }) && self.updates.keys().all(|k| !self.deletes.contains_key(k))
    }
}

// ---- planning -----------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    ReadOnlyProfile,
    NotEditable(String),
    MissingIdentityColumn(String),
    UnknownColumn(String),
    ColumnNotWritable { column: String, why: &'static str },
    Empty,
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlanError::ReadOnlyProfile => write!(f, "this connection is read-only"),
            PlanError::NotEditable(r) => write!(f, "this table cannot be edited: {r}"),
            PlanError::MissingIdentityColumn(c) => {
                write!(f, "the identity column \"{c}\" is not loaded")
            }
            PlanError::UnknownColumn(c) => write!(f, "unknown column \"{c}\""),
            PlanError::ColumnNotWritable { column, why } => {
                write!(f, "column \"{column}\" cannot be written: {why}")
            }
            PlanError::Empty => write!(f, "there is nothing to apply"),
        }
    }
}

impl std::error::Error for PlanError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatementKind {
    Delete,
    Update,
    Insert,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedStatement {
    /// SQL with `$n` placeholders; every value is bound as text and cast in the SQL.
    pub sql: String,
    pub params: Vec<Option<String>>,
    pub origin: ChangeRef,
    pub kind: StatementKind,
    pub expect_rows: usize,
    /// Columns returned (as text) by an `INSERT … RETURNING`.
    pub returning: Vec<String>,
    /// Where the dialect has no `INSERT … RETURNING` (MySQL): the read of the new row, run in the
    /// same transaction right after the insert.
    pub fetch_after: Option<FetchAfter>,
}

/// The re-select of an inserted row by its identity, for an engine that cannot return it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchAfter {
    /// A `SELECT` of the row's columns as text, in the order of the table's visible columns.
    pub sql: String,
    pub params: Vec<Option<String>>,
    /// The key is the one the server generated, named `LAST_INSERT_ID()` in `sql`. The driver
    /// runs the read only when the insert reported a generated id: `LAST_INSERT_ID()` keeps the
    /// value of an earlier insert otherwise, and would select another row.
    pub use_last_insert_id: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditPlan {
    pub statements: Vec<PlannedStatement>,
    /// The engine the statements were written for (literals in the copyable script differ).
    pub engine: crate::EngineKind,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PlanOptions {
    pub read_only: bool,
    pub engine: crate::EngineKind,
}

/// Types whose text form is unstable or too large to compare in an optimistic check.
const NO_COMPARE_TYPES: &[&str] = &[
    "tsvector",
    "tsquery",
    "xml",
    "pg_lsn",
    "txid_snapshot",
    "pg_snapshot",
];
/// `bytea` values longer than this (hex characters) are not compared (1 MB of data).
const MAX_COMPARE_HEX: usize = 2 * 1024 * 1024;

fn comparable(col: &ColumnDef, original: &Option<String>) -> bool {
    let t = col.type_name.to_lowercase();
    if NO_COMPARE_TYPES.iter().any(|n| t == *n) {
        return false;
    }
    !((t == "bytea" || t == "blob") && original.as_ref().is_some_and(|v| v.len() > MAX_COMPARE_HEX))
}

fn writable(col: &ColumnDef, dialect: &dyn crate::Dialect) -> Result<(), PlanError> {
    let why = match col.generated {
        Generated::Stored(_) | Generated::Virtual(_) => Some("it is a generated column"),
        Generated::IdentityAlways => Some("it is GENERATED ALWAYS AS IDENTITY"),
        _ => dialect.read_only_type(&col.type_name),
    };
    match why {
        Some(why) => Err(PlanError::ColumnNotWritable {
            column: col.name.clone(),
            why,
        }),
        None => Ok(()),
    }
}

struct Binder {
    params: Vec<Option<String>>,
    dialect: &'static dyn crate::Dialect,
}

impl Binder {
    fn new(dialect: &'static dyn crate::Dialect) -> Self {
        Self {
            params: Vec::new(),
            dialect,
        }
    }

    /// A value of `ty`, bound as text (`$n::text::<type>` on PostgreSQL).
    fn typed(&mut self, value: Option<String>, ty: &str) -> String {
        self.params.push(value);
        self.dialect.typed_param(self.params.len(), ty)
    }

    /// A value compared as text with [`Dialect::exact_text_expr`](crate::Dialect::exact_text_expr)
    /// (the optimistic check).
    fn exact_text(&mut self, value: Option<String>) -> String {
        self.params.push(value);
        self.dialect.exact_text_param(self.params.len())
    }
}

/// Turn a change set into statements: deletes, then updates, then inserts (this ordering avoids most
/// unique-constraint clashes; a swap of unique values between rows can still fail: apply twice).
pub fn plan(
    desc: &TableDescription,
    cs: &ChangeSet,
    opts: PlanOptions,
) -> Result<EditPlan, PlanError> {
    if opts.read_only {
        return Err(PlanError::ReadOnlyProfile);
    }
    let id_cols: Vec<String> = match &desc.row_identity {
        RowIdentity::None { reason } => return Err(PlanError::NotEditable(reason.clone())),
        other => other.columns().unwrap_or(&[]).to_vec(),
    };
    if cs.is_empty() {
        return Err(PlanError::Empty);
    }
    let col = |name: &str| {
        desc.column(name)
            .ok_or_else(|| PlanError::UnknownColumn(name.to_owned()))
    };
    let dialect = crate::dialect_for(opts.engine);
    // A name that cannot be quoted (NUL) exists on no server; the standard form keeps the
    // statement well formed and the server refuses it.
    let q = |s: &str| {
        dialect
            .quote_ident(s)
            .unwrap_or_else(|_| format!("\"{}\"", s.replace('"', "\"\"")))
    };
    let table = format!("{}.{}", q(&desc.object.schema), q(&desc.object.name));
    let mut out = EditPlan {
        statements: Vec::new(),
        engine: opts.engine,
    };
    // `RETURNING 1` makes the statement's own row count the proof of a match (PostgreSQL's
    // way); where the dialect has none, the driver counts the rows the server matched.
    let returning_one = if dialect.counts_rows_by_returning() {
        format!(" RETURNING {}", dialect.text_expr("1"))
    } else {
        String::new()
    };
    // Optimistic check of one column: the text the grid read, compared the way the dialect can
    // tell apart (case and trailing space on MySQL).
    let unchanged = |b: &mut Binder, c: &str, orig: &Option<String>| -> Result<String, PlanError> {
        let def = col(c)?;
        Ok(dialect.not_distinct(
            &dialect.exact_text_expr(&q(c), &def.type_name),
            &b.exact_text(orig.clone()),
        ))
    };

    let identity_where = |b: &mut Binder, key: &RowKey| -> Result<Vec<String>, PlanError> {
        if key.0.len() != id_cols.len() {
            return Err(PlanError::MissingIdentityColumn(
                id_cols.get(key.0.len()).cloned().unwrap_or_default(),
            ));
        }
        id_cols
            .iter()
            .zip(&key.0)
            .map(|(c, v)| {
                Ok(format!(
                    "{} = {}",
                    q(c),
                    b.typed(Some(v.clone()), &col(c)?.type_name)
                ))
            })
            .collect()
    };

    // DELETE
    for (key, d) in cs.deletes() {
        let mut b = Binder::new(dialect);
        let mut conds = identity_where(&mut b, key)?;
        for (c, orig) in &d.originals {
            if id_cols.contains(c) {
                continue;
            }
            if comparable(col(c)?, orig) {
                conds.push(unchanged(&mut b, c, orig)?);
            }
        }
        out.statements.push(PlannedStatement {
            sql: format!(
                "DELETE FROM {table} WHERE {}{returning_one}",
                conds.join(" AND ")
            ),
            params: b.params,
            origin: ChangeRef::Delete(key.clone()),
            kind: StatementKind::Delete,
            expect_rows: 1,
            returning: vec![],
            fetch_after: None,
        });
    }

    // UPDATE
    for (key, u) in cs.updates() {
        let mut b = Binder::new(dialect);
        let mut sets = Vec::new();
        for (c, input) in &u.set {
            let def = col(c)?;
            writable(def, dialect)?;
            sets.push(match input {
                CellInput::Value(v) => {
                    let v = dialect.stored_text(&def.type_name, v.clone());
                    format!("{} = {}", q(c), b.typed(Some(v), &def.type_name))
                }
                CellInput::Null => format!("{} = NULL", q(c)),
                CellInput::Default if dialect.update_default() => format!("{} = DEFAULT", q(c)),
                CellInput::Default => {
                    return Err(PlanError::ColumnNotWritable {
                        column: c.clone(),
                        why: "this database cannot set a column back to its default in an update",
                    });
                }
            });
        }
        // The WHERE clause uses the ORIGINAL identity, so editing a key column updates the row in place.
        let mut conds = identity_where(&mut b, key)?;
        for (c, orig) in &u.original {
            if id_cols.contains(c) {
                continue;
            }
            if comparable(col(c)?, orig) {
                conds.push(unchanged(&mut b, c, orig)?);
            }
        }
        out.statements.push(PlannedStatement {
            sql: format!(
                "UPDATE {table} SET {} WHERE {}{returning_one}",
                sets.join(", "),
                conds.join(" AND ")
            ),
            params: b.params,
            origin: ChangeRef::Update(key.clone()),
            kind: StatementKind::Update,
            expect_rows: 1,
            returning: vec![],
            fetch_after: None,
        });
    }

    // INSERT
    let visible: Vec<&ColumnDef> = desc.columns.iter().filter(|c| !c.hidden).collect();
    let returning: Vec<String> = visible.iter().map(|c| c.name.clone()).collect();
    let as_text = |c: &ColumnDef| dialect.select_expr(&q(&c.name), &c.type_name);
    let select_sql = visible
        .iter()
        .map(|c| as_text(c))
        .collect::<Vec<_>>()
        .join(", ");
    let insert_returns = dialect.insert_returning();
    for (id, row) in cs.inserts() {
        let mut b = Binder::new(dialect);
        let (mut cols, mut vals) = (Vec::new(), Vec::new());
        for (c, input) in &row.values {
            let def = col(c)?;
            match input {
                CellInput::Default => continue,
                CellInput::Value(v) => {
                    writable(def, dialect)?;
                    let v = dialect.stored_text(&def.type_name, v.clone());
                    vals.push(b.typed(Some(v), &def.type_name));
                }
                CellInput::Null => {
                    writable(def, dialect)?;
                    vals.push("NULL".to_owned());
                }
            }
            cols.push(q(c));
        }
        let tail = if insert_returns {
            format!(" RETURNING {select_sql}")
        } else {
            String::new()
        };
        let sql = if cols.is_empty() {
            format!("{}{tail}", dialect.insert_default_values(&table))
        } else {
            format!(
                "INSERT INTO {table} ({}) VALUES ({}){tail}",
                cols.join(", "),
                vals.join(", ")
            )
        };
        let fetch_after = if insert_returns {
            None
        } else {
            reselect(
                dialect,
                &table,
                &select_sql,
                &q,
                &id_cols,
                desc,
                &row.values,
            )
        };
        out.statements.push(PlannedStatement {
            sql,
            params: b.params,
            origin: ChangeRef::Insert(id),
            kind: StatementKind::Insert,
            expect_rows: 1,
            returning: if insert_returns {
                returning.clone()
            } else {
                vec![]
            },
            fetch_after,
        });
    }
    Ok(out)
}

/// The read of an inserted row by its identity: the key columns the user gave are bound, and the
/// one the server generated (an `AUTO_INCREMENT`) is `LAST_INSERT_ID()`. `None` when a key part
/// is neither, since no read could find the row.
fn reselect(
    dialect: &dyn crate::Dialect,
    table: &str,
    select_sql: &str,
    q: &dyn Fn(&str) -> String,
    id_cols: &[String],
    desc: &TableDescription,
    values: &BTreeMap<String, CellInput>,
) -> Option<FetchAfter> {
    let mut params = Vec::new();
    let mut conds = Vec::new();
    let mut generated = false;
    for c in id_cols {
        let def = desc.column(c)?;
        match values.get(c) {
            Some(CellInput::Value(v)) => {
                params.push(Some(v.clone()));
                conds.push(format!(
                    "{} = {}",
                    q(c),
                    dialect.typed_param(params.len(), &def.type_name)
                ));
            }
            // A key part left to the server: only an auto-increment column has a value to find.
            None | Some(CellInput::Default)
                if !generated && matches!(def.generated, Generated::IdentityByDefault) =>
            {
                generated = true;
                conds.push(format!("{} = LAST_INSERT_ID()", q(c)));
            }
            _ => return None,
        }
    }
    Some(FetchAfter {
        sql: format!(
            "SELECT {select_sql} FROM {table} WHERE {}",
            conds.join(" AND ")
        ),
        params,
        use_last_insert_id: generated,
    })
}

// ---- literal script ---------------------------------------------------------------------------------------

/// `'text'`, with `E'…'` and doubled backslashes when the value holds backslashes. Same results as the
/// server's `quote_literal` (checked against it in the integration tests).
pub fn quote_literal(s: &str) -> String {
    if s.contains('\\') {
        format!("E'{}'", s.replace('\\', "\\\\").replace('\'', "''"))
    } else {
        format!("'{}'", s.replace('\'', "''"))
    }
}

impl PlannedStatement {
    /// The statement with every parameter replaced by an escaped PostgreSQL literal.
    pub fn to_literal_sql(&self) -> String {
        self.to_literal_sql_for(&crate::dialect::PostgresDialect)
    }

    /// The statement with every parameter replaced by an escaped literal (display and copy only).
    pub fn to_literal_sql_for(&self, dialect: &dyn crate::Dialect) -> String {
        let mut out = String::with_capacity(self.sql.len() + 32);
        for t in tokenize(&self.sql) {
            let text = &self.sql[t.range.clone()];
            if t.kind == TokenKind::Param
                && let Some(Some(v)) = text[1..]
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| self.params.get(n - 1))
            {
                out.push_str(&dialect.literal(v));
            } else if t.kind == TokenKind::Param {
                out.push_str("NULL");
            } else {
                out.push_str(text);
            }
        }
        out
    }
}

impl EditPlan {
    /// A runnable `BEGIN; …; COMMIT;` script. Never executed by SaveSlot.
    pub fn to_literal_script(&self) -> String {
        let mut s = String::from("BEGIN;\n");
        for st in &self.statements {
            s.push_str(&st.to_literal_sql_for(crate::dialect_for(self.engine)));
            s.push_str(";\n");
        }
        s.push_str("COMMIT;\n");
        s
    }
}

/// Why an apply failed, for the UI to map back to rows and cells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyError {
    /// A statement matched no row: the row changed (or vanished) since it was loaded.
    Conflict {
        origin: ChangeRef,
    },
    Db {
        origin: Option<ChangeRef>,
        error: crate::error::DbError,
    },
    /// The connection failed around `COMMIT`: the changes may or may not have been applied. Never retried.
    Ambiguous(String),
    /// Retries on `40001` ran out.
    RetriesExhausted {
        attempts: u32,
    },
    ReadOnly,
    Session(String),
}

/// Test hooks for the failure paths a real server rarely produces on demand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Chaos {
    #[default]
    None,
    /// Kill the connection between the last statement and `COMMIT` (an ambiguous commit).
    KillBeforeCommit,
    /// Fail the first `n` attempts with SQLSTATE `40001` just before `COMMIT`.
    SerializationFailures(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApplyOptions {
    /// Attempts including the first (retries happen only on `40001`).
    pub max_attempts: u32,
    pub chaos: Chaos,
}

impl Default for ApplyOptions {
    fn default() -> Self {
        Self {
            max_attempts: 5,
            chaos: Chaos::None,
        }
    }
}

/// How long to wait before attempt `attempt + 1` (1-based): 10 ms doubling to 500 ms, plus up to
/// 50% jitter, so two sessions that collided do not collide again in step.
pub fn retry_backoff(attempt: u32) -> std::time::Duration {
    let base = (10u64 << attempt.saturating_sub(1).min(6)).min(500);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos()) as u64;
    std::time::Duration::from_millis(base + nanos % (base / 2 + 1))
}

/// A successful apply.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ApplyOutcome {
    pub statements: usize,
    /// 1 when no retry was needed.
    pub attempts: u32,
    /// Rows returned by inserts (text values in `PlannedStatement::returning` order).
    pub inserted: Vec<(u64, Vec<Option<String>>)>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::describe::{ColumnDef, KeyDef};
    use crate::model::ObjectRef;
    use crate::schema::RelationKind;

    fn col(name: &str, ty: &str, nullable: bool) -> ColumnDef {
        ColumnDef {
            ordinal: 1,
            name: name.into(),
            type_name: ty.into(),
            type_oid: 0,
            nullable,
            default: None,
            generated: Generated::None,
            hidden: false,
            comment: None,
            collation: None,
        }
    }

    fn desc(columns: Vec<ColumnDef>, identity: RowIdentity) -> TableDescription {
        TableDescription {
            object: ObjectRef {
                database: "d".into(),
                schema: "public".into(),
                name: "users".into(),
            },
            kind: RelationKind::Table,
            comment: None,
            columns,
            primary_key: Some(KeyDef {
                name: "pk".into(),
                columns: vec![],
                definition: String::new(),
            }),
            unique_keys: vec![],
            foreign_keys: vec![],
            referenced_by: vec![],
            checks: vec![],
            indexes: vec![],
            partition: None,
            partition_of: None,
            view_definition: None,
            row_identity: identity,
        }
    }

    fn users() -> TableDescription {
        desc(
            vec![
                col("id", "integer", false),
                col("name", "character varying(20)", true),
                col("tags", "text[]", true),
                col("price", "numeric(10,2)", true),
            ],
            RowIdentity::PrimaryKey(vec!["id".into()]),
        )
    }

    fn key(v: &[&str]) -> RowKey {
        RowKey(v.iter().map(|s| s.to_string()).collect())
    }

    fn plan_ok(d: &TableDescription, cs: &ChangeSet) -> EditPlan {
        plan(d, cs, PlanOptions::default()).unwrap()
    }

    // ---- MySQL and MariaDB ----

    fn items() -> TableDescription {
        let mut id = col("id", "int", false);
        id.generated = Generated::IdentityByDefault;
        let mut d = desc(
            vec![
                id,
                col("name", "varchar(20)", true),
                col("qty", "int", true),
            ],
            RowIdentity::PrimaryKey(vec!["id".into()]),
        );
        d.object.schema = "shop".into();
        d.object.name = "items".into();
        d
    }

    fn plan_for(engine: crate::EngineKind, d: &TableDescription, cs: &ChangeSet) -> EditPlan {
        plan(
            d,
            cs,
            PlanOptions {
                read_only: false,
                engine,
            },
        )
        .unwrap()
    }

    #[test]
    fn sqlite_booleans_are_stored_as_one_and_zero() {
        let d = desc(
            vec![
                col("id", "INTEGER", false),
                col("ok", "BOOLEAN", true),
                col("note", "TEXT", true),
            ],
            RowIdentity::PrimaryKey(vec!["id".into()]),
        );
        let value = |v: &str| CellInput::Value(v.to_owned());
        let mut cs = ChangeSet::new();
        // The stored text is still compared as it was read, whatever it holds.
        cs.set_cell(&key(&["1"]), "ok", Some("t".into()), value("FALSE"))
            .unwrap();
        cs.set_cell(&key(&["1"]), "note", None, value("true"))
            .unwrap();
        let row = cs.add_row();
        cs.set_new_cell(row, "ok", Some(value("t"))).unwrap();
        let p = plan_for(crate::EngineKind::Sqlite, &d, &cs);
        let params = |i: usize| -> Vec<&str> {
            p.statements[i]
                .params
                .iter()
                .map(|p| p.as_deref().unwrap_or("NULL"))
                .collect()
        };
        assert_eq!(params(0), ["true", "0", "1", "NULL", "t"]);
        assert_eq!(params(1), ["1"]);
    }

    #[test]
    fn mysql_update_compares_edited_columns_with_binary_and_null_safe_equality() {
        let mut cs = ChangeSet::new();
        cs.set_cell(
            &key(&["7"]),
            "name",
            Some("abc".into()),
            CellInput::Value("x".into()),
        )
        .unwrap();
        let p = plan_for(crate::EngineKind::MySql, &items(), &cs);
        let st = &p.statements[0];
        assert_eq!(
            st.sql,
            "UPDATE `shop`.`items` SET `name` = $1 WHERE `id` = $2 \
             AND CAST(CAST(`name` AS CHAR) AS BINARY) <=> CAST($3 AS BINARY)"
        );
        assert_eq!(
            st.params,
            [Some("x".into()), Some("7".into()), Some("abc".into())]
        );
        let (positional, values) = crate::positionalize(&st.sql, &st.params, false).unwrap();
        assert!(positional.contains("<=> CAST(? AS BINARY)"), "{positional}");
        assert_eq!(values.len(), 3);
        assert!(st.returning.is_empty() && st.fetch_after.is_none());
    }

    #[test]
    fn mysql_delete_counts_matched_rows_instead_of_returning() {
        let mut cs = ChangeSet::new();
        cs.mark_delete(&key(&["7"]), [("qty".to_owned(), None)].into());
        let p = plan_for(crate::EngineKind::MariaDb, &items(), &cs);
        assert_eq!(
            p.statements[0].sql,
            "DELETE FROM `shop`.`items` WHERE `id` = $1 \
             AND CAST(CAST(`qty` AS CHAR) AS BINARY) <=> CAST($2 AS BINARY)"
        );
    }

    #[test]
    fn mysql_insert_without_returning_carries_a_reselect_by_identity() {
        let mut cs = ChangeSet::new();
        let n = cs.add_row();
        cs.set_new_cell(n, "id", Some(CellInput::Value("9".into())))
            .unwrap();
        cs.set_new_cell(n, "name", Some(CellInput::Value("z".into())))
            .unwrap();
        let p = plan_for(crate::EngineKind::MySql, &items(), &cs);
        let st = &p.statements[0];
        assert_eq!(
            st.sql,
            "INSERT INTO `shop`.`items` (`id`, `name`) VALUES ($1, $2)"
        );
        assert!(st.returning.is_empty());
        let f = st.fetch_after.as_ref().expect("a re-select");
        assert_eq!(
            f.sql,
            "SELECT CAST(`id` AS CHAR), CAST(`name` AS CHAR), CAST(`qty` AS CHAR) \
             FROM `shop`.`items` WHERE `id` = $1"
        );
        assert_eq!(f.params, [Some("9".into())]);
        assert!(!f.use_last_insert_id);
    }

    #[test]
    fn mysql_insert_of_an_auto_increment_key_reselects_by_last_insert_id() {
        let mut cs = ChangeSet::new();
        let n = cs.add_row();
        cs.set_new_cell(n, "name", Some(CellInput::Value("z".into())))
            .unwrap();
        let p = plan_for(crate::EngineKind::MySql, &items(), &cs);
        let f = p.statements[0].fetch_after.as_ref().expect("a re-select");
        assert!(
            f.sql.ends_with("WHERE `id` = LAST_INSERT_ID()"),
            "{}",
            f.sql
        );
        assert!(f.params.is_empty() && f.use_last_insert_id);

        // An empty row is `() VALUES ()`.
        let mut empty = ChangeSet::new();
        empty.add_row();
        let p = plan_for(crate::EngineKind::MySql, &items(), &empty);
        assert_eq!(
            p.statements[0].sql,
            "INSERT INTO `shop`.`items` () VALUES ()"
        );
    }

    #[test]
    fn mysql_insert_with_a_key_that_is_neither_given_nor_generated_has_no_reselect() {
        let d = desc(
            vec![col("code", "varchar(8)", false), col("name", "text", true)],
            RowIdentity::PrimaryKey(vec!["code".into()]),
        );
        let mut cs = ChangeSet::new();
        let n = cs.add_row();
        cs.set_new_cell(n, "name", Some(CellInput::Value("z".into())))
            .unwrap();
        let p = plan_for(crate::EngineKind::MySql, &d, &cs);
        assert!(p.statements[0].fetch_after.is_none());
    }

    #[test]
    fn mariadb_insert_keeps_returning() {
        let mut cs = ChangeSet::new();
        let n = cs.add_row();
        cs.set_new_cell(n, "name", Some(CellInput::Value("z".into())))
            .unwrap();
        let p = plan_for(crate::EngineKind::MariaDb, &items(), &cs);
        let st = &p.statements[0];
        assert_eq!(
            st.sql,
            "INSERT INTO `shop`.`items` (`name`) VALUES ($1) RETURNING \
             CAST(`id` AS CHAR), CAST(`name` AS CHAR), CAST(`qty` AS CHAR)"
        );
        assert_eq!(st.returning, ["id", "name", "qty"]);
        assert!(st.fetch_after.is_none());
    }

    #[test]
    fn duckdb_edits_count_rows_without_returning_and_bind_text() {
        let mut cs = ChangeSet::new();
        cs.set_cell(
            &key(&["7"]),
            "name",
            Some("abc".into()),
            CellInput::Value("x".into()),
        )
        .unwrap();
        let p = plan_for(crate::EngineKind::DuckDb, &items(), &cs);
        assert!(
            !p.statements[0].sql.contains("RETURNING"),
            "{}",
            p.statements[0].sql
        );
        assert!(
            p.statements[0].sql.contains("$1::VARCHAR::"),
            "{}",
            p.statements[0].sql
        );
        assert_eq!(p.statements[0].expect_rows, 1);

        let mut cs = ChangeSet::new();
        let n = cs.add_row();
        cs.set_new_cell(n, "name", Some(CellInput::Value("z".into())))
            .unwrap();
        let p = plan_for(crate::EngineKind::DuckDb, &items(), &cs);
        assert!(
            p.statements[0].sql.contains(" RETURNING \"id\"::VARCHAR"),
            "{}",
            p.statements[0].sql
        );
    }

    #[test]
    fn a_duckdb_union_column_is_refused_and_the_others_can_be_edited() {
        let mut d = items();
        d.columns
            .push(col("choice", "UNION(n INTEGER, s VARCHAR)", true));
        let options = PlanOptions {
            read_only: false,
            engine: crate::EngineKind::DuckDb,
        };
        let set = |column: &str| {
            let mut cs = ChangeSet::new();
            cs.set_cell(&key(&["7"]), column, None, CellInput::Value("1".into()))
                .unwrap();
            plan(&d, &cs, options)
        };
        assert_eq!(
            set("choice"),
            Err(PlanError::ColumnNotWritable {
                column: "choice".into(),
                why: "DuckDB's text for it does not keep each value's type",
            })
        );
        assert!(set("name").is_ok());
        let mut cs = ChangeSet::new();
        let n = cs.add_row();
        cs.set_new_cell(n, "choice", Some(CellInput::Value("1".into())))
            .unwrap();
        assert!(matches!(
            plan(&d, &cs, options),
            Err(PlanError::ColumnNotWritable { .. })
        ));
    }

    #[test]
    fn a_name_with_a_quote_and_a_backtick_is_quoted_for_the_engine_in_every_statement() {
        let mut d = desc(
            vec![col("i`d", "int", false), col("na\"me", "text", true)],
            RowIdentity::PrimaryKey(vec!["i`d".into()]),
        );
        d.object.schema = "s\"x".into();
        d.object.name = "t`b".into();
        let mut cs = ChangeSet::new();
        cs.set_cell(
            &key(&["1"]),
            "na\"me",
            Some("a".into()),
            CellInput::Value("b".into()),
        )
        .unwrap();
        cs.mark_delete(
            &key(&["2"]),
            [("na\"me".to_owned(), Some("a".to_owned()))].into(),
        );
        let n = cs.add_row();
        cs.set_new_cell(n, "na\"me", Some(CellInput::Value("c".into())))
            .unwrap();
        let my = plan_for(crate::EngineKind::MySql, &d, &cs);
        for st in &my.statements {
            assert!(st.sql.contains("`s\"x`.`t``b`"), "{}", st.sql);
            assert!(!st.sql.contains("\"s\"\"x\""), "{}", st.sql);
        }
        // Deletes come first, then updates.
        assert!(my.statements[0].sql.contains("`i``d` = $1"));
        assert!(my.statements[1].sql.contains("`na\"me` = $1"));
        let pg = plan_for(crate::EngineKind::Postgres, &d, &cs);
        assert!(
            pg.statements[0].sql.contains("\"s\"\"x\".\"t`b\""),
            "{}",
            pg.statements[0].sql
        );
    }

    #[test]
    fn the_copyable_script_for_mysql_uses_its_quotes_and_literals() {
        let mut cs = ChangeSet::new();
        cs.set_cell(
            &key(&["7"]),
            "name",
            Some("it's".into()),
            CellInput::Value("a\\b".into()),
        )
        .unwrap();
        let script = plan_for(crate::EngineKind::MySql, &items(), &cs).to_literal_script();
        assert_eq!(
            script,
            "BEGIN;\nUPDATE `shop`.`items` SET `name` = 'a\\\\b' WHERE `id` = '7' \
             AND CAST(CAST(`name` AS CHAR) AS BINARY) <=> CAST('it''s' AS BINARY);\nCOMMIT;\n"
        );
    }

    // ---- ChangeSet ----

    #[test]
    fn editing_a_cell_back_to_its_original_removes_the_change() {
        let mut cs = ChangeSet::new();
        let k = key(&["1"]);
        cs.set_cell(
            &k,
            "name",
            Some("Ann".into()),
            CellInput::Value("Bob".into()),
        )
        .unwrap();
        assert_eq!(cs.len(), 1);
        cs.set_cell(
            &k,
            "name",
            Some("Ann".into()),
            CellInput::Value("Ann".into()),
        )
        .unwrap();
        assert!(cs.is_empty(), "no empty update is left behind");
        cs.set_cell(&k, "name", None, CellInput::Null).unwrap();
        assert!(cs.is_empty(), "NULL over NULL is no change");
        cs.set_cell(&k, "name", Some("Ann".into()), CellInput::Null)
            .unwrap();
        assert_eq!(cs.len(), 1);
    }

    #[test]
    fn the_original_is_kept_from_the_first_edit() {
        let mut cs = ChangeSet::new();
        let k = key(&["1"]);
        cs.set_cell(&k, "name", Some("Ann".into()), CellInput::Value("B".into()))
            .unwrap();
        cs.set_cell(&k, "name", Some("B".into()), CellInput::Value("C".into()))
            .unwrap();
        assert_eq!(cs.update(&k).unwrap().original["name"], Some("Ann".into()));
        assert_eq!(
            cs.pending_value(&k, "name"),
            Some(&CellInput::Value("C".into()))
        );
        cs.revert_cell(&k, "name");
        assert!(cs.is_empty());
    }

    #[test]
    fn delete_replaces_edits_and_blocks_further_edits_until_unmarked() {
        let mut cs = ChangeSet::new();
        let k = key(&["1"]);
        cs.set_cell(&k, "name", Some("a".into()), CellInput::Null)
            .unwrap();
        cs.mark_delete(
            &k,
            BTreeMap::from([("name".to_owned(), Some("a".to_owned()))]),
        );
        assert_eq!((cs.len(), cs.is_deleted(&k)), (1, true));
        assert_eq!(
            cs.set_cell(&k, "name", Some("a".into()), CellInput::Null),
            Err(EditError::RowDeleted)
        );
        cs.unmark_delete(&k);
        assert!(cs.is_empty());
    }

    #[test]
    fn new_rows_are_removed_without_a_trace_and_counted_once() {
        let mut cs = ChangeSet::new();
        let a = cs.add_row();
        cs.set_new_cell(a, "name", Some(CellInput::Value("x".into())))
            .unwrap();
        cs.set_new_cell(a, "tags", Some(CellInput::Null)).unwrap();
        let b = cs.add_row();
        assert_eq!((cs.len(), cs.new_row_count()), (2, 2));
        cs.remove_new_row(a);
        assert_eq!(cs.len(), 1);
        assert_eq!(
            cs.set_new_cell(a, "name", None),
            Err(EditError::UnknownNewRow)
        );
        cs.discard_all();
        assert!(cs.is_empty());
        assert!(cs.add_row() > b, "ids are never reused");
    }

    #[test]
    fn counting_matches_the_acceptance_scenario() {
        // 3 cells across 2 rows + 1 insert + 1 delete = 5 changes.
        let mut cs = ChangeSet::new();
        cs.set_cell(
            &key(&["1"]),
            "name",
            Some("a".into()),
            CellInput::Value("b".into()),
        )
        .unwrap();
        cs.set_cell(
            &key(&["1"]),
            "price",
            Some("1".into()),
            CellInput::Value("2".into()),
        )
        .unwrap();
        cs.set_cell(&key(&["2"]), "name", Some("c".into()), CellInput::Null)
            .unwrap();
        cs.add_row();
        cs.mark_delete(&key(&["3"]), BTreeMap::new());
        assert_eq!(cs.len(), 5);
    }

    // ---- planner ----

    #[test]
    fn update_statement_shape_and_parameters() {
        let mut cs = ChangeSet::new();
        cs.set_cell(
            &key(&["5"]),
            "name",
            Some("Ann".into()),
            CellInput::Value("Bob".into()),
        )
        .unwrap();
        cs.set_cell(&key(&["5"]), "tags", None, CellInput::Value("{a,b}".into()))
            .unwrap();
        cs.set_cell(&key(&["5"]), "price", Some("9.99".into()), CellInput::Null)
            .unwrap();
        let p = plan_ok(&users(), &cs);
        let s = &p.statements[0];
        assert_eq!(
            s.sql,
            "UPDATE \"public\".\"users\" SET \"name\" = $1::text::character varying(20), \"price\" = NULL, \"tags\" = $2::text::text[] \
             WHERE \"id\" = $3::text::integer AND \"name\"::text IS NOT DISTINCT FROM $4::text AND \"price\"::text IS NOT DISTINCT FROM $5::text \
             AND \"tags\"::text IS NOT DISTINCT FROM $6::text RETURNING 1::text"
        );
        assert_eq!(
            s.params,
            [
                Some("Bob".into()),
                Some("{a,b}".into()),
                Some("5".into()),
                Some("Ann".into()),
                Some("9.99".into()),
                None
            ]
        );
        assert_eq!(
            (s.kind, s.expect_rows, &s.origin),
            (StatementKind::Update, 1, &ChangeRef::Update(key(&["5"])))
        );
    }

    #[test]
    fn set_default_and_set_null_have_no_parameters() {
        let mut cs = ChangeSet::new();
        cs.set_cell(&key(&["1"]), "name", Some("a".into()), CellInput::Default)
            .unwrap();
        let s = plan_ok(&users(), &cs).statements.remove(0);
        assert!(s.sql.contains("SET \"name\" = DEFAULT WHERE"), "{}", s.sql);
    }

    #[test]
    fn changing_a_primary_key_uses_the_original_in_the_where_clause() {
        let mut cs = ChangeSet::new();
        cs.set_cell(
            &key(&["5"]),
            "id",
            Some("5".into()),
            CellInput::Value("500".into()),
        )
        .unwrap();
        let s = plan_ok(&users(), &cs).statements.remove(0);
        assert_eq!(
            s.sql,
            "UPDATE \"public\".\"users\" SET \"id\" = $1::text::integer WHERE \"id\" = $2::text::integer RETURNING 1::text"
        );
        assert_eq!(s.params, [Some("500".into()), Some("5".into())]);
    }

    #[test]
    fn composite_and_unique_not_null_identities() {
        let d = desc(
            vec![
                col("a", "integer", false),
                col("b", "text", false),
                col("v", "text", true),
            ],
            RowIdentity::PrimaryKey(vec!["b".into(), "a".into()]),
        );
        let mut cs = ChangeSet::new();
        cs.set_cell(
            &key(&["x", "1"]),
            "v",
            Some("o".into()),
            CellInput::Value("n".into()),
        )
        .unwrap();
        let s = plan_ok(&d, &cs).statements.remove(0);
        assert!(
            s.sql
                .contains("WHERE \"b\" = $2::text::text AND \"a\" = $3::text::integer AND"),
            "{}",
            s.sql
        );
        assert_eq!(s.params[1..3], [Some("x".into()), Some("1".into())]);
        let d2 = desc(
            vec![col("email", "text", false), col("n", "text", true)],
            RowIdentity::UniqueNotNull(vec!["email".into()]),
        );
        let mut cs = ChangeSet::new();
        cs.set_cell(&key(&["a@b.c"]), "n", None, CellInput::Value("1".into()))
            .unwrap();
        assert!(
            plan_ok(&d2, &cs).statements[0]
                .sql
                .contains("WHERE \"email\" = $2::text::text")
        );
    }

    #[test]
    fn delete_checks_every_comparable_column_except_the_deny_list() {
        let d = desc(
            vec![
                col("id", "integer", false),
                col("name", "text", true),
                col("doc", "tsvector", true),
                col("blob", "bytea", true),
            ],
            RowIdentity::PrimaryKey(vec!["id".into()]),
        );
        let big = format!("\\x{}", "ab".repeat(1_100_000));
        let mut cs = ChangeSet::new();
        cs.mark_delete(
            &key(&["1"]),
            BTreeMap::from([
                ("id".into(), Some("1".into())),
                ("name".into(), None),
                ("doc".into(), Some("'a':1".into())),
                ("blob".into(), Some(big)),
            ]),
        );
        let s = plan_ok(&d, &cs).statements.remove(0);
        assert_eq!(
            s.sql,
            "DELETE FROM \"public\".\"users\" WHERE \"id\" = $1::text::integer AND \"name\"::text IS NOT DISTINCT FROM $2::text RETURNING 1::text"
        );
        assert_eq!(s.params, [Some("1".into()), None]);
        // A small bytea is compared.
        let mut cs = ChangeSet::new();
        cs.mark_delete(
            &key(&["1"]),
            BTreeMap::from([("blob".into(), Some("\\xdead".into()))]),
        );
        assert!(
            plan_ok(&d, &cs).statements[0]
                .sql
                .contains("\"blob\"::text IS NOT DISTINCT FROM")
        );
    }

    #[test]
    fn insert_omits_defaults_and_unset_columns_and_uses_default_values_when_empty() {
        let mut cs = ChangeSet::new();
        let a = cs.add_row();
        cs.set_new_cell(a, "name", Some(CellInput::Value("N".into())))
            .unwrap();
        cs.set_new_cell(a, "tags", Some(CellInput::Null)).unwrap();
        cs.set_new_cell(a, "price", Some(CellInput::Default))
            .unwrap();
        let b = cs.add_row();
        let p = plan_ok(&users(), &cs);
        let ret = "\"id\"::text, \"name\"::text, \"tags\"::text, \"price\"::text";
        assert_eq!(
            p.statements[0].sql,
            format!(
                "INSERT INTO \"public\".\"users\" (\"name\", \"tags\") VALUES ($1::text::character varying(20), NULL) RETURNING {ret}"
            )
        );
        assert_eq!(p.statements[0].params, [Some("N".into())]);
        assert_eq!(
            p.statements[1].sql,
            format!("INSERT INTO \"public\".\"users\" DEFAULT VALUES RETURNING {ret}")
        );
        assert_eq!(p.statements[1].origin, ChangeRef::Insert(b));
        assert_eq!(p.statements[0].returning, ["id", "name", "tags", "price"]);
    }

    #[test]
    fn statements_are_ordered_deletes_updates_inserts() {
        let mut cs = ChangeSet::new();
        cs.add_row();
        cs.set_cell(&key(&["2"]), "name", None, CellInput::Value("x".into()))
            .unwrap();
        cs.mark_delete(&key(&["3"]), BTreeMap::new());
        let kinds: Vec<_> = plan_ok(&users(), &cs)
            .statements
            .iter()
            .map(|s| s.kind)
            .collect();
        assert_eq!(
            kinds,
            [
                StatementKind::Delete,
                StatementKind::Update,
                StatementKind::Insert
            ]
        );
    }

    #[test]
    fn quoted_identifiers_and_user_defined_types() {
        let d = desc(
            vec![
                col("my id", "integer", false),
                col("we\"ird", "\"MyEnum\"", true),
                col("d", "public.my_domain", true),
            ],
            RowIdentity::PrimaryKey(vec!["my id".into()]),
        );
        let mut d = d;
        d.object.name = "T a\"ble".into();
        let mut cs = ChangeSet::new();
        cs.set_cell(
            &key(&["1"]),
            "we\"ird",
            Some("a".into()),
            CellInput::Value("b".into()),
        )
        .unwrap();
        let s = plan_ok(&d, &cs).statements.remove(0);
        assert_eq!(
            s.sql,
            "UPDATE \"public\".\"T a\"\"ble\" SET \"we\"\"ird\" = $1::text::\"MyEnum\" WHERE \"my id\" = $2::text::integer AND \"we\"\"ird\"::text IS NOT DISTINCT FROM $3::text RETURNING 1::text"
        );
    }

    #[test]
    fn crdb_hidden_rowid_identity() {
        let mut rowid = col("rowid", "bigint", false);
        rowid.hidden = true;
        let d = desc(
            vec![col("a", "integer", true), rowid],
            RowIdentity::PrimaryKey(vec!["rowid".into()]),
        );
        let mut cs = ChangeSet::new();
        cs.set_cell(
            &key(&["9001"]),
            "a",
            Some("1".into()),
            CellInput::Value("2".into()),
        )
        .unwrap();
        let s = plan_ok(&d, &cs).statements.remove(0);
        assert!(
            s.sql.contains("WHERE \"rowid\" = $2::text::bigint AND"),
            "{}",
            s.sql
        );
    }

    #[test]
    fn refusals() {
        let mut cs = ChangeSet::new();
        cs.set_cell(&key(&["1"]), "name", None, CellInput::Value("x".into()))
            .unwrap();
        assert_eq!(
            plan(
                &users(),
                &cs,
                PlanOptions {
                    read_only: true,
                    ..Default::default()
                }
            ),
            Err(PlanError::ReadOnlyProfile)
        );
        let d = desc(
            vec![col("a", "integer", true)],
            RowIdentity::None {
                reason: "views are read-only".into(),
            },
        );
        assert!(
            matches!(plan(&d, &cs, PlanOptions::default()), Err(PlanError::NotEditable(r)) if r.contains("views"))
        );
        assert_eq!(
            plan(&users(), &ChangeSet::new(), PlanOptions::default()),
            Err(PlanError::Empty)
        );
        // Wrong key arity (identity column not loaded).
        let mut cs = ChangeSet::new();
        cs.set_cell(&RowKey(vec![]), "name", None, CellInput::Value("x".into()))
            .unwrap();
        assert!(matches!(
            plan(&users(), &cs, PlanOptions::default()),
            Err(PlanError::MissingIdentityColumn(_))
        ));
        let mut cs = ChangeSet::new();
        cs.set_cell(&key(&["1"]), "nope", None, CellInput::Value("x".into()))
            .unwrap();
        assert_eq!(
            plan(&users(), &cs, PlanOptions::default()),
            Err(PlanError::UnknownColumn("nope".into()))
        );
    }

    #[test]
    fn generated_columns_are_rejected() {
        let mut total = col("total", "integer", true);
        total.generated = Generated::Stored("(a * 2)".into());
        let mut ident = col("seq", "integer", false);
        ident.generated = Generated::IdentityAlways;
        let mut by_default = col("seq2", "integer", false);
        by_default.generated = Generated::IdentityByDefault;
        let d = desc(
            vec![col("id", "integer", false), total, ident, by_default],
            RowIdentity::PrimaryKey(vec!["id".into()]),
        );
        for c in ["total", "seq"] {
            let mut cs = ChangeSet::new();
            cs.set_cell(&key(&["1"]), c, None, CellInput::Value("1".into()))
                .unwrap();
            assert!(
                matches!(
                    plan(&d, &cs, PlanOptions::default()),
                    Err(PlanError::ColumnNotWritable { .. })
                ),
                "{c}"
            );
            let mut cs = ChangeSet::new();
            let r = cs.add_row();
            cs.set_new_cell(r, c, Some(CellInput::Value("1".into())))
                .unwrap();
            assert!(plan(&d, &cs, PlanOptions::default()).is_err());
        }
        let mut cs = ChangeSet::new();
        cs.set_cell(&key(&["1"]), "seq2", None, CellInput::Value("1".into()))
            .unwrap();
        assert!(
            plan(&d, &cs, PlanOptions::default()).is_ok(),
            "BY DEFAULT identity is writable"
        );
    }

    // ---- literal script ----

    #[test]
    fn quote_literal_matches_server_semantics() {
        assert_eq!(quote_literal("plain"), "'plain'");
        assert_eq!(quote_literal("it's"), "'it''s'");
        assert_eq!(quote_literal("a\\b"), "E'a\\\\b'");
        assert_eq!(quote_literal("a\\'b"), "E'a\\\\''b'");
        assert_eq!(quote_literal("line\nbreak 😀"), "'line\nbreak 😀'");
        assert_eq!(quote_literal(""), "''");
    }

    #[test]
    fn literal_script_inlines_parameters() {
        let mut cs = ChangeSet::new();
        cs.set_cell(
            &key(&["5"]),
            "name",
            Some("O'Neil".into()),
            CellInput::Value("a\\b".into()),
        )
        .unwrap();
        cs.set_cell(&key(&["5"]), "tags", None, CellInput::Null)
            .ok();
        cs.mark_delete(&key(&["7"]), BTreeMap::from([("name".to_owned(), None)]));
        let script = plan_ok(&users(), &cs).to_literal_script();
        assert!(script.starts_with("BEGIN;\nDELETE FROM \"public\".\"users\" WHERE \"id\" = '7'::text::integer AND \"name\"::text IS NOT DISTINCT FROM NULL::text RETURNING 1::text;\n"), "{script}");
        assert!(script.contains("SET \"name\" = E'a\\\\b'::text::character varying(20) WHERE \"id\" = '5'::text::integer AND \"name\"::text IS NOT DISTINCT FROM 'O''Neil'::text"));
        assert!(script.ends_with("COMMIT;\n"));
        assert!(!script.contains('$'));
    }

    #[test]
    fn literal_script_only_replaces_real_parameters() {
        let st = PlannedStatement {
            sql: "UPDATE t SET a = $1::text, b = '$2' WHERE c = $10::text -- $3".into(),
            params: (1..=10).map(|i| Some(format!("v{i}"))).collect(),
            origin: ChangeRef::Insert(1),
            kind: StatementKind::Update,
            expect_rows: 1,
            returning: vec![],
            fetch_after: None,
        };
        assert_eq!(
            st.to_literal_sql(),
            "UPDATE t SET a = 'v1'::text, b = '$2' WHERE c = 'v10'::text -- $3"
        );
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;

    #[derive(Debug, Clone)]
    enum Op {
        Set(u8, u8, Option<u8>, u8),
        Null(u8, u8, Option<u8>),
        Revert(u8, u8),
        RevertRow(u8),
        Delete(u8),
        Unmark(u8),
        AddRow,
        SetNew(u8, u8, u8),
        RemoveNew(u8),
        Discard,
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            (0u8..4, 0u8..3, proptest::option::of(0u8..3), 0u8..3)
                .prop_map(|(k, c, o, v)| Op::Set(k, c, o, v)),
            (0u8..4, 0u8..3, proptest::option::of(0u8..3)).prop_map(|(k, c, o)| Op::Null(k, c, o)),
            (0u8..4, 0u8..3).prop_map(|(k, c)| Op::Revert(k, c)),
            (0u8..4).prop_map(Op::RevertRow),
            (0u8..4).prop_map(Op::Delete),
            (0u8..4).prop_map(Op::Unmark),
            Just(Op::AddRow),
            (0u8..6, 0u8..3, 0u8..3).prop_map(|(i, c, v)| Op::SetNew(i, c, v)),
            (0u8..6).prop_map(Op::RemoveNew),
            Just(Op::Discard),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(400))]

        #[test]
        fn any_sequence_of_operations_keeps_the_change_set_consistent(ops in proptest::collection::vec(op(), 0..60)) {
            let mut cs = ChangeSet::new();
            let key = |k: u8| RowKey(vec![k.to_string()]);
            let col = |c: u8| format!("c{c}");
            let val = |v: u8| v.to_string();
            for o in ops {
                match o {
                    Op::Set(k, c, orig, v) => { let _ = cs.set_cell(&key(k), &col(c), orig.map(val), CellInput::Value(val(v))); }
                    Op::Null(k, c, orig) => { let _ = cs.set_cell(&key(k), &col(c), orig.map(val), CellInput::Null); }
                    Op::Revert(k, c) => cs.revert_cell(&key(k), &col(c)),
                    Op::RevertRow(k) => cs.revert_row(&key(k)),
                    Op::Delete(k) => cs.mark_delete(&key(k), BTreeMap::new()),
                    Op::Unmark(k) => cs.unmark_delete(&key(k)),
                    Op::AddRow => { cs.add_row(); }
                    Op::SetNew(i, c, v) => { let _ = cs.set_new_cell(u64::from(i), &col(c), Some(CellInput::Value(val(v)))); }
                    Op::RemoveNew(i) => cs.remove_new_row(u64::from(i)),
                    Op::Discard => cs.discard_all(),
                }
                prop_assert!(cs.is_consistent());
                let counted = cs.updates().map(|(_, u)| u.set.len()).sum::<usize>() + cs.deletes().count() + cs.new_row_count();
                prop_assert_eq!(cs.len(), counted);
                prop_assert_eq!(cs.is_empty(), counted == 0);
            }
            cs.discard_all();
            prop_assert!(cs.is_empty());
        }

        #[test]
        fn literal_scripts_never_contain_parameters_and_escape_quotes(v in any::<String>()) {
            let st = PlannedStatement {
                sql: "UPDATE t SET a = $1::text::text WHERE b = $2::text::text".into(),
                params: vec![Some(v.clone()), None],
                origin: ChangeRef::Insert(1),
                kind: StatementKind::Update,
                expect_rows: 1,
                returning: vec![],
                fetch_after: None,
            };
            let lit = st.to_literal_sql();
            prop_assert!(lit.ends_with("= NULL::text::text"));
            // Inside the literal, every quote is doubled: stripping doubled quotes leaves only the two delimiters.
            let q = quote_literal(&v);
            let body = q.trim_start_matches('E');
            let inner = &body[1..body.len() - 1];
            prop_assert!(!inner.replace("''", "").contains('\''));
        }
    }
}
