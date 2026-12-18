//! Small helpers over the syntax tree that several inspections share.

use std::ops::Range;

use saveslot_sql::{SyntaxKind, SyntaxNode, SyntaxToken};

use crate::classify::node_range;

pub(super) fn range(n: &SyntaxNode) -> Range<usize> {
    node_range(n)
}

/// Lower-cased words (keywords and names) that are direct children of `n`.
pub(super) fn words(n: &SyntaxNode) -> Vec<String> {
    n.children_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| t.kind() == SyntaxKind::WORD)
        .map(|t| t.text().to_ascii_lowercase())
        .collect()
}

pub(super) fn has_word(n: &SyntaxNode, word: &str) -> bool {
    words(n).iter().any(|w| w == word)
}

/// The nodes (not tokens) directly under `n`.
pub(super) fn child_nodes(n: &SyntaxNode) -> Vec<SyntaxNode> {
    n.children().collect()
}

pub(super) fn is_null_literal(n: &SyntaxNode) -> bool {
    n.kind() == SyntaxKind::LITERAL
        && n.children_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| !SyntaxKind::is_trivia(t.kind()))
            .is_some_and(|t| t.kind() == SyntaxKind::WORD && t.text().eq_ignore_ascii_case("null"))
}

pub(super) fn is_string_literal(n: &SyntaxNode) -> bool {
    n.kind() == SyntaxKind::LITERAL
        && n.children_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| !SyntaxKind::is_trivia(t.kind()))
            .is_some_and(|t| matches!(t.kind(), SyntaxKind::STRING | SyntaxKind::DOLLAR_STRING))
}

/// The two operands of a binary expression.
pub(super) fn operands(n: &SyntaxNode) -> Option<(SyntaxNode, SyntaxNode)> {
    let mut it = n.children();
    Some((it.next()?, it.next()?))
}

pub(super) fn non_trivia_tokens(n: &SyntaxNode) -> impl Iterator<Item = SyntaxToken> {
    n.descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| !SyntaxKind::is_trivia(t.kind()))
}

/// The text of an expression with qualifiers dropped, lower-cased and without blanks, so that
/// `lower(u.email)` and `lower(email)` compare equal.
pub(super) fn normalized(n: &SyntaxNode) -> String {
    let tokens: Vec<SyntaxToken> = non_trivia_tokens(n).collect();
    let mut out = String::new();
    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        let qualifier = matches!(t.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT)
            && tokens
                .get(i + 1)
                .is_some_and(|d| d.kind() == SyntaxKind::PUNCT && d.text() == ".")
            && tokens
                .get(i + 2)
                .is_some_and(|c| matches!(c.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT));
        if qualifier {
            i += 2;
            continue;
        }
        out.push_str(&t.text().to_ascii_lowercase().replace('"', ""));
        i += 1;
    }
    out
}

/// A clause of a query: a child of the statement or of its only `SELECT_CORE`.
pub(super) fn clause(select: &SyntaxNode, kind: SyntaxKind) -> Option<SyntaxNode> {
    if let Some(c) = select.children().find(|c| c.kind() == kind) {
        return Some(c);
    }
    let mut cores = select
        .children()
        .filter(|c| c.kind() == SyntaxKind::SELECT_CORE);
    let core = cores.next()?;
    if cores.next().is_some() {
        return None;
    }
    core.children().find(|c| c.kind() == kind)
}
