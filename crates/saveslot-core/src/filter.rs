//! Filter by value (Phase 12d, ADR-037): structured conditions built from a cell, ANDed with the
//! user's free-text filter in every statement built from a grid's filter (page, keyset, count,
//! export). Values are always bound parameters, never spliced into the SQL.

use std::cmp::Ordering;

use crate::EngineKind;
use crate::dialect::Dialect;
use crate::error::CoreError;
use crate::value::{TypeCategory, compare_cells};

/// The comparison of a [`ValueFilter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ValueOp {
    Eq,
    NotEq,
    Lt,
    Gt,
    /// `>=`: a range's lower end (quick filter), inclusive.
    AtLeast,
    /// `<=`: a range's upper end (quick filter), inclusive.
    AtMost,
    IsNull,
    IsNotNull,
    /// The value's text starts with the given text (`LIKE 'v%'`, wildcards in `v` escaped).
    StartsWith,
    /// One of the given values.
    In,
    /// The value's text contains the given text, ignoring case (quick filter): `lower(text) LIKE
    /// lower('%v%')`, wildcards in `v` escaped.
    Contains,
}

/// One condition on one column, e.g. `"status" = 'paid'` from a cell's context menu.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ValueFilter {
    pub column: String,
    /// The column's type (`format_type` spelling), to cast the bound text back.
    pub type_name: String,
    pub op: ValueOp,
    /// The cell texts compared with (none for `IsNull`/`IsNotNull`, one or more for `In`).
    pub values: Vec<String>,
}

impl ValueFilter {
    /// Whether `cell`, of a column of `category` on `engine`, passes when the filter is evaluated
    /// locally (query results): the same meaning as the SQL, with typed comparison
    /// ([`compare_cells`]). NULL passes only `IsNull`, as in SQL.
    pub fn matches(&self, engine: EngineKind, category: TypeCategory, cell: Option<&str>) -> bool {
        let Some(text) = cell else {
            return self.op == ValueOp::IsNull;
        };
        let cmp = |v: &String| compare_cells(engine, category, Some(text), Some(v));
        let first = self.values.first();
        match self.op {
            ValueOp::IsNull => false,
            ValueOp::IsNotNull => true,
            ValueOp::Eq => first.is_some_and(|v| cmp(v) == Ordering::Equal),
            ValueOp::NotEq => first.is_some_and(|v| cmp(v) != Ordering::Equal),
            ValueOp::Lt => first.is_some_and(|v| cmp(v) == Ordering::Less),
            ValueOp::Gt => first.is_some_and(|v| cmp(v) == Ordering::Greater),
            ValueOp::AtLeast => first.is_some_and(|v| cmp(v) != Ordering::Less),
            ValueOp::AtMost => first.is_some_and(|v| cmp(v) != Ordering::Greater),
            ValueOp::Contains => {
                first.is_some_and(|v| text.to_lowercase().contains(v.to_lowercase().as_str()))
            }
            ValueOp::StartsWith => first.is_some_and(|v| text.starts_with(v.as_str())),
            ValueOp::In => self.values.iter().any(|v| cmp(v) == Ordering::Equal),
        }
    }

    /// A short label for the filter chip, e.g. `status = paid`.
    pub fn label(&self) -> String {
        let v = self.values.first().map_or("", String::as_str);
        match self.op {
            ValueOp::Eq => format!("{} = {v}", self.column),
            ValueOp::NotEq => format!("{} ≠ {v}", self.column),
            ValueOp::Lt => format!("{} < {v}", self.column),
            ValueOp::Gt => format!("{} > {v}", self.column),
            ValueOp::AtLeast => format!("{} ≥ {v}", self.column),
            ValueOp::AtMost => format!("{} ≤ {v}", self.column),
            ValueOp::Contains => format!("{} contains {v}", self.column),
            ValueOp::IsNull => format!("{} is NULL", self.column),
            ValueOp::IsNotNull => format!("{} is not NULL", self.column),
            ValueOp::StartsWith => format!("{} starts with {v}", self.column),
            ValueOp::In => format!("{} in ({})", self.column, self.values.join(", ")),
        }
    }
}

