//! A recorded run of PL/pgSQL routines (Phase 17l, ADR-106): the steps of a routine, what the
//! server reported at each, who called whom, and how a replay moves through it. Pure: the copies
//! that report are written by `saveslot-lang`, and the run is done by `saveslot-pg`.

mod replay;
mod reports;
mod stack;
#[cfg(test)]
mod tests;

use std::ops::Range;

pub use replay::Breakpoints;
pub use reports::fields;

use crate::error::DbError;
use crate::exec::StatementOutcome;
use stack::{Signature, Stack};

/// Characters of a value that are shown. A report sends one more, to see that there is more.
pub const VALUE_CHARS: usize = 1_000;
/// Characters kept of a message of the routine's own.
const MESSAGE_CHARS: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    /// Runs once in each call, before every other step: a report of it starts a call.
    First,
    Statement,
    /// The routine's last `END`, reached without a `RETURN`.
    End,
}

/// A place of a routine that reports: a statement or the end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// In the routine's text.
    pub range: Range<usize>,
    /// The line of the routine's text, from 1.
    pub line: u32,
    /// The line as the server counts it: from 1, right after the opening quote of the body.
    pub body_line: u32,
    /// What it reports, as shown: `total`, `"Total"`, `$1`, `NEW`.
    pub variables: Vec<String>,
    pub kind: StepKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedRoutine {
    pub schema: String,
    pub name: String,
    pub text: String,
    pub steps: Vec<Step>,
}

/// The type of an input argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Argument {
    pub schema: String,
    /// As the server writes it, with its schema or without.
    pub shown: String,
}

/// A message of the server during the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerMessage {
    /// In English, whatever language the server speaks.
    pub severity: String,
    pub message: String,
    pub context: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Go,
    /// A limit is reached: the run is to be cancelled.
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub steps: usize,
    /// Of all messages with their contexts.
    pub bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            steps: 10_000,
            bytes: 64 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    Steps,
    Bytes,
}

/// How a run ended. Every one of them is undone.
#[derive(Debug, Clone)]
pub enum RunEnd {
    Finished(StatementOutcome),
    Failed(DbError),
    /// By the user, or by a limit (see [`Recording::limit`]).
    Cancelled,
    ConnectionLost(String),
}

/// One call of a routine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Call {
    pub routine: usize,
    /// The recorded call it was made from.
    pub caller: Option<usize>,
}

/// A place in a call that waits for the one in front of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    pub call: usize,
    /// The call's last moment, which has its variables; `None` while it sets them up.
    pub moment: Option<usize>,
    /// The line of the routine's text it is at.
    pub line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Value {
    /// JSON as the server wrote it; `None` is NULL.
    pub text: Option<String>,
    pub cut: bool,
}

/// One step of the run: what was about to happen, and the values at that time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moment {
    pub call: usize,
    /// Index into the routine's steps.
    pub step: usize,
    /// Innermost first; the first one is this call.
    pub stack: Vec<Frame>,
    /// One for each of the step's variables.
    pub values: Vec<Value>,
}

/// A message the routine raised itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnMessage {
    /// The moment it came after.
    pub after: Option<usize>,
    pub severity: String,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct Recording {
    pub routines: Vec<RecordedRoutine>,
    pub calls: Vec<Call>,
    pub moments: Vec<Moment>,
    pub messages: Vec<OwnMessage>,
    pub end: RunEnd,
    pub limit: Option<Limit>,
    /// Where the error came up: the routine and the line of its text.
    pub error_at: Option<(usize, u32)>,
}

/// Puts a recording together from the messages of the server as they come.
#[derive(Debug)]
pub struct Recorder {
    mark: String,
    routines: Vec<RecordedRoutine>,
    signatures: Vec<Signature>,
    /// The number of each routine's first step.
    starts: Vec<usize>,
    limits: Limits,
    bytes: usize,
    limit: Option<Limit>,
    stack: Stack,
    calls: Vec<Call>,
    moments: Vec<Moment>,
    messages: Vec<OwnMessage>,
}

