//! PL/pgSQL bodies (Phase 15e): `CREATE FUNCTION/PROCEDURE … LANGUAGE plpgsql` and `DO` blocks.
//!
//! The body is a string to the SQL grammar. This module reads it as a tolerant block structure
//! (declarations, `IF`, loops, `CASE`, exception handlers, assignments) and hands every piece of
//! embedded SQL or expression to the ordinary analysis, so names resolve with the model in
//! reach. Variables are resolved here: parameters, declared variables, loop variables, record
//! fields of a trigger's `NEW`/`OLD`, `FOUND` and the `TG_*` family.
//!
//! What the grammar does not know becomes an opaque statement up to the next `;`: it is never an
//! error. The grammar is in this crate and not in `saveslot-sql` (ADR-073's amendment in 15e):
//! it needs the analysis to resolve names, and the SQL tree never has to carry a second language.

use std::ops::Range;
use std::sync::Arc;

use saveslot_sql::{Dialect, SyntaxKind, SyntaxNode, TokenKind, is_name};

use crate::analysis::{Analysis, FileContext};
use crate::cursor::significant_tokens;
use crate::literal::{Unescaped, unescape};
use crate::scope::{RefKind, Resolved};
use saveslot_core::recording::StepKind;

/// Where a variable comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VarKind {
    Param,
    Local,
    Loop,
    Special,
}

#[derive(Debug, Clone)]
pub(crate) struct Var {
    /// Lower-cased.
    pub name: String,
    /// The name as the server knows it: folded unless it is quoted.
    pub exact: String,
    /// Where it is declared in the file; empty for the specials.
    pub decl: Range<usize>,
    pub kind: VarKind,
    pub used: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Problem {
    Syntax,
    Unresolved,
    Ambiguous,
    /// A construct CockroachDB (checked through v26.4, S21) does not run.
    Crdb,
}

#[derive(Debug, Clone)]
pub(crate) struct Issue {
    pub kind: Problem,
    pub range: Range<usize>,
    pub message: String,
}

/// What reading one body found.
#[derive(Debug, Default)]
pub(crate) struct Parsed {
    pub vars: Vec<Var>,
    pub issues: Vec<Issue>,
    /// Keywords of the language and variable uses, for colouring.
    pub keywords: Vec<Range<usize>>,
    pub variables: Vec<Range<usize>>,
    /// Multi-line blocks, loops, conditions: the places to fold.
    pub folds: Vec<Range<usize>>,
    /// Every use of a variable by position and index into `vars`, for rename and usages later.
    pub uses: Vec<(Range<usize>, usize)>,
    /// The variables in reach from a place of the body text on, for completion.
    pub visible: Vec<(usize, Vec<usize>)>,
    /// The statements in the order they are written, and the final `END` (Phase 17l).
    pub steps: Vec<StepPlace>,
    /// Places of the body text where a statement starts that this reader does not know.
    pub unknown: Vec<usize>,
    /// `COMMIT` and `ROLLBACK`, in the body text.
    pub ends_transaction: Vec<usize>,
}

/// Where a run can be watched, in the body text.
#[derive(Debug, Clone)]
pub(crate) struct StepPlace {
    pub range: Range<usize>,
    /// Where a statement put in front of it runs just before it. The end of a body with handlers
    /// has one place for each way there.
    pub before: Vec<usize>,
    /// Indexes into `vars`, outermost scope first.
    pub visible: Vec<usize>,
    pub kind: StepKind,
}

/// A function or `DO` block with the text of its body.
pub(crate) struct Body {
    pub value: Unescaped,
    /// The body's literal in the file, with its quotes.
    pub literal: Range<usize>,
    pub params: Vec<(String, Range<usize>)>,
    /// Which parameter of the list, from 1, each of `params` is.
    pub positions: Vec<usize>,
    /// The parameters without a name.
    pub unnamed: Vec<usize>,
    /// `RETURNS trigger`, so `NEW`, `OLD` and `TG_*` exist.
    pub trigger: bool,
    /// `RETURNS event_trigger`: `trigger` is set as well.
    pub event_trigger: bool,
    /// Names of the columns of `RETURNS TABLE (…)`, which are variables too.
    pub out_columns: Vec<(String, Range<usize>)>,
    /// The function's own name, which qualifies its parameters (`f.x`).
    pub name: Option<String>,
}

fn token_range(t: &saveslot_sql::SyntaxToken) -> Range<usize> {
    usize::from(t.text_range().start())..usize::from(t.text_range().end())
}

/// The PL/pgSQL bodies of one statement of the file.
pub(crate) fn bodies(a: &Analysis, stmt: &SyntaxNode) -> Vec<Body> {
    let tokens: Vec<_> = stmt
        .children_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| !SyntaxKind::is_trivia(t.kind()))
        .collect();
    let word = |i: usize, w: &str| {
        tokens
            .get(i)
            .is_some_and(|t| t.kind() == SyntaxKind::WORD && t.text().eq_ignore_ascii_case(w))
    };
    let is_do = stmt.kind() == SyntaxKind::OPAQUE_STMT && word(0, "do");
    let is_create = stmt.kind() == SyntaxKind::CREATE_STMT
        && tokens.iter().any(|t| {
            t.kind() == SyntaxKind::WORD
                && matches!(
                    t.text().to_ascii_lowercase().as_str(),
                    "function" | "procedure"
                )
        });
    if !is_do && !is_create {
        return Vec::new();
    }
    // The language: PL/pgSQL unless the statement says another (`DO` defaults to it).
    let language = tokens
        .windows(2)
        .find(|w| w[0].kind() == SyntaxKind::WORD && w[0].text().eq_ignore_ascii_case("language"))
        .map(|w| w[1].text().trim_matches(['\'', '"']).to_ascii_lowercase());
    match (&language, is_do) {
        (Some(l), _) if l != "plpgsql" => return Vec::new(),
        (None, false) => return Vec::new(),
        _ => {}
    }
    let is_string = |t: &saveslot_sql::SyntaxToken| {
        matches!(t.kind(), SyntaxKind::STRING | SyntaxKind::DOLLAR_STRING)
    };
    // A default or a `SET` may have a string of its own: the body stands after `AS`.
    let body_token = if is_do {
        tokens.iter().find(|t| is_string(t))
    } else {
        tokens
            .windows(2)
            .find(|w| {
                w[0].kind() == SyntaxKind::WORD
                    && w[0].text().eq_ignore_ascii_case("as")
                    && is_string(&w[1])
            })
            .map(|w| &w[1])
    };
    let Some(body_token) = body_token else {
        return Vec::new();
    };
    let r = token_range(body_token);
    let Some(raw) = a.text().get(r.clone()) else {
        return Vec::new();
    };
    let Some(value) = unescape(raw, r.start) else {
        return Vec::new();
    };
    let mut params = Vec::new();
    let mut positions = Vec::new();
    let mut unnamed = Vec::new();
    let mut out_columns = Vec::new();
    let mut trigger = false;
    let mut event_trigger = false;
    let mut name = None;
    if is_create {
        name = stmt
            .children()
            .find(|n| n.kind() == SyntaxKind::TARGET_REF)
            .and_then(|n| {
                n.descendants_with_tokens()
                    .filter_map(|e| e.into_token())
                    .filter(|t| matches!(t.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT))
                    .last()
            })
            .map(|t| saveslot_sql::ast::ident_text(&t).to_lowercase());
        let returns = |what: &str| {
            tokens.windows(2).any(|w| {
                w[0].text().eq_ignore_ascii_case("returns")
                    && w[1].text().eq_ignore_ascii_case(what)
            })
        };
        event_trigger = returns("event_trigger");
        trigger = event_trigger || returns("trigger");
        for (i, item) in list_items(&tokens, 0).iter().enumerate() {
            match parameter_name(item) {
                Some(p) => {
                    params.push(p);
                    positions.push(i + 1);
                }
                None => unnamed.push(i + 1),
            }
        }
        if let Some(i) = tokens.windows(2).position(|w| {
            w[0].text().eq_ignore_ascii_case("returns") && w[1].text().eq_ignore_ascii_case("table")
        }) {
            out_columns = list_items(&tokens, i + 2)
                .into_iter()
                .filter_map(|item| parameter_name(&item))
                .collect();
        }
    }
    vec![Body {
        value,
        literal: r,
        params,
        positions,
        unnamed,
        trigger,
        event_trigger,
        out_columns,
        name,
    }]
}

