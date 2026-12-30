//! The table dialog's copy of a table (Phase 14g): what the user edits, and the statements that
//! turn the table as it was read into the edited one. Renames are explicit (the diff never guesses
//! them), and a table that changed on the server is noticed and the edits moved onto the new
//! version. Pure: the dialog only shows and runs what this returns.

use std::collections::BTreeSet;

use saveslot_core::{
    Capabilities, EngineKind, IndexKey, SchemaStatement, dialect_for, sql::tokenize_dialect,
};
use saveslot_lang::sql_dialect;
use saveslot_model::{
    Body, Column, Constraint, ConstraintKind, DatabaseModel, ForeignRef, Index, Level,
    MySqlTableOptions, Object, ObjectId, ObjectKind, Partition, SchemaModel, TableBody, mentions,
};

use crate::ddl::{
    DdlError, DdlOptions, OnlineAlgorithm, OnlineLock, rename_column_with_change, script,
};
use crate::diff::{DiffOptions, Side, diff};

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftError {
    /// Something the user has to fix in the form.
    Invalid(String),
    Ddl(DdlError),
}

impl std::fmt::Display for DraftError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DraftError::Invalid(m) => f.write_str(m),
            DraftError::Ddl(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for DraftError {}

impl From<DdlError> for DraftError {
    fn from(e: DdlError) -> Self {
        DraftError::Ddl(e)
    }
}

fn invalid(message: impl Into<String>) -> DraftError {
    DraftError::Invalid(message.into())
}

#[derive(Debug, Clone)]
pub struct DraftColumn {
    /// The name the column had when it was read; `None` for a new column.
    pub origin: Option<String>,
    pub column: Column,
}

/// A partition to add to a partitioned table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewPartition {
    pub name: String,
    /// `FOR VALUES …` or `DEFAULT`.
    pub bound: String,
}

#[derive(Debug, Clone)]
pub struct TableDraft {
    engine: EngineKind,
    database: String,
    /// The table's schema as read.
    base: SchemaModel,
    /// The table's name when it was read; `None` for a new table.
    origin: Option<String>,
    pub name: String,
    pub comment: String,
    pub columns: Vec<DraftColumn>,
    /// Keys, foreign keys and checks. An empty name is given one.
    pub constraints: Vec<Constraint>,
    /// Indexes of their own; those behind keys are handled with the keys.
    pub indexes: Vec<Index>,
    /// Everything about the table the dialog does not edit.
    rest: TableBody,
    /// Partitions to create with or after the table.
    pub partitions: Vec<NewPartition>,
    /// What the server can do, where that depends on its version (`RENAME COLUMN`). The engine's
    /// own capabilities until [`TableDraft::set_capabilities`] says otherwise.
    caps: Capabilities,
    /// MySQL and MariaDB: how the server may run the `ALTER TABLE`.
    pub algorithm: Option<OnlineAlgorithm>,
    pub lock: Option<OnlineLock>,
}

/// Indexes behind a key constraint, or SQLite's automatic ones.
fn backs_a_constraint(t: &TableBody, i: &Index) -> bool {
    i.primary
        || i.name.starts_with("sqlite_autoindex_")
        || t.constraints.iter().any(|c| {
            c.name == i.name
                && matches!(c.kind, ConstraintKind::PrimaryKey | ConstraintKind::Unique)
        })
}

fn new_column(ordinal: usize, name: String, type_name: &str) -> Column {
    Column {
        auto_increment: false,
        on_update: None,
        invisible: false,
        unsigned: false,
        ordinal: u32::try_from(ordinal).unwrap_or(u32::MAX),
        name,
        type_name: type_name.to_owned(),
        nullable: true,
        default: None,
        identity: None,
        generated: None,
        hidden: false,
        collation: None,
        comment: None,
    }
}

pub fn new_constraint(kind: ConstraintKind) -> Constraint {
    Constraint {
        name: String::new(),
        kind,
        columns: Vec::new(),
        definition: String::new(),
        foreign: (kind == ConstraintKind::ForeignKey).then(|| ForeignRef {
            schema: String::new(),
            table: String::new(),
            columns: Vec::new(),
            on_update: "NO ACTION".into(),
            on_delete: "NO ACTION".into(),
            match_full: false,
        }),
        deferrable: false,
        initially_deferred: false,
        validated: true,
        check_expr: (kind == ConstraintKind::Check).then(String::new),
    }
}

pub fn new_index() -> Index {
    Index {
        name: String::new(),
        keys: Vec::new(),
        include: Vec::new(),
        unique: false,
        primary: false,
        method: String::new(),
        predicate: None,
        nulls_not_distinct: false,
        hash_buckets: None,
        definition: String::new(),
    }
}