/// Types without a usable `=`/`<` on the server (`json`, `xml`, geometric types), or whose `=` is
/// not value equality (PostGIS `geometry =` compares bounding boxes). These compare the column's
/// text with the cell's text, which is exact for a value taken from that cell.
fn compares_as_text(type_name: &str) -> bool {
    let base = type_name
        .split(['(', '['])
        .next()
        .unwrap_or(type_name)
        .trim()
        .to_ascii_lowercase();
    matches!(
        base.as_str(),
        "json"
            | "xml"
            | "point"
            | "line"
            | "lseg"
            | "box"
            | "path"
            | "polygon"
            | "circle"
            | "geometry"
            | "geography"
    )
}

/// `filter` (wrapped in parentheses) and every value filter, as conditions to AND, numbering their
/// parameters after those already in `params`.
pub(crate) fn conditions(
    d: &dyn Dialect,
    filter: &Option<String>,
    values: &[ValueFilter],
    params: &mut Vec<String>,
) -> Result<Vec<String>, CoreError> {
    let mut out: Vec<String> = crate::page::filter_condition(filter).into_iter().collect();
    for f in values {
        out.push(condition(d, f, params)?);
    }
    Ok(out)
}

/// `\nWHERE a\n  AND b`, or nothing.
pub(crate) fn where_sql(conditions: &[String]) -> String {
    if conditions.is_empty() {
        String::new()
    } else {
        format!("\nWHERE {}", conditions.join("\n  AND "))
    }
}

fn condition(
    d: &dyn Dialect,
    f: &ValueFilter,
    params: &mut Vec<String>,
) -> Result<String, CoreError> {
    let col = format!("{}.{}", d.row_alias(), d.quote_ident(&f.column)?);
    let as_text = compares_as_text(&f.type_name);
    let mut bind = |v: &str| {
        params.push(v.to_owned());
        if as_text {
            d.text_param(params.len())
        } else {
            d.typed_param(params.len(), &f.type_name)
        }
    };
    let lhs = if as_text {
        d.text_expr(&col)
    } else {
        col.clone()
    };
    let first = || {
        f.values
            .first()
            .map(String::as_str)
            .ok_or_else(|| CoreError::Invalid(format!("filter on {} has no value", f.column)))
    };
    Ok(match f.op {
        ValueOp::IsNull => format!("{col} IS NULL"),
        ValueOp::IsNotNull => format!("{col} IS NOT NULL"),
        ValueOp::Eq => format!("{lhs} = {}", bind(first()?)),
        ValueOp::NotEq => format!("{lhs} <> {}", bind(first()?)),
        ValueOp::Lt => format!("{lhs} < {}", bind(first()?)),
        ValueOp::Gt => format!("{lhs} > {}", bind(first()?)),
        ValueOp::AtLeast => format!("{lhs} >= {}", bind(first()?)),
        ValueOp::AtMost => format!("{lhs} <= {}", bind(first()?)),
        ValueOp::Contains => {
            let pattern = format!("%{}%", escape_like(first()?));
            params.push(pattern);
            // Both sides lowered rather than ILIKE, which SQLite lacks. SQLite's lower() folds
            // ASCII only, so there non-ASCII letters match case-sensitively.
            format!(
                "lower({}) LIKE lower({}){}",
                d.text_expr(&col),
                d.text_param(params.len()),
                d.like_escape()
            )
        }
        ValueOp::StartsWith => {
            let pattern = format!("{}%", escape_like(first()?));
            params.push(pattern);
            // ESCAPE spelled out: SQLite has no default escape character.
            format!(
                "{} LIKE {}{}",
                d.text_expr(&col),
                d.text_param(params.len()),
                d.like_escape()
            )
        }
        ValueOp::In => {
            if f.values.is_empty() {
                return Err(CoreError::Invalid(format!(
                    "filter on {} has no values",
                    f.column
                )));
            }
            let list: Vec<String> = f.values.iter().map(|v| bind(v)).collect();
            format!("{lhs} IN ({})", list.join(", "))
        }
    })
}

/// A filter (free text, as the user could type it) for rows where any of `columns` contains
/// `term`, ignoring case: what "search server-side" puts in the filter bar. The term is a quoted
/// literal with LIKE wildcards escaped.
pub fn search_filter(d: &dyn Dialect, columns: &[&str], term: &str) -> Result<String, CoreError> {
    if columns.is_empty() || term.is_empty() {
        return Err(CoreError::Invalid("nothing to search".into()));
    }
    let pattern = d.literal(&format!("%{}%", escape_like(term)));
    let conds = columns
        .iter()
        .map(|c| {
            Ok(format!(
                "lower({}) LIKE lower({pattern}){}",
                d.text_expr(&d.quote_ident(c)?),
                d.like_escape()
            ))
        })
        .collect::<Result<Vec<_>, CoreError>>()?;
    Ok(conds.join(" OR "))
}

