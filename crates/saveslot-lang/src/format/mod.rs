//! The formatter (Phase 11i, ADR-024): a width-aware pretty-printer over the syntax tree.
//!
//! Formatting only changes whitespace and the case of words. Each statement is formatted on its
//! own and checked afterwards: its tokens (and every comment, in order) must be the ones it had,
//! with words compared in lower case. A statement that fails the check is kept as written, so a
//! formatter bug can cost layout, never meaning. `OPAQUE_STMT`, psql lines, `ERROR` regions and
//! dollar-quoted bodies are copied verbatim.

mod build;
mod doc;
mod style;

use std::ops::Range;

use rowan::NodeOrToken;
use saveslot_sql::{Dialect, SyntaxKind as K, SyntaxNode, TokenKind, parse, tokenize_dialect};

pub use style::{Case, CommaPosition, FormatStyle, OperatorPosition, StyleError, StyleLayer, Wrap};

use build::Builder;

/// A replacement of `range` by `text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub range: Range<usize>,
    pub text: String,
}

/// Format a whole file.
pub fn format_text(text: &str, dialect: Dialect, style: &FormatStyle) -> String {
    let root = parse(text, dialect).syntax();
    let mut out = String::new();
    // What the last item was, and whether it left a `;` to attach.
    let mut prev: Option<Item> = None;
    let children: Vec<_> = root.children_with_tokens().collect();
    let mut i = 0;
    while i < children.len() {
        match &children[i] {
            NodeOrToken::Node(n) => {
                let mut body = format_statement(n, dialect, style);
                let mut j = i + 1;
                if let Some(NodeOrToken::Token(t)) = children.get(j)
                    && t.kind() == K::SEMICOLON
                {
                    body.push(';');
                    j += 1;
                }
                separate(&mut out, prev, Item::Statement, gap(&children, i), style);
                out.push_str(&body);
                prev = Some(Item::Statement);
                i = j;
            }
            NodeOrToken::Token(t) if t.kind() == K::SEMICOLON => {
                separate(&mut out, prev, Item::Statement, gap(&children, i), style);
                out.push(';');
                prev = Some(Item::Statement);
                i += 1;
            }
            NodeOrToken::Token(t) if matches!(t.kind(), K::LINE_COMMENT | K::BLOCK_COMMENT) => {
                let same_line = prev.is_some()
                    && !matches!(children.get(i.wrapping_sub(1)),
                        Some(NodeOrToken::Token(w)) if w.kind() == K::WHITESPACE && w.text().contains('\n'));
                if same_line {
                    // In MySQL a space would make `--` in front of the comment start one itself.
                    let glued = !matches!(children.get(i.wrapping_sub(1)),
                        Some(NodeOrToken::Token(w)) if w.kind() == K::WHITESPACE);
                    if !(glued && out.ends_with('-')) {
                        out.push(' ');
                    }
                } else {
                    separate(&mut out, prev, Item::Comment, gap(&children, i), style);
                }
                out.push_str(t.text());
                prev = Some(Item::Comment);
                i += 1;
            }
            NodeOrToken::Token(_) => i += 1,
        }
    }
    let ends_with_newline = root
        .last_token()
        .is_some_and(|t| t.kind() == K::WHITESPACE && t.text().ends_with('\n'));
    if ends_with_newline && !out.is_empty() {
        out.push('\n');
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Item {
    Statement,
    Comment,
}

/// The number of newlines in the whitespace before `children[i]`.
fn gap(children: &[NodeOrToken<SyntaxNode, saveslot_sql::SyntaxToken>], i: usize) -> usize {
    match i.checked_sub(1).and_then(|j| children.get(j)) {
        Some(NodeOrToken::Token(w)) if w.kind() == K::WHITESPACE => w.text().matches('\n').count(),
        _ => 0,
    }
}

fn separate(
    out: &mut String,
    prev: Option<Item>,
    next: Item,
    newlines: usize,
    style: &FormatStyle,
) {
    let Some(prev) = prev else { return };
    let blank = style.blank_lines_between_statements;
    let count = match (prev, next) {
        (Item::Statement, Item::Statement) => blank + 1,
        _ if newlines >= 2 => blank.max(1) + 1,
        _ => 1,
    };
    out.extend(std::iter::repeat_n('\n', count));
}

/// Format the statements that overlap `range` (it snaps to whole statements); text between them
/// stays as written. `None` when no statement overlaps.
pub fn format_range(
    text: &str,
    dialect: Dialect,
    style: &FormatStyle,
    range: Range<usize>,
) -> Option<TextEdit> {
    let root = parse(text, dialect).syntax();
    let children: Vec<_> = root.children_with_tokens().collect();
    let mut start = None;
    let mut end = 0;
    let mut out = String::new();
    let mut cursor = 0;
    let mut i = 0;
    while i < children.len() {
        let NodeOrToken::Node(n) = &children[i] else {
            i += 1;
            continue;
        };
        let mut span = n.text_range();
        let mut semicolon = false;
        if let Some(NodeOrToken::Token(t)) = children.get(i + 1)
            && t.kind() == K::SEMICOLON
        {
            span = span.cover(t.text_range());
            semicolon = true;
        }
        let (s, e) = (usize::from(span.start()), usize::from(span.end()));
        i += if semicolon { 2 } else { 1 };
        let touches = s <= range.end && e >= range.start;
        if !touches {
            continue;
        }
        if start.is_none() {
            start = Some(s);
            cursor = s;
        }
        out.push_str(&text[cursor..s]);
        out.push_str(&format_statement(n, dialect, style));
        if semicolon {
            out.push(';');
        }
        cursor = e;
        end = e;
    }
    let start = start?;
    Some(TextEdit {
        range: start..end,
        text: out,
    })
}

fn format_statement(n: &SyntaxNode, dialect: Dialect, style: &FormatStyle) -> String {
    let original = n.text().to_string();
    let doc = Builder::new(style).statement(n);
    let formatted = doc::print(&doc, style.max_line_width, style.indent_size);
    if signature(&original, dialect) == signature(&formatted, dialect) {
        formatted
    } else {
        original
    }
}

/// Did formatting `n` keep its tokens? Exposed for the tests, which must prove the formatter
/// does its job rather than falling back to the original text.
#[cfg(test)]
pub(crate) fn format_statement_checked(
    n: &SyntaxNode,
    dialect: Dialect,
    style: &FormatStyle,
) -> Result<String, String> {
    let original = n.text().to_string();
    let doc = Builder::new(style).statement(n);
    let formatted = doc::print(&doc, style.max_line_width, style.indent_size);
    if signature(&original, dialect) == signature(&formatted, dialect) {
        Ok(formatted)
    } else {
        Err(formatted)
    }
}

/// The tokens of `text` that formatting must keep: everything but whitespace, words in lower case.
/// Comments are in it, so none can be lost, changed or reordered. Read as the parser reads it,
/// parameters included, or the check would compare other tokens than the ones that were laid out.
pub(crate) fn signature(text: &str, dialect: Dialect) -> Vec<(TokenKind, String)> {
    tokenize_dialect(text, dialect, None)
        .into_iter()
        .filter(|t| t.kind != TokenKind::Whitespace)
        .map(|t| {
            let s = &text[t.range];
            let s = if t.kind == TokenKind::Word {
                s.to_lowercase()
            } else {
                s.to_owned()
            };
            (t.kind, s)
        })
        .collect()
}