fn cut(text: &str, chars: usize) -> (String, bool) {
    match text.char_indices().nth(chars) {
        Some((at, _)) => (text.get(..at).unwrap_or_default().to_owned(), true),
        None => (text.to_owned(), false),
    }
}

impl Recorder {
    /// The steps of `routines` are numbered through, in order, as their copies report them.
    pub fn new(mark: String, routines: Vec<RecordedRoutine>, limits: Limits) -> Self {
        let mut next = 0;
        let starts = routines
            .iter()
            .map(|r| {
                let start = next;
                next += r.steps.len();
                start
            })
            .collect();
        let signatures = routines
            .iter()
            .map(|r| Signature::new(&r.schema, &r.name))
            .collect();
        Self {
            mark,
            routines,
            signatures,
            starts,
            limits,
            bytes: 0,
            limit: None,
            stack: Stack::default(),
            calls: Vec::new(),
            moments: Vec::new(),
            messages: Vec::new(),
        }
    }

    /// The input arguments of a routine, which the server names in every context.
    pub fn set_signature(&mut self, routine: usize, arguments: Vec<Argument>) {
        if let Some(s) = self.signatures.get_mut(routine) {
            s.arguments = Some(arguments);
        }
    }

    pub fn len(&self) -> usize {
        self.moments.len()
    }

    pub fn is_empty(&self) -> bool {
        self.moments.is_empty()
    }

    pub fn message(&mut self, m: ServerMessage) -> Flow {
        if self.limit.is_some() {
            return Flow::Stop;
        }
        self.bytes += m.message.len() + m.context.as_ref().map_or(0, String::len);
        if self.bytes > self.limits.bytes {
            self.limit = Some(Limit::Bytes);
            return Flow::Stop;
        }
        let Some((routine, step, values)) = self.report(&m) else {
            self.messages.push(OwnMessage {
                after: self.moments.len().checked_sub(1),
                severity: m.severity,
                text: cut(&m.message, MESSAGE_CHARS).0,
            });
            return Flow::Go;
        };
        if self.moments.len() >= self.limits.steps {
            self.limit = Some(Limit::Steps);
            return Flow::Stop;
        }
        let stack = self.stack.reported(
            m.context.as_deref().unwrap_or_default(),
            (routine, step),
            self.moments.len(),
            &self.routines,
            &self.signatures,
            &mut self.calls,
        );
        self.moments.push(Moment {
            call: stack.first().map_or(0, |f| f.call),
            step,
            stack,
            values,
        });
        Flow::Go
    }

    /// The routine, its step and the values of a report; `None` for any other message.
    fn report(&self, m: &ServerMessage) -> Option<(usize, usize, Vec<Value>)> {
        if m.severity != "INFO" {
            return None;
        }
        let json = m
            .message
            .strip_prefix(self.mark.as_str())?
            .strip_prefix(' ')?;
        let (number, values) = reports::read(json)?;
        // The last routine that starts at or before it; one without steps starts where the next does.
        let routine = self
            .starts
            .partition_point(|&s| s <= number)
            .checked_sub(1)?;
        let step = number - self.starts.get(routine)?;
        let known = self.routines.get(routine)?.steps.get(step)?;
        (known.variables.len() == values.len()).then_some((routine, step, values))
    }

    pub fn finish(self, end: RunEnd) -> Recording {
        let error_at = match &end {
            RunEnd::Failed(e) => e
                .context
                .as_deref()
                .and_then(|c| self.stack.place(c, &self.routines, &self.signatures)),
            _ => None,
        };
        Recording {
            routines: self.routines,
            calls: self.calls,
            moments: self.moments,
            messages: self.messages,
            end,
            limit: self.limit,
            error_at,
        }
    }
}