/// `text` with the identifier `old` written as `new`. String literals and function names are left
/// alone. The server rewrites expressions the same way when something is renamed.
fn renamed_in(text: &str, old: &str, new: &str, engine: EngineKind) -> String {
    let quoted = dialect_for(engine)
        .quote_ident(new)
        .unwrap_or_else(|_| new.to_owned());
    // Backticks are what a MySQL or MariaDB expression quotes with; the PostgreSQL lexer does
    // not read them as one word.
    let tokens = tokenize_dialect(text, sql_dialect(engine), None);
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (n, t) in tokens.iter().enumerate() {
        let word = &text[t.range.clone()];
        let matches = match word
            .strip_prefix('"')
            .and_then(|w| w.strip_suffix('"'))
            .or_else(|| word.strip_prefix('`').and_then(|w| w.strip_suffix('`')))
        {
            Some(inner) => inner == old,
            None => !word.starts_with('\'') && word.eq_ignore_ascii_case(old),
        };
        let call = tokens[n + 1..]
            .iter()
            .map(|t| &text[t.range.clone()])
            .find(|w| !w.trim().is_empty())
            .is_some_and(|w| w.starts_with('('));
        if matches && !call {
            out.push_str(&text[at..t.range.start]);
            out.push_str(&quoted);
            at = t.range.end;
        }
    }
    out.push_str(&text[at..]);
    out
}

fn rename_in_list(list: &mut [String], old: &str, new: &str) {
    for name in list.iter_mut().filter(|n| *n == old) {
        *name = new.to_owned();
    }
}

/// Renames column `old` wherever the table itself names it.
fn rename_in_table(
    constraints: &mut [Constraint],
    indexes: &mut [Index],
    old: &str,
    new: &str,
    engine: EngineKind,
) {
    for c in constraints {
        rename_in_list(&mut c.columns, old, new);
        if let Some(e) = &mut c.check_expr {
            *e = renamed_in(e, old, new, engine);
        }
    }
    for i in indexes {
        for k in &mut i.keys {
            if k.expr == old {
                k.expr = new.to_owned();
            } else {
                k.expr = renamed_in(&k.expr, old, new, engine);
            }
        }
        rename_in_list(&mut i.include, old, new);
        if let Some(p) = &mut i.predicate {
            *p = renamed_in(p, old, new, engine);
        }
    }
}

impl TableDraft {
    /// A new table in `schema`, starting with an `id` primary key.
    pub fn create(engine: EngineKind, database: &str, schema: SchemaModel) -> Self {
        let integer = dialect_for(engine)
            .type_catalog()
            .iter()
            .find(|t| t.eq_ignore_ascii_case("bigint"))
            .or_else(|| {
                dialect_for(engine)
                    .type_catalog()
                    .iter()
                    .find(|t| t.eq_ignore_ascii_case("integer"))
            })
            .copied()
            .unwrap_or("integer");
        let mut id = new_column(1, "id".into(), integer);
        id.nullable = false;
        let mut key = new_constraint(ConstraintKind::PrimaryKey);
        key.columns = vec!["id".into()];
        Self {
            engine,
            database: database.to_owned(),
            base: schema,
            origin: None,
            name: String::new(),
            comment: String::new(),
            columns: vec![DraftColumn {
                origin: None,
                column: id,
            }],
            constraints: vec![key],
            indexes: Vec::new(),
            rest: TableBody::default(),
            partitions: Vec::new(),
            caps: engine.capabilities(),
            algorithm: None,
            lock: None,
        }
    }

    /// The table `name` of `schema`, read at [`Level::Sources`].
    pub fn modify(
        engine: EngineKind,
        database: &str,
        schema: SchemaModel,
        name: &str,
    ) -> Result<Self, DraftError> {
        let gone = || invalid(format!("there is no table named {name} any more"));
        let object = schema
            .objects
            .iter()
            .find(|o| o.meta.name == name && o.meta.kind.is_relation())
            .ok_or_else(gone)?;
        let Body::Table(t) = &object.body else {
            return Err(invalid(format!("{name} is not a table")));
        };
        let columns = t
            .columns
            .iter()
            .filter(|c| !c.hidden)
            .map(|c| DraftColumn {
                origin: Some(c.name.clone()),
                column: c.clone(),
            })
            .collect();
        let constraints = crate::diff::constraints(t, false)
            .into_iter()
            .cloned()
            .collect();
        let indexes = t
            .indexes
            .iter()
            .filter(|i| !backs_a_constraint(t, i))
            .cloned()
            .collect();
        Ok(Self {
            engine,
            database: database.to_owned(),
            origin: Some(name.to_owned()),
            name: name.to_owned(),
            comment: object.meta.comment.clone().unwrap_or_default(),
            columns,
            constraints,
            indexes,
            rest: t.clone(),
            partitions: Vec::new(),
            caps: engine.capabilities(),
            algorithm: None,
            lock: None,
            base: schema,
        })
    }

    /// The capabilities of the server the table is on: some depend on its version.
    pub fn set_capabilities(&mut self, caps: Capabilities) {
        self.caps = caps;
    }

    /// MySQL and MariaDB: engine, character set, collation, row format and `AUTO_INCREMENT` start
    /// as they are in the form (empty where the table says nothing).
    pub fn mysql_options(&self) -> MySqlTableOptions {
        self.rest.mysql.clone().unwrap_or_default()
    }

    pub fn set_mysql_options(&mut self, options: MySqlTableOptions) {
        self.rest.mysql = Some(options);
    }

    /// The table's storage, security and partitioning as they are in the form.
    pub fn options(&self) -> &TableBody {
        &self.rest
    }

    pub fn set_unlogged(&mut self, on: bool) {
        self.rest.unlogged = on;
    }

