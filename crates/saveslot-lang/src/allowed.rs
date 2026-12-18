//! The values a column accepts when the schema says so: an enum type (PostgreSQL, CockroachDB), an
//! inline `ENUM(…)`/`SET(…)` type (MySQL's spelling) or a plain `CHECK (col IN (…))` (SQLite, and
//! any engine whose checks are in the model). Pure text analysis over the model, so a new engine
//! needs only to fill the model, not to teach the filter bar anything.

use saveslot_model::{
    Body, Column, Constraint, ConstraintKind, DatabaseModel, ObjectKind, TypeShape,
};

/// The values a column is limited to, and where that limit comes from (for the list's detail).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowedValues {
    pub values: Vec<String>,
    pub source: String,
}

/// What limits `column`, if anything: its type first, then the table's checks.
/// `type_schema` is where an unqualified type name is looked up first, and `fallback_schema` is the
/// engine's default schema.
pub fn allowed_values(
    db: &DatabaseModel,
    type_schema: &str,
    fallback_schema: &str,
    column: &Column,
    constraints: &[Constraint],
) -> Option<AllowedValues> {
    if let Some(values) = inline_values(&column.type_name) {
        return Some(AllowedValues {
            values,
            source: column
                .type_name
                .split('(')
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned(),
        });
    }
    if let Some(found) = named_enum(db, type_schema, fallback_schema, &column.type_name) {
        return Some(found);
    }
    constraints
        .iter()
        .filter(|c| c.kind == ConstraintKind::Check)
        .filter_map(|c| c.check_expr.as_deref())
        .find_map(|expr| check_values(expr, &column.name))
        .map(|values| AllowedValues {
            values,
            source: "check constraint".to_owned(),
        })
}

/// `enum('a','b')` and `set('x','y')`, the way MySQL spells a column's type.
fn inline_values(type_name: &str) -> Option<Vec<String>> {
    let lower = type_name.trim_start().to_ascii_lowercase();
    let open = lower.find('(')?;
    if !matches!(lower[..open].trim(), "enum" | "set") {
        return None;
    }
    let body = type_name
        .trim_start()
        .get(open + 1..)?
        .trim_end()
        .strip_suffix(')')?;
    let mut values = Vec::new();
    let mut rest = body.trim_start();
    while !rest.is_empty() {
        let (value, after) = string_literal(rest)?;
        values.push(value);
        rest = after.trim_start();
        rest = match rest.strip_prefix(',') {
            Some(r) => r.trim_start(),
            None if rest.is_empty() => rest,
            None => return None,
        };
    }
    (!values.is_empty()).then_some(values)
}

/// A named enum type, found from a column's type text: `"Status"`, `app."Status"`, `status`.
fn named_enum(
    db: &DatabaseModel,
    type_schema: &str,
    fallback_schema: &str,
    type_name: &str,
) -> Option<AllowedValues> {
    let (schema, name) = split_type_name(type_name)?;
    let schemas = db.schemas.iter().filter(|s| match &schema {
        Some(wanted) => s.name == *wanted,
        None => s.name == type_schema || s.name == fallback_schema,
    });
    for schema in schemas {
        for object in &schema.objects {
            if object.meta.kind == ObjectKind::Type
                && object.meta.name == name
                && let Body::Type(t) = &object.body
                && let TypeShape::Enum(labels) = &t.shape
                && !labels.is_empty()
            {
                return Some(AllowedValues {
                    values: labels.clone(),
                    source: name,
                });
            }
        }
    }
    None
}

/// A type's text as (schema, name), unquoted: `"Status"`, ``app.`status` ``, `status`. Array and
/// parameterised types have no value list.
fn split_type_name(text: &str) -> Option<(Option<String>, String)> {
    let text = text.trim();
    if text.ends_with("[]") || text.contains('(') {
        return None;
    }
    // The last dot outside quotes separates the schema.
    let mut quote: Option<char> = None;
    let mut dot = None;
    for (i, c) in text.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '`') => quote = Some(c),
            (None, '.') => dot = Some(i),
            _ => {}
        }
    }
    let (schema, name) = match dot {
        Some(dot) => (Some(&text[..dot]), &text[dot + 1..]),
        None => (None, text),
    };
    Some((schema.map(unquote), unquote(name)))
}

/// An identifier without its quotes (`"` or `` ` ``, doubled inside) or brackets.
pub(crate) fn unquote(s: &str) -> String {
    for quote in ['"', '`'] {
        if let Some(inner) = s.strip_prefix(quote).and_then(|s| s.strip_suffix(quote)) {
            return inner.replace(&format!("{quote}{quote}"), &quote.to_string());
        }
    }
    match s.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        Some(inner) => inner.to_owned(),
        None => s.to_owned(),
    }
}

/// The literal at the start of `text` (`'it''s'`) and what follows it.
fn string_literal(text: &str) -> Option<(String, &str)> {
    let mut chars = text.strip_prefix('\'')?.char_indices().peekable();
    let body = &text[1..];
    let mut value = String::new();
    while let Some((i, c)) = chars.next() {
        if c != '\'' {
            value.push(c);
        } else if matches!(chars.peek(), Some((_, '\''))) {
            chars.next();
            value.push('\'');
        } else {
            return Some((value, &body[i + 1..]));
        }
    }
    None
}

