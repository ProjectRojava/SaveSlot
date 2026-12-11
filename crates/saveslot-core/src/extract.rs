//! "Copy as" (Phase 12i, ADR-043): selected cells turned into text by an [`Extractor`]: TSV, CSV,
//! Markdown, JSON and SQL (`INSERT`, `UPDATE` by row identity, a `WHERE` clause, an `IN (…)`
//! list). Phase 13's exports add extractors of their own. SQL extractors write values as literals
//! (`Dialect::literal`, so quotes and backslashes are escaped) and identifiers with `quote_ident`;
//! the text is for the clipboard and never executed by SaveSlot.

use thiserror::Error;

use crate::copy::{CopyValue, format_csv, format_json, format_tsv};
use crate::dialect::Dialect;
use crate::display::TypeClass;
use crate::sql::quote_ident;

/// One selected column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractColumn {
    pub name: String,
    pub class: TypeClass,
}

/// The row identity of the selected rows, for `UPDATE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractIdentity {
    pub columns: Vec<ExtractColumn>,
    /// Each selected row's key values, in `columns` order; `None` for a row without one yet (a
    /// new row).
    pub keys: Vec<Option<Vec<String>>>,
}

/// What an extractor works from: the selected columns and rows (NULL is `None`).
pub struct ExtractInput<'a> {
    pub columns: &'a [ExtractColumn],
    pub rows: &'a [Vec<CopyValue>],
    /// The quoted, qualified table (`"public"."orders"`), for `INSERT` and `UPDATE`.
    pub table: Option<&'a str>,
    pub identity: Option<&'a ExtractIdentity>,
    pub dialect: &'a dyn Dialect,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ExtractError {
    #[error("this needs a table; query results have none")]
    NoTable,
    #[error("the table has no primary key or unique key to identify rows by")]
    NoIdentity,
    #[error("row {0} is a new row and has no key yet")]
    NewRow(usize),
    #[error("select a single column")]
    SingleColumn,
    #[error("select at least one column that is not part of the row key")]
    NothingToSet,
    #[error("column name {0:?} cannot be quoted")]
    BadName(String),
}

pub trait Extractor: Sync {
    fn extract(&self, input: &ExtractInput) -> Result<String, ExtractError>;
}

/// The "Copy as" formats, in menu order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CopyAs {
    Tsv,
    TsvWithHeaders,
    Csv,
    Markdown,
    Json,
    SqlInsert,
    SqlUpdate,
    SqlWhere,
    SqlInList,
}

impl CopyAs {
    pub const ALL: [CopyAs; 9] = [
        CopyAs::Tsv,
        CopyAs::TsvWithHeaders,
        CopyAs::Csv,
        CopyAs::Markdown,
        CopyAs::Json,
        CopyAs::SqlInsert,
        CopyAs::SqlUpdate,
        CopyAs::SqlWhere,
        CopyAs::SqlInList,
    ];

    pub fn extractor(self) -> &'static dyn Extractor {
        match self {
            CopyAs::Tsv => &Tsv { headers: false },
            CopyAs::TsvWithHeaders => &Tsv { headers: true },
            CopyAs::Csv => &Csv,
            CopyAs::Markdown => &Markdown,
            CopyAs::Json => &Json,
            CopyAs::SqlInsert => &SqlInsert,
            CopyAs::SqlUpdate => &SqlUpdate,
            CopyAs::SqlWhere => &SqlWhere,
            CopyAs::SqlInList => &SqlInList,
        }
    }

    /// Whether the format needs a table (and so is not offered for query results).
    pub fn needs_table(self) -> bool {
        matches!(self, CopyAs::SqlInsert | CopyAs::SqlUpdate)
    }
}

fn names(input: &ExtractInput) -> Vec<String> {
    input.columns.iter().map(|c| c.name.clone()).collect()
}

fn ident(name: &str) -> Result<String, ExtractError> {
    quote_ident(name).map_err(|_| ExtractError::BadName(name.to_owned()))
}

/// A value as an SQL literal: numbers and booleans bare, everything else quoted by the dialect.
pub fn sql_literal(d: &dyn Dialect, class: TypeClass, value: Option<&str>) -> String {
    let Some(v) = value else {
        return "NULL".into();
    };
    match class {
        TypeClass::Number if is_plain_number(v) => v.to_owned(),
        TypeClass::Bool if matches!(v, "t" | "true") => "TRUE".into(),
        TypeClass::Bool if matches!(v, "f" | "false") => "FALSE".into(),
        _ => d.literal(v),
    }
}