type Item = Vec<saveslot_sql::SyntaxToken>;

/// The comma-separated items of the first parenthesised list at or after token `from`.
fn list_items(tokens: &[saveslot_sql::SyntaxToken], from: usize) -> Vec<Item> {
    let Some(open) = tokens
        .iter()
        .skip(from)
        .position(|t| t.text() == "(")
        .map(|p| p + from)
    else {
        return Vec::new();
    };
    let mut depth = 0usize;
    let mut items: Vec<Item> = vec![Vec::new()];
    for t in &tokens[open..] {
        match t.text() {
            "(" => {
                depth += 1;
                if depth == 1 {
                    continue;
                }
            }
            ")" => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            "," if depth == 1 => {
                items.push(Vec::new());
                continue;
            }
            _ => {}
        }
        if let Some(last) = items.last_mut() {
            last.push(t.clone());
        }
    }
    items.retain(|i| !i.is_empty());
    items
}

/// `[IN|OUT|INOUT|VARIADIC] name type [DEFAULT …]` → the name. A lone type has no name.
fn parameter_name(item: &Item) -> Option<(String, Range<usize>)> {
    let is_ident = |t: &saveslot_sql::SyntaxToken| {
        matches!(t.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT)
    };
    let is_word = |t: &saveslot_sql::SyntaxToken, words: &[&str]| {
        t.kind() == SyntaxKind::WORD && words.contains(&t.text().to_ascii_lowercase().as_str())
    };
    // `IN OUT` is a mode too.
    let mut rest = item
        .iter()
        .skip_while(|t| is_word(t, &["in", "out", "inout", "variadic"]));
    let first = rest.next().filter(|t| is_ident(t))?;
    // A name needs a type after it: not a dot, a size or a default, and not the rest of the type.
    let next = rest.next().filter(|t| is_ident(t))?;
    if is_word(next, &["default", "array", "varying", "precision"])
        || is_word(
            first,
            &[
                "character",
                "timestamp",
                "time",
                "bit",
                "national",
                "interval",
            ],
        )
    {
        return None;
    }
    let name = saveslot_sql::ast::ident_text(first);
    Some((name.to_lowercase(), token_range(first)))
}

// ---- the parser -------------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Tk {
    kind: TokenKind,
    /// In the body text.
    range: Range<usize>,
    /// Lower-cased words; the text of anything else.
    text: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Chunk {
    Sql,
    Expr,
    /// Only variables are looked up; nothing is reported.
    Loose,
}

struct P<'a> {
    a: &'a Analysis,
    body: &'a Body,
    text: &'a str,
    toks: Vec<Tk>,
    i: usize,
    out: Parsed,
    /// Variable indexes, innermost scope last.
    scopes: Vec<Vec<usize>>,
    labels: Vec<String>,
    depth: usize,
    /// The next block is the body's own.
    outermost: bool,
    /// Where the label of the next statement starts.
    label_at: Option<usize>,
    /// In a handler of the body's own block.
    in_handler: bool,
}

/// The words an SQL statement can start with in a body. Anything else is not guessed at.
const SQL_STARTS: &[&str] = &[
    "select", "with", "values", "table", "insert", "update", "delete", "merge", "truncate", "call",
    "copy", "do", "create", "alter", "drop", "comment", "grant", "revoke", "set", "reset", "show",
    "lock", "analyze", "explain", "refresh", "reindex", "cluster", "notify", "listen", "unlisten",
    "security", "import",
];

/// `name` as the server folds it.
pub(crate) fn exact_name(written: &str) -> String {
    match written.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        Some(quoted) => quoted.replace("\"\"", "\""),
        None => written.to_ascii_lowercase(),
    }
}

const MAX_DEPTH: usize = 100;

pub(crate) fn parse(a: &Analysis, body: &Body) -> Parsed {
    let text = body.value.text.as_str();
    let toks: Vec<Tk> = significant_tokens(text, 0, Dialect::Postgres)
        .into_iter()
        .map(|t| Tk {
            text: if t.kind == TokenKind::Word {
                t.text.to_ascii_lowercase()
            } else {
                t.text
            },
            kind: t.kind,
            range: t.range,
        })
        .collect();
    let labels = body.name.iter().cloned().collect();
    let mut p = P {
        a,
        body,
        text,
        toks,
        i: 0,
        out: Parsed::default(),
        scopes: vec![Vec::new()],
        labels,
        depth: 0,
        outermost: true,
        label_at: None,
        in_handler: false,
    };
    for (name, range) in body.params.iter().chain(&body.out_columns) {
        let written = a.text().get(range.clone()).unwrap_or(name);
        p.declare(written, range.clone(), VarKind::Param);
    }
    // `$1`, `$2`, … name the parameters by position.
    for special in ["found", "sqlstate", "sqlerrm"] {
        p.special(special);
    }
    if body.trigger {
        for s in [
            "new",
            "old",
            "tg_name",
            "tg_when",
            "tg_level",
            "tg_op",
            "tg_relid",
            "tg_relname",
            "tg_table_name",
            "tg_table_schema",
            "tg_nargs",
            "tg_argv",
            "tg_tag",
            "tg_event",
        ] {
            p.special(s);
        }
    }
    p.document();
    p.out
}

