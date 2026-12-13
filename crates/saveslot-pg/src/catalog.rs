//! Catalog queries of the PostgreSQL-wire engines (design §4.2, §7.3): PostgreSQL vs CockroachDB
//! differences in introspection live here. The SQL files are embedded with `include_str!`; the
//! CockroachDB variant falls back to the PG file when it does not override it. SQL *shape*
//! (quoting, casts) is `saveslot_core::Dialect`; SQLite introspects in `saveslot-sqlite`.

use saveslot_core::{EngineKind, ServerInfo};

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
    // Object model queries (`$1` = schema name for `NamespaceOid`, else the schema's oid as text).
    NamespaceOid,
    ModelObjects,
    ModelColumns,
    ModelConstraints,
    ModelIndexes,
    ModelPartitions,
    ModelTableFlags,
    ModelTypes,
    ModelInherited,
    ModelRoutines,
    ModelSequences,
    ModelSources,
    ModelComments,
    ModelGrants,
    ModelDependencies,
    ModelFingerprint,
    ModelShared,
    ModelRelationStats,
    /// `$1` = the enum type's oid as text. Read on demand by the value editor (Phase 12g, ADR-041).
    EnumLabels,
    /// `$1` = a table's oid as text: its schema, name and live columns, for the origins of query
    /// result columns (Phase 12j, ADR-044).
    OriginTable,
}

impl QueryId {
    pub const ALL: [QueryId; 31] = [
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
        QueryId::NamespaceOid,
        QueryId::ModelObjects,
        QueryId::ModelColumns,
        QueryId::ModelConstraints,
        QueryId::ModelIndexes,
        QueryId::ModelPartitions,
        QueryId::ModelTableFlags,
        QueryId::ModelTypes,
        QueryId::ModelInherited,
        QueryId::ModelRoutines,
        QueryId::ModelSequences,
        QueryId::ModelSources,
        QueryId::ModelComments,
        QueryId::ModelGrants,
        QueryId::ModelDependencies,
        QueryId::ModelFingerprint,
        QueryId::ModelShared,
        QueryId::ModelRelationStats,
        QueryId::EnumLabels,
        QueryId::OriginTable,
    ];

