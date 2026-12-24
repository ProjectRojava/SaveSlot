//! What to do about an unknown name in a filter: the two mistakes that a plain "does not exist"
//! hides are a column whose name needs quotes, and text written without them.

use std::ops::Range;

use saveslot_sql::{Dialect, Token, tokenize_dialect};

use super::operators::ends_a_condition;
use super::{FilterContext, last_identifier};

impl FilterContext {
    /// What to do about the unknown column at `unknown` in `filter`, when it is one of the usual
    /// mistakes.
    pub(super) fn hint(&self, filter: &str, unknown: &Range<usize>) -> Option<String> {
        let written = filter.get(unknown.clone())?;
        let name = last_identifier(written)?;
        let (columns, _) = self.table_parts()?;
        let dialect = self.snapshot.dialect();
        let parts = tokenize_dialect(written, self.dialect, None);
        let one_name = parts.len() == 1;
        // `other.id`: quotes around `id` do not make it a column of another table.
        let of_this_table = one_name
            || parts
                .iter()
                .rev()
                .filter(|t| !t.kind.is_trivia())
                .nth(2)
                .and_then(|t| last_identifier(&written[t.range.clone()]))
                .is_some_and(|qualifier| qualifier.matches(&self.table));
        // The engine folded the bare name, so a column that differs only in case was not found.
        if !name.quoted
            && of_this_table
            && let Some(column) = columns.iter().find(|c| name.matches(&c.name))
            && column.name != dialect.fold_case(&name.text)
        {
            let quoted = dialect.quote_ident(&column.name).ok()?;
            return Some(format!("Write this column in double quotes: {quoted}."));
        }
        let after = filter.get(unknown.end..)?;
        let whole_value =
            one_name && (ends_a_condition(after) || after.trim_start().starts_with(','));
        if whole_value && value_goes_after(filter.get(..unknown.start)?, self.dialect) {
            let literal = dialect.literal(&name.text);
            return Some(format!(
                "There is no column {}. For text, use single quotes: {literal}.",
                name.text
            ));
        }
        None
    }
}

/// Is the end of `before` where a value goes: after a comparison or `LIKE`, or in an `IN (…)` list?
pub(super) fn value_goes_after(before: &str, dialect: Dialect) -> bool {
    let tokens: Vec<Token> = tokenize_dialect(before, dialect, None)
        .into_iter()
        .filter(|t| !t.kind.is_trivia())
        .collect();
    let word = |i: usize| before[tokens[i].range.clone()].to_ascii_lowercase();
    let Some(last) = tokens.len().checked_sub(1) else {
        return false;
    };
    match word(last).as_str() {
        "=" | "<>" | "!=" | "<" | "<=" | ">" | ">=" | "like" | "ilike" => true,
        "(" | "," => {
            let mut depth = 0usize;
            for i in (0..=last).rev() {
                match word(i).as_str() {
                    ")" => depth += 1,
                    "(" if depth == 0 => return i > 0 && word(i - 1) == "in",
                    "(" => depth -= 1,
                    _ => {}
                }
            }
            false
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use crate::filter::{Clause, FilterContext};
    use crate::fixtures::ModelBuilder;
    use saveslot_core::EngineKind::{self, Cockroach, MySql, Postgres, Sqlite};

    fn messages(engine: EngineKind, text: &str) -> Vec<String> {
        let snapshot = ModelBuilder::new(engine)
            .table(
                "public",
                "t",
                &[("id", "integer"), ("name", "text"), ("userId", "integer")],
            )
            .build();
        FilterContext::new(
            Clause::Where,
            "public",
            "t",
            crate::sql_dialect(engine),
            snapshot,
        )
        .diagnostics(text)
        .into_iter()
        .map(|d| d.message)
        .collect()
    }

    fn message(engine: EngineKind, text: &str) -> String {
        let found = messages(engine, text);
        assert_eq!(found.len(), 1, "{text}: {found:?}");
        found.into_iter().next().unwrap_or_default()
    }

    #[test]
    fn a_column_in_the_wrong_case_is_shown_in_quotes() {
        for engine in [Postgres, Cockroach] {
            for text in ["userId = 101", "id = userId", "USERID = 1"] {
                assert_eq!(
                    message(engine, text),
                    "Write this column in double quotes: \"userId\".",
                    "{text}"
                );
            }
        }
        for engine in [Sqlite, MySql] {
            assert!(messages(engine, "userId = 101").is_empty(), "{engine:?}");
        }
    }

    #[test]
    fn text_without_quotes_is_told_to_use_them() {
        for text in [
            "name = bob",
            "name = \"bob\"",
            "name LIKE bob",
            "name not ilike bob",
            "name IN ('a', bob)",
            "name IN (bob, 'a')",
            "(name != bob) AND id = 1",
        ] {
            assert_eq!(
                message(Postgres, text),
                "There is no column bob. For text, use single quotes: 'bob'.",
                "{text}"
            );
        }
        assert_eq!(
            message(MySql, "name = bob"),
            "There is no column bob. For text, use single quotes: 'bob'."
        );
        // MySQL reads double quotes as text already.
        assert!(messages(MySql, "name = \"bob\"").is_empty());
    }

    #[test]
    fn a_value_being_typed_is_not_offered_names_that_only_resemble_it() {
        let labels = |text: &str| -> Vec<String> {
            let snapshot = ModelBuilder::new(Postgres)
                .table("public", "t", &[("id", "integer"), ("name", "text")])
                .build();
            FilterContext::new(
                Clause::Where,
                "public",
                "t",
                crate::sql_dialect(Postgres),
                snapshot,
            )
            .completions(text, text.len())
            .into_iter()
            .map(|i| i.label)
            .collect()
        };
        // Enter would take `jsonb_build_object` instead of applying the filter.
        for text in ["name = bob", "name LIKE bob", "name IN ('a', bob"] {
            assert_eq!(labels(text), Vec::<String>::new(), "{text}");
        }
        assert_eq!(labels("name = low"), ["lower"]);
        assert_eq!(labels("name = na"), ["name"]);
        // Where a column is looked for, a loose match still helps.
        assert!(labels("nme").contains(&"name".to_owned()));
    }

    #[test]
    fn other_unknown_names_keep_the_plain_message() {
        for text in ["bob = 1", "lower(bob) = 'a'", "id IN (1, 2) AND bob"] {
            assert_eq!(
                message(Postgres, text),
                "Column bob does not exist in t.",
                "{text}"
            );
        }
        // Another table's column, or a wrong qualifier: quotes would not help.
        for engine in [Postgres, Sqlite, MySql] {
            for text in ["x.id = 1", "id = other.id", "x.userId = 1"] {
                for m in messages(engine, text) {
                    assert!(!m.contains("quotes"), "{engine:?} {text}: {m}");
                }
            }
        }
        for m in messages(
            Postgres,
            "EXISTS (SELECT 1 FROM other o WHERE o.name = 'x')",
        ) {
            assert!(!m.contains("quotes"), "{m}");
        }
        assert_eq!(
            message(Postgres, "t.userId = 1"),
            "Write this column in double quotes: \"userId\"."
        );
        // Quoting only the first part of a value would be wrong advice.
        for text in ["name = bob@x.com", "name = bob + 1", "name = t.bob"] {
            for m in messages(Postgres, text) {
                assert!(!m.contains("single quotes"), "{text}: {m}");
            }
        }
    }
}
