//! The recorded copy of a PL/pgSQL routine (Phase 17l, ADR-106): the same text with a report in
//! front of every statement, on the statement's own line. A body this reader does not fully
//! understand is refused: a report in the wrong place would show a run that did not happen.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use saveslot_core::EngineKind;
use saveslot_core::recording::Step;
use saveslot_core::sql::quote_ident;
use saveslot_sql::{Dialect, TokenKind, is_name};

use crate::analysis::{Analysis, FileContext};
use crate::cursor::{Tok, significant_tokens};
use crate::plpgsql::{Body, Parsed, Problem, StepPlace, VarKind, bodies, exact_name, parse_bodies};
use crate::snapshot::ModelSnapshot;

/// Characters of a value a report sends: one more than is shown, to see that there is more.
const SENT_CHARS: usize = 1_001;
/// Values in one array: a function takes 100 arguments at most.
const GROUP: usize = 90;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotRecordable {
    /// No function or procedure in PL/pgSQL.
    NotPlpgsql,
    /// The line of the text that this reader does not understand.
    NotUnderstood { line: u32 },
    /// `COMMIT` or `ROLLBACK`: a run cannot be undone after it.
    EndsTransaction { line: u32 },
}

/// A routine whose steps are known.
#[derive(Debug, Clone)]
pub struct Recordable {
    pub steps: Vec<Step>,
    /// The text up to the body's literal, the body, and the text after the literal.
    before: String,
    body: String,
    after: String,
    /// Where each report goes in `body`, in order, and of which step.
    places: Vec<(usize, usize)>,
    /// What each step reports, as expressions.
    expressions: Vec<Vec<String>>,
}

/// Where the lines of a text end. Counting them anew for each step is slow in a long body.
struct Lines(Vec<usize>);

impl Lines {
    fn of(text: &str) -> Self {
        Self(text.match_indices('\n').map(|(at, _)| at).collect())
    }

    /// The line of the byte `at`, from 1.
    fn line(&self, at: usize) -> u32 {
        u32::try_from(self.0.partition_point(|end| *end < at))
            .unwrap_or(u32::MAX)
            .saturating_add(1)
    }
}

/// Whether people write the name without quotes.
fn is_plain(exact: &str) -> bool {
    exact.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
        && exact
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The variables in reach at `step`, as shown and as an expression; or where in the text the
/// declaration of one is that cannot be reported.
fn variables(
    body: &Body,
    parsed: &Parsed,
    step: &StepPlace,
) -> Result<Vec<(String, String)>, usize> {
    let mut seen = std::collections::HashSet::new();
    // The innermost of a name is the one the body means.
    let mut reached: Vec<usize> = step
        .visible
        .iter()
        .rev()
        .copied()
        .filter(|&v| {
            parsed
                .vars
                .get(v)
                .is_some_and(|v| v.kind != VarKind::Special)
        })
        .filter(|&v| {
            parsed
                .vars
                .get(v)
                .is_some_and(|v| seen.insert(v.exact.as_str()))
        })
        .collect();
    reached.reverse();
    // The parameters come first in `vars`, in the order of `positions`.
    let position = |v: usize| body.positions.get(v).copied();
    let mut parameters: Vec<(usize, Option<usize>)> =
        body.unnamed.iter().map(|&at| (at, None)).collect();
    parameters.extend(
        reached
            .iter()
            .filter_map(|&v| Some((position(v)?, Some(v)))),
    );
    parameters.sort_unstable();
    let named = |v: usize| -> Result<(String, String), usize> {
        let var = parsed.vars.get(v).ok_or(body.literal.start)?;
        // A line break would move every line after it.
        if var.exact.contains(['\n', '\r']) {
            return Err(var.decl.start);
        }
        let quoted = quote_ident(&var.exact).map_err(|_| var.decl.start)?;
        let shown = match is_plain(&var.exact) {
            true => var.exact.clone(),
            false => quoted.clone(),
        };
        Ok((shown, quoted))
    };
    let mut out = Vec::new();
    for (at, v) in parameters {
        out.push(match v {
            Some(v) => named(v)?,
            None => (format!("${at}"), format!("${at}")),
        });
    }
    let rows: &[&str] = match (body.event_trigger, body.trigger) {
        (true, _) => &["tg_event", "tg_tag"],
        (false, true) => &["new", "old", "tg_op"],
        (false, false) => &[],
    };
    for row in rows.iter().filter(|r| !seen.contains(**r)) {
        out.push((row.to_uppercase(), format!("\"{row}\"")));
    }
    for v in reached.into_iter().filter(|&v| position(v).is_none()) {
        out.push(named(v)?);
    }
    Ok(out)
}

/// Escapes of an `E'…'` string that stand for a character by its number: the server reads bytes
/// where this reader reads characters.
fn numbered_escapes(literal: &str) -> bool {
    let Some(inner) = literal.strip_prefix(['e', 'E']) else {
        return false;
    };
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' && matches!(chars.next(), Some('x' | 'u' | 'U' | '0'..='7')) {
            return true;
        }
    }
    false
}