    pub fn set_row_security(&mut self, on: bool) {
        self.rest.row_security = on;
    }

    pub fn set_force_row_security(&mut self, on: bool) {
        self.rest.force_row_security = on;
    }

    /// `name=value` pairs.
    pub fn set_storage(&mut self, parameters: Vec<String>) {
        self.rest.storage = parameters;
    }

    pub fn set_tablespace(&mut self, name: &str) {
        self.rest.tablespace = Some(name.trim().to_owned()).filter(|n| !n.is_empty());
    }

    /// How a new table is partitioned; no engine changes it for a table that exists.
    pub fn set_partitioning(&mut self, strategy: Option<&str>, key: &str) {
        if !self.is_new() {
            return;
        }
        let partition = strategy.map(|strategy| Partition {
            strategy: Some(strategy.to_owned()),
            key: Some(key.to_owned()),
            ..Partition::default()
        });
        self.rest.partition = partition;
    }

    pub fn is_new(&self) -> bool {
        self.origin.is_none()
    }

    pub fn schema_name(&self) -> &str {
        &self.base.name
    }

    pub fn database(&self) -> &str {
        &self.database
    }

    pub fn engine(&self) -> EngineKind {
        self.engine
    }

    /// Whether columns of an existing table can be put in another order (by rebuilding it).
    pub fn can_reorder(&self) -> bool {
        self.is_new()
            || self
                .engine
                .capabilities()
                .contains(Capabilities::TABLE_REBUILD)
    }

    pub fn add_column(&mut self) {
        let mut n = self.columns.len() + 1;
        while self
            .columns
            .iter()
            .any(|c| c.column.name == format!("column{n}"))
        {
            n += 1;
        }
        let text = dialect_for(self.engine)
            .type_catalog()
            .iter()
            .find(|t| t.eq_ignore_ascii_case("text"))
            .copied()
            .unwrap_or("text");
        self.columns.push(DraftColumn {
            origin: None,
            column: new_column(n, format!("column{n}"), text),
        });
    }

    /// Removes a column, and the keys, checks and indexes that use it.
    pub fn remove_column(&mut self, at: usize) {
        if at >= self.columns.len() {
            return;
        }
        let name = self.columns.remove(at).column.name;
        self.constraints.retain(|c| {
            !c.columns.contains(&name)
                && c.check_expr.as_deref().is_none_or(|e| !mentions(e, &name))
        });
        self.indexes.retain(|i| {
            !i.include.contains(&name)
                && !i.keys.iter().any(|k| mentions(&k.expr, &name))
                && i.predicate.as_deref().is_none_or(|p| !mentions(p, &name))
        });
    }

    /// Renames a column, keeping the keys, checks and indexes that use it.
    pub fn rename_column(&mut self, at: usize, new: &str) {
        let Some(c) = self.columns.get_mut(at) else {
            return;
        };
        let old = std::mem::replace(&mut c.column.name, new.to_owned());
        // While the name is empty or another column's, typing has not finished.
        let shared = self
            .columns
            .iter()
            .filter(|c| c.column.name == old || c.column.name == new)
            .count()
            > 1;
        if !old.is_empty() && !new.is_empty() && !shared {
            rename_in_table(
                &mut self.constraints,
                &mut self.indexes,
                &old,
                new,
                self.engine,
            );
        }
    }

    pub fn move_column(&mut self, at: usize, up: bool) {
        let to = if up {
            at.checked_sub(1)
        } else {
            (at + 1 < self.columns.len()).then_some(at + 1)
        };
        if let Some(to) = to.filter(|_| self.can_reorder() && at < self.columns.len()) {
            self.columns.swap(at, to);
        }
    }

    /// SQLite: whether the column is in the key and, as the server has it, holds NULLs all the
    /// same. Everywhere else a key column is `NOT NULL` without being asked.
    pub fn key_takes_null(&self, column: &DraftColumn) -> bool {
        self.primary_key().contains(&column.column.name)
            && self
                .declared_nullable_key(column)
                .is_some_and(|was| self.rest.takes_null(was))
    }

    /// The column as it was read, if it was a key column without `NOT NULL`: only SQLite has them.
    fn declared_nullable_key(&self, column: &DraftColumn) -> Option<&Column> {
        let origin = column.origin.as_ref()?;
        let key = self
            .rest
            .constraints
            .iter()
            .find(|c| c.kind == ConstraintKind::PrimaryKey)?;
        let was = self.rest.columns.iter().find(|c| c.name == *origin)?;
        (key.columns.contains(origin) && was.nullable).then_some(was)
    }

    /// The primary key's columns, in key order.
    pub fn primary_key(&self) -> &[String] {
        self.constraints
            .iter()
            .find(|c| c.kind == ConstraintKind::PrimaryKey)
            .map_or(&[], |c| &c.columns)
    }

