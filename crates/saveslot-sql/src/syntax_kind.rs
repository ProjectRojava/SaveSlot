//! The syntax kinds of the tree and the `rowan` language binding. One enum serves every dialect
//! (ADR-022).

use crate::lexer::TokenKind;

/// Token kinds first, then node kinds. Keep [`SyntaxKind::ALL`] in step: a test checks it.
// SCREAMING_CASE like the grammar it names (and rust-analyzer's kinds): `STRING` reads as a token.
#[allow(non_camel_case_types)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u16)]
pub enum SyntaxKind {
    // Tokens (same set as `TokenKind`).
    WHITESPACE,
    LINE_COMMENT,
    BLOCK_COMMENT,
    STRING,
    QUOTED_IDENT,
    DOLLAR_STRING,
    PARAM,
    NUMBER,
    WORD,
    SEMICOLON,
    OPERATOR,
    META_COMMAND,
    PUNCT,
    // Nodes.
    /// The whole input: statements, `;` and the trivia between them.
    ROOT,
    /// A statement without a grammar (yet): every token of it, losslessly. Execution never depends
    /// on a statement having a grammar.
    OPAQUE_STMT,
    /// A psql meta-command line (`\set x 1`), kept apart from SQL statements.
    META_STMT,
    /// Tokens the parser could not place; never contains a `;` or the next statement.
    ERROR,
}

impl SyntaxKind {
    pub(crate) const ALL: [SyntaxKind; 17] = [
        SyntaxKind::WHITESPACE,
        SyntaxKind::LINE_COMMENT,
        SyntaxKind::BLOCK_COMMENT,
        SyntaxKind::STRING,
        SyntaxKind::QUOTED_IDENT,
        SyntaxKind::DOLLAR_STRING,
        SyntaxKind::PARAM,
        SyntaxKind::NUMBER,
        SyntaxKind::WORD,
        SyntaxKind::SEMICOLON,
        SyntaxKind::OPERATOR,
        SyntaxKind::META_COMMAND,
        SyntaxKind::PUNCT,
        SyntaxKind::ROOT,
        SyntaxKind::OPAQUE_STMT,
        SyntaxKind::META_STMT,
        SyntaxKind::ERROR,
    ];

    pub fn is_trivia(self) -> bool {
        matches!(
            self,
            SyntaxKind::WHITESPACE | SyntaxKind::LINE_COMMENT | SyntaxKind::BLOCK_COMMENT
        )
    }
}

impl From<TokenKind> for SyntaxKind {
    fn from(k: TokenKind) -> Self {
        match k {
            TokenKind::Whitespace => SyntaxKind::WHITESPACE,
            TokenKind::LineComment => SyntaxKind::LINE_COMMENT,
            TokenKind::BlockComment => SyntaxKind::BLOCK_COMMENT,
            TokenKind::String => SyntaxKind::STRING,
            TokenKind::QuotedIdent => SyntaxKind::QUOTED_IDENT,
            TokenKind::DollarString => SyntaxKind::DOLLAR_STRING,
            TokenKind::Param => SyntaxKind::PARAM,
            TokenKind::Number => SyntaxKind::NUMBER,
            TokenKind::Word => SyntaxKind::WORD,
            TokenKind::Semicolon => SyntaxKind::SEMICOLON,
            TokenKind::Operator => SyntaxKind::OPERATOR,
            TokenKind::MetaCommand => SyntaxKind::META_COMMAND,
            TokenKind::Punct => SyntaxKind::PUNCT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SqlLanguage {}

impl rowan::Language for SqlLanguage {
    type Kind = SyntaxKind;

    fn kind_from_raw(raw: rowan::SyntaxKind) -> SyntaxKind {
        // Only this crate builds trees, so a raw kind is always one of ours.
        SyntaxKind::ALL
            .get(usize::from(raw.0))
            .copied()
            .expect("raw syntax kind comes from SyntaxKind")
    }

    fn kind_to_raw(kind: SyntaxKind) -> rowan::SyntaxKind {
        rowan::SyntaxKind(kind as u16)
    }
}

pub type SyntaxNode = rowan::SyntaxNode<SqlLanguage>;
pub type SyntaxToken = rowan::SyntaxToken<SqlLanguage>;
pub type SyntaxElement = rowan::SyntaxElement<SqlLanguage>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_lists_every_kind_in_discriminant_order() {
        for (i, k) in SyntaxKind::ALL.iter().enumerate() {
            assert_eq!(*k as usize, i, "{k:?}");
        }
        assert_eq!(SyntaxKind::ERROR as usize + 1, SyntaxKind::ALL.len());
    }
}
