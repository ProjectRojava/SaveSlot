//! Parquet imports: one record batch at a time through the Arrow reader, each column turned into
//! the text the server would print for the matching SQL type. Timestamps with a time zone are
//! written in UTC with `+00`, binary as `\x…` hex (as SaveSlot shows `bytea`), decimals with their
//! scale. A column of a type SQL has no text for (lists, structs, maps) is refused when the file is
//! opened, naming the column.

use std::fs::File;
use std::path::Path;

use arrow_array::cast::AsArray;
use arrow_array::types::{
    Date32Type, Date64Type, Decimal128Type, Float16Type, Float32Type, Float64Type, Int8Type,
    Int16Type, Int32Type, Int64Type, Time32MillisecondType, Time32SecondType,
    Time64MicrosecondType, Time64NanosecondType, TimestampMicrosecondType,
    TimestampMillisecondType, TimestampNanosecondType, TimestampSecondType, UInt8Type, UInt16Type,
    UInt32Type, UInt64Type,
};
use arrow_array::{Array, ArrowPrimitiveType, RecordBatch};
use arrow_schema::{DataType, TimeUnit};
use chrono::{DateTime, NaiveTime, Utc};
use parquet::arrow::arrow_reader::{ParquetRecordBatchReader, ParquetRecordBatchReaderBuilder};
use saveslot_core::Cell;

use super::{RecordSource, SourceRow};
use crate::error::TransferError;
use crate::pipeline::BATCH_ROWS;
use crate::policy::Rejects;

fn read_error(e: impl std::fmt::Display) -> TransferError {
    TransferError::Read(std::io::Error::other(format!(
        "the Parquet file cannot be read: {e}"
    )))
}

pub struct ParquetSource {
    reader: ParquetRecordBatchReader,
    columns: Vec<String>,
    /// Rows handed out so far.
    row: u64,
}

impl ParquetSource {
    pub fn open(path: &Path) -> Result<Self, TransferError> {
        let file = File::open(path).map_err(TransferError::Read)?;
        let builder = ParquetRecordBatchReaderBuilder::try_new(file).map_err(read_error)?;
        let schema = builder.schema().clone();
        for f in schema.fields() {
            if !supported(f.data_type()) {
                return Err(read_error(format!(
                    "column {} has the type {}, which cannot be imported",
                    f.name(),
                    f.data_type()
                )));
            }
        }
        let columns = schema.fields().iter().map(|f| f.name().clone()).collect();
        let reader = builder
            .with_batch_size(BATCH_ROWS)
            .build()
            .map_err(read_error)?;
        Ok(Self {
            reader,
            columns,
            row: 0,
        })
    }
}

fn supported(t: &DataType) -> bool {
    use DataType::*;
    match t {
        Dictionary(_, v) => supported(v),
        Null | Boolean | Int8 | Int16 | Int32 | Int64 | UInt8 | UInt16 | UInt32 | UInt64
        | Float16 | Float32 | Float64 | Utf8 | LargeUtf8 | Utf8View | Binary | LargeBinary
        | BinaryView | FixedSizeBinary(_) | Date32 | Date64 | Timestamp(..) | Time32(_)
        | Time64(_) | Decimal128(..) => true,
        _ => false,
    }
}

impl RecordSource for ParquetSource {
    fn columns(&self) -> &[String] {
        &self.columns
    }

    fn next_batch(
        &mut self,
        _max: usize,
        _rejects: &mut Rejects,
    ) -> Result<Vec<SourceRow>, TransferError> {
        let Some(batch) = self.reader.next() else {
            return Ok(Vec::new());
        };
        let batch = batch.map_err(read_error)?;
        let columns = text_columns(&batch)?;
        let rows = (0..batch.num_rows())
            .map(|i| {
                self.row += 1;
                SourceRow {
                    row: self.row,
                    line: None,
                    cells: columns
                        .iter()
                        .map(|c| c.get(i).cloned().unwrap_or(Cell::Null))
                        .collect(),
                }
            })
            .collect();
        Ok(rows)
    }
}

/// Every column of `batch` as text cells.
fn text_columns(batch: &RecordBatch) -> Result<Vec<Vec<Cell>>, TransferError> {
    batch
        .columns()
        .iter()
        .map(|a| {
            // Dictionary columns (repeated strings) are expanded first.
            let a = match a.data_type() {
                DataType::Dictionary(_, v) => {
                    arrow_select_take(a.as_ref(), v).map_err(read_error)?
                }
                _ => a.clone(),
            };
            Ok(texts(a.as_ref()))
        })
        .collect()
}

