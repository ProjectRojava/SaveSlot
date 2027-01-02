//! SQL files: `INSERT` in batches, `UPDATE` by key, or the target dialect's upsert. Statements are
//! rendered by `saveslot_core::extract` (the Copy as renderers): identifiers quoted, values as the
//! target dialect's literals. The file is for the user to run; SaveSlot never executes it.

use std::io::{self, Write};

use saveslot_core::extract::{
    ExtractColumn, SQLITE_REPLACE_NOTE, insert_statement, literal_class, update_statement,
    upsert_statement,
};
use saveslot_core::{Cell, ColumnMeta, Dialect, EngineKind, dialect_for};

use super::{RowWriter, borrow_row, extract_columns};

/// The dialects a SQL export can be written for.
pub const SQL_TARGETS: [EngineKind; 5] = [
    EngineKind::Postgres,
    EngineKind::Cockroach,
    EngineKind::Sqlite,
    EngineKind::MySql,
    EngineKind::MariaDb,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlKind {
    Insert,
    Update,
    Upsert,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlOptions {
    /// Whose literals and upsert form to write.
    pub target: EngineKind,
    /// The table to name, as parts (`["public", "orders"]`), quoted when written.
    pub table: Vec<String>,
    /// Rows per `INSERT` or upsert statement.
    pub rows_per_statement: usize,
    /// Name the columns in `INSERT`; without, values must be in the table's column order.
    pub column_list: bool,
    /// Key columns for `UPDATE` and upsert, from the table's row identity (filled by the caller).
    pub key: Vec<String>,
    /// Insert into `GENERATED ALWAYS` identity columns.
    pub overriding: bool,
}

impl Default for SqlOptions {
    fn default() -> Self {
        Self {
            target: EngineKind::Postgres,
            table: Vec::new(),
            rows_per_statement: 100,
            column_list: true,
            key: Vec::new(),
            overriding: false,
        }
    }
}

impl SqlOptions {
    /// A caution to show before writing this upsert, when the target's form has surprising
    /// semantics (SQLite's `INSERT OR REPLACE`).
    pub fn upsert_warning(&self) -> Option<&'static str> {
        match self.target {
            EngineKind::Sqlite => Some(
                "SQLite's INSERT OR REPLACE deletes a conflicting row and inserts the new one: \
                 columns not exported get their defaults, and delete triggers run.",
            ),
            EngineKind::MySql | EngineKind::MariaDb => Some(
                "ON DUPLICATE KEY UPDATE updates a row that clashes on any unique key of the \
                 table, not only the key you named.",
            ),
            EngineKind::Postgres | EngineKind::Cockroach | EngineKind::DuckDb => None,
        }
    }
}

fn invalid(m: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, m.into())
}

pub struct SqlWriter<W: Write> {
    out: W,
    kind: SqlKind,
    opts: SqlOptions,
    dialect: &'static dyn Dialect,
    table: String,
    columns: Vec<ExtractColumn>,
    pending: Vec<Vec<Cell>>,
}

impl<W: Write> SqlWriter<W> {
    pub fn new(out: W, kind: SqlKind, opts: SqlOptions) -> Self {
        Self {
            out,
            kind,
            dialect: dialect_for(opts.target),
            opts,
            table: String::new(),
            columns: Vec::new(),
            pending: Vec::new(),
        }
    }

