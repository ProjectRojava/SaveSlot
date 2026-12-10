//! The properties the parser and the formatter must keep for any input, as functions that return
//! the first violation. The corpus gates, the fuzz targets and the property tests all call these,
//! so "holds on the corpus" and "holds under fuzzing" mean the same thing (Phase 11m).

use saveslot_sql::{Dialect, TokenKind, parse};

use crate::format::signature;
use crate::{FormatStyle, format_text};

/// Parsing never panics (the caller's `catch_unwind` tells) and the tree holds every byte.
pub fn check_parse(text: &str, dialect: Dialect) -> Result<(), String> {
    let tree = parse(text, dialect).syntax().text().to_string();
    if tree == text {
        Ok(())
    } else {
        Err(format!(
            "the tree holds {} bytes of {} (first difference at {})",
            tree.len(),
            text.len(),
            tree.bytes()
                .zip(text.bytes())
                .position(|(a, b)| a != b)
                .unwrap_or(tree.len().min(text.len()))
        ))
    }
}

/// Formatting keeps every token and comment in order (words compared in lower case), and
/// formatting the result changes nothing more.
pub fn check_format(text: &str, dialect: Dialect, style: &FormatStyle) -> Result<(), String> {
    let once = format_text(text, dialect, style);
    if signature(text, dialect) != signature(&once, dialect) {
        return Err("formatting changed the tokens or comments".into());
    }
    let twice = format_text(&once, dialect, style);
    if once != twice {
        return Err("formatting is not idempotent".into());
    }
    Ok(())
}

/// How many comments `text` holds, for reporting.
pub fn comment_count(text: &str) -> usize {
    saveslot_sql::tokenize(text)
        .iter()
        .filter(|t| matches!(t.kind, TokenKind::LineComment | TokenKind::BlockComment))
        .count()
}