/// A dictionary column's values in row order, by looking each key up.
fn arrow_select_take(
    a: &dyn Array,
    _value_type: &DataType,
) -> Result<arrow_array::ArrayRef, String> {
    let dict = a.as_any_dictionary_opt().ok_or("not a dictionary")?;
    let keys = dict.normalized_keys();
    let values = dict.values();
    let texts = texts(values.as_ref());
    let cells: Vec<Option<String>> = (0..a.len())
        .map(|i| {
            if a.is_null(i) {
                None
            } else {
                keys.get(i)
                    .and_then(|k| texts.get(*k))
                    .and_then(|c| c.as_str().map(str::to_owned))
            }
        })
        .collect();
    Ok(std::sync::Arc::new(arrow_array::StringArray::from(cells)))
}

fn prim<T: ArrowPrimitiveType>(a: &dyn Array, f: impl Fn(T::Native) -> String) -> Vec<Cell> {
    let p = a.as_primitive::<T>();
    (0..p.len())
        .map(|i| {
            if p.is_null(i) {
                Cell::Null
            } else {
                Cell::text(f(p.value(i)))
            }
        })
        .collect()
}

fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(2 + b.len() * 2);
    s.push_str("\\x");
    for x in b {
        s.push_str(&format!("{x:02x}"));
    }
    s
}

fn timestamp(v: i64, unit: TimeUnit, tz: bool) -> String {
    let (secs, nanos) = match unit {
        TimeUnit::Second => (v, 0),
        TimeUnit::Millisecond => (v.div_euclid(1_000), v.rem_euclid(1_000) * 1_000_000),
        TimeUnit::Microsecond => (v.div_euclid(1_000_000), v.rem_euclid(1_000_000) * 1_000),
        TimeUnit::Nanosecond => (v.div_euclid(1_000_000_000), v.rem_euclid(1_000_000_000)),
    };
    match DateTime::<Utc>::from_timestamp(secs, nanos as u32) {
        Some(dt) if tz => dt.format("%Y-%m-%d %H:%M:%S%.f+00").to_string(),
        Some(dt) => dt.naive_utc().format("%Y-%m-%d %H:%M:%S%.f").to_string(),
        None => v.to_string(),
    }
}

fn time(nanos_of_day: i64) -> String {
    let secs = nanos_of_day.div_euclid(1_000_000_000);
    let nanos = nanos_of_day.rem_euclid(1_000_000_000);
    NaiveTime::from_num_seconds_from_midnight_opt(secs as u32, nanos as u32).map_or_else(
        || nanos_of_day.to_string(),
        |t| t.format("%H:%M:%S%.f").to_string(),
    )
}

fn decimal(v: i128, scale: i8) -> String {
    if scale <= 0 {
        let zeros = "0".repeat(scale.unsigned_abs() as usize);
        return if v == 0 {
            "0".into()
        } else {
            format!("{v}{zeros}")
        };
    }
    let s = v.unsigned_abs().to_string();
    let scale = scale as usize;
    let padded = format!("{s:0>width$}", width = scale + 1);
    let (int, frac) = padded.split_at(padded.len() - scale);
    format!("{}{int}.{frac}", if v < 0 { "-" } else { "" })
}