    fn flush_pending(&mut self) -> io::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let rows: Vec<Vec<Option<&str>>> = self.pending.iter().map(|r| borrow_row(r)).collect();
        let sql = match self.kind {
            SqlKind::Insert => insert_statement(
                self.dialect,
                &self.table,
                &self.columns,
                self.opts.column_list,
                &rows,
            ),
            SqlKind::Upsert => upsert_statement(
                self.dialect,
                &self.table,
                &self.columns,
                &self.opts.key,
                &rows,
            ),
            SqlKind::Update => {
                let mut out = Vec::with_capacity(rows.len());
                for r in &rows {
                    out.push(
                        update_statement(
                            self.dialect,
                            &self.table,
                            &self.columns,
                            &self.opts.key,
                            r,
                        )
                        .map_err(|e| invalid(e.to_string()))?,
                    );
                }
                Ok(out.join("\n"))
            }
        }
        .map_err(|e| invalid(e.to_string()))?;
        let sql = if self.opts.overriding && self.kind == SqlKind::Insert {
            // The first `VALUES` is the statement's own: the column list comes before it.
            sql.replacen(" VALUES\n", " OVERRIDING SYSTEM VALUE VALUES\n", 1)
        } else {
            sql
        };
        self.pending.clear();
        self.out.write_all(sql.as_bytes())?;
        self.out.write_all(b"\n")
    }
}

impl<W: Write> RowWriter for SqlWriter<W> {
    fn begin(&mut self, columns: &[ColumnMeta]) -> io::Result<()> {
        if self.opts.table.iter().all(|p| p.trim().is_empty()) {
            return Err(invalid(
                "a SQL export needs the name of the table to write to",
            ));
        }
        let parts = self
            .opts
            .table
            .iter()
            .map(|p| {
                self.dialect
                    .quote_ident(p)
                    .map_err(|_| invalid(format!("{p:?} cannot be a table name")))
            })
            .collect::<io::Result<Vec<_>>>()?;
        self.table = parts.join(".");
        self.columns = extract_columns(columns);
        for (c, meta) in self.columns.iter_mut().zip(columns) {
            c.class = literal_class(self.dialect, meta.type_name.as_deref().unwrap_or(""));
        }
        if self.kind != SqlKind::Insert {
            if self.opts.key.is_empty() {
                return Err(invalid(
                    "UPDATE and upsert need the table's primary key (or a unique key of NOT NULL \
                     columns); this table has none",
                ));
            }
            if let Some(k) = self
                .opts
                .key
                .iter()
                .find(|k| !self.columns.iter().any(|c| &c.name == *k))
            {
                return Err(invalid(format!(
                    "the export leaves out key column {k:?}, which UPDATE and upsert need"
                )));
            }
        }
        if self.kind == SqlKind::Upsert && self.opts.target == EngineKind::Sqlite {
            writeln!(self.out, "{SQLITE_REPLACE_NOTE}")?;
        }
        Ok(())
    }

