//! Catalog of a SQLite connection from `pragma_*` table-valued functions and `sqlite_schema`.
//! Schemas are SQLite's databases (`main`, `temp`, attached names). Names of schemas are only
//! ever placed in SQL after they were read from `pragma_database_list` and quoted.

use saveslot_core::{
    ColumnDef, CoreError, DatabaseInfo, ForeignKeyDef, Generated, IndexDef, KeyDef, ObjectRef,
    RelationInfo, RelationKind, RowIdentity, SchemaInfo, TableColumn, TableDescription,
    resolve_row_identity, sql::quote_ident,
};

use crate::Engine;

/// Names under which a rowid table's rowid can be selected, in the order SQLite resolves them.
const ROWID_ALIASES: [&str; 3] = ["rowid", "_rowid_", "oid"];

pub(crate) struct RawColumn {
    pub(crate) name: String,
    decl: String,
    /// Declared, or a key column of a `STRICT` or `WITHOUT ROWID` table.
    pub(crate) not_null: bool,
    default: Option<String>,
    /// The position in the primary key, from 1; 0 outside it.
    pub(crate) pk: u32,
    hidden: i64,
}

impl Engine {
    pub(crate) fn rows(
        &self,
        sql: &str,
        params: &[&str],
    ) -> Result<Vec<Vec<Option<String>>>, CoreError> {
        let params: Vec<Option<String>> = params.iter().map(|p| Some((*p).to_owned())).collect();
        let err = |e: rusqlite::Error| CoreError::from(crate::error::db_error(&e, sql));
        let mut stmt = self.conn().prepare(sql).map_err(err)?;
        crate::bind_named(&mut stmt, &params).map_err(err)?;
        let n = stmt.column_count();
        let mut rows = stmt.raw_query();
        let mut out = Vec::new();
        while let Some(r) = rows.next().map_err(err)? {
            out.push(
                crate::read_row(self.conn(), r, n)
                    .map_err(err)?
                    .into_iter()
                    .map(|c| c.as_str().map(str::to_owned))
                    .collect(),
            );
        }
        Ok(out)
    }

    /// One database per connection: the file. Its schemas are listed by [`Engine::list_schemas`].
    pub fn list_databases(&self) -> Vec<DatabaseInfo> {
        vec![DatabaseInfo {
            name: "main".into(),
            owner: None,
            comment: None,
            is_system: false,
        }]
    }

    pub fn list_schemas(&self) -> Result<Vec<SchemaInfo>, CoreError> {
        Ok(self
            .rows("SELECT name FROM pragma_database_list ORDER BY seq", &[])?
            .into_iter()
            .filter_map(|r| r.into_iter().next().flatten())
            .map(|name| SchemaInfo {
                is_system: name == "temp",
                owner: None,
                name,
            })
            .collect())
    }

    pub(crate) fn check_schema(&self, schema: &str) -> Result<String, CoreError> {
        let known = self.list_schemas()?.iter().any(|s| s.name == schema);
        if !known {
            return Err(CoreError::Invalid(format!("no schema named {schema}")));
        }
        quote_ident(schema)
    }