impl P<'_> {
    fn special(&mut self, name: &str) {
        let at = self.out.vars.len();
        self.out.vars.push(Var {
            name: name.to_owned(),
            exact: name.to_owned(),
            decl: 0..0,
            kind: VarKind::Special,
            used: true,
        });
        if let Some(s) = self.scopes.first_mut() {
            s.push(at);
        }
    }

    /// `written`: the name with its quotes.
    fn declare(&mut self, written: &str, decl: Range<usize>, kind: VarKind) -> usize {
        let at = self.out.vars.len();
        self.out.vars.push(Var {
            name: written.trim_matches('"').to_lowercase(),
            exact: exact_name(written),
            decl,
            kind,
            used: false,
        });
        if let Some(s) = self.scopes.last_mut() {
            s.push(at);
        }
        at
    }

    fn lookup(&self, name: &str) -> Option<usize> {
        self.scopes
            .iter()
            .rev()
            .flat_map(|s| s.iter().rev())
            .copied()
            .find(|&v| self.out.vars[v].name == name)
    }

    fn file(&self, r: Range<usize>) -> Range<usize> {
        self.body.value.range(r)
    }

    fn issue(&mut self, kind: Problem, r: Range<usize>, message: impl Into<String>) {
        let range = self.file(r);
        self.out.issues.push(Issue {
            kind,
            range,
            message: message.into(),
        });
    }

    // -- token cursor --

    fn peek(&self) -> Option<&Tk> {
        self.toks.get(self.i)
    }

    fn is_word(&self, w: &str) -> bool {
        self.peek()
            .is_some_and(|t| t.kind == TokenKind::Word && t.text == w)
    }

    fn is_punct(&self, p: &str) -> bool {
        self.peek().is_some_and(|t| {
            t.text == p && !matches!(t.kind, TokenKind::String | TokenKind::QuotedIdent)
        })
    }

    fn keyword(&mut self) -> Option<Range<usize>> {
        let r = self.peek()?.range.clone();
        self.out.keywords.push(self.file(r.clone()));
        self.i += 1;
        Some(r)
    }

    fn eat_word(&mut self, w: &str) -> bool {
        if self.is_word(w) {
            self.keyword();
            true
        } else {
            false
        }
    }

    fn expect_word(&mut self, w: &str) -> bool {
        if self.eat_word(w) {
            return true;
        }
        let at = self
            .peek()
            .map(|t| t.range.clone())
            .unwrap_or_else(|| self.end());
        self.issue(
            Problem::Syntax,
            at,
            format!("`{}` is expected here.", w.to_uppercase()),
        );
        false
    }

    fn end(&self) -> Range<usize> {
        let n = self.text.len();
        n.saturating_sub(1)..n.max(1)
    }

    fn eat_semicolon(&mut self) {
        if self.peek().is_some_and(|t| t.kind == TokenKind::Semicolon) {
            self.i += 1;
        } else if self.peek().is_some() {
            // Missing `;`: say so once and carry on with what follows.
            let at = self.toks[self.i].range.clone();
            self.issue(Problem::Syntax, at, "`;` is expected before this.");
        }
    }

    /// Skips to just after the next `;` at the same nesting (error recovery).
    fn skip_statement(&mut self) {
        let mut depth = 0i32;
        while let Some(t) = self.peek() {
            match (t.kind, t.text.as_str()) {
                (TokenKind::Semicolon, _) if depth <= 0 => {
                    self.i += 1;
                    return;
                }
                (_, "(") => depth += 1,
                (_, ")") => depth -= 1,
                _ => {}
            }
            self.i += 1;
        }
    }

    /// The range of tokens up to (not including) a stop word at depth 0, or the next `;`.
    fn scan_until(&mut self, stops: &[&str]) -> Range<usize> {
        let start = self.i;
        let (mut depth, mut cases) = (0i32, 0i32);
        while let Some(t) = self.toks.get(self.i) {
            if t.kind == TokenKind::Word {
                match t.text.as_str() {
                    "case" => cases += 1,
                    "end" if cases > 0 => cases -= 1,
                    w if depth == 0 && cases == 0 && stops.contains(&w) => break,
                    _ => {}
                }
            } else if t.kind == TokenKind::Semicolon && depth <= 0 && cases == 0 {
                break;
            } else if t.text == "(" {
                depth += 1;
            } else if t.text == ")" {
                depth -= 1;
            }
            self.i += 1;
        }
        start..self.i
    }

    // -- chunks --

    /// Resolves the names of `toks[range]` as SQL or as an expression.
    fn chunk(&mut self, range: Range<usize>, kind: Chunk) {
        self.chunk_with(range, kind, &[]);
    }

    fn chunk_with(&mut self, range: Range<usize>, kind: Chunk, extra: &[String]) {
        let Some(first) = self.toks.get(range.start) else {
            return;
        };
        let (Some(start), Some(end)) = (
            Some(first.range.start),
            range
                .end
                .checked_sub(1)
                .and_then(|i| self.toks.get(i))
                .map(|t| t.range.end),
        ) else {
            return;
        };
        if end <= start {
            return;
        }
        let mut sql = self.text[start..end].to_owned();
        // Blank what is not SQL, keeping every offset: `INTO target`.
        let mut skip: Vec<Range<usize>> = Vec::new();
        let mut targets: Vec<Range<usize>> = Vec::new();
        if kind == Chunk::Sql
            && matches!(
                self.toks[range.start].text.as_str(),
                "select" | "with" | "values" | "table"
            )
        {
            let mut depth = 0i32;
            let mut j = range.start;
            while j < range.end {
                let t = &self.toks[j];
                if t.text == "(" {
                    depth += 1;
                } else if t.text == ")" {
                    depth -= 1;
                } else if depth == 0 && t.kind == TokenKind::Word && t.text == "into" {
                    let from = t.range.start;
                    let mut k = j + 1;
                    if self.toks.get(k).is_some_and(|t| t.text == "strict") {
                        k += 1;
                    }
                    let mut to = self.toks[j].range.end;
                    while let Some(t) = self.toks.get(k).filter(|_| k < range.end) {
                        if t.kind == TokenKind::Word && is_name(&t.text)
                            || t.kind == TokenKind::QuotedIdent
                            || t.text == "."
                            || t.text == ","
                        {
                            if matches!(t.kind, TokenKind::Word | TokenKind::QuotedIdent) {
                                targets.push(t.range.clone());
                            }
                            to = t.range.end;
                            k += 1;
                        } else {
                            break;
                        }
                    }
                    skip.push(from..to);
                    j = k;
                    continue;
                }
                j += 1;
            }
        }
        for s in &skip {
            let (a, b) = (s.start - start, s.end - start);
            sql.replace_range(a..b, &" ".repeat(b - a));
        }
        for t in &targets {
            let name = self.text[t.clone()].trim_matches('"').to_lowercase();
            if let Some(v) = self.lookup(&name) {
                self.out.vars[v].used = true;
                let r = self.file(t.clone());
                self.out.uses.push((r.clone(), v));
                self.out.variables.push(r);
            }
        }
        let (prefix, shift) = if kind == Chunk::Sql {
            ("", 0usize)
        } else {
            ("SELECT ", 7usize)
        };
        let analysed = format!("{prefix}{sql}");
        let a = Analysis::new(
            &analysed,
            Dialect::Postgres,
            Arc::clone(self.a.snapshot()),
            FileContext::default(),
        );
        let visible = |p: &Self, name: &str| -> Option<usize> { p.lookup(name) };
        for r in a.references() {
            if r.kind != RefKind::Column {
                continue;
            }
            let Some(written) = analysed.get(r.range.clone()) else {
                continue;
            };
            let parts: Vec<String> = crate::insight::name_parts(&a, &r.range)
                .into_iter()
                .map(|p| p.name.text.to_lowercase())
                .collect();
            let Some(last) = crate::insight::name_parts(&a, &r.range)
                .last()
                .map(|p| p.range.clone())
            else {
                continue;
            };
            let at = |x: &Range<usize>| start + x.start - shift..start + x.end - shift;
            let first_name = parts.first().cloned().unwrap_or_default();
            let qualified = parts.len() > 1;
            let extra_hit = extra.contains(&first_name);
            let var = visible(self, &first_name);
            match &r.resolved {
                Resolved::Column { .. } | Resolved::CteColumn { .. } | Resolved::Alias { .. }
                    if !qualified =>
                {
                    // `SET name = …` and `INSERT INTO t (name)` name a column; they are not expressions.
                    let names_a_column = a
                        .syntax()
                        .token_at_offset(u32::try_from(r.range.start).unwrap_or(0).into())
                        .right_biased()
                        .is_some_and(|t| {
                            t.parent_ancestors().any(|n| {
                                n.kind() == SyntaxKind::COLUMN_LIST
                                    || (n.kind() == SyntaxKind::SET_ITEM
                                        && n.children().next().is_some_and(|c| {
                                            let cr = crate::classify::node_range(&c);
                                            cr.start <= r.range.start && r.range.end <= cr.end
                                        }))
                            })
                        });
                    if names_a_column {
                        continue;
                    }
                    if let (Some(v), false) = (var, extra_hit) {
                        // The server stops with "column reference is ambiguous" (the default of
                        // `plpgsql.variable_conflict`).
                        self.out.vars[v].used = true;
                        let note = format!(
                            "`{}` is both a column and a variable; qualify it with the table or the block label.",
                            written.trim_matches('"')
                        );
                        self.issue(Problem::Ambiguous, at(&last), note);
                    }
                }
                Resolved::NotFound | Resolved::Unknown => {
                    if let Some(v) = var.filter(|_| !qualified || true) {
                        // `rec.field`, `label.var` and plain variables.
                        self.out.vars[v].used = true;
                        let first = crate::insight::name_parts(&a, &r.range)
                            .first()
                            .map(|p| p.range.clone())
                            .unwrap_or(last.clone());
                        let fr = self.file(at(&first));
                        self.out.uses.push((fr.clone(), v));
                        self.out.variables.push(fr);
                    } else if extra_hit {
                    } else if kind != Chunk::Loose
                        // An expression has no FROM: nothing the model has not loaded could hold the name.
                        && (matches!(r.resolved, Resolved::NotFound) || (kind == Chunk::Expr && matches!(r.resolved, Resolved::Unknown)))
                    {
                        let label = self.labels.contains(&first_name);
                        if !(qualified && label) {
                            self.issue(
                                Problem::Unresolved,
                                at(&last),
                                format!(
                                    "`{}` is not a variable, parameter or column here.",
                                    written.trim_matches('"')
                                ),
                            );
                        }
                    }
                }
                _ => {}
            }
        }
        if kind == Chunk::Loose {
            self.loose_names(range);
        }
    }

    /// Marks the variables named by the identifiers of `toks[range]`.
    fn loose_names(&mut self, range: Range<usize>) {
        for j in range {
            let t = self.toks[j].clone();
            if matches!(t.kind, TokenKind::Word | TokenKind::QuotedIdent) {
                let name = t.text.trim_matches('"').to_lowercase();
                if let Some(v) = self.lookup(&name) {
                    self.out.vars[v].used = true;
                    let r = self.file(t.range);
                    self.out.uses.push((r.clone(), v));
                    self.out.variables.push(r);
                }
            }
        }
    }

    // -- structure --

    fn document(&mut self) {
        if self.toks.is_empty() {
            self.issue(
                Problem::Syntax,
                0..self.text.len().max(1),
                "The body is empty: a PL/pgSQL body needs BEGIN … END.",
            );
            return;
        }
        self.options();
        if self.is_punct("<<") {
            self.label();
        }
        self.block();
        if self.peek().is_some_and(|t| t.kind == TokenKind::Semicolon) {
            self.i += 1;
        }
        if let Some(t) = self.peek() {
            let r = t.range.clone();
            self.issue(
                Problem::Syntax,
                r,
                "Text after the final END is not allowed.",
            );
        }
    }

    /// `#variable_conflict use_column` and its like: a `#`, a name and a value.
    fn options(&mut self) {
        while self.is_punct("#") {
            self.i += 1;
            for _ in 0..2 {
                if self.peek().is_some_and(|t| t.kind == TokenKind::Word) {
                    self.keyword();
                }
            }
        }
    }

    fn label(&mut self) {
        // `<<name>>`
        self.i += 1;
        if let Some(t) = self.peek().cloned() {
            self.labels.push(t.text.trim_matches('"').to_lowercase());
            self.i += 1;
        }
        if self.is_punct(">>") {
            self.i += 1;
        } else {
            let at = self
                .peek()
                .map(|t| t.range.clone())
                .unwrap_or_else(|| self.end());
            self.issue(Problem::Syntax, at, "`>>` is expected to close the label.");
        }
    }

    fn block(&mut self) {
        let outermost = std::mem::take(&mut self.outermost);
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.depth -= 1;
            let at = self
                .peek()
                .map(|t| t.range.clone())
                .unwrap_or_else(|| self.end());
            self.issue(Problem::Syntax, at, "The blocks are nested too deeply.");
            self.i = self.toks.len();
            return;
        }
        self.scopes.push(Vec::new());
        let open = self.peek().map(|t| t.range.start).unwrap_or(0);
        if self.eat_word("declare") {
            self.declarations();
        }
        if !self.expect_word("begin") {
            self.scopes.pop();
            self.depth -= 1;
            self.skip_statement();
            return;
        }
        if let Some(t) = self.peek() {
            let at = t.range.start;
            self.mark_visible(at);
        }
        self.statements(&["end", "exception"]);
        let ran_before_the_end = !self.out.steps.is_empty();
        let mut ends: Vec<usize> = self.peek().map(|t| t.range.start).into_iter().collect();
        if self.eat_word("exception") {
            self.in_handler |= outermost;
            let mut handlers = 0;
            while self.is_word("when") {
                if handlers > 0 {
                    ends.extend(self.peek().map(|t| t.range.start));
                }
                handlers += 1;
                self.keyword();
                let cond = self.scan_until(&["then"]);
                for j in cond {
                    // Condition names (`unique_violation`) and `SQLSTATE '23505'`.
                    let _ = j;
                }
                self.expect_word("then");
                self.statements(&["when", "end"]);
            }
            ends.extend(self.peek().map(|t| t.range.start));
        }
        if let Some(end) = self.peek().filter(|_| outermost) {
            let range = end.range.clone();
            let kind = match ran_before_the_end {
                true => StepKind::End,
                false => StepKind::First,
            };
            self.step(range, ends, kind);
        }
        let close = self.peek().map(|t| t.range.end).unwrap_or(self.text.len());
        if self.expect_word("end") {
            // `END label`
            if self
                .peek()
                .is_some_and(|t| t.kind == TokenKind::Word || t.kind == TokenKind::QuotedIdent)
                && !self.is_punct(";")
            {
                self.i += 1;
            }
        }
        self.fold(open..close);
        self.scopes.pop();
        self.depth -= 1;
    }

    fn fold(&mut self, r: Range<usize>) {
        let file = self.file(r.clone());
        if self.text.get(r).is_some_and(|t| t.contains('\n')) {
            self.out.folds.push(file);
        }
    }

    fn declarations(&mut self) {
        while let Some(t) = self.peek().cloned() {
            if t.kind == TokenKind::Word && t.text == "begin" {
                return;
            }
            if self.is_punct("<<") {
                return;
            }
            if !matches!(t.kind, TokenKind::Word | TokenKind::QuotedIdent) {
                self.issue(
                    Problem::Syntax,
                    t.range.clone(),
                    "A variable name is expected here.",
                );
                self.skip_statement();
                continue;
            }
            self.i += 1;
            // `name CURSOR [(args)] FOR query;`, `name ALIAS FOR x;`, `name [CONSTANT] type [:= expr];`
            let rest = self.scan_until(&[]);
            let is_cursor = rest.clone().any(|j| self.toks[j].text == "cursor");
            let init = rest.clone().position(|j| {
                matches!(self.toks[j].text.as_str(), ":=" | "default")
                    || (self.toks[j].text == "=" && self.toks[j].kind == TokenKind::Operator)
            });
            let decl = self.file(t.range.clone());
            if is_cursor {
                let mut args = Vec::new();
                if let Some(open) = rest.clone().find(|&j| self.toks[j].text == "(") {
                    let mut j = open + 1;
                    while j < rest.end && self.toks[j].text != ")" {
                        if matches!(self.toks[j].kind, TokenKind::Word | TokenKind::QuotedIdent)
                            && (j == open + 1 || self.toks[j - 1].text == ",")
                        {
                            args.push(self.toks[j].text.trim_matches('"').to_lowercase());
                        }
                        j += 1;
                    }
                }
                if let Some(f) = rest.clone().find(|&j| self.toks[j].text == "for") {
                    self.chunk_with(f + 1..rest.end, Chunk::Sql, &args);
                }
            } else if let Some(p) = init {
                let from = rest.start + p + 1;
                if from < rest.end {
                    self.chunk(from..rest.end, Chunk::Expr);
                }
            }
            self.declare(&t.text, decl, VarKind::Local);
            self.eat_semicolon();
        }
    }

    /// Statements until one of `stops` (a word at the start of a statement) or the end.
    fn statements(&mut self, stops: &[&str]) {
        while let Some(t) = self.peek() {
            if t.kind == TokenKind::Word && stops.contains(&t.text.as_str()) {
                return;
            }
            let before = self.i;
            self.statement();
            if self.i == before {
                // Never loop on a token nothing consumed.
                self.i += 1;
            }
        }
    }

    fn step(&mut self, range: Range<usize>, before: Vec<usize>, kind: StepKind) {
        let visible = self.scopes.iter().flatten().copied().collect();
        self.out.steps.push(StepPlace {
            range,
            before,
            visible,
            kind,
        });
    }

    fn mark_visible(&mut self, at: usize) {
        let names: Vec<usize> = self.scopes.iter().flatten().copied().collect();
        self.out.visible.push((at, names));
    }

    fn statement(&mut self) {
        // Nested IF/LOOP/CASE recurse through here; a hostile body must not exhaust the stack.
        if self.depth >= MAX_DEPTH {
            let at = self
                .peek()
                .map(|t| t.range.clone())
                .unwrap_or_else(|| self.end());
            self.issue(Problem::Syntax, at, "The statements are nested too deeply.");
            self.i = self.toks.len();
            return;
        }
        self.depth += 1;
        self.statement_inner();
        self.depth -= 1;
    }

    fn statement_inner(&mut self) {
        let Some(first) = self.peek().cloned() else {
            return;
        };
        self.mark_visible(first.range.start);
        if first.kind == TokenKind::Semicolon {
            self.i += 1;
            return;
        }
        if self.is_punct("<<") {
            self.label_at.get_or_insert(first.range.start);
            self.label();
            return;
        }
        let start = self.label_at.take().unwrap_or(first.range.start);
        let at = self.out.steps.len();
        let kind = match at {
            0 if !self.in_handler => StepKind::First,
            _ => StepKind::Statement,
        };
        self.step(start..first.range.end, vec![start], kind);
        self.known_statement(&first);
        // The statement's end is known only now; those inside it came after it.
        let end = self
            .i
            .checked_sub(1)
            .and_then(|i| self.toks.get(i))
            .map_or(first.range.end, |t| t.range.end);
        if let Some(step) = self.out.steps.get_mut(at) {
            step.range.end = end.max(first.range.end);
        }
    }

    fn known_statement(&mut self, first: &Tk) {
        let w = first.text.as_str();
        if first.kind != TokenKind::Word {
            return self.generic();
        }
        match w {
            "declare" | "begin" => {
                self.block();
                self.eat_semicolon();
            }
            "if" => self.if_statement(),
            "loop" => self.loop_statement(&[]),
            "while" => {
                let start = self.peek().map(|t| t.range.start).unwrap_or(0);
                self.keyword();
                let c = self.scan_until(&["loop"]);
                self.chunk(c, Chunk::Expr);
                self.loop_body(start);
            }
            "for" => self.for_statement(),
            "foreach" => self.foreach_statement(),
            "case" => self.case_statement(),
            "exit" | "continue" => {
                self.keyword();
                if self.peek().is_some_and(|t| t.kind == TokenKind::Word) && !self.is_word("when") {
                    self.i += 1;
                }
                if self.eat_word("when") {
                    let c = self.scan_until(&[]);
                    self.chunk(c, Chunk::Expr);
                }
                self.eat_semicolon();
            }
            "return" => {
                self.keyword();
                if self.is_word("next") {
                    self.keyword();
                    let c = self.scan_until(&[]);
                    self.chunk(c, Chunk::Expr);
                } else if self.is_word("query") {
                    self.keyword();
                    if self.is_word("execute") {
                        self.keyword();
                        let c = self.scan_until(&["using"]);
                        self.chunk(c, Chunk::Expr);
                        if self.eat_word("using") {
                            let c = self.scan_until(&[]);
                            self.chunk(c, Chunk::Expr);
                        }
                    } else {
                        let c = self.scan_until(&[]);
                        self.chunk(c, Chunk::Sql);
                    }
                } else {
                    let c = self.scan_until(&[]);
                    if !c.is_empty() {
                        self.chunk(c, Chunk::Expr);
                    }
                }
                self.eat_semicolon();
            }
            "raise" => self.raise(),
            "perform" => {
                self.keyword();
                let c = self.scan_until(&[]);
                self.chunk(c, Chunk::Expr);
                self.eat_semicolon();
                self.crdb(first.range.clone(), "PERFORM");
            }
            "execute" => {
                self.keyword();
                let c = self.scan_until(&["into", "using"]);
                self.chunk(c, Chunk::Expr);
                if self.eat_word("into") {
                    self.eat_word("strict");
                    let t = self.scan_until(&["using"]);
                    self.loose_names(t);
                }
                if self.eat_word("using") {
                    let c = self.scan_until(&[]);
                    self.chunk(c, Chunk::Expr);
                }
                self.eat_semicolon();
                self.crdb(first.range.clone(), "EXECUTE");
            }
            "get" => {
                self.keyword();
                let c = self.scan_until(&[]);
                self.loose_names(c);
                self.eat_semicolon();
                self.crdb(first.range.clone(), "GET DIAGNOSTICS");
            }
            "open" | "fetch" | "move" | "close" => {
                self.keyword();
                let c = self.scan_until(&["for"]);
                self.loose_names(c);
                if self.eat_word("for") {
                    if self.eat_word("execute") {
                        let c = self.scan_until(&["using"]);
                        self.chunk(c, Chunk::Expr);
                        if self.eat_word("using") {
                            let c = self.scan_until(&[]);
                            self.chunk(c, Chunk::Expr);
                        }
                    } else {
                        let c = self.scan_until(&[]);
                        self.chunk(c, Chunk::Sql);
                    }
                } else {
                    let c = self.scan_until(&[]);
                    self.loose_names(c);
                }
                self.eat_semicolon();
            }
            "assert" => {
                self.keyword();
                let c = self.scan_until(&[]);
                self.chunk(c, Chunk::Expr);
                self.eat_semicolon();
            }
            "null" => {
                self.keyword();
                self.eat_semicolon();
            }
            "commit" | "rollback" => {
                self.out.ends_transaction.push(first.range.start);
                self.keyword();
                let _ = self.scan_until(&[]);
                self.eat_semicolon();
            }
            _ => self.generic(),
        }
    }

    /// An assignment, or SQL.
    fn generic(&mut self) {
        let start = self.i;
        let head = self.scan_until(&[]);
        let toks: Vec<Tk> = head.clone().map(|j| self.toks[j].clone()).collect();
        // `target[.field | [index]]* (:= | =) expression`
        let mut depth = 0i32;
        let assign = toks.iter().position(|t| {
            if t.text == "(" || t.text == "[" {
                depth += 1;
            } else if t.text == ")" || t.text == "]" {
                depth -= 1;
            }
            depth == 0 && (t.text == ":=" || (t.text == "=" && t.kind == TokenKind::Operator))
        });
        let ident_first = toks.first().is_some_and(|t| match t.kind {
            TokenKind::Word => is_name(&t.text),
            TokenKind::QuotedIdent => true,
            _ => false,
        });
        // Two names side by side (`UPDATE users SET a = b`) are SQL, not a target.
        let adjacent = |p: usize| {
            toks[..p].windows(2).any(|w| {
                matches!(w[0].kind, TokenKind::Word | TokenKind::QuotedIdent)
                    && matches!(w[1].kind, TokenKind::Word | TokenKind::QuotedIdent)
            })
        };
        match assign {
            Some(p)
                if ident_first
                    && !adjacent(p)
                    && toks[..p].iter().all(|t| {
                        matches!(
                            t.kind,
                            TokenKind::Word | TokenKind::QuotedIdent | TokenKind::Number
                        ) || matches!(t.text.as_str(), "." | "[" | "]")
                    }) =>
            {
                self.loose_names(start..start + p.min(1));
                // Subscripts are expressions.
                self.loose_names(start + 1..start + p);
                self.chunk(start + p + 1..head.end, Chunk::Expr);
            }
            _ => {
                if head.is_empty() {
                    let at = self
                        .peek()
                        .map(|t| t.range.clone())
                        .unwrap_or_else(|| self.end());
                    self.issue(Problem::Syntax, at, "A statement is expected here.");
                    self.i += 1;
                    return;
                }
                let known = toks.first().is_some_and(|t| {
                    t.kind == TokenKind::Word && SQL_STARTS.contains(&t.text.as_str())
                });
                // A body of statements inside the statement: its end is not at the first `;`.
                let atomic = toks
                    .windows(2)
                    .any(|w| w[0].text == "begin" && w[1].text == "atomic");
                if let Some(t) = toks.first().filter(|_| !known || atomic) {
                    self.out.unknown.push(t.range.start);
                }
                self.chunk(head, Chunk::Sql);
            }
        }
        self.eat_semicolon();
    }

    fn if_statement(&mut self) {
        let open = self.peek().map(|t| t.range.start).unwrap_or(0);
        self.keyword();
        let c = self.scan_until(&["then"]);
        self.chunk(c, Chunk::Expr);
        self.expect_word("then");
        self.statements(&["elsif", "elseif", "else", "end"]);
        while self.is_word("elsif") || self.is_word("elseif") {
            self.keyword();
            let c = self.scan_until(&["then"]);
            self.chunk(c, Chunk::Expr);
            self.expect_word("then");
            self.statements(&["elsif", "elseif", "else", "end"]);
        }
        if self.eat_word("else") {
            self.statements(&["end"]);
        }
        let ok = self.expect_word("end") && self.expect_word("if");
        let close = self
            .toks
            .get(self.i.saturating_sub(1))
            .map(|t| t.range.end)
            .unwrap_or(open);
        if ok {
            self.fold(open..close);
        }
        self.eat_semicolon();
    }

    fn loop_statement(&mut self, _unused: &[&str]) {
        let start = self.peek().map(|t| t.range.start).unwrap_or(0);
        self.loop_body(start);
    }

    /// `LOOP statements END LOOP [label];` with the `LOOP` word next.
    fn loop_body(&mut self, start: usize) {
        self.expect_word("loop");
        self.statements(&["end"]);
        let ok = self.expect_word("end") && self.expect_word("loop");
        if ok {
            // `END LOOP label`
            if self
                .peek()
                .is_some_and(|t| matches!(t.kind, TokenKind::Word | TokenKind::QuotedIdent))
            {
                self.i += 1;
            }
            let close = self
                .toks
                .get(self.i.saturating_sub(1))
                .map(|t| t.range.end)
                .unwrap_or(start);
            self.fold(start..close);
        }
        self.eat_semicolon();
    }

    fn for_statement(&mut self) {
        let start = self.peek().map(|t| t.range.start).unwrap_or(0);
        self.keyword();
        let Some(var) = self
            .peek()
            .cloned()
            .filter(|t| matches!(t.kind, TokenKind::Word | TokenKind::QuotedIdent))
        else {
            let at = self
                .peek()
                .map(|t| t.range.clone())
                .unwrap_or_else(|| self.end());
            self.issue(
                Problem::Syntax,
                at,
                "A loop variable is expected after FOR.",
            );
            self.skip_statement();
            return;
        };
        self.i += 1;
        // `FOR a, b IN …` (a record's targets are not supported in loops over queries): extra names.
        let mut names = vec![var];
        while self.is_punct(",") {
            self.i += 1;
            if let Some(t) = self.peek().cloned() {
                names.push(t);
                self.i += 1;
            }
        }
        self.expect_word("in");
        self.scopes.push(Vec::new());
        for n in &names {
            let decl = self.file(n.range.clone());
            self.declare(&n.text, decl, VarKind::Loop);
        }
        let header_start = self.i;
        let header = self.scan_until(&["loop"]);
        let is_range = header.clone().any(|j| self.toks[j].text.contains(".."));
        if self
            .toks
            .get(header_start)
            .is_some_and(|t| t.text == "execute")
        {
            self.crdb(self.toks[header_start].range.clone(), "FOR … IN EXECUTE");
            self.out
                .keywords
                .push(self.file(self.toks[header_start].range.clone()));
            let usingp = header
                .clone()
                .find(|&j| self.toks[j].text == "using")
                .unwrap_or(header.end);
            self.chunk(header_start + 1..usingp, Chunk::Expr);
            if usingp < header.end {
                self.chunk(usingp + 1..header.end, Chunk::Expr);
            }
        } else if is_range {
            // `a .. b [BY n]` → `a , b , n`
            self.range_header(header);
        } else if header.is_empty() {
            self.issue(
                Problem::Syntax,
                self.peek()
                    .map(|t| t.range.clone())
                    .unwrap_or_else(|| self.end()),
                "A range or a query is expected after IN.",
            );
        } else if self
            .toks
            .get(header_start)
            .is_some_and(|t| matches!(t.text.as_str(), "select" | "with" | "values" | "table"))
        {
            self.crdb(self.toks[header_start].range.clone(), "FOR … IN query");
            self.chunk(header, Chunk::Sql);
        } else {
            // A cursor variable.
            self.loose_names(header);
        }
        self.loop_body(start);
        self.scopes.pop();
    }

    fn range_header(&mut self, header: Range<usize>) {
        // The bounds are expressions; `..`, `BY` and `REVERSE` are not part of them.
        let mut text_toks = Vec::new();
        for j in header {
            text_toks.push(j);
        }
        let mut seg_start = None;
        let flush = |p: &mut Self, from: Option<usize>, to: usize| {
            if let Some(f) = from.filter(|f| *f < to) {
                p.chunk(f..to, Chunk::Expr);
            }
        };
        for j in text_toks.iter().copied() {
            let t = self.toks[j].clone();
            let is_sep = t.text.contains("..")
                || (t.kind == TokenKind::Word && matches!(t.text.as_str(), "by" | "reverse"));
            if is_sep {
                flush(self, seg_start.take(), j);
                if t.kind == TokenKind::Word {
                    self.out
                        .keywords
                        .push(self.body.value.range(t.range.clone()));
                }
            } else if seg_start.is_none() {
                seg_start = Some(j);
            }
        }
        if let Some(&last) = text_toks.last() {
            flush(self, seg_start.take(), last + 1);
        }
    }

    fn foreach_statement(&mut self) {
        let start = self.peek().map(|t| t.range.start).unwrap_or(0);
        self.keyword();
        self.crdb(self.toks[self.i - 1].range.clone(), "FOREACH");
        let Some(var) = self.peek().cloned() else {
            return;
        };
        self.i += 1;
        self.scopes.push(Vec::new());
        let decl = self.file(var.range.clone());
        self.declare(&var.text, decl, VarKind::Loop);
        let head = self.scan_until(&["loop"]);
        let array = head
            .clone()
            .find(|&j| self.toks[j].text == "array")
            .map(|j| j + 1)
            .unwrap_or(head.start);
        self.chunk(array..head.end, Chunk::Expr);
        self.loop_body(start);
        self.scopes.pop();
    }

    fn case_statement(&mut self) {
        let open = self.peek().map(|t| t.range.start).unwrap_or(0);
        self.keyword();
        self.crdb(self.toks[self.i - 1].range.clone(), "CASE");
        if !self.is_word("when") {
            let c = self.scan_until(&["when"]);
            self.chunk(c, Chunk::Expr);
        }
        while self.is_word("when") {
            self.keyword();
            let c = self.scan_until(&["then"]);
            self.chunk(c, Chunk::Expr);
            self.expect_word("then");
            self.statements(&["when", "else", "end"]);
        }
        if self.eat_word("else") {
            self.statements(&["end"]);
        }
        let ok = self.expect_word("end") && self.expect_word("case");
        let close = self
            .toks
            .get(self.i.saturating_sub(1))
            .map(|t| t.range.end)
            .unwrap_or(open);
        if ok {
            self.fold(open..close);
        }
        self.eat_semicolon();
    }

    fn raise(&mut self) {
        self.keyword();
        if self.peek().is_some_and(|t| {
            t.kind == TokenKind::Word
                && matches!(
                    t.text.as_str(),
                    "debug" | "log" | "info" | "notice" | "warning" | "exception"
                )
        }) {
            self.keyword();
        }
        // The format string is text; its arguments follow after a comma.
        let head = self.scan_until(&["using"]);
        let first_comma = head.clone().find(|&j| self.toks[j].text == ",");
        if let Some(c) = first_comma {
            self.chunk(c + 1..head.end, Chunk::Expr);
        }
        if self.eat_word("using") {
            let rest = self.scan_until(&[]);
            // `MESSAGE = expr, DETAIL = expr`: the option names are not names.
            let mut seg = None;
            let mut j = rest.start;
            while j < rest.end {
                let is_option = self.toks[j].kind == TokenKind::Word
                    && self.toks.get(j + 1).is_some_and(|t| t.text == "=")
                    && (j == rest.start || self.toks[j - 1].text == ",");
                if is_option {
                    if let Some(f) = seg.take().filter(|f| *f < j - 1) {
                        self.chunk(f..j - 1, Chunk::Expr);
                    }
                    self.out
                        .keywords
                        .push(self.file(self.toks[j].range.clone()));
                    j += 2;
                    seg = Some(j);
                    continue;
                }
                j += 1;
            }
            if let Some(f) = seg.filter(|f| *f < rest.end) {
                self.chunk(f..rest.end, Chunk::Expr);
            }
        }
        self.eat_semicolon();
    }

    fn crdb(&mut self, at: Range<usize>, what: &str) {
        self.issue(
            Problem::Crdb,
            at,
            format!("{what} is not supported by CockroachDB."),
        );
    }
}

