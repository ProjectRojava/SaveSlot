//! Query parameters (Phase 11j, ADR-029): find `:name`, `?`, `?N`, `$N` and `${var}` in a
//! statement, guess their types from the surrounding comparison, and rewrite the statement to the
//! `$n` placeholders every engine binds.
//!
//! A bound value never becomes part of the SQL text. The one exception is `${var}`, which is
//! textual substitution by design: the caller shows the final statement before it runs and
//! classifies that final text with the guard rails.

use std::ops::Range;
use std::sync::Arc;

use saveslot_sql::{Dialect, LexConfig, TokenKind, is_reserved, tokenize_with};

use crate::analysis::{Analysis, FileContext};
use crate::cursor::{Tok, significant_tokens};
use crate::scope::Resolved;
use crate::snapshot::ModelSnapshot;
use crate::ty::Ty;

/// Which parameter notations a dialect recognises. `$N` is always on: it is the native form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParamPatterns {
    /// `:name`
    pub colon_named: bool,
    /// `?` and `?N`. On PostgreSQL and CockroachDB `?` is also the JSON "key exists" operator, so
    /// it is off by default there and, when on, a `?` right after an operand stays an operator.
    pub question: bool,
    /// `${var}`: text substitution.
    pub dollar_brace: bool,
}

impl ParamPatterns {
    pub fn defaults(dialect: Dialect) -> Self {
        Self {
            colon_named: true,
            question: dialect == Dialect::Sqlite,
            dollar_brace: true,
        }
    }

    fn lex(self, dialect: Dialect) -> LexConfig {
        LexConfig {
            colon_named: self.colon_named,
            question: self.question,
            dollar_brace: self.dollar_brace,
            backtick_quote: dialect == Dialect::Sqlite,
            bracket_quote: dialect == Dialect::Sqlite,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    /// Sent to the server as a bound value.
    Bound,
    /// `${var}`: pasted into the statement text.
    Text,
}

/// One parameter of a statement: every use of the same name is one parameter.
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    /// `id` for `:id`, `?1` for the first bare `?`, `$2` for `$2`, `var` for `${var}`.
    pub name: String,
    pub kind: ParamKind,
    /// What the context says it is compared with; [`Ty::Unknown`] means text.
    pub ty: Ty,
    pub occurrences: Vec<Range<usize>>,
}

impl Param {
    /// The text the notation is written as, for display (`:id`, `?1`, `${var}`).
    pub fn notation(&self) -> String {
        match (self.kind, self.name.as_bytes().first()) {
            (ParamKind::Text, _) => format!("${{{}}}", self.name),
            (_, Some(b'?' | b'$')) => self.name.clone(),
            _ => format!(":{}", self.name),
        }
    }
}

/// A statement ready to send: placeholders `$1…` and the values for them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundStatement {
    pub sql: String,
    pub values: Vec<Option<String>>,
    pub hints: Vec<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParamError {
    #[error("no value for {0}")]
    Missing(String),
    #[error("{0} is pasted into the statement as text, so it cannot be NULL")]
    NullText(String),
}

struct Found {
    range: Range<usize>,
    name: String,
    kind: ParamKind,
}

fn operand_end(t: &Tok) -> bool {
    match t.kind {
        TokenKind::Word => !is_reserved(&t.lower),
        TokenKind::QuotedIdent
        | TokenKind::String
        | TokenKind::DollarString
        | TokenKind::Number
        | TokenKind::Param => true,
        TokenKind::Punct => t.text == ")" || t.text == "]",
        _ => false,
    }
}

fn scan(text: &str, dialect: Dialect, patterns: ParamPatterns) -> Vec<Found> {
    let toks: Vec<_> = tokenize_with(text, patterns.lex(dialect))
        .into_iter()
        .filter(|t| !t.kind.is_trivia())
        .collect();
    let json_question = dialect != Dialect::Sqlite;
    let mut out = Vec::new();
    let mut bare = 0usize;
    for (i, t) in toks.iter().enumerate() {
        if t.kind != TokenKind::Param {
            continue;
        }
        let s = &text[t.range.clone()];
        let found = if let Some(inner) = s.strip_prefix("${") {
            let name = inner.trim_end_matches('}').trim();
            (!name.is_empty()).then(|| (name.to_owned(), ParamKind::Text))
        } else if let Some(name) = s.strip_prefix(':') {
            // `a[lo:hi]` is a slice, not a parameter: a name glued to the one before it.
            let glued =
                t.range.start > 0 && text.as_bytes()[t.range.start - 1].is_ascii_alphanumeric();
            (!glued).then(|| (name.to_owned(), ParamKind::Bound))
        } else if s == "?" {
            let after_operand = i > 0 && {
                let p = &toks[i - 1];
                let prev = Tok {
                    kind: p.kind,
                    range: p.range.clone(),
                    text: text[p.range.clone()].to_owned(),
                    lower: text[p.range.clone()].to_ascii_lowercase(),
                };
                operand_end(&prev)
            };
            if json_question && after_operand {
                None
            } else {
                bare += 1;
                Some((format!("?{bare}"), ParamKind::Bound))
            }
        } else if s.starts_with('?') || s.starts_with('$') {
            Some((s.to_owned(), ParamKind::Bound))
        } else {
            None
        };
        if let Some((name, kind)) = found {
            out.push(Found {
                range: t.range.clone(),
                name,
                kind,
            });
        }
    }
    out
}

/// The parameters of `text`, in the order they first appear.
pub fn find_params(text: &str, dialect: Dialect, patterns: ParamPatterns) -> Vec<Param> {
    let mut params: Vec<Param> = Vec::new();
    for f in scan(text, dialect, patterns) {
        match params
            .iter_mut()
            .find(|p| p.name == f.name && p.kind == f.kind)
        {
            Some(p) => p.occurrences.push(f.range),
            None => params.push(Param {
                name: f.name,
                kind: f.kind,
                ty: Ty::Unknown,
                occurrences: vec![f.range],
            }),
        }
    }
    params
}

/// `text` with every parameter replaced by filler of the same length, so a script that uses
/// `:id` or `${var}` can be analysed (it would not parse otherwise) and every offset still
/// points at the same place. Bound parameters become digits (a value), text substitutions
/// underscores; anything the analysis then says about a text substitution is meaningless, so the
/// caller drops it (see [`param_ranges`]).
pub fn mask_params(text: &str, dialect: Dialect, patterns: ParamPatterns) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for f in scan(text, dialect, patterns) {
        out.push_str(&text[at..f.range.start]);
        let fill = if f.kind == ParamKind::Bound { '0' } else { '_' };
        out.extend(std::iter::repeat_n(fill, f.range.len()));
        at = f.range.end;
    }
    out.push_str(&text[at..]);
    out
}

