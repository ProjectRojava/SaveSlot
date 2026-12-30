//! Keyset ("seek") paging (ADR-035): a page is the rows after (or before) the previous page's
//! boundary row in a total order, so any depth costs what the first page costs on an index.
//!
//! The order is the user's sort with the primary key appended as a tiebreaker. Boundary values
//! travel as text (ADR-003) and are cast to the column's type in SQL; the comparison is on the real
//! column, so ordering and collation are the server's. NULL placement follows each engine's default
//! ([`Dialect::nulls_first_when_ascending`]) instead of adding `NULLS FIRST/LAST`, which would stop
//! a plain index from serving the `ORDER BY`. DuckDB's default is not the same from both ends, so
//! there the clause is written ([`Dialect::order_nulls`]).

use crate::dialect::{Affinity, Dialect};
use crate::engine::EngineKind;
use crate::error::CoreError;
use crate::filter::conditions;
use crate::model::Cell;
use crate::page::{Dir, PageQuery, PageRequest, TableColumn, primary_key, select_list};

/// One column of the paging order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyColumn {
    pub name: String,
    /// The column's type, used to cast the boundary text back (`format_type` spelling).
    pub type_name: String,
    pub dir: Dir,
    pub nullable: bool,
}

/// A boundary row's key values in key order, as text; `None` is NULL.
pub type KeyValues = Vec<Option<String>>;

/// Where a keyset page starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seek {
    /// The rows after this boundary, in order.
    After(KeyValues),
    /// The rows before this boundary: fetched in reverse order, the caller reverses them.
    Before(KeyValues),
    /// The last rows: fetched in reverse order, the caller reverses them.
    End,
}

impl Seek {
    /// Whether the rows come back in reverse order.
    pub fn is_reversed(&self) -> bool {
        !matches!(self, Seek::After(_))
    }
}

/// The total order for keyset paging: `order` (the user's sort) followed by the primary-key columns
/// it does not already contain. `None` when keyset paging does not apply: no row identity, a sort
/// column that is not in `meta`, or (SQLite) a key whose values could be blobs, which travel as
/// `\x…` text that SQLite cannot compare back to a blob.
pub fn key_order(
    dialect: &dyn Dialect,
    order: &[(String, Dir)],
    meta: &[TableColumn],
) -> Option<Vec<KeyColumn>> {
    let pk = primary_key(meta);
    if pk.is_empty() {
        return None;
    }
    let column = |c: &TableColumn, dir| KeyColumn {
        name: c.name.clone(),
        type_name: c.type_name.clone(),
        dir,
        nullable: !c.not_null,
    };
    let mut keys = Vec::with_capacity(order.len() + pk.len());
    for (name, dir) in order {
        if keys.iter().any(|k: &KeyColumn| &k.name == name) {
            continue;
        }
        keys.push(column(meta.iter().find(|c| &c.name == name)?, *dir));
    }
    for c in pk {
        if !keys.iter().any(|k| k.name == c.name) {
            keys.push(column(c, Dir::Asc));
        }
    }
    if dialect.engine() == EngineKind::Sqlite
        && keys
            .iter()
            .any(|k| Affinity::of(&k.type_name) == Affinity::Blob)
    {
        return None;
    }
    Some(keys)
}

/// `keys` as a sort, for the OFFSET query that lands a far jump in the same order.
pub fn key_sort(keys: &[KeyColumn]) -> Vec<(String, Dir)> {
    keys.iter().map(|k| (k.name.clone(), k.dir)).collect()
}

/// The key values of `row`, a row of a page whose columns are `columns`. `None` when a key column
/// is missing from the page.
pub fn key_values(keys: &[KeyColumn], columns: &[String], row: &[Cell]) -> Option<KeyValues> {
    keys.iter()
        .map(|k| {
            let i = columns.iter().position(|c| c == &k.name)?;
            Some(row.get(i)?.as_str().map(str::to_owned))
        })
        .collect()
}

