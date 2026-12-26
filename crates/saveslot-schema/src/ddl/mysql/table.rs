//! Tables: `CREATE TABLE` with its options, and `ALTER TABLE` as one statement per change.

use saveslot_core::{IndexKey, SchemaStatement, dialect_for};
use saveslot_model::{
    Column, Constraint, ConstraintKind, Index, Object, ObjectKey, TableBody, mentions,
};

use super::{DdlError, Generator};
use crate::applied::{behind_foreign_key, has_index_for};
use crate::ddl::{backing, check_expression, column_of, table_of};
use crate::diff::{AlterOp, Change, ChangeKind, ColumnChange, Subject, constraints, plain_indexes};
use crate::names::{prefixed, unquoted};

/// The clauses of every change to one table, and where in the script its statement goes.
pub(super) struct PendingAlter {
    key: ObjectKey,
    /// Index into the generator's output of the empty statement that holds the place.
    slot: usize,
    clauses: Vec<(Rank, String)>,
    destructive: Vec<String>,
}

/// The order clauses of one `ALTER TABLE` run in: what goes first frees names and columns the
/// later clauses reuse.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    DropConstraint,
    DropIndex,
    DropColumn,
    Modify,
    AddColumn,
    AddIndex,
    AddConstraint,
    Options,
}

