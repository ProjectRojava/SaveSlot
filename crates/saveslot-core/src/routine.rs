//! Where a failed compile of a routine or trigger points (Phase 14j). Pure.
//!
//! PostgreSQL gives a character position in the statement. CockroachDB gives an excerpt of the
//! body with a caret under it, in `DETAIL`. Both may give only `line N` of the body, in the
//! context.

use crate::DbError;

/// A 1-based line and column (in characters) of a statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Location {
    pub line: u32,
    pub column: u32,
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The place of the character `position` (1-based) of `text`.
fn of_position(text: &str, position: u32) -> Location {
    let before: String = text
        .chars()
        .take(position.saturating_sub(1) as usize)
        .collect();
    Location {
        line: count(before.matches('\n').count() + 1),
        column: count(
            before
                .rsplit('\n')
                .next()
                .unwrap_or_default()
                .chars()
                .count()
                + 1,
        ),
    }
}

/// The last `source SQL:` excerpt of a CockroachDB `DETAIL` (earlier ones show the statement
/// its parser made up), found anywhere in `statement`.
fn from_excerpt(detail: &str, statement: &str) -> Option<Location> {
    let block = detail.rsplit("source SQL:").next()?;
    let mut shown: Vec<&str> = Vec::new();
    let mut caret = None;
    for line in block.lines().skip_while(|l| l.is_empty()) {
        if line.trim() == "^" {
            caret = line.find('^');
            break;
        }
        shown.push(line.trim_end());
    }
    let (caret, failing) = (caret?, *shown.last()?);
    let column = failing
        .char_indices()
        .take_while(|(i, _)| *i < caret)
        .count()
        // A caret past the end of the line stays past it.
        + caret.saturating_sub(failing.len());
    let lines: Vec<&str> = statement.split('\n').map(str::trim_end).collect();
    let at = lines.windows(shown.len()).position(|w| w == shown)?;
    Some(Location {
        line: count(at + shown.len()),
        column: count(column + 1),
    })
}

/// `line N` of the context, counted from the line the body's dollar quote opens on.
fn from_context(context: &str, statement: &str) -> Option<Location> {
    let after = context.split(" line ").nth(1)?;
    let n: u32 = after
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()?;
    let body = statement.split('\n').position(|l| l.contains('$'))?;
    Some(Location {
        line: count(body).saturating_add(n),
        column: 1,
    })
}

/// Where in `statement` the server says `error` is, if it says.
pub fn error_location(statement: &str, error: &DbError) -> Option<Location> {
    if let Some(position) = error.position {
        return Some(of_position(statement, position));
    }
    error
        .detail
        .as_deref()
        .and_then(|d| from_excerpt(d, statement))
        .or_else(|| {
            error
                .context
                .as_deref()
                .and_then(|c| from_context(c, statement))
        })
}

/// The byte range to underline at `location`: the word there, else one character.
pub fn underline(text: &str, location: Location) -> std::ops::Range<usize> {
    let line_start: usize = text
        .split_inclusive('\n')
        .take(location.line.saturating_sub(1) as usize)
        .map(str::len)
        .sum();
    let line = text
        .get(line_start..)
        .and_then(|rest| rest.split('\n').next())
        .unwrap_or_default();
    let start = line
        .char_indices()
        .nth(location.column.saturating_sub(1) as usize)
        // Past the end: the last character of the line.
        .or_else(|| line.char_indices().last())
        .map_or(0, |(i, _)| i);
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut length = 0;
    for c in line.get(start..).unwrap_or_default().chars() {
        if length > 0 && !word(c) {
            break;
        }
        length += c.len_utf8();
        if !word(c) {
            break;
        }
    }
    line_start + start..line_start + start + length
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(position: Option<u32>, detail: Option<&str>, context: Option<&str>) -> DbError {
        DbError {
            sqlstate: "42601".into(),
            severity: "ERROR".into(),
            message: String::new(),
            detail: detail.map(str::to_owned),
            hint: None,
            position,
            context: context.map(str::to_owned),
        }
    }

    const FUNCTION: &str = "CREATE FUNCTION f() RETURNS int LANGUAGE plpgsql AS $$\ndeclare y int;\nbegin\n  y := 1 +;\nend $$";

    fn at(line: u32, column: u32) -> Option<Location> {
        Some(Location { line, column })
    }

    #[test]
    fn a_position_becomes_a_line_and_a_column() {
        let position = FUNCTION.find("+;").map(|i| count(i + 2));
        assert_eq!(
            error_location(FUNCTION, &error(position, None, None)),
            at(4, 11)
        );
    }

    #[test]
    fn the_last_excerpt_of_a_cockroach_detail_is_found_in_the_body() {
        let detail = "source SQL:\nSET ROW (1 +)\n            ^\n--\nsource SQL:\ndeclare y int;\nbegin\n  y := 1 +;\n          ^";
        assert_eq!(
            error_location(FUNCTION, &error(None, Some(detail), None)),
            at(4, 11)
        );
    }

    #[test]
    fn a_context_line_counts_from_the_dollar_quote() {
        let context = "compilation of PL/pgSQL function \"f\" near line 4";
        assert_eq!(
            error_location(FUNCTION, &error(None, None, Some(context))),
            at(4, 1)
        );
    }

    #[test]
    fn an_error_without_a_place_has_none() {
        assert_eq!(error_location(FUNCTION, &error(None, None, None)), None);
        assert_eq!(
            error_location(
                FUNCTION,
                &error(None, Some("source SQL:\nelsewhere\n^"), None)
            ),
            None
        );
    }

    #[test]
    fn the_word_at_a_place_is_underlined() {
        let text = "select\n  né frm t";
        let range = underline(text, Location { line: 2, column: 6 });
        assert_eq!(&text[range], "frm");
        let range = underline(text, Location { line: 2, column: 3 });
        assert_eq!(&text[range], "né");
        let range = underline(
            text,
            Location {
                line: 2,
                column: 99,
            },
        );
        assert_eq!(&text[range], "t");
    }
}
