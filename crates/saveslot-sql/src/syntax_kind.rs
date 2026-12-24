//! The syntax kinds of the tree and the `rowan` language binding. One enum serves every dialect
//! (ADR-022).

use crate::lexer::TokenKind;

// SCREAMING_CASE like the grammar it names (and rust-analyzer's kinds): `STRING` reads as a token.
macro_rules! syntax_kinds {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {
        /// Token kinds first, then node kinds.
        #[allow(non_camel_case_types)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(u16)]
        pub enum SyntaxKind {
            $($(#[$doc])* $name),*
        }

        impl SyntaxKind {
            pub(crate) const ALL: &'static [SyntaxKind] = &[$(SyntaxKind::$name),*];
        }
    };
}

syntax_kinds! {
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
    USER_VARIABLE,
    // Nodes.
    /// The whole input: statements, `;` and the trivia between them.
    ROOT,
    /// A statement without a grammar (yet): every token of it, losslessly. Execution never depends on a statement having a grammar.
    OPAQUE_STMT,
    /// A psql meta-command line (`\set x 1`), kept apart from SQL statements.
    META_STMT,
    /// A MySQL client `DELIMITER x` line: never sent to the server.
    DELIMITER_STMT,
    /// Tokens the parser could not place; never contains a `;` or the next statement.
    ERROR,
    /// A complete query: optional `WITH`, a body, then `ORDER BY` / `LIMIT` / locking. Also the body of every subquery and CTE.
    SELECT_STMT,
    WITH_CLAUSE,
    CTE,
    COLUMN_LIST,
    /// One `SELECT … FROM … WHERE …` block (no set operation, no `ORDER BY`).
    SELECT_CORE,
    SELECT_CLAUSE,
    SELECT_ITEM,
    ALIAS,
    INTO_CLAUSE,
    FROM_CLAUSE,
    TABLE_REF,
    SUBQUERY_REF,
    PAREN_TABLE_REF,
    FUNC_TABLE_REF,
    JOIN_CLAUSE,
    JOIN_ON,
    JOIN_USING,
    AS_OF_CLAUSE,
    INDEX_HINT,
    /// MariaDB `FOR SYSTEM_TIME …` after a table.
    TEMPORAL_CLAUSE,
    TABLESAMPLE_CLAUSE,
    WHERE_CLAUSE,
    GROUP_BY_CLAUSE,
    GROUPING_SETS,
    HAVING_CLAUSE,
    WINDOW_CLAUSE,
    WINDOW_DEF,
    WINDOW_SPEC,
    PARTITION_BY_CLAUSE,
    FRAME_CLAUSE,
    FRAME_BOUND,
    ORDER_BY_CLAUSE,
    SORT_ITEM,
    LIMIT_CLAUSE,
    OFFSET_CLAUSE,
    FETCH_CLAUSE,
    LOCKING_CLAUSE,
    /// `left UNION | INTERSECT | EXCEPT [ALL | DISTINCT] right`.
    SET_OP,
    VALUES_CLAUSE,
    VALUES_ROW,
    TABLE_CLAUSE,
    /// A parenthesised query used as a set-operation operand.
    PAREN_QUERY,
    LITERAL,
    TYPED_LITERAL,
    /// A possibly qualified name (`a`, `t.a`, `s.t.a`, `t.*`). A dangling `t.` is kept, with an error.
    COLUMN_REF,
    STAR_EXPR,
    PARAM_REF,
    /// A MySQL user or system variable (`@a`, `@@session.x`).
    VARIABLE_REF,
    /// MySQL `INTERVAL expr unit`.
    INTERVAL_EXPR,
    /// MySQL `MATCH (cols) AGAINST (expr [modifier])`.
    MATCH_EXPR,
    PAREN_EXPR,
    ROW_EXPR,
    ARRAY_EXPR,
    SUBQUERY_EXPR,
    EXISTS_EXPR,
    BIN_EXPR,
    PREFIX_EXPR,
    POSTFIX_EXPR,
    IS_EXPR,
    BETWEEN_EXPR,
    IN_EXPR,
    LIKE_EXPR,
    ANY_EXPR,
    CAST_EXPR,
    TYPE_CAST,
    COLLATE_EXPR,
    AT_TIME_ZONE_EXPR,
    INDEX_EXPR,
    FIELD_EXPR,
    CASE_EXPR,
    WHEN_CLAUSE,
    ELSE_CLAUSE,
    FUNC_CALL,
    ARG_LIST,
    ARG,
    FILTER_CLAUSE,
    WITHIN_GROUP_CLAUSE,
    OVER_CLAUSE,
    OPERATOR_CALL,
    TYPE_NAME,
    /// `INSERT` / `UPSERT` (CockroachDB) / `REPLACE` (SQLite): target, columns, source, `ON CONFLICT`, `RETURNING`.
    INSERT_STMT,
    UPDATE_STMT,
    DELETE_STMT,
    MERGE_STMT,
    /// `CREATE …`: the object kind words, then a `TARGET_REF` per name affected, column definitions and a loose tail.
    CREATE_STMT,
    ALTER_STMT,
    DROP_STMT,
    TRUNCATE_STMT,
    COMMENT_STMT,
    /// `GRANT` and `REVOKE`.
    GRANT_STMT,
    /// `BEGIN`, `START`, `COMMIT`, `END`, `ROLLBACK`, `ABORT`, `SAVEPOINT`, `RELEASE`.
    TX_STMT,
    /// `SET` and `RESET`.
    SET_STMT,
    SHOW_STMT,
    /// SQLite `PRAGMA`.
    PRAGMA_STMT,
    /// SQLite `ATTACH` and `DETACH`.
    ATTACH_STMT,
    /// CockroachDB `BACKUP`.
    BACKUP_STMT,
    /// CockroachDB `RESTORE`.
    RESTORE_STMT,
    /// A relation or other object a statement acts on: `[schema.]name`, with `t.*`, `t@index` forms.
    TARGET_REF,
    COLUMN_DEF,
    TABLE_CONSTRAINT,
    ON_CONFLICT_CLAUSE,
    SET_CLAUSE,
    SET_ITEM,
    RETURNING_CLAUSE,
    USING_CLAUSE,
    MERGE_WHEN,
}

impl SyntaxKind {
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
            TokenKind::UserVariable => SyntaxKind::USER_VARIABLE,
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
        assert_eq!(SyntaxKind::MERGE_WHEN as usize + 1, SyntaxKind::ALL.len());
    }
}
