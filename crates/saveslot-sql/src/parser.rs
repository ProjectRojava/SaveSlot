//! The event-based parser API (ADR-022). Grammar functions drive a [`Parser`], which only records
//! `Start / Token / Finish / Error` events over the significant (non-trivia) tokens. A separate
//! step ([`crate::build`]) turns the events into a tree and attaches whitespace and comments, so
//! grammar code never thinks about trivia.

use crate::Dialect;
use crate::lexer::{Token, TokenKind};
use crate::syntax_kind::SyntaxKind;

#[derive(Debug)]
pub(crate) enum Event {
    /// Open a node. `forward_parent` is the distance to a later `Start` that becomes this node's
    /// parent ([`CompletedMarker::precede`]).
    Start {
        kind: SyntaxKind,
        forward_parent: Option<u32>,
    },
    Finish,
    /// Consume the next significant token.
    Token,
    Error(String),
    /// A `Start` already merged into its child by the tree builder.
    Tombstone,
}

pub struct Parser<'a> {
    text: &'a str,
    /// Significant tokens only.
    tokens: &'a [Token],
    pos: usize,
    events: Vec<Event>,
    dialect: Dialect,
    /// Token position of the last reported error: one error per token, so a single mistake does
    /// not echo as the grammar unwinds.
    last_error_at: Option<usize>,
    /// Recursion depth of the grammar, bounded so hostile input cannot overflow the stack.
    depth: u32,
    /// The statement being parsed has a body that may hold `;` (a MySQL routine, trigger or event).
    compound: bool,
}

/// Deepest nesting of parentheses and subqueries the grammar follows; beyond it the rest of the
/// statement is kept as an `ERROR` node.
const MAX_DEPTH: u32 = 96;

/// Longest chain of left-associative operators, joins or set operations in one expression. Such a
/// chain is a left-deep tree, and the tree library walks and drops trees recursively, so an
/// unbounded chain would overflow the stack. Generated SQL stays far below this.
pub const MAX_CHAIN: u32 = 2000;

/// An opened node. It must be completed with [`Marker::complete`].
#[derive(Debug)]
#[must_use = "an opened node must be completed"]
pub struct Marker {
    pos: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct CompletedMarker {
    pos: usize,
}

impl<'a> Parser<'a> {
    pub(crate) fn new(text: &'a str, tokens: &'a [Token], dialect: Dialect) -> Self {
        Self {
            text,
            tokens,
            pos: 0,
            events: Vec::new(),
            dialect,
            last_error_at: None,
            depth: 0,
            compound: false,
        }
    }

    pub(crate) fn set_compound(&mut self, on: bool) {
        self.compound = on;
    }

    pub(crate) fn compound(&self) -> bool {
        self.compound
    }

    /// How many significant tokens have been consumed.
    pub fn position(&self) -> usize {
        self.pos
    }

    /// MySQL or MariaDB.
    pub fn mysql(&self) -> bool {
        matches!(self.dialect, Dialect::MySql(_))
    }

    pub fn mariadb(&self) -> bool {
        matches!(self.dialect, Dialect::MySql(s) if s.mariadb)
    }

    pub fn dialect(&self) -> Dialect {
        self.dialect
    }

    /// Enter a nested construct. `false` means the nesting limit is hit: report it and stop
    /// descending. Pair every `true` with [`Parser::leave`].
    pub fn enter(&mut self) -> bool {
        if self.depth >= MAX_DEPTH {
            self.error("nested too deeply");
            return false;
        }
        self.depth += 1;
        true
    }

    pub fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    /// The text of the `n`-th significant token ahead (empty past the end).
    pub fn nth_text(&self, n: usize) -> &'a str {
        self.tokens
            .get(self.pos + n)
            .map_or("", |t| &self.text[t.range.clone()])
    }

    /// Is the `n`-th token ahead a word equal to `kw`, ignoring ASCII case?
    pub fn nth_is_keyword(&self, n: usize, kw: &str) -> bool {
        self.nth(n) == Some(TokenKind::Word) && self.nth_text(n).eq_ignore_ascii_case(kw)
    }

    /// Is the current token the punctuation or operator `text`?
    pub fn at_symbol(&self, text: &str) -> bool {
        matches!(self.current(), Some(TokenKind::Punct | TokenKind::Operator))
            && self.current_text() == text
    }

    pub fn nth_is_symbol(&self, n: usize, text: &str) -> bool {
        matches!(self.nth(n), Some(TokenKind::Punct | TokenKind::Operator))
            && self.nth_text(n) == text
    }

    /// Does the current token end a statement (`;`, a meta-command, or the end of input)?
    pub fn at_statement_end(&self) -> bool {
        matches!(
            self.current(),
            None | Some(TokenKind::Semicolon | TokenKind::MetaCommand)
        )
    }

