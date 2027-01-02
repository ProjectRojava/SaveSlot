//! Parquet writer (feature `parquet`): one row group per batch, zstd-compressed, typed columns.
//!
//! Column types come from the source column's type: booleans, integers, floats, dates and
//! timestamps (microseconds; `timestamptz` normalised to UTC) and binary keep their types. Exact
//! decimals stay strings, because Parquet's decimal needs one precision and scale for the whole
//! column and a `numeric` column has none; everything else is a string too. A value that does not
//! fit its column's type (`infinity` in a timestamp, text in a SQLite `INTEGER` column) stops the
//! export with an error naming the row and column, rather than being dropped.

use std::io::{self, Write};
use std::sync::Arc;

use arrow_array::builder::{
    ArrayBuilder, BinaryBuilder, BooleanBuilder, Date32Builder, Float64Builder, Int64Builder,
    StringBuilder, TimestampMicrosecondBuilder,
};
use arrow_array::{ArrayRef, RecordBatch};
use arrow_schema::{DataType, Field, Schema, SchemaRef, TimeUnit};
use chrono::NaiveDate;
use parquet::arrow::ArrowWriter;
use parquet::basic::{Compression, ZstdLevel};
use parquet::file::properties::WriterProperties;
use saveslot_core::value::{self, Scalar, TypeCategory, Value};
use saveslot_core::{Cell, ColumnMeta, EngineKind, dialect_for};

use super::RowWriter;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Bool,
    Int,
    Float,
    Date,
    Timestamp,
    TimestampUtc,
    Bytes,
    Text,
}

impl Kind {
    fn of(c: TypeCategory) -> Kind {
        match c {
            TypeCategory::Scalar(s) => match s {
                Scalar::Bool => Kind::Bool,
                Scalar::Int => Kind::Int,
                Scalar::Float32 | Scalar::Float64 => Kind::Float,
                Scalar::Date => Kind::Date,
                Scalar::Timestamp => Kind::Timestamp,
                Scalar::TimestampTz => Kind::TimestampUtc,
                Scalar::Bytes => Kind::Bytes,
                _ => Kind::Text,
            },
            _ => Kind::Text,
        }
    }

    fn data_type(self) -> DataType {
        match self {
            Kind::Bool => DataType::Boolean,
            Kind::Int => DataType::Int64,
            Kind::Float => DataType::Float64,
            Kind::Date => DataType::Date32,
            Kind::Timestamp => DataType::Timestamp(TimeUnit::Microsecond, None),
            Kind::TimestampUtc => DataType::Timestamp(TimeUnit::Microsecond, Some("UTC".into())),
            Kind::Bytes => DataType::Binary,
            Kind::Text => DataType::Utf8,
        }
    }

    fn builder(self, rows: usize) -> Box<dyn ArrayBuilder> {
        match self {
            Kind::Bool => Box::new(BooleanBuilder::with_capacity(rows)),
            Kind::Int => Box::new(Int64Builder::with_capacity(rows)),
            Kind::Float => Box::new(Float64Builder::with_capacity(rows)),
            Kind::Date => Box::new(Date32Builder::with_capacity(rows)),
            Kind::Timestamp => Box::new(TimestampMicrosecondBuilder::with_capacity(rows)),
            Kind::TimestampUtc => {
                Box::new(TimestampMicrosecondBuilder::with_capacity(rows).with_timezone("UTC"))
            }
            Kind::Bytes => Box::new(BinaryBuilder::with_capacity(rows, rows * 16)),
            Kind::Text => Box::new(StringBuilder::with_capacity(rows, rows * 16)),
        }
    }
}

fn days(d: NaiveDate) -> Option<i32> {
    let epoch = NaiveDate::from_ymd_opt(1970, 1, 1)?;
    i32::try_from(d.signed_duration_since(epoch).num_days()).ok()
}

