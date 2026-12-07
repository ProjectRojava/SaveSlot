//! The event-based parser API (ADR-022). Grammar functions drive a [`Parser`], which only records
//! `Start / Token / Finish / Error` events over the significant (non-trivia) tokens. A separate
//! step ([`crate::build`]) turns the events into a tree and attaches whitespace and comments, so
//! grammar code never thinks about trivia.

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
}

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
    pub(crate) fn new(text: &'a str, tokens: &'a [Token]) -> Self {
        Self {
            text,
            tokens,
            pos: 0,
            events: Vec::new(),
        }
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

    /// Is the current token a string, identifier, body or comment missing its closing delimiter?
    pub fn at_unterminated(&self) -> bool {
        self.tokens.get(self.pos).is_some_and(|t| t.unterminated)
    }

    pub fn start(&mut self) -> Marker {
        let pos = self.events.len();
        self.events.push(Event::Start {
            kind: SyntaxKind::ERROR,
            forward_parent: None,
        });
        Marker { pos }
    }

    /// Consume the current token (no-op at the end of input).
    pub fn bump(&mut self) {
        if !self.eof() {
            self.pos += 1;
            self.events.push(Event::Token);
        }
    }

    /// Record an error at the current token (an empty range at the end of input).
    pub fn error(&mut self, message: impl Into<String>) {
        self.events.push(Event::Error(message.into()));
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
