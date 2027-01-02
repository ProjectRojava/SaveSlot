//! The statement timeout. DuckDB has none of its own, so a thread waits for the deadline and
//! interrupts the connection, again and again until the deadline is cleared (ADR-109 §9).

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use duckdb::InterruptHandle;

/// How soon a passed deadline interrupts again: an interrupt that arrives between two queries is
/// lost.
const AGAIN: Duration = Duration::from_millis(20);

#[derive(Default)]
struct State {
    at: Option<Instant>,
    closed: bool,
}

type Shared = Arc<(Mutex<State>, Condvar)>;

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) struct Deadline {
    shared: Shared,
    thread: Option<JoinHandle<()>>,
}

impl Deadline {
    pub(crate) fn new(interrupt: Arc<InterruptHandle>) -> std::io::Result<Self> {
        let shared = Shared::default();
        let waiting = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("saveslot-duckdb-timeout".into())
            .spawn(move || wait(&waiting, &interrupt))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    /// Interrupts from `at` on, or never with `None`. Once this returns, the deadline it replaced
    /// interrupts nothing, so it cannot reach the next statement.
    pub(crate) fn set(&self, at: Option<Instant>) {
        lock(&self.shared.0).at = at;
        self.shared.1.notify_one();
    }
}

fn wait(shared: &Shared, interrupt: &InterruptHandle) {
    let (state, changed) = &**shared;
    let mut now = lock(state);
    while !now.closed {
        let left = now
            .at
            .map(|at| at.saturating_duration_since(Instant::now()));
        now = match left {
            None => changed.wait(now).unwrap_or_else(PoisonError::into_inner),
            Some(left) if left.is_zero() => {
                // Under the lock, so that `set` cannot return in between.
                interrupt.interrupt();
                changed
                    .wait_timeout(now, AGAIN)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
            Some(left) => {
                changed
                    .wait_timeout(now, left)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
        };
    }
}

impl Drop for Deadline {
    fn drop(&mut self) {
        lock(&self.shared.0).closed = true;
        self.shared.1.notify_one();
        if let Some(thread) = self.thread.take() {
            // It panics on nothing, and there is nobody to tell.
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use duckdb::Connection;

    use super::*;

    /// A statement runs several queries, and an interrupt between two of them is lost.
    #[test]
    fn a_passed_deadline_interrupts_a_query_that_starts_after_it() {
        let conn = Connection::open_in_memory().unwrap();
        let deadline = Deadline::new(conn.interrupt_handle()).unwrap();
        deadline.set(Some(Instant::now()));
        std::thread::sleep(Duration::from_millis(100));
        let long = "SELECT sum(range) FROM range(3000000000)";
        assert!(conn.execute_batch(long).is_err());
        deadline.set(None);
        assert!(conn.execute_batch("SELECT 1").is_ok());
    }
}
