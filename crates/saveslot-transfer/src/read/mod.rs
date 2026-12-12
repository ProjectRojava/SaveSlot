//! Import readers (Phase 13e): CSV and TSV (encoding detection, delimiter and quote sniffing,
//! header row, skipped rows), JSON lines, a JSON array, Excel and Parquet, all behind one
//! [`RecordSource`] that hands out batches of text cells with the row (and line) each came from.
//! What a reader can see is wrong (bad encoding, a wrong number of fields, an Excel error cell)
//! goes to the transfer's [`Rejects`], which decides whether to go on.

pub mod encoding;
mod excel;
mod json;
#[cfg(feature = "parquet")]
mod parquet;
pub mod sniff;

use std::fs::File;
use std::io::{BufRead, Read};
use std::path::Path;

use encoding_rs::Encoding;
use saveslot_core::Cell;

use crate::compress::{Compression, decompress};
use crate::error::TransferError;
use crate::format::record_text;
use crate::format::{CsvReadOptions, CsvReader};
use crate::policy::{ErrorPolicy, Rejects, RowError};

pub use excel::sheet_names;
pub use json::SAMPLE as JSON_SAMPLE;

/// One row as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRow {
    /// 1-based data row (for Excel, the sheet's row number).
    pub row: u64,
    /// 1-based line where the row starts, for line-based text files.
    pub line: Option<u64>,
    pub cells: Vec<Cell>,
}

/// Where imported rows come from.
pub trait RecordSource: Send {
    /// The column names (from the header, or `column_1`…).
    fn columns(&self) -> &[String];
    /// Up to about `max` rows (Parquet hands out its record batches as they are); an empty batch
    /// means the end. Rows the reader cannot use go to `rejects`.
    fn next_batch(
        &mut self,
        max: usize,
        rejects: &mut Rejects,
    ) -> Result<Vec<SourceRow>, TransferError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportFormat {
    Csv,
    Tsv,
    JsonLines,
    JsonArray,
    Excel,
    Parquet,
}

impl ImportFormat {
    pub const ALL: [ImportFormat; 6] = [
        ImportFormat::Csv,
        ImportFormat::Tsv,
        ImportFormat::JsonLines,
        ImportFormat::JsonArray,
        ImportFormat::Excel,
        ImportFormat::Parquet,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ImportFormat::Csv => "CSV",
            ImportFormat::Tsv => "TSV",
            ImportFormat::JsonLines => "JSON lines",
            ImportFormat::JsonArray => "JSON array",
            ImportFormat::Excel => "Excel",
            ImportFormat::Parquet => "Parquet",
        }
    }

    /// Text formats can be compressed and have an encoding; Excel and Parquet cannot.
    pub fn is_text(self) -> bool {
        !matches!(self, ImportFormat::Excel | ImportFormat::Parquet)
    }

    /// The format of `path` from its extension (after a `.gz`/`.zst`), looking into `.json`
    /// files to tell an array from JSON lines.
    pub fn detect(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_str()?.to_ascii_lowercase();
        let name = name
            .strip_suffix(".gz")
            .or_else(|| name.strip_suffix(".zst"))
            .unwrap_or(&name);
        let ext = name.rsplit_once('.')?.1;
        Some(match ext {
            "csv" | "txt" => ImportFormat::Csv,
            "tsv" | "tab" => ImportFormat::Tsv,
            "jsonl" | "ndjson" => ImportFormat::JsonLines,
            "json" => {
                let first = first_byte(path).ok().flatten();
                if first == Some(b'[') {
                    ImportFormat::JsonArray
                } else {
                    ImportFormat::JsonLines
                }
            }
            "xlsx" | "xlsm" => ImportFormat::Excel,
            "parquet" | "pq" => ImportFormat::Parquet,
            _ => return None,
        })
    }
}

fn first_byte(path: &Path) -> std::io::Result<Option<u8>> {
    let mut r = decompress(File::open(path)?, Compression::from_path(path))?;
    let mut buf = [0u8; 4096];
    let n = r.read(&mut buf)?;
    let text = buf[..n].strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&buf[..n]);
    Ok(text.iter().copied().find(|b| !b.is_ascii_whitespace()))
}

