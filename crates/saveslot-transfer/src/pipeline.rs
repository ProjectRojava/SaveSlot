//! The streaming pipeline (ADR-049 §3): a source sends batches of text cells through a bounded
//! channel to a sink. The file half runs on its own OS thread, so blocking writes and compression
//! never run inside async code; the database half is the caller's future (GPUI's background
//! executor in the app), awaiting `SessionHandle` futures. A slow side stops the other, so memory
//! is bounded by `QUEUE_BATCHES` batches plus one writer buffer, however many rows there are.

use std::future::Future;
use std::io::{self, Write};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::task::{Context, Poll, Wake, Waker};

use futures_channel::{mpsc, oneshot};
use futures_util::StreamExt;
use saveslot_core::{Cell, ColumnMeta, StreamEvent};

use crate::compress::{CompressWriter, Compression};
use crate::error::TransferError;
use crate::format::{ExportOptions, writer};

/// Rows per batch read from a session.
pub const BATCH_ROWS: usize = 5_000;
/// Batches that may wait between the two halves.
pub const QUEUE_BATCHES: usize = 4;

/// Shared between a running transfer and the UI: the cancel flag and the rows done so far.
#[derive(Debug, Clone, Default)]
pub struct Control {
    pub cancel: Arc<AtomicBool>,
    pub rows: Arc<AtomicU64>,
}

impl Control {
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

/// Where rows come from: the column list first, then batches, then `Done` or `Failed`.
pub trait RowSource {
    fn next(&mut self) -> impl Future<Output = StreamEvent> + Send;
}

impl RowSource for saveslot_pg::RowStream {
    fn next(&mut self) -> impl Future<Output = StreamEvent> + Send {
        saveslot_pg::RowStream::next(self)
    }
}

enum Msg {
    Begin(Vec<ColumnMeta>),
    Rows(Vec<Vec<Cell>>),
    Finish,
}

/// The file half: a writer thread fed through the bounded channel. Dropping it unfinished (or
/// `abort`) stops the thread without committing, so the caller's output is discarded.
pub struct FileSink {
    tx: Option<mpsc::Sender<Msg>>,
    done: Option<oneshot::Receiver<Result<(), TransferError>>>,
}

impl FileSink {
    /// Start the writer thread. `out` receives the (compressed) bytes; `commit` is called with it
    /// only after everything was written, and is where a partial file is moved into place.
    pub fn spawn<W, C>(
        out: W,
        options: ExportOptions,
        compression: Compression,
        control: Control,
        commit: C,
    ) -> io::Result<Self>
    where
        W: Write + Send + 'static,
        C: FnOnce(W) -> io::Result<()> + Send + 'static,
    {
        // `channel(n)` holds n + 1 messages with one sender.
        let (tx, rx) = mpsc::channel(QUEUE_BATCHES - 1);
        let (done_tx, done_rx) = oneshot::channel();
        std::thread::Builder::new()
            .name("saveslot-file-writer".into())
            .spawn(move || {
                let r = write_file(rx, out, &options, compression, &control, commit);
                let _ = done_tx.send(r);
            })?;
        Ok(Self {
            tx: Some(tx),
            done: Some(done_rx),
        })
    }

    pub async fn begin(&mut self, columns: Vec<ColumnMeta>) -> Result<(), TransferError> {
        self.send(Msg::Begin(columns)).await
    }

    pub async fn write(&mut self, rows: Vec<Vec<Cell>>) -> Result<(), TransferError> {
        self.send(Msg::Rows(rows)).await
    }

    /// Write the trailer, commit the output and wait for the thread.
    pub async fn finish(mut self) -> Result<(), TransferError> {
        self.send(Msg::Finish).await?;
        self.tx = None;
        self.outcome().await
    }

    /// Stop the thread without committing and wait until it has let go of the output.
    pub async fn abort(mut self) {
        self.tx = None;
        let _ = self.outcome().await;
    }

