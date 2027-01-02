//! What the explorer and the editor read, from DuckDB's catalog functions. Everything is of the
//! session's current database; DuckDB's own objects and temporary ones are left out. Schema and
//! table names are only ever bound as values.

use std::collections::HashMap;

use saveslot_core::{
    Cell, CheckDef, ColumnDef, CoreError, DatabaseInfo, ForeignKeyDef, Generated, IndexDef, KeyDef,
    ObjectRef, RelationInfo, RelationKind, SchemaInfo, TableColumn, TableDescription, dialect_for,
    resolve_row_identity,
};

use crate::Engine;
use crate::text::Text;

/// One row of a catalog query. Every column it selects is text.
pub(crate) struct Row(Vec<Cell>);

impl Row {
    pub(crate) fn get(&self, at: usize) -> Option<&str> {
        self.0.get(at).and_then(Cell::as_str)
    }

    pub(crate) fn text(&self, at: usize) -> String {
        self.get(at).unwrap_or_default().to_owned()
    }

    pub(crate) fn owned(&self, at: usize) -> Option<String> {
        self.get(at).map(str::to_owned)
    }

    pub(crate) fn is_true(&self, at: usize) -> bool {
        self.get(at) == Some("true")
    }

    pub(crate) fn number<T: std::str::FromStr>(&self, at: usize) -> Option<T> {
        self.get(at).and_then(|v| v.parse().ok())
    }
}

/// The catalog rows of one schema of the current database.
macro_rules! of_schema {
    () => {
        "database_name = current_database() AND schema_name = $1"
    };
}
pub(crate) use of_schema;

/// What the catalog says about the tables and views of one schema, read in one go: DuckDB's catalog
/// functions go through everything on every call, so asking table by table takes quadratic time
/// (a quarter of a minute for a thousand tables).
pub(crate) struct SchemaTables {
    schema: String,
    /// Kind, comment and `CREATE` statement, by name.
    relations: HashMap<String, (RelationKind, Option<String>, String)>,
    columns: HashMap<String, Vec<ColumnDef>>,
    constraints: Vec<Constraint>,
    foreign_keys: Vec<ForeignKeyDef>,
    indexes: HashMap<String, Vec<IndexDef>>,
}

struct Constraint {
    table: String,
    kind: String,
    name: String,
    text: String,
    referenced: Option<String>,
    columns: Vec<String>,
    referenced_columns: Vec<String>,
}

impl Engine {
    pub(crate) fn catalog(&self, sql: &str, binds: &[&str]) -> Result<Vec<Row>, CoreError> {
        #[cfg(test)]
        self.catalog_queries.set(self.catalog_queries.get() + 1);
        let binds: Vec<Option<String>> = binds.iter().map(|b| Some((*b).to_owned())).collect();
        let conn = self.connection();
        let text = Text {
            conn,
            sql,
            binds: &binds,
        };
        let (_, columns) = text.all(sql, 0)?;
        let count = columns.first().map_or(0, Vec::len);
        let mut columns: Vec<_> = columns.into_iter().map(Vec::into_iter).collect();
        Ok((0..count)
            .map(|_| Row(columns.iter_mut().filter_map(Iterator::next).collect()))
            .collect())
    }

    pub fn list_databases(&self) -> Result<Vec<DatabaseInfo>, CoreError> {
        let rows = self.catalog(
            "SELECT database_name, comment FROM duckdb_databases() WHERE NOT internal \
             ORDER BY database_name",
            &[],
        )?;
        Ok(rows
            .iter()
            .map(|r| DatabaseInfo {
                name: r.text(0),
                owner: None,
                comment: r.owned(1),
                is_system: false,
            })
            .collect())
    }

    pub fn list_schemas(&self) -> Result<Vec<SchemaInfo>, CoreError> {
        // `main` counts as internal to DuckDB, so that flag says nothing here.
        let rows = self.catalog(
            "SELECT schema_name FROM duckdb_schemas() WHERE database_name = current_database() \
             ORDER BY schema_name",
            &[],
        )?;
        let dialect = dialect_for(self.info().engine);
        Ok(rows
            .iter()
            .map(|r| {
                let name = r.text(0);
                SchemaInfo {
                    is_system: dialect.is_system_schema(&name),
                    owner: None,
                    name,
                }
            })
            .collect())
    }