    /// Number of bind parameters the query expects.
    pub fn param_count(self) -> usize {
        match self {
            QueryId::ListDatabases | QueryId::ListSchemas | QueryId::ModelShared => 0,
            QueryId::ListRelations
            | QueryId::NamespaceOid
            | QueryId::ModelObjects
            | QueryId::ModelColumns
            | QueryId::ModelConstraints
            | QueryId::ModelIndexes
            | QueryId::ModelPartitions
            | QueryId::ModelTableFlags
            | QueryId::ModelTypes
            | QueryId::ModelInherited
            | QueryId::ModelSources
            | QueryId::ModelSequences
            | QueryId::ModelComments
            | QueryId::ModelGrants
            | QueryId::ModelDependencies
            | QueryId::ModelFingerprint
            | QueryId::EnumLabels
            | QueryId::OriginTable => 1,
            _ => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Catalog {
    Postgres(String),
    Cockroach(String),
}

impl Catalog {
    pub fn from_info(info: &ServerInfo) -> Self {
        match info.engine {
            EngineKind::Cockroach => Catalog::Cockroach(info.server_version.clone()),
            _ => Catalog::Postgres(info.server_version.clone()),
        }
    }

    /// The SQL text for `id`. Every statement is parameterised with `$n` placeholders.
    pub fn sql(&self, id: QueryId) -> &'static str {
        match self {
            Catalog::Postgres(_) => pg_sql(id),
            Catalog::Cockroach(_) => crdb_sql(id).unwrap_or_else(|| pg_sql(id)),
        }
    }
}

pub fn pg_sql(id: QueryId) -> &'static str {
    match id {
        QueryId::ListDatabases => include_str!("queries/pg/list_databases.sql"),
        QueryId::ListSchemas => include_str!("queries/pg/list_schemas.sql"),
        QueryId::ListRelations => include_str!("queries/pg/list_relations.sql"),
        QueryId::EstimateRows => include_str!("queries/pg/estimate_rows.sql"),
        QueryId::EnumLabels => include_str!("queries/pg/enum_labels.sql"),
        QueryId::OriginTable => include_str!("queries/pg/origin_table.sql"),
        QueryId::TableColumns => include_str!("queries/pg/table_columns.sql"),
        QueryId::DescribeRelation => include_str!("queries/pg/describe_relation.sql"),
        QueryId::DescribeColumns => include_str!("queries/pg/describe_columns.sql"),
        QueryId::DescribeConstraints => include_str!("queries/pg/describe_constraints.sql"),
        QueryId::DescribeIndexes => include_str!("queries/pg/describe_indexes.sql"),
        QueryId::DescribeChildren => include_str!("queries/pg/describe_children.sql"),
        QueryId::ViewDefinition => include_str!("queries/pg/view_definition.sql"),
        QueryId::NamespaceOid => include_str!("queries/pg/namespace_oid.sql"),
        QueryId::ModelObjects => include_str!("queries/pg/model_objects.sql"),
        QueryId::ModelColumns => include_str!("queries/pg/model_columns.sql"),
        QueryId::ModelConstraints => include_str!("queries/pg/model_constraints.sql"),
        QueryId::ModelIndexes => include_str!("queries/pg/model_indexes.sql"),
        QueryId::ModelPartitions => include_str!("queries/pg/model_partitions.sql"),
        QueryId::ModelTableFlags => include_str!("queries/pg/model_table_flags.sql"),
        QueryId::ModelTypes => include_str!("queries/pg/model_types.sql"),
        QueryId::ModelInherited => include_str!("queries/pg/model_inherited.sql"),
        QueryId::ModelRoutines => include_str!("queries/pg/model_routines.sql"),
        QueryId::ModelSources => include_str!("queries/pg/model_sources.sql"),
        QueryId::ModelSequences => include_str!("queries/pg/model_sequences.sql"),
        QueryId::ModelComments => include_str!("queries/pg/model_comments.sql"),
        QueryId::ModelGrants => include_str!("queries/pg/model_grants.sql"),
        QueryId::ModelDependencies => include_str!("queries/pg/model_dependencies.sql"),
        QueryId::ModelFingerprint => include_str!("queries/pg/model_fingerprint.sql"),
        QueryId::ModelShared => include_str!("queries/pg/model_shared.sql"),
        QueryId::ModelRelationStats => include_str!("queries/pg/model_relation_stats.sql"),
    }
}

/// CockroachDB overrides; `None` means "use the PostgreSQL file".
pub fn crdb_sql(id: QueryId) -> Option<&'static str> {
    Some(match id {
        QueryId::ListDatabases => include_str!("queries/crdb/list_databases.sql"),
        QueryId::ViewDefinition => include_str!("queries/crdb/view_definition.sql"),
        QueryId::ListRelations => include_str!("queries/crdb/list_relations.sql"),
        QueryId::EstimateRows => include_str!("queries/crdb/estimate_rows.sql"),
        QueryId::TableColumns => include_str!("queries/crdb/table_columns.sql"),
        QueryId::DescribeRelation => include_str!("queries/crdb/describe_relation.sql"),
        QueryId::DescribeColumns => include_str!("queries/crdb/describe_columns.sql"),
        QueryId::DescribeChildren => include_str!("queries/crdb/describe_children.sql"),
        QueryId::DescribeIndexes => include_str!("queries/crdb/describe_indexes.sql"),
        QueryId::ModelColumns => include_str!("queries/crdb/model_columns.sql"),
        QueryId::ModelSources => include_str!("queries/crdb/model_sources.sql"),
        QueryId::ModelComments => include_str!("queries/crdb/model_comments.sql"),
        QueryId::ModelGrants => include_str!("queries/crdb/model_grants.sql"),
        QueryId::ModelDependencies => include_str!("queries/crdb/model_dependencies.sql"),
        QueryId::ModelFingerprint => include_str!("queries/crdb/model_fingerprint.sql"),
        QueryId::ModelShared => include_str!("queries/crdb/model_shared.sql"),
        QueryId::DescribeConstraints
        | QueryId::ListSchemas
        | QueryId::NamespaceOid
        | QueryId::ModelObjects
        | QueryId::ModelConstraints
        | QueryId::ModelIndexes
        | QueryId::ModelPartitions
        | QueryId::ModelTableFlags
        | QueryId::ModelTypes
        | QueryId::ModelInherited
        | QueryId::ModelRoutines
        | QueryId::ModelSequences
        | QueryId::ModelRelationStats
        | QueryId::EnumLabels
        | QueryId::OriginTable => return None,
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
                Catalog::Postgres("18".into()),
                Catalog::Cockroach("v26".into()),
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
        let c = Catalog::Cockroach("v26".into());
        assert_eq!(c.sql(QueryId::ListSchemas), pg_sql(QueryId::ListSchemas));
        assert_ne!(
            c.sql(QueryId::ListRelations),
            pg_sql(QueryId::ListRelations)
        );
    }

    /// CockroachDB has no storage-size functions (older and managed versions reject them with
    /// 42883, newer ones return NULL), so no CockroachDB query may call them. Relation sizes on
    /// CockroachDB come from `SHOW RANGES` instead (`relation_stats`).
    #[test]
    fn cockroach_queries_call_no_postgres_size_functions() {
        let c = Catalog::Cockroach("v26".into());
        for id in QueryId::ALL {
            if id == QueryId::ModelRelationStats {
                continue;
            }
            let sql = c.sql(id);
            for f in [
                "pg_relation_size",
                "pg_total_relation_size",
                "pg_indexes_size",
                "pg_table_size",
            ] {
                assert!(!sql.contains(f), "{id:?} calls {f}");
            }
        }
    }

    #[test]
    fn queries_never_concatenate_user_input() {
        // Placeholders only: no query text contains a format marker.
        for id in QueryId::ALL {
            assert!(!pg_sql(id).contains("{}"));
        }
    }
}