/// `-12`, `3.5`, `1e+20`: a number SQL reads without quotes (`NaN`, `Infinity` need them).
fn is_plain_number(v: &str) -> bool {
    serde_json::from_str::<serde_json::Number>(v).is_ok()
}

/// `"col" = 1`, or `"col" IS NULL`.
fn equals(
    d: &dyn Dialect,
    col: &ExtractColumn,
    value: Option<&str>,
) -> Result<String, ExtractError> {
    let c = ident(&col.name)?;
    Ok(match value {
        None => format!("{c} IS NULL"),
        Some(_) => format!("{c} = {}", sql_literal(d, col.class, value)),
    })
}

struct Tsv {
    headers: bool,
}

impl Extractor for Tsv {
    fn extract(&self, x: &ExtractInput) -> Result<String, ExtractError> {
        let h = names(x);
        Ok(format_tsv(self.headers.then_some(h.as_slice()), x.rows))
    }
}

struct Csv;

impl Extractor for Csv {
    fn extract(&self, x: &ExtractInput) -> Result<String, ExtractError> {
        Ok(format_csv(Some(&names(x)), x.rows))
    }
}

struct Markdown;

/// Pipes escaped and line breaks as `<br>` so a value stays in its cell. NULL is empty, as in TSV.
fn md_cell(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace("\r\n", "<br>")
        .replace(['\n', '\r'], "<br>")
}

impl Extractor for Markdown {
    fn extract(&self, x: &ExtractInput) -> Result<String, ExtractError> {
        let line = |cells: Vec<String>| format!("| {} |", cells.join(" | "));
        let mut out = vec![
            line(x.columns.iter().map(|c| md_cell(&c.name)).collect()),
            line(
                x.columns
                    .iter()
                    .map(|c| {
                        if c.class.right_aligned() {
                            "---:"
                        } else {
                            "---"
                        }
                        .to_owned()
                    })
                    .collect(),
            ),
        ];
        for r in x.rows {
            out.push(line(
                r.iter()
                    .map(|v| md_cell(v.as_deref().unwrap_or("")))
                    .collect(),
            ));
        }
        Ok(out.join("\n"))
    }
}

struct Json;

impl Extractor for Json {
    fn extract(&self, x: &ExtractInput) -> Result<String, ExtractError> {
        let classes: Vec<TypeClass> = x.columns.iter().map(|c| c.class).collect();
        Ok(format_json(&names(x), &classes, x.rows))
    }
}

struct SqlInsert;

impl Extractor for SqlInsert {
    fn extract(&self, x: &ExtractInput) -> Result<String, ExtractError> {
        let table = x.table.ok_or(ExtractError::NoTable)?;
        let cols = x
            .columns
            .iter()
            .map(|c| ident(&c.name))
            .collect::<Result<Vec<_>, _>>()?;
        let rows: Vec<String> = x
            .rows
            .iter()
            .map(|r| {
                let vals: Vec<String> = x
                    .columns
                    .iter()
                    .zip(r)
                    .map(|(c, v)| sql_literal(x.dialect, c.class, v.as_deref()))
                    .collect();
                format!("  ({})", vals.join(", "))
            })
            .collect();
        Ok(format!(
            "INSERT INTO {table} ({}) VALUES\n{};",
            cols.join(", "),
            rows.join(",\n")
        ))
    }
}

struct SqlUpdate;