    pub(crate) fn check_schema(&self, schema: &str) -> Result<(), CoreError> {
        if self.list_schemas()?.iter().any(|s| s.name == schema) {
            Ok(())
        } else {
            Err(CoreError::Invalid(format!("no schema named {schema}")))
        }
    }

    pub fn list_relations(&self, schema: &str) -> Result<Vec<RelationInfo>, CoreError> {
        let rows = self.catalog(
            concat!(
                "SELECT name, kind, estimate, comment FROM (",
                "SELECT table_name AS name, 'table' AS kind, estimated_size::VARCHAR AS estimate, \
                 comment FROM duckdb_tables() WHERE NOT internal AND ",
                of_schema!(),
                " UNION ALL SELECT view_name, 'view', NULL, comment FROM duckdb_views() \
                 WHERE NOT internal AND ",
                of_schema!(),
                ") ORDER BY name"
            ),
            &[schema],
        )?;
        Ok(rows
            .iter()
            .map(|r| RelationInfo {
                name: r.text(0),
                kind: match r.get(1) {
                    Some("view") => RelationKind::View,
                    _ => RelationKind::Table,
                },
                parent: None,
                estimated_rows: r.number(2),
                comment: r.owned(3),
                has_row_identity: None,
            })
            .collect())
    }

    /// DuckDB's own estimate, which it keeps for every table.
    pub fn estimate_rows(&self, schema: &str, table: &str) -> Result<Option<i64>, CoreError> {
        let rows = self.catalog(
            concat!(
                "SELECT estimated_size::VARCHAR FROM duckdb_tables() WHERE ",
                of_schema!(),
                " AND table_name = $2"
            ),
            &[schema, table],
        )?;
        Ok(rows.first().and_then(|r| r.number(0)))
    }

    pub(crate) fn schema_tables(&self, schema: &str) -> Result<SchemaTables, CoreError> {
        let rows = self.catalog(
            concat!(
                "SELECT table_name, 'table', comment, sql FROM duckdb_tables() WHERE NOT internal \
                 AND ",
                of_schema!(),
                " UNION ALL SELECT view_name, 'view', comment, sql FROM duckdb_views() \
                 WHERE NOT internal AND ",
                of_schema!()
            ),
            &[schema],
        )?;
        let relations = rows
            .iter()
            .map(|r| {
                let kind = match r.get(1) {
                    Some("view") => RelationKind::View,
                    _ => RelationKind::Table,
                };
                (r.text(0), (kind, r.owned(2), r.text(3)))
            })
            .collect();
        let columns = self.columns(schema)?;
        let constraints = self.constraints(schema)?;
        Ok(SchemaTables {
            schema: schema.to_owned(),
            relations,
            foreign_keys: foreign_keys(schema, &columns, &constraints),
            columns,
            constraints,
            indexes: self.indexes(schema)?,
        })
    }

    fn columns(&self, schema: &str) -> Result<HashMap<String, Vec<ColumnDef>>, CoreError> {
        let rows = self.catalog(
            concat!(
                "SELECT table_name, column_name, data_type, is_nullable::VARCHAR, column_default, \
                 comment, is_generated::VARCHAR, generation_expression FROM duckdb_columns() WHERE ",
                of_schema!(),
                " ORDER BY table_name, column_index"
            ),
            &[schema],
        )?;
        let mut out: HashMap<String, Vec<ColumnDef>> = HashMap::new();
        for r in &rows {
            let columns = out.entry(r.text(0)).or_default();
            let generated = r.is_true(6);
            columns.push(ColumnDef {
                ordinal: i16::try_from(columns.len() + 1).unwrap_or(i16::MAX),
                name: r.text(1),
                type_name: r.text(2),
                type_oid: 0,
                nullable: r.is_true(3),
                // DuckDB gives a generated column's expression as its default too.
                default: if generated { None } else { r.owned(4) },
                // DuckDB computes every generated column when it is read.
                generated: if generated {
                    Generated::Virtual(r.text(7))
                } else {
                    Generated::None
                },
                hidden: false,
                comment: r.owned(5),
                collation: None,
            });
        }
        Ok(out)
    }