    /// Adds or removes `column` from the primary key.
    pub fn toggle_primary_key(&mut self, column: &str) {
        let at = self
            .constraints
            .iter()
            .position(|c| c.kind == ConstraintKind::PrimaryKey);
        match at {
            Some(at) => {
                let columns = &mut self.constraints[at].columns;
                match columns.iter().position(|c| c == column) {
                    Some(i) => {
                        columns.remove(i);
                    }
                    None => columns.push(column.to_owned()),
                }
                if columns.is_empty() {
                    self.constraints.remove(at);
                }
            }
            None => {
                let mut key = new_constraint(ConstraintKind::PrimaryKey);
                key.columns = vec![column.to_owned()];
                self.constraints.insert(0, key);
            }
        }
    }

    fn free_name(taken: &mut BTreeSet<String>, wanted: String) -> String {
        let mut name = wanted.clone();
        let mut n = 1;
        while !taken.insert(name.clone()) {
            name = format!("{wanted}{n}");
            n += 1;
        }
        name
    }

    /// The table as edited: names filled in, key columns `NOT NULL`, and the indexes behind the
    /// keys matching them.
    fn edited(&self) -> Result<TableBody, DraftError> {
        let table = self.name.trim();
        if table.is_empty() {
            return Err(invalid("The table needs a name."));
        }
        if self.columns.is_empty() {
            return Err(invalid("The table needs at least one column."));
        }
        let typeless = self
            .engine
            .capabilities()
            .contains(Capabilities::TABLE_REBUILD);
        let mut seen = BTreeSet::new();
        for c in &self.columns {
            let name = c.column.name.trim();
            if name.is_empty() {
                return Err(invalid("Every column needs a name."));
            }
            if !seen.insert(name.to_lowercase()) {
                return Err(invalid(format!("Two columns are named {name}.")));
            }
            if c.column.type_name.trim().is_empty() && !typeless {
                return Err(invalid(format!("Column {name} needs a type.")));
            }
        }
        let has = |name: &String| self.columns.iter().any(|c| c.column.name == *name);
        let mut taken: BTreeSet<String> = self
            .constraints
            .iter()
            .map(|c| c.name.clone())
            .chain(self.indexes.iter().map(|i| i.name.clone()))
            .filter(|n| !n.is_empty())
            .collect();
        let mut constraints = self.constraints.clone();
        for c in &mut constraints {
            let what = match c.kind {
                ConstraintKind::PrimaryKey => "The primary key",
                ConstraintKind::Unique => "A unique key",
                ConstraintKind::ForeignKey => "A foreign key",
                ConstraintKind::Check => "A check",
                ConstraintKind::Exclusion => "An exclusion constraint",
            };
            let needs_columns = matches!(
                c.kind,
                ConstraintKind::PrimaryKey | ConstraintKind::Unique | ConstraintKind::ForeignKey
            );
            if needs_columns && c.columns.is_empty() {
                return Err(invalid(format!("{what} needs at least one column.")));
            }
            if let Some(missing) = c.columns.iter().find(|n| needs_columns && !has(n)) {
                return Err(invalid(format!(
                    "{what} uses {missing}, which is not a column."
                )));
            }
            if let Some(f) = &c.foreign
                && (f.table.is_empty() || f.columns.len() != c.columns.len())
            {
                return Err(invalid(
                    "A foreign key needs a target table and as many target columns as its own.",
                ));
            }
            if c.kind == ConstraintKind::Check
                && c.check_expr.as_deref().is_some_and(|e| e.trim().is_empty())
            {
                return Err(invalid("A check needs an expression."));
            }
            if c.name.is_empty() {
                let columns = c.columns.join("_");
                let wanted = match c.kind {
                    ConstraintKind::PrimaryKey => format!("{table}_pkey"),
                    ConstraintKind::Unique => format!("{table}_{columns}_key"),
                    ConstraintKind::ForeignKey => format!("{table}_{columns}_fkey"),
                    ConstraintKind::Check => format!("{table}_check"),
                    ConstraintKind::Exclusion => format!("{table}_excl"),
                };
                c.name = Self::free_name(&mut taken, wanted);
            }
        }
        let mut indexes = self.indexes.clone();
        for i in &mut indexes {
            if i.keys.is_empty() || i.keys.iter().any(|k| k.expr.trim().is_empty()) {
                return Err(invalid("An index needs at least one column or expression."));
            }
            if i.name.is_empty() {
                let columns: Vec<String> = i
                    .keys
                    .iter()
                    .map(|k| {
                        k.expr
                            .chars()
                            .filter(|c| c.is_alphanumeric() || *c == '_')
                            .collect()
                    })
                    .collect();
                let wanted = format!("{table}_{}_idx", columns.join("_"));
                i.name = Self::free_name(&mut taken, wanted);
            }
        }
        // As read, but with the names the columns have now: the constraints have those too.
        let mut behind = self.rest.indexes.clone();
        for c in &self.columns {
            if let Some(old) = c.origin.as_ref().filter(|old| **old != c.column.name) {
                rename_in_table(&mut [], &mut behind, old, &c.column.name, self.engine);
            }
        }
        for c in &constraints {
            let primary = c.kind == ConstraintKind::PrimaryKey;
            if !primary && c.kind != ConstraintKind::Unique {
                continue;
            }
            // The index the server already has keeps its direction, `INCLUDE` and hashing.
            let existing = behind.iter().find(|i| {
                (i.name == c.name || (primary && i.primary))
                    && i.keys.iter().map(|k| &k.expr).eq(c.columns.iter())
            });
            let mut index = existing.cloned().unwrap_or_else(|| Index {
                keys: c
                    .columns
                    .iter()
                    .map(|n| IndexKey {
                        expr: n.clone(),
                        ..IndexKey::default()
                    })
                    .collect(),
                unique: true,
                method: "btree".into(),
                ..new_index()
            });
            index.name = c.name.clone();
            index.primary = primary;
            indexes.push(index);
        }
        let mut columns: Vec<Column> = self.columns.iter().map(|c| c.column.clone()).collect();
        let primary = self.primary_key();
        for (n, c) in columns.iter_mut().enumerate() {
            c.ordinal = u32::try_from(n + 1).unwrap_or(u32::MAX);
            c.name = c.name.trim().to_owned();
            c.type_name = c.type_name.trim().to_owned();
            // A SQLite key without NOT NULL is not given one unasked: a row may hold NULL.
            let kept = self
                .columns
                .get(n)
                .is_some_and(|d| self.declared_nullable_key(d).is_some());
            if primary.contains(&c.name) && !kept || c.identity.is_some() {
                c.nullable = false;
            }
        }
        // Hidden columns are the engine's: they stay as they were.
        columns.extend(self.rest.columns.iter().filter(|c| c.hidden).cloned());
        let autoincrement = self.rest.autoincrement && primary.len() == 1;
        let mut partition = self.rest.partition.clone();
        if self.is_new()
            && let Some(p) = &mut partition
            && p.strategy.is_some()
        {
            let key = p.key.as_deref().unwrap_or_default().trim().to_owned();
            if key.is_empty() {
                return Err(invalid("A partitioned table needs a partition key."));
            }
            p.key = Some(if key.starts_with('(') {
                key
            } else {
                format!("({key})")
            });
        }
        let partitioned = partition.as_ref().is_some_and(|p| p.strategy.is_some());
        if !self.partitions.is_empty() && !partitioned {
            return Err(invalid("Only a partitioned table can have partitions."));
        }
        if self
            .partitions
            .iter()
            .any(|p| p.name.trim().is_empty() || p.bound.trim().is_empty())
        {
            return Err(invalid(
                "Every partition needs a name and a bound, such as FOR VALUES IN (1) or DEFAULT.",
            ));
        }
        let mut body = TableBody {
            partition,
            columns,
            constraints,
            indexes,
            autoincrement,
            create_sql: None,
            ..self.rest.clone()
        };
        // A key column that could not hold NULL as it was (SQLite's rowid) still cannot.
        for (n, d) in self.columns.iter().enumerate() {
            let safe = self
                .declared_nullable_key(d)
                .is_some_and(|was| !self.rest.takes_null(was));
            let lost = body
                .columns
                .get(n)
                .is_some_and(|c| primary.contains(&c.name) && body.takes_null(c));
            if safe
                && lost
                && let Some(c) = body.columns.get_mut(n)
            {
                c.nullable = false;
            }
        }
        Ok(body)
    }