/// How to read the file.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadOptions {
    pub format: ImportFormat,
    /// For CSV and TSV (TSV forces the tab delimiter).
    pub csv: CsvReadOptions,
    /// Text files only; `None` detects it.
    pub encoding: Option<&'static Encoding>,
    /// Excel: the sheet to read; `None` is the first.
    pub sheet: Option<String>,
    /// Excel: the first row names the columns (CSV uses `csv.header`).
    pub excel_header: bool,
}

impl ReadOptions {
    pub fn new(format: ImportFormat) -> Self {
        Self {
            format,
            csv: CsvReadOptions {
                delimiter: if format == ImportFormat::Tsv {
                    '\t'
                } else {
                    ','
                },
                ..CsvReadOptions::default()
            },
            encoding: None,
            sheet: None,
            excel_header: true,
        }
    }
}

/// What the start of a text file looks like: the encoding found and, for CSV, the guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextGuess {
    pub encoding: &'static Encoding,
    pub csv: sniff::CsvGuess,
}

/// Look at the start of a text file: its encoding and how it is delimited.
pub fn guess_text(path: &Path) -> Result<TextGuess, TransferError> {
    let r = open_text(path, None)?;
    let (mut r, encoding) = r;
    let mut sample = Vec::with_capacity(encoding::SNIFF_BYTES);
    (&mut r)
        .take(encoding::SNIFF_BYTES as u64)
        .read_to_end(&mut sample)
        .map_err(TransferError::Read)?;
    let text = String::from_utf8_lossy(&sample);
    Ok(TextGuess {
        encoding,
        csv: sniff::sniff(text.trim_start_matches('\u{feff}')),
    })
}