impl Generator<'_> {
    fn literal(&self, text: &str) -> String {
        dialect_for(self.w.engine).literal(text)
    }

    pub(super) fn column_definition(&self, t: &TableBody, c: &Column) -> Result<String, DdlError> {
        let mut out = format!("{} {}", self.w.quote(&c.name)?, c.type_name);
        if c.unsigned && !c.type_name.to_ascii_lowercase().contains("unsigned") {
            out.push_str(" UNSIGNED");
        }
        // A column that has the table's collation says nothing: it follows the table.
        let table_collation = t.mysql.as_ref().map(|m| m.collation.as_str());
        if let Some(collation) = c
            .collation
            .as_deref()
            .filter(|c| !c.is_empty() && Some(*c) != table_collation)
        {
            out.push_str(&format!(" COLLATE {collation}"));
        }
        if let Some(g) = &c.generated {
            let storage = if g.stored { "STORED" } else { "VIRTUAL" };
            out.push_str(&format!(" GENERATED ALWAYS AS ({}) {storage}", g.expr));
            if !c.nullable {
                out.push_str(" NOT NULL");
            }
        } else {
            if !c.nullable {
                out.push_str(" NOT NULL");
            } else if c.type_name.to_ascii_lowercase().starts_with("timestamp") {
                // Without this an old server makes the first `timestamp` column NOT NULL.
                out.push_str(" NULL");
            }
            if let Some(default) = &c.default {
                out.push_str(&format!(" DEFAULT {default}"));
            }
            if c.auto_increment {
                out.push_str(" AUTO_INCREMENT");
            }
            if let Some(on_update) = &c.on_update {
                out.push_str(&format!(" ON UPDATE {on_update}"));
            }
        }
        if let Some(comment) = &c.comment {
            out.push_str(&format!(" COMMENT {}", self.literal(comment)));
        }
        if c.invisible {
            out.push_str(" INVISIBLE");
        }
        Ok(out)
    }

    /// A key of an index: a column (with its prefix length, if any) is quoted; anything else is
    /// an expression, which MySQL wants in parentheses of its own.
    fn key_text(&self, columns: &[Column], k: &IndexKey) -> Result<String, DdlError> {
        let named = |n: &str| columns.iter().any(|c| c.name == n);
        let whole = unquoted(&k.expr);
        let mut out = if named(&k.expr) {
            self.w.quote(&k.expr)?
        } else if let Some(column) = whole.filter(|c| named(c)) {
            self.w.quote(&column)?
        } else if let Some((column, length)) = prefixed(&k.expr).filter(|(c, _)| named(c)) {
            format!("{}({length})", self.w.quote(&column)?)
        } else {
            format!("({})", k.expr)
        };
        if k.descending {
            out.push_str(" DESC");
        }
        Ok(out)
    }

    fn keys(&self, columns: &[Column], keys: &[IndexKey]) -> Result<String, DdlError> {
        let parts = keys
            .iter()
            .map(|k| self.key_text(columns, k))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(parts.join(", "))
    }

    /// The key list of a primary or unique key: the backing index knows the prefix lengths and
    /// directions that the constraint's plain column list does not.
    fn constraint_keys(&self, t: &TableBody, c: &Constraint) -> Result<String, DdlError> {
        match backing(t, c) {
            Some(i) if !i.keys.is_empty() => self.keys(&t.columns, &i.keys),
            _ => self.w.list(&c.columns),
        }
    }

    pub(super) fn index_clause(&self, t: &TableBody, i: &Index) -> Result<String, DdlError> {
        // Writing the index without what these servers lack would make a different index.
        let lacks = if i.predicate.is_some() {
            Some("a partial index (WHERE)")
        } else if !i.include.is_empty() {
            Some("INCLUDE columns")
        } else if i.nulls_not_distinct {
            Some("NULLS NOT DISTINCT")
        } else {
            None
        };
        if let Some(what) = lacks {
            return Err(Self::unsupported(
                &i.name,
                format!("MySQL and MariaDB indexes have no {what}"),
            ));
        }
        let kind = match i.method.to_ascii_uppercase().as_str() {
            "FULLTEXT" => "FULLTEXT ",
            "SPATIAL" | "RTREE" => "SPATIAL ",
            _ if i.unique => "UNIQUE ",
            _ => "",
        };
        let using = if i.method.eq_ignore_ascii_case("HASH") {
            " USING HASH"
        } else {
            ""
        };
        Ok(format!(
            "{kind}KEY {} ({}){using}",
            self.w.quote(&i.name)?,
            self.keys(&t.columns, &i.keys)?
        ))
    }

    /// The clause that declares `c`, as it is written inside `CREATE TABLE` and after `ADD`.
    pub(super) fn constraint_clause(
        &self,
        t: &TableBody,
        c: &Constraint,
        object: &str,
    ) -> Result<String, DdlError> {
        match c.kind {
            ConstraintKind::PrimaryKey => {
                Ok(format!("PRIMARY KEY ({})", self.constraint_keys(t, c)?))
            }
            ConstraintKind::Unique => Ok(format!(
                "UNIQUE KEY {} ({})",
                self.w.quote(&c.name)?,
                self.constraint_keys(t, c)?
            )),
            ConstraintKind::ForeignKey => {
                let Some(f) = &c.foreign else {
                    return Err(Self::unsupported(object, "the foreign key has no target"));
                };
                if c.deferrable {
                    return Err(Self::unsupported(
                        object,
                        "MySQL and MariaDB cannot defer a foreign key",
                    ));
                }
                let mut out = format!(
                    "CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {} ({})",
                    self.w.quote(&c.name)?,
                    self.w.list(&c.columns)?,
                    self.w.qualified(&f.schema, &f.table)?,
                    self.w.list(&f.columns)?,
                );
                for (event, action) in [("DELETE", &f.on_delete), ("UPDATE", &f.on_update)] {
                    if !action.is_empty() && action != "NO ACTION" {
                        out.push_str(&format!(" ON {event} {action}"));
                    }
                }
                Ok(out)
            }
            ConstraintKind::Check => {
                let Some(expr) = check_expression(c) else {
                    return Err(Self::unsupported(object, "the check has no expression"));
                };
                let mut out = format!("CONSTRAINT {} CHECK ({expr})", self.w.quote(&c.name)?);
                if !c.validated {
                    if self.mariadb {
                        return Err(Self::unsupported(
                            object,
                            "MariaDB cannot leave a check unenforced",
                        ));
                    }
                    out.push_str(" NOT ENFORCED");
                }
                Ok(out)
            }
            ConstraintKind::Exclusion => Err(Self::unsupported(
                object,
                "MySQL and MariaDB have no exclusion constraints",
            )),
        }
    }

    /// `ENGINE=… DEFAULT CHARSET=… COMMENT=…`: the options a table is created with.
    fn table_option_text(&self, o: &Object, t: &TableBody) -> String {
        let mut parts = Vec::new();
        if let Some(m) = &t.mysql {
            if !m.engine.is_empty() {
                parts.push(format!("ENGINE={}", m.engine));
            }
            if !m.charset.is_empty() {
                parts.push(format!("DEFAULT CHARSET={}", m.charset));
            }
            if !m.collation.is_empty() {
                parts.push(format!("COLLATE={}", m.collation));
            }
            if !m.row_format.is_empty() {
                parts.push(format!("ROW_FORMAT={}", m.row_format.to_ascii_uppercase()));
            }
            // A counter of 1 is what a new table has anyway.
            if let Some(n) = m.auto_increment.filter(|n| *n > 1) {
                parts.push(format!("AUTO_INCREMENT={n}"));
            }
        }
        if let Some(comment) = &o.meta.comment {
            parts.push(format!("COMMENT={}", self.literal(comment)));
        }
        parts.join(" ")
    }

    pub(super) fn create_table(
        &mut self,
        key: &ObjectKey,
        o: &Object,
        t: &TableBody,
    ) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let qualified = self.w.qualified(&key.schema, &key.name)?;
        if t.columns.is_empty() {
            return Err(Self::unsupported(
                &name,
                "a table needs at least one column",
            ));
        }
        let mut lines = Vec::new();
        for c in &t.columns {
            lines.push(self.column_definition(t, c)?);
        }
        // Foreign keys come after every table exists: the diff adds them as changes of their own.
        for c in constraints(t, false) {
            if c.kind != ConstraintKind::ForeignKey {
                lines.push(self.constraint_clause(t, c, &name)?);
            }
        }
        for i in plain_indexes(t, false, self.left.engine) {
            lines.push(self.index_clause(t, i)?);
        }
        let guard = self.if_not_exists();
        let mut sql = format!(
            "CREATE TABLE {guard}{qualified} (\n    {}\n)",
            lines.join(",\n    ")
        );
        let options = self.table_option_text(o, t);
        if !options.is_empty() {
            sql.push(' ');
            sql.push_str(&options);
        }
        self.raw(&sql, &name);
        Ok(())
    }

    pub(super) fn alter_table(
        &mut self,
        key: &ObjectKey,
        ops: &[AlterOp],
        change: &Change,
    ) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let qualified = self.w.qualified(&key.schema, &key.name)?;
        let mut clauses: Vec<(Rank, String)> = Vec::new();
        for op in ops {
            // A foreign key has a statement of its own: it must come after the keys it points at
            // exist and before they are dropped, which is the order the diff gives these changes.
            if let Some(clause) = self.foreign_key_clause(key, op, &name)? {
                if let AlterOp::AddConstraint(n) = op
                    && self.index_gives_way(key, n)?
                    && let Some(drop) = self.drop_index_in_the_way(key, n)?
                {
                    self.pending_alter(key, &name).clauses.push(drop);
                }
                self.emit(
                    &format!("ALTER TABLE {qualified} {clause}"),
                    &name,
                    &change.destructive,
                );
                continue;
            }
            self.alter_clause(key, op, ops, &name, &mut clauses)?;
        }
        if clauses.is_empty() {
            return Ok(());
        }
        let pending = self.pending_alter(key, &name);
        pending.clauses.append(&mut clauses);
        if let Some(why) = &change.destructive
            && !pending.destructive.contains(why)
        {
            pending.destructive.push(why.clone());
        }
        Ok(())
    }

    /// The collected `ALTER TABLE` of the table, with a place held for it from now on.
    fn pending_alter(&mut self, key: &ObjectKey, name: &str) -> &mut PendingAlter {
        let at = match self.pending.iter().position(|p| p.key == *key) {
            Some(at) => at,
            None => {
                self.w.out.push(SchemaStatement::new(String::new(), name));
                self.pending.push(PendingAlter {
                    key: key.clone(),
                    slot: self.w.out.len() - 1,
                    clauses: Vec::new(),
                    destructive: Vec::new(),
                });
                self.pending.len() - 1
            }
        };
        &mut self.pending[at]
    }

    /// Writes each table's collected clauses into the place held for it, drops the places that
    /// stayed empty.
    pub(super) fn finish_alters(&mut self, changes: &[Change]) -> Result<(), DdlError> {
        let pending = std::mem::take(&mut self.pending);
        for mut p in pending {
            let mut indexes = self.foreign_key_indexes(&p.key, changes)?;
            p.clauses.append(&mut indexes);
            p.clauses.sort_by_key(|(rank, _)| *rank);
            let Ok(qualified) = self.w.qualified(&p.key.schema, &p.key.name) else {
                continue;
            };
            let mut list: Vec<String> = p.clauses.into_iter().map(|(_, c)| c).collect();
            if let Some(a) = self.options.algorithm {
                list.push(format!("ALGORITHM={}", a.keyword()));
            }
            if let Some(l) = self.options.lock {
                list.push(format!("LOCK={}", l.keyword()));
            }
            let statement = &mut self.w.out[p.slot];
            statement.sql = format!("ALTER TABLE {qualified} {}", list.join(", "));
            if !p.destructive.is_empty() {
                statement.destructive = Some(p.destructive.join("; "));
            }
        }
        self.w.out.retain(|s| !s.sql.is_empty());
        Ok(())
    }

    /// An index for each foreign key that stays on the table and loses the last one it can use.
    /// The servers refuse the `ALTER TABLE` that drops that one unless the same statement brings
    /// another (1553, or errno 150 where MariaDB copies the table). The comparison has no change
    /// for it: an index called like a foreign key is the one a server makes by itself.
    fn foreign_key_indexes(
        &self,
        key: &ObjectKey,
        changes: &[Change],
    ) -> Result<Vec<(Rank, String)>, DdlError> {
        let (old, new) = (table_of(self.left, key)?, table_of(self.right, key)?);
        // One that is only taken off for a while gets its index when it comes back.
        let taken_off = |name: &str| {
            changes.iter().any(|c| {
                matches!((&c.object, &c.kind), (Subject::Object(k), ChangeKind::Alter(ops))
                    if k == key && ops.iter().any(
                        |op| matches!(op, AlterOp::DropConstraint(n) if n == name)))
            })
        };
        let mut added: Vec<&[String]> = Vec::new();
        let mut out = Vec::new();
        for c in &old.constraints {
            if c.kind != ConstraintKind::ForeignKey
                || taken_off(&c.name)
                || !has_index_for(self.w.engine, old, &c.columns)
                || has_index_for(self.w.engine, new, &c.columns)
                || added.iter().any(|columns| columns.starts_with(&c.columns))
            {
                continue;
            }
            if new
                .indexes
                .iter()
                .any(|i| i.name.eq_ignore_ascii_case(&c.name))
            {
                return Err(Self::unsupported(
                    &format!("{}.{}", key.schema, key.name),
                    format!(
                        "the foreign key {} needs an index on {}, and its name is taken by an \
                         index on something else. Keep the index it uses now.",
                        c.name,
                        c.columns.join(", ")
                    ),
                ));
            }
            added.push(&c.columns);
            out.push((
                Rank::AddIndex,
                format!(
                    "ADD KEY {} ({})",
                    self.w.quote(&c.name)?,
                    self.w.list(&c.columns)?
                ),
            ));
        }
        Ok(out)
    }

    /// `DROP INDEX`, when the table gets an index `name` while the one of a foreign key called like
    /// it is there: that one outlives its foreign key, and the servers refuse a second index of the
    /// name (1061). The comparison lists it as part of the foreign key, so no change drops it.
    fn drop_index_in_the_way(
        &self,
        key: &ObjectKey,
        name: &str,
    ) -> Result<Option<(Rank, String)>, DdlError> {
        // A new table has none.
        let there = table_of(self.left, key).is_ok_and(|old| {
            behind_foreign_key(old, name) && old.indexes.iter().any(|i| i.name == name)
        });
        Ok(if there {
            let clause = format!("DROP INDEX {}", self.w.quote(name)?);
            Some((Rank::DropIndex, clause))
        } else {
            None
        })
    }

    /// Whether the table no longer has the index `name` it had, or has another one of that name.
    fn index_gives_way(&self, key: &ObjectKey, name: &str) -> Result<bool, DdlError> {
        let Ok(old) = table_of(self.left, key) else {
            return Ok(false);
        };
        let named = |t: &TableBody| t.indexes.iter().find(|i| i.name == name).cloned();
        Ok(named(old) != named(table_of(self.right, key)?))
    }

    /// `ADD CONSTRAINT … FOREIGN KEY …` or `DROP FOREIGN KEY …`, when `op` is one.
    fn foreign_key_clause(
        &self,
        key: &ObjectKey,
        op: &AlterOp,
        name: &str,
    ) -> Result<Option<String>, DdlError> {
        let (side, constraint, adding) = match op {
            AlterOp::AddConstraint(n) => (self.right, n, true),
            AlterOp::DropConstraint(n) => (self.left, n, false),
            _ => return Ok(None),
        };
        let t = table_of(side, key)?;
        let c = find_constraint(t, constraint, name)?;
        if c.kind != ConstraintKind::ForeignKey {
            return Ok(None);
        }
        Ok(Some(if adding {
            format!("ADD {}", self.constraint_clause(t, c, name)?)
        } else {
            format!("DROP FOREIGN KEY {}", self.w.quote(&c.name)?)
        }))
    }

    fn alter_clause(
        &self,
        key: &ObjectKey,
        op: &AlterOp,
        all: &[AlterOp],
        name: &str,
        out: &mut Vec<(Rank, String)>,
    ) -> Result<(), DdlError> {
        match op {
            AlterOp::AddColumn(column) => {
                let t = table_of(self.right, key)?;
                let c = column_of(t, column, name)?;
                let clause = format!(
                    "ADD COLUMN {}{}",
                    self.column_definition(t, c)?,
                    self.position(t, column)?
                );
                out.push((Rank::AddColumn, clause));
            }
            AlterOp::DropColumn(column) => {
                out.push((
                    Rank::DropColumn,
                    format!("DROP COLUMN {}", self.w.quote(column)?),
                ));
            }
            AlterOp::AlterColumn {
                name: column,
                changes,
            } => {
                let (old_t, t) = (table_of(self.left, key)?, table_of(self.right, key)?);
                let (old, c) = (column_of(old_t, column, name)?, column_of(t, column, name)?);
                if changes.contains(&ColumnChange::Generated) && !self.generates_in_place(old, c) {
                    return self.recreate_column(key, all, name, column, out);
                }
                // A new default alone is a catalog change; anything else restates the column.
                let only_default = changes == &[ColumnChange::Default] && c.generated.is_none();
                let clause = if only_default {
                    match &c.default {
                        Some(d) => {
                            format!("ALTER COLUMN {} SET DEFAULT {d}", self.w.quote(column)?)
                        }
                        None => format!("ALTER COLUMN {} DROP DEFAULT", self.w.quote(column)?),
                    }
                } else {
                    format!("MODIFY COLUMN {}", self.column_definition(t, c)?)
                };
                out.push((Rank::Modify, clause));
            }
            AlterOp::ReorderColumns => {
                return Err(Self::unsupported(
                    name,
                    "columns cannot be reordered here yet",
                ));
            }
            AlterOp::AddConstraint(constraint) => {
                let t = table_of(self.right, key)?;
                let c = find_constraint(t, constraint, name)?;
                out.push((
                    Rank::AddConstraint,
                    format!("ADD {}", self.constraint_clause(t, c, name)?),
                ));
            }
            AlterOp::DropConstraint(constraint) => {
                let t = table_of(self.left, key)?;
                let c = find_constraint(t, constraint, name)?;
                let quoted = self.w.quote(&c.name)?;
                let (rank, clause) = match c.kind {
                    ConstraintKind::PrimaryKey => {
                        (Rank::DropConstraint, "DROP PRIMARY KEY".to_owned())
                    }
                    ConstraintKind::Unique => (Rank::DropIndex, format!("DROP INDEX {quoted}")),
                    ConstraintKind::ForeignKey => {
                        (Rank::DropConstraint, format!("DROP FOREIGN KEY {quoted}"))
                    }
                    ConstraintKind::Check if self.mariadb => {
                        (Rank::DropConstraint, format!("DROP CONSTRAINT {quoted}"))
                    }
                    ConstraintKind::Check => (Rank::DropConstraint, format!("DROP CHECK {quoted}")),
                    ConstraintKind::Exclusion => {
                        return Err(Self::unsupported(
                            name,
                            "there are no exclusion constraints",
                        ));
                    }
                };
                out.push((rank, clause));
            }
            AlterOp::AddIndex(index) => {
                let t = table_of(self.right, key)?;
                let i = t.indexes.iter().find(|i| i.name == *index).ok_or_else(|| {
                    DdlError::Missing {
                        object: format!("{name}.{index}"),
                    }
                })?;
                out.extend(self.drop_index_in_the_way(key, index)?);
                out.push((Rank::AddIndex, format!("ADD {}", self.index_clause(t, i)?)));
            }
            AlterOp::DropIndex(index) => {
                out.push((
                    Rank::DropIndex,
                    format!("DROP INDEX {}", self.w.quote(index)?),
                ));
            }
            AlterOp::TableOptions => {
                let (a, b) = (table_of(self.left, key)?, table_of(self.right, key)?);
                out.extend(
                    self.changed_options(a, b)
                        .into_iter()
                        .map(|o| (Rank::Options, o)),
                );
            }
            AlterOp::Comment => {
                let o = crate::ddl::find(self.right, key)?;
                let comment = o.meta.comment.clone().unwrap_or_default();
                out.push((Rank::Options, format!("COMMENT={}", self.literal(&comment))));
            }
            AlterOp::Owner | AlterOp::Grants => {}
            _ => {
                return Err(Self::unsupported(
                    name,
                    "this change is not made to a table",
                ));
            }
        }
        Ok(())
    }
}

