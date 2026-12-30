//! "Copy as" (Phase 12i, ADR-043): selected cells turned into text by an [`Extractor`]: TSV, CSV,
//! Markdown, JSON, XML, HTML and SQL (`INSERT`, `UPDATE` by row identity, upsert, a `WHERE`
//! clause, an `IN (…)` list). The per-row renderers (`insert_statement`, `xml_row`, `md_row`, …)
//! are public: the streaming export writers of `saveslot-transfer` use the same ones, so a file
//! and the clipboard never disagree. SQL extractors write values as literals
//! (`Dialect::literal`, so quotes and backslashes are escaped) and identifiers with `quote_ident`;
//! the text is for the clipboard and never executed by SaveSlot.

use thiserror::Error;

use crate::copy::{CopyValue, format_csv, format_json, format_json_lines, format_tsv};
use crate::dialect::Dialect;
use crate::display::{TypeClass, classify};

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
    #[error("key column {0:?} is not among the exported columns")]
    MissingKeyColumn(String),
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
    JsonLines,
    Xml,
    Html,
    SqlInsert,
    SqlUpdate,
    SqlUpsert,
    SqlWhere,
    SqlInList,
}

impl CopyAs {
    pub const ALL: [CopyAs; 13] = [
        CopyAs::Tsv,
        CopyAs::TsvWithHeaders,
        CopyAs::Csv,
        CopyAs::Markdown,
        CopyAs::Json,
        CopyAs::JsonLines,
        CopyAs::Xml,
        CopyAs::Html,
        CopyAs::SqlInsert,
        CopyAs::SqlUpdate,
        CopyAs::SqlUpsert,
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
            CopyAs::JsonLines => &JsonLines,
            CopyAs::Xml => &Xml,
            CopyAs::Html => &Html,
            CopyAs::SqlInsert => &SqlInsert,
            CopyAs::SqlUpdate => &SqlUpdate,
            CopyAs::SqlUpsert => &SqlUpsert,
            CopyAs::SqlWhere => &SqlWhere,
            CopyAs::SqlInList => &SqlInList,
        }
    }

    /// Whether the format needs a table (and so is not offered for query results).
    pub fn needs_table(self) -> bool {
        matches!(
            self,
            CopyAs::SqlInsert | CopyAs::SqlUpdate | CopyAs::SqlUpsert
        )
    }
}

/// The selected rows as borrowed text (NULL is `None`).
fn borrowed(rows: &[Vec<CopyValue>]) -> Vec<Vec<Option<&str>>> {
    rows.iter()
        .map(|r| r.iter().map(|v| v.as_deref()).collect())
        .collect()
}

fn names(input: &ExtractInput) -> Vec<String> {
    input.columns.iter().map(|c| c.name.clone()).collect()
}

fn ident(d: &dyn Dialect, name: &str) -> Result<String, ExtractError> {
    d.quote_ident(name)
        .map_err(|_| ExtractError::BadName(name.to_owned()))
}

fn mysql_family(d: &dyn Dialect) -> bool {
    matches!(
        d.engine(),
        crate::EngineKind::MySql | crate::EngineKind::MariaDb
    )
}

/// The class to write a column's values by. MySQL and MariaDB print `BIT` as a number, and would
/// store a quoted `'5'` as the character.
pub fn literal_class(d: &dyn Dialect, type_name: &str) -> TypeClass {
    if mysql_family(d) && type_name.trim().to_ascii_lowercase().starts_with("bit") {
        TypeClass::Number
    } else {
        classify(type_name)
    }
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
        // Sessions show blobs as `\x…` hex on every engine; PostgreSQL and CockroachDB read that
        // text back as bytea, but SQLite would store the text itself, so it gets a blob literal.
        // MySQL and MariaDB would store the text too.
        TypeClass::Bytea if d.engine() == crate::EngineKind::Sqlite || mysql_family(d) => {
            match v.strip_prefix("\\x") {
                Some(hex) if hex.len() % 2 == 0 && hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
                    format!("X'{hex}'")
                }
                _ => d.literal(v),
            }
        }
        TypeClass::Bytea if d.engine() == crate::EngineKind::DuckDb => {
            match v.strip_prefix("\\x") {
                Some(hex) => format!("unhex({})", d.literal(hex)),
                None => d.literal(v),
            }
        }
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
    let c = ident(d, &col.name)?;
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
pub fn md_cell(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace("\r\n", "<br>")
        .replace(['\n', '\r'], "<br>")
}

