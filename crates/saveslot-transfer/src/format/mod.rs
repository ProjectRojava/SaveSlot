//! File formats: writers (export) and readers (import), over `std::io` so they are testable on
//! byte buffers and know nothing about where the bytes go.
//!
//! Writers are incremental: `begin` once with the columns, `write_rows` per batch, `finish` once.

mod csv;
mod excel;
mod json;
#[cfg(feature = "parquet")]
mod parquet;
mod sql;
mod text;

use std::io::{self, Write};

use saveslot_core::extract::ExtractColumn;
use saveslot_core::{Cell, ColumnMeta, EngineKind, classify};

pub(crate) use csv::record_text;
pub use csv::{CsvOptions, CsvReadOptions, CsvReader, CsvRecord, CsvWriter, NullRepr};
pub use excel::ExcelWriter;
pub use json::{JsonOptions, JsonWriter, json_value};
#[cfg(feature = "parquet")]
pub use parquet::ParquetWriter;
pub use sql::{SQL_TARGETS, SqlKind, SqlOptions, SqlWriter};
pub use text::{HtmlWriter, MarkdownWriter, XmlOptions, XmlWriter};

use crate::template::{Template, TemplateSource, TemplateWriter};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportFormat {
    #[default]
    Csv,
    /// CSV with tabs (spreadsheet paste style: fields with tabs or line breaks are quoted).
    Tsv,
    /// One JSON array of objects.
    Json,
    /// One JSON object per line.
    Ndjson,
    Xml,
    Html,
    Markdown,
    Excel,
    SqlInsert,
    /// One `UPDATE` per row, by the table's row identity.
    SqlUpdate,
    /// The target dialect's insert-or-update.
    SqlUpsert,
    #[cfg(feature = "parquet")]
    Parquet,
    /// A user extractor ([`ExportOptions::template`]). Not in [`ExportFormat::ALL`]: templates are
    /// listed by name.
    Template,
}