impl Extractor for SqlUpdate {
    fn extract(&self, x: &ExtractInput) -> Result<String, ExtractError> {
        let table = x.table.ok_or(ExtractError::NoTable)?;
        let id = x
            .identity
            .filter(|i| !i.columns.is_empty())
            .ok_or(ExtractError::NoIdentity)?;
        let set: Vec<usize> = (0..x.columns.len())
            .filter(|i| !id.columns.iter().any(|k| k.name == x.columns[*i].name))
            .collect();
        if set.is_empty() {
            return Err(ExtractError::NothingToSet);
        }
        let mut out = Vec::with_capacity(x.rows.len());
        for (n, row) in x.rows.iter().enumerate() {
            let key = id
                .keys
                .get(n)
                .cloned()
                .flatten()
                .ok_or(ExtractError::NewRow(n + 1))?;
            let assignments = set
                .iter()
                .map(|i| {
                    let c = &x.columns[*i];
                    let v = row.get(*i).cloned().flatten();
                    Ok(format!(
                        "{} = {}",
                        ident(&c.name)?,
                        sql_literal(x.dialect, c.class, v.as_deref())
                    ))
                })
                .collect::<Result<Vec<_>, ExtractError>>()?;
            let conds = id
                .columns
                .iter()
                .zip(&key)
                .map(|(c, v)| equals(x.dialect, c, Some(v)))
                .collect::<Result<Vec<_>, _>>()?;
            out.push(format!(
                "UPDATE {table} SET {} WHERE {};",
                assignments.join(", "),
                conds.join(" AND ")
            ));
        }
        Ok(out.join("\n"))
    }
}

struct SqlWhere;

impl Extractor for SqlWhere {
    fn extract(&self, x: &ExtractInput) -> Result<String, ExtractError> {
        let mut seen = std::collections::HashSet::new();
        let mut rows = Vec::new();
        for r in x.rows.iter().filter(|r| seen.insert(*r)) {
            let conds = x
                .columns
                .iter()
                .zip(r)
                .map(|(c, v)| equals(x.dialect, c, v.as_deref()))
                .collect::<Result<Vec<_>, _>>()?;
            rows.push(conds);
        }
        let several = rows.len() > 1;
        let rows: Vec<String> = rows
            .into_iter()
            .map(|c| {
                if several && c.len() > 1 {
                    format!("({})", c.join(" AND "))
                } else {
                    c.join(" AND ")
                }
            })
            .collect();
        Ok(format!("WHERE {}", rows.join("\n   OR ")))
    }
}

struct SqlInList;