/// Where parameters are written in `text`.
pub fn param_ranges(text: &str, dialect: Dialect, patterns: ParamPatterns) -> Vec<Range<usize>> {
    scan(text, dialect, patterns)
        .into_iter()
        .map(|f| f.range)
        .collect()
}

/// A value of this name should not be remembered: it is probably a secret.
pub fn is_secret_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [
        "password",
        "passwd",
        "secret",
        "token",
        "apikey",
        "api_key",
        "credential",
    ]
    .iter()
    .any(|w| n.contains(w))
}

/// Rewrite `text` with `$n` placeholders for bound parameters (numbered by first appearance) and
/// `${var}` replaced by its value. `value_of` gives the value for a parameter name.
pub fn bind(
    text: &str,
    dialect: Dialect,
    patterns: ParamPatterns,
    params: &[Param],
    value_of: &dyn Fn(&str) -> Option<Option<String>>,
) -> Result<BoundStatement, ParamError> {
    let mut sql = String::with_capacity(text.len());
    let mut at = 0;
    let bound: Vec<&Param> = params
        .iter()
        .filter(|p| p.kind == ParamKind::Bound)
        .collect();
    let mut values = Vec::with_capacity(bound.len());
    for p in &bound {
        values.push(value_of(&p.name).ok_or_else(|| ParamError::Missing(p.notation()))?);
    }
    for f in scan(text, dialect, patterns) {
        sql.push_str(&text[at..f.range.start]);
        at = f.range.end;
        match f.kind {
            ParamKind::Bound => {
                let n = bound
                    .iter()
                    .position(|p| p.name == f.name)
                    .map_or(0, |i| i + 1);
                sql.push_str(&format!("${n}"));
            }
            ParamKind::Text => {
                let v = value_of(&f.name)
                    .ok_or_else(|| ParamError::Missing(format!("${{{}}}", f.name)))?
                    .ok_or_else(|| ParamError::NullText(format!("${{{}}}", f.name)))?;
                sql.push_str(&v);
            }
        }
    }
    sql.push_str(&text[at..]);
    let hints = bound.iter().map(|p| cast_name(&p.ty)).collect();
    Ok(BoundStatement { sql, values, hints })
}

/// The type a value of `ty` is cast to on PostgreSQL and CockroachDB.
fn cast_name(ty: &Ty) -> Option<String> {
    Some(
        match ty {
            Ty::Bool => "boolean",
            Ty::Int => "bigint",
            Ty::Float => "float8",
            Ty::Numeric => "numeric",
            Ty::Bytes => "bytea",
            Ty::Date => "date",
            Ty::Time => "time",
            Ty::Timestamp => "timestamp",
            Ty::TimestampTz => "timestamptz",
            Ty::Interval => "interval",
            Ty::Uuid => "uuid",
            Ty::Json => "jsonb",
            Ty::Array(inner) => return cast_name(inner).map(|n| format!("{n}[]")),
            Ty::Unknown | Ty::Text | Ty::Other(_) => return None,
        }
        .to_owned(),
    )
}

const COMPARISONS: &[&str] = &[
    "=", "<>", "!=", "<", ">", "<=", ">=", "~", "~*", "!~", "!~*", "||", "+", "-", "*", "/", "%",
];

