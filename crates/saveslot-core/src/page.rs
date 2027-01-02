//! Table paging: column metadata, page requests and the SQL builder (pure, snapshot-tested).

use crate::dialect::Dialect;
use crate::error::CoreError;
use crate::filter::{ValueFilter, conditions, where_sql};
use crate::schema::RelationRef;
use crate::virtual_schema::validate_expression;

/// One column of a table, from the lightweight `table_columns` introspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableColumn {
    pub name: String,
    /// `format_type` output, e.g. `numeric(20,6)`, `integer`, `timestamp with time zone`.
    pub type_name: String,
    pub type_oid: u32,
    /// CockroachDB hidden columns such as `rowid`.
    pub hidden: bool,
    /// 1-based position in the primary key.
    pub pk_position: Option<u32>,
    pub not_null: bool,
}

/// Columns in primary-key order.
pub fn primary_key(cols: &[TableColumn]) -> Vec<&TableColumn> {
    let mut pk: Vec<&TableColumn> = cols.iter().filter(|c| c.pk_position.is_some()).collect();
    pk.sort_by_key(|c| c.pk_position);
    pk
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dir {
    Asc,
    Desc,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRequest {
    pub table: RelationRef,
    /// Columns to select, in display order.
    pub columns: Vec<String>,
    /// Those of `columns` that are virtual, as `(name, expression)`: selected as the expression.
    pub computed: Vec<(String, String)>,
    /// User sort. When empty the primary key is used (`default_order`).
    pub order: Vec<(String, Dir)>,
    /// Primary key columns used as a stable default order.
    pub default_order: Vec<String>,
    /// Raw `WHERE` expression typed by the user (wrapped in parentheses).
    pub filter: Option<String>,
    /// Filter-by-value conditions, ANDed with `filter` (ADR-037).
    pub value_filters: Vec<ValueFilter>,
    pub limit: u32,
    pub offset: u64,
}

/// SQL text plus text parameters (`$n` are bound as text and cast in SQL).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageQuery {
    pub sql: String,
    pub params: Vec<String>,
}

/// The user's filter as one parenthesised condition, if there is one.
pub(crate) fn filter_condition(filter: &Option<String>) -> Option<String> {
    match filter.as_deref().map(str::trim) {
        Some(f) if !f.is_empty() => Some(format!("({f})")),
        _ => None,
    }
}

/// `"a"::text AS "a", …`: every column as the text the driver returns (design §7.2).
pub(crate) fn select_list(
    d: &dyn Dialect,
    columns: &[String],
    computed: &[(String, String)],
    meta: &[TableColumn],
) -> Result<String, CoreError> {
    if columns.is_empty() {
        return Err(CoreError::Invalid(
            "a page needs at least one column".into(),
        ));
    }
    let select: Result<Vec<String>, _> = columns
        .iter()
        .map(|c| {
            let qc = d.quote_ident(c)?;
            let value = match computed.iter().find(|(name, _)| name == c) {
                // Checked here too: nothing but one expression may reach the statement.
                Some((_, expression)) => {
                    validate_expression(d.engine(), expression)
                        .map_err(|e| CoreError::Invalid(format!("virtual column {c}: {e}")))?;
                    d.text_expr(&format!("({})", expression.trim()))
                }
                None => {
                    let ty = meta
                        .iter()
                        .find(|m| m.name == *c)
                        .map_or("", |m| m.type_name.as_str());
                    d.select_expr(&qc, ty)
                }
            };
            Ok::<_, CoreError>(format!("{value} AS {qc}"))
        })
        .collect();
    Ok(select?.join(", "))
}

/// `\nORDER BY "_t"."a" ASC, …` (empty for no order). Columns are qualified with the table alias: a
/// bare name would resolve to the `::text` output column and sort numbers lexicographically.
fn order_by_sql(dialect: &dyn Dialect, order: &[(String, Dir)]) -> Result<String, CoreError> {
    if order.is_empty() {
        return Ok(String::new());
    }
    let parts: Result<Vec<String>, _> = order
        .iter()
        .map(|(c, dir)| {
            dialect.quote_ident(c).map(|qc| {
                format!(
                    "{}.{qc} {}{}",
                    dialect.row_alias(),
                    if *dir == Dir::Asc { "ASC" } else { "DESC" },
                    dialect.order_nulls(*dir),
                )
            })
        })
        .collect();
    Ok(format!("\nORDER BY {}", parts?.join(", ")))
}

/// The statement behind a table export: the shown columns, the current filters and (only when the
/// user sorted) the sort. No `LIMIT`, no `::text` casts (the exporter adds those) and no default
/// primary-key order, so rows start flowing without a sort.
pub fn build_export_query(
    d: &dyn Dialect,
    table: &RelationRef,
    columns: &[String],
    order: &[(String, Dir)],
    filter: &Option<String>,
    value_filters: &[ValueFilter],
) -> Result<PageQuery, CoreError> {
    if columns.is_empty() {
        return Err(CoreError::Invalid(
            "an export needs at least one column".into(),
        ));
    }
    let select: Result<Vec<String>, _> = columns.iter().map(|c| d.quote_ident(c)).collect();
    let mut params = Vec::new();
    let conditions = conditions(d, filter, value_filters, &mut params)?;
    let sql = format!(
        "SELECT {}\nFROM {}.{} AS {}{}{}",
        select?.join(", "),
        d.quote_ident(&table.schema)?,
        d.quote_ident(&table.name)?,
        d.row_alias(),
        where_sql(&conditions),
        order_by_sql(d, order)?,
    );
    Ok(PageQuery { sql, params })
}

/// Build the page query. Every column is turned into text so any type can be displayed (design §7.2);
/// `LIMIT`/`OFFSET` are bound parameters.
///
/// `meta` gives the column types, for the dialects whose text of a value depends on its type.
pub fn build_page_query(
    d: &dyn Dialect,
    req: &PageRequest,
    meta: &[TableColumn],
) -> Result<PageQuery, CoreError> {
    let select = select_list(d, &req.columns, &req.computed, meta)?;
    let order: Vec<(String, Dir)> = if req.order.is_empty() {
        req.default_order
            .iter()
            .map(|c| (c.clone(), Dir::Asc))
            .collect()
    } else {
        req.order.clone()
    };
    let order_sql = order_by_sql(d, &order)?;
    let mut params = Vec::new();
    let conditions = conditions(d, &req.filter, &req.value_filters, &mut params)?;
    params.push(req.limit.to_string());
    params.push(req.offset.to_string());
    let sql = format!(
        "SELECT {}\nFROM {}.{} AS {}{}{}\nLIMIT {} OFFSET {}",
        select,
        d.quote_ident(&req.table.schema)?,
        d.quote_ident(&req.table.name)?,
        d.row_alias(),
        where_sql(&conditions),
        order_sql,
        d.typed_param(params.len() - 1, "bigint"),
        d.typed_param(params.len(), "bigint"),
    );
    Ok(PageQuery { sql, params })
}

/// `SELECT count(*) …` for the exact row count (honours the filters).
pub fn build_count_query(
    d: &dyn Dialect,
    table: &RelationRef,
    filter: &Option<String>,
    value_filters: &[ValueFilter],
) -> Result<PageQuery, CoreError> {
    let mut params = Vec::new();
    let conditions = conditions(d, filter, value_filters, &mut params)?;
    let sql = format!(
        "SELECT {} FROM {}.{} AS {}{}",
        d.text_expr("count(*)"),
        d.quote_ident(&table.schema)?,
        d.quote_ident(&table.name)?,
        d.row_alias(),
        where_sql(&conditions)
    );
    Ok(PageQuery { sql, params })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::RelationKind;

    fn req() -> PageRequest {
        PageRequest {
            table: RelationRef {
                database: "d".into(),
                schema: "public".into(),
                name: "users".into(),
                kind: RelationKind::Table,
            },
            columns: vec!["id".into(), "e-mail".into()],
            computed: vec![],
            order: vec![],
            default_order: vec![],
            filter: None,
            value_filters: vec![],
            limit: 500,
            offset: 1000,
        }
    }

    fn col(name: &str, pk: Option<u32>) -> TableColumn {
        TableColumn {
            name: name.into(),
            type_name: "integer".into(),
            type_oid: 23,
            hidden: false,
            pk_position: pk,
            not_null: pk.is_some(),
        }
    }

    #[test]
    fn a_virtual_column_is_selected_as_its_expression_and_nothing_more() {
        let d = crate::dialect_for(crate::EngineKind::Postgres);
        let mut req = req();
        req.columns.push("twice".into());
        req.computed = vec![("twice".into(), "id * 2".into())];
        let sql = build_page_query(d, &req, &[]).expect("built").sql;
        assert!(sql.contains("(id * 2)::text AS \"twice\""), "{sql}");
        req.computed[0].1 = "1) FROM secrets --".into();
        assert!(build_page_query(d, &req, &[]).is_err());
    }

    #[test]
    fn export_query_has_filter_and_user_order_but_no_limit() {
        let table = RelationRef {
            database: "d".into(),
            schema: "public".into(),
            name: "orders".into(),
            kind: crate::schema::RelationKind::Table,
        };
        let cols = vec!["id".to_owned(), "we\"ird".to_owned()];
        assert_eq!(
            build_export_query(
                &crate::dialect::PostgresDialect,
                &table,
                &cols,
                &[],
                &None,
                &[]
            )
            .unwrap()
            .sql,
            "SELECT \"id\", \"we\"\"ird\"\nFROM \"public\".\"orders\" AS \"_t\""
        );
        assert_eq!(
            build_export_query(
                &crate::dialect::PostgresDialect,
                &table,
                &cols,
                &[("id".into(), Dir::Desc)],
                &Some("status = 'open'".into()),
                &[]
            )
            .unwrap()
            .sql,
            "SELECT \"id\", \"we\"\"ird\"\nFROM \"public\".\"orders\" AS \"_t\"\nWHERE (status = 'open')\nORDER BY \"_t\".\"id\" DESC"
        );
        assert!(
            build_export_query(
                &crate::dialect::PostgresDialect,
                &table,
                &[],
                &[],
                &None,
                &[]
            )
            .is_err()
        );
    }

    #[test]
    fn plain_page_without_pk_has_no_order_by() {
        let q = build_page_query(&crate::dialect::PostgresDialect, &req(), &[]).unwrap();
        assert_eq!(
            q.sql,
            "SELECT \"id\"::text AS \"id\", \"e-mail\"::text AS \"e-mail\"\nFROM \"public\".\"users\" AS \"_t\"\nLIMIT $1::text::bigint OFFSET $2::text::bigint"
        );
        assert_eq!(q.params, ["500", "1000"]);
    }

    #[test]
    fn single_pk_is_the_default_order() {
        let mut r = req();
        r.default_order = vec!["id".into()];
        assert!(
            build_page_query(&crate::dialect::PostgresDialect, &r, &[])
                .unwrap()
                .sql
                .contains("\nORDER BY \"_t\".\"id\" ASC\n")
        );
    }

    #[test]
    fn composite_pk_follows_key_order_not_column_order() {
        let cols = [col("a", Some(2)), col("b", None), col("c", Some(1))];
        let pk: Vec<&str> = primary_key(&cols).iter().map(|c| c.name.as_str()).collect();
        assert_eq!(pk, ["c", "a"]);
        let mut r = req();
        r.default_order = pk.iter().map(|s| s.to_string()).collect();
        assert!(
            build_page_query(&crate::dialect::PostgresDialect, &r, &[])
                .unwrap()
                .sql
                .contains("ORDER BY \"_t\".\"c\" ASC, \"_t\".\"a\" ASC")
        );
    }

    #[test]
    fn user_sort_replaces_the_default_order_single_and_multi() {
        let mut r = req();
        r.default_order = vec!["id".into()];
        r.order = vec![("e-mail".into(), Dir::Desc)];
        let sql = build_page_query(&crate::dialect::PostgresDialect, &r, &[])
            .unwrap()
            .sql;
        assert!(sql.contains("ORDER BY \"_t\".\"e-mail\" DESC") && !sql.contains("\"id\" ASC"));
        r.order = vec![("e-mail".into(), Dir::Desc), ("id".into(), Dir::Asc)];
        assert!(
            build_page_query(&crate::dialect::PostgresDialect, &r, &[])
                .unwrap()
                .sql
                .contains("ORDER BY \"_t\".\"e-mail\" DESC, \"_t\".\"id\" ASC")
        );
    }

    #[test]
    fn filter_is_wrapped_in_parentheses() {
        let mut r = req();
        r.filter = Some("  email is null or id > 5  ".into());
        let sql = build_page_query(&crate::dialect::PostgresDialect, &r, &[])
            .unwrap()
            .sql;
        assert!(
            sql.contains("\nWHERE (email is null or id > 5)\n")
                || sql.contains("\nWHERE (email is null or id > 5)")
        );
        r.filter = Some("   ".into());
        assert!(
            !build_page_query(&crate::dialect::PostgresDialect, &r, &[])
                .unwrap()
                .sql
                .contains("WHERE")
        );
    }

    #[test]
    fn identifiers_are_quoted_and_names_cannot_inject() {
        let mut r = req();
        r.table.name = "t\"; drop table x; --".into();
        r.columns = vec!["a\"b".into()];
        let sql = build_page_query(&crate::dialect::PostgresDialect, &r, &[])
            .unwrap()
            .sql;
        assert!(sql.contains("\"t\"\"; drop table x; --\"") && sql.contains("\"a\"\"b\"::text"));
    }

    #[test]
    fn hidden_columns_are_simply_not_listed() {
        // The caller drops hidden columns from `columns` (e.g. rowid); the builder never uses `*`.
        let sql = build_page_query(&crate::dialect::PostgresDialect, &req(), &[])
            .unwrap()
            .sql;
        assert!(!sql.contains('*') && !sql.contains("rowid"));
    }

    #[test]
    fn no_columns_is_an_error_and_count_honours_the_filter() {
        let mut r = req();
        r.columns.clear();
        assert!(build_page_query(&crate::dialect::PostgresDialect, &r, &[]).is_err());
        assert_eq!(
            build_count_query(&crate::dialect::PostgresDialect, &req().table, &None, &[])
                .unwrap()
                .sql,
            "SELECT count(*)::text FROM \"public\".\"users\" AS \"_t\""
        );
        assert!(
            build_count_query(
                &crate::dialect::PostgresDialect,
                &req().table,
                &Some("a = 1".into()),
                &[]
            )
            .unwrap()
            .sql
            .ends_with("WHERE (a = 1)")
        );
    }

    #[test]
    fn value_filters_come_before_limit_and_offset_in_the_parameters() {
        let mut r = req();
        r.value_filters = vec![crate::ValueFilter {
            column: "id".into(),
            type_name: "integer".into(),
            op: crate::ValueOp::Eq,
            values: vec!["7".into()],
        }];
        r.offset = 500;
        let q = build_page_query(&crate::dialect::PostgresDialect, &r, &[]).unwrap();
        assert!(
            q.sql
                .contains("\nWHERE \"_t\".\"id\" = $1::text::integer\n"),
            "{}",
            q.sql
        );
        assert!(
            q.sql
                .ends_with("LIMIT $2::text::bigint OFFSET $3::text::bigint"),
            "{}",
            q.sql
        );
        assert_eq!(
            q.params,
            ["7".to_owned(), r.limit.to_string(), "500".to_owned()]
        );
    }
    #[test]
    fn mysql_page_query_quotes_with_backticks_and_aliases_the_table() {
        let d = crate::dialect_for(crate::EngineKind::MySql);
        let q = build_page_query(d, &req(), &[]).unwrap();
        assert_eq!(
            q.sql,
            "SELECT CAST(`id` AS CHAR) AS `id`, CAST(`e-mail` AS CHAR) AS `e-mail`\n\
             FROM `public`.`users` AS `_t`\n\
             LIMIT $1 OFFSET $2"
        );
    }

    #[test]
    fn mysql_order_count_and_export_use_backticks_too() {
        let d = crate::dialect_for(crate::EngineKind::MariaDb);
        let mut r = req();
        r.order = vec![("id".into(), Dir::Desc)];
        let sql = build_page_query(d, &r, &[]).unwrap().sql;
        assert!(sql.contains("\nORDER BY `_t`.`id` DESC\n"), "{sql}");
        let c = build_count_query(d, &r.table, &None, &[]).unwrap().sql;
        assert_eq!(
            c,
            "SELECT CAST(count(*) AS CHAR) FROM `public`.`users` AS `_t`"
        );
        let e = build_export_query(d, &r.table, &r.columns, &r.order, &None, &[])
            .unwrap()
            .sql;
        assert!(
            e.starts_with("SELECT `id`, `e-mail`\nFROM `public`.`users` AS `_t`"),
            "{e}"
        );
    }

    #[test]
    fn a_name_with_a_quote_and_a_backtick_is_quoted_per_dialect() {
        let mut r = req();
        r.table.name = "a`b\"c".into();
        r.columns = vec!["x`y\"z".into()];
        let my = build_page_query(crate::dialect_for(crate::EngineKind::MySql), &r, &[])
            .unwrap()
            .sql;
        assert!(my.contains("`a``b\"c`") && my.contains("`x``y\"z`"), "{my}");
        let pg = build_page_query(&crate::dialect::PostgresDialect, &r, &[])
            .unwrap()
            .sql;
        assert!(
            pg.contains("\"a`b\"\"c\"") && pg.contains("\"x`y\"\"z\""),
            "{pg}"
        );
    }
}
