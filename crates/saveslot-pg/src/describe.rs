//! `describe_table` and DDL: build a [`TableDescription`] from the catalogs (design §7.3).

use saveslot_core::sql::quote_ident;
use saveslot_core::{
    CheckDef, ColumnDef, CoreError, EngineKind, ForeignKeyDef, Generated, IndexDef, KeyDef,
    ObjectRef, PartitionChild, PartitionInfo, PartitionOf, RelationKind, TableDescription,
    parse_fk_actions, parse_index_def, resolve_row_identity,
};

use saveslot_model::{Level, SchemaModel};

use crate::catalog::QueryId;
use crate::session::SessionHandle;
use crate::session::ddl::schema_named;

fn cell(row: &[saveslot_core::Cell], i: usize) -> Option<String> {
    row.get(i)
        .and_then(|c| c.as_str())
        .map(str::to_owned)
        .filter(|s| !s.is_empty())
}

fn flag(row: &[saveslot_core::Cell], i: usize) -> bool {
    matches!(cell(row, i).as_deref(), Some("true") | Some("t"))
}

fn list(row: &[saveslot_core::Cell], i: usize) -> Vec<String> {
    cell(row, i)
        .map(|s| s.split('\u{1f}').map(str::to_owned).collect())
        .unwrap_or_default()
}

/// The DDL of a relation: the engine's own text, or the schema to write it from.
#[derive(Debug, Clone)]
pub enum TableDdl {
    Text(String),
    Model(Box<SchemaModel>),
}

impl SessionHandle {
    async fn describe_query(
        &self,
        id: QueryId,
        schema: &str,
        table: &str,
    ) -> Result<std::sync::Arc<saveslot_core::ResultSet>, CoreError> {
        let sql = self.catalog().sql(id);
        self.query_params(sql, vec![schema.to_owned(), table.to_owned()])
            .await
    }

    /// Everything about a table, view or materialized view.
    pub async fn describe_table(
        &self,
        database: &str,
        schema: &str,
        table: &str,
    ) -> Result<TableDescription, CoreError> {
        let target = format!("{schema}.{table}");
        let quiet = self.untimed();
        self.as_one(
            saveslot_core::timing::OpKind::SchemaLoad,
            Some(&target),
            &quiet,
            quiet.describe_table_unlabelled(database, schema, table),
        )
        .await
    }

