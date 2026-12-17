//! The session side of operation timings (ADR-079, ADR-080): what a handle says about its
//! operations, the mark an actor sets when it starts on a command, and the timer that reports one
//! operation to the runtime's sink exactly once.

use std::sync::{Arc, OnceLock};
use std::time::{Instant, SystemTime};

use saveslot_core::timing::{ActionTag, OpKind, OpRecord, first_keyword};

/// Receives one record per finished operation, on whichever thread finished it. Keep it cheap: it
/// runs on the driver runtime and the SQLite threads.
pub type TimingSink = Arc<dyn Fn(OpRecord) + Send + Sync>;

/// Set by the session actor when it takes a command off its queue. An operation is timed from its
/// first command's mark, so time spent waiting behind other commands is not counted (ADR-080):
/// pages requested together would otherwise each include the others' work.
pub(crate) type Mark = Arc<OnceLock<Instant>>;

/// Called by every actor as it dequeues a command.
pub(crate) fn mark_started(mark: &Option<Mark>) {
    if let Some(m) = mark {
        m.get_or_init(Instant::now);
    }
}

/// What a [`SessionHandle`](crate::SessionHandle) clone reports about its operations.
#[derive(Clone, Default)]
pub(crate) struct Timing {
    pub(crate) sink: Option<TimingSink>,
    pub(crate) connection: Arc<str>,
    /// Set by [`labelled`](crate::SessionHandle::labelled): overrides the kind taken from the command.
    pub(crate) label: Option<(OpKind, Option<Arc<str>>)>,
    pub(crate) background: bool,
    /// Set by [`in_action`](crate::SessionHandle::in_action).
    pub(crate) action: Option<ActionTag>,
    /// Set by [`step`](crate::SessionHandle::step): what the operations did, in words.
    pub(crate) step: Option<Arc<str>>,
    /// Shared by the commands of an [`untimed`](crate::SessionHandle::untimed) clone, so the
    /// operation timed around them starts with the first.
    pub(crate) mark: Option<Mark>,
}

impl Timing {
    /// A timer for one operation, or `None` when nobody listens. `sql` gives the target of an
    /// unlabelled operation: its first keyword only, never values. `mark` is the start mark of
    /// the operation's commands.
    pub(crate) fn start(&self, default: OpKind, sql: Option<&str>, mark: Mark) -> Option<Timer> {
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
            action: self.action.clone(),
            step: self.step.clone(),
            called: Instant::now(),
            mark,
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
    action: Option<ActionTag>,
    step: Option<Arc<str>>,
    /// When the caller asked: the start of an operation whose command never ran (or that sends
    /// no command, like a connect).
    called: Instant,
    mark: Mark,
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
        let started = self.mark.get().copied().unwrap_or(self.called);
        (self.sink)(OpRecord {
            kind: self.kind,
            connection: self.connection.clone(),
            target: self.target.clone(),
            finished: SystemTime::now(),
            elapsed: started.elapsed(),
            ok,
            background: self.background,
            action: self.action.clone(),
            step: self.step.clone(),
        });
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        self.report(false);
    }
}