    fn write_rows(&mut self, rows: &[Vec<Cell>]) -> io::Result<()> {
        let per = match self.kind {
            SqlKind::Update => 1,
            _ => self.opts.rows_per_statement.max(1),
        };
        for r in rows {
            self.pending.push(r.clone());
            if self.pending.len() >= per {
                self.flush_pending()?;
            }
        }
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        self.flush_pending()?;
        self.out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::test_util::{cols, row, run};
    use crate::format::{ExportFormat, ExportOptions};

    fn opts(format: ExportFormat, target: EngineKind) -> ExportOptions {
        ExportOptions {
            format,
            sql: SqlOptions {
                target,
                table: vec!["public".into(), "items".into()],
                rows_per_statement: 2,
                column_list: true,
                key: vec!["id".into()],
                overriding: false,
            },
            ..ExportOptions::default()
        }
    }

    fn data() -> (Vec<ColumnMeta>, Vec<Vec<Cell>>) {
        (
            cols(&[("id", "int4"), ("v", "text"), ("ok", "bool")]),
            vec![
                row(&[Some("1"), Some("it's"), Some("t")]),
                row(&[Some("2"), None, Some("f")]),
                row(&[Some("3"), Some("a\\b"), None]),
            ],
        )
    }

    #[test]
    fn insert_in_batches_with_the_target_dialects_literals() {
        let (c, r) = data();
        assert_eq!(
            run(&opts(ExportFormat::SqlInsert, EngineKind::Postgres), &c, &r),
            "INSERT INTO \"public\".\"items\" (\"id\", \"v\", \"ok\") VALUES\n  \
             (1, 'it''s', TRUE),\n  (2, NULL, FALSE);\n\
             INSERT INTO \"public\".\"items\" (\"id\", \"v\", \"ok\") VALUES\n  \
             (3, E'a\\\\b', NULL);\n"
        );
        let mut o = opts(ExportFormat::SqlInsert, EngineKind::Sqlite);
        o.sql.column_list = false;
        o.sql.rows_per_statement = 10;
        assert_eq!(
            run(&o, &c, &r),
            "INSERT INTO \"public\".\"items\" VALUES\n  (1, 'it''s', TRUE),\n  \
             (2, NULL, FALSE),\n  (3, 'a\\b', NULL);\n"
        );
    }

    #[test]
    fn update_is_one_statement_per_row_by_key() {
        let (c, r) = data();
        let out = run(&opts(ExportFormat::SqlUpdate, EngineKind::Postgres), &c, &r);
        assert_eq!(out.lines().count(), 3);
        assert_eq!(
            out.lines().next().unwrap(),
            "UPDATE \"public\".\"items\" SET \"v\" = 'it''s', \"ok\" = TRUE WHERE \"id\" = 1;"
        );
    }

    #[test]
    fn upsert_takes_each_dialects_form() {
        let (c, r) = data();
        let pg = run(&opts(ExportFormat::SqlUpsert, EngineKind::Postgres), &c, &r);
        assert!(pg.contains(
            "ON CONFLICT (\"id\") DO UPDATE SET \"v\" = EXCLUDED.\"v\", \"ok\" = EXCLUDED.\"ok\";"
        ));
        let crdb = run(
            &opts(ExportFormat::SqlUpsert, EngineKind::Cockroach),
            &c,
            &r,
        );
        assert!(
            crdb.starts_with("UPSERT INTO \"public\".\"items\" (\"id\", \"v\", \"ok\") VALUES")
        );
        let sqlite = run(&opts(ExportFormat::SqlUpsert, EngineKind::Sqlite), &c, &r);
        assert!(sqlite.starts_with(SQLITE_REPLACE_NOTE));
        assert!(sqlite.contains("INSERT OR REPLACE INTO"));
    }

    #[test]
    fn mysql_and_mariadb_name_the_table_their_way_and_write_bits_as_numbers() {
        let c = cols(&[("id", "int"), ("flags", "bit")]);
        let r = vec![row(&[Some("1"), Some("5")])];
        let mut o = opts(ExportFormat::SqlUpsert, EngineKind::MariaDb);
        o.sql.table = vec!["shop".into(), "a`b".into()];
        assert_eq!(
            run(&o, &c, &r),
            "INSERT INTO `shop`.`a``b` (`id`, `flags`) VALUES\n  (1, 5)\n\
             ON DUPLICATE KEY UPDATE `flags` = VALUES(`flags`);\n"
        );
        assert!(o.sql.upsert_warning().is_some_and(|w| w.contains("unique")));
        assert!(SQL_TARGETS.contains(&EngineKind::MySql));
        assert!(SQL_TARGETS.contains(&EngineKind::MariaDb));
    }

    #[test]
    fn sql_formats_refuse_without_a_table_or_key() {
        let (c, _) = data();
        let mut o = opts(ExportFormat::SqlInsert, EngineKind::Postgres);
        o.sql.table.clear();
        let mut out = Vec::new();
        let e = crate::format::writer(&mut out, &o).begin(&c).unwrap_err();
        assert!(e.to_string().contains("name of the table"), "{e}");

        let mut o = opts(ExportFormat::SqlUpsert, EngineKind::Postgres);
        o.sql.key.clear();
        let e = crate::format::writer(&mut out, &o).begin(&c).unwrap_err();
        assert!(e.to_string().contains("primary key"), "{e}");

        let mut o = opts(ExportFormat::SqlUpdate, EngineKind::Postgres);
        o.sql.key = vec!["missing".into()];
        let e = crate::format::writer(&mut out, &o).begin(&c).unwrap_err();
        assert!(e.to_string().contains("\"missing\""), "{e}");
    }
}
