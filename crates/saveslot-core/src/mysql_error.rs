//! Where in a statement a MySQL or MariaDB syntax error is.
//!
//! The server reports a place as text, not a number: `… right syntax to use near '<rest of the
//! statement>' at line N`. MySQL cuts the quoted rest at 80 characters; MariaDB at 77 and adds
//! `...`. MariaDB's line number can be wrong after a multi-line string, so the fragment is the
//! evidence and the line only says where to start looking.

/// The byte offset into `statement` where the server says the error is, always on a character
/// boundary; `None` when the message names no place (a missing table, a constraint, …).
pub fn error_position(message: &str, statement: &str) -> Option<usize> {
    let (fragment, line) = near_fragment(message)?;
    let end_of_text = statement.trim_end();
    if fragment.trim().is_empty() {
        // `near ''`: the statement ended where more was expected.
        return Some(end_of_text.len());
    }
    // Not cut: the fragment is the whole rest of the statement, so it is the statement's tail. This
    // cannot match anywhere else, which is why it comes first.
    let tail = fragment.trim_end();
    if let Some(start) = end_of_text.len().checked_sub(tail.len())
        && end_of_text.is_char_boundary(start)
        && end_of_text.ends_with(tail)
    {
        return Some(start);
    }
    // Cut at 80 characters (MariaDB: 77 and `...`), possibly mid-character (a replacement
    // character): look for what is left, from the reported line on.
    let head = fragment
        .trim_end_matches('\u{fffd}')
        .trim_end_matches("...")
        .trim_end_matches('\u{fffd}');
    if head.is_empty() {
        return None;
    }
    let from = line_start(statement, line);
    statement
        .get(from..)
        .and_then(|rest| rest.find(head))
        .map(|i| from + i)
        .or_else(|| statement.find(head))
}

/// The text between `near '` and the closing `' at line N`, and N.
fn near_fragment(message: &str) -> Option<(&str, usize)> {
    const OPEN: &str = "near '";
    const CLOSE: &str = "' at line ";
    let rest = message.get(message.find(OPEN)? + OPEN.len()..)?;
    let close = rest.rfind(CLOSE)?;
    let digits = rest.get(close + CLOSE.len()..)?.trim();
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((rest.get(..close)?, digits.parse().ok()?))
}

/// Byte offset where the 1-based `line` starts; the start of the text when it has fewer lines.
fn line_start(statement: &str, line: usize) -> usize {
    statement
        .match_indices('\n')
        .nth(line.saturating_sub(2))
        .filter(|_| line > 1)
        .map_or(0, |(i, _)| i + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn syntax(fragment: &str, line: usize) -> String {
        format!(
            "You have an error in your SQL syntax; check the manual that corresponds to your MySQL server version for the right syntax to use near '{fragment}' at line {line}"
        )
    }

    #[test]
    fn position_of_near_fragment_on_line_one() {
        let stmt = "SELECT 1 FRO t";
        assert_eq!(error_position(&syntax("t", 1), stmt), Some(13));
        let stmt = "SELEC é";
        assert_eq!(error_position(&syntax("SELEC é", 1), stmt), Some(0));
    }

    #[test]
    fn position_on_a_later_line() {
        let stmt = "SELECT 1,\n  2 +* 3";
        assert_eq!(error_position(&syntax("* 3", 2), stmt), Some(15));
        let stmt = "SELECT\n 1\n y y";
        assert_eq!(&stmt[13..], "y");
        assert_eq!(error_position(&syntax("y", 3), stmt), Some(13));
    }

    #[test]
    fn the_fragment_decides_when_mariadb_counts_the_line_wrong() {
        // MariaDB reports line 1 for a token on line 2 after a multi-line string.
        let stmt = "SELECT 'a\nb' x y";
        assert_eq!(error_position(&syntax("y", 1), stmt), Some(15));
    }

    #[test]
    fn an_empty_fragment_is_the_end_of_the_statement() {
        let stmt = "SELECT\n 1\n FROM  \n";
        assert_eq!(
            error_position(&syntax("", 3), stmt),
            Some(stmt.trim_end().len())
        );
    }

    #[test]
    fn a_cut_fragment_is_found_by_its_start() {
        let tail = (0..40)
            .map(|i| format!("col_{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let stmt = format!("SELECT 1 FRO {tail}");
        let mysql: String = tail.chars().take(80).collect();
        let maria = format!("{}...", tail.chars().take(77).collect::<String>());
        assert_eq!(error_position(&syntax(&mysql, 1), &stmt), Some(13));
        assert_eq!(error_position(&syntax(&maria, 1), &stmt), Some(13));
        // A multi-byte character cut in half arrives as a replacement character.
        let broken = format!("{}\u{fffd}", tail.chars().take(30).collect::<String>());
        assert_eq!(error_position(&syntax(&broken, 1), &stmt), Some(13));
    }

    #[test]
    fn a_quote_inside_the_fragment_is_part_of_it() {
        let stmt = "SELECT 'it''s', FRO 'x'";
        assert_eq!(error_position(&syntax("FRO 'x'", 1), stmt), Some(16));
    }

    #[test]
    fn no_fragment_gives_none() {
        for message in [
            "Table 'saveslot.no_such_table' doesn't exist",
            "Unknown column 'FRO' in 'field list'",
            "Duplicate entry '1' for key 'PRIMARY'",
            "",
            // A near fragment whose line is missing is not trusted.
            "right syntax to use near 'x'",
            "right syntax to use near 'x' at line two",
        ] {
            assert_eq!(error_position(message, "SELECT 1 FRO x"), None, "{message}");
        }
    }

    #[test]
    fn a_fragment_that_is_not_in_the_statement_gives_none() {
        assert_eq!(
            error_position(&syntax("something else", 1), "SELECT 1"),
            None
        );
    }

    proptest! {
        #[test]
        fn position_with_multibyte_text_is_on_a_char_boundary(
            statement in "[a-zé中😀 \\n'\"`,;()*+0-9]{0,200}",
            cut in 0usize..220,
            maria in any::<bool>(),
        ) {
            let boundaries: Vec<usize> = statement.char_indices().map(|(i, _)| i).chain([statement.len()]).collect();
            let at = boundaries[cut % boundaries.len()];
            let rest = &statement[at..];
            let line = statement[..at].matches('\n').count() + 1;
            let (fragment, cut_short) = if rest.chars().count() <= if maria { 77 } else { 80 } {
                (rest.to_owned(), false)
            } else if maria {
                (format!("{}...", rest.chars().take(77).collect::<String>()), true)
            } else {
                (rest.chars().take(80).collect::<String>(), true)
            };
            let found = error_position(&syntax(&fragment, line), &statement);
            if let Some(p) = found {
                prop_assert!(statement.is_char_boundary(p), "{p} is inside a character of {statement:?}");
                prop_assert!(p <= statement.len());
            }
            if !cut_short && !rest.trim().is_empty() {
                prop_assert_eq!(found, Some(at), "whole-rest fragment {:?} of {:?}", fragment, statement);
            }
            if !rest.trim().is_empty() {
                // Wherever it lands, the text there starts the way the fragment says.
                let p = found.expect("a fragment that occurs in the statement is found");
                let head: String = fragment.trim_end_matches("...").chars().take(10).collect();
                prop_assert!(statement[p..].starts_with(head.trim_end()) || cut_short);
            }
        }
    }
}
