//! Export writers (CSV, JSON array, NDJSON) and the statement checks for query exports.
//!
//! Writers are incremental: `begin` once with the columns, `write_rows` per batch, `finish` once.
//! They take any `std::io::Write`, so the file handling (partial file, rename, cancel) lives with
//! the caller and this module stays free of I/O decisions.

use std::io::{self, Write};

use crate::display::{TypeClass, classify};
use crate::model::{Cell, ColumnMeta};
use crate::sql::{is_cursorable, split, unsupported_reason};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NullRepr {
    /// An empty field. Empty strings are then written as `""` so they stay distinguishable.
    Empty,
    /// The text `NULL`.
    Keyword,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvOptions {
    pub delimiter: char,
    pub header: bool,
    pub null: NullRepr,
    /// Custom NULL text; overrides `null` when set.
    pub null_text: Option<String>,
    /// Quote every field instead of only those that need it.
    pub quote_always: bool,
    pub crlf: bool,
    /// UTF-8 byte order mark (Excel needs it to detect UTF-8).
    pub bom: bool,
}

impl Default for CsvOptions {
    fn default() -> Self {
        Self {
            delimiter: ',',
            header: true,
            null: NullRepr::Empty,
            null_text: None,
            quote_always: false,
            crlf: false,
            bom: false,
        }
    }
}

impl CsvOptions {
    fn null_value(&self) -> &str {
        match (&self.null_text, self.null) {
            (Some(t), _) => t,
            (None, NullRepr::Keyword) => "NULL",
            (None, NullRepr::Empty) => "",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct JsonOptions {
    /// Numbers and booleans become JSON numbers/booleans and `json`/`jsonb` is embedded as JSON.
    /// Everything else (and anything that does not parse) stays a string.
    pub typed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExportOptions {
    pub format: ExportFormat,
    pub csv: CsvOptions,
    pub json: JsonOptions,
}

/// What a streaming export session sends to the consumer.
#[derive(Debug)]
pub enum StreamEvent {
    /// Always first: the result columns.
    Columns(Vec<ColumnMeta>),
    Rows(Vec<Vec<Cell>>),
    /// All rows were sent.
    Done,
    Failed(crate::error::CoreError),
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

// ---- CSV -----------------------------------------------------------------------------------------

pub struct CsvWriter<W: Write> {
    out: W,
    opts: CsvOptions,
    columns: usize,
    buf: String,
}

impl<W: Write> CsvWriter<W> {
    pub fn new(out: W, opts: CsvOptions) -> Self {
        Self {
            out,
            opts,
            columns: 0,
            buf: String::new(),
        }
    }

    fn eol(&self) -> &'static str {
        if self.opts.crlf { "\r\n" } else { "\n" }
    }

    fn push_field(&mut self, value: Option<&str>) {
        let delim = self.opts.delimiter;
        let null = self.opts.null_value();
        let (text, force) = match value {
            Some(v) => {
                // An empty string must differ from NULL, and so must a value equal to the NULL text.
                (
                    v,
                    (v.is_empty() && null.is_empty()) || (!null.is_empty() && v == null),
                )
            }
            None => (null, false),
        };
        let needs = self.opts.quote_always || force || text.contains([delim, '"', '\n', '\r']);
        if needs {
            self.buf.push('"');
            for c in text.chars() {
                if c == '"' {
                    self.buf.push('"');
                }
                self.buf.push(c);
            }
            self.buf.push('"');
        } else {
            self.buf.push_str(text);
        }
    }

    fn flush_record(&mut self) -> io::Result<()> {
        self.buf.push_str(self.eol());
        self.out.write_all(self.buf.as_bytes())?;
        self.buf.clear();
        Ok(())
    }
}

impl<W: Write> RowWriter for CsvWriter<W> {
    fn begin(&mut self, columns: &[ColumnMeta]) -> io::Result<()> {
        self.columns = columns.len();
        if self.opts.bom {
            self.out.write_all(b"\xEF\xBB\xBF")?;
        }
        if self.opts.header {
            let saved = (self.opts.null_text.take(), self.opts.null);
            // Header names are never NULL; use plain quoting rules.
            for (i, c) in columns.iter().enumerate() {
                if i > 0 {
                    self.buf.push(self.opts.delimiter);
                }
                self.push_field(Some(&c.name));
            }
            (self.opts.null_text, self.opts.null) = saved;
            self.flush_record()?;
        }
        Ok(())
    }

    fn write_rows(&mut self, rows: &[Vec<Cell>]) -> io::Result<()> {
        for row in rows {
            for (i, cell) in row.iter().enumerate() {
                if i > 0 {
                    self.buf.push(self.opts.delimiter);
                }
                self.push_field(cell.as_str());
            }
            self.flush_record()?;
        }
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

// ---- JSON ----------------------------------------------------------------------------------------

pub struct JsonWriter<W: Write> {
    out: W,
    opts: JsonOptions,
    array: bool,
    keys: Vec<String>,
    classes: Vec<TypeClass>,
    wrote_any: bool,
    began: bool,
}

impl<W: Write> JsonWriter<W> {
    pub fn new(out: W, opts: JsonOptions, array: bool) -> Self {
        Self {
            out,
            opts,
            array,
            keys: Vec::new(),
            classes: Vec::new(),
            wrote_any: false,
            began: false,
        }
    }
}

/// Make column names unique (`a`, `a_2`, …): duplicate keys are legal JSON but most readers keep
/// only one of them.
fn unique_keys(columns: &[ColumnMeta]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    columns
        .iter()
        .map(|c| {
            let mut key = c.name.clone();
            let mut n = 2;
            while !seen.insert(key.clone()) {
                key = format!("{}_{n}", c.name);
                n += 1;
            }
            key
        })
        .collect()
}

fn json_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

fn is_json_number(s: &str) -> bool {
    matches!(
        serde_json::from_str::<serde_json::Value>(s),
        Ok(serde_json::Value::Number(_))
    )
}

/// One cell as JSON text, per the typing option.
pub fn json_value(cell: &Cell, class: TypeClass, typed: bool) -> String {
    let Some(s) = cell.as_str() else {
        return "null".into();
    };
    if typed {
        match class {
            TypeClass::Number if is_json_number(s) => return s.to_owned(),
            TypeClass::Bool => match s {
                "t" | "true" => return "true".into(),
                "f" | "false" => return "false".into(),
                _ => {}
            },
            TypeClass::Json if serde_json::from_str::<serde::de::IgnoredAny>(s).is_ok() => {
                return s.trim().to_owned();
            }
            _ => {}
        }
    }
    json_string(s)
}

impl<W: Write> RowWriter for JsonWriter<W> {
    fn begin(&mut self, columns: &[ColumnMeta]) -> io::Result<()> {
        self.keys = unique_keys(columns)
            .iter()
            .map(|k| json_string(k))
            .collect();
        self.classes = columns
            .iter()
            .map(|c| c.type_name.as_deref().map_or(TypeClass::Text, classify))
            .collect();
        self.began = true;
        if self.array {
            self.out.write_all(b"[")?;
        }
        Ok(())
    }

    fn write_rows(&mut self, rows: &[Vec<Cell>]) -> io::Result<()> {
        let mut buf = String::new();
        for row in rows {
            if self.array {
                buf.push_str(if self.wrote_any { ",\n" } else { "\n" });
            }
            buf.push('{');
            for (i, cell) in row.iter().enumerate() {
                if i > 0 {
                    buf.push(',');
                }
                buf.push_str(&self.keys[i]);
                buf.push(':');
                let class = self.classes.get(i).copied().unwrap_or(TypeClass::Text);
                buf.push_str(&json_value(cell, class, self.opts.typed));
            }
            buf.push('}');
            if !self.array {
                buf.push('\n');
            }
            self.wrote_any = true;
        }
        self.out.write_all(buf.as_bytes())
    }

    fn finish(&mut self) -> io::Result<()> {
        if self.array {
            self.out
                .write_all(if self.wrote_any { b"\n]\n" } else { b"]\n" })?;
        }
        self.out.flush()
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

// ---- Statement checks ----------------------------------------------------------------------------

/// Why `sql` cannot be exported, if it cannot: exactly one row-returning statement is required.
pub fn export_statement_problem(sql: &str) -> Option<String> {
    let spans = split(sql);
    match spans.len() {
        0 => return Some("There is no statement to export.".into()),
        1 => {}
        n => {
            return Some(format!(
                "Export needs a single statement, but the script has {n}. Select one statement and try again."
            ));
        }
    }
    let text = spans[0].text(sql);
    if let Some(r) = unsupported_reason(text) {
        return Some(r.into());
    }
    if !is_cursorable(&spans[0].first_keyword) {
        return Some(format!(
            "Only statements that return rows can be exported ({} does not).",
            if spans[0].first_keyword.is_empty() {
                "this statement"
            } else {
                &spans[0].first_keyword
            }
        ));
    }
    None
}

/// The statement text as the exporter runs it: one statement, no trailing `;`.
pub fn export_statement_text(sql: &str) -> Option<String> {
    let spans = split(sql);
    (spans.len() == 1).then(|| spans[0].text(sql).trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cols(names: &[(&str, &str)]) -> Vec<ColumnMeta> {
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

    fn row(v: &[Option<&str>]) -> Vec<Cell> {
        v.iter().map(|c| c.map_or(Cell::Null, Cell::text)).collect()
    }

    fn run(opts: &ExportOptions, c: &[ColumnMeta], rows: &[Vec<Cell>]) -> String {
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

    fn csv(opts: CsvOptions, rows: &[Vec<Cell>]) -> String {
        run(
            &ExportOptions {
                csv: opts,
                ..Default::default()
            },
            &cols(&[("a", "text"), ("b", "text")]),
            rows,
        )
    }

    #[test]
    fn csv_escapes_quotes_delimiters_and_newlines() {
        let rows = vec![
            row(&[Some("plain"), Some("with,comma")]),
            row(&[Some("say \"hi\""), Some("line1\nline2")]),
            row(&[Some("cr\rhere"), Some("é表😀")]),
        ];
        assert_eq!(
            csv(CsvOptions::default(), &rows),
            "a,b\nplain,\"with,comma\"\n\"say \"\"hi\"\"\",\"line1\nline2\"\n\"cr\rhere\",é表😀\n"
        );
    }

    #[test]
    fn csv_delimiters_line_endings_bom_and_header() {
        let rows = vec![row(&[Some("x;y"), Some("a,b")])];
        let out = csv(
            CsvOptions {
                delimiter: ';',
                crlf: true,
                bom: true,
                header: false,
                ..Default::default()
            },
            &rows,
        );
        assert_eq!(out, "\u{FEFF}\"x;y\";a,b\r\n");
        let tab = csv(
            CsvOptions {
                delimiter: '\t',
                ..Default::default()
            },
            &[row(&[Some("a\tb"), Some("c")])],
        );
        assert_eq!(tab, "a\tb\n\"a\tb\"\tc\n");
    }

    #[test]
    fn csv_null_is_distinguishable_from_empty() {
        let rows = vec![row(&[None, Some("")]), row(&[Some("NULL"), Some("x")])];
        assert_eq!(
            csv(CsvOptions::default(), &rows),
            "a,b\n,\"\"\nNULL,x\n",
            "with an empty NULL representation an empty string is quoted and the text NULL is plain"
        );
        let kw = csv(
            CsvOptions {
                null: NullRepr::Keyword,
                ..Default::default()
            },
            &rows,
        );
        assert_eq!(
            kw, "a,b\nNULL,\n\"NULL\",x\n",
            "the text NULL is quoted when NULL is written as NULL"
        );
        let custom = csv(
            CsvOptions {
                null_text: Some("\\N".into()),
                ..Default::default()
            },
            &rows,
        );
        assert_eq!(custom, "a,b\n\\N,\nNULL,x\n");
    }

    #[test]
    fn csv_quote_always() {
        let out = csv(
            CsvOptions {
                quote_always: true,
                ..Default::default()
            },
            &[row(&[Some("a"), None])],
        );
        assert_eq!(out, "\"a\",\"b\"\n\"a\",\"\"\n");
    }

    #[test]
    fn csv_header_names_are_escaped_and_never_null() {
        let mut out = Vec::new();
        let mut w = CsvWriter::new(
            &mut out,
            CsvOptions {
                null_text: Some("a,b".into()),
                ..Default::default()
            },
        );
        w.begin(&cols(&[("we,ird", "text"), ("q\"uote", "text")]))
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "\"we,ird\",\"q\"\"uote\"\n"
        );
    }

    fn json(opts: JsonOptions, array: bool, rows: &[Vec<Cell>]) -> String {
        run(
            &ExportOptions {
                format: if array {
                    ExportFormat::Json
                } else {
                    ExportFormat::Ndjson
                },
                json: opts,
                ..Default::default()
            },
            &cols(&[
                ("n", "integer"),
                ("f", "boolean"),
                ("j", "jsonb"),
                ("s", "text"),
            ]),
            rows,
        )
    }

    #[test]
    fn json_untyped_is_all_strings() {
        let out = json(
            JsonOptions::default(),
            true,
            &[row(&[Some("1"), Some("t"), Some("{\"a\":1}"), None])],
        );
        assert_eq!(
            out,
            "[\n{\"n\":\"1\",\"f\":\"t\",\"j\":\"{\\\"a\\\":1}\",\"s\":null}\n]\n"
        );
    }

    #[test]
    fn json_typed_uses_numbers_bools_and_embeds_json() {
        let rows = vec![
            row(&[Some("42"), Some("t"), Some("{\"a\": [1, 2]}"), Some("x\"y")]),
            row(&[Some("-1.5e3"), Some("false"), Some("not json"), None]),
            row(&[Some("NaN"), None, None, Some("é\n")]),
        ];
        let out = json(JsonOptions { typed: true }, false, &rows);
        let lines: Vec<serde_json::Value> = out
            .lines()
            .map(|l| serde_json::from_str(l).expect("every line is valid JSON"))
            .collect();
        assert_eq!(lines[0]["n"], 42);
        assert_eq!(lines[0]["f"], true);
        assert_eq!(lines[0]["j"]["a"][1], 2);
        assert_eq!(lines[0]["s"], "x\"y");
        assert_eq!(lines[1]["n"].as_f64(), Some(-1500.0));
        assert_eq!(lines[1]["f"], false);
        assert_eq!(
            lines[1]["j"], "not json",
            "invalid JSON falls back to a string"
        );
        assert_eq!(lines[2]["n"], "NaN", "non-finite numbers stay strings");
        assert!(lines[2]["f"].is_null() && lines[2]["j"].is_null());
        assert_eq!(lines[2]["s"], "é\n");
    }

    #[test]
    fn json_array_shapes_and_duplicate_columns() {
        let o = ExportOptions {
            format: ExportFormat::Json,
            ..Default::default()
        };
        assert_eq!(run(&o, &cols(&[("a", "text")]), &[]), "[]\n");
        let out = run(
            &o,
            &cols(&[("a", "text"), ("a", "text"), ("a_2", "text")]),
            &[row(&[Some("1"), Some("2"), Some("3")])],
        );
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 1);
        assert_eq!(
            v[0].as_object().unwrap().len(),
            3,
            "keys stay unique: {out}"
        );
    }

    #[test]
    fn rendering_loaded_rows_to_text() {
        let o = ExportOptions::default();
        let c = cols(&[("a", "text"), ("b", "text")]);
        let r = vec![row(&[Some("1"), None])];
        assert_eq!(render_to_string(&o, &c, &r), "a,b\n1,\n");
    }

    #[test]
    fn statements_for_export_are_single_and_row_returning() {
        assert!(export_statement_problem("select 1").is_none());
        assert!(export_statement_problem("with a as (select 1) select * from a;").is_none());
        assert!(
            export_statement_problem("select 1; select 2")
                .unwrap()
                .contains("2")
        );
        assert!(
            export_statement_problem("delete from t")
                .unwrap()
                .contains("DELETE")
        );
        assert!(export_statement_problem("  -- nothing\n").is_some());
        assert_eq!(
            export_statement_text("select 1;\n").as_deref(),
            Some("select 1")
        );
    }

    mod props {
        use super::*;
        use proptest::prelude::*;

        /// Minimal RFC 4180 reader used only to prove the writer round-trips.
        fn parse(s: &str, delim: char) -> Vec<Vec<String>> {
            let (mut rows, mut row, mut field) = (Vec::new(), Vec::new(), String::new());
            let mut it = s.chars().peekable();
            let (mut quoted, mut any) = (false, false);
            while let Some(c) = it.next() {
                any = true;
                if quoted {
                    if c == '"' {
                        if it.peek() == Some(&'"') {
                            field.push('"');
                            it.next();
                        } else {
                            quoted = false;
                        }
                    } else {
                        field.push(c);
                    }
                } else if c == '"' {
                    quoted = true;
                } else if c == delim {
                    row.push(std::mem::take(&mut field));
                } else if c == '\n' {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                    any = false;
                } else {
                    field.push(c);
                }
            }
            if any {
                row.push(field);
                rows.push(row);
            }
            rows
        }

        proptest! {
            #[test]
            fn csv_round_trips_arbitrary_text(
                cells in proptest::collection::vec(
                    proptest::collection::vec(".{0,12}", 2..4), 0..8),
                delim in prop::sample::select(vec![',', ';', '\t', '|']),
            ) {
                let rows: Vec<Vec<Cell>> = cells
                    .iter()
                    .map(|r| r.iter().map(|s| Cell::text(s.replace('\r', ""))).collect())
                    .collect();
                let width = rows.first().map_or(2, Vec::len);
                let rows: Vec<Vec<Cell>> = rows.into_iter().filter(|r| r.len() == width).collect();
                let names: Vec<(String, &str)> = (0..width).map(|i| (format!("c{i}"), "text")).collect();
                let meta: Vec<ColumnMeta> = names.iter().map(|(n, t)| ColumnMeta {
                    name: n.clone(), type_oid: 0, type_name: Some((*t).into()), origin: None }).collect();
                let out = run(&ExportOptions {
                    csv: CsvOptions { delimiter: delim, ..Default::default() },
                    ..Default::default()
                }, &meta, &rows);
                let parsed = parse(&out, delim);
                prop_assert_eq!(parsed.len(), rows.len() + 1);
                for (p, r) in parsed[1..].iter().zip(&rows) {
                    let want: Vec<String> = r.iter().map(|c| c.as_str().unwrap().to_owned()).collect();
                    prop_assert_eq!(p, &want);
                }
            }
        }
    }
}
