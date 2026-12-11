//! CSV (RFC 4180): the writer used by export and Copy as, and a streaming reader for import.
//!
//! The reader works on bytes (delimiters and quotes are ASCII), so a record split across buffer
//! reads or a multi-byte character next to a delimiter is never cut wrongly; fields are decoded as
//! UTF-8 only once complete. Problems in one record (a bad byte sequence, an unterminated quote,
//! text after a closing quote) are returned as that record's `RowError`, and reading continues.

use std::io::{self, BufRead, Write};

use saveslot_core::{Cell, ColumnMeta};

use super::RowWriter;
use crate::error::TransferError;
use crate::policy::{Rejects, RowError};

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

pub struct CsvWriter<W: Write> {
    out: W,
    opts: CsvOptions,
    columns: usize,
    buf: String,
}

impl<W: Write> CsvWriter<W> {
    /// The output, once everything is written.
    pub fn into_inner(self) -> W {
        self.out
    }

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

// ---- Reader --------------------------------------------------------------------------------------

/// How a CSV file is read. The NULL rules mirror `CsvOptions`, so a file SaveSlot wrote reads back
/// with the same NULLs and empty strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvReadOptions {
    /// Must be ASCII.
    pub delimiter: char,
    /// The first record holds the column names.
    pub header: bool,
    pub null: NullRepr,
    /// Custom NULL text; overrides `null` when set. Only an unquoted field equal to it is NULL.
    pub null_text: Option<String>,
    /// Must be ASCII; `"` unless a file quotes with something else (`'`).
    pub quote: char,
    /// Records skipped before the header (a title line, notes above the data).
    pub skip_rows: usize,
}

impl Default for CsvReadOptions {
    fn default() -> Self {
        Self {
            delimiter: ',',
            header: true,
            null: NullRepr::Empty,
            null_text: None,
            quote: '"',
            skip_rows: 0,
        }
    }
}

impl CsvReadOptions {
    /// The reading options that match what `CsvWriter` writes with `opts`.
    pub fn matching(opts: &CsvOptions) -> Self {
        Self {
            delimiter: opts.delimiter,
            header: opts.header,
            null: opts.null,
            null_text: opts.null_text.clone(),
            ..Self::default()
        }
    }

    fn null_value(&self) -> &str {
        match (&self.null_text, self.null) {
            (Some(t), _) => t,
            (None, NullRepr::Keyword) => "NULL",
            (None, NullRepr::Empty) => "",
        }
    }
}

/// One record as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvRecord {
    /// 1-based line on which the record starts.
    pub line: u64,
    pub fields: Vec<Option<String>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// At the start of a field.
    Start,
    Unquoted,
    Quoted,
    /// Just read a quote inside a quoted field: either an escaped quote or the closing one.
    QuoteInQuoted,
}

pub struct CsvReader<R: BufRead> {
    r: R,
    opts: CsvReadOptions,
    delim: u8,
    quote: u8,
    /// Next line number (1-based).
    line: u64,
    /// Data records returned so far (the header does not count).
    rows: u64,
    /// A record ended on `\r`: a `\n` that follows belongs to it.
    skip_lf: bool,
    started: bool,
    header: Option<Vec<String>>,
}