/// The page query for `seek`: `req`'s columns and filter, `keys` as the order (reversed for
/// [`Seek::Before`] and [`Seek::End`]), `req.limit` rows. `req.order`, `req.default_order` and
/// `req.offset` are not used.
pub fn build_keyset_query(
    dialect: &dyn Dialect,
    req: &PageRequest,
    keys: &[KeyColumn],
    seek: &Seek,
    meta: &[TableColumn],
) -> Result<PageQuery, CoreError> {
    if keys.is_empty() {
        return Err(CoreError::Invalid("keyset paging needs a key".into()));
    }
    let reversed = seek.is_reversed();
    let dir = |k: &KeyColumn| match (k.dir, reversed) {
        (Dir::Asc, false) | (Dir::Desc, true) => Dir::Asc,
        _ => Dir::Desc,
    };
    let mut params = Vec::new();
    let mut conditions = conditions(dialect, &req.filter, &req.value_filters, &mut params)?;
    if let Seek::After(bound) | Seek::Before(bound) = seek {
        if bound.len() != keys.len() {
            return Err(CoreError::Invalid(format!(
                "a boundary of {} values for a key of {} columns",
                bound.len(),
                keys.len()
            )));
        }
        conditions.push(predicate(dialect, keys, bound, &dir, &mut params)?);
    }
    let order: Result<Vec<String>, CoreError> = keys
        .iter()
        .map(|k| {
            Ok(format!(
                "{}.{} {}{}",
                dialect.row_alias(),
                dialect.quote_ident(&k.name)?,
                if dir(k) == Dir::Asc { "ASC" } else { "DESC" },
                dialect.order_nulls(dir(k)),
            ))
        })
        .collect();
    params.push(req.limit.to_string());
    let sql = format!(
        "SELECT {}\nFROM {}.{} AS {}{}\nORDER BY {}\nLIMIT {}",
        select_list(dialect, &req.columns, &req.computed, meta)?,
        dialect.quote_ident(&req.table.schema)?,
        dialect.quote_ident(&req.table.name)?,
        dialect.row_alias(),
        if conditions.is_empty() {
            String::new()
        } else {
            format!("\nWHERE {}", conditions.join("\n  AND "))
        },
        order?.join(", "),
        dialect.typed_param(params.len(), "bigint"),
    );
    Ok(PageQuery { sql, params })
}

