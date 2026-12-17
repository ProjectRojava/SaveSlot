//! The session side of operation timings (ADR-079): what a handle says about its operations, and
//! the timer that reports one operation to the runtime's sink exactly once.

use std::sync::Arc;
use std::time::{Instant, SystemTime};

use saveslot_core::timing::{OpKind, OpRecord, first_keyword};

/// Receives one record per finished operation, on whichever thread finished it. Keep it cheap: it
/// runs on the driver runtime and the SQLite threads.
pub type TimingSink = Arc<dyn Fn(OpRecord) + Send + Sync>;

/// What a [`SessionHandle`](crate::SessionHandle) clone reports about its operations.
#[derive(Clone, Default)]
pub(crate) struct Timing {
    pub(crate) sink: Option<TimingSink>,
    pub(crate) connection: Arc<str>,
    /// Set by [`labelled`](crate::SessionHandle::labelled): overrides the kind taken from the command.
    pub(crate) label: Option<(OpKind, Option<Arc<str>>)>,
    pub(crate) background: bool,
}

impl Timing {
    /// A timer for one operation, or `None` when nobody listens. `sql` gives the target of an
    /// unlabelled operation: its first keyword only, never values.
    pub(crate) fn start(&self, default: OpKind, sql: Option<&str>) -> Option<Timer> {
        let sink = self.sink.clone()?;
        let (kind, target) = match &self.label {
            Some((kind, target)) => (*kind, target.clone()),
            None => (default, sql.and_then(first_keyword).map(Arc::from)),
        };
        Some(Timer {
            sink,
            kind,
            connection: self.connection.clone(),
            target,
            background: self.background || kind == OpKind::Ping,
            started: Instant::now(),
            done: false,
        })
    }
}

/// Reports once: on [`finish`](Self::finish), or as failed when dropped first (a cancelled call or
/// a stream let go before its end).
pub(crate) struct Timer {
    sink: TimingSink,
    kind: OpKind,
    connection: Arc<str>,
    target: Option<Arc<str>>,
    background: bool,
    started: Instant,
    done: bool,
}

impl Timer {
    pub(crate) fn finish(mut self, ok: bool) {
        self.report(ok);
    }

    fn report(&mut self, ok: bool) {
        if std::mem::replace(&mut self.done, true) {
            return;
        }
        (self.sink)(OpRecord {
            kind: self.kind,
            connection: self.connection.clone(),
            target: self.target.clone(),
            finished: SystemTime::now(),
            elapsed: self.started.elapsed(),
            ok,
            background: self.background,
        });
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        self.report(false);
    }
}