    /// Every constraint but `NOT NULL`, which the columns say.
    fn constraints(&self, schema: &str) -> Result<Vec<Constraint>, CoreError> {
        macro_rules! wanted {
            () => {
                concat!(of_schema!(), " AND constraint_type <> 'NOT NULL'")
            };
        }
        let heads = self.catalog(
            concat!(
                "SELECT table_name, constraint_index::VARCHAR, constraint_type, constraint_name, \
                 constraint_text, referenced_table FROM duckdb_constraints() WHERE ",
                wanted!(),
                " ORDER BY table_name, constraint_index"
            ),
            &[schema],
        )?;
        let columns = self.catalog(
            concat!(
                "SELECT table_name, constraint_index::VARCHAR, name, referenced FROM (\
                 SELECT table_name, constraint_index, unnest(constraint_column_names) AS name, \
                 unnest(referenced_column_names) AS referenced, \
                 unnest(range(len(constraint_column_names))) AS pos FROM duckdb_constraints() \
                 WHERE ",
                wanted!(),
                ") ORDER BY table_name, constraint_index, pos"
            ),
            &[schema],
        )?;
        let mut at = HashMap::new();
        let mut out: Vec<Constraint> = heads
            .iter()
            .enumerate()
            .map(|(position, r)| {
                at.insert((r.text(0), r.text(1)), position);
                Constraint {
                    table: r.text(0),
                    kind: r.text(2),
                    name: r.text(3),
                    text: r.text(4),
                    referenced: r.owned(5),
                    columns: Vec::new(),
                    referenced_columns: Vec::new(),
                }
            })
            .collect();
        for r in &columns {
            let found = at
                .get(&(r.text(0), r.text(1)))
                .and_then(|&position| out.get_mut(position));
            if let Some(constraint) = found {
                constraint.columns.extend(r.owned(2));
                constraint.referenced_columns.extend(r.owned(3));
            }
        }
        Ok(out)
    }

    /// The indexes made by `CREATE INDEX`; those behind constraints are not listed by DuckDB.
    fn indexes(&self, schema: &str) -> Result<HashMap<String, Vec<IndexDef>>, CoreError> {
        let indexes = self.catalog(
            concat!(
                "SELECT table_name, index_name, is_unique::VARCHAR, sql FROM duckdb_indexes() \
                 WHERE ",
                of_schema!(),
                " ORDER BY table_name, index_name"
            ),
            &[schema],
        )?;
        // `expressions` is a list written out as text, which DuckDB reads back.
        let keys = self.catalog(
            concat!(
                "SELECT index_name, key FROM (SELECT index_name, \
                 unnest(expressions::VARCHAR[]) AS key, \
                 unnest(range(len(expressions::VARCHAR[]))) AS pos FROM duckdb_indexes() WHERE ",
                of_schema!(),
                ") ORDER BY index_name, pos"
            ),
            &[schema],
        )?;
        // An index's name is its own within a schema.
        let mut by_index: HashMap<String, Vec<String>> = HashMap::new();
        for k in &keys {
            by_index.entry(k.text(0)).or_default().push(k.text(1));
        }
        let mut out: HashMap<String, Vec<IndexDef>> = HashMap::new();
        for index in &indexes {
            let name = index.text(1);
            out.entry(index.text(0)).or_default().push(IndexDef {
                columns: by_index.remove(&name).unwrap_or_default(),
                include: vec![],
                unique: index.is_true(2),
                primary: false,
                method: "art".into(),
                predicate: None,
                is_constraint: false,
                definition: index.text(3),
                size_bytes: None,
                name,
            });
        }
        Ok(out)
    }

