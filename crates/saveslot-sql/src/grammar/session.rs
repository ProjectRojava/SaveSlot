//! Transaction, session and engine-specific utility statements. Their syntax is a keyword
//! sequence with free-form operands, so each is a node of its kind over a loose tail.

use crate::parser::Parser;
use crate::syntax_kind::SyntaxKind;

use super::skip_tail;

/// Consume the statement and give it `kind`.
pub(super) fn loose(p: &mut Parser<'_>, kind: SyntaxKind) -> SyntaxKind {
    skip_tail(p, false);
    kind
}
