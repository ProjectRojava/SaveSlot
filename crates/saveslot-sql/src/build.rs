//! Turns parser events into a `rowan` green tree, attaching trivia.
//!
//! Trivia (whitespace and comments) is flushed lazily: before a token, and before a node starts.
//! So a node begins at its first significant token and ends at its last one, and the trivia
//! between and after nodes belongs to the enclosing node. Statement ranges are therefore tight.

use std::mem;
use std::ops::Range;

use rowan::{GreenNode, GreenNodeBuilder, Language};

use crate::SyntaxError;
use crate::lexer::{Token, TokenKind};
use crate::parser::Event;
use crate::syntax_kind::{SqlLanguage, SyntaxKind};

struct Builder<'a> {
    text: &'a str,
    tokens: &'a [Token],
    /// Index into `tokens` (all tokens, trivia included) of the next one to emit.
    next: usize,
    inner: GreenNodeBuilder<'static>,
    errors: Vec<SyntaxError>,
}

impl Builder<'_> {
    fn raw(kind: SyntaxKind) -> rowan::SyntaxKind {
        SqlLanguage::kind_to_raw(kind)
    }

    fn eat_trivia(&mut self) {
        while let Some(t) = self.tokens.get(self.next)
            && SyntaxKind::from(t.kind).is_trivia()
        {
            self.emit();
        }
    }

    fn emit(&mut self) {
        if let Some(t) = self.tokens.get(self.next) {
            // Comments are trivia, so the grammar never sees them; report this one here.
            if t.unterminated && t.kind == TokenKind::BlockComment {
                self.errors.push(SyntaxError {
                    message: "unterminated comment".to_owned(),
                    range: t.range.clone(),
                });
            }
            self.inner
                .token(Self::raw(t.kind.into()), &self.text[t.range.clone()]);
            self.next += 1;
        }
    }

    /// Where an error at the current position points: the next significant token, else the end.
    fn error_range(&self) -> Range<usize> {
        self.tokens[self.next..]
            .iter()
            .find(|t| !SyntaxKind::from(t.kind).is_trivia())
            .map_or(self.text.len()..self.text.len(), |t| t.range.clone())
    }
}

pub(crate) fn build(
    text: &str,
    tokens: &[Token],
    mut events: Vec<Event>,
) -> (GreenNode, Vec<SyntaxError>) {
    let mut b = Builder {
        text,
        tokens,
        next: 0,
        inner: GreenNodeBuilder::new(),
        errors: Vec::new(),
    };
    let mut depth = 0usize;
    for i in 0..events.len() {
        match mem::replace(&mut events[i], Event::Tombstone) {
            Event::Start {
                kind,
                forward_parent,
            } => {
                // Parents added with `precede` come later in the list but open first.
                let mut kinds = vec![kind];
                let (mut at, mut fp) = (i, forward_parent);
                while let Some(off) = fp {
                    at += off as usize;
                    match events
                        .get_mut(at)
                        .map(|e| mem::replace(e, Event::Tombstone))
                    {
                        Some(Event::Start {
                            kind,
                            forward_parent,
                        }) => {
                            kinds.push(kind);
                            fp = forward_parent;
                        }
                        _ => break,
                    }
                }
                if depth > 0 {
                    b.eat_trivia();
                }
                for kind in kinds.into_iter().rev() {
                    b.inner.start_node(Builder::raw(kind));
                    depth += 1;
                }
            }
            Event::Finish => {
                if depth == 1 {
                    b.eat_trivia();
                }
                b.inner.finish_node();
                depth = depth.saturating_sub(1);
            }
            Event::Token => {
                b.eat_trivia();
                b.emit();
            }
            Event::Error(message) => {
                let range = b.error_range();
                b.errors.push(SyntaxError { message, range });
            }
            Event::Tombstone => {}
        }
    }
    debug_assert_eq!(b.next, tokens.len(), "the grammar must consume every token");
    (b.inner.finish(), b.errors)
}