/// Everything about the bodies of `stmt`, parsed.
pub(crate) fn parse_bodies(a: &Analysis, stmt: &SyntaxNode) -> Vec<(Body, Parsed)> {
    bodies(a, stmt)
        .into_iter()
        .map(|b| {
            let p = parse(a, &b);
            (b, p)
        })
        .collect()
}

/// Unused declared variables and parameters of a parsed body.
pub(crate) fn unused(p: &Parsed) -> impl Iterator<Item = &Var> {
    p.vars.iter().filter(|v| {
        !v.used && matches!(v.kind, VarKind::Local | VarKind::Param) && !v.name.starts_with('_')
    })
}

// ---- what the editor asks -----------------------------------------------------------------------

fn each_body(a: &Analysis, mut f: impl FnMut(&Body, &Parsed)) {
    for stmt in a.syntax().children() {
        for (b, p) in parse_bodies(a, &stmt) {
            f(&b, &p);
        }
    }
}

/// Blocks, loops and conditions of every body that span lines.
pub(crate) fn folds(a: &Analysis) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    each_body(a, |_, p| out.extend(p.folds.iter().cloned()));
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TokenClass {
    Keyword,
    Variable,
}

/// The keywords of the language and the variables of every body.
pub(crate) fn tokens(a: &Analysis) -> Vec<(Range<usize>, TokenClass)> {
    let mut out = Vec::new();
    each_body(a, |b, p| {
        out.extend(p.keywords.iter().map(|r| (r.clone(), TokenClass::Keyword)));
        out.extend(
            p.variables
                .iter()
                .map(|r| (r.clone(), TokenClass::Variable)),
        );
        out.extend(
            p.vars
                .iter()
                .filter(|v| v.kind != VarKind::Special && !v.decl.is_empty())
                .map(|v| (v.decl.clone(), TokenClass::Variable)),
        );
        // Reserved words of the embedded SQL.
        for t in significant_tokens(&b.value.text, 0, Dialect::Postgres) {
            if t.kind == TokenKind::Word && !is_name(&t.text) {
                out.push((b.value.range(t.range), TokenClass::Keyword));
            }
        }
    });
    out
}

