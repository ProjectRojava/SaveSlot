//! Where the caret is, read from the tokens of its statement.
//!
//! Completion runs on text the parser has only half understood (`SELECT u. FROM`, `JOIN c ON `),
//! and a recovered tree says little about what is missing. The lexer never fails, so the position
//! is read from the tokens before the caret: the clause they are in, the qualifier being typed, the
//! call or `INSERT` column list around the caret. The tree and the scopes answer the other half:
//! which names are visible there.

use std::ops::Range;

use saveslot_sql::{Dialect, LexConfig, TokenKind, is_name, tokenize_with};

use crate::names::Name;

#[derive(Debug, Clone)]
pub(crate) struct Tok {
    pub kind: TokenKind,
    pub range: Range<usize>,
    pub text: String,
    /// Lower-cased text for words, empty for everything else.
    pub lower: String,
}

impl Tok {
    pub fn is(&self, punct: &str) -> bool {
        self.kind == TokenKind::Punct && self.text == punct
    }

    pub fn is_word(&self, word: &str) -> bool {
        self.kind == TokenKind::Word && self.lower == word
    }

    /// The identifier this token spells, if it can be one (keywords included: after a dot
    /// anything is a name).
    pub fn name(&self) -> Option<Name> {
        match self.kind {
            TokenKind::Word => Some(Name::plain(self.text.clone())),
            TokenKind::QuotedIdent => Some(Name {
                text: unquote(&self.text),
                quoted: true,
            }),
            _ => None,
        }
    }
}

/// `"a""b"` → `a"b`; `` `x` ``, `[x]` likewise. An unterminated name keeps what was typed.
pub(crate) fn unquote(text: &str) -> String {
    let mut chars = text.chars();
    let Some(open) = chars.next() else {
        return String::new();
    };
    let close = if open == '[' { ']' } else { open };
    let inner = chars.as_str();
    let inner = inner.strip_suffix(close).unwrap_or(inner);
    if open == '[' {
        inner.to_owned()
    } else {
        let doubled: String = [close, close].iter().collect();
        inner.replace(&doubled, &close.to_string())
    }
}

/// What kind of place the caret is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Clause {
    /// Nothing before the caret in this statement.
    Start,
    Select,
    /// After `FROM`: a table is expected.
    From,
    /// After `JOIN`: a table is expected.
    Join,
    On,
    Using,
    Where,
    GroupBy,
    Having,
    OrderBy,
    Limit,
    /// `UPDATE … SET`, or `ON CONFLICT … DO UPDATE SET`.
    Set,
    Values,
    Returning,
    InsertTarget,
    InsertColumns,
    UpdateTarget,
    DeleteTarget,
    /// `TRUNCATE`, `DROP TABLE`, `ALTER TABLE`, …
    TableName,
    /// `ON CONFLICT (`.
    Conflict,
    /// MySQL's `USE INDEX (`, `IGNORE KEY (`, `FORCE INDEX (`: index names of the table go here.
    IndexHint,
    SetOp,
    #[default]
    Other,
}

impl Clause {
    /// A table name goes here.
    pub fn wants_relation(self) -> bool {
        matches!(
            self,
            Clause::From
                | Clause::Join
                | Clause::InsertTarget
                | Clause::UpdateTarget
                | Clause::DeleteTarget
                | Clause::TableName
        )
    }

    /// An expression goes here.
    pub fn wants_expression(self) -> bool {
        matches!(
            self,
            Clause::Select
                | Clause::On
                | Clause::Where
                | Clause::GroupBy
                | Clause::Having
                | Clause::OrderBy
                | Clause::Limit
                | Clause::Set
                | Clause::Values
                | Clause::Returning
                | Clause::Using
        )
    }
}

