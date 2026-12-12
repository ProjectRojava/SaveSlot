//! Excel (`.xlsx`) imports through calamine's streaming cell reader (ADR-049 §7), never the whole
//! sheet in memory. The reader borrows its workbook, so it runs on a thread of its own and hands
//! rows over a bounded channel.
//!
//! Cells become the text the server would print: whole numbers without `.0`, dates as
//! `YYYY-MM-DD` and date-times as `YYYY-MM-DD HH:MM:SS` (Excel stores both as day counts),
//! booleans `true`/`false`. A cell holding an Excel error (`#DIV/0!`) rejects its row.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::mpsc;

use calamine::{DataRef, Reader, Xlsx, open_workbook};
use saveslot_core::Cell;

use super::{RecordSource, SourceRow};
use crate::error::TransferError;
use crate::policy::{Rejects, RowError};

/// Rows that may wait between the sheet thread and the import.
const QUEUE_ROWS: usize = 10_000;

/// The sheet names of a workbook, in order.
pub fn sheet_names(path: &Path) -> Result<Vec<String>, TransferError> {
    let wb: Xlsx<BufReader<File>> =
        open_workbook(path).map_err(|e: calamine::XlsxError| read_error(e))?;
    Ok(wb.sheet_names())
}

fn read_error(e: impl std::fmt::Display) -> TransferError {
    TransferError::Read(std::io::Error::other(format!(
        "the workbook cannot be read: {e}"
    )))
}

enum Msg {
    Row(u64, Result<Vec<Cell>, String>),
    Failed(String),
}

pub struct ExcelSource {
    columns: Vec<String>,
    rx: mpsc::Receiver<Msg>,
    done: bool,
}