fn is_comparison(t: &Tok) -> bool {
    match t.kind {
        TokenKind::Operator => COMPARISONS.contains(&t.text.as_str()),
        TokenKind::Word => matches!(t.lower.as_str(), "like" | "ilike" | "is" | "similar"),
        _ => false,
    }
}

fn is_name_end(t: &Tok) -> bool {
    matches!(t.kind, TokenKind::QuotedIdent)
        || (t.kind == TokenKind::Word && !is_reserved(&t.lower))
}

/// The type of the column whose name ends the token at `i`.
fn column_before(an: &Analysis, toks: &[Tok], i: usize) -> Ty {
    match toks.get(i) {
        Some(t) if is_name_end(t) => column_ty(an, t.range.end),
        _ => Ty::Unknown,
    }
}

/// The type of the column named by the dotted chain that starts at token `i`.
fn column_after(an: &Analysis, toks: &[Tok], mut i: usize) -> Ty {
    while toks.get(i).is_some_and(is_name_end) {
        if toks.get(i + 1).is_some_and(|t| t.is(".")) {
            i += 2;
        } else {
            return column_ty(an, toks[i].range.end);
        }
    }
    Ty::Unknown
}

fn column_ty(an: &Analysis, end: usize) -> Ty {
    match an.reference_at(end).map(|r| &r.resolved) {
        Some(Resolved::Column { ty, .. } | Resolved::CteColumn { ty, .. }) => ty.clone(),
        _ => Ty::Unknown,
    }
}

fn infer_at(an: &Analysis, toks: &[Tok], i: usize) -> Ty {
    let prev = |n: usize| i.checked_sub(n).and_then(|j| toks.get(j));
    // `:p::int` says what it is.
    if toks.get(i + 1).is_some_and(|t| t.is("::"))
        && let Some(t) = toks.get(i + 2)
    {
        let ty = Ty::from_type_name(&t.text);
        if ty != Ty::Unknown {
            return ty;
        }
    }
    if let Some(p) = prev(1) {
        if p.kind == TokenKind::Word && matches!(p.lower.as_str(), "limit" | "offset") {
            return Ty::Int;
        }
        if is_comparison(p) {
            let ty = i
                .checked_sub(2)
                .map_or(Ty::Unknown, |j| column_before(an, toks, j));
            if ty != Ty::Unknown {
                return ty;
            }
        }
        // `col BETWEEN :a AND :b`
        if p.kind == TokenKind::Word
            && p.lower == "between"
            && let Some(j) = i.checked_sub(2)
        {
            return column_before(an, toks, j);
        }
        if p.kind == TokenKind::Word
            && p.lower == "and"
            && let Some(b) = i.checked_sub(3)
            && toks.get(b).is_some_and(|t| t.is_word("between"))
            && let Some(j) = b.checked_sub(1)
        {
            return column_before(an, toks, j);
        }
        // `col IN (:a, :b)`: back over the list to its `(`.
        if p.is("(") || p.is(",") {
            let mut j = i;
            while let Some(k) = j.checked_sub(1) {
                let t = &toks[k];
                if t.is("(") {
                    if k >= 2 && toks[k - 1].is_word("in") {
                        return column_before(an, toks, k - 2);
                    }
                    break;
                }
                if !(t.is(",")
                    || matches!(
                        t.kind,
                        TokenKind::Param | TokenKind::Number | TokenKind::String
                    ))
                {
                    break;
                }
                j = k;
            }
        }
    }
    if toks.get(i + 1).is_some_and(is_comparison) {
        return column_after(an, toks, i + 2);
    }
    Ty::Unknown
}

/// Fill in `ty` of the bound parameters of `text` from the columns they are compared with.
/// `${var}` stands in as `NULL` for the analysis; anything not understood stays [`Ty::Unknown`].
pub fn infer_types(
    text: &str,
    dialect: Dialect,
    patterns: ParamPatterns,
    params: &mut [Param],
    snapshot: &Arc<ModelSnapshot>,
    context: &FileContext,
) {
    if params.iter().all(|p| p.kind == ParamKind::Text) {
        return;
    }
    // The analysis sees `$n` placeholders, which the parser knows natively.
    let values = |_: &str| Some(Some("NULL".to_owned()));
    let Ok(rewritten) = bind(text, dialect, patterns, params, &values) else {
        return;
    };
    let an = Analysis::new(&rewritten.sql, dialect, snapshot.clone(), context.clone());
    let toks = significant_tokens(&rewritten.sql, 0, dialect);
    for (n, p) in params
        .iter_mut()
        .filter(|p| p.kind == ParamKind::Bound)
        .enumerate()
    {
        let want = format!("${}", n + 1);
        let ty = toks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.kind == TokenKind::Param && t.text == want)
            .map(|(i, _)| infer_at(&an, &toks, i))
            .find(|t| *t != Ty::Unknown)
            .unwrap_or(Ty::Unknown);
        p.ty = ty;
    }
}