/// `name(` around the caret.
#[derive(Debug, Clone)]
pub(crate) struct CallSite {
    pub name: Vec<Name>,
    /// Index of the argument the caret is in.
    pub arg: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct Cursor {
    /// What has been typed of the word under the caret (up to the caret, without quotes).
    pub prefix: String,
    pub quoted: bool,
    /// The word's whole range, or the caret when there is none.
    pub replace: Range<usize>,
    /// `a.b.` before the word: the names, and where the chain starts.
    pub qualifier: Vec<Name>,
    pub qualifier_start: usize,
    pub clause: Clause,
    /// The caret follows a complete operand (`FROM orders o |`): only keywords make sense.
    pub after_operand: bool,
    /// An alias or a type is being named; the engine knows nothing to offer.
    pub nothing_to_offer: bool,
    pub call: Option<CallSite>,
    /// Element of a `VALUES` row the caret is in.
    pub values_element: Option<usize>,
    /// `(` was just typed after `AS`, `IN`, `EXISTS`, `FROM`, …: a subquery may follow.
    pub subquery_start: bool,
    /// The statement's tokens before the word under the caret.
    pub toks: Vec<Tok>,
    /// Index into `toks` of the clause's keyword.
    pub clause_at: usize,
    /// The statement text and its offset in the document.
    pub text: String,
    pub base: usize,
}

/// How the editor-side scans read `dialect`'s text: its quotes, comments and strings, without the
/// parameter patterns (those are found by [`crate::params`]).
pub(crate) fn plain_lex(dialect: Dialect) -> LexConfig {
    match dialect {
        Dialect::MySql(_) => LexConfig {
            question: false,
            ..dialect.lex_config()
        },
        _ => LexConfig {
            backtick_quote: dialect == Dialect::Sqlite,
            bracket_quote: dialect == Dialect::Sqlite,
            ..LexConfig::default()
        },
    }
}

impl Cursor {
    /// `None` when the caret is in a string or comment, where nothing should pop up.
    pub fn detect(text: &str, base: usize, caret: usize, dialect: Dialect) -> Option<Cursor> {
        let cfg = plain_lex(dialect);
        let rel = caret.checked_sub(base)?;
        if !text.is_char_boundary(rel) {
            return None;
        }
        let all = tokenize_with(text, cfg);
        let mut prefix_at = None;
        for (i, t) in all.iter().enumerate() {
            let inside = t.range.start < rel
                && (rel < t.range.end || (rel == t.range.end && t.unterminated));
            match t.kind {
                TokenKind::Word | TokenKind::QuotedIdent
                    if t.range.start < rel && rel <= t.range.end =>
                {
                    prefix_at = Some(i);
                    break;
                }
                TokenKind::String
                | TokenKind::DollarString
                | TokenKind::BlockComment
                | TokenKind::MetaCommand
                    if inside =>
                {
                    return None;
                }
                TokenKind::LineComment | TokenKind::Number
                    if t.range.start < rel && rel <= t.range.end =>
                {
                    return None;
                }
                _ => {}
            }
        }
        let (prefix, quoted, replace) = match prefix_at {
            Some(i) => {
                let t = &all[i];
                let typed = &text[t.range.start..rel];
                let (prefix, quoted) = if t.kind == TokenKind::QuotedIdent {
                    let mut chars = typed.chars();
                    chars.next();
                    (chars.as_str().replace("\"\"", "\""), true)
                } else {
                    (typed.to_owned(), false)
                };
                (prefix, quoted, base + t.range.start..base + t.range.end)
            }
            None => (String::new(), false, caret..caret),
        };
        let limit = prefix_at.unwrap_or(all.len());
        let mut toks: Vec<Tok> = all[..limit]
            .iter()
            .filter(|t| !t.kind.is_trivia() && t.range.end <= rel)
            .map(|t| Tok {
                kind: t.kind,
                range: base + t.range.start..base + t.range.end,
                text: text[t.range.clone()].to_owned(),
                lower: if t.kind == TokenKind::Word {
                    text[t.range.clone()].to_ascii_lowercase()
                } else {
                    String::new()
                },
            })
            .collect();
        if let Some(cut) = toks.iter().rposition(|t| t.kind == TokenKind::Semicolon) {
            toks.drain(..=cut);
        }

        let (qualifier, qualifier_start) = match toks.last() {
            Some(last) if last.is(".") => {
                let (q, start) = qualifier_chain(&toks);
                if q.is_empty() {
                    // `(expr).`, `1.`: field access we cannot complete.
                    return None;
                }
                (q, start)
            }
            _ => (Vec::new(), replace.start),
        };

        let scan = scan(&toks);
        let last = toks.last();
        let nothing_to_offer = qualifier.is_empty()
            && last.is_some_and(|t| t.is_word("as") || t.is("::") || t.is(":::"))
            && scan.call.as_ref().is_none_or(|c| {
                !c.name
                    .last()
                    .is_some_and(|n| n.text.eq_ignore_ascii_case("cast"))
            });
        let after_operand = qualifier.is_empty() && last.is_some_and(ends_operand);
        Some(Cursor {
            prefix,
            quoted,
            replace,
            qualifier,
            qualifier_start,
            clause: if toks.is_empty() {
                Clause::Start
            } else {
                scan.clause
            },
            after_operand,
            nothing_to_offer,
            call: scan.call,
            values_element: scan.values_element,
            subquery_start: scan.subquery_start,
            clause_at: scan.clause_at,
            toks,
            text: text.to_owned(),
            base,
        })
    }

