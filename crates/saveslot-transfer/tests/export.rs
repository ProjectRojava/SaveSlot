//! The export pipeline on every engine (SQLite always; PostgreSQL and CockroachDB when their test
//! URLs are set): a statement streams from a real session into a compressed file, and a cancel
//! stops a running statement without leaving a file.

use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use saveslot_conformance::{block_on, targets};
use saveslot_core::Cell;
use saveslot_transfer::compress::decompress;
use saveslot_transfer::{
    BATCH_ROWS, Compression, Control, CsvReadOptions, CsvReader, ErrorPolicy, ExportOptions,
    FileSink, Rejects, TransferError, export_stream,
};

/// A file sink whose commit renames `<path>.partial` to `path`, as the app's does.
fn file_sink(path: &Path, c: Compression, control: &Control) -> FileSink {
    let partial = path.with_extension("partial");
    let file = std::fs::File::create(&partial).unwrap();
    let target = path.to_owned();
    FileSink::spawn(
        file,
        ExportOptions::default(),
        c,
        control.clone(),
        move |f| {
            f.sync_all()?;
            std::fs::rename(&partial, &target)
        },
    )
    .unwrap()
}

#[test]
fn a_statement_exports_through_the_pipeline_into_a_compressed_file() {
    for t in targets() {
        let s = t.connect();
        let table = "phase13b_export";
        t.create_fixture(&s, table);
        let dir = tempfile::tempdir().unwrap();
        for c in [Compression::Gzip, Compression::Zstd] {
            let path = dir.path().join(format!("out.csv{}", c.suffix()));
            let control = Control::default();
            let sql = format!("SELECT id, name, qty FROM {table} ORDER BY id");
            let n = block_on(async {
                let mut stream = s.stream(&sql, vec![], BATCH_ROWS, false).await.unwrap();
                export_stream(&mut stream, file_sink(&path, c, &control), &control).await
            })
            .unwrap_or_else(|e| panic!("{}: {e}", t.name()));
            assert_eq!(n, 3, "{}", t.name());
            assert_eq!(control.rows.load(Ordering::SeqCst), 3);

            let mut packed = Vec::new();
            std::fs::File::open(&path)
                .unwrap()
                .read_to_end(&mut packed)
                .unwrap();
            let mut r = CsvReader::new(
                decompress(&packed[..], c).unwrap(),
                CsvReadOptions::default(),
            )
            .unwrap();
            assert_eq!(r.header().unwrap().unwrap(), ["id", "name", "qty"]);
            let mut rejects = Rejects::new(ErrorPolicy::Stop).unwrap();
            let rows = r.read_rows(100, 3, &mut rejects).unwrap();
            let want: Vec<Vec<Cell>> = vec![
                vec![Cell::text("1"), Cell::text("a"), Cell::text("10")],
                vec![Cell::text("2"), Cell::text("b"), Cell::text("20")],
                vec![Cell::text("3"), Cell::text("c"), Cell::Null],
            ];
            assert_eq!(rows, want, "{} {c:?}", t.name());
        }
        t.drop_table(&s, table);
        s.close();
    }
}

#[test]
fn cancelling_a_running_statement_ends_the_export_without_a_file() {
    for t in targets() {
        let s = t.connect();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("never.csv");
        let control = Control::default();
        let (cancel, s2, rt) = (control.cancel.clone(), s.clone(), t.rt.clone());
        let started = Arc::new(AtomicBool::new(false));
        let started2 = started.clone();
        let canceller = std::thread::spawn(move || {
            while !started2.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(10));
            }
            std::thread::sleep(Duration::from_millis(300));
            cancel.store(true, Ordering::SeqCst);
            block_on(s2.cancel_until_idle(&rt, Duration::from_secs(10))).ok();
        });
        let r = block_on(async {
            let mut stream = s
                .stream(t.endless_query(), vec![], BATCH_ROWS, false)
                .await
                .unwrap();
            started.store(true, Ordering::SeqCst);
            export_stream(
                &mut stream,
                file_sink(&path, Compression::None, &control),
                &control,
            )
            .await
        });
        canceller.join().unwrap();
        assert!(
            matches!(r, Err(TransferError::Cancelled)),
            "{}: {r:?}",
            t.name()
        );
        assert!(!path.exists(), "{}: no file is left", t.name());
        s.close();
    }
}