impl<R: BufRead> CsvReader<R> {
    pub fn new(r: R, opts: CsvReadOptions) -> io::Result<Self> {
        if !opts.quote.is_ascii() || matches!(opts.quote, '\r' | '\n') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{:?} cannot be a CSV quote", opts.quote),
            ));
        }
        if !opts.delimiter.is_ascii()
            || opts.delimiter == opts.quote
            || matches!(opts.delimiter, '\r' | '\n')
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{:?} cannot be a CSV delimiter", opts.delimiter),
            ));
        }
        Ok(Self {
            r,
            delim: opts.delimiter as u8,
            quote: opts.quote as u8,
            opts,
            line: 1,
            rows: 0,
            skip_lf: false,
            started: false,
            header: None,
        })
    }

    /// The column names, when the options say the file has a header row (read on first call).
    /// `None` for an empty file or without a header.
    pub fn header(&mut self) -> Result<Option<&[String]>, TransferError> {
        self.start()?;
        Ok(self.header.as_deref())
    }

    fn start(&mut self) -> Result<(), TransferError> {
        if self.started {
            return Ok(());
        }
        self.started = true;
        let buf = self.r.fill_buf().map_err(TransferError::Read)?;
        if buf.starts_with(b"\xEF\xBB\xBF") {
            self.r.consume(3);
        }
        for _ in 0..self.opts.skip_rows {
            if self.raw_record().map_err(TransferError::Read)?.is_none() {
                break;
            }
        }
        if self.opts.header {
            match self.raw_record().map_err(TransferError::Read)? {
                None => {}
                Some((line, fields, _, error)) => {
                    if let Some(message) = error {
                        return Err(TransferError::Row(RowError::new(0, Some(line), message)));
                    }
                    let mut names = Vec::with_capacity(fields.len());
                    for (bytes, _) in fields {
                        match String::from_utf8(bytes) {
                            Ok(s) => names.push(s),
                            Err(_) => {
                                return Err(TransferError::Row(RowError::new(
                                    0,
                                    Some(line),
                                    "the header row is not valid UTF-8".into(),
                                )));
                            }
                        }
                    }
                    self.header = Some(names);
                }
            }
        }
        Ok(())
    }

    /// Data records read so far, malformed ones included (the header does not count).
    pub fn rows_read(&self) -> u64 {
        self.rows
    }

    /// The next data record, or `None` at the end. A malformed record is `Some(Err(..))`; the
    /// reader is positioned after it, so the caller may skip it and go on.
    pub fn next_record(&mut self) -> Result<Option<Result<CsvRecord, RowError>>, TransferError> {
        self.start()?;
        let Some((line, fields, raw, error)) = self.raw_record().map_err(TransferError::Read)?
        else {
            return Ok(None);
        };
        self.rows += 1;
        let row = self.rows;
        if let Some(message) = error {
            return Ok(Some(Err(
                RowError::new(row, Some(line), message).with_raw(raw)
            )));
        }
        let null = self.opts.null_value().as_bytes();
        let mut out = Vec::with_capacity(fields.len());
        for (i, (bytes, quoted)) in fields.into_iter().enumerate() {
            if !quoted && bytes == null {
                out.push(None);
                continue;
            }
            match String::from_utf8(bytes) {
                Ok(s) => out.push(Some(s)),
                Err(_) => {
                    let message = format!("field {} is not valid UTF-8", i + 1);
                    return Ok(Some(Err(
                        RowError::new(row, Some(line), message).with_raw(raw)
                    )));
                }
            }
        }
        Ok(Some(Ok(CsvRecord { line, fields: out })))
    }

    /// Up to `max` rows of exactly `width` fields as cells; an empty batch means the end. Records
    /// that are malformed or have another width go to `rejects`, which decides whether to go on.
    pub fn read_rows(
        &mut self,
        max: usize,
        width: usize,
        rejects: &mut Rejects,
    ) -> Result<Vec<Vec<Cell>>, TransferError> {
        let mut rows = Vec::with_capacity(max.min(4096));
        while rows.len() < max {
            match self.next_record()? {
                None => break,
                Some(Err(e)) => rejects.reject(e)?,
                Some(Ok(rec)) if rec.fields.len() != width => {
                    let message = format!("expected {width} fields, found {}", rec.fields.len());
                    let raw = record_text(&rec, &self.opts);
                    rejects
                        .reject(RowError::new(self.rows, Some(rec.line), message).with_raw(raw))?;
                }
                Some(Ok(rec)) => rows.push(
                    rec.fields
                        .into_iter()
                        .map(|f| f.map_or(Cell::Null, Cell::text))
                        .collect(),
                ),
            }
        }
        Ok(rows)
    }

    /// One record's fields as bytes with their quoted flag, the raw text (without the line end)
    /// and the first problem found, or `None` at the end of input.
    #[allow(clippy::type_complexity)]
    fn raw_record(
        &mut self,
    ) -> io::Result<Option<(u64, Vec<(Vec<u8>, bool)>, Vec<u8>, Option<String>)>> {
        let start_line = self.line;
        let mut raw = Vec::new();
        let mut fields = Vec::new();
        let mut field = Vec::new();
        let mut quoted = false;
        let mut state = State::Start;
        let mut error: Option<String> = None;
        let mut any = false;
        loop {
            let buf = self.r.fill_buf()?;
            if buf.is_empty() {
                if !any {
                    return Ok(None);
                }
                if state == State::Quoted {
                    error.get_or_insert_with(|| "the file ends inside a quoted field".into());
                }
                fields.push((field, quoted));
                break;
            }
            let mut used = 0;
            let mut done = false;
            for &b in buf {
                used += 1;
                if std::mem::take(&mut self.skip_lf) && b == b'\n' && !any {
                    continue;
                }
                any = true;
                match state {
                    State::Quoted => {
                        if b == self.quote {
                            state = State::QuoteInQuoted;
                        } else {
                            if b == b'\n' {
                                self.line += 1;
                            }
                            field.push(b);
                        }
                    }
                    State::Start | State::Unquoted | State::QuoteInQuoted => {
                        if state == State::QuoteInQuoted && b == self.quote {
                            field.push(b);
                            state = State::Quoted;
                        } else if b == self.delim {
                            fields.push((std::mem::take(&mut field), std::mem::take(&mut quoted)));
                            state = State::Start;
                        } else if b == b'\n' || b == b'\r' {
                            self.line += 1;
                            self.skip_lf = b == b'\r';
                            done = true;
                            break;
                        } else if state == State::Start && b == self.quote {
                            quoted = true;
                            state = State::Quoted;
                        } else {
                            if state == State::QuoteInQuoted {
                                error.get_or_insert_with(|| {
                                    "text follows a closing quote (quotes inside a field must be doubled)".into()
                                });
                            }
                            field.push(b);
                            state = State::Unquoted;
                        }
                    }
                }
                raw.push(b);
            }
            self.r.consume(used);
            if done {
                fields.push((field, quoted));
                break;
            }
        }
        Ok(Some((start_line, fields, raw, error)))
    }
}

