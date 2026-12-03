//! Schema introspection on top of [`SessionHandle`] (design §7.3).

use saveslot_core::{
    CoreError, DatabaseInfo, RelationInfo, RelationKind, SchemaInfo, is_system_database,
    is_system_schema,
};

use crate::dialect::{Dialect, QueryId};
use crate::session::SessionHandle;

fn cell(row: &[saveslot_core::Cell], i: usize) -> Option<String> {
    row.get(i).and_then(|c| c.as_str()).map(str::to_owned)
}

impl SessionHandle {
    pub fn dialect(&self) -> Dialect {
        Dialect::from_info(self.info())
    }

    pub async fn list_databases(&self) -> Result<Vec<DatabaseInfo>, CoreError> {
        let flavor = self.info().flavor;
        let rs = self.run_query_id(QueryId::ListDatabases, &[]).await?;
        Ok(rs
            .rows
            .iter()
            .filter_map(|r| {
                let name = cell(r, 0)?;
                Some(DatabaseInfo {
                    is_system: is_system_database(flavor, &name),
                    owner: cell(r, 1),
                    comment: cell(r, 2).filter(|c| !c.is_empty()),
                    name,
                })
            })
            .collect())
    }

    pub async fn list_schemas(&self) -> Result<Vec<SchemaInfo>, CoreError> {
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

    async fn run_query_id(
        &self,
        id: QueryId,
        params: &[&str],
    ) -> Result<std::sync::Arc<saveslot_core::ResultSet>, CoreError> {
        debug_assert_eq!(params.len(), id.param_count());
        let sql = self.dialect().sql(id);
        self.query_params(sql, params.iter().map(|s| (*s).to_owned()).collect())
            .await
    }
}
