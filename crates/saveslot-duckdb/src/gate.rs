//! Keeping commits out while an edit is applied (ADR-109 §15).
//!
//! DuckDB lets a `DELETE` remove a row that another session has changed since the transaction
//! began, and lets an `UPDATE` go through on a row another has deleted. The checks of an apply
//! only hold if nothing else commits while it runs, and since DuckDB's lock keeps other programs
//! out, everything that can commit is a session in this process.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// How long to wait for the other side before giving up.
pub(crate) const WAIT: Duration = Duration::from_secs(10);

pub(crate) static GATE: Gate = Gate::new();

struct State {
    statements: usize,
    applying: bool,
    applies_waiting: usize,
}

/// Any number of statements that may commit, or one apply.
pub(crate) struct Gate {
    state: Mutex<State>,
    changed: Condvar,
}

/// Holds the gate until dropped.
pub(crate) struct Pass<'a> {
    gate: &'a Gate,
    apply: bool,
}

impl Gate {
    const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                statements: 0,
                applying: false,
                applies_waiting: 0,
            }),
            changed: Condvar::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits while `held`, giving up after `wait`.
    fn wait<'a>(
        &self,
        state: MutexGuard<'a, State>,
        wait: Duration,
        held: impl FnMut(&mut State) -> bool,
    ) -> (MutexGuard<'a, State>, bool) {
        let (state, waited) = self
            .changed
            .wait_timeout_while(state, wait, held)
            .unwrap_or_else(PoisonError::into_inner);
        (state, !waited.timed_out())
    }

    /// For a statement that may commit. `None` when an apply kept it out for all of `wait`.
    pub(crate) fn commit(&self, wait: Duration) -> Option<Pass<'_>> {
        let held = |s: &mut State| s.applying || s.applies_waiting > 0;
        let (mut state, free) = self.wait(self.state(), wait, held);
        free.then(|| {
            state.statements += 1;
            Pass {
                gate: self,
                apply: false,
            }
        })
    }

    /// For an apply, alone. `None` when others kept it out for all of `wait`.
    pub(crate) fn apply(&self, wait: Duration) -> Option<Pass<'_>> {
        let mut state = self.state();
        state.applies_waiting += 1;
        let held = |s: &mut State| s.applying || s.statements > 0;
        let (mut state, free) = self.wait(state, wait, held);
        state.applies_waiting -= 1;
        if !free {
            // Statements were waiting for this one to have had its turn.
            self.changed.notify_all();
            return None;
        }
        state.applying = true;
        Some(Pass {
            gate: self,
            apply: true,
        })
    }
}

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        let mut state = self.gate.state();
        if self.apply {
            state.applying = false;
        } else {
            state.statements -= 1;
        }
        self.gate.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    const SOON: Duration = Duration::from_millis(50);
    const LONG: Duration = Duration::from_secs(20);

    #[test]
    fn statements_share_the_gate_and_an_apply_waits_for_all_of_them() {
        let gate = Gate::new();
        let first = gate.commit(SOON).unwrap();
        let second = gate.commit(SOON).unwrap();
        assert!(gate.apply(SOON).is_none());
        drop(first);
        assert!(gate.apply(SOON).is_none());
        drop(second);
        assert!(gate.apply(SOON).is_some());
    }

    #[test]
    fn an_apply_has_the_gate_to_itself() {
        let gate = Gate::new();
        let apply = gate.apply(SOON).unwrap();
        assert!(gate.commit(SOON).is_none());
        assert!(gate.apply(SOON).is_none());
        drop(apply);
        assert!(gate.commit(SOON).is_some());
    }

    #[test]
    fn whoever_waits_is_let_in_as_soon_as_the_gate_frees() {
        let gate = Gate::new();
        let apply = gate.apply(SOON).unwrap();
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| {
                let started = Instant::now();
                let pass = gate.commit(LONG);
                (pass.is_some(), started.elapsed())
            });
            std::thread::sleep(SOON);
            drop(apply);
            let (let_in, waited) = waiting.join().unwrap();
            assert!(let_in && waited >= SOON && waited < LONG, "{waited:?}");
        });
    }

    /// Or a stream of statements would keep an apply out for good.
    #[test]
    fn a_waiting_apply_is_not_overtaken_by_new_statements() {
        let gate = Gate::new();
        let running = gate.commit(SOON).unwrap();
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| gate.apply(LONG).is_some());
            std::thread::sleep(SOON);
            assert!(gate.commit(SOON).is_none());
            drop(running);
            assert!(waiting.join().unwrap());
        });
        // And one that gives up does not keep them out afterwards.
        let running = gate.commit(SOON).unwrap();
        assert!(gate.apply(SOON).is_none());
        assert!(gate.commit(SOON).is_some());
        drop(running);
    }
}