    /// Columns with types and primary-key positions. DuckDB's `rowid` is never one: it changes
    /// when a row's list does and when the file is read again (ADR-109).
    pub fn table_columns(&self, schema: &str, table: &str) -> Result<Vec<TableColumn>, CoreError> {
        Ok(self.schema_tables(schema)?.table_columns(table))
    }

    /// Everything about a table or view: columns, keys, foreign keys (both directions), indexes.
    pub fn describe(&self, schema: &str, table: &str) -> Result<TableDescription, CoreError> {
        self.check_schema(schema)?;
        let database = &self.info().current_database;
        self.schema_tables(schema)?.describe(database, table)
    }

    /// The `CREATE` statements DuckDB writes for the relation and its indexes, and its comments,
    /// which are not part of them.
    pub fn ddl(&self, schema: &str, table: &str) -> Result<String, CoreError> {
        let tables = self.schema_tables(schema)?;
        let (kind, comment, sql) = tables.relation(table)?;
        let dialect = dialect_for(self.info().engine);
        let name = format!(
            "{}.{}",
            dialect.quote_ident(schema)?,
            dialect.quote_ident(table)?
        );
        let noun = if *kind == RelationKind::View {
            "VIEW"
        } else {
            "TABLE"
        };
        let mut out = vec![sql.clone()];
        out.extend(tables.indexes(table).iter().map(|i| i.definition.clone()));
        if let Some(comment) = comment {
            out.push(format!(
                "COMMENT ON {noun} {name} IS {};",
                dialect.literal(comment)
            ));
        }
        for column in tables.columns(table) {
            if let Some(comment) = &column.comment {
                out.push(format!(
                    "COMMENT ON COLUMN {name}.{} IS {};",
                    dialect.quote_ident(&column.name)?,
                    dialect.literal(comment)
                ));
            }
        }
        Ok(out.join("\n\n"))
    }
}

impl SchemaTables {
    fn relation(&self, table: &str) -> Result<&(RelationKind, Option<String>, String), CoreError> {
        self.relations
            .get(table)
            .ok_or_else(|| CoreError::Invalid(format!("{}.{table} does not exist", self.schema)))
    }

    fn columns(&self, table: &str) -> &[ColumnDef] {
        self.columns.get(table).map_or(&[], Vec::as_slice)
    }

    fn indexes(&self, table: &str) -> &[IndexDef] {
        self.indexes.get(table).map_or(&[], Vec::as_slice)
    }

    fn table_columns(&self, table: &str) -> Vec<TableColumn> {
        let key = self
            .constraints
            .iter()
            .find(|c| c.table == table && c.kind == "PRIMARY KEY");
        self.columns(table)
            .iter()
            .map(|column| {
                let position =
                    key.and_then(|k| k.columns.iter().position(|name| *name == column.name));
                TableColumn {
                    pk_position: position.and_then(|at| u32::try_from(at + 1).ok()),
                    not_null: !column.nullable,
                    name: column.name.clone(),
                    type_name: column.type_name.clone(),
                    type_oid: 0,
                    hidden: false,
                }
            })
            .collect()
    }

