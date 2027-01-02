//! Editable query results (Phase 12j, ADR-044): whether the rows of a query result can be edited,
//! and how. Two independent sources must agree:
//!
//! - the server's column origins ([`ColumnOrigin`]): every column that comes from a table comes from
//!   the same one;
//! - the statement's shape ([`QueryShape`], from `saveslot-lang`): one table in `FROM`, no join,
//!   grouping, `DISTINCT` or set operation, so one result row is one table row.
//!
//! The table's description then decides as for a table tab (ADR-009): its row identity must exist
//! and every identity column must be in the result. Columns with no origin (expressions) and a
//! second copy of a column are read-only. Edits then use the same change set, planner and apply
//! path as a table tab.

use thiserror::Error;

use crate::describe::TableDescription;
use crate::edit::RowKey;
use crate::engine::Capabilities;
use crate::model::{Cell, ColumnOrigin};

/// What the statement's text says about its rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryShape {
    /// A `SELECT` from one table: no join, grouping, `DISTINCT` or set operation.
    SingleTable,
    /// Not a plain `SELECT` (a write, DDL, `SHOW`, `SELECT … INTO`, a `WITH` that writes).
    NotSelect,
    Join,
    /// `GROUP BY`, `HAVING` or `DISTINCT`.
    Grouped,
    /// `UNION`, `INTERSECT` or `EXCEPT`.
    SetOperation,
    /// `FROM` a subquery, a function or `VALUES`, a `WITH` query, or no `FROM` at all.
    Derived,
}

/// Why a result cannot be edited (shown in the result's banner).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NotEditable {
    #[error("only the rows of a SELECT can be edited")]
    NotSelect,
    #[error("the query joins tables, so a result row is not one table row")]
    Join,
    #[error("rows are grouped or made distinct (GROUP BY, HAVING or DISTINCT)")]
    Grouped,
    #[error("the query combines results (UNION, INTERSECT or EXCEPT)")]
    SetOperation,
    #[error(
        "the rows do not come straight from a table (a subquery, a WITH query, a function or VALUES)"
    )]
    Derived,
    #[error("the engine does not say which table a result column comes from")]
    OriginsUnknown,
    #[error("no column comes from a table")]
    NoTableColumns,
    #[error("the columns come from more than one table")]
    SeveralTables,
    #[error("the table the columns come from could not be found")]
    UnknownTable,
    #[error("{table} cannot be edited: {reason}")]
    NoIdentity { table: String, reason: String },
    #[error("the key column{} {} {} not in the result; add {} to the SELECT list",
        if columns.len() == 1 { "" } else { "s" },
        columns.join(", "),
        if columns.len() == 1 { "is" } else { "are" },
        if columns.len() == 1 { "it" } else { "them" })]
    MissingIdentity { columns: Vec<String> },
}

impl NotEditable {
    /// What the statement and the engine rule out before any column is looked at. The statement
    /// comes first: a join could not be edited on any engine.
    pub fn of_statement(shape: QueryShape, capabilities: Capabilities) -> Option<Self> {
        Self::of_shape(shape).or_else(|| {
            (!capabilities.contains(Capabilities::COLUMN_ORIGINS)).then_some(Self::OriginsUnknown)
        })
    }

    fn of_shape(shape: QueryShape) -> Option<Self> {
        match shape {
            QueryShape::SingleTable => None,
            QueryShape::NotSelect => Some(Self::NotSelect),
            QueryShape::Join => Some(Self::Join),
            QueryShape::Grouped => Some(Self::Grouped),
            QueryShape::SetOperation => Some(Self::SetOperation),
            QueryShape::Derived => Some(Self::Derived),
        }
    }
}

/// The one table a result's columns come from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum OriginTable {
    Oid(u32),
    Named { schema: String, table: String },
}

fn table_of(o: &ColumnOrigin) -> OriginTable {
    match o {
        ColumnOrigin::Oid { table, .. } => OriginTable::Oid(*table),
        ColumnOrigin::Named { schema, table, .. } => OriginTable::Named {
            schema: schema.clone(),
            table: table.clone(),
        },
    }
}

/// The table every originating column comes from.
pub fn origin_table(origins: &[Option<ColumnOrigin>]) -> Result<OriginTable, NotEditable> {
    let mut tables = origins.iter().flatten().map(table_of);
    let first = tables.next().ok_or(NotEditable::NoTableColumns)?;
    if tables.any(|t| t != first) {
        return Err(NotEditable::SeveralTables);
    }
    Ok(first)
}