impl ExportFormat {
    pub const ALL: &[ExportFormat] = &[
        ExportFormat::Csv,
        ExportFormat::Tsv,
        ExportFormat::Json,
        ExportFormat::Ndjson,
        ExportFormat::Xml,
        ExportFormat::Html,
        ExportFormat::Markdown,
        ExportFormat::Excel,
        #[cfg(feature = "parquet")]
        ExportFormat::Parquet,
        ExportFormat::SqlInsert,
        ExportFormat::SqlUpdate,
        ExportFormat::SqlUpsert,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::Csv => "CSV",
            ExportFormat::Tsv => "TSV",
            ExportFormat::Json => "JSON (array)",
            ExportFormat::Ndjson => "JSON lines",
            ExportFormat::Xml => "XML",
            ExportFormat::Html => "HTML table",
            ExportFormat::Markdown => "Markdown",
            ExportFormat::Excel => "Excel",
            ExportFormat::SqlInsert => "SQL INSERT",
            ExportFormat::SqlUpdate => "SQL UPDATE",
            ExportFormat::SqlUpsert => "SQL upsert",
            #[cfg(feature = "parquet")]
            ExportFormat::Parquet => "Parquet",
            ExportFormat::Template => "Template",
        }
    }

    /// A stable short name, for element ids and saved settings.
    pub fn key(self) -> &'static str {
        match self {
            ExportFormat::Csv => "csv",
            ExportFormat::Tsv => "tsv",
            ExportFormat::Json => "json",
            ExportFormat::Ndjson => "ndjson",
            ExportFormat::Xml => "xml",
            ExportFormat::Html => "html",
            ExportFormat::Markdown => "markdown",
            ExportFormat::Excel => "excel",
            ExportFormat::SqlInsert => "sql-insert",
            ExportFormat::SqlUpdate => "sql-update",
            ExportFormat::SqlUpsert => "sql-upsert",
            #[cfg(feature = "parquet")]
            ExportFormat::Parquet => "parquet",
            ExportFormat::Template => "template",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Csv => "csv",
            ExportFormat::Tsv => "tsv",
            ExportFormat::Json => "json",
            ExportFormat::Ndjson => "jsonl",
            ExportFormat::Xml => "xml",
            ExportFormat::Html => "html",
            ExportFormat::Markdown => "md",
            ExportFormat::Excel => "xlsx",
            ExportFormat::SqlInsert | ExportFormat::SqlUpdate | ExportFormat::SqlUpsert => "sql",
            #[cfg(feature = "parquet")]
            ExportFormat::Parquet => "parquet",
            // The template names its own; see `ExportOptions::extension`.
            ExportFormat::Template => "txt",
        }
    }

    /// Text formats can go to the clipboard and be compressed; Excel and Parquet are binary and
    /// already compressed.
    pub fn is_text(self) -> bool {
        !matches!(self, ExportFormat::Excel) && !self.is_parquet()
    }

    fn is_parquet(self) -> bool {
        #[cfg(feature = "parquet")]
        {
            self == ExportFormat::Parquet
        }
        #[cfg(not(feature = "parquet"))]
        {
            false
        }
    }

    /// The SQL statement kind, for the SQL formats.
    pub fn sql_kind(self) -> Option<SqlKind> {
        match self {
            ExportFormat::SqlInsert => Some(SqlKind::Insert),
            ExportFormat::SqlUpdate => Some(SqlKind::Update),
            ExportFormat::SqlUpsert => Some(SqlKind::Upsert),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExportOptions {
    pub format: ExportFormat,
    pub csv: CsvOptions,
    pub json: JsonOptions,
    pub xml: XmlOptions,
    pub sql: SqlOptions,
    /// The engine the rows come from: typed formats (Excel, Parquet) read the text by it.
    pub source: EngineKind,
    /// Shown as the HTML page title; `source.name` for templates.
    pub title: String,
    /// The user extractor, for [`ExportFormat::Template`].
    pub template: Option<Template>,
    /// `table`, `query` or `selection`: `source.kind` for templates.
    pub source_kind: &'static str,
}

impl ExportOptions {
    /// The file extension: the format's, or the one the template asks for.
    pub fn extension(&self) -> &str {
        match (&self.template, self.format) {
            (Some(t), ExportFormat::Template) => t.extension(),
            _ => self.format.extension(),
        }
    }
}

/// Incremental writer for one export.
pub trait RowWriter {
    fn begin(&mut self, columns: &[ColumnMeta]) -> io::Result<()>;
    fn write_rows(&mut self, rows: &[Vec<Cell>]) -> io::Result<()>;
    fn finish(&mut self) -> io::Result<()>;
}

/// Create the writer for `opts.format`.
pub fn writer<'a, W: Write + Send + 'a>(
    w: W,
    opts: &ExportOptions,
) -> Box<dyn RowWriter + Send + 'a> {
    match opts.format {
        ExportFormat::Csv => Box::new(CsvWriter::new(w, opts.csv.clone())),
        ExportFormat::Tsv => Box::new(CsvWriter::new(
            w,
            CsvOptions {
                delimiter: '\t',
                ..opts.csv.clone()
            },
        )),
        ExportFormat::Json => Box::new(JsonWriter::new(w, opts.json, true)),
        ExportFormat::Ndjson => Box::new(JsonWriter::new(w, opts.json, false)),
        ExportFormat::Xml => Box::new(XmlWriter::new(w, &opts.xml)),
        ExportFormat::Html => Box::new(HtmlWriter::new(w, &opts.title)),
        ExportFormat::Markdown => Box::new(MarkdownWriter::new(w)),
        ExportFormat::Excel => Box::new(ExcelWriter::new(w, opts.source)),
        ExportFormat::SqlInsert | ExportFormat::SqlUpdate | ExportFormat::SqlUpsert => {
            let kind = opts.format.sql_kind().unwrap_or(SqlKind::Insert);
            Box::new(SqlWriter::new(w, kind, opts.sql.clone()))
        }
        #[cfg(feature = "parquet")]
        ExportFormat::Parquet => Box::new(ParquetWriter::new(w, opts.source)),
        ExportFormat::Template => match &opts.template {
            Some(t) => Box::new(TemplateWriter::new(
                w,
                t.clone(),
                TemplateSource {
                    kind: if opts.source_kind.is_empty() {
                        "query"
                    } else {
                        opts.source_kind
                    },
                    name: opts.title.clone(),
                    dialect: opts.source,
                },
            )),
            None => Box::new(Refuse("choose a template to export with")),
        },
    }
}

/// A writer that refuses to start, for options that cannot produce output.
struct Refuse(&'static str);

impl RowWriter for Refuse {
    fn begin(&mut self, _: &[ColumnMeta]) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::InvalidInput, self.0))
    }
    fn write_rows(&mut self, _: &[Vec<Cell>]) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::InvalidInput, self.0))
    }
    fn finish(&mut self) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::InvalidInput, self.0))
    }
}

