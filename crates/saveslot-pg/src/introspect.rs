//! Schema introspection on top of [`SessionHandle`] (design §7.3).

use std::sync::Arc;
use std::time::{Duration, Instant};

use saveslot_core::result_edit::OriginTableInfo;
use saveslot_core::{
    CoreError, DatabaseInfo, EngineKind, KeyColumn, PageQuery, PageRequest, RelationInfo,
    RelationKind, ResultSet, SchemaInfo, Seek, TableColumn, build_count_query, build_keyset_query,
    build_page_query, dialect_for, is_system_database, is_system_schema,
};

use crate::catalog::{Catalog, QueryId};
use crate::session::{SessionHandle, ddl};

fn cell(row: &[saveslot_core::Cell], i: usize) -> Option<String> {
    row.get(i).and_then(|c| c.as_str()).map(str::to_owned)
}

/// The name of the model's one database for a MySQL or MariaDB server.
pub const MYSQL_SERVER_NODE: &str = "server";

impl SessionHandle {
    /// The object tree's name for the database this session is in. On MySQL and MariaDB the tree
    /// has one node for the whole server ([`MYSQL_SERVER_NODE`]).
    pub fn tree_database(&self) -> String {
        if self.is_mysql_family() {
            MYSQL_SERVER_NODE.to_owned()
        } else {
            self.info().current_database.clone()
        }
    }

    /// The database to connect to for the object tree's node `node`: there is none called after
    /// MySQL's server node, so the profile's own is used.
    pub fn node_database(&self, node: &str, profile_database: &str) -> String {
        if self.is_mysql_family() && node == MYSQL_SERVER_NODE {
            profile_database.to_owned()
        } else {
            node.to_owned()
        }
    }

    /// Catalog queries for this session (PostgreSQL-wire engines).
    pub fn catalog(&self) -> Catalog {
        Catalog::from_info(self.info())
    }

    /// SQLite and DuckDB sessions introspect on the engine's thread instead of through catalog
    /// queries. Not for a DDL folder in SQLite's dialect, which has no file.
    pub(crate) fn is_embedded(&self) -> bool {
        let embedded = matches!(self.info().engine, EngineKind::Sqlite | EngineKind::DuckDb);
        !self.is_ddl_folder() && embedded
    }

    pub async fn list_databases(&self) -> Result<Vec<DatabaseInfo>, CoreError> {
        if self.is_ddl_folder() {
            return Ok(vec![self.folder_database()]);
        }
        if self.is_embedded() {
            return self.on_embedded(|e| e.list_databases()).await;
        }
        if self.is_mysql_family() {
            // A server's databases are the model's schemas (ADR-083): the server is the one
            // database node.
            return Ok(vec![DatabaseInfo {
                name: MYSQL_SERVER_NODE.into(),
                owner: None,
                comment: None,
                is_system: false,
            }]);
        }
        let engine = self.info().engine;
        let rs = self.run_query_id(QueryId::ListDatabases, &[]).await?;
        Ok(rs
            .rows
            .iter()
            .filter_map(|r| {
                let name = cell(r, 0)?;
                Some(DatabaseInfo {
                    is_system: is_system_database(engine, &name),
                    owner: cell(r, 1),
                    comment: cell(r, 2).filter(|c| !c.is_empty()),
                    name,
                })
            })
            .collect())
    }

    pub async fn list_schemas(&self) -> Result<Vec<SchemaInfo>, CoreError> {
        if let Some(structure) = self.structure() {
            return Ok(self.folder_schemas(&structure));
        }
        if self.is_embedded() {
            return self.on_embedded(|e| e.list_schemas()).await;
        }
        if self.is_mysql_family() {
            let dialect = dialect_for(self.info().engine);
            let names = self
                .on_mysql(|conn| {
                    Box::pin(async move {
                        saveslot_mysql::list_schemas(conn)
                            .await
                            .map_err(CoreError::from)
                    })
                })
                .await?;
            return Ok(names
                .into_iter()
                .map(|name| SchemaInfo {
                    is_system: dialect.is_system_schema(&name),
                    owner: None,
                    name,
                })
                .collect());
        }
        let rs = self.run_query_id(QueryId::ListSchemas, &[]).await?;
        Ok(rs
            .rows
            .iter()
            .filter_map(|r| {
                let name = cell(r, 0)?;
                Some(SchemaInfo {
                    is_system: is_system_schema(&name),
                    owner: cell(r, 1),
                    name,
                })
            })
            .collect())
    }