/// Append one cell; `false` when the value does not fit the column's type.
fn append(b: &mut dyn ArrayBuilder, kind: Kind, cat: TypeCategory, cell: &Cell) -> bool {
    macro_rules! downcast {
        ($t:ty) => {
            match b.as_any_mut().downcast_mut::<$t>() {
                Some(b) => b,
                None => return false,
            }
        };
    }
    let text = cell.as_str();
    match kind {
        Kind::Text => {
            downcast!(StringBuilder).append_option(text);
            return true;
        }
        Kind::Bool => {
            let b = downcast!(BooleanBuilder);
            match text.map(|t| value::parse(cat, t)) {
                None => b.append_null(),
                Some(Value::Bool(v)) => b.append_value(v),
                Some(_) => return false,
            }
        }
        Kind::Int => {
            let b = downcast!(Int64Builder);
            match text.map(|t| value::parse(cat, t)) {
                None => b.append_null(),
                Some(Value::Int(v)) => b.append_value(v),
                Some(_) => return false,
            }
        }
        Kind::Float => {
            let b = downcast!(Float64Builder);
            match text.map(|t| value::parse(cat, t)) {
                None => b.append_null(),
                Some(Value::Float(v)) => b.append_value(v),
                Some(Value::Int(v)) => b.append_value(v as f64),
                Some(_) => return false,
            }
        }
        Kind::Date => {
            let b = downcast!(Date32Builder);
            match text.map(|t| value::parse(cat, t)) {
                None => b.append_null(),
                Some(Value::Date(d)) => match days(d) {
                    Some(v) => b.append_value(v),
                    None => return false,
                },
                Some(_) => return false,
            }
        }
        Kind::Timestamp | Kind::TimestampUtc => {
            let b = downcast!(TimestampMicrosecondBuilder);
            let micros = match text.map(|t| value::parse(cat, t)) {
                None => {
                    b.append_null();
                    return true;
                }
                Some(Value::Timestamp(t)) => t.and_utc().timestamp_micros(),
                Some(Value::TimestampTz(t)) => t.timestamp_micros(),
                Some(_) => return false,
            };
            b.append_value(micros);
        }
        Kind::Bytes => {
            let b = downcast!(BinaryBuilder);
            match text.map(|t| value::parse(cat, t)) {
                None => b.append_null(),
                Some(Value::Bytes(v)) => b.append_value(v.as_ref()),
                Some(_) => return false,
            }
        }
    }
    true
}

pub struct ParquetWriter<W: Write + Send> {
    out: Option<W>,
    source: EngineKind,
    writer: Option<ArrowWriter<W>>,
    schema: Option<SchemaRef>,
    kinds: Vec<(Kind, TypeCategory)>,
    names: Vec<String>,
    written: u64,
}

impl<W: Write + Send> ParquetWriter<W> {
    /// `source` is the engine the rows came from: it says how to read their text as typed values.
    pub fn new(out: W, source: EngineKind) -> Self {
        Self {
            out: Some(out),
            source,
            writer: None,
            schema: None,
            kinds: Vec::new(),
            names: Vec::new(),
            written: 0,
        }
    }
}

