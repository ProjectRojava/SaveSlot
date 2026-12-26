//! Which cancels of a CockroachDB session may still be on their way (ADR-099).
//!
//! CockroachDB closes the cancel connection first and cancels afterwards, on purpose, so the close
//! says nothing about the session. What does: a statement that ended as cancelled used up one
//! request. A request nothing has used up may still stop whatever runs next, so the session runs
//! nothing until [`QUIET`] has passed. Pure bookkeeping; the actor does the waiting.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use saveslot_core::DbError;

/// How long after its connection closed a cancel can still take effect. The longest measured was
/// 30 ms, on a server kept busy by 32 clients.
const QUIET: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(super) struct LateCancels(Mutex<Requests>);

#[derive(Default)]
struct Requests {
    in_flight: usize,
    /// Requests in flight that have already stopped a statement.
    used_in_flight: usize,
    /// Requests whose connection closed and that have stopped nothing yet.
    unused: usize,
    last_closed: Option<Instant>,
    /// The caller stopped waiting for a statement, so the session is idle but the server is not.
    left_running: bool,
}

impl Requests {
    fn quiet_until(&self) -> Option<Instant> {
        self.last_closed
            .filter(|_| self.unused > 0)
            .map(|at| at + QUIET)
    }
}

impl LateCancels {
    fn requests(&self) -> std::sync::MutexGuard<'_, Requests> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Call before sending a request, as its effect can come before its connection closes. `false`:
    /// send none, because the server runs nothing and the request could stop the next statement.
    #[must_use]
    pub(super) fn sending(&self, session_busy: bool, now: Instant) -> bool {
        let mut r = self.requests();
        if !session_busy && !r.left_running {
            return false;
        }
        if r.quiet_until().is_some_and(|until| until <= now) {
            r.unused = 0;
        }
        r.in_flight += 1;
        true
    }

    /// The caller of a statement stopped waiting for it, and the server was not told.
    pub(super) fn statement_left_running(&self) {
        self.requests().left_running = true;
    }

    /// The cancel connection has closed, or failed: the request may have been sent even then.
    pub(super) fn closed(&self, now: Instant) {
        let mut r = self.requests();
        r.in_flight = r.in_flight.saturating_sub(1);
        if r.used_in_flight > 0 {
            r.used_in_flight -= 1;
        } else {
            r.unused += 1;
            r.last_closed = Some(now);
        }
    }

    /// A statement ended with `error`. A server-side `statement_timeout` has the same SQLSTATE as a
    /// cancel but uses none up.
    pub(super) fn statement_failed(&self, error: &DbError) {
        if error.sqlstate != "57014" || error.message.contains("statement timeout") {
            return;
        }
        let mut r = self.requests();
        if r.unused > 0 {
            r.unused -= 1;
        } else if r.used_in_flight < r.in_flight {
            r.used_in_flight += 1;
        }
    }

    /// Call before running the next command: when it may start, if it has to wait. The requests it
    /// waits for are forgotten; a later one is meant for that command.
    pub(super) fn take_quiet_until(&self, now: Instant) -> Option<Instant> {
        let mut r = self.requests();
        let until = r.quiet_until().filter(|until| *until > now);
        r.unused = 0;
        r.left_running = false;
        until
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(message: &str) -> DbError {
        DbError {
            sqlstate: "57014".into(),
            severity: "ERROR".into(),
            message: message.into(),
            detail: None,
            hint: None,
            position: None,
            context: None,
        }
    }

    #[test]
    fn a_cancel_that_stopped_its_statement_delays_nothing() {
        let now = Instant::now();
        // The statement can end before or after the cancel connection closes.
        for closed_first in [true, false] {
            let late = LateCancels::default();
            assert!(late.sending(true, now));
            if closed_first {
                late.closed(now);
            }
            late.statement_failed(&failed("query execution canceled"));
            if !closed_first {
                late.closed(now);
            }
            assert_eq!(late.take_quiet_until(now), None, "{closed_first}");
        }
    }

    #[test]
    fn a_cancel_that_stopped_nothing_delays_the_next_command_once() {
        let (late, now) = (LateCancels::default(), Instant::now());
        assert!(late.sending(true, now));
        late.closed(now);
        assert_eq!(late.take_quiet_until(now), Some(now + QUIET));
        assert_eq!(late.take_quiet_until(now), None);
    }

    #[test]
    fn a_second_cancel_is_still_waited_for_after_one_was_used() {
        let (late, now) = (LateCancels::default(), Instant::now());
        for _ in 0..2 {
            assert!(late.sending(true, now));
        }
        late.statement_failed(&failed("query execution canceled"));
        for _ in 0..2 {
            late.closed(now);
        }
        assert_eq!(late.take_quiet_until(now), Some(now + QUIET));
    }

    #[test]
    fn a_server_side_timeout_uses_up_no_cancel() {
        let (late, now) = (LateCancels::default(), Instant::now());
        assert!(late.sending(true, now));
        late.closed(now);
        late.statement_failed(&failed("query execution canceled due to statement timeout"));
        assert_eq!(late.take_quiet_until(now), Some(now + QUIET));
    }

    #[test]
    fn a_cancel_from_long_ago_delays_nothing() {
        let (late, now) = (LateCancels::default(), Instant::now());
        assert!(late.sending(true, now));
        late.closed(now);
        let later = now + QUIET;
        assert_eq!(late.take_quiet_until(later), None);

        // Nor does it hide that the statement was stopped by a newer one.
        assert!(late.sending(true, now));
        late.closed(now);
        assert!(late.sending(true, later));
        late.statement_failed(&failed("query execution canceled"));
        late.closed(later);
        assert_eq!(late.take_quiet_until(later), None);
    }

    #[test]
    fn an_idle_session_is_sent_a_cancel_only_for_a_statement_left_running() {
        let (late, now) = (LateCancels::default(), Instant::now());
        assert!(!late.sending(false, now));
        late.statement_left_running();
        assert!(late.sending(false, now));
        late.closed(now);
        assert_eq!(late.take_quiet_until(now), Some(now + QUIET));
        assert!(!late.sending(false, now));
    }
}
