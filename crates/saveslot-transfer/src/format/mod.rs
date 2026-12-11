//! File formats: writers (export) and readers (import), over `std::io` so they are testable on
//! byte buffers and know nothing about where the bytes go.
//!
//! Writers are incremental: `begin` once with the columns, `write_rows` per batch, `finish` once.

mod csv;
mod json;

use std::io::{self, Write};

use saveslot_core::{Cell, ColumnMeta};

pub use csv::{CsvOptions, CsvReadOptions, CsvReader, CsvRecord, CsvWriter, NullRepr};
pub use json::{JsonOptions, JsonWriter, json_value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportFormat {
    #[default]
    Csv,
    /// One JSON array of objects.
    Json,
    /// One JSON object per line.
    Ndjson,
}

impl ExportFormat {
    pub const ALL: [ExportFormat; 3] =
        [ExportFormat::Csv, ExportFormat::Json, ExportFormat::Ndjson];

    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::Csv => "CSV",
            ExportFormat::Json => "JSON (array)",
            ExportFormat::Ndjson => "NDJSON (one object per line)",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Csv => "csv",
            ExportFormat::Json => "json",
            ExportFormat::Ndjson => "ndjson",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExportOptions {
    pub format: ExportFormat,
    pub csv: CsvOptions,
    pub json: JsonOptions,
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
        ExportFormat::Json => Box::new(JsonWriter::new(w, opts.json, true)),
        ExportFormat::Ndjson => Box::new(JsonWriter::new(w, opts.json, false)),
    }
}

/// Render rows that are already in memory ("Copy loaded rows as…"); no file is involved.
pub fn render_to_string(
    opts: &ExportOptions,
    columns: &[ColumnMeta],
    rows: &[Vec<Cell>],
) -> String {
    let mut out = Vec::new();
    let mut w = writer(&mut out, opts);
    // Writing to a Vec cannot fail.
    let _ = w.begin(columns);
    let _ = w.write_rows(rows);
    let _ = w.finish();
    drop(w);
    String::from_utf8_lossy(&out).into_owned()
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
        assert_eq!(render_to_string(&o, &c, &r), "a,b\n1,\n");
    }
}