    pub async fn list_relations(&self, schema: &str) -> Result<Vec<RelationInfo>, CoreError> {
        if let Some(structure) = self.structure() {
            return Ok(ddl::relations(ddl::schema_named(&structure, schema)?));
        }
        if self.is_embedded() {
            let schema = schema.to_owned();
            return self.on_embedded(move |e| e.list_relations(&schema)).await;
        }
        if self.is_mysql_family() {
            let schema = schema.to_owned();
            return self
                .on_mysql(move |conn| {
                    Box::pin(async move {
                        saveslot_mysql::list_relations(conn, &schema)
                            .await
                            .map_err(CoreError::from)
                    })
                })
                .await;
        }
        let rs = self.run_query_id(QueryId::ListRelations, &[schema]).await?;
        Ok(rs
            .rows
            .iter()
            .filter_map(|r| {
                let name = cell(r, 0)?;
                let kind = RelationKind::from_relkind(&cell(r, 1)?)?;
                let parent = match (cell(r, 2), cell(r, 3)) {
                    (Some(s), Some(n)) => Some((s, n)),
                    _ => None,
                };
                Some(RelationInfo {
                    name,
                    kind,
                    parent,
                    estimated_rows: cell(r, 4)
                        .and_then(|v| v.parse::<i64>().ok())
                        .filter(|n| *n >= 0),
                    comment: cell(r, 5).filter(|c| !c.is_empty()),
                    has_row_identity: None,
                })
            })
            .collect())
    }