    pub fn first_word(&self) -> &str {
        self.toks.first().map_or("", |t| t.lower.as_str())
    }

    pub fn slice(&self, from: usize, to: usize) -> &str {
        self.text
            .get(from.saturating_sub(self.base)..to.saturating_sub(self.base))
            .unwrap_or("")
    }

    /// The target of the `INSERT` this caret is in: `INSERT INTO s.t (a, b)` → (`s.t`, [a, b]).
    pub fn insert_target(&self) -> Option<(Vec<Name>, Option<Vec<Name>>)> {
        if !matches!(self.first_word(), "insert" | "upsert" | "replace") {
            return None;
        }
        let into = self.toks.iter().position(|t| t.is_word("into"))?;
        let (chain, end) = chain_from(&self.toks, into + 1)?;
        let mut columns = None;
        if self.toks.get(end).is_some_and(|t| t.is("(")) {
            let mut names = Vec::new();
            for t in &self.toks[end + 1..] {
                if t.is(")") {
                    break;
                }
                names.extend(t.name());
            }
            columns = Some(names);
        }
        Some((chain, columns))
    }

    /// The name after `UPDATE [ONLY]`.
    pub fn update_target(&self) -> Option<Vec<Name>> {
        let at = self.toks.iter().position(|t| t.is_word("update"))?;
        let from = if self.toks.get(at + 1).is_some_and(|t| t.is_word("only")) {
            at + 2
        } else {
            at + 1
        };
        chain_from(&self.toks, from).map(|(c, _)| c)
    }

    /// The table an index hint (`USE INDEX (`) belongs to: the name before the hint, or the one
    /// before the alias that stands before it.
    pub fn hint_table(&self) -> Option<Vec<Name>> {
        let end = self.clause_at;
        let starts_table = |start: usize| {
            start.checked_sub(1).is_some_and(|j| {
                matches!(
                    self.toks[j].lower.as_str(),
                    "from" | "join" | "update" | "into"
                ) || self.toks[j].is(",")
            })
        };
        if let Some((names, start)) = chain_before(&self.toks, end)
            && starts_table(start)
        {
            return Some(names);
        }
        let alias_end = if end >= 2 && self.toks[end - 2].is_word("as") {
            end - 2
        } else {
            end.checked_sub(1)?
        };
        let (names, start) = chain_before(&self.toks, alias_end)?;
        starts_table(start).then_some(names)
    }

    /// The caret follows the closing parenthesis of a `CREATE TABLE` column list, where MySQL's
    /// table options (`ENGINE = …`) go. Not inside the list, and not while a value is awaited.
    pub fn create_table_tail(&self) -> bool {
        if self.first_word() != "create" {
            return false;
        }
        let Some(open) = self.toks.iter().position(|t| t.is("(")) else {
            return false;
        };
        if !self.toks[..open].iter().any(|t| t.is_word("table")) {
            return false;
        }
        let mut depth = 0usize;
        let closed = self.toks[open..].iter().position(|t| {
            if t.is("(") {
                depth += 1;
            } else if t.is(")") {
                depth -= 1;
            }
            depth == 0
        });
        closed.is_some()
            && self
                .toks
                .last()
                .is_some_and(|t| t.text != "=" && t.text != ",")
    }