    pub fn list_relations(&self, schema: &str) -> Result<Vec<RelationInfo>, CoreError> {
        let rows = self.rows(
            "SELECT name, type FROM pragma_table_list WHERE schema = $1 \
             AND type IN ('table', 'view', 'virtual') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
             ORDER BY name",
            &[schema],
        )?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let name = r.first().cloned().flatten()?;
                let kind = match r.get(1).cloned().flatten()?.as_str() {
                    "view" => RelationKind::View,
                    "virtual" => RelationKind::VirtualTable,
                    _ => RelationKind::Table,
                };
                Some(RelationInfo {
                    name,
                    kind,
                    parent: None,
                    estimated_rows: None,
                    comment: None,
                    has_row_identity: None,
                })
            })
            .collect())
    }

    fn kind_of(&self, schema: &str, table: &str) -> Result<(RelationKind, bool), CoreError> {
        let rows = self.rows(
            "SELECT type, wr FROM pragma_table_list WHERE schema = $1 AND name = $2",
            &[schema, table],
        )?;
        let r = rows
            .first()
            .ok_or_else(|| CoreError::Invalid(format!("{schema}.{table} does not exist")))?;
        let kind = match r.first().cloned().flatten().as_deref() {
            Some("view") => RelationKind::View,
            Some("virtual") => RelationKind::VirtualTable,
            _ => RelationKind::Table,
        };
        let without_rowid = r.get(1).cloned().flatten().as_deref() == Some("1");
        Ok((kind, without_rowid))
    }

    pub(crate) fn raw_columns(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<Vec<RawColumn>, CoreError> {
        let rows = self.rows(
            "SELECT name, type, \"notnull\", dflt_value, pk, hidden \
             FROM pragma_table_xinfo($2, $1) ORDER BY cid",
            &[schema, table],
        )?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let get = |i: usize| r.get(i).cloned().flatten();
                Some(RawColumn {
                    name: get(0)?,
                    decl: get(1).unwrap_or_default(),
                    not_null: get(2).as_deref() == Some("1"),
                    default: get(3),
                    pk: get(4).and_then(|v| v.parse().ok()).unwrap_or(0),
                    hidden: get(5).and_then(|v| v.parse().ok()).unwrap_or(0),
                })
            })
            .collect())
    }

    /// The rowid alias to use for a rowid table without a primary key, if one is not shadowed by
    /// a real column of the same name.
    fn rowid_alias(
        &self,
        schema: &str,
        table: &str,
        cols: &[RawColumn],
    ) -> Result<Option<&'static str>, CoreError> {
        let (kind, without_rowid) = self.kind_of(schema, table)?;
        if kind != RelationKind::Table || without_rowid || cols.iter().any(|c| c.pk > 0) {
            return Ok(None);
        }
        Ok(ROWID_ALIASES
            .into_iter()
            .find(|a| !cols.iter().any(|c| c.name.eq_ignore_ascii_case(a))))
    }

    /// Columns with types and primary-key positions. A rowid table without a primary key gets a
    /// hidden `rowid` column as its key, like CockroachDB's hidden `rowid`.
    pub fn table_columns(&self, schema: &str, table: &str) -> Result<Vec<TableColumn>, CoreError> {
        let raw = self.raw_columns(schema, table)?;
        let rowid = self.rowid_alias(schema, table, &raw)?;
        let mut out: Vec<TableColumn> = raw
            .iter()
            .filter(|c| c.hidden != 1)
            .map(|c| TableColumn {
                name: c.name.clone(),
                type_name: c.decl.clone(),
                type_oid: 0,
                hidden: false,
                pk_position: (c.pk > 0).then_some(c.pk),
                not_null: c.not_null || c.pk > 0,
            })
            .collect();
        if let Some(alias) = rowid {
            out.push(TableColumn {
                name: alias.into(),
                type_name: "INTEGER".into(),
                type_oid: 0,
                hidden: true,
                pk_position: Some(1),
                not_null: true,
            });
        }
        Ok(out)
    }

    /// Everything about a table or view: columns, keys, foreign keys (both directions), indexes.
    pub fn describe(&self, schema: &str, table: &str) -> Result<TableDescription, CoreError> {
        let quoted = self.check_schema(schema)?;
        let (kind, _) = self.kind_of(schema, table)?;
        let raw = self.raw_columns(schema, table)?;
        let rowid = self.rowid_alias(schema, table, &raw)?;
        let mut columns: Vec<ColumnDef> = raw
            .iter()
            .filter(|c| c.hidden != 1)
            .enumerate()
            .map(|(i, c)| ColumnDef {
                ordinal: i16::try_from(i + 1).unwrap_or(i16::MAX),
                name: c.name.clone(),
                type_name: c.decl.clone(),
                type_oid: 0,
                nullable: !c.not_null && c.pk == 0,
                default: c.default.clone(),
                // xinfo marks generated columns (2 = virtual, 3 = stored) but not their expression.
                generated: match c.hidden {
                    2 => Generated::Virtual(String::new()),
                    3 => Generated::Stored(String::new()),
                    _ => Generated::None,
                },
                hidden: false,
                comment: None,
                collation: None,
            })
            .collect();
        let mut pk: Vec<&RawColumn> = raw.iter().filter(|c| c.pk > 0).collect();
        pk.sort_by_key(|c| c.pk);
        let primary_key = (!pk.is_empty()).then(|| KeyDef {
            name: format!("{table}_pkey"),
            columns: pk.iter().map(|c| c.name.clone()).collect(),
            definition: format!(
                "PRIMARY KEY ({})",
                pk.iter()
                    .map(|c| quote_ident(&c.name).unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        });

        let mut unique_keys = Vec::new();
        let mut indexes = Vec::new();
        if kind == RelationKind::Table {
            let list = self.rows(
                "SELECT name, \"unique\", origin, partial FROM pragma_index_list($2, $1) ORDER BY name",
                &[schema, table],
            )?;
            for r in list {
                let get = |i: usize| r.get(i).cloned().flatten();
                let Some(name) = get(0) else { continue };
                let unique = get(1).as_deref() == Some("1");
                let origin = get(2).unwrap_or_default();
                let partial = get(3).as_deref() == Some("1");
                let cols: Vec<String> = self
                    .rows(
                        "SELECT name FROM pragma_index_info($2, $1) ORDER BY seqno",
                        &[schema, &name],
                    )?
                    .into_iter()
                    .filter_map(|r| r.into_iter().next().flatten())
                    .collect();
                let sql = self
                    .rows(
                        &format!("SELECT sql FROM {quoted}.sqlite_schema WHERE type = 'index' AND name = $1"),
                        &[&name],
                    )?
                    .into_iter()
                    .next()
                    .and_then(|r| r.into_iter().next().flatten());
                let definition = sql.unwrap_or_else(|| {
                    format!(
                        "-- automatic index for the {origin} constraint on ({})",
                        cols.join(", ")
                    )
                });
                // A constraint (`u`) or an index over plain columns identifies rows; expression
                // and partial indexes never do.
                if unique && !partial && origin == "u" && !cols.is_empty() {
                    unique_keys.push(KeyDef {
                        name: name.clone(),
                        columns: cols.clone(),
                        definition: format!("UNIQUE ({})", cols.join(", ")),
                    });
                }
                indexes.push(IndexDef {
                    name,
                    columns: cols,
                    include: vec![],
                    unique,
                    primary: origin == "pk",
                    method: "btree".into(),
                    predicate: None,
                    is_constraint: origin != "c",
                    definition,
                    size_bytes: None,
                });
            }
        }

        let foreign_keys = self.foreign_keys(schema, table)?;
        let mut referenced_by = Vec::new();
        for other in self.list_relations(schema)? {
            if other.kind != RelationKind::Table {
                continue;
            }
            referenced_by.extend(
                self.foreign_keys(schema, &other.name)?
                    .into_iter()
                    .filter(|f| f.ref_table == table),
            );
        }

        let view_definition = if kind == RelationKind::View {
            self.rows(
                &format!(
                    "SELECT sql FROM {quoted}.sqlite_schema WHERE type = 'view' AND name = $1"
                ),
                &[table],
            )?
            .into_iter()
            .next()
            .and_then(|r| r.into_iter().next().flatten())
        } else {
            None
        };

        let mut row_identity = resolve_row_identity(kind, &columns, &primary_key, &unique_keys);
        if let Some(alias) = rowid {
            columns.push(ColumnDef {
                ordinal: 0,
                name: alias.into(),
                type_name: "INTEGER".into(),
                type_oid: 0,
                nullable: false,
                default: None,
                generated: Generated::None,
                hidden: true,
                comment: None,
                collation: None,
            });
            row_identity = RowIdentity::PrimaryKey(vec![alias.into()]);
        }
        Ok(TableDescription {
            object: ObjectRef {
                database: "main".into(),
                schema: schema.into(),
                name: table.into(),
            },
            kind,
            comment: None,
            columns,
            primary_key,
            unique_keys,
            foreign_keys,
            referenced_by,
            checks: vec![],
            indexes,
            partition: None,
            partition_of: None,
            view_definition,
            row_identity,
        })
    }

    fn foreign_keys(&self, schema: &str, table: &str) -> Result<Vec<ForeignKeyDef>, CoreError> {
        let rows = self.rows(
            "SELECT id, \"table\", \"from\", \"to\", on_update, on_delete \
             FROM pragma_foreign_key_list($2, $1) ORDER BY id, seq",
            &[schema, table],
        )?;
        let mut out: Vec<(String, ForeignKeyDef)> = Vec::new();
        for r in rows {
            let get = |i: usize| r.get(i).cloned().flatten().unwrap_or_default();
            let id = get(0);
            if out.last().is_none_or(|(last, _)| *last != id) {
                out.push((
                    id.clone(),
                    ForeignKeyDef {
                        name: format!("{table}_fk{id}"),
                        schema: schema.into(),
                        table: table.into(),
                        columns: vec![],
                        ref_schema: schema.into(),
                        ref_table: get(1),
                        ref_columns: vec![],
                        on_update: get(4),
                        on_delete: get(5),
                        definition: String::new(),
                    },
                ));
            }
            if let Some((_, fk)) = out.last_mut() {
                fk.columns.push(get(2));
                // `to` is NULL when the key references the parent's primary key.
                fk.ref_columns.push(get(3));
            }
        }
        Ok(out
            .into_iter()
            .map(|(_, mut fk)| {
                let q = |v: &[String]| {
                    v.iter()
                        .map(|c| quote_ident(c).unwrap_or_default())
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let refs = if fk.ref_columns.iter().all(String::is_empty) {
                    String::new()
                } else {
                    format!(" ({})", q(&fk.ref_columns))
                };
                fk.definition = format!(
                    "FOREIGN KEY ({}) REFERENCES {}{refs} ON UPDATE {} ON DELETE {}",
                    q(&fk.columns),
                    quote_ident(&fk.ref_table).unwrap_or_default(),
                    fk.on_update,
                    fk.on_delete
                );
                fk
            })
            .collect())
    }

    /// The stored `CREATE` statements of the relation and its indexes and triggers, as SQLite keeps
    /// them (no reconstruction).
    pub fn ddl(&self, schema: &str, table: &str) -> Result<String, CoreError> {
        let quoted = self.check_schema(schema)?;
        let rows = self.rows(
            &format!(
                "SELECT sql FROM {quoted}.sqlite_schema WHERE tbl_name = $1 AND sql IS NOT NULL \
                 ORDER BY CASE type WHEN 'table' THEN 0 WHEN 'view' THEN 0 WHEN 'index' THEN 1 ELSE 2 END, name"
            ),
            &[table],
        )?;
        Ok(rows
            .into_iter()
            .filter_map(|r| r.into_iter().next().flatten())
            .map(|s| format!("{s};"))
            .collect::<Vec<_>>()
            .join("\n\n"))
    }
}
