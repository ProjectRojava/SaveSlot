//! A filter that works on the table at hand, for the bar's placeholder.

use saveslot_core::TableColumn;

use crate::SqlDialect;
use crate::completion::written_name;
use crate::ty::Ty;

/// An example filter on one of `columns`: a number if there is one, else text, else any column.
/// `None` when none is visible.
pub fn filter_example(dialect: SqlDialect, columns: &[TableColumn]) -> Option<String> {
    let visible = || columns.iter().filter(|c| !c.hidden);
    let first = |ty: Ty| visible().find(|c| Ty::of_column(&c.type_name, dialect) == ty);
    let (column, condition) = first(Ty::Int)
        .map(|c| (c, "= 101"))
        .or_else(|| first(Ty::Text).map(|c| (c, "= 'abc'")))
        .or_else(|| visible().next().map(|c| (c, "IS NOT NULL")))?;
    let name = written_name(dialect, &column.name, false);
    Some(format!("{name} {condition}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use saveslot_core::EngineKind::{self, Cockroach, MySql, Postgres, Sqlite};

    /// The engine, the table's columns (name, type) and the example.
    type Case = (
        EngineKind,
        &'static [(&'static str, &'static str)],
        Option<&'static str>,
    );

    fn example(engine: EngineKind, columns: &[(&str, &str)]) -> Option<String> {
        let columns: Vec<TableColumn> = columns
            .iter()
            .map(|(name, type_name)| TableColumn {
                name: (*name).to_owned(),
                type_name: (*type_name).to_owned(),
                type_oid: 0,
                hidden: *name == "rowid",
                pk_position: None,
                not_null: false,
            })
            .collect();
        filter_example(crate::sql_dialect(engine), &columns)
    }

    #[test]
    fn the_example_uses_a_column_of_the_table() {
        let cases: [Case; 13] = [
            (
                Postgres,
                &[("name", "text"), ("id", "integer")],
                Some("id = 101"),
            ),
            (Postgres, &[("userId", "integer")], Some("\"userId\" = 101")),
            (Sqlite, &[("userId", "INTEGER")], Some("userId = 101")),
            (MySql, &[("order", "int")], Some("`order` = 101")),
            (
                Postgres,
                &[("First name", "text")],
                Some("\"First name\" = 'abc'"),
            ),
            (
                Postgres,
                &[
                    ("p", "point"),
                    ("r", "int4range"),
                    ("m", "int4multirange"),
                    ("name", "text"),
                ],
                Some("name = 'abc'"),
            ),
            (Postgres, &[("doc", "jsonb")], Some("doc IS NOT NULL")),
            (
                Cockroach,
                &[("rowid", "bigint"), ("name", "text")],
                Some("name = 'abc'"),
            ),
            (Postgres, &[], None),
            (
                Postgres,
                &[
                    ("id", "uuid"),
                    ("status", "appointment_status"),
                    ("kind", "context_type"),
                    ("job", "public.\"PrintJob\""),
                    ("p", "interval day to second"),
                    ("name", "character varying(20)"),
                ],
                Some("name = 'abc'"),
            ),
            (
                MySql,
                &[("g", "multipoint"), ("n", "bigint unsigned")],
                Some("n = 101"),
            ),
            (MySql, &[("n", "mediumtext")], Some("n = 'abc'")),
            (Sqlite, &[("n", "UNSIGNED BIG INT")], Some("n = 101")),
        ];
        for (engine, columns, expected) in cases {
            assert_eq!(example(engine, columns).as_deref(), expected, "{columns:?}");
        }
    }
}