    pub(crate) fn finish(self) -> Vec<Event> {
        self.events
    }

    pub fn eof(&self) -> bool {
        self.pos >= self.tokens.len()
    }

    /// The kind of the `n`-th significant token ahead (0 is the current one).
    pub fn nth(&self, n: usize) -> Option<TokenKind> {
        self.tokens.get(self.pos + n).map(|t| t.kind)
    }

    pub fn current(&self) -> Option<TokenKind> {
        self.nth(0)
    }

    pub fn at(&self, kind: TokenKind) -> bool {
        self.current() == Some(kind)
    }

    pub fn current_text(&self) -> &'a str {
        self.tokens
            .get(self.pos)
            .map_or("", |t| &self.text[t.range.clone()])
    }

    /// Is the current token a word equal to `kw`, ignoring ASCII case?
    pub fn at_keyword(&self, kw: &str) -> bool {
        self.at(TokenKind::Word) && self.current_text().eq_ignore_ascii_case(kw)
    }

    pub fn start(&mut self) -> Marker {
        let pos = self.events.len();
        self.events.push(Event::Start {
            kind: SyntaxKind::ERROR,
            forward_parent: None,
        });
        Marker { pos }
    }

    /// Consume the current token (no-op at the end of input). A literal missing its closing
    /// delimiter is reported here, wherever the grammar meets it.
    pub fn bump(&mut self) {
        if let Some(t) = self.tokens.get(self.pos) {
            if t.unterminated {
                self.error(match t.kind {
                    TokenKind::String => "unterminated string literal",
                    TokenKind::QuotedIdent => "unterminated quoted identifier",
                    _ => "unterminated dollar-quoted string",
                });
            }
            self.pos += 1;
            self.events.push(Event::Token);
        }
    }

    /// Consume the current token if it is the punctuation or operator `text`.
    pub fn eat_symbol(&mut self, text: &str) -> bool {
        let at = self.at_symbol(text);
        if at {
            self.bump();
        }
        at
    }

    /// Consume the current token if it is the keyword `kw`.
    pub fn eat_keyword(&mut self, kw: &str) -> bool {
        let at = self.at_keyword(kw);
        if at {
            self.bump();
        }
        at
    }

    /// Consume `text`, or report `expected `text``.
    pub fn expect_symbol(&mut self, text: &str) -> bool {
        let ok = self.eat_symbol(text);
        if !ok {
            self.error_expected(&format!("`{text}`"));
        }
        ok
    }

    pub fn expect_keyword(&mut self, kw: &str) -> bool {
        let ok = self.eat_keyword(kw);
        if !ok {
            self.error_expected(&format!("`{}`", kw.to_ascii_uppercase()));
        }
        ok
    }

    /// Report that `what` was expected here, naming the token found (or the end of the input).
    pub fn error_expected(&mut self, what: &str) {
        let found = match self.current() {
            None => "the end of the input".to_owned(),
            Some(TokenKind::Semicolon) => "`;`".to_owned(),
            Some(_) => format!("`{}`", self.current_text()),
        };
        self.error(format!("expected {what}, found {found}"));
    }

    /// Record an error at the current token (an empty range at the end of input).
    pub fn error(&mut self, message: impl Into<String>) {
        if self.last_error_at != Some(self.pos) {
            self.last_error_at = Some(self.pos);
            self.events.push(Event::Error(message.into()));
        }
    }

    /// Record an error and wrap the current token in an `ERROR` node, so the tree keeps it without
    /// letting it disturb the statement around it.
    pub fn error_and_bump(&mut self, message: impl Into<String>) {
        let m = self.start();
        self.error(message);
        self.bump();
        m.complete(self, SyntaxKind::ERROR);
    }
}

impl Marker {
    /// Drop an opened node that turned out not to be one; tokens consumed since stay in the parent.
    pub fn abandon(self, p: &mut Parser<'_>) {
        if self.pos + 1 == p.events.len() {
            p.events.pop();
        } else if let Some(e) = p.events.get_mut(self.pos) {
            *e = Event::Tombstone;
        }
    }

    pub fn complete(self, p: &mut Parser<'_>, kind: SyntaxKind) -> CompletedMarker {
        if let Some(Event::Start { kind: slot, .. }) = p.events.get_mut(self.pos) {
            *slot = kind;
        }
        p.events.push(Event::Finish);
        CompletedMarker { pos: self.pos }
    }
}

impl CompletedMarker {
    /// Open a new node that will become the parent of this completed one (left-associative
    /// constructs such as `a + b + c` or `x::int`).
    pub fn precede(self, p: &mut Parser<'_>) -> Marker {
        let new = p.start();
        if let Some(Event::Start { forward_parent, .. }) = p.events.get_mut(self.pos) {
            *forward_parent = u32::try_from(new.pos - self.pos).ok();
        }
        new
    }
}
