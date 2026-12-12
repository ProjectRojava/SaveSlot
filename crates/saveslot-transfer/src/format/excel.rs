//! Excel (`.xlsx`) writer: typed cells in constant-memory worksheets (spike S18: a million rows in
//! about 6 MB). Rows are written in order, which constant-memory mode requires.
//!
//! Past Excel's 1,048,576 rows a sheet the export goes on in a new sheet (`Sheet2`, …) with the
//! header repeated, rather than failing or dropping rows.

use std::io::{self, Write};

use chrono::Datelike;
use rust_xlsxwriter::{Format, Workbook, XlsxError};
use saveslot_core::value::{self, Scalar, TypeCategory, Value};
use saveslot_core::{Cell, ColumnMeta, EngineKind, dialect_for};

use super::RowWriter;

/// Rows per worksheet, Excel's own limit.
const SHEET_ROWS: u32 = 1_048_576;
/// Longest text Excel keeps in one cell.
const CELL_CHARS: usize = 32_767;

fn xlsx_err(e: XlsxError) -> io::Error {
    io::Error::other(e.to_string())
}

pub struct ExcelWriter<W: Write + Send> {
    out: Option<W>,
    source: EngineKind,
    book: Workbook,
    names: Vec<String>,
    kinds: Vec<TypeCategory>,
    sheets: u32,
    /// Rows a sheet holds, header included ([`SHEET_ROWS`]; smaller in tests).
    sheet_rows: u32,
    /// Next row of the current sheet (0 is the header).
    row: u32,
    /// Rows written so far, for error messages.
    written: u64,
    header: Format,
    date: Format,
    datetime: Format,
}

impl<W: Write + Send> ExcelWriter<W> {
    /// `source` is the engine the rows came from: it says how to read their text as typed values.
    pub fn new(out: W, source: EngineKind) -> Self {
        Self {
            out: Some(out),
            source,
            book: Workbook::new(),
            names: Vec::new(),
            kinds: Vec::new(),
            sheets: 0,
            sheet_rows: SHEET_ROWS,
            row: 0,
            written: 0,
            header: Format::new().set_bold(),
            date: Format::new().set_num_format("yyyy-mm-dd"),
            datetime: Format::new().set_num_format("yyyy-mm-dd hh:mm:ss"),
        }
    }

    fn new_sheet(&mut self) -> io::Result<()> {
        self.sheets += 1;
        let sheet = self
            .book
            .add_worksheet_with_constant_memory()
            .map_err(xlsx_err)?;
        sheet
            .set_name(format!("Sheet{}", self.sheets))
            .map_err(xlsx_err)?;
        for (c, name) in self.names.iter().enumerate() {
            sheet
                .write_string_with_format(0, col(c)?, name, &self.header)
                .map_err(xlsx_err)?;
        }
        self.row = 1;
        Ok(())
    }

    fn write_cell(&mut self, c: usize, text: &str) -> io::Result<()> {
        let (r, cc) = (self.row, col(c)?);
        let kind = self
            .kinds
            .get(c)
            .copied()
            .unwrap_or(TypeCategory::Scalar(Scalar::Other));
        let (date, datetime) = (&self.date, &self.datetime);
        let sheet = self
            .book
            .worksheet_from_index(self.sheets as usize - 1)
            .map_err(xlsx_err)?;
        let typed = match value::parse(kind, text) {
            Value::Bool(b) => Some(sheet.write_boolean(r, cc, b).map(|_| ())),
            Value::Int(i) if i.unsigned_abs() <= 1 << 53 => {
                Some(sheet.write_number(r, cc, i as f64).map(|_| ()))
            }
            Value::Float(f) if f.is_finite() => Some(sheet.write_number(r, cc, f).map(|_| ())),
            // Only numbers Excel's doubles hold exactly; longer ones stay text so no digit is lost.
            Value::Decimal(_) if significant_digits(text) <= 15 => text
                .parse::<f64>()
                .ok()
                .map(|f| sheet.write_number(r, cc, f).map(|_| ())),
            Value::Date(d) if excel_year(d.year()) => {
                Some(sheet.write_datetime_with_format(r, cc, d, date).map(|_| ()))
            }
            Value::Timestamp(t) if excel_year(t.year()) => Some(
                sheet
                    .write_datetime_with_format(r, cc, t, datetime)
                    .map(|_| ()),
            ),
            _ => None,
        };
        // A date Excel cannot show (before 1900, after 9999) is written as its text instead.
        if let Some(Ok(())) = typed {
            return Ok(());
        }
        if text.chars().count() > CELL_CHARS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "row {}, column {:?}: the value is longer than the {CELL_CHARS} characters \
                     an Excel cell holds; export this table as CSV or Parquet instead",
                    self.written + 1,
                    self.names.get(c).map_or("", String::as_str)
                ),
            ));
        }
        sheet.write_string(r, cc, text).map_err(xlsx_err)?;
        Ok(())
    }
}

/// Excel shows dates from 1900 to 9999 only; others would display as `#####`.
fn excel_year(y: i32) -> bool {
    (1900..=9999).contains(&y)
}

fn col(c: usize) -> io::Result<u16> {
    u16::try_from(c)
        .ok()
        .filter(|c| *c < 16_384)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Excel holds at most 16,384 columns",
            )
        })
}

