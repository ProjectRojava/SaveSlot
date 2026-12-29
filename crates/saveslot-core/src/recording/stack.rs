//! Who called whom, from the context the server sends with each message.
//!
//! A context line is found by the signature of a recorded routine. The words around it are not known,
//! since servers translate them, but the ones in front are the same in every line: a report's own
//! line shows them, and lines of a quoted statement do not have them. What cannot be told from the context is whether a routine at the same
//! depth is still the same call; its first step says so, because that runs once in each call.

use super::{Argument, Call, Frame, RecordedRoutine, StepKind};
use crate::sql::quote_ident;

#[derive(Debug, Clone)]
pub(super) struct Signature {
    schema: Vec<String>,
    name: Vec<String>,
    /// Not known until the server was asked; such a routine matches nothing.
    pub arguments: Option<Vec<Argument>>,
}

/// `name` with and without quotes: the server quotes only where it must.
fn forms(name: &str) -> Vec<String> {
    let mut out = vec![name.to_owned()];
    out.extend(quote_ident(name));
    out
}

/// A type without its schema.
fn bare<'a>(shown: &'a str, schema: &str) -> &'a str {
    forms(schema)
        .iter()
        .find_map(|s| shown.strip_prefix(s.as_str())?.strip_prefix('.'))
        .unwrap_or(shown)
}

/// The arguments of `list`, which starts after the opening parenthesis, and what follows it.
fn arguments(list: &str) -> Option<(Vec<&str>, &str)> {
    let mut out = Vec::new();
    let (mut quoted, mut from) = (false, 0);
    for (at, c) in list.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ',' | ')' if !quoted => {
                let argument = list.get(from..at)?.trim();
                if !argument.is_empty() {
                    out.push(argument);
                }
                from = at + 1;
                if c == ')' {
                    return Some((out, list.get(from..)?));
                }
            }
            _ => {}
        }
    }
    None
}

impl Signature {
    pub fn new(schema: &str, name: &str) -> Self {
        Self {
            schema: forms(schema),
            name: forms(name),
            arguments: None,
        }
    }

    /// What is in front of the signature in `line` and what follows it, if it is there.
    fn around<'a>(&self, line: &'a str) -> Option<(&'a str, &'a str)> {
        let expected = self.arguments.as_ref()?;
        for form in &self.name {
            for (at, _) in line.match_indices(form.as_str()) {
                let (head, tail) = (line.get(..at)?, line.get(at + form.len()..)?);
                let Some(list) = tail.strip_prefix('(') else {
                    continue;
                };
                let head = match head.strip_suffix('.') {
                    Some(qualified) => {
                        let schema = self
                            .schema
                            .iter()
                            .rev()
                            .find_map(|s| qualified.strip_suffix(s.as_str()));
                        match schema {
                            Some(h) => h,
                            None => continue,
                        }
                    }
                    None => head,
                };
                // Part of a longer name, or in a text the server quotes, such as a statement.
                if head
                    .ends_with(|c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '.'))
                    || head.contains(['"', '«', '„', '“', '”', '「', '\''])
                {
                    continue;
                }
                let Some((found, rest)) = arguments(list) else {
                    continue;
                };
                let same = found.len() == expected.len()
                    && found
                        .iter()
                        .zip(expected)
                        .all(|(f, e)| bare(f, &e.schema) == bare(&e.shown, &e.schema));
                if same {
                    return Some((head, rest));
                }
            }
        }
        None
    }
}

/// The number in what follows a signature, and what follows the number.
fn number(rest: &str) -> Option<(u32, &str)> {
    let from = rest.find(|c: char| c.is_ascii_digit())?;
    let tail = rest.get(from..)?;
    let len = tail
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(tail.len());
    Some((tail.get(..len)?.parse().ok()?, tail.get(len..)?))
}

/// A line of the context that names a recorded routine.
struct Named<'a> {
    /// More than one when the server left out the schema and two routines fit.
    routines: Vec<usize>,
    /// As the server counts, and what follows it.
    line: Option<(u32, &'a str)>,
}

/// `front` is what this server writes in front of a signature.
fn named<'a>(line: &'a str, front: &str, signatures: &[Signature]) -> Option<Named<'a>> {
    let found: Vec<(usize, &str)> = signatures
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let (head, rest) = s.around(line)?;
            (head == front).then_some((i, rest))
        })
        .collect();
    let (_, rest) = found.first()?;
    Some(Named {
        line: number(rest),
        routines: found.iter().map(|(i, _)| *i).collect(),
    })
}

/// The line of the routine's text for one the server counted.
fn text_line(routine: &RecordedRoutine, line: u32) -> u32 {
    let exact = routine.steps.iter().find(|s| s.body_line == line);
    let any = routine.steps.first();
    match (exact, any) {
        (Some(s), _) => s.line,
        (None, Some(s)) => (line + s.line).saturating_sub(s.body_line).max(1),
        (None, None) => line,
    }
}

/// The text of a step, without a label in front of it.
fn step_text(routine: &RecordedRoutine, step: usize) -> &str {
    let text = routine
        .steps
        .get(step)
        .and_then(|s| routine.text.get(s.range.clone()))
        .unwrap_or_default();
    match text.strip_prefix("<<") {
        Some(label) => label.split_once(">>").map_or(text, |(_, t)| t.trim_start()),
        None => text,
    }
}

/// Whether a call ends with this step: a `RETURN` of a value, or the last `END`.
fn ends(routine: &RecordedRoutine, step: usize) -> bool {
    let mut words = step_text(routine, step)
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .map(str::to_ascii_lowercase);
    let returns = words.next().as_deref() == Some("return")
        && !matches!(words.next().as_deref(), Some("next" | "query"));
    returns
        || routine
            .steps
            .get(step)
            .is_some_and(|s| s.kind == StepKind::End)
}

