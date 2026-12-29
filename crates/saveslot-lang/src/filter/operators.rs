//! The operators the filter bar offers after a column: which ones suit its type, and where one can
//! go. Lexical like the values of `filter`, because a condition being typed does not parse yet.

use std::ops::Range;

use saveslot_sql::{Dialect, Token, TokenKind, tokenize_dialect};

use super::{FilterContext, last_identifier};
use crate::completion::{CompletionItem, CompletionKind};
use crate::ty::Ty;

/// An operator as written, and what it means.
type Operator = (&'static str, &'static str);

const EQUALITY: &[Operator] = &[("=", "equal to"), ("!=", "not equal to")];
const PATTERNS: &[Operator] = &[
    ("LIKE", "matches a pattern; % is any text"),
    ("NOT LIKE", "does not match a pattern"),
];
const ILIKE: Operator = ("ILIKE", "like LIKE, ignoring case");
const ORDER_AND_LISTS: &[Operator] = &[
    (">", "greater than"),
    ("<", "less than"),
    (">=", "at least"),
    ("<=", "at most"),
    ("IN", "any of a list"),
    ("NOT IN", "none of a list"),
    ("BETWEEN", "between two values, both included"),
];
const NULL_TESTS: &[Operator] = &[("IS NULL", "has no value"), ("IS NOT NULL", "has a value")];
/// What can follow a boolean column, which is a condition by itself.
const NEXT_CONDITION: &[Operator] = &[("AND", "both must match"), ("OR", "either may match")];

/// The clauses that can follow a `WHERE`, but never inside the parentheses a filter is put in.
const NOT_IN_A_FILTER: &[&str] = &["GROUP BY", "HAVING", "ORDER BY", "LIMIT", "RETURNING"];

pub(super) fn works_in_a_filter(item: &CompletionItem) -> bool {
    item.kind != CompletionKind::Keyword
        || !NOT_IN_A_FILTER
            .iter()
            .any(|w| item.label.eq_ignore_ascii_case(w))
}

fn operators_for(ty: &Ty, dialect: Dialect) -> Vec<Operator> {
    let mut out = Vec::new();
    if *ty != Ty::Json {
        out.extend(EQUALITY);
        if *ty == Ty::Text {
            out.extend(PATTERNS);
            if matches!(dialect, Dialect::Postgres | Dialect::CockroachDb) {
                out.push(ILIKE);
            }
        }
        out.extend(ORDER_AND_LISTS);
    }
    out.extend(NULL_TESTS);
    if *ty == Ty::Bool {
        out.extend(NEXT_CONDITION);
    }
    out
}

impl FilterContext {
    /// The operators that can come at `offset`, after a column that starts a condition, narrowed
    /// by what is typed of one. `None` where no operator goes: Enter must then apply the filter.
    pub(super) fn operator_completions(
        &self,
        filter: &str,
        offset: usize,
    ) -> Option<Vec<CompletionItem>> {
        let offset = offset.min(filter.len());
        let (before, after) = filter.split_at_checked(offset)?;
        if !ends_a_condition(after) {
            return None;
        }
        let (ty, column_end) = self.condition_column(before)?;
        let typed = before[column_end..].trim_start();
        let start = offset - typed.len();
        // A boolean column is a whole filter: a menu here would take the Enter that applies it.
        if typed.is_empty() && (start == column_end || ty == Ty::Bool) {
            return None;
        }
        // A finished condition: an empty menu, so that Enter applies it.
        let words: Vec<&str> = typed.split_whitespace().collect();
        if NULL_TESTS
            .iter()
            .any(|(op, _)| words.join(" ").eq_ignore_ascii_case(op))
        {
            return Some(Vec::new());
        }
        let lower_case = typed.contains(char::is_lowercase) && !typed.contains(char::is_uppercase);
        let items: Vec<CompletionItem> = operators_for(&ty, self.dialect)
            .into_iter()
            .filter(|(op, _)| {
                op.get(..typed.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(typed))
            })
            .map(|(op, meaning)| {
                let label = if lower_case {
                    op.to_ascii_lowercase()
                } else {
                    op.to_owned()
                };
                let list = matches!(op, "IN" | "NOT IN");
                CompletionItem {
                    kind: CompletionKind::Operator,
                    insert_text: format!("{label} {}", if list { "(" } else { "" }),
                    label,
                    detail: Some(meaning.to_owned()),
                    documentation: None,
                    replace: start..offset,
                    caret: None,
                }
            })
            .collect();
        (!items.is_empty()).then_some(items)
    }

    /// Does `before` end with a boolean column that starts a condition?
    pub(super) fn ends_with_a_boolean(&self, before: &str) -> bool {
        self.condition_column(before)
            .is_some_and(|(ty, end)| ty == Ty::Bool && end == before.len())
    }