impl Extractor for Markdown {
    fn extract(&self, x: &ExtractInput) -> Result<String, ExtractError> {
        let mut out = md_header(x.columns);
        for r in borrowed(x.rows) {
            out.push('\n');
            out.push_str(&md_row(&r));
        }
        Ok(out)
    }
}

/// The header and alignment lines of a Markdown table (numbers right-aligned), without a final
/// line break.
pub fn md_header(columns: &[ExtractColumn]) -> String {
    let line = |cells: Vec<String>| format!("| {} |", cells.join(" | "));
    let align = columns
        .iter()
        .map(|c| {
            if c.class.right_aligned() {
                "---:"
            } else {
                "---"
            }
            .to_owned()
        })
        .collect();
    format!(
        "{}\n{}",
        line(columns.iter().map(|c| md_cell(&c.name)).collect()),
        line(align)
    )
}

/// One Markdown table line, without a line break. NULL is empty.
pub fn md_row(row: &[Option<&str>]) -> String {
    let cells: Vec<String> = row.iter().map(|v| md_cell(v.unwrap_or(""))).collect();
    format!("| {} |", cells.join(" | "))
}

struct Json;

impl Extractor for Json {
    fn extract(&self, x: &ExtractInput) -> Result<String, ExtractError> {
        let classes: Vec<TypeClass> = x.columns.iter().map(|c| c.class).collect();
        Ok(format_json(&names(x), &classes, x.rows))
    }
}

struct JsonLines;

impl Extractor for JsonLines {
    fn extract(&self, x: &ExtractInput) -> Result<String, ExtractError> {
        let classes: Vec<TypeClass> = x.columns.iter().map(|c| c.class).collect();
        Ok(format_json_lines(&names(x), &classes, x.rows))
    }
}

struct SqlInsert;

impl Extractor for SqlInsert {
    fn extract(&self, x: &ExtractInput) -> Result<String, ExtractError> {
        let table = x.table.ok_or(ExtractError::NoTable)?;
        insert_statement(x.dialect, table, x.columns, true, &borrowed(x.rows))
    }
}

/// The quoted column list `("a", "b")`.
fn column_list(d: &dyn Dialect, columns: &[ExtractColumn]) -> Result<String, ExtractError> {
    let cols = columns
        .iter()
        .map(|c| ident(d, &c.name))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(format!("({})", cols.join(", ")))
}

/// `VALUES` rows, one per line, indented.
fn values(d: &dyn Dialect, columns: &[ExtractColumn], rows: &[Vec<Option<&str>>]) -> String {
    rows.iter()
        .map(|r| {
            let vals: Vec<String> = columns
                .iter()
                .zip(r)
                .map(|(c, v)| sql_literal(d, c.class, *v))
                .collect();
            format!("  ({})", vals.join(", "))
        })
        .collect::<Vec<_>>()
        .join(",\n")
}

/// One multi-row `INSERT` for `rows`; `table` is already quoted. Without `with_columns` the
/// values must be in the table's column order.
pub fn insert_statement(
    d: &dyn Dialect,
    table: &str,
    columns: &[ExtractColumn],
    with_columns: bool,
    rows: &[Vec<Option<&str>>],
) -> Result<String, ExtractError> {
    let cols = if with_columns {
        format!(" {}", column_list(d, columns)?)
    } else {
        String::new()
    };
    Ok(format!(
        "INSERT INTO {table}{cols} VALUES\n{};",
        values(d, columns, rows)
    ))
}

/// What SQLite's `INSERT OR REPLACE` really does, for the top of a file that uses it.
pub const SQLITE_REPLACE_NOTE: &str = "-- INSERT OR REPLACE deletes a conflicting row and inserts the new one: columns not listed get\n\
     -- their defaults, and ON DELETE triggers and foreign key actions run.";