/// Column names and display classes, as the Copy as renderers take them.
pub(crate) fn extract_columns(columns: &[ColumnMeta]) -> Vec<ExtractColumn> {
    columns
        .iter()
        .map(|c| ExtractColumn {
            name: c.name.clone(),
            class: classify(c.type_name.as_deref().unwrap_or("")),
        })
        .collect()
}

/// A row as borrowed text (NULL is `None`).
pub(crate) fn borrow_row(row: &[Cell]) -> Vec<Option<&str>> {
    row.iter().map(Cell::as_str).collect()
}

/// Render rows that are already in memory ("Copy loaded rows as…", the clipboard destination);
/// no file is involved. Only text formats; a writer's refusal (a SQL format without a table name
/// or key, say) comes back as the error.
pub fn render_to_string(
    opts: &ExportOptions,
    columns: &[ColumnMeta],
    rows: &[Vec<Cell>],
) -> io::Result<String> {
    if !opts.format.is_text() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is not a text format", opts.format.label()),
        ));
    }
    let mut out = Vec::new();
    {
        let mut w = writer(&mut out, opts);
        w.begin(columns)?;
        w.write_rows(rows)?;
        w.finish()?;
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

#[cfg(test)]
pub(crate) mod test_util {
    use super::*;

    pub fn cols(names: &[(&str, &str)]) -> Vec<ColumnMeta> {
        names
            .iter()
            .map(|(n, t)| ColumnMeta {
                name: (*n).into(),
                type_oid: 0,
                type_name: Some((*t).into()),
                origin: None,
            })
            .collect()
    }

    /// Columns as PostgreSQL reports them: built-in types by OID.
    pub fn pg_cols(names: &[(&str, &str)]) -> Vec<ColumnMeta> {
        let oid = |t: &str| match t {
            "bool" => 16,
            "bytea" => 17,
            "int8" => 20,
            "text" => 25,
            "float8" => 701,
            "date" => 1082,
            "timestamp" => 1114,
            "timestamptz" => 1184,
            "numeric" => 1700,
            other => panic!("no OID for {other} in the test helper"),
        };
        cols(names)
            .into_iter()
            .map(|c| ColumnMeta {
                type_oid: oid(c.type_name.as_deref().unwrap_or("")),
                ..c
            })
            .collect()
    }

    pub fn row(v: &[Option<&str>]) -> Vec<Cell> {
        v.iter().map(|c| c.map_or(Cell::Null, Cell::text)).collect()
    }

    pub fn run(opts: &ExportOptions, c: &[ColumnMeta], rows: &[Vec<Cell>]) -> String {
        let mut out = Vec::new();
        {
            let mut w = writer(&mut out, opts);
            w.begin(c).unwrap();
            // Two batches prove the writer is incremental.
            let mid = rows.len() / 2;
            w.write_rows(&rows[..mid]).unwrap();
            w.write_rows(&rows[mid..]).unwrap();
            w.finish().unwrap();
        }
        String::from_utf8(out).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::test_util::*;
    use super::*;

    #[test]
    fn rendering_loaded_rows_to_text() {
        let o = ExportOptions::default();
        let c = cols(&[("a", "text"), ("b", "text")]);
        let r = vec![row(&[Some("1"), None])];
        assert_eq!(render_to_string(&o, &c, &r).unwrap(), "a,b\n1,\n");
        let excel = ExportOptions {
            format: ExportFormat::Excel,
            ..ExportOptions::default()
        };
        assert!(render_to_string(&excel, &c, &r).is_err());
    }
}