    /// Estimated row count of one table (`None` = unknown).
    pub async fn estimate_rows(&self, schema: &str, table: &str) -> Result<Option<i64>, CoreError> {
        if self.is_embedded() {
            let (schema, table) = (schema.to_owned(), table.to_owned());
            return self
                .on_embedded(move |e| e.estimate_rows(&schema, &table))
                .await;
        }
        if self.is_mysql_family() {
            let (schema, table) = (schema.to_owned(), table.to_owned());
            return self
                .on_mysql(move |conn| {
                    Box::pin(async move {
                        saveslot_mysql::estimate_rows(conn, &schema, &table)
                            .await
                            .map_err(CoreError::from)
                    })
                })
                .await;
        }
        let rs = self
            .run_query_id(QueryId::EstimateRows, &[schema, table])
            .await?;
        Ok(rs
            .rows
            .first()
            .and_then(|r| cell(r, 0))
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|n| *n >= 0))
    }

    /// The labels of the enum type `type_oid`, in declared order; empty for other types and on
    /// the embedded engines, which give none. The value editor's dropdown (Phase 12g, ADR-041).
    pub async fn enum_labels(&self, type_oid: u32) -> Result<Vec<String>, CoreError> {
        if self.is_embedded() {
            return Ok(Vec::new());
        }
        let oid = type_oid.to_string();
        let rs = self.run_query_id(QueryId::EnumLabels, &[&oid]).await?;
        Ok(rs.rows.iter().filter_map(|r| cell(r, 0)).collect())
    }

    /// The table a result column's origin names (`oid`): schema, name and its columns by number.
    /// `None` when no such table exists (dropped meanwhile). the embedded engines do not ask (Phase 12j, ADR-044).
    pub async fn origin_table(&self, oid: u32) -> Result<Option<OriginTableInfo>, CoreError> {
        if self.is_embedded() {
            return Ok(None);
        }
        let oid = oid.to_string();
        let rs = self.run_query_id(QueryId::OriginTable, &[&oid]).await?;
        let mut info: Option<OriginTableInfo> = None;
        for r in &rs.rows {
            let (Some(schema), Some(table), Some(num), Some(name)) =
                (cell(r, 0), cell(r, 1), cell(r, 2), cell(r, 3))
            else {
                continue;
            };
            let Ok(num) = num.parse::<i16>() else {
                continue;
            };
            info.get_or_insert_with(|| OriginTableInfo {
                schema,
                table,
                columns: Default::default(),
            })
            .columns
            .insert(num, name);
        }
        Ok(info)
    }

    /// Columns (including hidden ones) with types and primary-key positions.
    pub async fn table_columns(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<Vec<TableColumn>, CoreError> {
        if self.is_embedded() {
            let (schema, table) = (schema.to_owned(), table.to_owned());
            return self
                .on_embedded(move |e| e.table_columns(&schema, &table))
                .await;
        }
        if self.is_mysql_family() {
            let (schema, table) = (schema.to_owned(), table.to_owned());
            return self
                .on_mysql(move |conn| {
                    Box::pin(async move {
                        saveslot_mysql::table_columns(conn, &schema, &table)
                            .await
                            .map_err(CoreError::from)
                    })
                })
                .await;
        }
        let rs = self
            .run_query_id(QueryId::TableColumns, &[schema, table])
            .await?;
        Ok(rs
            .rows
            .iter()
            .filter_map(|r| {
                Some(TableColumn {
                    name: cell(r, 0)?,
                    type_name: cell(r, 1)?,
                    type_oid: cell(r, 2)?.parse().ok()?,
                    hidden: cell(r, 3).as_deref() == Some("true"),
                    pk_position: cell(r, 4).and_then(|v| v.parse().ok()),
                    not_null: cell(r, 5).as_deref() == Some("true"),
                })
            })
            .collect())
    }

    /// Fetch one page as text. `meta` supplies the type information for the selected columns.
    pub async fn fetch_page(
        &self,
        req: &PageRequest,
        meta: &[TableColumn],
    ) -> Result<(Arc<ResultSet>, Duration), CoreError> {
        let q = build_page_query(self.info().dialect(), req, meta)?;
        let quiet = self.untimed();
        self.as_page(req, &quiet, quiet.run_page(req, meta, q, false))
            .await
    }

    /// Fetch one page by key (ADR-035). Rows come back in display order: a backward or end seek is
    /// run in reverse and turned around here.
    pub async fn fetch_keyset_page(
        &self,
        req: &PageRequest,
        keys: &[KeyColumn],
        seek: &Seek,
        meta: &[TableColumn],
    ) -> Result<(Arc<ResultSet>, Duration), CoreError> {
        let q = build_keyset_query(self.info().dialect(), req, keys, seek, meta)?;
        let quiet = self.untimed();
        self.as_page(
            req,
            &quiet,
            quiet.run_page(req, meta, q, seek.is_reversed()),
        )
        .await
    }

    /// `fut` reported as one page fetch of `req`'s table (ADR-079).
    async fn as_page<T>(
        &self,
        req: &PageRequest,
        quiet: &SessionHandle,
        fut: impl std::future::Future<Output = Result<T, CoreError>>,
    ) -> Result<T, CoreError> {
        let target = format!("{}.{}", req.table.schema, req.table.name);
        self.as_one(
            saveslot_core::timing::OpKind::PageFetch,
            Some(&target),
            quiet,
            fut,
        )
        .await
    }

    async fn run_page(
        &self,
        req: &PageRequest,
        meta: &[TableColumn],
        q: PageQuery,
        reverse: bool,
    ) -> Result<(Arc<ResultSet>, Duration), CoreError> {
        let started = Instant::now();
        let rs = self.query_params(&q.sql, q.params).await?;
        let mut rows = rs.rows.clone();
        if reverse {
            rows.reverse();
        }
        let mut out = ResultSet {
            rows,
            ..Default::default()
        };
        out.columns = req
            .columns
            .iter()
            .map(|name| {
                let m = meta.iter().find(|c| &c.name == name);
                saveslot_core::ColumnMeta {
                    name: name.clone(),
                    type_oid: m.map_or(0, |m| m.type_oid),
                    type_name: m.map(|m| m.type_name.clone()),
                    origin: None,
                }
            })
            .collect();
        out.truncated = rs.rows.len() >= req.limit as usize;
        Ok((Arc::new(out), started.elapsed()))
    }

    /// Exact `count(*)` honouring the filters. Cancel with [`SessionHandle::cancel`].
    pub async fn count_exact(
        &self,
        table: &saveslot_core::RelationRef,
        filter: &Option<String>,
        value_filters: &[saveslot_core::ValueFilter],
    ) -> Result<i64, CoreError> {
        let q = build_count_query(self.info().dialect(), table, filter, value_filters)?;
        let rs = self.query_params(&q.sql, q.params).await?;
        rs.rows
            .first()
            .and_then(|r| cell(r, 0))
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| CoreError::Invalid("count returned no value".into()))
    }

    pub(crate) async fn run_query_id(
        &self,
        id: QueryId,
        params: &[&str],
    ) -> Result<std::sync::Arc<saveslot_core::ResultSet>, CoreError> {
        debug_assert_eq!(params.len(), id.param_count());
        let sql = self.catalog().sql(id);
        self.query_params(sql, params.iter().map(|s| (*s).to_owned()).collect())
            .await
    }
}
