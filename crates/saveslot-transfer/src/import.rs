//! The import pipeline (Phase 13e, ADR-049 §3–5): the file half reads, maps and transforms rows
//! on its own thread and hands batches through the bounded channel; the session half loads them
//! with a [`Loader`]. Problems are applied to one [`Rejects`] shared by both halves: rows the
//! reader or a transform cannot use, and rows the server refuses (found row by row under the
//! batch's savepoint). With `ErrorPolicy::Stop` the first one stops the import and the load is
//! rolled back; otherwise bad rows are skipped and the rest load.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_channel::mpsc;
use futures_util::{SinkExt, StreamExt};
use saveslot_core::Cell;
use saveslot_core::load::Transform;
use saveslot_pg::Loader;

use crate::error::TransferError;
use crate::format::{CsvOptions, CsvWriter, RowWriter};
use crate::pipeline::{BATCH_ROWS, Control, QUEUE_BATCHES};
use crate::policy::{ErrorPolicy, Rejects, RowError};
use crate::read::{RecordSource, SourceRow};

/// Where each loaded column's value comes from, in the order of the load's target columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnMap {
    /// Index of the source column.
    pub source: usize,
    pub transform: Transform,
}

/// The outcome of an import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSummary {
    pub loaded: u64,
    pub rejected: u64,
    /// The first rejected rows, for the summary.
    pub errors: Vec<RowError>,
    pub elapsed: Duration,
}

impl ImportSummary {
    /// Rows per second.
    pub fn rate(&self) -> f64 {
        let s = self.elapsed.as_secs_f64();
        if s > 0.0 { self.loaded as f64 / s } else { 0.0 }
    }
}

/// A batch on its way to the session: each row's position in the source and its mapped cells.
type Batch = Vec<(SourceRow, Vec<Cell>)>;

/// Read everything from `source`, map it with `columns` and load it with `loader`. On a failure or
/// a cancel the loader is dropped, which rolls back what was not committed.
pub async fn import_stream(
    source: Box<dyn RecordSource>,
    loader: Loader,
    columns: Vec<ColumnMap>,
    policy: ErrorPolicy,
    control: &Control,
) -> Result<ImportSummary, TransferError> {
    let started = Instant::now();
    let stop = matches!(policy, ErrorPolicy::Stop);
    let rejects = Arc::new(Mutex::new(
        Rejects::new(policy).map_err(TransferError::Write)?,
    ));
    let (tx, mut rx) = mpsc::channel::<Result<Batch, TransferError>>(QUEUE_BATCHES - 1);
    let reader = {
        let (rejects, control) = (rejects.clone(), control.clone());
        std::thread::Builder::new()
            .name("saveslot-import-reader".into())
            .spawn(move || read_file(source, &columns, &rejects, &control, tx))
            .map_err(TransferError::Read)?
    };
    let mut loader = Some(loader);
    let result = async {
        let mut loaded = 0u64;
        while let Some(batch) = rx.next().await {
            if control.cancelled() {
                return Err(TransferError::Cancelled);
            }
            let batch = batch?;
            let (rows, cells): (Vec<SourceRow>, Vec<Vec<Cell>>) = batch.into_iter().unzip();
            let l = loader.as_mut().ok_or(TransferError::Cancelled)?;
            let report = match l.batch(cells, stop).await {
                Ok(r) => r,
                Err(_) if control.cancelled() => return Err(TransferError::Cancelled),
                Err(e) => return Err(TransferError::Source(e)),
            };
            loaded += report.loaded;
            control.rows.fetch_add(report.loaded, Ordering::Relaxed);
            let mut rejects = lock(&rejects);
            for f in report.failed {
                let Some(row) = rows.get(f.index) else {
                    continue;
                };
                let message = format!("{} ({})", f.error.message, f.error.sqlstate);
                rejects.reject(RowError::new(row.row, row.line, message).with_raw(raw(row)))?;
            }
        }
        Ok(loaded)
    }
    .await;
    // Stop the reader before rolling back or committing: dropping the receiver ends its sends.
    drop(rx);
    let _ = reader.join();
    let loaded = match result {
        Ok(n) => n,
        Err(e) => {
            drop(loader.take());
            return Err(e);
        }
    };
    // The reader thread has ended, so this is the only reference left.
    let mut rejects = Arc::try_unwrap(rejects)
        .map_err(|_| TransferError::Protocol("the file reader is still running".into()))?
        .into_inner()
        .unwrap_or_else(|p| p.into_inner());
    rejects.finish()?;
    let l = loader.take().ok_or(TransferError::Cancelled)?;
    if control.cancelled() {
        return Err(TransferError::Cancelled);
    }
    l.finish().await.map_err(TransferError::Source)?;
    Ok(ImportSummary {
        loaded,
        rejected: rejects.count(),
        errors: rejects.logged().to_vec(),
        elapsed: started.elapsed(),
    })
}

fn lock(m: &Mutex<Rejects>) -> std::sync::MutexGuard<'_, Rejects> {
    // A panic elsewhere leaves the counts valid; keep going with them.
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// A row as CSV text, for the rejects file.
fn raw(row: &SourceRow) -> Vec<u8> {
    let mut w = CsvWriter::new(
        Vec::new(),
        CsvOptions {
            header: false,
            ..CsvOptions::default()
        },
    );
    let _ = w.write_rows(std::slice::from_ref(&row.cells));
    let mut out = w.into_inner();
    while matches!(out.last(), Some(b'\n' | b'\r')) {
        out.pop();
    }
    out
}

fn read_file(
    mut source: Box<dyn RecordSource>,
    columns: &[ColumnMap],
    rejects: &Mutex<Rejects>,
    control: &Control,
    mut tx: mpsc::Sender<Result<Batch, TransferError>>,
) {
    let width = source.columns().len();
    if let Some(c) = columns.iter().find(|c| c.source >= width) {
        let _ = block_on(tx.send(Err(TransferError::Protocol(format!(
            "the file has no column {}",
            c.source + 1
        )))));
        return;
    }
    loop {
        if control.cancelled() {
            return;
        }
        let rows = {
            let mut r = lock(rejects);
            source.next_batch(BATCH_ROWS, &mut r)
        };
        let rows = match rows {
            Ok(r) if r.is_empty() => return,
            Ok(r) => r,
            Err(e) => {
                let _ = block_on(tx.send(Err(e)));
                return;
            }
        };
        let mut batch = Vec::with_capacity(rows.len());
        for row in rows {
            match map_row(&row, columns) {
                Ok(cells) => batch.push((row, cells)),
                Err(e) => {
                    if let Err(stop) = lock(rejects).reject(e.with_raw(raw(&row))) {
                        let _ = block_on(tx.send(Err(stop)));
                        return;
                    }
                }
            }
        }
        if block_on(tx.send(Ok(batch))).is_err() {
            return;
        }
    }
}

fn map_row(row: &SourceRow, columns: &[ColumnMap]) -> Result<Vec<Cell>, RowError> {
    columns
        .iter()
        .map(|c| {
            let cell = row.cells.get(c.source).cloned().unwrap_or(Cell::Null);
            c.transform.apply(cell).map_err(|m| {
                RowError::new(row.row, row.line, format!("column {}: {m}", c.source + 1))
            })
        })
        .collect()
}

/// Drive a future on a reader thread (its channel sends).
pub(crate) fn block_on<F: std::future::Future>(f: F) -> F::Output {
    use std::sync::Arc as A;
    use std::task::{Context, Poll, Wake, Waker};
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: A<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(A::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::park();
    }
}