    /// `(old name, new name)` of the renamed columns.
    fn column_renames(&self) -> Result<Vec<(String, String)>, DraftError> {
        let renames: Vec<(String, String)> = self
            .columns
            .iter()
            .filter_map(|c| {
                let old = c.origin.clone()?;
                (old != c.column.name.trim()).then(|| (old, c.column.name.trim().to_owned()))
            })
            .collect();
        for (_, new) in &renames {
            if self.rest.columns.iter().any(|c| c.name == *new) {
                return Err(invalid(format!(
                    "{new} is still the name of another column. Rename or remove that one in a \
                     change of its own first."
                )));
            }
        }
        Ok(renames)
    }

    fn model(&self, schema: SchemaModel) -> DatabaseModel {
        DatabaseModel {
            name: self.database.clone(),
            schemas: vec![schema],
            shared: Vec::new(),
        }
    }

    /// The statements that make the server's table match the form: renames first, then what the
    /// diff finds. Empty when nothing changed.
    pub fn statements(&self) -> Result<Vec<SchemaStatement>, DraftError> {
        let body = self.edited()?;
        let dialect = dialect_for(self.engine);
        let name = self.name.trim();
        let quote = |n: &str| dialect.quote_ident(n).map_err(|e| invalid(e.to_string()));
        let schema = &self.base.name;
        let mut left = self.base.clone();
        let mut renames = Vec::new();
        if let Some(origin) = &self.origin {
            let object = format!("{schema}.{name}");
            let column_renames = self.column_renames()?;
            // MySQL and MariaDB refuse to rename a column that a check reads. The check goes
            // first and comes back with the new name: it is taken out of what the diff starts from,
            // so the diff adds it again if the form still has it.
            if self.engine.is_mysql_family() {
                let verb = if self.engine == EngineKind::MariaDb {
                    "CONSTRAINT"
                } else {
                    "CHECK"
                };
                for check in take_checks_reading(&mut left, origin, &column_renames) {
                    renames.push(SchemaStatement::new(
                        format!(
                            "ALTER TABLE {}.{} DROP {verb} {}",
                            quote(schema)?,
                            quote(origin)?,
                            quote(&check)?
                        ),
                        object.clone(),
                    ));
                }
            }
            if origin != name {
                if left
                    .objects
                    .iter()
                    .any(|o| o.meta.name == name && o.meta.kind.is_relation())
                {
                    return Err(invalid(format!("{schema}.{name} already exists.")));
                }
                renames.push(SchemaStatement::new(
                    format!(
                        "ALTER TABLE {}.{} RENAME TO {}",
                        quote(schema)?,
                        quote(origin)?,
                        quote(name)?
                    ),
                    object.clone(),
                ));
                rename_table(&mut left, origin, name, self.engine);
            }
            for (old, new) in column_renames {
                // Older MySQL and MariaDB servers know only `CHANGE`, which restates the column.
                let text = if self.engine.is_mysql_family()
                    && !self.caps.contains(Capabilities::RENAME_COLUMN)
                {
                    rename_column_with_change(
                        self.engine,
                        &self.model(left.clone()),
                        schema,
                        name,
                        &old,
                        &new,
                    )?
                } else {
                    format!(
                        "ALTER TABLE {}.{} RENAME COLUMN {} TO {}",
                        quote(schema)?,
                        quote(name)?,
                        quote(&old)?,
                        quote(&new)?
                    )
                };
                renames.push(SchemaStatement::new(text, object.clone()));
                rename_column(&mut left, name, &old, &new, self.engine);
            }
        } else if left
            .objects
            .iter()
            .any(|o| o.meta.name == name && o.meta.kind.is_relation())
        {
            return Err(invalid(format!("{schema}.{name} already exists.")));
        }

        let mut right = left.clone();
        let comment = Some(self.comment.clone()).filter(|c| !c.is_empty());
        match right
            .objects
            .iter_mut()
            .find(|o| !self.is_new() && o.meta.name == name && o.meta.kind.is_relation())
        {
            Some(o) => {
                o.body = Body::Table(body);
                o.meta.comment = comment;
            }
            None => {
                let mut o = Object::named(
                    ObjectId::path([schema.as_str(), name]),
                    name,
                    ObjectKind::Table,
                    Level::Sources,
                );
                o.body = Body::Table(body);
                o.meta.comment = comment;
                right.objects.push(o);
            }
        }
        // Spike S26: it refuses to rename what a view depends on.
        if !renames.is_empty() && self.something_reads_the_table() {
            if self.engine == EngineKind::Cockroach {
                return Err(invalid(
                    "CockroachDB cannot rename a table or column that a view or trigger uses. Drop \
                     it first, then rename.",
                ));
            }
            // They rename, and leave the view or trigger reading a name that is gone.
            if self.engine.is_mysql_family() {
                return Err(invalid(
                    "MySQL and MariaDB do not update a view or trigger that uses a renamed table or \
                     column: it would stop working. Drop it first, then rename and create it again.",
                ));
            }
        }
        for p in &self.partitions {
            let child = p.name.trim();
            if right
                .objects
                .iter()
                .any(|o| o.meta.name == child && o.meta.kind.is_relation())
            {
                return Err(invalid(format!("{schema}.{child} already exists.")));
            }
            let mut o = Object::named(
                ObjectId::path([schema.as_str(), child]),
                child,
                ObjectKind::Table,
                Level::Sources,
            );
            let columns = right
                .objects
                .iter()
                .find_map(|o| match &o.body {
                    Body::Table(t) if o.meta.name == name => Some(t.columns.clone()),
                    _ => None,
                })
                .unwrap_or_default();
            o.body = Body::Table(TableBody {
                columns,
                partition: Some(Partition {
                    parent: Some((schema.clone(), name.to_owned())),
                    bound: Some(p.bound.trim().to_owned()),
                    ..Partition::default()
                }),
                ..TableBody::default()
            });
            right.objects.push(o);
        }
        let (left, right) = (self.model(left), self.model(right));
        let side = |model| Side {
            model,
            engine: self.engine,
        };
        let compare = DiffOptions {
            ignore_owners: true,
            ignore_grants: true,
            compare_column_order: !self.is_new() && self.can_reorder(),
            ..DiffOptions::default()
        };
        let changes = diff(side(&left), side(&right), &compare).map_err(DdlError::Diff)?;
        // A view that has to be dropped and created again keeps its owner and privileges.
        let keep = DdlOptions {
            owners: true,
            grants: true,
            algorithm: self.algorithm,
            lock: self.lock,
            fixed_indexed_types: !self.caps.contains(Capabilities::RETYPE_INDEXED_COLUMN),
            ..DdlOptions::default()
        };
        let rest = script(&changes, side(&left), side(&right), &keep)?;
        // A rebuild recreates views and triggers from their text, which the server has not yet
        // rewritten for the new names.
        if !renames.is_empty()
            && rest.iter().any(|s| s.must_return_nothing)
            && self.something_reads_the_table()
        {
            return Err(invalid(
                "This change rebuilds the table, and views or triggers use it. Rename in one \
                 change and make the other changes in the next.",
            ));
        }
        renames.extend(rest);
        Ok(renames)
    }