type TextReader = (Box<dyn BufRead + Send>, &'static Encoding);

fn open_text(path: &Path, enc: Option<&'static Encoding>) -> Result<TextReader, TransferError> {
    let file = File::open(path).map_err(TransferError::Read)?;
    let r = decompress(file, Compression::from_path(path)).map_err(TransferError::Read)?;
    encoding::utf8_reader(r, enc).map_err(TransferError::Read)
}

/// Open `path` for reading with `opts`.
pub fn open(path: &Path, opts: &ReadOptions) -> Result<Box<dyn RecordSource>, TransferError> {
    Ok(match opts.format {
        ImportFormat::Csv | ImportFormat::Tsv => {
            let (r, _) = open_text(path, opts.encoding)?;
            let mut csv = opts.csv.clone();
            if opts.format == ImportFormat::Tsv {
                csv.delimiter = '\t';
            }
            Box::new(CsvSource::new(r, csv)?)
        }
        ImportFormat::JsonLines => {
            Box::new(json::JsonSource::lines(open_text(path, opts.encoding)?.0)?)
        }
        ImportFormat::JsonArray => {
            Box::new(json::JsonSource::array(open_text(path, opts.encoding)?.0)?)
        }
        ImportFormat::Excel => Box::new(excel::ExcelSource::open(
            path,
            opts.sheet.as_deref(),
            opts.excel_header,
        )?),
        #[cfg(feature = "parquet")]
        ImportFormat::Parquet => Box::new(parquet::ParquetSource::open(path)?),
        #[cfg(not(feature = "parquet"))]
        ImportFormat::Parquet => {
            return Err(TransferError::Protocol(
                "this build of SaveSlot cannot read Parquet".into(),
            ));
        }
    })
}

/// The start of a file as read, for the wizard.
#[derive(Debug)]
pub struct Preview {
    pub columns: Vec<String>,
    pub rows: Vec<SourceRow>,
    /// Rows among them that could not be read.
    pub errors: Vec<RowError>,
}

/// The first `n` rows and the problems found in them, for the wizard's preview.
pub fn preview(path: &Path, opts: &ReadOptions, n: usize) -> Result<Preview, TransferError> {
    let mut source = open(path, opts)?;
    let mut rejects = Rejects::new(ErrorPolicy::SkipAndLog {
        max_errors: u64::MAX,
    })
    .map_err(TransferError::Write)?;
    let mut rows = Vec::new();
    while rows.len() < n {
        let batch = source.next_batch(n - rows.len(), &mut rejects)?;
        if batch.is_empty() {
            break;
        }
        rows.extend(batch);
    }
    rows.truncate(n);
    Ok(Preview {
        columns: source.columns().to_vec(),
        rows,
        errors: rejects.logged().to_vec(),
    })
}

/// CSV and TSV rows. Without a header the first record sets the width and the names are
/// `column_1`…; a record of another width is rejected with its line.
pub struct CsvSource<R: BufRead> {
    reader: CsvReader<R>,
    columns: Vec<String>,
    opts: CsvReadOptions,
    /// The first record, read to learn the width of a file without a header.
    pending: Option<SourceRow>,
}

impl<R: BufRead + Send> CsvSource<R> {
    pub fn new(r: R, opts: CsvReadOptions) -> Result<Self, TransferError> {
        let mut reader = CsvReader::new(r, opts.clone()).map_err(TransferError::Read)?;
        let mut pending = None;
        let columns = match reader.header()? {
            Some(h) => h.to_vec(),
            None => {
                // Look for the first well-formed record to learn the width.
                let mut width = 0;
                while let Some(rec) = reader.next_record()? {
                    if let Ok(rec) = rec {
                        width = rec.fields.len();
                        pending = Some(SourceRow {
                            row: reader.rows_read(),
                            line: Some(rec.line),
                            cells: rec
                                .fields
                                .into_iter()
                                .map(|f| f.map_or(Cell::Null, Cell::text))
                                .collect(),
                        });
                        break;
                    }
                }
                (1..=width).map(|i| format!("column_{i}")).collect()
            }
        };
        Ok(Self {
            reader,
            columns,
            opts,
            pending,
        })
    }
}

impl<R: BufRead + Send> RecordSource for CsvSource<R> {
    fn columns(&self) -> &[String] {
        &self.columns
    }

    fn next_batch(
        &mut self,
        max: usize,
        rejects: &mut Rejects,
    ) -> Result<Vec<SourceRow>, TransferError> {
        let width = self.columns.len();
        let mut out = Vec::with_capacity(max.min(4096));
        out.extend(self.pending.take());
        while out.len() < max {
            match self.reader.next_record()? {
                None => break,
                Some(Err(e)) => rejects.reject(e)?,
                Some(Ok(rec)) if rec.fields.len() != width => {
                    let message = format!("expected {width} fields, found {}", rec.fields.len());
                    let raw = record_text(&rec, &self.opts);
                    rejects.reject(
                        RowError::new(self.reader.rows_read(), Some(rec.line), message)
                            .with_raw(raw),
                    )?;
                }
                Some(Ok(rec)) => out.push(SourceRow {
                    row: self.reader.rows_read(),
                    line: Some(rec.line),
                    cells: rec
                        .fields
                        .into_iter()
                        .map(|f| f.map_or(Cell::Null, Cell::text))
                        .collect(),
                }),
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(mut s: impl RecordSource) -> (Vec<String>, Vec<SourceRow>, Vec<RowError>) {
        let mut rejects = Rejects::new(ErrorPolicy::SkipAndLog { max_errors: 100 }).unwrap();
        let mut out = Vec::new();
        loop {
            let b = s.next_batch(3, &mut rejects).unwrap();
            if b.is_empty() {
                break;
            }
            out.extend(b);
        }
        (s.columns().to_vec(), out, rejects.logged().to_vec())
    }

    #[test]
    fn csv_without_header_skips_rows_and_rejects_ragged_records() {
        let text = "exported 2026-01-31\n1;'a;b'\n2;x;extra\n3;''''\n";
        let opts = CsvReadOptions {
            delimiter: ';',
            quote: '\'',
            header: false,
            skip_rows: 1,
            ..Default::default()
        };
        let (cols, got, errors) = rows(CsvSource::new(text.as_bytes(), opts).unwrap());
        assert_eq!(cols, ["column_1", "column_2"]);
        let cells: Vec<_> = got
            .iter()
            .map(|r| (r.row, r.line, r.cells[1].as_str().map(str::to_owned)))
            .collect();
        assert_eq!(
            cells,
            [
                (1, Some(2), Some("a;b".into())),
                (3, Some(4), Some("'".into()))
            ]
        );
        assert_eq!((errors[0].row, errors[0].line), (2, Some(3)));
    }

    #[test]
    fn formats_are_detected_from_names_and_contents() {
        let dir = tempfile::tempdir().unwrap();
        let p = |n: &str, body: &str| {
            let path = dir.path().join(n);
            std::fs::write(&path, body).unwrap();
            ImportFormat::detect(&path)
        };
        assert_eq!(p("a.csv", "x"), Some(ImportFormat::Csv));
        assert_eq!(p("a.TSV", "x"), Some(ImportFormat::Tsv));
        assert_eq!(p("a.json", " [{}]"), Some(ImportFormat::JsonArray));
        assert_eq!(p("b.json", "{}\n{}"), Some(ImportFormat::JsonLines));
        assert_eq!(p("a.xlsx", ""), Some(ImportFormat::Excel));
        assert_eq!(p("a.doc", ""), None);
    }

    #[test]
    fn a_compressed_latin1_file_is_guessed_and_previewed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("people.csv.gz");
        let body = b"name;city\nJos\xe9;M\xfcnchen\nAnna;Z\xfcrich\n";
        let mut z =
            crate::compress::CompressWriter::new(File::create(&path).unwrap(), Compression::Gzip)
                .unwrap();
        std::io::Write::write_all(&mut z, body).unwrap();
        z.finish().unwrap();
        let g = guess_text(&path).unwrap();
        assert_eq!(g.encoding.name(), "windows-1252");
        assert_eq!(g.csv.delimiter, ';');
        let mut opts = ReadOptions::new(ImportFormat::Csv);
        opts.csv.delimiter = g.csv.delimiter;
        let Preview {
            columns: cols,
            rows,
            errors,
        } = preview(&path, &opts, 10).unwrap();
        assert_eq!(cols, ["name", "city"]);
        assert_eq!(rows[0].cells[1].as_str(), Some("München"));
        assert!(errors.is_empty());
    }

    mod props {
        use super::super::json::JsonSource;
        use super::*;
        use crate::format::{ExportFormat, ExportOptions, render_to_string};
        use proptest::prelude::*;
        use saveslot_core::ColumnMeta;

        fn drain(mut s: impl RecordSource) -> usize {
            let mut r = Rejects::new(ErrorPolicy::SkipAndLog {
                max_errors: u64::MAX,
            })
            .unwrap();
            let width = s.columns().len();
            let mut n = 0;
            while let Ok(b) = s.next_batch(7, &mut r) {
                if b.is_empty() {
                    break;
                }
                assert!(b.iter().all(|row| row.cells.len() == width));
                n += b.len();
            }
            n
        }

        fn text_cell() -> impl Strategy<Value = Option<String>> {
            prop_oneof![
                Just(None),
                Just(Some(String::new())),
                "[\\PC\"\r\n,;{}\\[\\]\u{feff}]{0,12}".prop_map(Some),
            ]
        }

        proptest! {
            /// Any bytes (BOMs, quotes, invalid UTF-8, ragged records) read without a panic, and
            /// every row handed out has the header's width.
            #[test]
            fn csv_reads_any_bytes(
                bytes in proptest::collection::vec(any::<u8>(), 0..300),
                header in any::<bool>(),
                delim in prop::sample::select(vec![',', ';', '\t']),
                quote in prop::sample::select(vec!['"', '\'']),
            ) {
                let opts = CsvReadOptions { delimiter: delim, quote, header, ..Default::default() };
                if let Ok(s) = CsvSource::new(&bytes[..], opts) {
                    drain(s);
                }
            }

            #[test]
            fn json_reads_any_bytes(bytes in proptest::collection::vec(any::<u8>(), 0..300)) {
                if let Ok(s) = JsonSource::lines(&bytes[..]) {
                    drain(s);
                }
                if let Ok(s) = JsonSource::array(&bytes[..]) {
                    drain(s);
                }
            }

            /// JSON lines SaveSlot exports read back as the same cells.
            #[test]
            fn exported_json_lines_read_back(
                cells in proptest::collection::vec(text_cell(), 1..30),
            ) {
                let meta = vec![ColumnMeta {
                    name: "v".into(), type_oid: 25, type_name: Some("text".into()), origin: None,
                }];
                let rows: Vec<Vec<Cell>> = cells
                    .iter()
                    .map(|c| vec![c.as_deref().map_or(Cell::Null, Cell::text)])
                    .collect();
                let out = render_to_string(
                    &ExportOptions { format: ExportFormat::Ndjson, ..Default::default() },
                    &meta,
                    &rows,
                )
                .unwrap();
                let mut s = JsonSource::lines(out.as_bytes()).unwrap();
                let mut r = Rejects::new(ErrorPolicy::Stop).unwrap();
                let mut back = Vec::new();
                loop {
                    let b = s.next_batch(10, &mut r).unwrap();
                    if b.is_empty() {
                        break;
                    }
                    back.extend(b.into_iter().map(|r| r.cells));
                }
                prop_assert_eq!(back, rows);
            }
        }
    }
}