    pub(crate) fn describe(
        &self,
        database: &str,
        table: &str,
    ) -> Result<TableDescription, CoreError> {
        let (kind, comment, sql) = self.relation(table)?;
        let kind = *kind;
        let columns = self.columns(table).to_vec();
        let key = |c: &Constraint| KeyDef {
            name: c.name.clone(),
            columns: c.columns.clone(),
            definition: c.text.clone(),
        };
        let own = || self.constraints.iter().filter(|c| c.table == table);
        let primary_key = own().find(|c| c.kind == "PRIMARY KEY").map(key);
        let unique_keys: Vec<KeyDef> = own().filter(|c| c.kind == "UNIQUE").map(key).collect();
        let checks = own()
            .filter(|c| c.kind == "CHECK")
            .map(|c| CheckDef {
                name: c.name.clone(),
                definition: c.text.clone(),
            })
            .collect();
        let keys = |matches: fn(&ForeignKeyDef) -> &str| {
            self.foreign_keys
                .iter()
                .filter(|fk| matches(fk) == table)
                .cloned()
                .collect()
        };
        let foreign_keys = keys(|fk| &fk.table);
        let referenced_by = keys(|fk| &fk.ref_table);
        let row_identity = resolve_row_identity(kind, &columns, &primary_key, &unique_keys);
        Ok(TableDescription {
            object: ObjectRef {
                database: database.to_owned(),
                schema: self.schema.clone(),
                name: table.to_owned(),
            },
            kind,
            comment: comment.clone(),
            columns,
            primary_key,
            unique_keys,
            foreign_keys,
            referenced_by,
            checks,
            indexes: self.indexes(table).to_vec(),
            partition: None,
            partition_of: None,
            view_definition: (kind == RelationKind::View).then(|| sql.clone()),
            row_identity,
        })
    }
}

/// The schema's foreign keys, with the referenced table and columns named as they are, not as the
/// statement that made each wrote them: DuckDB ignores case, and everything above compares the text.
/// A foreign key stays within its schema.
fn foreign_keys(
    schema: &str,
    columns: &HashMap<String, Vec<ColumnDef>>,
    constraints: &[Constraint],
) -> Vec<ForeignKeyDef> {
    let tables: HashMap<String, &String> = columns
        .keys()
        .map(|name| (name.to_lowercase(), name))
        .collect();
    constraints
        .iter()
        .filter(|c| c.kind == "FOREIGN KEY")
        .map(|c| {
            let written = c.referenced.clone().unwrap_or_default();
            let ref_table = tables
                .get(&written.to_lowercase())
                .map_or(written, |name| (*name).clone());
            let referenced = columns.get(&ref_table).map_or(&[][..], Vec::as_slice);
            let ref_columns = c
                .referenced_columns
                .iter()
                .map(|name| {
                    referenced
                        .iter()
                        .find(|column| column.name.to_lowercase() == name.to_lowercase())
                        .map_or_else(|| name.clone(), |column| column.name.clone())
                })
                .collect();
            ForeignKeyDef {
                name: c.name.clone(),
                schema: schema.to_owned(),
                table: c.table.clone(),
                columns: c.columns.clone(),
                ref_schema: schema.to_owned(),
                ref_table,
                ref_columns,
                // DuckDB takes no other action.
                on_update: "NO ACTION".into(),
                on_delete: "NO ACTION".into(),
                definition: c.text.clone(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use saveslot_core::{ConnectionProfile, DuckDbOpenMode, DuckDbSettings};
    use saveslot_model::Level;

    use crate::Engine;

    #[test]
    fn reading_a_schema_asks_the_catalog_no_more_for_more_tables() {
        let settings = DuckDbSettings {
            path: std::path::PathBuf::new(),
            open_mode: DuckDbOpenMode::Memory,
        };
        let engine = Engine::open(&ConnectionProfile::duckdb("phase19", settings)).expect("open");
        let run = |sql: &str| engine.connection().execute_batch(sql).expect("runs");
        run("CREATE TABLE phase19_root (id INTEGER PRIMARY KEY)");
        let queries = || {
            let before = engine.catalog_queries.get();
            let model = engine.introspect_schema("main", Level::Sources, 0);
            (
                model.expect("read").objects.len(),
                engine.catalog_queries.get() - before,
            )
        };
        let (_, one) = queries();
        for n in 0..5 {
            run(&format!(
                "CREATE TABLE phase19_t{n} (id INTEGER PRIMARY KEY, \
                 up INTEGER REFERENCES phase19_root (id)); \
                 CREATE INDEX phase19_i{n} ON phase19_t{n} (up); \
                 CREATE VIEW phase19_v{n} AS SELECT id FROM phase19_t{n}"
            ));
        }
        let (objects, many) = queries();
        assert_eq!(objects, 11);
        assert_eq!(many, one);
    }
}