    fn something_reads_the_table(&self) -> bool {
        let Some(origin) = &self.origin else {
            return false;
        };
        self.base.objects.iter().any(|o| match &o.body {
            Body::View(v) => v.definition.as_deref().is_some_and(|d| mentions(d, origin)),
            Body::Trigger(t) => {
                t.table.1 == *origin || t.definition.as_deref().is_some_and(|d| mentions(d, origin))
            }
            _ => false,
        })
    }

    /// What differs between the schema the form was filled from and `fresh`, as the statements
    /// that would make it, for the table and what a change to it can touch. Empty when the form is
    /// still up to date. SQLite, MySQL and MariaDB are read as whole schemas (ADR-072), so what has
    /// nothing to do with the table is left out here.
    pub fn changed_on_server(&self, fresh: &SchemaModel) -> Result<Vec<String>, DraftError> {
        let Some(origin) = &self.origin else {
            return Ok(Vec::new());
        };
        let mut names = related(&self.base, origin);
        names.extend(related(fresh, origin));
        let only = |schema: &SchemaModel| {
            let mut schema = schema.clone();
            schema.objects.retain(|o| concerns(o, &names));
            schema
        };
        let (base, fresh) = (only(&self.base), only(fresh));
        let (old, new) = (self.model(base.clone()), self.model(fresh.clone()));
        let side = |model| Side {
            model,
            engine: self.engine,
        };
        let compare = DiffOptions {
            ignore_owners: true,
            ignore_grants: true,
            ..DiffOptions::default()
        };
        let changes = diff(side(&old), side(&new), &compare).map_err(DdlError::Diff)?;
        // A change the generator cannot write still has to be reported.
        let mut found: Vec<String> =
            match script(&changes, side(&old), side(&new), &DdlOptions::default()) {
                Ok(statements) => statements.into_iter().map(|s| s.sql).collect(),
                Err(e) if !changes.is_empty() => vec![e.to_string()],
                Err(_) => Vec::new(),
            };
        let triggers = |s: &SchemaModel| {
            s.objects
                .iter()
                .filter_map(|o| match &o.body {
                    Body::Trigger(t) => Some((o.meta.name.clone(), t.definition.clone())),
                    _ => None,
                })
                .collect::<BTreeSet<_>>()
        };
        if triggers(&base) != triggers(&fresh) {
            found.push("Triggers of the schema changed.".into());
        }
        Ok(found)
    }

