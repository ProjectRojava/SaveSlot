//! SQL text helpers: identifier quoting and position mapping. The lexer, the parser and statement
//! framing live in `saveslot-sql` and are re-exported here for the rest of the workspace.

mod text;

pub use saveslot_sql::{
    StatementSpan, Token, TokenKind, split, split_dialect, statement_at, statement_at_dialect,
    tokenize, tokenize_dialect,
};
pub use text::*;

use crate::error::CoreError;

/// Quote an identifier: wrap in double quotes and double any embedded quote.
///
/// Rejects the empty string and NUL characters (neither is a valid identifier).
pub fn quote_ident(name: &str) -> Result<String, CoreError> {
    if name.is_empty() {
        return Err(CoreError::Invalid("identifier must not be empty".into()));
    }
    if name.contains('\0') {
        return Err(CoreError::Invalid("identifier must not contain NUL".into()));
    }
    let mut out = String::with_capacity(name.len() + 2);
    out.push('"');
    for c in name.chars() {
        if c == '"' {
            out.push('"');
        }
        out.push(c);
    }
    out.push('"');
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain() {
        assert_eq!(quote_ident("users").unwrap(), r#""users""#);
    }

    #[test]
    fn embedded_quotes_are_doubled() {
        assert_eq!(quote_ident(r#"we"ird"#).unwrap(), r#""we""ird""#);
        assert_eq!(quote_ident(r#""""#).unwrap(), r#""""""""#);
    }

    #[test]
    fn unicode_preserved() {
        assert_eq!(quote_ident("café_表").unwrap(), "\"café_表\"");
    }

    #[test]
    fn spaces_and_case_preserved() {
        assert_eq!(quote_ident("My Table").unwrap(), r#""My Table""#);
    }

    #[test]
    fn empty_rejected() {
        assert!(quote_ident("").is_err());
    }

    #[test]
    fn nul_rejected() {
        assert!(quote_ident("a\0b").is_err());
    }
}
