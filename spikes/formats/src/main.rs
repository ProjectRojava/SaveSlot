//! Spike S18. Usage: `saveslot-spike-formats <mode> <rows|path> [path]`, one mode per process so the
//! peak RSS (VmHWM) printed at the end belongs to that mode alone.

use std::time::Instant;

fn peak_rss_mb() -> f64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    s.lines()
        .find(|l| l.starts_with("VmHWM:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse::<f64>().ok())
        .map(|kb| kb / 1024.0)
        .unwrap_or(0.0)
}

fn file_mb(p: &str) -> f64 {
    std::fs::metadata(p)
        .map(|m| m.len() as f64 / 1e6)
        .unwrap_or(0.0)
}

fn name(i: u64) -> String {
    if i % 1000 == 0 {
        format!("name, \"{i}\"\nline ü")
    } else {
        format!("name {i}")
    }
}

#[cfg(feature = "xlsx-write")]
fn write_xlsx(n: u64, path: &str, constant_memory: bool) {
    use rust_xlsxwriter::{ExcelDateTime, Format, Workbook};
    let mut wb = Workbook::new();
    let date = Format::new().set_num_format("yyyy-mm-dd hh:mm:ss");
    let bold = Format::new().set_bold();
    let ws = if constant_memory {
        wb.add_worksheet_with_constant_memory()
    } else {
        Ok(wb.add_worksheet())
    }
    .unwrap();
    // Merged group header over the first two columns, then the real header row.
    ws.merge_range(0, 0, 0, 1, "Identity", &bold).unwrap();
    for (c, h) in ["id", "name", "amount", "at", "flag", "note"]
        .iter()
        .enumerate()
    {
        ws.write_string_with_format(1, c as u16, *h, &bold).unwrap();
    }
    let base = ExcelDateTime::from_ymd(2026, 1, 1).unwrap();
    for i in 0..n {
        let r = (i + 2) as u32;
        ws.write_number(r, 0, i as f64).unwrap();
        ws.write_string(r, 1, name(i)).unwrap();
        ws.write_number(r, 2, (i % 100_000) as f64 + (i % 100) as f64 / 100.0)
            .unwrap();
        let _ = base; // a datetime per row: serial date with a fraction of a day
        ws.write_number_with_format(r, 3, 46023.0 + (i % 86_400) as f64 / 86_400.0, &date)
            .unwrap();
        ws.write_boolean(r, 4, i % 2 == 0).unwrap();
        if i % 7 != 0 {
            ws.write_string(r, 5, "lorem ipsum dolor").unwrap();
        }
    }
    wb.save(path).unwrap();
}

#[cfg(feature = "xlsx-read")]
fn read_xlsx(path: &str) {
    use calamine::{Data, Reader, Xlsx, open_workbook};
    let mut wb: Xlsx<_> = open_workbook(path).unwrap();
    let sheet = wb.sheet_names()[0].clone();
    let range = wb.worksheet_range(&sheet).unwrap();
    let (rows, cols) = range.get_size();
    let mut dates = 0u64;
    let mut sample = None;
    for row in range.rows().skip(2) {
        if let Some(Data::DateTime(dt)) = row.get(3) {
            dates += 1;
            if sample.is_none() {
                sample = Some(format!("{dt:?} -> {:?}", dt.as_datetime()));
            }
        }
    }
    println!(
        "range {rows}x{cols}, datetime cells {dates}, first: {}",
        sample.unwrap_or_default()
    );
    println!(
        "header row 0: {:?}",
        range.rows().next().map(|r| r.to_vec())
    );
}

#[cfg(feature = "xlsx-read")]
fn merged_xlsx(path: &str) {
    use calamine::{Reader, Xlsx, open_workbook};
    let mut wb: Xlsx<_> = open_workbook(path).unwrap();
    let sheet = wb.sheet_names()[0].clone();
    println!("merged regions: {:?}", wb.merge_cells_by_sheet_name(&sheet));
}

#[cfg(feature = "xlsx-read")]
fn stream_xlsx(path: &str) {
    use calamine::{Reader, Xlsx, open_workbook};
    let mut wb: Xlsx<_> = open_workbook(path).unwrap();
    let sheet = wb.sheet_names()[0].clone();
    let mut cells = wb.worksheet_cells_reader(&sheet).unwrap();
    let mut n = 0u64;
    let mut last_row = 0;
    while let Some(c) = cells.next_cell().unwrap() {
        n += 1;
        last_row = c.get_position().0;
    }
    println!("streamed {n} cells, last row {last_row}");
}

#[cfg(feature = "parquet")]
fn write_parquet(n: u64, path: &str) {
    use arrow_array::RecordBatch;
    use arrow_array::builder::{
        BooleanBuilder, Decimal128Builder, Int64Builder, StringBuilder, TimestampMicrosecondBuilder,
    };
    use arrow_schema::{DataType, Field, Schema, TimeUnit};
    use parquet::arrow::ArrowWriter;
    use parquet::basic::{Compression, ZstdLevel};
    use parquet::file::properties::WriterProperties;
    use std::sync::Arc;

    let schema = Arc::new(Schema::new(vec![
        Field::new("id", DataType::Int64, false),
        Field::new("name", DataType::Utf8, false),
        Field::new("amount", DataType::Decimal128(12, 2), true),
        Field::new(
            "at",
            DataType::Timestamp(TimeUnit::Microsecond, Some("UTC".into())),
            true,
        ),
        Field::new("flag", DataType::Boolean, true),
        Field::new("note", DataType::Utf8, true),
    ]));
    let props = WriterProperties::builder()
        .set_dictionary_enabled(true)
        .set_compression(Compression::ZSTD(ZstdLevel::default()))
        .build();
    let f = std::fs::File::create(path).unwrap();
    let mut w = ArrowWriter::try_new(f, schema.clone(), Some(props)).unwrap();
    let batch = 5_000u64;
    let mut i = 0;
    while i < n {
        let end = (i + batch).min(n);
        let (mut id, mut nm, mut am, mut at, mut fl, mut no) = (
            Int64Builder::new(),
            StringBuilder::new(),
            Decimal128Builder::new()
                .with_precision_and_scale(12, 2)
                .unwrap(),
            TimestampMicrosecondBuilder::new().with_timezone("UTC"),
            BooleanBuilder::new(),
            StringBuilder::new(),
        );
        for j in i..end {
            id.append_value(j as i64);
            nm.append_value(name(j));
            if j % 7 == 0 {
                am.append_null()
            } else {
                am.append_value(((j % 100_000) * 100 + j % 100) as i128)
            }
            at.append_value(1_767_225_600_000_000 + (j % 86_400) as i64 * 1_000_000);
            fl.append_value(j % 2 == 0);
            if j % 7 == 0 {
                no.append_null()
            } else {
                no.append_value("lorem ipsum dolor")
            }
        }
        let rb = RecordBatch::try_new(
            schema.clone(),
            vec![
                Arc::new(id.finish()),
                Arc::new(nm.finish()),
                Arc::new(am.finish()),
                Arc::new(at.finish()),
                Arc::new(fl.finish()),
                Arc::new(no.finish()),
            ],
        )
        .unwrap();
        w.write(&rb).unwrap();
        i = end;
    }
    w.close().unwrap();
}

#[cfg(feature = "parquet")]
fn read_parquet(path: &str) {
    use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
    let f = std::fs::File::open(path).unwrap();
    let b = ParquetRecordBatchReaderBuilder::try_new(f).unwrap();
    println!(
        "schema: {}",
        b.schema()
            .fields()
            .iter()
            .map(|f| format!("{}:{}", f.name(), f.data_type()))
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!("row groups: {}", b.metadata().num_row_groups());
    let r = b.with_batch_size(5_000).build().unwrap();
    let mut rows = 0;
    for rb in r {
        rows += rb.unwrap().num_rows();
    }
    println!("read {rows} rows");
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mode = a.get(1).map(String::as_str).unwrap_or("");
    let t = Instant::now();
    let out = a.get(3).cloned().unwrap_or_default();
    match mode {
        #[cfg(feature = "xlsx-write")]
        "write-xlsx" | "write-xlsx-mem" => {
            write_xlsx(a[2].parse().unwrap(), &out, mode == "write-xlsx")
        }
        #[cfg(feature = "xlsx-read")]
        "read-xlsx" => read_xlsx(&a[2]),
        #[cfg(feature = "xlsx-read")]
        "stream-xlsx" => stream_xlsx(&a[2]),
        #[cfg(feature = "xlsx-read")]
        "merged-xlsx" => merged_xlsx(&a[2]),
        #[cfg(feature = "parquet")]
        "write-parquet" => write_parquet(a[2].parse().unwrap(), &out),
        #[cfg(feature = "parquet")]
        "read-parquet" => read_parquet(&a[2]),
        _ => {
            println!("base");
            return;
        }
    }
    let f = if out.is_empty() {
        a.get(2).cloned().unwrap_or_default()
    } else {
        out
    };
    println!(
        "{mode}: {:.2} s, peak RSS {:.0} MB, file {:.1} MB",
        t.elapsed().as_secs_f64(),
        peak_rss_mb(),
        file_mb(&f)
    );
}