    async fn describe_table_unlabelled(
        &self,
        database: &str,
        schema: &str,
        table: &str,
    ) -> Result<TableDescription, CoreError> {
        if self.is_embedded() {
            let (schema, table) = (schema.to_owned(), table.to_owned());
            return self.on_embedded(move |e| e.describe(&schema, &table)).await;
        }
        if self.is_mysql_family() {
            let (database, schema_name, table_name) =
                (database.to_owned(), schema.to_owned(), table.to_owned());
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            return self
                .on_mysql(move |conn| {
                    Box::pin(async move {
                        saveslot_mysql::describe(conn, &database, &schema_name, &table_name, now)
                            .await
                            .map_err(CoreError::from)
                    })
                })
                .await?
                .ok_or_else(|| {
                    CoreError::Invalid(format!("{schema}.{table} is not a table or view"))
                });
        }
        let rel = self
            .describe_query(QueryId::DescribeRelation, schema, table)
            .await?;
        let rel = rel
            .rows
            .first()
            .ok_or_else(|| CoreError::Invalid(format!("{schema}.{table} does not exist")))?;
        let kind = cell(rel, 0)
            .and_then(|k| RelationKind::from_relkind(&k))
            .ok_or_else(|| {
                CoreError::Invalid(format!("{schema}.{table} is not a table or view"))
            })?;
        let comment = cell(rel, 1);
        let part_key = cell(rel, 2);
        let partition_of = match (cell(rel, 4), cell(rel, 5), cell(rel, 3)) {
            (Some(s), Some(t), Some(bound)) => Some(PartitionOf {
                schema: s,
                table: t,
                bound,
            }),
            _ => None,
        };

        // Columns.
        let cols = self
            .describe_query(QueryId::DescribeColumns, schema, table)
            .await?;
        let mut pk_from_columns: Vec<(u32, String)> = Vec::new();
        let columns: Vec<ColumnDef> = cols
            .rows
            .iter()
            .filter_map(|r| {
                let name = cell(r, 1)?;
                if let Some(p) = cell(r, 11).and_then(|p| p.parse::<u32>().ok()) {
                    pk_from_columns.push((p, name.clone()));
                }
                let expr = cell(r, 5);
                let generated = match (cell(r, 7).as_deref(), cell(r, 6).as_deref()) {
                    (Some("s"), _) => Generated::Stored(expr.clone().unwrap_or_default()),
                    (Some("v"), _) => Generated::Virtual(expr.clone().unwrap_or_default()),
                    (_, Some("a")) => Generated::IdentityAlways,
                    (_, Some("d")) => Generated::IdentityByDefault,
                    _ => Generated::None,
                };
                let default = if matches!(generated, Generated::None) {
                    expr
                } else {
                    None
                };
                Some(ColumnDef {
                    ordinal: cell(r, 0)?.parse().ok()?,
                    name,
                    type_name: cell(r, 2)?,
                    type_oid: cell(r, 3)?.parse().ok()?,
                    nullable: !flag(r, 4),
                    default,
                    generated,
                    hidden: flag(r, 8),
                    comment: cell(r, 9),
                    collation: cell(r, 10),
                })
            })
            .collect();
        pk_from_columns.sort();

        // Constraints.
        let cons = self
            .describe_query(QueryId::DescribeConstraints, schema, table)
            .await?;
        let (mut primary_key, mut unique_keys, mut foreign_keys, mut referenced_by, mut checks) =
            (None, Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for r in &cons.rows {
            let (Some(name), Some(ty), Some(def)) = (cell(r, 0), cell(r, 1), cell(r, 2)) else {
                continue;
            };
            let (own_schema, own_table) = (
                cell(r, 4).unwrap_or_default(),
                cell(r, 5).unwrap_or_default(),
            );
            let own = own_schema == schema && own_table == table;
            let key_cols = list(r, 3);
            match ty.as_str() {
                "p" if own => {
                    primary_key = Some(KeyDef {
                        name,
                        columns: key_cols,
                        definition: def,
                    })
                }
                "u" if own => unique_keys.push(KeyDef {
                    name,
                    columns: key_cols,
                    definition: def,
                }),
                "c" if own => checks.push(CheckDef {
                    name,
                    definition: def,
                }),
                "f" => {
                    let (on_update, on_delete) = parse_fk_actions(&def);
                    let fk = ForeignKeyDef {
                        name,
                        schema: own_schema,
                        table: own_table,
                        columns: key_cols,
                        ref_schema: cell(r, 6).unwrap_or_default(),
                        ref_table: cell(r, 7).unwrap_or_default(),
                        ref_columns: list(r, 8),
                        on_update,
                        on_delete,
                        definition: def,
                    };
                    if own {
                        foreign_keys.push(fk.clone());
                    }
                    if fk.ref_schema == schema && fk.ref_table == table {
                        referenced_by.push(fk);
                    }
                }
                _ => {}
            }
        }
        // CockroachDB's hidden `rowid` primary key has no constraint row: take it from the primary index.
        if primary_key.is_none() && !pk_from_columns.is_empty() {
            primary_key = Some(KeyDef {
                name: format!("{table}_pkey"),
                columns: pk_from_columns.iter().map(|(_, n)| n.clone()).collect(),
                definition: format!(
                    "PRIMARY KEY ({})",
                    pk_from_columns
                        .iter()
                        .map(|(_, n)| quote_ident(n).unwrap_or_default())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            });
        }

        // Indexes.
        let idx = self
            .describe_query(QueryId::DescribeIndexes, schema, table)
            .await?;
        let indexes: Vec<IndexDef> = idx
            .rows
            .iter()
            .filter_map(|r| {
                let definition = cell(r, 4)?;
                let (columns, include, predicate) = parse_index_def(&definition);
                Some(IndexDef {
                    name: cell(r, 0)?,
                    columns,
                    include,
                    unique: flag(r, 1),
                    primary: flag(r, 2),
                    method: cell(r, 3).unwrap_or_default(),
                    predicate,
                    is_constraint: flag(r, 5),
                    definition,
                    // NULL on CockroachDB, which has no index sizes.
                    size_bytes: cell(r, 6).and_then(|s| s.parse().ok()),
                })
            })
            .collect();

        // Partitions.
        let partition = match part_key {
            Some(key) => {
                let ch = self
                    .describe_query(QueryId::DescribeChildren, schema, table)
                    .await?;
                let children = ch
                    .rows
                    .iter()
                    .filter_map(|r| {
                        Some(PartitionChild {
                            name: cell(r, 0)?,
                            bound: cell(r, 1)?,
                        })
                    })
                    .collect();
                Some(PartitionInfo { key, children })
            }
            None => None,
        };

        // Views.
        let view_definition = if matches!(kind, RelationKind::View | RelationKind::MaterializedView)
        {
            let v = self
                .describe_query(QueryId::ViewDefinition, schema, table)
                .await?;
            v.rows.first().and_then(|r| cell(r, 0))
        } else {
            None
        };

        let row_identity = resolve_row_identity(kind, &columns, &primary_key, &unique_keys);
        Ok(TableDescription {
            object: ObjectRef {
                database: database.to_owned(),
                schema: schema.to_owned(),
                name: table.to_owned(),
            },
            kind,
            comment,
            columns,
            primary_key,
            unique_keys,
            foreign_keys,
            referenced_by,
            checks,
            indexes,
            partition,
            partition_of,
            view_definition,
            row_identity,
        })
    }

    /// What the DDL tab shows for the relation. CockroachDB: `SHOW CREATE` as is. SQLite: the
    /// statements it stored. PostgreSQL has no server-side function, so the schema is read for
    /// `saveslot-schema` to write it. A DDL folder gives the schema its files define.
    pub async fn table_ddl(&self, d: &TableDescription) -> Result<TableDdl, CoreError> {
        if let Some(structure) = self.structure() {
            let schema = schema_named(&structure, &d.object.schema)?;
            return Ok(TableDdl::Model(Box::new(schema.clone())));
        }
        match self.info().engine {
            EngineKind::Sqlite | EngineKind::DuckDb => {
                let (schema, table) = (d.object.schema.clone(), d.object.name.clone());
                let text = self.on_embedded(move |e| e.ddl(&schema, &table)).await?;
                Ok(TableDdl::Text(text))
            }
            EngineKind::Cockroach => {
                let sql = format!(
                    "select create_statement::text from [show create {}.{}]",
                    quote_ident(&d.object.schema)?,
                    quote_ident(&d.object.name)?
                );
                let rs = self.query_params(&sql, vec![]).await?;
                Ok(TableDdl::Text(
                    rs.rows.first().and_then(|r| cell(r, 0)).unwrap_or_default(),
                ))
            }
            _ => {
                let schema = self
                    .introspect_schema(&d.object.schema, Level::Sources, 0)
                    .await?;
                Ok(TableDdl::Model(Box::new(schema)))
            }
        }
    }
}