impl ExcelSource {
    /// Read `sheet` (the first sheet when `None`); with `header`, its first row names the columns.
    pub fn open(path: &Path, sheet: Option<&str>, header: bool) -> Result<Self, TransferError> {
        let path = path.to_owned();
        let sheet = sheet.map(str::to_owned);
        let (tx, rx) = mpsc::sync_channel(QUEUE_ROWS);
        let (cols_tx, cols_rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("saveslot-excel-reader".into())
            .spawn(move || {
                if let Err(e) = read_sheet(&path, sheet.as_deref(), header, &tx, &cols_tx) {
                    let _ = cols_tx.send(Err(e.clone()));
                    let _ = tx.send(Msg::Failed(e));
                }
            })
            .map_err(TransferError::Read)?;
        let columns = cols_rx
            .recv()
            .map_err(|_| read_error("the sheet reader stopped"))?
            .map_err(read_error)?;
        Ok(Self {
            columns,
            rx,
            done: false,
        })
    }
}

fn read_sheet(
    path: &Path,
    sheet: Option<&str>,
    header: bool,
    tx: &mpsc::SyncSender<Msg>,
    cols_tx: &mpsc::Sender<Result<Vec<String>, String>>,
) -> Result<(), String> {
    let mut wb: Xlsx<BufReader<File>> =
        open_workbook(path).map_err(|e: calamine::XlsxError| e.to_string())?;
    let name = match sheet {
        Some(s) => s.to_owned(),
        None => wb
            .sheet_names()
            .first()
            .cloned()
            .ok_or("the workbook has no sheets")?,
    };
    let mut cells = wb
        .worksheet_cells_reader(&name)
        .map_err(|e| e.to_string())?;
    let dims = cells.dimensions();
    let (first_row, first_col) = dims.start;
    let width = (dims.end.1.saturating_sub(first_col) + 1) as usize;
    let mut sent_columns = !header;
    if !header {
        let names = (1..=width).map(|i| format!("column_{i}")).collect();
        let _ = cols_tx.send(Ok(names));
    }
    let mut current: Option<(u32, Vec<Cell>, Option<String>)> = None;
    let mut flush = |row: Option<(u32, Vec<Cell>, Option<String>)>| -> bool {
        let Some((r, values, error)) = row else {
            return true;
        };
        if !sent_columns {
            sent_columns = true;
            let names = values
                .iter()
                .enumerate()
                .map(|(i, c)| match c.as_str() {
                    Some(s) if !s.trim().is_empty() => s.to_owned(),
                    _ => format!("column_{}", i + 1),
                })
                .collect();
            return cols_tx.send(Ok(names)).is_ok();
        }
        // 1-based row number on the sheet, as Excel shows it.
        let row = u64::from(r) + 1;
        let msg = match error {
            Some(e) => Msg::Row(row, Err(e)),
            None => Msg::Row(row, Ok(values)),
        };
        tx.send(msg).is_ok()
    };
    while let Some(cell) = cells.next_cell().map_err(|e| e.to_string())? {
        let (r, c) = cell.get_position();
        if r < first_row || c < first_col {
            continue;
        }
        let col = (c - first_col) as usize;
        if current.as_ref().is_some_and(|(cr, ..)| *cr != r) && !flush(current.take()) {
            return Ok(());
        }
        let (_, values, error) = current.get_or_insert_with(|| (r, vec![Cell::Null; width], None));
        match to_cell(cell.get_value()) {
            Ok(v) => {
                if let Some(slot) = values.get_mut(col) {
                    *slot = v;
                }
            }
            Err(e) => {
                error.get_or_insert(format!("column {}: {e}", col + 1));
            }
        }
    }
    flush(current.take());
    if !sent_columns {
        let _ = cols_tx.send(Ok(Vec::new()));
    }
    Ok(())
}

fn to_cell(v: &DataRef<'_>) -> Result<Cell, String> {
    Ok(match v {
        DataRef::Empty => Cell::Null,
        DataRef::Int(i) => Cell::text(i.to_string()),
        DataRef::Float(f) => Cell::text(number(*f)),
        DataRef::String(s) => Cell::text(s.as_str()),
        DataRef::SharedString(s) => Cell::text(*s),
        DataRef::Bool(b) => Cell::text(if *b { "true" } else { "false" }),
        DataRef::DateTime(d) => {
            if d.is_duration() {
                let ms = d.as_duration().map_or(0, |d| d.num_milliseconds());
                Cell::text(format!("{} seconds", ms as f64 / 1000.0))
            } else {
                let dt = d.as_datetime().ok_or("the date is out of range")?;
                if d.as_f64().fract() == 0.0 {
                    Cell::text(dt.format("%Y-%m-%d").to_string())
                } else {
                    Cell::text(dt.format("%Y-%m-%d %H:%M:%S%.f").to_string())
                }
            }
        }
        DataRef::DateTimeIso(s) | DataRef::DurationIso(s) => Cell::text(s.as_str()),
        DataRef::Error(e) => return Err(format!("the cell holds the Excel error {e}")),
    })
}

/// Whole numbers without `.0` (Excel stores every number as a float).
fn number(f: f64) -> String {
    if f.fract() == 0.0 && f.abs() < 1e15 {
        format!("{}", f as i64)
    } else {
        format!("{f}")
    }
}

impl RecordSource for ExcelSource {
    fn columns(&self) -> &[String] {
        &self.columns
    }

    fn next_batch(
        &mut self,
        max: usize,
        rejects: &mut Rejects,
    ) -> Result<Vec<SourceRow>, TransferError> {
        let mut out = Vec::with_capacity(max.min(4096));
        while !self.done && out.len() < max {
            match self.rx.recv() {
                Ok(Msg::Row(row, Ok(cells))) => out.push(SourceRow {
                    row,
                    line: None,
                    cells,
                }),
                Ok(Msg::Row(row, Err(m))) => rejects.reject(RowError::new(row, None, m))?,
                Ok(Msg::Failed(e)) => return Err(read_error(e)),
                Err(_) => self.done = true,
            }
        }
        Ok(out)
    }
}