    async fn send(&mut self, msg: Msg) -> Result<(), TransferError> {
        let Some(tx) = self.tx.as_mut() else {
            return Err(TransferError::Protocol(
                "the file is already finished".into(),
            ));
        };
        let ready = std::future::poll_fn(|cx| tx.poll_ready(cx)).await;
        if ready.and_then(|()| tx.start_send(msg)).is_ok() {
            return Ok(());
        }
        // The thread stopped (a write failed, or it saw the cancel): report why.
        self.tx = None;
        match self.outcome().await {
            Ok(()) => Err(TransferError::Protocol(
                "the file writer stopped early".into(),
            )),
            Err(e) => Err(e),
        }
    }

    async fn outcome(&mut self) -> Result<(), TransferError> {
        match self.done.take() {
            Some(rx) => rx.await.unwrap_or_else(|_| {
                Err(TransferError::Write(io::Error::other(
                    "the file writer thread stopped",
                )))
            }),
            None => Ok(()),
        }
    }
}

fn write_file<W, C>(
    mut rx: mpsc::Receiver<Msg>,
    out: W,
    options: &ExportOptions,
    compression: Compression,
    control: &Control,
    commit: C,
) -> Result<(), TransferError>
where
    W: Write + Send,
    C: FnOnce(W) -> io::Result<()>,
{
    let mut z = CompressWriter::new(out, compression).map_err(TransferError::Write)?;
    // The sender going away without `Finish` means the transfer was abandoned.
    let mut next = || match block_on(rx.next()) {
        None => Err(TransferError::Cancelled),
        Some(_) if control.cancelled() => Err(TransferError::Cancelled),
        Some(m) => Ok(m),
    };
    {
        let columns = match next()? {
            Msg::Begin(columns) => columns,
            Msg::Rows(_) => {
                return Err(TransferError::Protocol(
                    "rows arrived before the columns".into(),
                ));
            }
            Msg::Finish => {
                return Err(TransferError::Protocol(
                    "the statement returned no columns".into(),
                ));
            }
        };
        let mut w = writer(&mut z, options);
        w.begin(&columns).map_err(TransferError::Write)?;
        loop {
            match next()? {
                Msg::Rows(rows) => {
                    w.write_rows(&rows).map_err(TransferError::Write)?;
                    control.rows.fetch_add(rows.len() as u64, Ordering::Relaxed);
                }
                Msg::Finish => break,
                Msg::Begin(_) => {
                    return Err(TransferError::Protocol("the columns arrived twice".into()));
                }
            }
        }
        w.finish().map_err(TransferError::Write)?;
    }
    let out = z.finish().map_err(TransferError::Write)?;
    commit(out).map_err(TransferError::Write)
}

/// Stream everything `source` yields into `sink`; returns the rows written. On any failure or a
/// cancel the sink is aborted (nothing is committed) before this returns.
pub async fn export_stream<S: RowSource>(
    source: &mut S,
    mut sink: FileSink,
    control: &Control,
) -> Result<u64, TransferError> {
    match pump(source, &mut sink, control).await {
        Ok(n) => {
            sink.finish().await?;
            Ok(n)
        }
        Err(e) => {
            sink.abort().await;
            Err(e)
        }
    }
}

async fn pump<S: RowSource>(
    source: &mut S,
    sink: &mut FileSink,
    control: &Control,
) -> Result<u64, TransferError> {
    let mut began = false;
    let mut rows = 0u64;
    loop {
        if control.cancelled() {
            return Err(TransferError::Cancelled);
        }
        match source.next().await {
            StreamEvent::Columns(columns) => {
                sink.begin(columns).await?;
                began = true;
            }
            StreamEvent::Rows(batch) => {
                if !began {
                    return Err(TransferError::Protocol(
                        "rows arrived before the columns".into(),
                    ));
                }
                rows += batch.len() as u64;
                sink.write(batch).await?;
            }
            StreamEvent::Done if began => return Ok(rows),
            StreamEvent::Done => {
                return Err(TransferError::Protocol(
                    "the statement returned no columns".into(),
                ));
            }
            // A cancel reaches the stream as 57014 from the server: report the user's cancel.
            StreamEvent::Failed(_) if control.cancelled() => return Err(TransferError::Cancelled),
            StreamEvent::Failed(e) => return Err(TransferError::Source(e)),
        }
    }
}

/// Drive a future to completion on the current thread (the writer thread's receive). Parks
/// between wake-ups; no runtime is involved.
fn block_on<F: Future>(f: F) -> F::Output {
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(v) = Pin::as_mut(&mut f).poll(&mut cx) {
            return v;
        }
        std::thread::park();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::time::Duration;

    use saveslot_core::CoreError;

    use super::*;

    fn meta(n: usize) -> Vec<ColumnMeta> {
        (0..n)
            .map(|i| ColumnMeta {
                name: format!("c{i}"),
                type_oid: 0,
                type_name: Some("text".into()),
                origin: None,
            })
            .collect()
    }

    fn batch(from: u64, n: u64) -> Vec<Vec<Cell>> {
        (from..from + n)
            .map(|i| vec![Cell::text(i.to_string())])
            .collect()
    }

    /// A scripted source that counts the rows it handed out.
    struct Script {
        events: VecDeque<StreamEvent>,
        produced: Arc<AtomicU64>,
        on_next: Box<dyn FnMut(u64) + Send>,
    }

    impl Script {
        fn rows(batches: u64, per: u64) -> Self {
            let mut events = VecDeque::from([StreamEvent::Columns(meta(1))]);
            for b in 0..batches {
                events.push_back(StreamEvent::Rows(batch(b * per, per)));
            }
            events.push_back(StreamEvent::Done);
            Self {
                events,
                produced: Arc::default(),
                on_next: Box::new(|_| {}),
            }
        }
    }

    impl RowSource for Script {
        fn next(&mut self) -> impl Future<Output = StreamEvent> + Send {
            let e = self.events.pop_front().unwrap_or(StreamEvent::Done);
            if let StreamEvent::Rows(r) = &e {
                self.produced.fetch_add(r.len() as u64, Ordering::SeqCst);
            }
            (self.on_next)(self.produced.load(Ordering::SeqCst));
            std::future::ready(e)
        }
    }

    /// Output that records what was written, can be slow, can fail, and says whether it was
    /// committed or dropped.
    #[derive(Clone, Default)]
    struct Probe {
        bytes: Arc<Mutex<Vec<u8>>>,
        lines: Arc<AtomicU64>,
        delay: Duration,
        fail_after_lines: Option<u64>,
        committed: Arc<AtomicBool>,
    }

    impl Write for Probe {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let lines = self.lines.load(Ordering::SeqCst);
            if self.fail_after_lines.is_some_and(|n| lines >= n) {
                return Err(io::Error::other("disk full"));
            }
            std::thread::sleep(self.delay);
            self.bytes.lock().unwrap().extend_from_slice(buf);
            let nl = buf.iter().filter(|b| **b == b'\n').count() as u64;
            self.lines.fetch_add(nl, Ordering::SeqCst);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn sink(p: &Probe, ctl: &Control, c: Compression) -> FileSink {
        let committed = p.committed.clone();
        FileSink::spawn(
            p.clone(),
            ExportOptions::default(),
            c,
            ctl.clone(),
            move |_| {
                committed.store(true, Ordering::SeqCst);
                Ok(())
            },
        )
        .unwrap()
    }

    #[test]
    fn rows_stream_into_the_file_and_it_is_committed() {
        let p = Probe::default();
        let ctl = Control::default();
        let mut src = Script::rows(3, 4);
        let n = block_on(export_stream(
            &mut src,
            sink(&p, &ctl, Compression::None),
            &ctl,
        ))
        .unwrap();
        assert_eq!(n, 12);
        assert_eq!(ctl.rows.load(Ordering::SeqCst), 12);
        let text = String::from_utf8(p.bytes.lock().unwrap().clone()).unwrap();
        assert_eq!(text.lines().count(), 13);
        assert!(text.starts_with("c0\n0\n1\n"));
        assert!(p.committed.load(Ordering::SeqCst));
    }

    #[test]
    fn a_slow_writer_holds_the_source_back() {
        let per = 10u64;
        let p = Probe {
            delay: Duration::from_micros(300),
            ..Default::default()
        };
        let ctl = Control::default();
        let mut src = Script::rows(100, per);
        let (lines, lag) = (p.lines.clone(), Arc::new(AtomicU64::new(0)));
        let lag2 = lag.clone();
        src.on_next = Box::new(move |produced| {
            let written = lines.load(Ordering::SeqCst).saturating_sub(1);
            lag2.fetch_max(produced.saturating_sub(written), Ordering::SeqCst);
        });
        block_on(export_stream(
            &mut src,
            sink(&p, &ctl, Compression::None),
            &ctl,
        ))
        .unwrap();
        let max = lag.load(Ordering::SeqCst);
        // Queued batches, the one being written and the one just produced.
        assert!(
            max <= (QUEUE_BATCHES as u64 + 2) * per,
            "the source ran {max} rows ahead"
        );
        assert!(max >= per, "the source did run ahead of the writer ({max})");
    }

    #[test]
    fn cancel_stops_both_halves_and_nothing_is_committed() {
        let p = Probe {
            delay: Duration::from_micros(200),
            ..Default::default()
        };
        let ctl = Control::default();
        let mut src = Script::rows(1000, 10);
        let cancel = ctl.cancel.clone();
        src.on_next = Box::new(move |produced| {
            if produced >= 200 {
                cancel.store(true, Ordering::SeqCst);
            }
        });
        let e = block_on(export_stream(
            &mut src,
            sink(&p, &ctl, Compression::None),
            &ctl,
        ))
        .unwrap_err();
        assert!(matches!(e, TransferError::Cancelled), "{e:?}");
        assert!(!p.committed.load(Ordering::SeqCst));
        assert!(src.produced.load(Ordering::SeqCst) < 10_000);
    }

    #[test]
    fn a_write_failure_stops_the_source_with_the_write_error() {
        let p = Probe {
            fail_after_lines: Some(50),
            ..Default::default()
        };
        let ctl = Control::default();
        let mut src = Script::rows(1000, 10);
        let e = block_on(export_stream(
            &mut src,
            sink(&p, &ctl, Compression::None),
            &ctl,
        ))
        .unwrap_err();
        assert!(
            matches!(&e, TransferError::Write(io) if io.to_string() == "disk full"),
            "{e:?}"
        );
        assert!(!p.committed.load(Ordering::SeqCst));
        assert!(
            src.produced.load(Ordering::SeqCst) < 10_000,
            "the source stopped early"
        );
    }

    #[test]
    fn a_source_failure_is_reported_and_nothing_is_committed() {
        let p = Probe::default();
        let ctl = Control::default();
        let mut src = Script::rows(2, 3);
        src.events
            .insert(2, StreamEvent::Failed(CoreError::SessionClosed));
        let e = block_on(export_stream(
            &mut src,
            sink(&p, &ctl, Compression::None),
            &ctl,
        ))
        .unwrap_err();
        assert!(
            matches!(e, TransferError::Source(CoreError::SessionClosed)),
            "{e:?}"
        );
        assert!(!p.committed.load(Ordering::SeqCst));

        let mut empty = Script::rows(0, 0);
        empty.events.pop_front();
        let e = block_on(export_stream(
            &mut empty,
            sink(&p, &ctl, Compression::None),
            &ctl,
        ))
        .unwrap_err();
        assert!(matches!(e, TransferError::Protocol(_)), "{e:?}");
    }

    #[test]
    fn compressed_output_decompresses_to_the_same_rows() {
        for c in [Compression::Gzip, Compression::Zstd] {
            let p = Probe::default();
            let ctl = Control::default();
            block_on(export_stream(
                &mut Script::rows(5, 100),
                sink(&p, &ctl, c),
                &ctl,
            ))
            .unwrap();
            let packed = p.bytes.lock().unwrap().clone();
            let mut text = String::new();
            io::Read::read_to_string(
                &mut crate::compress::decompress(&packed[..], c).unwrap(),
                &mut text,
            )
            .unwrap();
            assert_eq!(text.lines().count(), 501, "{c:?}");
        }
    }
}
