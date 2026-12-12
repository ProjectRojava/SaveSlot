//! Copying between sessions (Phase 13f, ADR-049 §3): rows stream from a query on one session
//! straight into a [`Loader`] on another. Both halves are async: the source session's stream
//! already buffers a couple of batches ahead (its channel), so the source reads while the target
//! loads, and memory stays at a few batches whatever the row count. Bad rows follow the error
//! policy as in an import, numbered by their position in the source result.

use std::sync::atomic::Ordering;
use std::time::Instant;

use saveslot_core::{Cell, StreamEvent};
use saveslot_pg::Loader;

use crate::error::TransferError;
use crate::format::{CsvOptions, CsvWriter, RowWriter};
use crate::import::ImportSummary;
use crate::pipeline::{Control, RowSource};
use crate::policy::{ErrorPolicy, Rejects, RowError};

/// Stream every row of `source` into `loader`, whose target columns are in the source's column
/// order and count. On a failure or a cancel the loader is dropped, which rolls back what was not
/// committed.
pub async fn copy_stream<S: RowSource>(
    source: &mut S,
    loader: Loader,
    width: usize,
    policy: ErrorPolicy,
    control: &Control,
) -> Result<ImportSummary, TransferError> {
    let started = Instant::now();
    let stop = matches!(policy, ErrorPolicy::Stop);
    let mut rejects = Rejects::new(policy).map_err(TransferError::Write)?;
    let mut loader = Some(loader);
    let result = async {
        let (mut loaded, mut seen) = (0u64, 0u64);
        loop {
            if control.cancelled() {
                return Err(TransferError::Cancelled);
            }
            match source.next().await {
                StreamEvent::Columns(cols) if cols.len() != width => {
                    return Err(TransferError::Protocol(format!(
                        "the source has {} columns, the target {width}",
                        cols.len()
                    )));
                }
                StreamEvent::Columns(_) => {}
                StreamEvent::Rows(rows) => {
                    let first = seen;
                    seen += rows.len() as u64;
                    let l = loader.as_mut().ok_or(TransferError::Cancelled)?;
                    let report = match l.batch(rows.clone(), stop).await {
                        Ok(r) => r,
                        Err(_) if control.cancelled() => return Err(TransferError::Cancelled),
                        Err(e) => return Err(TransferError::Source(e)),
                    };
                    loaded += report.loaded;
                    control.rows.fetch_add(report.loaded, Ordering::Relaxed);
                    for f in report.failed {
                        let message = format!("{} ({})", f.error.message, f.error.sqlstate);
                        let mut e = RowError::new(first + f.index as u64 + 1, None, message);
                        if let Some(row) = rows.get(f.index) {
                            e = e.with_raw(raw(row));
                        }
                        rejects.reject(e)?;
                    }
                }
                StreamEvent::Done => return Ok(loaded),
                // A cancel reaches the stream as 57014 from the server: report the user's cancel.
                StreamEvent::Failed(_) if control.cancelled() => {
                    return Err(TransferError::Cancelled);
                }
                StreamEvent::Failed(e) => return Err(TransferError::Source(e)),
            }
        }
    }
    .await;
    let loaded = match result {
        Ok(n) => n,
        Err(e) => {
            drop(loader.take());
            return Err(e);
        }
    };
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

/// A row as CSV text, for the rejects file.
fn raw(row: &[Cell]) -> Vec<u8> {
    let mut w = CsvWriter::new(
        Vec::new(),
        CsvOptions {
            header: false,
            ..CsvOptions::default()
        },
    );
    let _ = w.write_rows(&[row.to_vec()]);
    let mut out = w.into_inner();
    while matches!(out.last(), Some(b'\n' | b'\r')) {
        out.pop();
    }
    out
}