    /// The type of the last column in `before` that starts a condition, and where its name ends.
    fn condition_column(&self, before: &str) -> Option<(Ty, usize)> {
        let tokens: Vec<Token> = tokenize_dialect(before, self.dialect, None)
            .into_iter()
            .filter(|t| !t.kind.is_trivia())
            .collect();
        (0..tokens.len()).rev().find_map(|i| {
            let Range { start, end } = tokens[i].range.clone();
            if !matches!(tokens[i].kind, TokenKind::Word | TokenKind::QuotedIdent) {
                return None;
            }
            let column = self.column(&last_identifier(&before[start..end])?)?;
            let qualified = i >= 2 && &before[tokens[i - 1].range.clone()] == ".";
            let first = if qualified { i - 2 } else { i };
            starts_a_condition(before, &tokens, first)
                .then(|| (Ty::of_column(&column.type_name, self.dialect), end))
        })
    }
}

/// Can a condition end here: is there nothing after the caret but the end of a group or the next
/// condition?
pub(super) fn ends_a_condition(after: &str) -> bool {
    let after = after.trim_start();
    let word_end = after
        .find(|c: char| !c.is_alphanumeric() && c != '_')
        .unwrap_or(after.len());
    let word = &after[..word_end];
    after.is_empty()
        || after.starts_with(')')
        || word.eq_ignore_ascii_case("and")
        || word.eq_ignore_ascii_case("or")
}

/// Is `tokens[i]` where a condition starts: at the beginning, or after `AND`, `OR`, `NOT` or a
/// grouping `(` that is itself in such a place?
fn starts_a_condition(text: &str, tokens: &[Token], i: usize) -> bool {
    let Some(previous) = i.checked_sub(1) else {
        return true;
    };
    match text[tokens[previous].range.clone()]
        .to_ascii_lowercase()
        .as_str()
    {
        "and" => !closes_a_between(text, tokens, previous),
        "or" => true,
        "not" | "(" => starts_a_condition(text, tokens, previous),
        _ => false,
    }
}