/// A record written back as CSV text (for the rejects file when the width was wrong).
pub(crate) fn record_text(rec: &CsvRecord, opts: &CsvReadOptions) -> Vec<u8> {
    let mut w = CsvWriter::new(
        Vec::new(),
        CsvOptions {
            delimiter: opts.delimiter,
            header: false,
            null: opts.null,
            null_text: opts.null_text.clone(),
            ..Default::default()
        },
    );
    let row: Vec<Cell> = rec
        .fields
        .iter()
        .map(|f| f.as_deref().map_or(Cell::Null, Cell::text))
        .collect();
    let _ = w.write_rows(std::slice::from_ref(&row));
    let mut out = w.out;
    if out.last() == Some(&b'\n') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::ExportOptions;
    use crate::format::test_util::*;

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

    fn read_all(
        text: &str,
        opts: CsvReadOptions,
    ) -> (Option<Vec<String>>, Vec<Result<CsvRecord, RowError>>) {
        let mut r = CsvReader::new(text.as_bytes(), opts).unwrap();
        let header = r.header().unwrap().map(<[String]>::to_vec);
        let mut out = Vec::new();
        while let Some(rec) = r.next_record().unwrap() {
            out.push(rec);
        }
        (header, out)
    }

    fn fields(rec: &Result<CsvRecord, RowError>) -> Vec<Option<&str>> {
        rec.as_ref()
            .unwrap()
            .fields
            .iter()
            .map(Option::as_deref)
            .collect()
    }

    #[test]
    fn reader_handles_quotes_newlines_bom_and_line_endings() {
        let text = "\u{FEFF}a,b\r\n\"x,1\",\"say \"\"hi\"\"\"\r\n\"multi\nline\",é表\rlast,\n";
        let (header, recs) = read_all(text, CsvReadOptions::default());
        assert_eq!(header.unwrap(), ["a", "b"]);
        assert_eq!(recs.len(), 3);
        assert_eq!(fields(&recs[0]), [Some("x,1"), Some("say \"hi\"")]);
        assert_eq!(fields(&recs[1]), [Some("multi\nline"), Some("é表")]);
        assert_eq!(recs[1].as_ref().unwrap().line, 3);
        assert_eq!(fields(&recs[2]), [Some("last"), None]);
        assert_eq!(recs[2].as_ref().unwrap().line, 5, "a lone CR ends a record");
    }

    #[test]
    fn reader_null_rules_match_the_writer() {
        let (_, recs) = read_all("a,b\n,\"\"\nNULL,x\n", CsvReadOptions::default());
        assert_eq!(fields(&recs[0]), [None, Some("")]);
        assert_eq!(fields(&recs[1]), [Some("NULL"), Some("x")]);
        let kw = CsvReadOptions {
            null: NullRepr::Keyword,
            ..Default::default()
        };
        let (_, recs) = read_all("a,b\nNULL,\n\"NULL\",x\n", kw);
        assert_eq!(fields(&recs[0]), [None, Some("")]);
        assert_eq!(fields(&recs[1]), [Some("NULL"), Some("x")]);
    }

    #[test]
    fn malformed_records_are_reported_with_their_line_and_reading_goes_on() {
        let text = b"a,b\n\"ab\"c,1\nok,2\n\xff\xfe,3\n\"open,4\n";
        let mut r = CsvReader::new(&text[..], CsvReadOptions::default()).unwrap();
        let mut got = Vec::new();
        while let Some(rec) = r.next_record().unwrap() {
            got.push(rec);
        }
        let e = got[0].as_ref().unwrap_err();
        assert_eq!((e.row, e.line), (1, Some(2)));
        assert!(e.message.contains("closing quote"), "{}", e.message);
        assert_eq!(fields(&got[1]), [Some("ok"), Some("2")]);
        let bad: &[u8] = &[b'a', b',', b'b', b'\n', 0xff, b',', b'3', b'\n'];
        let mut r = CsvReader::new(bad, CsvReadOptions::default()).unwrap();
        let e = r.next_record().unwrap().unwrap().unwrap_err();
        assert!(e.message.contains("UTF-8"), "{}", e.message);
        assert_eq!(e.raw.as_deref(), Some(&[0xff, b',', b'3'][..]));
        let (_, recs) = read_all("a\n\"never closed\nmore", CsvReadOptions::default());
        assert!(
            recs[0]
                .as_ref()
                .unwrap_err()
                .message
                .contains("ends inside a quoted field")
        );
    }

    #[test]
    fn read_rows_applies_the_error_policy_to_ragged_rows() {
        use crate::policy::ErrorPolicy;
        let text = "a,b\n1,2\n3\n4,5\n6,7,8\n";
        let mut r = CsvReader::new(text.as_bytes(), CsvReadOptions::default()).unwrap();
        let mut stop = Rejects::new(ErrorPolicy::Stop).unwrap();
        let e = r.read_rows(10, 2, &mut stop).unwrap_err();
        assert!(
            matches!(e, TransferError::Row(ref e) if e.line == Some(3) && e.message.contains("expected 2 fields, found 1")),
            "{e:?}"
        );

        let mut r = CsvReader::new(text.as_bytes(), CsvReadOptions::default()).unwrap();
        let mut skip = Rejects::new(ErrorPolicy::SkipAndLog { max_errors: 5 }).unwrap();
        let rows = r.read_rows(10, 2, &mut skip).unwrap();
        assert_eq!(
            rows,
            vec![row(&[Some("1"), Some("2")]), row(&[Some("4"), Some("5")])]
        );
        assert_eq!(skip.count(), 2);
        assert_eq!(skip.logged()[1].line, Some(5));
    }

    mod props {
        use super::*;
        use proptest::prelude::*;

        fn cell() -> impl Strategy<Value = Option<String>> {
            prop_oneof![
                1 => Just(None),
                1 => Just(Some(String::new())),
                1 => Just(Some("NULL".to_owned())),
                8 => "(\\PC|[\"\\r\\n\\t,;|\\x00-\\x1f]){0,12}".prop_map(Some),
            ]
        }

        proptest! {
            /// Whatever the writer writes, the reader reads back: arbitrary text including quotes,
            /// CR, LF, control characters and delimiters, NULL and the empty string.
            #[test]
            fn csv_write_then_read_is_the_identity(
                width in 1usize..4,
                cells in proptest::collection::vec(cell(), 0..40),
                delim in prop::sample::select(vec![',', ';', '\t', '|']),
                null in prop::sample::select(vec![None, Some("NULL"), Some("\\N")]),
                crlf in any::<bool>(),
                bom in any::<bool>(),
            ) {
                let rows: Vec<Vec<Cell>> = cells
                    .chunks(width)
                    .filter(|c| c.len() == width)
                    .map(|r| r.iter().map(|c| c.as_deref().map_or(Cell::Null, Cell::text)).collect())
                    .collect();
                let names: Vec<(String, &str)> = (0..width).map(|i| (format!("c{i}"), "text")).collect();
                let meta: Vec<ColumnMeta> = names.iter().map(|(n, t)| ColumnMeta {
                    name: n.clone(), type_oid: 0, type_name: Some((*t).into()), origin: None }).collect();
                let wopts = CsvOptions {
                    delimiter: delim,
                    null_text: null.map(str::to_owned),
                    crlf,
                    bom,
                    ..Default::default()
                };
                let out = run(&ExportOptions { csv: wopts.clone(), ..Default::default() }, &meta, &rows);
                let mut r = CsvReader::new(out.as_bytes(), CsvReadOptions::matching(&wopts)).unwrap();
                let header: Vec<String> = r.header().unwrap().unwrap().to_vec();
                prop_assert_eq!(header, names.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>());
                let mut rejects = Rejects::new(crate::policy::ErrorPolicy::Stop).unwrap();
                let back = r.read_rows(usize::MAX, width, &mut rejects).unwrap();
                prop_assert_eq!(back, rows);
            }
        }
    }
}