/// A table named by oid in column origins, as the catalog describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginTableInfo {
    pub schema: String,
    pub table: String,
    /// Column number → name (dropped columns are absent).
    pub columns: std::collections::BTreeMap<i16, String>,
}

/// The table column behind each result column, given the table the origins name.
pub fn origin_columns(
    origins: &[Option<ColumnOrigin>],
    info: Option<&OriginTableInfo>,
) -> Vec<Option<String>> {
    origins
        .iter()
        .map(|o| match o {
            Some(ColumnOrigin::Oid { column, .. }) => info?.columns.get(column).cloned(),
            Some(ColumnOrigin::Named { column, .. }) => Some(column.clone()),
            None => None,
        })
        .collect()
}

/// How an editable result maps onto its table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultEdit {
    /// The table column behind each result column; `None` for a read-only one (an expression, or a
    /// column already shown earlier in the result).
    pub columns: Vec<Option<String>>,
    /// The result column of each row-identity column, in identity order.
    pub identity: Vec<usize>,
}

impl ResultEdit {
    /// The row key of a result row (its identity columns' text).
    pub fn key_of(&self, row: &[Cell]) -> Option<RowKey> {
        self.identity
            .iter()
            .map(|i| row.get(*i)?.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .map(RowKey)
    }

    /// The table column behind result column `col`, if it can be edited.
    pub fn column(&self, col: usize) -> Option<&str> {
        self.columns.get(col)?.as_deref()
    }
}

/// Decide whether a result can be edited. `columns` names the table column behind each result
/// column (resolved from the origins; `None` for an expression), `desc` describes the table.
pub fn result_edit(
    shape: QueryShape,
    columns: &[Option<String>],
    desc: &TableDescription,
) -> Result<ResultEdit, NotEditable> {
    if let Some(e) = NotEditable::of_shape(shape) {
        return Err(e);
    }
    let ids = desc
        .row_identity
        .columns()
        .ok_or_else(|| NotEditable::NoIdentity {
            table: desc.object.name.clone(),
            reason: match &desc.row_identity {
                crate::describe::RowIdentity::None { reason } => reason.clone(),
                _ => String::new(),
            },
        })?;
    let mut seen = std::collections::HashSet::new();
    let columns: Vec<Option<String>> = columns
        .iter()
        .map(|c| {
            c.as_ref()
                .filter(|c| desc.column(c).is_some() && seen.insert((*c).clone()))
                .cloned()
        })
        .collect();
    let mut identity = Vec::with_capacity(ids.len());
    let mut missing = Vec::new();
    for id in ids {
        match columns
            .iter()
            .position(|c| c.as_deref() == Some(id.as_str()))
        {
            Some(i) => identity.push(i),
            None => missing.push(id.clone()),
        }
    }
    if !missing.is_empty() {
        return Err(NotEditable::MissingIdentity { columns: missing });
    }
    Ok(ResultEdit { columns, identity })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::describe::{ColumnDef, Generated, RowIdentity};
    use crate::model::ObjectRef;
    use crate::schema::RelationKind;

    fn desc(identity: RowIdentity) -> TableDescription {
        let col = |n: &str, ordinal| ColumnDef {
            ordinal,
            name: n.into(),
            type_name: "text".into(),
            type_oid: 25,
            nullable: true,
            default: None,
            generated: Generated::None,
            hidden: false,
            comment: None,
            collation: None,
        };
        TableDescription {
            object: ObjectRef {
                database: "db".into(),
                schema: "public".into(),
                name: "users".into(),
            },
            kind: RelationKind::Table,
            comment: None,
            columns: vec![col("id", 1), col("email", 2), col("name", 3)],
            primary_key: None,
            unique_keys: vec![],
            foreign_keys: vec![],
            referenced_by: vec![],
            checks: vec![],
            indexes: vec![],
            partition: None,
            partition_of: None,
            view_definition: None,
            row_identity: identity,
        }
    }

    fn pk() -> TableDescription {
        desc(RowIdentity::PrimaryKey(vec!["id".into()]))
    }

    fn cols(c: &[Option<&str>]) -> Vec<Option<String>> {
        c.iter().map(|c| c.map(str::to_owned)).collect()
    }

    fn oid(table: u32, column: i16) -> Option<ColumnOrigin> {
        Some(ColumnOrigin::Oid { table, column })
    }

    #[test]
    fn origins_must_name_one_table() {
        assert_eq!(
            origin_table(&[oid(7, 1), None, oid(7, 2)]),
            Ok(OriginTable::Oid(7))
        );
        assert_eq!(
            origin_table(&[oid(7, 1), oid(8, 1)]),
            Err(NotEditable::SeveralTables)
        );
        assert_eq!(
            origin_table(&[None, None]),
            Err(NotEditable::NoTableColumns)
        );
        assert_eq!(origin_table(&[]), Err(NotEditable::NoTableColumns));
        let named = |t: &str| {
            Some(ColumnOrigin::Named {
                schema: "main".into(),
                table: t.into(),
                column: "a".into(),
            })
        };
        assert_eq!(
            origin_table(&[named("t"), named("t")]),
            Ok(OriginTable::Named {
                schema: "main".into(),
                table: "t".into()
            })
        );
        assert_eq!(
            origin_table(&[named("t"), named("u")]),
            Err(NotEditable::SeveralTables)
        );
    }

    #[test]
    fn a_single_table_select_with_its_key_is_editable() {
        let e = result_edit(
            QueryShape::SingleTable,
            &cols(&[Some("email"), Some("id"), None, Some("email")]),
            &pk(),
        )
        .unwrap();
        // The expression and the second copy of email are read-only.
        assert_eq!(e.columns, cols(&[Some("email"), Some("id"), None, None]));
        assert_eq!(e.identity, vec![1]);
        assert_eq!(e.column(0), Some("email"));
        assert_eq!(e.column(2), None);
        let row = [
            Cell::text("a@b"),
            Cell::text("42"),
            Cell::Null,
            Cell::text("a@b"),
        ];
        assert_eq!(e.key_of(&row), Some(RowKey(vec!["42".into()])));
        assert_eq!(e.key_of(&[Cell::text("x"), Cell::Null]), None);
    }

    #[test]
    fn an_engine_without_column_origins_says_so_after_what_the_statement_rules_out() {
        use crate::EngineKind;
        let of =
            |shape, engine: EngineKind| NotEditable::of_statement(shape, engine.capabilities());
        assert_eq!(
            of(QueryShape::SingleTable, EngineKind::DuckDb),
            Some(NotEditable::OriginsUnknown)
        );
        assert_eq!(
            of(QueryShape::Join, EngineKind::DuckDb),
            Some(NotEditable::Join)
        );
        for engine in EngineKind::ALL {
            if engine != EngineKind::DuckDb {
                assert_eq!(of(QueryShape::SingleTable, engine), None, "{engine:?}");
            }
        }
    }

    #[test]
    fn refusals_say_why() {
        for (shape, want) in [
            (QueryShape::NotSelect, NotEditable::NotSelect),
            (QueryShape::Join, NotEditable::Join),
            (QueryShape::Grouped, NotEditable::Grouped),
            (QueryShape::SetOperation, NotEditable::SetOperation),
            (QueryShape::Derived, NotEditable::Derived),
        ] {
            assert_eq!(result_edit(shape, &cols(&[Some("id")]), &pk()), Err(want));
        }
        let missing = result_edit(QueryShape::SingleTable, &cols(&[Some("email")]), &pk());
        assert_eq!(
            missing.as_ref().unwrap_err().to_string(),
            "the key column id is not in the result; add it to the SELECT list"
        );
        let two = desc(RowIdentity::UniqueNotNull(vec!["id".into(), "name".into()]));
        assert_eq!(
            result_edit(QueryShape::SingleTable, &cols(&[Some("email")]), &two)
                .unwrap_err()
                .to_string(),
            "the key columns id, name are not in the result; add them to the SELECT list"
        );
        let none = desc(RowIdentity::None {
            reason: "it has no primary key or unique key".into(),
        });
        assert_eq!(
            result_edit(QueryShape::SingleTable, &cols(&[Some("id")]), &none)
                .unwrap_err()
                .to_string(),
            "users cannot be edited: it has no primary key or unique key"
        );
        // A column the description does not know (dropped meanwhile) is not editable.
        let e = result_edit(
            QueryShape::SingleTable,
            &cols(&[Some("id"), Some("gone")]),
            &pk(),
        )
        .unwrap();
        assert_eq!(e.columns, cols(&[Some("id"), None]));
    }
}