fn analyse(text: &str) -> Analysis {
    Analysis::new(
        text,
        Dialect::Postgres,
        Arc::new(ModelSnapshot::empty(EngineKind::Postgres)),
        FileContext::default(),
    )
}

/// Names as a body has them: the schema if it is written, and the name.
type Names = BTreeSet<(Option<String>, String)>;

/// The routines that the PL/pgSQL body in `text` calls, and the tables it writes to. By name only:
/// built-in functions are among them, and what stands in a string is not.
pub fn reached(text: &str) -> (Names, Names) {
    let (mut routines, mut tables) = (Names::new(), Names::new());
    let analysis = analyse(text);
    let found = analysis
        .syntax()
        .children()
        .flat_map(|s| bodies(&analysis, &s))
        .next();
    let Some(body) = found else {
        return (routines, tables);
    };
    let tokens = significant_tokens(&body.value.text, 0, Dialect::Postgres);
    let word = |i: usize| {
        tokens
            .get(i)
            .filter(|t| t.kind == TokenKind::Word)
            .map(|t| t.text.to_ascii_lowercase())
            .unwrap_or_default()
    };
    let punct = |i: usize, p: &str| {
        tokens
            .get(i)
            .is_some_and(|t| t.text == p && t.kind == TokenKind::Punct)
    };
    // `name`, `schema.name`, `database.schema.name`: the last two, and the token after them.
    let name_at = |from: usize| {
        let part = |i: usize| {
            tokens
                .get(i)
                .filter(|t| match t.kind {
                    TokenKind::QuotedIdent => true,
                    TokenKind::Word => is_name(&t.text),
                    _ => false,
                })
                .map(|t| exact_name(&t.text))
        };
        let (mut schema, mut name, mut i) = (None, part(from)?, from + 1);
        while punct(i, ".") {
            let Some(next) = part(i + 1) else { break };
            schema = Some(std::mem::replace(&mut name, next));
            i += 2;
        }
        Some(((schema, name), i))
    };
    let mut i = 0;
    while i < tokens.len() {
        let after = match (word(i).as_str(), word(i + 1).as_str()) {
            ("insert" | "merge", "into") | ("delete", "from") => Some(i + 2),
            // `ON CONFLICT DO UPDATE SET` names no table.
            ("update", "set") => None,
            ("update" | "truncate" | "copy", _) => Some(i + 1),
            _ => None,
        };
        if let Some(mut at) = after {
            while matches!(word(at).as_str(), "only" | "table") {
                at += 1;
            }
            // `TRUNCATE a, b`
            while let Some((table, next)) = name_at(at) {
                tables.insert(table);
                at = next;
                if !punct(at, ",") {
                    break;
                }
                at += 1;
            }
            i = at.max(i + 1);
            continue;
        }
        match name_at(i) {
            Some((name, next)) => {
                if punct(next, "(") {
                    routines.insert(name);
                }
                i = next;
            }
            None => i += 1,
        }
    }
    (routines, tables)
}