    /// The caret follows `->` or `->>`, where a JSON path is expected.
    pub fn json_arrow(&self) -> bool {
        self.toks.last().is_some_and(|t| {
            t.kind == TokenKind::Operator && matches!(t.text.as_str(), "->" | "->>")
        })
    }

    /// The right-hand table of the nearest `JOIN` before the caret: its name and alias.
    pub fn join_target(&self) -> Option<(Vec<Name>, Option<Name>)> {
        let mut depth = 0usize;
        for i in (0..self.toks.len()).rev() {
            let t = &self.toks[i];
            if t.is(")") {
                depth += 1;
            } else if t.is("(") {
                depth = depth.saturating_sub(1);
            } else if depth == 0 && t.is_word("join") {
                let mut from = i + 1;
                if self.toks.get(from).is_some_and(|t| t.is_word("lateral")) {
                    from += 1;
                }
                let (chain, mut end) = chain_from(&self.toks, from)?;
                if self.toks.get(end).is_some_and(|t| t.is_word("as")) {
                    end += 1;
                }
                let alias = self
                    .toks
                    .get(end)
                    .filter(|t| !t.is_word("on") && !t.is_word("using"))
                    .filter(|t| t.kind == TokenKind::QuotedIdent || is_name(&t.text))
                    .and_then(Tok::name);
                return Some((chain, alias));
            }
        }
        None
    }