impl Generator<'_> {
    /// ` FIRST` or ` AFTER x`, so a column added in the middle lands there and the next
    /// comparison sees the same order. Nothing for the last column: that is where it goes.
    fn position(&self, t: &TableBody, column: &str) -> Result<String, DdlError> {
        let at = t.columns.iter().position(|x| x.name == column);
        Ok(match at {
            Some(0) if t.columns.len() > 1 => " FIRST".to_owned(),
            Some(n) if n > 0 && n + 1 < t.columns.len() => {
                format!(" AFTER {}", self.w.quote(&t.columns[n - 1].name)?)
            }
            _ => String::new(),
        })
    }

    /// The options of `b` that differ from `a`, as clauses. Only what changed: restating the
    /// `AUTO_INCREMENT` counter would set it back.
    fn changed_options(&self, a: &TableBody, b: &TableBody) -> Vec<String> {
        let (Some(x), Some(y)) = (&a.mysql, &b.mysql) else {
            return Vec::new();
        };
        let differs =
            |p: &str, q: &str| !p.is_empty() && !q.is_empty() && !p.eq_ignore_ascii_case(q);
        let mut out = Vec::new();
        if differs(&x.engine, &y.engine) {
            out.push(format!("ENGINE={}", y.engine));
        }
        if differs(&x.charset, &y.charset) {
            out.push(format!("DEFAULT CHARSET={}", y.charset));
        }
        if differs(&x.collation, &y.collation) {
            out.push(format!("COLLATE={}", y.collation));
        }
        if differs(&x.row_format, &y.row_format) {
            out.push(format!("ROW_FORMAT={}", y.row_format.to_ascii_uppercase()));
        }
        out
    }

    /// Whether `MODIFY COLUMN` can turn `old` into `new`. Neither server changes a virtual column
    /// into anything else or the other way round, MariaDB takes no other new expression either,
    /// and MySQL takes one for a stored column (and turns a stored one into a plain one and back).
    fn generates_in_place(&self, old: &Column, new: &Column) -> bool {
        match (&old.generated, &new.generated) {
            (None, Some(g)) | (Some(g), None) => g.stored,
            (Some(a), Some(b)) => !self.mariadb && a.stored && b.stored,
            (None, None) => true,
        }
    }

    /// The column dropped and added again, with the keys and checks that read it: a key loses a
    /// dropped column silently and a check that reads one makes the drop fail, so they go first
    /// and come back after. All of it is one statement, so no other statement sees the gap.
    fn recreate_column(
        &self,
        key: &ObjectKey,
        all: &[AlterOp],
        object: &str,
        column: &str,
        out: &mut Vec<(Rank, String)>,
    ) -> Result<(), DdlError> {
        let (old_t, t) = (table_of(self.left, key)?, table_of(self.right, key)?);
        let c = column_of(t, column, object)?;
        let named = |ops: fn(&AlterOp) -> Option<&String>| -> Vec<&String> {
            all.iter().filter_map(ops).collect()
        };
        let dropped = [named(|o| match o {
            AlterOp::DropIndex(n) | AlterOp::DropConstraint(n) => Some(n),
            _ => None,
        })]
        .concat();
        let added = [named(|o| match o {
            AlterOp::AddIndex(n) | AlterOp::AddConstraint(n) => Some(n),
            _ => None,
        })]
        .concat();
        let reads_index = |i: &Index| i.keys.iter().any(|k| mentions(&k.expr, column));
        let reads_check = |c: &Constraint| {
            c.kind == ConstraintKind::Check
                && check_expression(c).is_some_and(|e| mentions(&e, column))
        };
        for i in old_t
            .indexes
            .iter()
            .filter(|i| !i.primary && reads_index(i) && !dropped.contains(&&i.name))
        {
            out.push((
                Rank::DropIndex,
                format!("DROP INDEX {}", self.w.quote(&i.name)?),
            ));
        }
        for k in old_t
            .constraints
            .iter()
            .filter(|k| reads_check(k) && !dropped.contains(&&k.name))
        {
            let quoted = self.w.quote(&k.name)?;
            let verb = if self.mariadb { "CONSTRAINT" } else { "CHECK" };
            out.push((Rank::DropConstraint, format!("DROP {verb} {quoted}")));
        }
        out.push((
            Rank::DropColumn,
            format!("DROP COLUMN {}", self.w.quote(column)?),
        ));
        out.push((
            Rank::AddColumn,
            format!(
                "ADD COLUMN {}{}",
                self.column_definition(t, c)?,
                self.position(t, column)?
            ),
        ));
        let kept = |name: &str| {
            old_t.indexes.iter().any(|i| i.name == name)
                || old_t.constraints.iter().any(|k| k.name == name)
        };
        for i in t
            .indexes
            .iter()
            .filter(|i| !i.primary && reads_index(i) && kept(&i.name) && !added.contains(&&i.name))
        {
            out.push((Rank::AddIndex, format!("ADD {}", self.index_clause(t, i)?)));
        }
        for k in t
            .constraints
            .iter()
            .filter(|k| reads_check(k) && kept(&k.name) && !added.contains(&&k.name))
        {
            out.push((
                Rank::AddConstraint,
                format!("ADD {}", self.constraint_clause(t, k, object)?),
            ));
        }
        Ok(())
    }
}

fn find_constraint<'a>(
    t: &'a TableBody,
    name: &str,
    object: &str,
) -> Result<&'a Constraint, DdlError> {
    t.constraints
        .iter()
        .find(|c| c.name == name)
        .ok_or_else(|| DdlError::Missing {
            object: format!("{object}.{name}"),
        })
}