impl Extractor for SqlInList {
    fn extract(&self, x: &ExtractInput) -> Result<String, ExtractError> {
        let [col] = x.columns else {
            return Err(ExtractError::SingleColumn);
        };
        let mut seen = std::collections::HashSet::new();
        // NULLs are left out: they never match `IN`.
        let items: Vec<String> = x
            .rows
            .iter()
            .filter_map(|r| r.first().cloned().flatten())
            .filter(|v| seen.insert(v.clone()))
            .map(|v| sql_literal(x.dialect, col.class, Some(&v)))
            .collect();
        Ok(format!("({})", items.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EngineKind, dialect_for};

    fn col(name: &str, class: TypeClass) -> ExtractColumn {
        ExtractColumn {
            name: name.into(),
            class,
        }
    }

    fn v(s: &str) -> CopyValue {
        Some(s.to_owned())
    }

    fn cols() -> Vec<ExtractColumn> {
        vec![
            col("id", TypeClass::Number),
            col("Name", TypeClass::Text),
            col("ok", TypeClass::Bool),
            col("price", TypeClass::Number),
        ]
    }

    fn rows() -> Vec<Vec<CopyValue>> {
        vec![
            vec![v("1"), v("it's | a\nb"), v("t"), v("NaN")],
            vec![v("2"), None, v("f"), v("-3.5")],
        ]
    }

    fn identity() -> ExtractIdentity {
        ExtractIdentity {
            columns: vec![col("id", TypeClass::Number)],
            keys: vec![Some(vec!["1".into()]), Some(vec!["2".into()])],
        }
    }

    fn run(
        f: CopyAs,
        table: Option<&str>,
        id: Option<&ExtractIdentity>,
    ) -> Result<String, ExtractError> {
        let (c, r) = (cols(), rows());
        f.extractor().extract(&ExtractInput {
            columns: &c,
            rows: &r,
            table,
            identity: id,
            dialect: dialect_for(EngineKind::Postgres),
        })
    }

    const T: Option<&str> = Some("\"public\".\"items\"");

    #[test]
    fn snapshots_of_every_format() {
        let id = identity();
        let snap = |f| run(f, T, Some(&id)).unwrap();
        assert_eq!(
            snap(CopyAs::Tsv),
            "1\t\"it's | a\nb\"\tt\tNaN\n2\t\tf\t-3.5"
        );
        assert_eq!(
            snap(CopyAs::TsvWithHeaders),
            "id\tName\tok\tprice\n1\t\"it's | a\nb\"\tt\tNaN\n2\t\tf\t-3.5"
        );
        assert_eq!(
            snap(CopyAs::Csv),
            "id,Name,ok,price\r\n1,\"it's | a\nb\",t,NaN\r\n2,,f,-3.5"
        );
        assert_eq!(
            snap(CopyAs::Markdown),
            "| id | Name | ok | price |\n| ---: | --- | --- | ---: |\n\
             | 1 | it's \\| a<br>b | t | NaN |\n| 2 |  | f | -3.5 |"
        );
        assert_eq!(
            snap(CopyAs::Json),
            "[\n  {\"id\": 1, \"Name\": \"it's | a\\nb\", \"ok\": true, \"price\": \"NaN\"},\n  \
             {\"id\": 2, \"Name\": null, \"ok\": false, \"price\": -3.5}\n]"
        );
        assert_eq!(
            snap(CopyAs::SqlInsert),
            "INSERT INTO \"public\".\"items\" (\"id\", \"Name\", \"ok\", \"price\") VALUES\n  \
             (1, 'it''s | a\nb', TRUE, 'NaN'),\n  (2, NULL, FALSE, -3.5);"
        );
        assert_eq!(
            snap(CopyAs::SqlUpdate),
            "UPDATE \"public\".\"items\" SET \"Name\" = 'it''s | a\nb', \"ok\" = TRUE, \"price\" = 'NaN' WHERE \"id\" = 1;\n\
             UPDATE \"public\".\"items\" SET \"Name\" = NULL, \"ok\" = FALSE, \"price\" = -3.5 WHERE \"id\" = 2;"
        );
        assert_eq!(
            snap(CopyAs::SqlWhere),
            "WHERE (\"id\" = 1 AND \"Name\" = 'it''s | a\nb' AND \"ok\" = TRUE AND \"price\" = 'NaN')\n   \
             OR (\"id\" = 2 AND \"Name\" IS NULL AND \"ok\" = FALSE AND \"price\" = -3.5)"
        );
    }

    #[test]
    fn in_lists_and_single_column_where() {
        let one = |values: Vec<CopyValue>, class, f: CopyAs| {
            let c = vec![col("x", class)];
            let r: Vec<Vec<CopyValue>> = values.into_iter().map(|v| vec![v]).collect();
            f.extractor().extract(&ExtractInput {
                columns: &c,
                rows: &r,
                table: None,
                identity: None,
                dialect: dialect_for(EngineKind::Postgres),
            })
        };
        assert_eq!(
            one(
                vec![v("a\\b"), None, v("o'k"), v("a\\b")],
                TypeClass::Text,
                CopyAs::SqlInList
            )
            .unwrap(),
            "(E'a\\\\b', 'o''k')"
        );
        assert_eq!(
            one(
                vec![v("3"), v("Infinity")],
                TypeClass::Number,
                CopyAs::SqlInList
            )
            .unwrap(),
            "(3, 'Infinity')"
        );
        assert_eq!(
            one(vec![v("3"), None], TypeClass::Number, CopyAs::SqlWhere).unwrap(),
            "WHERE \"x\" = 3\n   OR \"x\" IS NULL"
        );
        assert_eq!(
            run(CopyAs::SqlInList, T, None),
            Err(ExtractError::SingleColumn)
        );
    }

    #[test]
    fn sql_statements_say_what_they_need() {
        assert_eq!(
            run(CopyAs::SqlInsert, None, None),
            Err(ExtractError::NoTable)
        );
        assert_eq!(
            run(CopyAs::SqlUpdate, T, None),
            Err(ExtractError::NoIdentity)
        );
        let mut id = identity();
        id.keys[1] = None;
        assert_eq!(
            run(CopyAs::SqlUpdate, T, Some(&id)),
            Err(ExtractError::NewRow(2))
        );
        // Only key columns selected: nothing to set.
        let c = vec![col("id", TypeClass::Number)];
        let r = vec![vec![v("1")]];
        let only_key = SqlUpdate.extract(&ExtractInput {
            columns: &c,
            rows: &r,
            table: T,
            identity: Some(&identity()),
            dialect: dialect_for(EngineKind::Postgres),
        });
        assert_eq!(only_key, Err(ExtractError::NothingToSet));
        assert!(CopyAs::SqlInsert.needs_table() && !CopyAs::SqlWhere.needs_table());
    }
}