fn other(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

impl<W: Write + Send> RowWriter for ParquetWriter<W> {
    fn begin(&mut self, columns: &[ColumnMeta]) -> io::Result<()> {
        let d = dialect_for(self.source);
        self.kinds = columns
            .iter()
            .map(|c| {
                let cat = TypeCategory::of_column(d, c);
                (Kind::of(cat), cat)
            })
            .collect();
        self.names = columns.iter().map(|c| c.name.clone()).collect();
        let fields: Vec<Field> = columns
            .iter()
            .zip(&self.kinds)
            .map(|(c, (k, _))| Field::new(c.name.clone(), k.data_type(), true))
            .collect();
        let schema = Arc::new(Schema::new(fields));
        let props = WriterProperties::builder()
            .set_compression(Compression::ZSTD(ZstdLevel::default()))
            .build();
        let out = self
            .out
            .take()
            .ok_or_else(|| io::Error::other("the Parquet file was already started"))?;
        self.writer = Some(ArrowWriter::try_new(out, schema.clone(), Some(props)).map_err(other)?);
        self.schema = Some(schema);
        Ok(())
    }

    fn write_rows(&mut self, rows: &[Vec<Cell>]) -> io::Result<()> {
        let (Some(w), Some(schema)) = (self.writer.as_mut(), self.schema.as_ref()) else {
            return Err(io::Error::other("the Parquet file was not started"));
        };
        let mut builders: Vec<Box<dyn ArrayBuilder>> = self
            .kinds
            .iter()
            .map(|(k, _)| k.builder(rows.len()))
            .collect();
        for (i, r) in rows.iter().enumerate() {
            for (c, ((kind, cat), b)) in self.kinds.iter().zip(builders.iter_mut()).enumerate() {
                let cell = r.get(c).unwrap_or(&Cell::Null);
                if !append(b.as_mut(), *kind, *cat, cell) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "row {}, column {:?}: {:?} does not fit the column's Parquet type ({}); \
                             export as CSV or JSON to keep it as text",
                            self.written + i as u64 + 1,
                            self.names.get(c).map_or("", String::as_str),
                            cell.as_str().unwrap_or(""),
                            kind.data_type()
                        ),
                    ));
                }
            }
        }
        let arrays: Vec<ArrayRef> = builders.iter_mut().map(|b| b.finish()).collect();
        let batch = RecordBatch::try_new(schema.clone(), arrays).map_err(other)?;
        w.write(&batch).map_err(other)?;
        // One row group per batch keeps memory at one batch, whatever the table size.
        w.flush().map_err(other)?;
        self.written += rows.len() as u64;
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        let w = self
            .writer
            .take()
            .ok_or_else(|| io::Error::other("the Parquet file was not started"))?;
        let mut out = w.into_inner().map_err(other)?;
        out.flush()
    }
}

#[cfg(test)]
mod tests {
    use arrow_array::cast::AsArray;
    use arrow_array::types::{Date32Type, Float64Type, Int64Type, TimestampMicrosecondType};
    use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;

    use super::*;
    use crate::format::test_util::{pg_cols, row};

    fn columns() -> Vec<ColumnMeta> {
        pg_cols(&[
            ("b", "bool"),
            ("i", "int8"),
            ("f", "float8"),
            ("n", "numeric"),
            ("d", "date"),
            ("ts", "timestamp"),
            ("tz", "timestamptz"),
            ("by", "bytea"),
            ("t", "text"),
        ])
    }