/// Whether a caller at `line` is a new call that sets up its first variables, and not the one whose
/// last step was `last`. `at` is what the server writes between a line and a statement.
fn starts(
    routine: &RecordedRoutine,
    line: Option<(u32, &str)>,
    at: Option<&str>,
    last: usize,
) -> bool {
    let Some((line, rest)) = line else {
        // No line: it is not at a statement yet, or it checks the value it returns.
        return !ends(routine, last);
    };
    if at.is_none_or(|at| rest.starts_with(at)) {
        return false;
    }
    let first = routine.steps.iter().find(|s| s.kind == StepKind::First);
    if first.is_some_and(|f| line > f.body_line) {
        return false;
    }
    // A block inside the body sets up variables as well, and is a step itself.
    !step_text(routine, last)
        .get(..7)
        .is_some_and(|w| w.eq_ignore_ascii_case("declare"))
}

/// A call that has not ended yet, as far as is known.
#[derive(Debug, Clone, Copy)]
struct Open {
    call: usize,
    routine: usize,
    /// Its last moment and that step; `None` until its first one, while it sets up its variables.
    last: Option<(usize, usize)>,
}

#[derive(Debug, Default)]
pub(super) struct Stack {
    /// Outermost first.
    open: Vec<Open>,
    /// What this server writes in front of a signature; known from the first report on.
    front: Option<String>,
}

impl Stack {
    /// Takes in a report of `step` of `routine`, which becomes moment `moment`, and gives the
    /// stack at that time, innermost first.
    pub fn reported(
        &mut self,
        context: &str,
        (routine, step): (usize, usize),
        moment: usize,
        routines: &[RecordedRoutine],
        signatures: &[Signature],
        calls: &mut Vec<Call>,
    ) -> Vec<Frame> {
        let mut lines = context.lines();
        // The report's own line: `… f() line 3 at RAISE`. The word in front of `RAISE`, in the
        // server's language, tells a statement from the setting up of variables.
        let own = lines
            .next()
            .and_then(|own| signatures.get(routine)?.around(own));
        let at = own
            .and_then(|(_, rest)| number(rest))
            .and_then(|(_, rest)| Some(rest.split_once("RAISE")?.0));
        if let Some((front, _)) = own
            && self.front.as_deref() != Some(front)
        {
            self.front = Some(front.to_owned());
        }
        let front = self.front.as_deref().unwrap_or_default();
        let mut callers: Vec<Named<'_>> =
            lines.filter_map(|l| named(l, front, signatures)).collect();
        callers.reverse();

        let before = std::mem::take(&mut self.open);
        let mut frames = Vec::new();
        for caller in callers {
            let known = before.get(self.open.len()).copied();
            let known = known.filter(|k| caller.routines.contains(&k.routine));
            let of = match (known, caller.routines.as_slice()) {
                (Some(k), _) => k.routine,
                (None, [one]) => *one,
                // Two fit and neither is known: leave it out instead of guessing.
                _ => continue,
            };
            let Some(text) = routines.get(of) else {
                continue;
            };
            let known = known.filter(|k| {
                k.last
                    .is_none_or(|(_, step)| !starts(text, caller.line, at, step))
            });
            let open = known.unwrap_or_else(|| self.start(of, calls));
            frames.push(Frame {
                call: open.call,
                moment: open.last.map(|(moment, _)| moment),
                line: match (caller.line, open.last) {
                    (Some((line, _)), _) => Some(text_line(text, line)),
                    // It checks the value of its `RETURN`.
                    (None, Some((_, step))) => text.steps.get(step).map(|s| s.line),
                    (None, None) => None,
                },
            });
            self.open.push(open);
        }

        let known = before.get(self.open.len()).copied();
        let first = routines
            .get(routine)
            .and_then(|r| r.steps.get(step))
            .is_some_and(|s| s.kind == StepKind::First);
        let known = known.filter(|k| k.routine == routine && (k.last.is_none() || !first));
        let mut open = known.unwrap_or_else(|| self.start(routine, calls));
        open.last = Some((moment, step));
        self.open.push(open);
        frames.push(Frame {
            call: open.call,
            moment: Some(moment),
            line: routines
                .get(routine)
                .and_then(|r| r.steps.get(step))
                .map(|s| s.line),
        });
        frames.reverse();
        frames
    }

    fn start(&self, routine: usize, calls: &mut Vec<Call>) -> Open {
        calls.push(Call {
            routine,
            caller: self.open.last().map(|o| o.call),
        });
        Open {
            call: calls.len() - 1,
            routine,
            last: None,
        }
    }

    /// The innermost recorded routine of an error's context, and its line.
    pub fn place(
        &self,
        context: &str,
        routines: &[RecordedRoutine],
        signatures: &[Signature],
    ) -> Option<(usize, u32)> {
        // Without a report the outermost line shows what is in front: it is never a statement,
        // because a statement in the context has the routine that runs it after it.
        let outermost = || {
            let line = context.lines().last()?;
            signatures.iter().find_map(|s| Some(s.around(line)?.0))
        };
        let front = self.front.as_deref().or_else(outermost)?;
        let found = context.lines().find_map(|l| named(l, front, signatures))?;
        let (line, _) = found.line?;
        let routine = match found.routines.as_slice() {
            [one] => *one,
            many => self
                .open
                .iter()
                .rev()
                .map(|o| o.routine)
                .find(|r| many.contains(r))?,
        };
        Some((routine, text_line(routines.get(routine)?, line)))
    }
}