/// Significant digits of a plain decimal text (`-0012.3400` has 4).
fn significant_digits(text: &str) -> usize {
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    let trimmed = digits.trim_start_matches('0');
    let trimmed = if text.contains('.') {
        trimmed.trim_end_matches('0')
    } else {
        trimmed
    };
    trimmed.len().max(1)
}

impl<W: Write + Send> RowWriter for ExcelWriter<W> {
    fn begin(&mut self, columns: &[ColumnMeta]) -> io::Result<()> {
        let d = dialect_for(self.source);
        self.names = columns.iter().map(|c| c.name.clone()).collect();
        self.kinds = columns
            .iter()
            .map(|c| TypeCategory::of_column(d, c))
            .collect();
        col(columns.len().saturating_sub(1))?;
        self.new_sheet()
    }

    fn write_rows(&mut self, rows: &[Vec<Cell>]) -> io::Result<()> {
        for r in rows {
            if self.row >= self.sheet_rows {
                self.new_sheet()?;
            }
            for (c, cell) in r.iter().enumerate() {
                // NULL stays an empty cell.
                if let Some(text) = cell.as_str() {
                    self.write_cell(c, text)?;
                }
            }
            self.row += 1;
            self.written += 1;
        }
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        let mut out = self
            .out
            .take()
            .ok_or_else(|| io::Error::other("the Excel file was already finished"))?;
        self.book.save_to_writer(&mut out).map_err(xlsx_err)?;
        out.flush()
    }
}

#[cfg(test)]
mod tests {
    use calamine::{Data, Reader, Xlsx};

    use super::*;
    use crate::format::test_util::{pg_cols, row};

    fn export(rows: &[Vec<Cell>], sheet_rows: u32) -> Xlsx<std::io::Cursor<Vec<u8>>> {
        let mut out = Vec::new();
        {
            let mut w = ExcelWriter::new(&mut out, EngineKind::Postgres);
            w.sheet_rows = sheet_rows;
            w.begin(&pg_cols(&[
                ("b", "bool"),
                ("i", "int8"),
                ("n", "numeric"),
                ("d", "date"),
                ("ts", "timestamp"),
                ("t", "text"),
            ]))
            .unwrap();
            w.write_rows(rows).unwrap();
            w.finish().unwrap();
        }
        Xlsx::new(std::io::Cursor::new(out)).unwrap()
    }

    #[test]
    fn cells_keep_their_types_and_long_numbers_stay_exact() {
        let rows = vec![
            row(&[
                Some("t"),
                Some("42"),
                Some("12.50"),
                Some("2026-01-31"),
                Some("2026-01-31 12:34:56"),
                Some("it's <x>"),
            ]),
            row(&[
                None,
                Some("-7"),
                Some("123456789012345678901234567890.123"),
                Some("infinity"),
                Some("0099-01-01 00:00:00"),
                None,
            ]),
        ];
        let mut x = export(&rows, SHEET_ROWS);
        let r = x.worksheet_range("Sheet1").unwrap();
        let cell = |row: usize, col: usize| r.get((row, col)).cloned().unwrap_or(Data::Empty);
        assert_eq!(cell(0, 0), Data::String("b".into()));
        assert_eq!(cell(1, 0), Data::Bool(true));
        assert_eq!(cell(1, 1), Data::Float(42.0));
        assert_eq!(cell(1, 2), Data::Float(12.5));
        assert!(matches!(cell(1, 3), Data::DateTime(_)), "{:?}", cell(1, 3));
        assert!(matches!(cell(1, 4), Data::DateTime(_)), "{:?}", cell(1, 4));
        assert_eq!(cell(1, 5), Data::String("it's <x>".into()));
        assert_eq!(cell(2, 0), Data::Empty);
        assert_eq!(cell(2, 1), Data::Float(-7.0));
        // More digits than a double holds, a date Excel cannot show: text, nothing lost.
        assert_eq!(
            cell(2, 2),
            Data::String("123456789012345678901234567890.123".into())
        );
        assert_eq!(cell(2, 3), Data::String("infinity".into()));
        assert_eq!(cell(2, 4), Data::String("0099-01-01 00:00:00".into()));
    }

    #[test]
    fn a_full_sheet_continues_on_a_new_one_with_the_header() {
        let rows: Vec<Vec<Cell>> = (0..5)
            .map(|i| row(&[None, Some(&i.to_string()), None, None, None, None]))
            .collect();
        let mut x = export(&rows, 3);
        assert_eq!(x.sheet_names(), ["Sheet1", "Sheet2", "Sheet3"]);
        let s3 = x.worksheet_range("Sheet3").unwrap();
        assert_eq!(s3.get((0, 1)), Some(&Data::String("i".into())));
        assert_eq!(s3.get((1, 1)), Some(&Data::Float(4.0)));
    }

    #[test]
    fn a_value_too_long_for_a_cell_names_its_row_and_column() {
        let long = "x".repeat(CELL_CHARS + 1);
        let mut out = Vec::new();
        let mut w = ExcelWriter::new(&mut out, EngineKind::Postgres);
        w.begin(&pg_cols(&[("t", "text")])).unwrap();
        let e = w.write_rows(&[row(&[Some(&long)])]).unwrap_err();
        assert!(e.to_string().contains("row 1, column \"t\""), "{e}");
    }
}