/// The values of `column` in a check that only limits that column to a list: `col IN ('a','b')`,
/// `col = ANY (ARRAY['a','b'])`, `col = 'a' OR col = 'b'`, casts ignored. Anything else in the
/// expression (another column, `NOT`, `LIKE`, `AND`, comparisons) means the check says more than
/// "one of these", and no list is offered.
fn check_values(expr: &str, column: &str) -> Option<Vec<String>> {
    let mut values = Vec::new();
    let mut named = false;
    let mut rest = expr.trim();
    while !rest.is_empty() {
        let c = rest.chars().next()?;
        if c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | ',' | '=') {
            rest = &rest[c.len_utf8()..];
        } else if c == '\'' {
            let (value, after) = string_literal(rest)?;
            values.push(value);
            rest = after;
        } else if let Some(after) = rest.strip_prefix("::") {
            // A cast: its type words, with a length and an array mark (`character varying(10)[]`).
            rest = after.trim_start();
            while let Some(c) = rest.chars().next() {
                if c.is_alphanumeric() || c == '_' || c == ' ' || c == '.' {
                    rest = &rest[c.len_utf8()..];
                } else if c == '(' {
                    rest = &rest[rest.find(')')? + 1..];
                } else if rest.starts_with("[]") {
                    rest = &rest[2..];
                } else {
                    break;
                }
            }
        } else {
            let (word, after, quoted) = identifier(rest)?;
            let keyword = !quoted
                && ["in", "any", "array", "or"]
                    .iter()
                    .any(|k| word.eq_ignore_ascii_case(k));
            if !keyword {
                // The only name allowed is the column's own.
                let same = if quoted {
                    word == column
                } else {
                    word.eq_ignore_ascii_case(column)
                };
                if !same {
                    return None;
                }
                named = true;
            }
            rest = after;
        }
    }
    (named && !values.is_empty()).then_some(values)
}

/// The identifier or word at the start of `text`, what follows and whether it was quoted.
fn identifier(text: &str) -> Option<(String, &str, bool)> {
    let first = text.chars().next()?;
    let close = match first {
        '"' => Some('"'),
        '`' => Some('`'),
        '[' => Some(']'),
        _ => None,
    };
    if let Some(close) = close {
        let mut value = String::new();
        let mut chars = text[1..].char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if c == close && first != '[' && matches!(chars.peek(), Some((_, n)) if *n == close) {
                chars.next();
                value.push(close);
            } else if c == close {
                return Some((value, &text[i + 2..], true));
            } else {
                value.push(c);
            }
        }
        return None;
    }
    let end = text
        .char_indices()
        .find(|(_, c)| !(c.is_alphanumeric() || *c == '_' || *c == '$'))
        .map_or(text.len(), |(i, _)| i);
    (end > 0).then(|| (text[..end].to_owned(), &text[end..], false))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(expr: &str, column: &str) -> Option<Vec<String>> {
        check_values(expr, column)
    }

    #[test]
    fn inline_enum_and_set_types_list_their_values() {
        assert_eq!(
            inline_values("enum('new','it''s','done')"),
            Some(vec!["new".into(), "it's".into(), "done".into()])
        );
        assert_eq!(
            inline_values("SET('a', 'b')"),
            Some(vec!["a".into(), "b".into()])
        );
        assert_eq!(inline_values("varchar(10)"), None);
        assert_eq!(inline_values("enum()"), None);
        assert_eq!(inline_values("enum('a' 'b')"), None);
    }

    #[test]
    fn a_check_that_only_lists_values_gives_them() {
        let want = Some(vec!["a".to_owned(), "b".into()]);
        // SQLite and CockroachDB as written, PostgreSQL as it stores them, a chain of ORs.
        assert_eq!(values("\"s\" IN ('a','b')", "s"), want);
        assert_eq!(values("s IN ('a', 'b')", "S"), want);
        assert_eq!(
            values(
                "((s)::text = ANY ((ARRAY['a'::character varying, 'b'::character varying])::text[]))",
                "s"
            ),
            want
        );
        assert_eq!(values("(s = 'a'::text) OR (s = 'b'::text)", "s"), want);
        assert_eq!(values("`s` IN ('a','b')", "s"), want);
        assert_eq!(values("[s] IN ('a','b')", "s"), want);
    }

    #[test]
    fn a_check_that_says_more_gives_nothing() {
        for expr in [
            "s IN ('a','b') AND qty > 0",
            "s NOT IN ('a','b')",
            "s <> 'a'",
            "s LIKE 'a%'",
            "other IN ('a','b')",
            "s IN ('a','b') OR t IN ('c')",
            "length(s) > 1",
            "qty > 0",
            "s = ",
        ] {
            assert_eq!(values(expr, "s"), None, "{expr}");
        }
    }

    #[test]
    fn type_names_are_unquoted_for_every_quoting_style() {
        assert_eq!(split_type_name("\"Status\""), Some((None, "Status".into())));
        assert_eq!(
            split_type_name("app.\"Sta.tus\""),
            Some((Some("app".into()), "Sta.tus".into()))
        );
        assert_eq!(split_type_name("`s`"), Some((None, "s".into())));
        assert_eq!(split_type_name("status[]"), None);
        assert_eq!(unquote("[a b]"), "a b");
        assert_eq!(unquote("\"a\"\"b\""), "a\"b");
    }
}