/// `CREATE` as `CREATE OR REPLACE`: the server may have the routine already.
fn replacing(before: &str) -> String {
    let tokens = significant_tokens(before, 0, Dialect::Postgres);
    let is = |t: &Tok, word: &str| t.kind == TokenKind::Word && t.text.eq_ignore_ascii_case(word);
    let create = tokens.iter().position(|t| is(t, "create"));
    let bare = create.filter(|i| !tokens.get(i + 1).is_some_and(|t| is(t, "or")));
    let end = bare.and_then(|i| tokens.get(i)).map(|t| t.range.end);
    match end.and_then(|end| before.split_at_checked(end)) {
        Some((create, rest)) => format!("{create} OR REPLACE{rest}"),
        None => before.to_owned(),
    }
}

/// The steps of the first PL/pgSQL function or procedure of `text`.
pub fn recordable(text: &str) -> Result<Recordable, NotRecordable> {
    let analysis = analyse(text);
    let (body, parsed) = analysis
        .syntax()
        .children()
        .flat_map(|stmt| parse_bodies(&analysis, &stmt))
        .find(|(b, _)| b.name.is_some())
        .ok_or(NotRecordable::NotPlpgsql)?;
    let source = &body.value.text;
    let (lines, body_lines) = (Lines::of(text), Lines::of(source));
    let place = |at: usize| lines.line(body.value.offset(at));
    let not_understood = |line: u32| NotRecordable::NotUnderstood { line };

    if text.get(body.literal.clone()).is_some_and(numbered_escapes) {
        return Err(not_understood(lines.line(body.literal.start)));
    }
    if let Some(&at) = parsed.ends_transaction.first() {
        return Err(NotRecordable::EndsTransaction { line: place(at) });
    }
    let syntax = parsed.issues.iter().filter(|i| i.kind == Problem::Syntax);
    let wrong = syntax
        .map(|i| lines.line(i.range.start))
        .chain(parsed.unknown.iter().map(|&at| place(at)))
        .min();
    if let Some(line) = wrong {
        return Err(not_understood(line));
    }

    let mut steps = Vec::new();
    let mut expressions = Vec::new();
    let mut places = Vec::new();
    for (i, p) in parsed.steps.iter().enumerate() {
        let found = variables(&body, &parsed, p).map_err(|at| not_understood(lines.line(at)))?;
        let (names, values): (Vec<String>, Vec<String>) = found.into_iter().unzip();
        let range = body.value.range(p.range.clone());
        steps.push(Step {
            line: lines.line(range.start),
            range,
            body_line: body_lines.line(p.range.start),
            variables: names,
            kind: p.kind,
        });
        expressions.push(values);
        places.extend(p.before.iter().map(|&at| (at, i)));
    }
    places.sort_unstable();
    let part = |r: Range<usize>| text.get(r).unwrap_or_default().to_owned();
    Ok(Recordable {
        steps,
        before: replacing(&part(0..body.literal.start)),
        body: source.clone(),
        after: part(body.literal.end..text.len()),
        places,
        expressions,
    })
}

impl Recordable {
    /// The text with its reports. `mark` (letters and digits) tells them from the routine's own
    /// messages; the steps are numbered from `first_step`.
    pub fn copy(&self, mark: &str, first_step: u32) -> String {
        let tag = format!("$ss_{mark}$");
        let mut out = format!("{} {tag}", self.before);
        let mut written = 0;
        for &(at, step) in &self.places {
            out.push_str(self.body.get(written..at).unwrap_or_default());
            out.push_str(&self.report(mark, step, first_step));
            written = at;
        }
        out.push_str(self.body.get(written..).unwrap_or_default());
        out.push_str(&tag);
        out.push_str(&self.after);
        out
    }

    fn report(&self, mark: &str, step: usize, first_step: u32) -> String {
        let number = u64::from(first_step) + step as u64;
        let mut arguments = number.to_string();
        let values = self.expressions.get(step).map_or(&[][..], Vec::as_slice);
        for group in values.chunks(GROUP) {
            // `to_json`, because `to_jsonb` fails on a `\u0000` that `json` allows.
            let values: Vec<String> = group
                .iter()
                .map(|v| format!("pg_catalog.left(pg_catalog.to_json({v})::text, {SENT_CHARS})"))
                .collect();
            arguments.push_str(&format!(
                ", pg_catalog.json_build_array({})",
                values.join(", ")
            ));
        }
        format!("RAISE INFO '{mark} %', pg_catalog.json_build_array({arguments}); ")
    }
}