fn escape_like(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for c in v.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EngineKind, dialect_for};

    fn vf(column: &str, ty: &str, op: ValueOp, values: &[&str]) -> ValueFilter {
        ValueFilter {
            column: column.into(),
            type_name: ty.into(),
            op,
            values: values.iter().map(|v| (*v).to_owned()).collect(),
        }
    }

    fn render(
        engine: EngineKind,
        filter: Option<&str>,
        values: &[ValueFilter],
    ) -> (String, Vec<String>) {
        let mut params = vec!["already".to_owned()];
        let c = conditions(
            dialect_for(engine),
            &filter.map(str::to_owned),
            values,
            &mut params,
        )
        .unwrap();
        (where_sql(&c), params)
    }

    #[test]
    fn search_filters_quote_the_term_and_escape_wildcards() {
        let pg = search_filter(
            dialect_for(EngineKind::Postgres),
            &["name", "Note"],
            "50%_o'k",
        )
        .unwrap();
        // The pattern's backslashes are LIKE escapes, doubled inside the E'' literal.
        let lit = r"E'%50\\%\\_o''k%'";
        assert_eq!(
            pg,
            format!(
                r#"lower("name"::text) LIKE lower({lit}) ESCAPE '\' OR lower("Note"::text) LIKE lower({lit}) ESCAPE '\'"#
            )
        );
        assert!(search_filter(dialect_for(EngineKind::Sqlite), &["a"], "x").is_ok());
        assert!(search_filter(dialect_for(EngineKind::Postgres), &[], "x").is_err());
        assert!(search_filter(dialect_for(EngineKind::Postgres), &["a"], "").is_err());
    }

    #[test]
    fn value_filters_are_parameterised_and_and_with_the_text_filter() {
        let (sql, params) = render(
            EngineKind::Postgres,
            Some("id > 5"),
            &[
                vf("status", "text", ValueOp::Eq, &["it's"]),
                vf("total", "numeric(10,2)", ValueOp::Gt, &["9.50"]),
                vf("note", "text", ValueOp::IsNull, &[]),
            ],
        );
        assert_eq!(
            sql,
            "\nWHERE (id > 5)\n  AND \"_t\".\"status\" = $2::text::text\n  \
             AND \"_t\".\"total\" > $3::text::numeric(10,2)\n  AND \"_t\".\"note\" IS NULL"
        );
        assert_eq!(params, ["already", "it's", "9.50"]);
    }

    #[test]
    fn in_lists_and_starts_with_escape_nothing_into_the_sql() {
        let (sql, params) = render(
            EngineKind::Sqlite,
            None,
            &[
                vf("id", "INTEGER", ValueOp::In, &["1", "2"]),
                vf("name", "TEXT", ValueOp::StartsWith, &["50%_off\\"]),
            ],
        );
        // LIKE compares the text the grid shows (SQLite blobs as `\x…`).
        assert!(
            sql.starts_with("\nWHERE \"_t\".\"id\" IN ($2, $3)\n  AND CASE WHEN"),
            "{sql}"
        );
        assert!(sql.ends_with(" END LIKE $4 ESCAPE '\\'"), "{sql}");
        assert_eq!(params[3], "50\\%\\_off\\\\%");
    }

    #[test]
    fn types_without_value_equality_compare_as_text() {
        let (sql, _) = render(
            EngineKind::Postgres,
            None,
            &[
                vf("doc", "json", ValueOp::Eq, &["{}"]),
                vf("shape", "geometry(Point,4326)", ValueOp::NotEq, &["0101"]),
                vf("tags", "jsonb", ValueOp::Eq, &["[]"]),
            ],
        );
        assert!(sql.contains("\"_t\".\"doc\"::text = $2::text"), "{sql}");
        assert!(sql.contains("\"_t\".\"shape\"::text <> $3::text"), "{sql}");
        assert!(sql.contains("\"_t\".\"tags\" = $4::text::jsonb"), "{sql}");
    }

    #[test]
    fn a_filter_missing_its_value_is_refused() {
        let mut p = vec![];
        let d = dialect_for(EngineKind::Postgres);
        assert!(conditions(d, &None, &[vf("a", "int", ValueOp::Eq, &[])], &mut p).is_err());
        assert!(conditions(d, &None, &[vf("a", "int", ValueOp::In, &[])], &mut p).is_err());
    }

    #[test]
    fn local_matching_has_the_sql_meaning_with_typed_values() {
        use crate::value::Scalar;
        let pg = EngineKind::Postgres;
        let n = TypeCategory::Scalar(Scalar::Numeric);
        let eq = vf("t", "numeric", ValueOp::Eq, &["1.5"]);
        assert!(eq.matches(pg, n, Some("1.50")));
        assert!(!eq.matches(pg, n, None), "NULL never equals");
        assert!(!vf("t", "numeric", ValueOp::NotEq, &["1.5"]).matches(pg, n, None));
        assert!(vf("t", "numeric", ValueOp::Gt, &["9"]).matches(pg, n, Some("10")));
        assert!(vf("t", "numeric", ValueOp::In, &["2", "10.0"]).matches(pg, n, Some("10")));
        let t = TypeCategory::Scalar(Scalar::Text);
        assert!(vf("s", "text", ValueOp::StartsWith, &["50%"]).matches(pg, t, Some("50% off")));
        assert!(!vf("s", "text", ValueOp::StartsWith, &["50%"]).matches(pg, t, Some("500")));
        assert!(vf("s", "text", ValueOp::IsNull, &[]).matches(pg, t, None));
    }

    #[test]
    fn labels_read_like_the_condition() {
        assert_eq!(
            vf("a", "int", ValueOp::In, &["1", "2"]).label(),
            "a in (1, 2)"
        );
        assert_eq!(
            vf("a", "int", ValueOp::IsNotNull, &[]).label(),
            "a is not NULL"
        );
    }

    #[test]
    fn quick_filters_render_ranges_and_case_insensitive_contains() {
        let (sql, params) = render(
            EngineKind::Postgres,
            None,
            &[
                vf("total", "numeric", ValueOp::AtLeast, &["10"]),
                vf("total", "numeric", ValueOp::AtMost, &["20"]),
                vf("name", "text", ValueOp::Contains, &["A_b"]),
            ],
        );
        assert!(
            sql.contains("\"_t\".\"total\" >= $2::text::numeric"),
            "{sql}"
        );
        assert!(
            sql.contains("\"_t\".\"total\" <= $3::text::numeric"),
            "{sql}"
        );
        assert!(sql.ends_with("LIKE lower($4::text) ESCAPE '\\'"), "{sql}");
        assert_eq!(params[3], "%A\\_b%");
    }

    #[test]
    fn quick_filters_match_locally_with_typed_bounds() {
        use crate::value::Scalar;
        let e = EngineKind::Postgres;
        let n = TypeCategory::Scalar(Scalar::Numeric);
        let at_least = vf("x", "numeric", ValueOp::AtLeast, &["10"]);
        let at_most = vf("x", "numeric", ValueOp::AtMost, &["10"]);
        assert!(at_least.matches(e, n, Some("10.0")) && at_least.matches(e, n, Some("100")));
        assert!(!at_least.matches(e, n, Some("9")), "typed, not text order");
        assert!(at_most.matches(e, n, Some("9")) && !at_most.matches(e, n, Some("10.5")));
        assert!(!at_least.matches(e, n, None), "NULL is outside every range");
        let contains = vf("s", "text", ValueOp::Contains, &["ÄB"]);
        assert!(contains.matches(e, TypeCategory::Scalar(Scalar::Text), Some("xxäbyy")));
        assert!(!contains.matches(e, TypeCategory::Scalar(Scalar::Text), Some("a b")));
    }
    #[test]
    fn mysql_value_filters_use_backticks_and_default_like_escape() {
        let (sql, params) = render(
            EngineKind::MySql,
            Some("id > 5"),
            &[
                vf("status", "varchar(10)", ValueOp::In, &["a", "b"]),
                vf("name", "text", ValueOp::Contains, &["50%"]),
                vf("note", "text", ValueOp::IsNull, &[]),
            ],
        );
        assert_eq!(
            sql,
            "\nWHERE (id > 5)\n  AND `_t`.`status` IN ($2, $3)\n  \
             AND lower(CAST(`_t`.`name` AS CHAR)) LIKE lower(CAST($4 AS CHAR))\n  \
             AND `_t`.`note` IS NULL"
        );
        assert_eq!(params[3], "%50\\%%");
    }
}