/// Insert-or-update `rows` matched on `key` (all of whose columns must be among `columns`), in the
/// dialect's own form: PostgreSQL `INSERT … ON CONFLICT … DO UPDATE`, CockroachDB `UPSERT` (which
/// matches on the primary key), SQLite `INSERT OR REPLACE` (see [`SQLITE_REPLACE_NOTE`]), MySQL
/// and MariaDB `INSERT … ON DUPLICATE KEY UPDATE` (which matches on any unique key).
pub fn upsert_statement(
    d: &dyn Dialect,
    table: &str,
    columns: &[ExtractColumn],
    key: &[String],
    rows: &[Vec<Option<&str>>],
) -> Result<String, ExtractError> {
    if key.is_empty() {
        return Err(ExtractError::NoIdentity);
    }
    if let Some(k) = key.iter().find(|k| !columns.iter().any(|c| &c.name == *k)) {
        return Err(ExtractError::MissingKeyColumn(k.clone()));
    }
    let cols = column_list(d, columns)?;
    let vals = values(d, columns, rows);
    Ok(match d.engine() {
        crate::EngineKind::Cockroach => format!("UPSERT INTO {table} {cols} VALUES\n{vals};"),
        crate::EngineKind::Sqlite => {
            format!("INSERT OR REPLACE INTO {table} {cols} VALUES\n{vals};")
        }
        engine @ (crate::EngineKind::MySql | crate::EngineKind::MariaDb) => {
            let mut set = Vec::new();
            for c in columns.iter().filter(|c| !key.contains(&c.name)) {
                let n = ident(d, &c.name)?;
                // MySQL names the new row; MariaDB has only `VALUES()`, which MySQL deprecates.
                set.push(if engine == crate::EngineKind::MySql {
                    format!("{n} = saveslot_new.{n}")
                } else {
                    format!("{n} = VALUES({n})")
                });
            }
            let alias = if engine == crate::EngineKind::MySql && !set.is_empty() {
                " AS saveslot_new"
            } else {
                ""
            };
            // With nothing but key columns, a duplicate is left as it is.
            if set.is_empty() {
                let k = ident(d, key.first().ok_or(ExtractError::NoIdentity)?)?;
                set.push(format!("{k} = {k}"));
            }
            format!(
                "INSERT INTO {table} {cols} VALUES\n{vals}{alias}\nON DUPLICATE KEY UPDATE {};",
                set.join(", ")
            )
        }
        _ => {
            let keys = key
                .iter()
                .map(|k| ident(d, k))
                .collect::<Result<Vec<_>, _>>()?;
            let set = columns
                .iter()
                .filter(|c| !key.contains(&c.name))
                .map(|c| ident(d, &c.name).map(|n| format!("{n} = EXCLUDED.{n}")))
                .collect::<Result<Vec<_>, _>>()?;
            let action = if set.is_empty() {
                "DO NOTHING".to_owned()
            } else {
                format!("DO UPDATE SET {}", set.join(", "))
            };
            format!(
                "INSERT INTO {table} {cols} VALUES\n{vals}\nON CONFLICT ({}) {action};",
                keys.join(", ")
            )
        }
    })
}

/// `UPDATE` of one row by its key, whose values are in the row itself.
pub fn update_statement(
    d: &dyn Dialect,
    table: &str,
    columns: &[ExtractColumn],
    key: &[String],
    row: &[Option<&str>],
) -> Result<String, ExtractError> {
    if key.is_empty() {
        return Err(ExtractError::NoIdentity);
    }
    let mut set = Vec::new();
    let mut conds = Vec::new();
    for k in key {
        let i = columns
            .iter()
            .position(|c| &c.name == k)
            .ok_or_else(|| ExtractError::MissingKeyColumn(k.clone()))?;
        conds.push(equals(d, &columns[i], row.get(i).copied().flatten())?);
    }
    for (c, v) in columns.iter().zip(row) {
        if !key.contains(&c.name) {
            set.push(format!(
                "{} = {}",
                ident(d, &c.name)?,
                sql_literal(d, c.class, *v)
            ));
        }
    }
    if set.is_empty() {
        return Err(ExtractError::NothingToSet);
    }
    Ok(format!(
        "UPDATE {table} SET {} WHERE {};",
        set.join(", "),
        conds.join(" AND ")
    ))
}