    /// Names already written between the `(` of the current list and the caret.
    pub fn names_in_open_list(&self) -> Vec<Name> {
        let mut depth = 0usize;
        let mut names = Vec::new();
        for t in self.toks.iter().rev() {
            if t.is(")") {
                depth += 1;
            } else if t.is("(") {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            } else if depth == 0 {
                names.extend(
                    t.name()
                        .filter(|_| t.kind != TokenKind::Word || is_name(&t.text)),
                );
            }
        }
        names
    }
}

/// Every token of `text` that is not whitespace or a comment, `base` being its offset in the
/// document.
pub(crate) fn significant_tokens(text: &str, base: usize, dialect: Dialect) -> Vec<Tok> {
    tokenize_with(text, plain_lex(dialect))
        .into_iter()
        .filter(|t| !t.kind.is_trivia())
        .map(|t| Tok {
            kind: t.kind,
            range: base + t.range.start..base + t.range.end,
            text: text[t.range.clone()].to_owned(),
            lower: if t.kind == TokenKind::Word {
                text[t.range.clone()].to_ascii_lowercase()
            } else {
                String::new()
            },
        })
        .collect()
}

/// The `a.b.` before the caret: names, and the offset of the first.
fn qualifier_chain(toks: &[Tok]) -> (Vec<Name>, usize) {
    let mut names = Vec::new();
    let mut start = toks.last().map_or(0, |t| t.range.end);
    let mut i = toks.len() - 1; // the dot
    while i >= 1 {
        let Some(name) = toks[i - 1].name() else {
            break;
        };
        start = toks[i - 1].range.start;
        names.insert(0, name);
        if i >= 3 && toks[i - 2].is(".") {
            i -= 2;
        } else {
            break;
        }
    }
    (names, start)
}

/// A dotted name starting at `from`; the index after it.
pub(crate) fn chain_from(toks: &[Tok], from: usize) -> Option<(Vec<Name>, usize)> {
    let mut names = vec![toks.get(from)?.name()?];
    let mut i = from + 1;
    while toks.get(i).is_some_and(|t| t.is(".")) {
        match toks.get(i + 1).and_then(Tok::name) {
            Some(n) => {
                names.push(n);
                i += 2;
            }
            None => break,
        }
    }
    Some((names, i))
}

/// Words after which a name or an expression is expected, not an operator or a clause.
fn expects_operand(word: &str) -> bool {
    matches!(
        word,
        "select"
            | "distinct"
            | "all"
            | "from"
            | "join"
            | "inner"
            | "left"
            | "right"
            | "full"
            | "cross"
            | "natural"
            | "outer"
            | "lateral"
            | "only"
            | "on"
            | "using"
            | "where"
            | "and"
            | "or"
            | "not"
            | "in"
            | "is"
            | "like"
            | "ilike"
            | "between"
            | "case"
            | "when"
            | "then"
            | "else"
            | "group"
            | "order"
            | "by"
            | "having"
            | "limit"
            | "offset"
            | "set"
            | "values"
            | "into"
            | "update"
            | "delete"
            | "insert"
            | "returning"
            | "union"
            | "intersect"
            | "except"
            | "exists"
            | "any"
            | "some"
            | "table"
            | "truncate"
            | "with"
            | "as"
            | "do"
            | "conflict"
            | "distinct_from"
            | "escape"
            | "similar"
            | "to"
            | "interval"
            | "array"
            | "row"
            | "view"
    )
}

fn ends_operand(t: &Tok) -> bool {
    match t.kind {
        TokenKind::Word => !expects_operand(&t.lower),
        TokenKind::QuotedIdent
        | TokenKind::Number
        | TokenKind::String
        | TokenKind::DollarString
        | TokenKind::Param => true,
        TokenKind::Punct => t.is(")") || t.is("]"),
        _ => false,
    }
}

#[derive(Default)]
struct Scan {
    clause: Clause,
    clause_at: usize,
    call: Option<CallSite>,
    values_element: Option<usize>,
    subquery_start: bool,
}

enum Level {
    Clause(Clause, usize),
    Opener(usize),
    Nothing,
}

fn scan(toks: &[Tok]) -> Scan {
    let mut out = Scan::default();
    let mut end = toks.len();
    let mut innermost = true;
    loop {
        let (level, commas) = scan_level(&toks[..end], toks);
        match level {
            Level::Clause(clause, at) => {
                out.clause = clause;
                out.clause_at = at;
                break;
            }
            Level::Nothing => break,
            Level::Opener(open) => {
                let before = open.checked_sub(1).map(|j| &toks[j]);
                let chain = chain_before(toks, open);
                let first = toks.first().map_or("", |t| t.lower.as_str());
                let insert = matches!(first, "insert" | "upsert" | "replace");
                if let Some((_, start)) = &chain
                    && insert
                    && start
                        .checked_sub(1)
                        .is_some_and(|j| toks[j].is_word("into"))
                {
                    out.clause = Clause::InsertColumns;
                    out.clause_at = *start;
                    break;
                }
                if let Some((_, start)) = &chain
                    && start.checked_sub(1).is_some_and(|j| {
                        matches!(toks[j].lower.as_str(), "table" | "exists") && first == "create"
                    })
                {
                    out.clause = Clause::Other;
                    break;
                }
                if before.is_some_and(|t| t.is_word("index") || t.is_word("key"))
                    && open >= 2
                    && matches!(toks[open - 2].lower.as_str(), "use" | "ignore" | "force")
                {
                    out.clause = Clause::IndexHint;
                    out.clause_at = open - 2;
                    break;
                }
                if before.is_some_and(|t| t.is_word("conflict")) {
                    out.clause = Clause::Conflict;
                    out.clause_at = open - 1;
                    break;
                }
                let values_row = before.is_some_and(|t| t.is_word("values"))
                    || (before.is_some_and(|t| t.is(","))
                        && matches!(
                            scan_level(&toks[..open], toks).0,
                            Level::Clause(Clause::Values, _)
                        ));
                if values_row && innermost {
                    out.values_element = Some(commas);
                    out.clause = Clause::Values;
                    out.clause_at = open;
                    break;
                }
                if before.is_some_and(|t| t.is_word("using")) {
                    out.clause = Clause::Using;
                    out.clause_at = open - 1;
                    break;
                }
                let is_call = chain.as_ref().is_some_and(|(names, _)| {
                    names.len() > 1
                        || names.first().is_some_and(|n| {
                            n.quoted || is_name(&n.text) || is_function_keyword(&n.text)
                        })
                });
                if is_call && let Some((names, _)) = chain {
                    if out.call.is_none() {
                        out.call = Some(CallSite {
                            name: names,
                            arg: commas,
                        });
                    }
                } else if innermost && open + 1 == toks.len() {
                    out.subquery_start = before.is_some_and(|t| {
                        t.kind == TokenKind::Word
                            && matches!(
                                t.lower.as_str(),
                                "as" | "from"
                                    | "join"
                                    | "in"
                                    | "exists"
                                    | "any"
                                    | "all"
                                    | "some"
                                    | "materialized"
                            )
                    }) || before.is_some_and(|t| t.is("("));
                    if before.is_some_and(|t| t.is_word("as") || t.is_word("materialized")) {
                        out.clause = Clause::Start;
                        break;
                    }
                }
                innermost = false;
                end = open;
            }
        }
    }
    out
}

/// Words that are keywords but called like functions.
fn is_function_keyword(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "left"
            | "right"
            | "coalesce"
            | "nullif"
            | "greatest"
            | "least"
            | "cast"
            | "extract"
            | "substring"
            | "trim"
            | "position"
            | "overlay"
            | "exists_fn"
    )
}