/// One column as text cells.
fn texts(a: &dyn Array) -> Vec<Cell> {
    use DataType::*;
    let opt = |i: usize, f: &dyn Fn(usize) -> String| {
        if a.is_null(i) {
            Cell::Null
        } else {
            Cell::text(f(i))
        }
    };
    match a.data_type() {
        Null => vec![Cell::Null; a.len()],
        Boolean => {
            let b = a.as_boolean();
            (0..a.len())
                .map(|i| opt(i, &|i| b.value(i).to_string()))
                .collect()
        }
        Int8 => prim::<Int8Type>(a, |v| v.to_string()),
        Int16 => prim::<Int16Type>(a, |v| v.to_string()),
        Int32 => prim::<Int32Type>(a, |v| v.to_string()),
        Int64 => prim::<Int64Type>(a, |v| v.to_string()),
        UInt8 => prim::<UInt8Type>(a, |v| v.to_string()),
        UInt16 => prim::<UInt16Type>(a, |v| v.to_string()),
        UInt32 => prim::<UInt32Type>(a, |v| v.to_string()),
        UInt64 => prim::<UInt64Type>(a, |v| v.to_string()),
        Float16 => prim::<Float16Type>(a, |v| v.to_string()),
        Float32 => prim::<Float32Type>(a, |v| v.to_string()),
        Float64 => prim::<Float64Type>(a, |v| v.to_string()),
        Utf8 => {
            let s = a.as_string::<i32>();
            (0..a.len())
                .map(|i| opt(i, &|i| s.value(i).to_owned()))
                .collect()
        }
        LargeUtf8 => {
            let s = a.as_string::<i64>();
            (0..a.len())
                .map(|i| opt(i, &|i| s.value(i).to_owned()))
                .collect()
        }
        Utf8View => {
            let s = a.as_string_view();
            (0..a.len())
                .map(|i| opt(i, &|i| s.value(i).to_owned()))
                .collect()
        }
        Binary => {
            let b = a.as_binary::<i32>();
            (0..a.len()).map(|i| opt(i, &|i| hex(b.value(i)))).collect()
        }
        LargeBinary => {
            let b = a.as_binary::<i64>();
            (0..a.len()).map(|i| opt(i, &|i| hex(b.value(i)))).collect()
        }
        BinaryView => {
            let b = a.as_binary_view();
            (0..a.len()).map(|i| opt(i, &|i| hex(b.value(i)))).collect()
        }
        FixedSizeBinary(_) => {
            let b = a.as_fixed_size_binary();
            (0..a.len()).map(|i| opt(i, &|i| hex(b.value(i)))).collect()
        }
        Date32 => prim::<Date32Type>(a, |v| {
            chrono::NaiveDate::from_num_days_from_ce_opt(v + 719_163)
                .map_or_else(|| v.to_string(), |d| d.format("%Y-%m-%d").to_string())
        }),
        Date64 => prim::<Date64Type>(a, |v| {
            DateTime::<Utc>::from_timestamp_millis(v)
                .map_or_else(|| v.to_string(), |d| d.format("%Y-%m-%d").to_string())
        }),
        Timestamp(unit, tz) => {
            let (unit, tz) = (*unit, tz.is_some());
            match unit {
                TimeUnit::Second => prim::<TimestampSecondType>(a, |v| timestamp(v, unit, tz)),
                TimeUnit::Millisecond => {
                    prim::<TimestampMillisecondType>(a, |v| timestamp(v, unit, tz))
                }
                TimeUnit::Microsecond => {
                    prim::<TimestampMicrosecondType>(a, |v| timestamp(v, unit, tz))
                }
                TimeUnit::Nanosecond => {
                    prim::<TimestampNanosecondType>(a, |v| timestamp(v, unit, tz))
                }
            }
        }
        Time32(TimeUnit::Second) => {
            prim::<Time32SecondType>(a, |v| time(i64::from(v) * 1_000_000_000))
        }
        Time32(_) => prim::<Time32MillisecondType>(a, |v| time(i64::from(v) * 1_000_000)),
        Time64(TimeUnit::Microsecond) => prim::<Time64MicrosecondType>(a, |v| time(v * 1_000)),
        Time64(_) => prim::<Time64NanosecondType>(a, time),
        Decimal128(_, scale) => {
            let scale = *scale;
            prim::<Decimal128Type>(a, |v| decimal(v, scale))
        }
        // Refused when the file is opened (`supported`).
        _ => vec![Cell::Null; a.len()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_print_as_sql_text() {
        assert_eq!(decimal(1250, 2), "12.50");
        assert_eq!(decimal(-5, 3), "-0.005");
        assert_eq!(decimal(7, -2), "700");
        assert_eq!(hex(&[0, 255, 16]), "\\x00ff10");
        assert_eq!(
            timestamp(1_769_862_896_000_000, TimeUnit::Microsecond, true),
            "2026-01-31 12:34:56+00"
        );
        assert_eq!(
            timestamp(-1_500, TimeUnit::Millisecond, false),
            "1969-12-31 23:59:58.500"
        );
        assert_eq!(time(3_723_000_000_000), "01:02:03");
    }
}