struct SqlUpsert;

impl Extractor for SqlUpsert {
    fn extract(&self, x: &ExtractInput) -> Result<String, ExtractError> {
        let table = x.table.ok_or(ExtractError::NoTable)?;
        let id = x
            .identity
            .filter(|i| !i.columns.is_empty())
            .ok_or(ExtractError::NoIdentity)?;
        let key: Vec<String> = id.columns.iter().map(|c| c.name.clone()).collect();
        let sql = upsert_statement(x.dialect, table, x.columns, &key, &borrowed(x.rows))?;
        Ok(if x.dialect.engine() == crate::EngineKind::Sqlite {
            format!("{SQLITE_REPLACE_NOTE}\n{sql}")
        } else {
            sql
        })
    }
}

// ---- XML and HTML --------------------------------------------------------------------------------

/// Text for XML content and attribute values. Characters XML 1.0 cannot carry at all (most control
/// characters) become U+FFFD.
pub fn xml_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\r' => out.push_str("&#13;"),
            '\t' | '\n' => out.push(c),
            c if (c as u32) < 0x20 || matches!(c, '\u{FFFE}' | '\u{FFFF}') => out.push('\u{FFFD}'),
            c => out.push(c),
        }
    }
    out
}

/// A valid, unique XML element name per column: other characters become `_`, a name that cannot
/// start an element gets a leading `_`, and repeats get `_2`, `_3`, ….
pub fn xml_names(columns: &[ExtractColumn]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    columns
        .iter()
        .map(|c| {
            let mut n: String = c
                .name
                .chars()
                .map(|ch| {
                    if ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.') {
                        ch
                    } else {
                        '_'
                    }
                })
                .collect();
            let bad_start = n
                .chars()
                .next()
                .is_none_or(|ch| !(ch.is_alphabetic() || ch == '_'))
                || n.to_ascii_lowercase().starts_with("xml");
            if bad_start {
                n.insert(0, '_');
            }
            let base = n.clone();
            let mut i = 2;
            while !seen.insert(n.clone()) {
                n = format!("{base}_{i}");
                i += 1;
            }
            n
        })
        .collect()
}

/// One row element, indented by two spaces, without a line break. NULL is an empty element with
/// `null="true"`, so it differs from an empty string.
pub fn xml_row(row_element: &str, names: &[String], row: &[Option<&str>]) -> String {
    let mut out = format!("  <{row_element}>");
    for (n, v) in names.iter().zip(row) {
        match v {
            Some(v) => out.push_str(&format!("<{n}>{}</{n}>", xml_text(v))),
            None => out.push_str(&format!("<{n} null=\"true\"/>")),
        }
    }
    out.push_str(&format!("</{row_element}>"));
    out
}

struct Xml;

impl Extractor for Xml {
    fn extract(&self, x: &ExtractInput) -> Result<String, ExtractError> {
        let names = xml_names(x.columns);
        let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rows>\n");
        for r in borrowed(x.rows) {
            out.push_str(&xml_row("row", &names, &r));
            out.push('\n');
        }
        out.push_str("</rows>");
        Ok(out)
    }
}

/// Text for HTML content: `&`, `<`, `>`, quotes escaped; line breaks kept (shown by the table's
/// `white-space: pre-wrap`).
pub fn html_text(s: &str) -> String {
    xml_text(s).replace('\'', "&#39;")
}

/// A standalone HTML document up to and including the table's header row.
pub fn html_head(title: &str, columns: &[ExtractColumn]) -> String {
    let mut out = format!(
        "<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n<title>{}</title>\n\
         <style>table{{border-collapse:collapse}}th,td{{border:1px solid #ccc;padding:2px 6px;\
         white-space:pre-wrap;vertical-align:top}}td.n{{text-align:right}}td.null{{color:#999}}</style>\n\
         </head>\n<body>\n<table>\n<thead>\n<tr>",
        html_text(title)
    );
    for c in columns {
        out.push_str(&format!("<th>{}</th>", html_text(&c.name)));
    }
    out.push_str("</tr>\n</thead>\n<tbody>\n");
    out
}