/// Does the `AND` at `tokens[and]` separate the two values of a `BETWEEN`?
fn closes_a_between(text: &str, tokens: &[Token], and: usize) -> bool {
    let mut depth = 0usize;
    for token in tokens[..and].iter().rev() {
        match text[token.range.clone()].to_ascii_lowercase().as_str() {
            ")" => depth += 1,
            "(" if depth == 0 => return false,
            "(" => depth -= 1,
            "between" if depth == 0 => return true,
            "and" | "or" if depth == 0 => return false,
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use crate::completion::{CompletionItem, CompletionKind};
    use crate::filter::{Clause, FilterContext};
    use crate::fixtures::ModelBuilder;
    use saveslot_core::EngineKind::{self, Cockroach, MySql, Postgres, Sqlite};

    fn context(engine: EngineKind, clause: Clause, table: &str) -> FilterContext {
        let snapshot = ModelBuilder::new(engine)
            .table(
                "public",
                "t",
                &[
                    ("id", "integer"),
                    ("name", "text"),
                    ("active", "boolean"),
                    ("doc", "jsonb"),
                    ("userId", "integer"),
                ],
            )
            .build();
        FilterContext::new(
            clause,
            "public",
            table,
            crate::sql_dialect(engine),
            snapshot,
        )
    }

    fn items_at(engine: EngineKind, text: &str, caret: usize) -> Vec<CompletionItem> {
        context(engine, Clause::Where, "t")
            .completions(text, caret)
            .into_iter()
            .filter(|i| i.kind == CompletionKind::Operator)
            .collect()
    }

    fn ops_at(engine: EngineKind, text: &str, caret: usize) -> Vec<String> {
        items_at(engine, text, caret)
            .into_iter()
            .map(|i| i.label)
            .collect()
    }

    fn ops(engine: EngineKind, text: &str) -> Vec<String> {
        ops_at(engine, text, text.len())
    }

    #[test]
    fn a_column_and_a_space_offer_the_operators_of_its_type() {
        assert_eq!(
            ops(Postgres, "id "),
            [
                "=",
                "!=",
                ">",
                "<",
                ">=",
                "<=",
                "IN",
                "NOT IN",
                "BETWEEN",
                "IS NULL",
                "IS NOT NULL"
            ]
        );
        for engine in [Postgres, Cockroach] {
            assert_eq!(
                ops(engine, "name ")[..5],
                ["=", "!=", "LIKE", "NOT LIKE", "ILIKE"]
            );
        }
        for engine in [Sqlite, MySql] {
            let offered = ops(engine, "name ");
            assert_eq!(offered[..4], ["=", "!=", "LIKE", "NOT LIKE"]);
            assert!(!offered.contains(&"ILIKE".to_owned()), "{engine:?}");
        }
        assert_eq!(ops(Postgres, "doc "), ["IS NULL", "IS NOT NULL"]);
        for text in [
            "\"userId\" ",
            "t.id ",
            "id = 1 AND id ",
            "id BETWEEN 1 AND 2 AND id ",
            "(id ",
            "NOT id ",
        ] {
            assert_eq!(ops(Postgres, text).len(), 11, "{text}");
        }
        assert_eq!(ops(MySql, "`id` ").len(), 11);
    }

    #[test]
    fn typing_narrows_the_operators() {
        assert_eq!(ops(Postgres, "id >"), [">", ">="]);
        assert_eq!(ops(Postgres, "id>"), [">", ">="]);
        assert_eq!(ops(Postgres, "name li"), ["like"]);
        assert_eq!(ops(Postgres, "name LI"), ["LIKE"]);
        assert_eq!(ops(Postgres, "id not i"), ["not in"]);
        assert_eq!(ops(Postgres, "id is n"), ["is null", "is not null"]);
        assert_eq!(ops(Postgres, "active a"), ["and"]);
        assert_eq!(ops(Postgres, "active ="), ["="]);
    }

    #[test]
    fn the_menu_stays_closed_where_no_operator_goes() {
        for text in [
            "",
            "id",
            "id = ",
            "id = 101 ",
            "id = id ",
            "id BETWEEN 1 AND id ",
            "lower(name ",
            "id IN (id ",
            "name = 'id ",
            "active ",
            "nope ",
        ] {
            assert!(ops(Postgres, text).is_empty(), "{text}");
        }
        // Inside a finished condition; but a closing bracket or the next condition may follow.
        assert!(ops_at(Postgres, "id  = 5", 3).is_empty());
        assert_eq!(ops_at(Postgres, "(id )", 4).len(), 11);
        assert_eq!(ops_at(Postgres, "id  and active", 3).len(), 11);
        let unknown = context(Postgres, Clause::Where, "not_loaded");
        assert!(
            unknown
                .completions("id ", 3)
                .iter()
                .all(|i| i.kind != CompletionKind::Operator)
        );
    }

    #[test]
    fn enter_is_free_after_a_finished_condition() {
        for engine in [Postgres, Sqlite, MySql] {
            for text in [
                "id IS NULL",
                "id is not null",
                "id is  null",
                "id = 101 AND name IS NULL",
                "active",
                "NOT active",
                "id = 1 AND active",
                "active = true",
                "active = TRUE",
            ] {
                let items = context(engine, Clause::Where, "t").completions(text, text.len());
                assert!(items.is_empty(), "{engine:?} {text}: {items:?}");
            }
        }
        // The ORDER BY bar keeps its menu.
        assert!(
            !context(Postgres, Clause::OrderBy, "t")
                .completions("active", 6)
                .is_empty()
        );
        // Unfinished ones still complete.
        for text in ["id IS NUL", "activ", "active = tru"] {
            let items = context(Postgres, Clause::Where, "t").completions(text, text.len());
            assert!(!items.is_empty(), "{text}");
        }
    }

    #[test]
    fn any_offset_is_safe() {
        for engine in [Postgres, Sqlite, MySql] {
            for text in ["é = 日本 ", "name = 'é", "active 🙂", "\"日 "] {
                for offset in 0..text.len() + 2 {
                    let _ = context(engine, Clause::Where, "t").completions(text, offset);
                }
            }
        }
    }

    #[test]
    fn an_operator_brings_what_comes_before_the_value() {
        let written = |text: &str, label: &str| {
            items_at(Postgres, text, text.len())
                .into_iter()
                .find(|i| i.label == label)
                .map(|i| (i.insert_text, i.replace))
        };
        assert_eq!(written("id ", "="), Some(("= ".into(), 3..3)));
        assert_eq!(written("id >", ">="), Some((">= ".into(), 3..4)));
        assert_eq!(written("id ", "IN"), Some(("IN (".into(), 3..3)));
        assert_eq!(
            written("id not i", "not in"),
            Some(("not in (".into(), 3..8))
        );
        let like = items_at(Postgres, "name li", 7);
        assert_eq!(
            like[0].detail.as_deref(),
            Some("matches a pattern; % is any text")
        );
    }

    #[test]
    fn words_that_cannot_work_in_a_filter_are_not_suggested() {
        const NEVER: [&str; 5] = ["GROUP BY", "HAVING", "ORDER BY", "LIMIT", "RETURNING"];
        let labels = |clause, text: &str| -> Vec<String> {
            context(Postgres, clause, "t")
                .completions(text, text.len())
                .into_iter()
                .map(|i| i.label.to_uppercase())
                .collect()
        };
        for text in [
            "lower(name) l",
            "lower(name) g",
            "lower(name) h",
            "lower(name) o",
            "id = 1 r",
        ] {
            let offered = labels(Clause::Where, text);
            assert!(
                offered.iter().all(|l| !NEVER.contains(&l.as_str())),
                "{text}: {offered:?}"
            );
        }
        // Nor in the sort bar, which takes columns and directions only.
        assert!(!labels(Clause::OrderBy, "id l").contains(&"LIMIT".to_owned()));
    }
}