    /// Moves the edits onto `fresh`: what the user changed stays changed, everything else is taken
    /// from the server, so running the result does not undo someone else's work.
    pub fn rebase(&self, fresh: SchemaModel) -> Result<Self, DraftError> {
        let Some(origin) = &self.origin else {
            let mut out = self.clone();
            out.base = fresh;
            return Ok(out);
        };
        let was = Self::modify(self.engine, &self.database, self.base.clone(), origin)?;
        let mut out = Self::modify(self.engine, &self.database, fresh, origin)?;
        if self.name != was.name {
            out.name = self.name.clone();
        }
        if self.comment != was.comment {
            out.comment = self.comment.clone();
        }
        macro_rules! keep_option {
            ($($field:ident),+) => {$(
                if self.rest.$field != was.rest.$field {
                    out.rest.$field = self.rest.$field.clone();
                }
            )+};
        }
        keep_option!(
            unlogged,
            storage,
            tablespace,
            row_security,
            force_row_security
        );
        out.partitions = self.partitions.clone();
        for old in &was.columns {
            let name = &old.column.name;
            let mine = self
                .columns
                .iter()
                .find(|c| c.origin.as_ref() == Some(name));
            let at = out.columns.iter().position(|c| c.column.name == *name);
            match (mine, at) {
                (None, Some(at)) => {
                    out.columns.remove(at);
                }
                (Some(mine), Some(at)) if mine.column != old.column => {
                    let theirs = &mut out.columns[at].column;
                    macro_rules! keep {
                        ($($field:ident),+) => {$(
                            if mine.column.$field != old.column.$field {
                                theirs.$field = mine.column.$field.clone();
                            }
                        )+};
                    }
                    keep!(
                        name, type_name, nullable, default, identity, generated, collation, comment
                    );
                }
                // Removed on the server: an edit to it has nothing left to apply to.
                _ => {}
            }
        }
        out.columns
            .extend(self.columns.iter().filter(|c| c.origin.is_none()).cloned());
        out.constraints = merge(&was.constraints, &self.constraints, &out.constraints, |c| {
            &c.name
        });
        out.indexes = merge(&was.indexes, &self.indexes, &out.indexes, |i| &i.name);
        Ok(out)
    }
}

/// The names, in lower case, of the relations of `schema` that a change to `table` can touch: the
/// table, the views that read it and the views over those, the sequences it owns, its partitions
/// and the tables whose foreign keys point at it. The narrowed read finds the same ones by oid.
fn related(schema: &SchemaModel, table: &str) -> BTreeSet<String> {
    let is_table = |s: &str, name: &str| s == schema.name && name.eq_ignore_ascii_case(table);
    let mut names = BTreeSet::from([table.to_ascii_lowercase()]);
    names.extend(schema.objects.iter().filter_map(|o| {
        let touched = match &o.body {
            Body::Table(t) => {
                t.constraints
                    .iter()
                    .filter_map(|c| c.foreign.as_ref())
                    .any(|f| is_table(&f.schema, &f.table))
                    || t.partition
                        .as_ref()
                        .and_then(|p| p.parent.as_ref())
                        .is_some_and(|(s, name)| is_table(s, name))
            }
            Body::Sequence(q) => q
                .owned_by
                .as_ref()
                .is_some_and(|(s, name, _)| is_table(s, name)),
            _ => false,
        };
        touched.then(|| o.meta.name.to_ascii_lowercase())
    }));
    let mut read = vec![table.to_owned()];
    while let Some(name) = read.pop() {
        for o in &schema.objects {
            if let Body::View(v) = &o.body
                && v.definition.as_deref().is_some_and(|d| mentions(d, &name))
                && names.insert(o.meta.name.to_ascii_lowercase())
            {
                read.push(o.meta.name.clone());
            }
        }
    }
    names
}