/// The dotted name that ends right before token `open`, and the index of its first token.
fn chain_before(toks: &[Tok], open: usize) -> Option<(Vec<Name>, usize)> {
    let mut i = open.checked_sub(1)?;
    toks[i].name()?;
    // Walk back over `a . b . c`.
    while i >= 2 && toks[i - 1].is(".") && toks[i - 2].name().is_some() {
        i -= 2;
    }
    let (names, end) = chain_from(toks, i)?;
    (end == open).then_some((names, i))
}

/// Scan one parenthesis level backwards for the clause keyword that governs it.
fn scan_level(toks: &[Tok], whole: &[Tok]) -> (Level, usize) {
    let mut depth = 0usize;
    let mut commas = 0usize;
    for i in (0..toks.len()).rev() {
        let t = &toks[i];
        if t.is(")") {
            depth += 1;
        } else if t.is("(") {
            if depth == 0 {
                return (Level::Opener(i), commas);
            }
            depth -= 1;
        } else if depth > 0 {
        } else if t.is(",") {
            commas += 1;
        } else if t.kind == TokenKind::Word
            && let Some(c) = clause_of(toks, i, whole)
        {
            return (Level::Clause(c, i), commas);
        }
    }
    (Level::Nothing, commas)
}

fn clause_of(toks: &[Tok], i: usize, whole: &[Tok]) -> Option<Clause> {
    let first = whole.first().map_or("", |t| t.lower.as_str());
    let prev = i.checked_sub(1).map(|j| &toks[j]);
    let prev_is = |w: &str| prev.is_some_and(|t| t.is_word(w));
    let ddl = matches!(
        first,
        "create" | "alter" | "drop" | "comment" | "grant" | "revoke" | "truncate" | "lock"
    );
    Some(match toks[i].lower.as_str() {
        "select" if !ddl => Clause::Select,
        "from" if prev_is("distinct") => return None,
        "from" if prev_is("delete") => Clause::DeleteTarget,
        "from" if !ddl => Clause::From,
        "join" => Clause::Join,
        "on" if prev_is("distinct") => return None,
        "on" if ddl => Clause::TableName,
        "on" => Clause::On,
        "conflict" if prev_is("on") => Clause::Conflict,
        "using" if first == "delete" => Clause::From,
        "using" => Clause::Using,
        "where" => Clause::Where,
        "having" => Clause::Having,
        "by" if prev_is("group") => Clause::GroupBy,
        "by" if prev_is("order") => Clause::OrderBy,
        "set" if i > 0 && first != "set" && !ddl => Clause::Set,
        // `VALUES(col)` inside `ON DUPLICATE KEY UPDATE` is a function, not the clause.
        "values"
            if toks[..i]
                .windows(2)
                .any(|w| w[0].is_word("key") && w[1].is_word("update")) =>
        {
            return None;
        }
        "values" => Clause::Values,
        "returning" => Clause::Returning,
        "limit" | "offset" | "fetch" => Clause::Limit,
        "into" if matches!(first, "insert" | "upsert" | "replace") => Clause::InsertTarget,
        "update" if prev_is("key") => Clause::Set,
        "update" if prev_is("do") || prev_is("for") => return None,
        "update" if first == "update" => Clause::UpdateTarget,
        "union" | "intersect" | "except" => Clause::SetOp,
        "table" | "view" | "truncate" if first != "create" => Clause::TableName,
        _ => return None,
    })
}
