//! Suppression comments (ADR-073): `-- saveslot:ignore <id>[, <id>]` hides the inspections for
//! the statement that follows it; `-- saveslot:ignore-file <id>` for the whole text.

use std::ops::Range;

use saveslot_sql::{LexConfig, TokenKind, tokenize_with};

use super::{Finding, UNUSED_SUPPRESSION, registry};
use crate::Severity;
use crate::analysis::Analysis;

struct Suppression {
    /// The comment's range, for the message about an unused one.
    comment: Range<usize>,
    id: String,
    /// The statement it hides inspections in; `None` for the whole file.
    statement: Option<Range<usize>>,
    used: bool,
}

pub(super) struct Suppressions {
    list: Vec<Suppression>,
}

pub(super) fn scan(a: &Analysis) -> Suppressions {
    let text = a.text();
    let cfg = LexConfig {
        backtick_quote: a.dialect() == saveslot_sql::Dialect::Sqlite,
        bracket_quote: a.dialect() == saveslot_sql::Dialect::Sqlite,
        ..LexConfig::default()
    };
    let mut list = Vec::new();
    for token in tokenize_with(text, cfg) {
        if token.kind != TokenKind::LineComment {
            continue;
        }
        let Some(body) = text.get(token.range.clone()) else {
            continue;
        };
        let body = body.trim_start_matches('-').trim();
        let (whole_file, ids) = if let Some(rest) = body.strip_prefix("saveslot:ignore-file") {
            (true, rest)
        } else if let Some(rest) = body.strip_prefix("saveslot:ignore") {
            (false, rest)
        } else {
            continue;
        };
        let statement = if whole_file {
            None
        } else {
            match next_statement(a, &token.range) {
                Some(s) => Some(s),
                // Nothing follows: it hides nothing, and says so.
                None => Some(token.range.end..token.range.end),
            }
        };
        for id in ids.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            list.push(Suppression {
                comment: token.range.clone(),
                id: id.to_owned(),
                statement: statement.clone(),
                used: false,
            });
        }
    }
    Suppressions { list }
}

/// The statement a comment is in front of: it starts at or after the comment with only blanks and
/// other comments between, or it contains the comment after nothing but blanks and comments.
fn next_statement(a: &Analysis, comment: &Range<usize>) -> Option<Range<usize>> {
    let text = a.text();
    let only_trivia = |from: usize, to: usize| {
        text.get(from..to).is_some_and(|gap| {
            let mut rest = gap;
            loop {
                rest = rest.trim_start();
                if let Some(after) = rest.strip_prefix("--") {
                    rest = after.split_once('\n').map_or("", |(_, r)| r);
                } else {
                    return rest.is_empty();
                }
            }
        })
    };
    a.statements()
        .iter()
        .find(|s| {
            (s.range.start >= comment.end && only_trivia(comment.end, s.range.start))
                || (s.range.start <= comment.start
                    && comment.end <= s.range.end
                    && only_trivia(s.range.start, comment.start))
        })
        .map(|s| s.range.clone())
}

impl Suppressions {
    /// Is `id` hidden in the statement at `statement`? Marks the suppression used.
    pub(super) fn hides(&mut self, id: &str, statement: &Range<usize>) -> bool {
        let mut hidden = false;
        for s in self.list.iter_mut().filter(|s| s.id == id) {
            if s.statement.as_ref().is_none_or(|r| r == statement) {
                s.used = true;
                hidden = true;
            }
        }
        hidden
    }

    /// A weak warning for each suppression that hid nothing or names no inspection.
    pub(super) fn unused(&self, a: &Analysis) -> Vec<Finding> {
        let _ = a;
        self.list
            .iter()
            .filter(|s| !s.used)
            .map(|s| {
                let message = if registry().iter().any(|i| i.id() == s.id) {
                    format!(
                        "This suppression hides nothing: `{}` finds nothing here.",
                        s.id
                    )
                } else {
                    format!(
                        "`{}` is not an inspection, so this suppression does nothing.",
                        s.id
                    )
                };
                Finding::new(
                    UNUSED_SUPPRESSION,
                    s.comment.clone(),
                    message,
                    Severity::WeakWarning,
                )
            })
            .collect()
    }
}