/// Completion inside a body: the variables in reach, and what SQL completion offers in the
/// statement around the caret. `None` when the caret is not in a PL/pgSQL body.
pub(crate) fn complete(
    a: &Analysis,
    offset: usize,
    options: &crate::completion::CompletionOptions<'_>,
) -> Option<Vec<crate::completion::CompletionItem>> {
    use crate::completion::{CompletionItem, CompletionKind};
    let mut found = None;
    each_body(a, |b, p| {
        let len = b.value.text.len();
        let (from, to) = (b.value.offset(0), b.value.offset(len));
        if found.is_some() || offset < from || offset > to {
            return;
        }
        // The caret's place in the body text: the byte whose file offset is the caret's.
        let local = (0..=len)
            .find(|&i| b.value.offset(i) >= offset)
            .unwrap_or(len);
        let text = &b.value.text;
        let word_start = text[..local]
            .rfind(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .map_or(0, |i| i + 1);
        let after_dot = text[..word_start].ends_with('.');
        let mut items = Vec::new();
        let vars: Vec<usize> = p
            .visible
            .iter()
            .rev()
            .find(|(at, _)| *at <= local)
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        let prefix = text[word_start..local].to_lowercase();
        if !after_dot {
            for v in vars {
                let var = &p.vars[v];
                if var.kind == VarKind::Special && var.name.starts_with("tg_") && prefix.is_empty()
                {
                    continue;
                }
                if !var.name.starts_with(&prefix) {
                    continue;
                }
                let kind = match var.kind {
                    VarKind::Param => "parameter",
                    VarKind::Local => "variable",
                    VarKind::Loop => "loop variable",
                    VarKind::Special => "built-in variable",
                };
                items.push(CompletionItem {
                    kind: CompletionKind::Alias,
                    label: var.name.clone(),
                    detail: Some(kind.to_owned()),
                    documentation: None,
                    insert_text: var.name.clone(),
                    replace: b.value.offset(word_start)..offset,
                    caret: None,
                });
            }
        }
        // The SQL statement around the caret, through the ordinary completion. Only where the
        // body is written exactly as it reads (no escapes to undo), so the insert text is valid.
        let identity = (0..=len).all(|i| b.value.offset(i) == from + i);
        if identity {
            let begin = text[..local].rfind([';']).map_or(0, |i| i + 1);
            let end = text[local..].find(';').map_or(len, |i| local + i);
            let chunk = &text[begin..end];
            let chunk_analysis = Analysis::new(
                chunk,
                Dialect::Postgres,
                Arc::clone(a.snapshot()),
                FileContext::default(),
            );
            let at = local - begin;
            for mut item in crate::completion::completions_with(&chunk_analysis, at, options) {
                item.replace = from + begin + item.replace.start..from + begin + item.replace.end;
                items.push(item);
            }
        }
        found = Some(items);
    });
    found
}