/// One table row with its line break. NULL is shown as a grey `NULL`.
pub fn html_row(columns: &[ExtractColumn], row: &[Option<&str>]) -> String {
    let mut out = String::from("<tr>");
    for (c, v) in columns.iter().zip(row) {
        match v {
            None => out.push_str("<td class=\"null\">NULL</td>"),
            Some(v) if c.class.right_aligned() => {
                out.push_str(&format!("<td class=\"n\">{}</td>", html_text(v)))
            }
            Some(v) => out.push_str(&format!("<td>{}</td>", html_text(v))),
        }
    }
    out.push_str("</tr>\n");
    out
}

/// The end of the document started by [`html_head`].
pub const HTML_FOOT: &str = "</tbody>\n</table>\n</body>\n</html>\n";

struct Html;

impl Extractor for Html {
    fn extract(&self, x: &ExtractInput) -> Result<String, ExtractError> {
        let mut out = html_head("SaveSlot", x.columns);
        for r in borrowed(x.rows) {
            out.push_str(&html_row(x.columns, &r));
        }
        out.push_str(HTML_FOOT);
        Ok(out)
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
                        ident(x.dialect, &c.name)?,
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
    fn mysql_and_mariadb_sql_uses_backticks_blob_literals_and_their_upsert() {
        let c = vec![
            col("id", TypeClass::Number),
            col("a`b", TypeClass::Text),
            col("bin", TypeClass::Bytea),
        ];
        let r = vec![vec![Some("1"), Some("x\\y"), Some("\\x00ff")]];
        let my = dialect_for(EngineKind::MySql);
        assert_eq!(
            upsert_statement(my, "`t`", &c, &["id".into()], &r).unwrap(),
            "INSERT INTO `t` (`id`, `a``b`, `bin`) VALUES\n  (1, 'x\\\\y', X'00ff') AS saveslot_new\n\
             ON DUPLICATE KEY UPDATE `a``b` = saveslot_new.`a``b`, `bin` = saveslot_new.`bin`;"
        );
        let maria = dialect_for(EngineKind::MariaDb);
        assert_eq!(
            upsert_statement(maria, "`t`", &c[..1], &["id".into()], &[vec![Some("1")]]).unwrap(),
            "INSERT INTO `t` (`id`) VALUES\n  (1)\nON DUPLICATE KEY UPDATE `id` = `id`;"
        );
        assert_eq!(
            upsert_statement(
                maria,
                "`t`",
                &c[..2],
                &["id".into()],
                &[vec![Some("1"), None]]
            )
            .unwrap(),
            "INSERT INTO `t` (`id`, `a``b`) VALUES\n  (1, NULL)\n\
             ON DUPLICATE KEY UPDATE `a``b` = VALUES(`a``b`);"
        );
        assert_eq!(
            update_statement(my, "`t`", &c[..2], &["id".into()], &[Some("1"), Some("v")]).unwrap(),
            "UPDATE `t` SET `a``b` = 'v' WHERE `id` = 1;"
        );
        assert_eq!(literal_class(my, "bit"), TypeClass::Number);
        assert_eq!(
            literal_class(dialect_for(EngineKind::Postgres), "bit"),
            TypeClass::Other
        );
    }

    #[test]
    fn xml_html_and_upsert_snapshots() {
        let id = identity();
        let snap = |f| run(f, T, Some(&id)).unwrap();
        assert_eq!(
            snap(CopyAs::Xml),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rows>\n  \
             <row><id>1</id><Name>it's | a\nb</Name><ok>t</ok><price>NaN</price></row>\n  \
             <row><id>2</id><Name null=\"true\"/><ok>f</ok><price>-3.5</price></row>\n</rows>"
        );
        assert_eq!(
            snap(CopyAs::JsonLines),
            "{\"id\": 1, \"Name\": \"it's | a\\nb\", \"ok\": true, \"price\": \"NaN\"}\n\
             {\"id\": 2, \"Name\": null, \"ok\": false, \"price\": -3.5}"
        );
        let html = snap(CopyAs::Html);
        assert!(html.contains("<th>id</th><th>Name</th>"), "{html}");
        assert!(html.contains("<tr><td class=\"n\">1</td><td>it&#39;s | a\nb</td><td>t</td><td class=\"n\">NaN</td></tr>"), "{html}");
        assert!(html.contains("<td class=\"null\">NULL</td>") && html.ends_with(HTML_FOOT));
        assert_eq!(
            snap(CopyAs::SqlUpsert),
            "INSERT INTO \"public\".\"items\" (\"id\", \"Name\", \"ok\", \"price\") VALUES\n  \
             (1, 'it''s | a\nb', TRUE, 'NaN'),\n  (2, NULL, FALSE, -3.5)\n\
             ON CONFLICT (\"id\") DO UPDATE SET \"Name\" = EXCLUDED.\"Name\", \"ok\" = EXCLUDED.\"ok\", \"price\" = EXCLUDED.\"price\";"
        );
        let other = |engine| {
            let c = vec![col("id", TypeClass::Number), col("v", TypeClass::Text)];
            let r = vec![vec![Some("1"), Some("x")]];
            upsert_statement(dialect_for(engine), "t", &c, &["id".into()], &r).unwrap()
        };
        assert_eq!(
            other(EngineKind::Cockroach),
            "UPSERT INTO t (\"id\", \"v\") VALUES\n  (1, 'x');"
        );
        assert_eq!(
            other(EngineKind::Sqlite),
            "INSERT OR REPLACE INTO t (\"id\", \"v\") VALUES\n  (1, 'x');"
        );
        let c = vec![col("id", TypeClass::Number)];
        assert_eq!(
            upsert_statement(
                dialect_for(EngineKind::Postgres),
                "t",
                &c,
                &["id".into()],
                &[vec![Some("1")]]
            )
            .unwrap(),
            "INSERT INTO t (\"id\") VALUES\n  (1)\nON CONFLICT (\"id\") DO NOTHING;"
        );
        assert_eq!(
            upsert_statement(
                dialect_for(EngineKind::Postgres),
                "t",
                &c,
                &["k".into()],
                &[]
            ),
            Err(ExtractError::MissingKeyColumn("k".into()))
        );
    }

    #[test]
    fn sqlite_blobs_become_blob_literals() {
        let lit = |e, v| sql_literal(dialect_for(e), TypeClass::Bytea, Some(v));
        assert_eq!(lit(EngineKind::Sqlite, "\\x00ff"), "X'00ff'");
        assert_eq!(lit(EngineKind::Sqlite, "\\x"), "X''");
        assert_eq!(lit(EngineKind::Sqlite, "\\xzz"), "'\\xzz'");
        assert_eq!(lit(EngineKind::Postgres, "\\x00ff"), "E'\\\\x00ff'");
    }

    #[test]
    fn update_by_key_from_the_row_and_xml_names() {
        let c = vec![col("id", TypeClass::Number), col("v", TypeClass::Text)];
        let d = dialect_for(EngineKind::Postgres);
        assert_eq!(
            update_statement(d, "t", &c, &["id".into()], &[Some("7"), None]).unwrap(),
            "UPDATE t SET \"v\" = NULL WHERE \"id\" = 7;"
        );
        assert_eq!(
            update_statement(d, "t", &c, &[], &[]),
            Err(ExtractError::NoIdentity)
        );
        let names = xml_names(&[
            col("a b", TypeClass::Text),
            col("1st", TypeClass::Text),
            col("a_b", TypeClass::Text),
            col("xmlish", TypeClass::Text),
            col("", TypeClass::Text),
        ]);
        assert_eq!(names, ["a_b", "_1st", "a_b_2", "_xmlish", "_"]);
        assert_eq!(
            xml_text("a<b>&\"\u{1}\r"),
            "a&lt;b&gt;&amp;&quot;\u{FFFD}&#13;"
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