    #[test]
    fn columns_are_typed_and_read_back_equal() {
        let rows = [
            row(&[
                Some("t"),
                Some("42"),
                Some("1.5"),
                Some("12.50"),
                Some("2026-01-31"),
                Some("2026-01-31 12:34:56"),
                Some("2026-01-31 14:34:56+02"),
                Some("\\x00ff"),
                Some("café"),
            ]),
            row(&[None, None, None, None, None, None, None, None, None]),
        ];
        let mut out = Vec::new();
        {
            let mut w = ParquetWriter::new(&mut out, EngineKind::Postgres);
            w.begin(&columns()).unwrap();
            // Two batches, two row groups.
            w.write_rows(&rows[..1]).unwrap();
            w.write_rows(&rows[1..]).unwrap();
            w.finish().unwrap();
        }
        let b = ParquetRecordBatchReaderBuilder::try_new(bytes::Bytes::from(out)).unwrap();
        let types: Vec<String> = b
            .schema()
            .fields()
            .iter()
            .map(|f| f.data_type().to_string())
            .collect();
        assert_eq!(
            types,
            [
                "Boolean",
                "Int64",
                "Float64",
                "Utf8",
                "Date32",
                "Timestamp(µs)",
                "Timestamp(µs, \"UTC\")",
                "Binary",
                "Utf8"
            ]
        );
        assert_eq!(b.metadata().num_row_groups(), 2);
        let batches: Vec<RecordBatch> = b.build().unwrap().map(Result::unwrap).collect();
        let b0 = &batches[0];
        assert_eq!(b0.num_rows(), 2);
        assert!(b0.column(0).as_boolean().value(0));
        assert_eq!(b0.column(1).as_primitive::<Int64Type>().value(0), 42);
        assert_eq!(b0.column(2).as_primitive::<Float64Type>().value(0), 1.5);
        assert_eq!(b0.column(3).as_string::<i32>().value(0), "12.50");
        assert_eq!(b0.column(4).as_primitive::<Date32Type>().value(0), 20_484);
        let ts = b0
            .column(5)
            .as_primitive::<TimestampMicrosecondType>()
            .value(0);
        let tz = b0
            .column(6)
            .as_primitive::<TimestampMicrosecondType>()
            .value(0);
        // 14:34:56+02 is 12:34:56 UTC: the same instant as the naive timestamp read as UTC.
        assert_eq!(ts, tz);
        assert_eq!(b0.column(7).as_binary::<i32>().value(0), [0x00, 0xff]);
        assert_eq!(b0.column(8).as_string::<i32>().value(0), "café");
        assert!((0..9).all(|c| b0.column(c).is_null(1)));
    }

    #[test]
    fn a_value_that_does_not_fit_stops_the_export_with_its_row_and_column() {
        let mut out = Vec::new();
        let mut w = ParquetWriter::new(&mut out, EngineKind::Postgres);
        w.begin(&pg_cols(&[("ts", "timestamp")])).unwrap();
        w.write_rows(&[row(&[Some("2026-01-01 00:00:00")])])
            .unwrap();
        let e = w.write_rows(&[row(&[Some("infinity")])]).unwrap_err();
        assert!(e.to_string().starts_with("row 2, column \"ts\""), "{e}");
    }

    #[test]
    fn duckdb_columns_are_typed_by_their_type_names() {
        let columns = crate::format::test_util::cols(&[
            ("i", "BIGINT"),
            ("f", "DOUBLE"),
            ("d", "DATE"),
            ("ts", "TIMESTAMP"),
            ("by", "BLOB"),
            ("huge", "HUGEINT"),
            ("list", "INTEGER[]"),
        ]);
        let huge = "170141183460469231731687303715884105727";
        let rows = [row(&[
            Some("42"),
            Some("inf"),
            Some("2026-01-31"),
            Some("2026-01-31 12:34:56"),
            Some("\\x00ff"),
            Some(huge),
            Some("[1, NULL]"),
        ])];
        let mut out = Vec::new();
        {
            let mut w = ParquetWriter::new(&mut out, EngineKind::DuckDb);
            w.begin(&columns).unwrap();
            w.write_rows(&rows).unwrap();
            w.finish().unwrap();
        }
        let b = ParquetRecordBatchReaderBuilder::try_new(bytes::Bytes::from(out)).unwrap();
        let types: Vec<String> = b
            .schema()
            .fields()
            .iter()
            .map(|f| f.data_type().to_string())
            .collect();
        let mut reader = b.build().unwrap();
        let batch = reader.next().unwrap().unwrap();
        assert_eq!(types[0], "Int64");
        assert_eq!(types[1], "Float64");
        assert_eq!(types[2], "Date32");
        assert!(types[3].starts_with("Timestamp"), "{types:?}");
        assert_eq!(types[4], "Binary");
        assert_eq!(&types[5..], ["Utf8", "Utf8"]);
        assert_eq!(
            batch.column(1).as_primitive::<Float64Type>().value(0),
            f64::INFINITY
        );
        assert_eq!(batch.column(5).as_string::<i32>().value(0), huge);
        assert_eq!(batch.column(6).as_string::<i32>().value(0), "[1, NULL]");
    }
}