/// "Comes after `bound` in the (effective) order". `FALSE` when nothing can (every key a NULL that
/// sorts last), so the page is empty and the caller has reached the end.
fn predicate(
    dialect: &dyn Dialect,
    keys: &[KeyColumn],
    bound: &[Option<String>],
    dir: &dyn Fn(&KeyColumn) -> Dir,
    params: &mut Vec<String>,
) -> Result<String, CoreError> {
    let cols: Vec<String> = keys
        .iter()
        .map(|k| {
            dialect
                .quote_ident(&k.name)
                .map(|q| format!("{}.{q}", dialect.row_alias()))
        })
        .collect::<Result<_, _>>()?;
    let first_dir = dir(&keys[0]);
    let simple = keys.iter().all(|k| !k.nullable && dir(k) == first_dir)
        && bound.iter().all(Option::is_some)
        && (keys.len() == 1 || dialect.row_comparison_seeks());
    // One parameter per non-NULL boundary value, numbered in order of first use.
    let placeholders: Vec<Option<String>> = keys
        .iter()
        .zip(bound)
        .map(|(k, v)| {
            v.as_ref().map(|v| {
                params.push(v.clone());
                dialect.typed_param(params.len(), &k.type_name)
            })
        })
        .collect();
    let op = |d: Dir| if d == Dir::Asc { ">" } else { "<" };
    if simple {
        let values: Vec<&str> = placeholders.iter().flatten().map(String::as_str).collect();
        return Ok(if cols.len() == 1 {
            format!("{} {} {}", cols[0], op(first_dir), values[0])
        } else {
            // Row comparison: one index range scan where `row_comparison_seeks`.
            format!(
                "({}) {} ({})",
                cols.join(", "),
                op(first_dir),
                values.join(", ")
            )
        });
    }
    let nulls_first = |d: Dir| (d == Dir::Asc) == dialect.nulls_first_when_ascending();
    let mut terms = Vec::new();
    for i in 0..keys.len() {
        let d = dir(&keys[i]);
        let after = match &placeholders[i] {
            // After a NULL come the non-NULL values if NULLs sort first, else nothing.
            None if nulls_first(d) => Some(format!("{} IS NOT NULL", cols[i])),
            None => None,
            Some(p) if keys[i].nullable && !nulls_first(d) => {
                Some(format!("({c} {} {p} OR {c} IS NULL)", op(d), c = cols[i]))
            }
            Some(p) => Some(format!("{} {} {p}", cols[i], op(d))),
        };
        let Some(after) = after else { continue };
        let mut parts: Vec<String> = (0..i)
            .map(|j| match &placeholders[j] {
                None => format!("{} IS NULL", cols[j]),
                Some(p) => format!("{} = {p}", cols[j]),
            })
            .collect();
        parts.push(after);
        terms.push(parts.join(" AND "));
    }
    Ok(match terms.as_slice() {
        [] => "FALSE".to_owned(),
        [only] => format!("({only})"),
        _ => format!("(({}))", terms.join(")\n    OR (")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialect_for;
    use crate::schema::{RelationKind, RelationRef};

    fn col(name: &str, ty: &str, pk: Option<u32>, not_null: bool) -> TableColumn {
        TableColumn {
            name: name.into(),
            type_name: ty.into(),
            type_oid: 0,
            hidden: false,
            pk_position: pk,
            not_null,
        }
    }

    fn orders() -> Vec<TableColumn> {
        vec![
            col("id", "bigint", Some(1), true),
            col("customer", "text", None, false),
            col("placed", "timestamp with time zone", None, true),
        ]
    }

    fn req(columns: &[&str], filter: Option<&str>) -> PageRequest {
        PageRequest {
            computed: Vec::new(),
            table: RelationRef {
                database: "db".into(),
                schema: "public".into(),
                name: "orders".into(),
                kind: RelationKind::Table,
            },
            columns: columns.iter().map(|c| (*c).to_owned()).collect(),
            order: vec![],
            default_order: vec![],
            filter: filter.map(str::to_owned),
            value_filters: vec![],
            limit: 500,
            offset: 0,
        }
    }

    fn v(s: &str) -> Option<String> {
        Some(s.to_owned())
    }

    #[test]
    fn the_primary_key_is_appended_as_a_tiebreaker() {
        let d = dialect_for(EngineKind::Postgres);
        let keys = key_order(d, &[("customer".into(), Dir::Desc)], &orders()).unwrap();
        assert_eq!(
            keys.iter()
                .map(|k| (k.name.as_str(), k.dir, k.nullable))
                .collect::<Vec<_>>(),
            [("customer", Dir::Desc, true), ("id", Dir::Asc, false)]
        );
        let keys = key_order(d, &[("id".into(), Dir::Desc)], &orders()).unwrap();
        assert_eq!(keys.len(), 1, "the key is not repeated");
        assert_eq!(key_sort(&keys), [("id".to_owned(), Dir::Desc)]);
    }

    #[test]
    fn keyset_does_not_apply_without_an_identity_or_to_sqlite_blob_keys() {
        let cols = vec![col("a", "text", None, false)];
        assert!(key_order(dialect_for(EngineKind::Postgres), &[], &cols).is_none());
        let blob = vec![col("k", "BLOB", Some(1), true)];
        assert!(key_order(dialect_for(EngineKind::Sqlite), &[], &blob).is_none());
        let bytea = vec![col("k", "bytea", Some(1), true)];
        assert!(key_order(dialect_for(EngineKind::Postgres), &[], &bytea).is_some());
        let unknown_sort = [("gone".to_owned(), Dir::Asc)];
        assert!(key_order(dialect_for(EngineKind::Postgres), &unknown_sort, &orders()).is_none());
    }

    #[test]
    fn duckdb_pages_state_where_nulls_go_in_both_directions() {
        let d = dialect_for(EngineKind::DuckDb);
        let keys = key_order(d, &[("customer".into(), Dir::Desc)], &orders()).unwrap();
        let sql = |seek: Seek| {
            let r = req(&["id"], None);
            build_keyset_query(d, &r, &keys, &seek, &orders())
                .unwrap()
                .sql
        };
        let forwards = sql(Seek::After(vec![None, v("7")]));
        assert!(
            forwards.contains(
                "ORDER BY \"_t\".\"customer\" DESC NULLS FIRST, \"_t\".\"id\" ASC NULLS LAST"
            ),
            "{forwards}"
        );
        // After a NULL that sorts first come the other values.
        assert!(
            forwards.contains("\"_t\".\"customer\" IS NOT NULL"),
            "{forwards}"
        );
        let backwards = sql(Seek::End);
        assert!(
            backwards.contains(
                "ORDER BY \"_t\".\"customer\" ASC NULLS LAST, \"_t\".\"id\" DESC NULLS FIRST"
            ),
            "{backwards}"
        );
        let page = PageRequest {
            order: vec![("customer".into(), Dir::Desc)],
            ..req(&["id"], None)
        };
        let page = crate::page::build_page_query(d, &page, &orders())
            .unwrap()
            .sql;
        assert!(page.contains("\"customer\" DESC NULLS FIRST\n"), "{page}");
    }

    #[test]
    fn a_single_key_seeks_with_one_comparison() {
        let d = dialect_for(EngineKind::Postgres);
        let keys = key_order(d, &[], &orders()).unwrap();
        let q = build_keyset_query(
            d,
            &req(&["id", "customer"], None),
            &keys,
            &Seek::After(vec![v("42")]),
            &[],
        )
        .unwrap();
        assert_eq!(
            q.sql,
            "SELECT \"id\"::text AS \"id\", \"customer\"::text AS \"customer\"\n\
             FROM \"public\".\"orders\" AS \"_t\"\n\
             WHERE \"_t\".\"id\" > $1::text::bigint\n\
             ORDER BY \"_t\".\"id\" ASC\n\
             LIMIT $2::text::bigint"
        );
        assert_eq!(q.params, ["42", "500"]);
    }

    #[test]
    fn a_composite_key_uses_a_row_comparison_after_the_filter() {
        let d = dialect_for(EngineKind::Cockroach);
        let meta = vec![
            col("region", "text", Some(1), true),
            col("id", "bigint", Some(2), true),
        ];
        let keys = key_order(d, &[], &meta).unwrap();
        let q = build_keyset_query(
            d,
            &req(&["region", "id"], Some("id > 10")),
            &keys,
            &Seek::After(vec![v("eu"), v("7")]),
            &[],
        )
        .unwrap();
        assert!(
            q.sql.contains(
                "WHERE (id > 10)\n  AND (\"_t\".\"region\", \"_t\".\"id\") > ($1::text::text, $2::text::bigint)\n\
                 ORDER BY \"_t\".\"region\" ASC, \"_t\".\"id\" ASC"
            ),
            "{}",
            q.sql
        );
    }

    #[test]
    fn backward_and_end_reverse_the_order() {
        let d = dialect_for(EngineKind::Postgres);
        let keys = key_order(d, &[("placed".into(), Dir::Desc)], &orders()).unwrap();
        let r = req(&["id", "placed"], None);
        let before = build_keyset_query(
            d,
            &r,
            &keys,
            &Seek::Before(vec![v("2026-01-01 00:00:00+00"), v("9")]),
            &[],
        )
        .unwrap();
        // Mixed directions: the expanded form, with each direction reversed.
        assert!(
            before.sql.contains(
                "WHERE ((\"_t\".\"placed\" > $1::text::timestamp with time zone)\n    \
                 OR (\"_t\".\"placed\" = $1::text::timestamp with time zone AND \"_t\".\"id\" < $2::text::bigint))"
            ),
            "{}",
            before.sql
        );
        assert!(
            before
                .sql
                .contains("ORDER BY \"_t\".\"placed\" ASC, \"_t\".\"id\" DESC")
        );
        let end = build_keyset_query(d, &r, &keys, &Seek::End, &[]).unwrap();
        assert!(!end.sql.contains("WHERE"));
        assert!(end.sql.contains(
            "ORDER BY \"_t\".\"placed\" ASC, \"_t\".\"id\" DESC\nLIMIT $1::text::bigint"
        ));
        assert_eq!(end.params, ["500"]);
    }

    #[test]
    fn nullable_keys_branch_on_where_each_engine_puts_nulls() {
        let order = [("customer".to_owned(), Dir::Asc)];
        let r = req(&["id", "customer"], None);
        // PostgreSQL sorts NULLs last when ascending: after "bob" come bigger names, then NULLs.
        let pg = dialect_for(EngineKind::Postgres);
        let keys = key_order(pg, &order, &orders()).unwrap();
        let q =
            build_keyset_query(pg, &r, &keys, &Seek::After(vec![v("bob"), v("3")]), &[]).unwrap();
        assert!(q.sql.contains(
            "WHERE (((\"_t\".\"customer\" > $1::text::text OR \"_t\".\"customer\" IS NULL))\n    \
             OR (\"_t\".\"customer\" = $1::text::text AND \"_t\".\"id\" > $2::text::bigint))"
        ), "{}", q.sql);
        // CockroachDB sorts them first: NULLs are behind "bob" already.
        let crdb = dialect_for(EngineKind::Cockroach);
        let q =
            build_keyset_query(crdb, &r, &keys, &Seek::After(vec![v("bob"), v("3")]), &[]).unwrap();
        assert!(
            q.sql.contains(
                "WHERE ((\"_t\".\"customer\" > $1::text::text)\n    \
             OR (\"_t\".\"customer\" = $1::text::text AND \"_t\".\"id\" > $2::text::bigint))"
            ),
            "{}",
            q.sql
        );
        // A NULL boundary: on CockroachDB every non-NULL name follows it; on PostgreSQL only the
        // NULL rows with a bigger id do.
        let q = build_keyset_query(crdb, &r, &keys, &Seek::After(vec![None, v("3")]), &[]).unwrap();
        assert!(
            q.sql.contains("\"_t\".\"customer\" IS NOT NULL"),
            "{}",
            q.sql
        );
        assert_eq!(q.params, ["3", "500"]);
        let q = build_keyset_query(pg, &r, &keys, &Seek::After(vec![None, v("3")]), &[]).unwrap();
        assert!(
            q.sql.contains(
                "WHERE (\"_t\".\"customer\" IS NULL AND \"_t\".\"id\" > $1::text::bigint)"
            ),
            "{}",
            q.sql
        );
    }

    #[test]
    fn sqlite_binds_plain_parameters() {
        let d = dialect_for(EngineKind::Sqlite);
        let meta = vec![col("id", "INTEGER", Some(1), true)];
        let keys = key_order(d, &[], &meta).unwrap();
        let q = build_keyset_query(
            d,
            &req(&["id"], None),
            &keys,
            &Seek::After(vec![v("5")]),
            &[],
        )
        .unwrap();
        assert!(
            q.sql
                .contains("WHERE \"_t\".\"id\" > $1\nORDER BY \"_t\".\"id\" ASC\nLIMIT $2"),
            "{}",
            q.sql
        );
    }

    #[test]
    fn a_boundary_of_the_wrong_length_is_refused() {
        let d = dialect_for(EngineKind::Postgres);
        let keys = key_order(d, &[], &orders()).unwrap();
        assert!(
            build_keyset_query(d, &req(&["id"], None), &keys, &Seek::After(vec![]), &[]).is_err()
        );
    }

    #[test]
    fn key_values_come_from_the_page_columns() {
        let d = dialect_for(EngineKind::Postgres);
        let keys = key_order(d, &[("customer".into(), Dir::Asc)], &orders()).unwrap();
        let columns = vec!["customer".to_owned(), "id".to_owned()];
        let row = vec![Cell::Null, Cell::text("8")];
        assert_eq!(key_values(&keys, &columns, &row), Some(vec![None, v("8")]));
        assert_eq!(key_values(&keys, &columns[..1], &row), None);
    }
    #[test]
    fn mysql_keyset_queries_use_backticks_and_row_comparison() {
        let d = dialect_for(EngineKind::MySql);
        let keys = key_order(d, &[], &orders()).unwrap();
        let q = build_keyset_query(
            d,
            &req(&["id"], None),
            &keys,
            &Seek::After(vec![v("42")]),
            &[],
        )
        .unwrap();
        assert_eq!(
            q.sql,
            "SELECT CAST(`id` AS CHAR) AS `id`\nFROM `public`.`orders` AS `_t`\n\
             WHERE `_t`.`id` > $1\nORDER BY `_t`.`id` ASC\nLIMIT $2"
        );
    }

    #[test]
    fn mysql_seeks_a_composite_key_with_the_expanded_comparison() {
        // MySQL scans an index from its start for `(a, b) > (?, ?)`; the expanded form is a range.
        let d = dialect_for(EngineKind::MySql);
        let meta = vec![
            col("region", "varchar(20)", Some(1), true),
            col("id", "bigint", Some(2), true),
        ];
        let keys = key_order(d, &[], &meta).unwrap();
        let q = build_keyset_query(
            d,
            &req(&["region", "id"], None),
            &keys,
            &Seek::After(vec![v("eu"), v("7")]),
            &[],
        )
        .unwrap();
        assert!(
            q.sql.contains(
                "WHERE ((`_t`.`region` > $1)\n    OR (`_t`.`region` = $1 AND `_t`.`id` > $2))"
            ),
            "{}",
            q.sql
        );
    }
}
