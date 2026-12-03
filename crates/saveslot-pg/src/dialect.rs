//! All PostgreSQL vs CockroachDB differences live here (design §4.2, §7.3). Introspection SQL
//! files are embedded with `include_str!`; the CockroachDB variant falls back to the PG file when
//! it does not override it.

use saveslot_core::{ServerFlavor, ServerInfo};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QueryId {
    ListDatabases,
    ListSchemas,
    /// `$1` = schema name.
    ListRelations,
    /// `$1` = schema name, `$2` = table name.
    EstimateRows,
    /// `$1` = schema name, `$2` = table name.
    TableColumns,
    /// `$1` = schema, `$2` = relation (all `Describe*`, `ViewDefinition`).
    DescribeRelation,
    DescribeColumns,
    DescribeConstraints,
    DescribeIndexes,
    DescribeChildren,
    ViewDefinition,
}

impl QueryId {
    pub const ALL: [QueryId; 11] = [
        QueryId::ListDatabases,
        QueryId::ListSchemas,
        QueryId::ListRelations,
        QueryId::EstimateRows,
        QueryId::TableColumns,
        QueryId::DescribeRelation,
        QueryId::DescribeColumns,
        QueryId::DescribeConstraints,
        QueryId::DescribeIndexes,
        QueryId::DescribeChildren,
        QueryId::ViewDefinition,
    ];

    /// Number of bind parameters the query expects.
    pub fn param_count(self) -> usize {
        match self {
            QueryId::ListDatabases | QueryId::ListSchemas => 0,
            QueryId::ListRelations => 1,
            _ => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dialect {
    Postgres(String),
    Cockroach(String),
}

impl Dialect {
    pub fn from_info(info: &ServerInfo) -> Self {
        match info.flavor {
            ServerFlavor::Postgres => Dialect::Postgres(info.server_version.clone()),
            ServerFlavor::Cockroach => Dialect::Cockroach(info.server_version.clone()),
        }
    }

    pub fn flavor(&self) -> ServerFlavor {
        match self {
            Dialect::Postgres(_) => ServerFlavor::Postgres,
            Dialect::Cockroach(_) => ServerFlavor::Cockroach,
        }
    }

    /// The SQL text for `id`. Every statement is parameterised with `$n` placeholders.
    pub fn sql(&self, id: QueryId) -> &'static str {
        match self {
            Dialect::Postgres(_) => pg_sql(id),
            Dialect::Cockroach(_) => crdb_sql(id).unwrap_or_else(|| pg_sql(id)),
        }
    }
}

pub fn pg_sql(id: QueryId) -> &'static str {
    match id {
        QueryId::ListDatabases => include_str!("queries/pg/list_databases.sql"),
        QueryId::ListSchemas => include_str!("queries/pg/list_schemas.sql"),
        QueryId::ListRelations => include_str!("queries/pg/list_relations.sql"),
        QueryId::EstimateRows => include_str!("queries/pg/estimate_rows.sql"),
        QueryId::TableColumns => include_str!("queries/pg/table_columns.sql"),
        QueryId::DescribeRelation => include_str!("queries/pg/describe_relation.sql"),
        QueryId::DescribeColumns => include_str!("queries/pg/describe_columns.sql"),
        QueryId::DescribeConstraints => include_str!("queries/pg/describe_constraints.sql"),
        QueryId::DescribeIndexes => include_str!("queries/pg/describe_indexes.sql"),
        QueryId::DescribeChildren => include_str!("queries/pg/describe_children.sql"),
        QueryId::ViewDefinition => include_str!("queries/pg/view_definition.sql"),
    }
}

/// CockroachDB overrides; `None` means "use the PostgreSQL file".
pub fn crdb_sql(id: QueryId) -> Option<&'static str> {
    Some(match id {
        QueryId::ListDatabases => include_str!("queries/crdb/list_databases.sql"),
        QueryId::ListRelations => include_str!("queries/crdb/list_relations.sql"),
        QueryId::EstimateRows => include_str!("queries/crdb/estimate_rows.sql"),
        QueryId::TableColumns => include_str!("queries/crdb/table_columns.sql"),
        QueryId::DescribeRelation => include_str!("queries/crdb/describe_relation.sql"),
        QueryId::DescribeColumns => include_str!("queries/crdb/describe_columns.sql"),
        QueryId::DescribeChildren => include_str!("queries/crdb/describe_children.sql"),
        QueryId::DescribeConstraints | QueryId::DescribeIndexes | QueryId::ViewDefinition => {
            return None;
        }
        QueryId::ListSchemas => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_query_has_a_pg_file_with_matching_placeholders() {
        for id in QueryId::ALL {
            let sql = pg_sql(id);
            assert!(sql.to_lowercase().contains("select"), "{id:?}");
            for d in [
                Dialect::Postgres("18".into()),
                Dialect::Cockroach("v26".into()),
            ] {
                let sql = d.sql(id);
                let max = (1..=9)
                    .filter(|n| sql.contains(&format!("${n}")))
                    .max()
                    .unwrap_or(0);
                assert_eq!(max, id.param_count(), "{id:?} on {d:?}");
            }
        }
    }

    #[test]
    fn cockroach_falls_back_to_pg_when_not_overridden() {
        let c = Dialect::Cockroach("v26".into());
        assert_eq!(c.sql(QueryId::ListSchemas), pg_sql(QueryId::ListSchemas));
        assert_ne!(
            c.sql(QueryId::ListRelations),
            pg_sql(QueryId::ListRelations)
        );
    }

    #[test]
    fn queries_never_concatenate_user_input() {
        // Placeholders only: no query text contains a format marker.
        for id in QueryId::ALL {
            assert!(!pg_sql(id).contains("{}"));
        }
    }
}
