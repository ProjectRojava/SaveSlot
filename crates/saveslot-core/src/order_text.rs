//! The data view's `ORDER BY` bar (Phase 12d): the sort order as text, `col [ASC|DESC], …`, and
//! back. Only plain columns of the table are accepted: the order travels as `(column, Dir)` pairs
//! because keyset paging seeks on the sort columns (ADR-035), which an arbitrary expression cannot
//! give it. Expressions and `NULLS FIRST/LAST` are refused with a message saying so.

use crate::page::Dir;
use crate::sql::{TokenKind, quote_ident, tokenize};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OrderTextError {
    #[error("Column \"{0}\" is not in this table.")]
    UnknownColumn(String),
    #[error("The sort can only name columns, each with ASC or DESC; \"{0}\" is not understood.")]
    Unsupported(String),
    #[error(
        "NULLS FIRST and NULLS LAST are not supported here. Name columns, each with ASC or DESC."
    )]
    NullsPlacement,
    #[error("A column is missing before or after a comma.")]
    EmptyItem,
}

/// Parse `text` against the table's `columns`. An unquoted name matches its column exactly or,
/// failing that, case-insensitively when only one column matches (PostgreSQL folds unquoted names
/// to lower case; SQLite compares them without case). A quoted name must match exactly. Empty
/// text is the default order.
pub fn parse_order<'a>(
    text: &str,
    columns: impl IntoIterator<Item = &'a str> + Clone,
) -> Result<Vec<(String, Dir)>, OrderTextError> {
    let words: Vec<(TokenKind, &str)> = tokenize(text)
        .into_iter()
        .filter(|t| !t.kind.is_trivia())
        .filter_map(|t| Some((t.kind, text.get(t.range)?)))
        .collect();
    if words.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for item in words.split(|(k, s)| *k == TokenKind::Punct && *s == ",") {
        let (name, rest) = item.split_first().ok_or(OrderTextError::EmptyItem)?;
        // A call such as `lower(email)` is an expression, not a misspelt column.
        if rest.first().is_some_and(|(_, s)| *s == "(") {
            return Err(OrderTextError::Unsupported(name.1.to_owned()));
        }
        let column = match name {
            (TokenKind::Word, w) => find(w, false, columns.clone()),
            (TokenKind::QuotedIdent, q) => {
                let inner = q
                    .strip_prefix('"')
                    .and_then(|q| q.strip_suffix('"'))
                    .ok_or_else(|| OrderTextError::Unsupported((*q).to_owned()))?;
                find(&inner.replace("\"\"", "\""), true, columns.clone())
            }
            (_, other) => return Err(OrderTextError::Unsupported((*other).to_owned())),
        }?;
        let (dir, rest) = match rest {
            [(TokenKind::Word, w), after @ ..] if w.eq_ignore_ascii_case("asc") => {
                (Dir::Asc, after)
            }
            [(TokenKind::Word, w), after @ ..] if w.eq_ignore_ascii_case("desc") => {
                (Dir::Desc, after)
            }
            _ => (Dir::Asc, rest),
        };
        match rest {
            [] => {}
            [(TokenKind::Word, w), ..] if w.eq_ignore_ascii_case("nulls") => {
                return Err(OrderTextError::NullsPlacement);
            }
            [(_, w), ..] => return Err(OrderTextError::Unsupported((*w).to_owned())),
        }
        out.push((column, dir));
    }
    Ok(out)
}

fn find<'a>(
    name: &str,
    exact: bool,
    columns: impl IntoIterator<Item = &'a str>,
) -> Result<String, OrderTextError> {
    let columns: Vec<&str> = columns.into_iter().collect();
    if let Some(c) = columns.iter().find(|c| **c == name) {
        return Ok((*c).to_owned());
    }
    let mut folded = columns
        .iter()
        .filter(|c| !exact && c.eq_ignore_ascii_case(name));
    match (folded.next(), folded.next()) {
        (Some(c), None) => Ok((*c).to_owned()),
        _ => Err(OrderTextError::UnknownColumn(name.to_owned())),
    }
}

/// The order as the bar shows it: names quoted only where they need it, `DESC` spelled out.
pub fn format_order(order: &[(String, Dir)]) -> String {
    order
        .iter()
        .map(|(c, d)| {
            let plain = c
                .chars()
                .next()
                .is_some_and(|f| f.is_ascii_lowercase() || f == '_')
                && c.chars()
                    .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_');
            let name = if plain {
                c.clone()
            } else {
                quote_ident(c).unwrap_or_else(|_| c.clone())
            };
            match d {
                Dir::Asc => name,
                Dir::Desc => format!("{name} DESC"),
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLS: [&str; 4] = ["id", "email", "Name", "a\"b"];

    #[test]
    fn columns_with_directions_parse_and_round_trip() {
        let order = parse_order("id desc, EMAIL ,\"Name\" ASC, \"a\"\"b\"", COLS).unwrap();
        assert_eq!(
            order,
            vec![
                ("id".to_owned(), Dir::Desc),
                ("email".to_owned(), Dir::Asc),
                ("Name".to_owned(), Dir::Asc),
                ("a\"b".to_owned(), Dir::Asc),
            ]
        );
        let text = format_order(&order);
        assert_eq!(text, "id DESC, email, \"Name\", \"a\"\"b\"");
        assert_eq!(parse_order(&text, COLS).unwrap(), order);
        assert_eq!(parse_order("  ", COLS).unwrap(), vec![]);
    }

    #[test]
    fn unknown_columns_expressions_and_nulls_placement_are_refused() {
        assert_eq!(
            parse_order("nope", COLS),
            Err(OrderTextError::UnknownColumn("nope".into()))
        );
        assert_eq!(
            parse_order("\"name\"", COLS),
            Err(OrderTextError::UnknownColumn("name".into())),
            "a quoted name matches exactly"
        );
        assert_eq!(
            parse_order("id NULLS FIRST", COLS),
            Err(OrderTextError::NullsPlacement)
        );
        assert!(matches!(
            parse_order("lower(email)", COLS),
            Err(OrderTextError::Unsupported(_))
        ));
        assert!(matches!(
            parse_order("1", COLS),
            Err(OrderTextError::Unsupported(_))
        ));
        assert_eq!(parse_order("id,", COLS), Err(OrderTextError::EmptyItem));
    }

    #[test]
    fn nulls_placement_is_named_whatever_stands_before_it() {
        for text in ["id NULLS LAST", "id desc nulls last", "id ASC NULLS FIRST"] {
            let e = parse_order(text, COLS).unwrap_err();
            assert_eq!(
                e.to_string(),
                "NULLS FIRST and NULLS LAST are not supported here. Name columns, each with ASC \
                 or DESC.",
                "{text}"
            );
        }
        // Anything else after the direction is what is pointed at, not the direction.
        assert_eq!(
            parse_order("id desc foo", COLS),
            Err(OrderTextError::Unsupported("foo".into()))
        );
    }

    #[test]
    fn messages_start_with_a_capital_letter() {
        for text in ["nope", "lower(email)", "id,"] {
            let said = parse_order(text, COLS).unwrap_err().to_string();
            assert!(said.starts_with(char::is_uppercase), "{said}");
        }
    }

    #[test]
    fn a_case_insensitive_match_must_be_unique() {
        assert_eq!(
            parse_order("x", ["X", "x2"]).unwrap(),
            vec![("X".to_owned(), Dir::Asc)]
        );
        assert!(parse_order("ab", ["AB", "Ab"]).is_err());
    }
}
