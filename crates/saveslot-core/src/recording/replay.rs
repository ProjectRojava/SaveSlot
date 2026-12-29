//! Moving through a recording. Every rule is about the calls that are open at a moment, so a
//! replay goes back exactly the way it came.

use std::collections::BTreeSet;

use super::{Moment, RecordedRoutine, Recording};

/// Where the replay stops. They steer the replay only, so they can change at any time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Breakpoints {
    /// The routine, and the first of its steps on the line.
    steps: BTreeSet<(usize, usize)>,
}

fn first_on_line(routine: &RecordedRoutine, line: u32) -> Option<usize> {
    routine.steps.iter().position(|s| s.line == line)
}

impl Breakpoints {
    /// Sets or removes the breakpoint of `line`. On a line without a statement it sets the one of
    /// the next line that has one, and never removes it. The line it is on, or `None` when the
    /// routine has no statement from there on.
    pub fn toggle(&mut self, r: &Recording, routine: usize, line: u32) -> Option<u32> {
        let text = r.routines.get(routine)?;
        let wanted = line;
        let line = text
            .steps
            .iter()
            .map(|s| s.line)
            .filter(|l| *l >= line)
            .min()?;
        let key = (routine, first_on_line(text, line)?);
        if line != wanted || !self.steps.remove(&key) {
            self.steps.insert(key);
        }
        Some(line)
    }

    /// The lines of `routine` that have one.
    pub fn lines(&self, r: &Recording, routine: usize) -> Vec<u32> {
        let Some(text) = r.routines.get(routine) else {
            return Vec::new();
        };
        self.steps
            .iter()
            .filter(|(of, _)| *of == routine)
            .filter_map(|(_, step)| Some(text.steps.get(*step)?.line))
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
}

impl Recording {
    /// The routine a moment is in.
    pub fn routine_of(&self, m: &Moment) -> usize {
        self.calls.get(m.call).map_or(0, |c| c.routine)
    }

    pub(super) fn stops(&self, m: &Moment, b: &Breakpoints) -> bool {
        b.steps.contains(&(self.routine_of(m), m.step))
    }

    fn last(&self) -> Option<usize> {
        self.moments.len().checked_sub(1)
    }

    /// The next moment after `at` that `wanted` or a breakpoint stops at, else the last one.
    /// `None` at the last one.
    fn forward(
        &self,
        at: usize,
        b: &Breakpoints,
        wanted: impl Fn(&Moment) -> bool,
    ) -> Option<usize> {
        let last = self.last().filter(|last| at < *last)?;
        let found = self
            .moments
            .iter()
            .enumerate()
            .skip(at + 1)
            .find(|(_, m)| wanted(m) || self.stops(m, b));
        Some(found.map_or(last, |(i, _)| i))
    }

    pub fn step_into(&self, at: usize) -> Option<usize> {
        self.last().filter(|last| at < *last).map(|_| at + 1)
    }

    pub fn step_back(&self, at: usize) -> Option<usize> {
        at.checked_sub(1)
    }

    /// The next step in this call or in one that waits for it.
    pub fn step_over(&self, at: usize, b: &Breakpoints) -> Option<usize> {
        let stack = &self.moments.get(at)?.stack;
        self.forward(at, b, |m| stack.iter().any(|f| f.call == m.call))
    }

    /// The next step in a call that waits for this one.
    pub fn step_out(&self, at: usize, b: &Breakpoints) -> Option<usize> {
        let stack = &self.moments.get(at)?.stack;
        self.forward(at, b, |m| stack.iter().skip(1).any(|f| f.call == m.call))
    }

    /// The next breakpoint, or the last moment.
    pub fn next_breakpoint(&self, at: usize, b: &Breakpoints) -> Option<usize> {
        self.forward(at, b, |_| false)
    }

    /// The breakpoint before, or the first moment.
    pub fn previous_breakpoint(&self, at: usize, b: &Breakpoints) -> Option<usize> {
        let before = self.moments.get(..at).filter(|m| !m.is_empty())?;
        Some(before.iter().rposition(|m| self.stops(m, b)).unwrap_or(0))
    }

    /// Which variables of `at` have another value than at the last step of the same call.
    pub fn changed(&self, at: usize) -> Vec<bool> {
        let Some(now) = self.moments.get(at) else {
            return Vec::new();
        };
        let names = |m: &Moment| {
            self.routines
                .get(self.routine_of(m))
                .and_then(|r| r.steps.get(m.step))
                .map_or(&[][..], |s| s.variables.as_slice())
        };
        let before = self
            .moments
            .get(..at)
            .and_then(|m| m.iter().rfind(|m| m.call == now.call));
        names(now)
            .iter()
            .zip(&now.values)
            .map(|(name, value)| {
                before.is_some_and(|b| {
                    let was = names(b).iter().position(|n| n == name);
                    was.and_then(|i| b.values.get(i))
                        .is_some_and(|v| v != value)
                })
            })
            .collect()
    }
}