/// Whether `o` is one of the relations `names`, or a trigger that fires on or reads one.
fn concerns(o: &Object, names: &BTreeSet<String>) -> bool {
    match &o.body {
        Body::Trigger(t) => {
            names.contains(&t.table.1.to_ascii_lowercase())
                || t.definition
                    .as_deref()
                    .is_some_and(|d| names.iter().any(|n| mentions(d, n)))
        }
        Body::Table(_) | Body::View(_) | Body::Sequence(_) => {
            names.contains(&o.meta.name.to_ascii_lowercase())
        }
        _ => false,
    }
}

/// Three-way merge of named items: the user's additions, removals and edits over the server's
/// list.
fn merge<T: Clone + PartialEq>(
    was: &[T],
    mine: &[T],
    theirs: &[T],
    name: fn(&T) -> &String,
) -> Vec<T> {
    let named = |list: &[T], n: &String| list.iter().find(|i| name(i) == n).cloned();
    let mut out = Vec::new();
    for t in theirs {
        match (named(was, name(t)), named(mine, name(t))) {
            (Some(_), None) => {}
            (Some(old), Some(new)) if old != new => out.push(new),
            _ => out.push(t.clone()),
        }
    }
    out.extend(
        mine.iter()
            .filter(|m| named(was, name(m)).is_none())
            .cloned(),
    );
    out
}

/// Takes the checks of `table` that read a column about to be renamed out of `schema`, and gives
/// their names.
fn take_checks_reading(
    schema: &mut SchemaModel,
    table: &str,
    renames: &[(String, String)],
) -> Vec<String> {
    let mut taken = Vec::new();
    for o in schema
        .objects
        .iter_mut()
        .filter(|o| o.meta.name == table && o.meta.kind.is_relation())
    {
        let Body::Table(t) = &mut o.body else {
            continue;
        };
        t.constraints.retain(|c| {
            let text = c.check_expr.as_deref().unwrap_or(&c.definition);
            let reads = c.kind == ConstraintKind::Check
                && renames.iter().any(|(old, _)| mentions(text, old));
            if reads {
                taken.push(c.name.clone());
            }
            !reads
        });
    }
    taken
}

fn rename_table(schema: &mut SchemaModel, old: &str, new: &str, engine: EngineKind) {
    let own = schema.name.clone();
    for o in &mut schema.objects {
        if o.meta.name == old && o.meta.kind.is_relation() {
            o.meta.name = new.to_owned();
        }
        match &mut o.body {
            Body::Table(t) => {
                for f in t.constraints.iter_mut().filter_map(|c| c.foreign.as_mut()) {
                    if f.schema == own && f.table == old {
                        f.table = new.to_owned();
                    }
                }
            }
            Body::View(v) => {
                if let Some(d) = &mut v.definition {
                    *d = renamed_in(d, old, new, engine);
                }
            }
            Body::Trigger(t) if t.table.1 == old => t.table.1 = new.to_owned(),
            Body::Sequence(q) => {
                if let Some((_, table, _)) = &mut q.owned_by
                    && table == old
                {
                    *table = new.to_owned();
                }
            }
            _ => {}
        }
    }
}

fn rename_column(schema: &mut SchemaModel, table: &str, old: &str, new: &str, engine: EngineKind) {
    let own = schema.name.clone();
    for o in &mut schema.objects {
        let this = o.meta.name == table;
        match &mut o.body {
            Body::Table(t) => {
                if this {
                    for c in t.columns.iter_mut().filter(|c| c.name == old) {
                        c.name = new.to_owned();
                    }
                    for c in t.columns.iter_mut() {
                        if let Some(g) = &mut c.generated {
                            g.expr = renamed_in(&g.expr, old, new, engine);
                        }
                    }
                    rename_in_table(&mut t.constraints, &mut t.indexes, old, new, engine);
                }
                for f in t.constraints.iter_mut().filter_map(|c| c.foreign.as_mut()) {
                    if f.schema == own && f.table == table {
                        rename_in_list(&mut f.columns, old, new);
                    }
                }
            }
            Body::View(v) => {
                if let Some(d) = &mut v.definition
                    && mentions(d, table)
                {
                    *d = renamed_in(d, old, new, engine);
                }
            }
            Body::Sequence(q) => {
                if let Some((_, t, c)) = &mut q.owned_by
                    && t == table
                    && c == old
                {
                    *c = new.to_owned();
                }
            }
            _ => {}
        }
    }
}
