//! A data view's filter and `ORDER BY` bars as expression contexts (Phase 12d): the bar's text is
//! analysed as the `WHERE` (or `ORDER BY`) clause of `SELECT * FROM <schema>.<table> …`, so
//! completion offers the table's columns, functions and keywords, and diagnostics name unknown
//! columns, all with ranges in the bar's own text. The same shape the page query gives the text,
//! without its alias.

use std::ops::Range;
use std::sync::Arc;

use saveslot_model::{Body, Column, Constraint};

use crate::SqlDialect;
use crate::allowed::{AllowedValues, allowed_values};
use crate::analysis::{Analysis, FileContext};
use crate::completion::{CompletionItem, CompletionKind, completions, written_name};
use crate::insight::{Diagnostic, Hover, SemanticToken, diagnostics, hover, semantic_tokens};
use crate::snapshot::ModelSnapshot;

mod example;
mod hints;
mod operators;

pub use example::filter_example;

/// Which clause the bar's text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clause {
    Where,
    OrderBy,
}

pub struct FilterContext {
    clause: Clause,
    schema: String,
    table: String,
    prefix: String,
    dialect: SqlDialect,
    snapshot: Arc<ModelSnapshot>,
}

impl FilterContext {
    pub fn new(
        clause: Clause,
        schema: &str,
        table: &str,
        dialect: SqlDialect,
        snapshot: Arc<ModelSnapshot>,
    ) -> Self {
        let quote = |s: &str| written_name(dialect, s, true);
        let keyword = match clause {
            Clause::Where => "WHERE",
            Clause::OrderBy => "ORDER BY",
        };
        Self {
            clause,
            schema: schema.to_owned(),
            table: table.to_owned(),
            prefix: format!(
                "SELECT * FROM {}.{} {keyword} ",
                quote(schema),
                quote(table)
            ),
            dialect,
            snapshot,
        }
    }

    fn analyse(&self, filter: &str) -> Analysis {
        Analysis::new(
            &format!("{}{filter}", self.prefix),
            self.dialect,
            self.snapshot.clone(),
            FileContext::default(),
        )
    }

    /// Completions at byte `offset` of `filter`, with `replace` ranges in `filter`.
    pub fn completions(&self, filter: &str, offset: usize) -> Vec<CompletionItem> {
        if self.clause == Clause::Where
            && let Some(items) = self
                .value_completions(filter, offset)
                .or_else(|| self.operator_completions(filter, offset))
        {
            return items;
        }
        let shift = self.prefix.len();
        // A value written without quotes must not be replaced on Enter by a name that only
        // resembles it (`bob` and `jsonb_build_object`).
        let word = word_at(filter, offset);
        let typed = filter.get(word.clone()).unwrap_or_default();
        let exact = self.clause == Clause::Where
            && filter
                .get(..word.start)
                .is_some_and(|before| hints::value_goes_after(before, self.dialect));
        let analysis = self.analyse(filter);
        let items: Vec<CompletionItem> = completions(&analysis, shift + offset.min(filter.len()))
            .into_iter()
            .filter(|c| c.replace.start >= shift)
            .filter(|c| match self.clause {
                Clause::Where => operators::works_in_a_filter(c),
                Clause::OrderBy => works_in_a_sort(c),
            })
            .filter(|c| !exact || starts_with(&c.label, typed))
            .map(|mut c| {
                c.replace = c.replace.start - shift..c.replace.end - shift;
                c
            })
            .collect();
        // A finished condition (`active`, `active = true`): Enter applies it, so nothing may be
        // offered that Enter would take instead.
        let finished = self.clause == Clause::Where
            && items
                .iter()
                .any(|c| c.insert_text.trim_end().eq_ignore_ascii_case(typed))
            && (exact
                || filter
                    .get(..word.end)
                    .is_some_and(|before| self.ends_with_a_boolean(before)));
        if finished { Vec::new() } else { items }
    }

    /// The labels of the enum type of the column the caret's value is compared with
    /// (`col = |`, `col <> 'a|'`, `col IN ('a', |`), or `None` where no value is expected or the
    /// column is not an enum.
    fn value_completions(&self, filter: &str, offset: usize) -> Option<Vec<CompletionItem>> {
        let offset = offset.min(filter.len());
        if !filter.is_char_boundary(offset) {
            return None;
        }
        let position = value_position(&filter[..offset])?;
        let allowed = self.allowed_values_of(&position.column)?;
        let dialect = self.snapshot.dialect();
        let typed = filter[position.word_start..offset]
            .trim_start_matches('\'')
            .to_lowercase();
        // The closing quote already after the caret belongs to the value being replaced.
        let end = if position.in_string && filter[offset..].starts_with('\'') {
            offset + 1
        } else {
            offset
        };
        Some(
            allowed
                .values
                .into_iter()
                .filter(|l| l.to_lowercase().starts_with(&typed))
                .map(|label| CompletionItem {
                    kind: CompletionKind::Value,
                    insert_text: dialect.literal(&label),
                    detail: Some(allowed.source.clone()),
                    documentation: None,
                    replace: position.word_start..end,
                    caret: None,
                    label,
                })
                .collect(),
        )
    }

    /// Names, keywords and literals of `filter`, coloured by what the analysis found they are
    /// (a column, a function, a keyword). Ranges are in `filter`; the fixed `SELECT … WHERE ` is
    /// not part of it.
    pub fn semantic_tokens(&self, filter: &str) -> Vec<SemanticToken> {
        let shift = self.prefix.len();
        semantic_tokens(&self.analyse(filter))
            .into_iter()
            .filter(|t| t.range.start >= shift)
            .map(|mut t| {
                t.range = t.range.start - shift..t.range.end - shift;
                t
            })
            .collect()
    }

    /// What the name at `offset` is (a column's type, a function's signature), with its range in
    /// `filter`.
    pub fn hover(&self, filter: &str, offset: usize) -> Option<Hover> {
        let shift = self.prefix.len();
        let mut hover = hover(&self.analyse(filter), shift + offset.min(filter.len()))?;
        if hover.range.start < shift {
            return None;
        }
        hover.range = hover.range.start - shift..hover.range.end - shift;
        Some(hover)
    }

    /// This table's columns and constraints, if the model has them.
    fn table_parts(&self) -> Option<(&[Column], &[Constraint])> {
        let table = self
            .snapshot
            .database()
            .schemas
            .iter()
            .filter(|s| s.name == self.schema)
            .flat_map(|s| &s.objects)
            .find(|o| o.meta.name == self.table)?;
        match &table.body {
            Body::Table(t) => Some((&t.columns, &t.constraints)),
            Body::View(v) => Some((&v.columns, &[])),
            _ => None,
        }
    }

    fn column(&self, name: &Ident) -> Option<&Column> {
        let (columns, _) = self.table_parts()?;
        columns.iter().find(|c| name.matches(&c.name))
    }

    /// What limits the values of `column` of this table, if the model says (see `allowed_values`).
    fn allowed_values_of(&self, column: &Ident) -> Option<AllowedValues> {
        let (_, constraints) = self.table_parts()?;
        allowed_values(
            self.snapshot.database(),
            &self.schema,
            self.snapshot.dialect().default_schema(),
            self.column(column)?,
            constraints,
        )
    }

    /// Problems in `filter` (syntax, unknown or ambiguous names), with ranges in `filter`. A
    /// problem the prefix itself would cause (the table is not in the model yet) is left out.
    pub fn diagnostics(&self, filter: &str) -> Vec<Diagnostic> {
        if filter.trim().is_empty() {
            return Vec::new();
        }
        let shift = self.prefix.len();
        let end = shift + filter.len();
        diagnostics(&self.analyse(filter))
            .into_iter()
            .filter(|d| d.range.start >= shift || d.range.end > shift)
            .filter(|d| d.code != "unknown-relation")
            .map(|mut d| {
                let unknown = d.code == "unknown-column";
                d.range = d.range.start.max(shift).min(end) - shift..d.range.end.min(end) - shift;
                if unknown && let Some(hint) = self.hint(filter, &d.range) {
                    d.message = hint;
                }
                d
            })
            .collect()
    }
}

/// A column name as written: quoted (exact) or bare (any case).
#[derive(Debug, PartialEq, Eq)]
struct Ident {
    text: String,
    quoted: bool,
}

impl Ident {
    fn matches(&self, column: &str) -> bool {
        if self.quoted {
            self.text == column
        } else {
            self.text.eq_ignore_ascii_case(column)
        }
    }
}

/// The unquoted word that ends at byte `offset` of `text`.
fn word_at(text: &str, offset: usize) -> Range<usize> {
    let end = offset.min(text.len());
    let start = text
        .get(..end)
        .and_then(|before| {
            before
                .char_indices()
                .rev()
                .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
                .last()
        })
        .map_or(end, |(i, _)| i);
    start..end
}

fn starts_with(name: &str, typed: &str) -> bool {
    name.to_lowercase().starts_with(&typed.to_lowercase())
}

/// Where a value is being typed and what it is compared with.
#[derive(Debug, PartialEq, Eq)]
struct ValuePosition {
    column: Ident,
    /// Where the word or string being typed starts (the opening quote of a string).
    word_start: usize,
    in_string: bool,
}

/// Is the caret (the end of `before`) where a value goes: after a comparison operator or inside
/// the list of an `IN (…)`, and which column is it compared with? Purely lexical: a statement
/// being typed does not parse yet.
fn value_position(before: &str) -> Option<ValuePosition> {
    // Inside a string literal when the quotes before the caret are odd in number (`''` escapes
    // keep the parity).
    let in_string = before.matches('\'').count() % 2 == 1;
    let word_start = if in_string {
        before.rfind('\'')?
    } else {
        word_at(before, before.len()).start
    };
    let head = before[..word_start].trim_end();
    let before_operand = if let Some(op) = ["<>", "!=", "<=", ">=", "=", "<", ">"]
        .iter()
        .find(|op| head.ends_with(**op))
    {
        &head[..head.len() - op.len()]
    } else if head.ends_with('(') || head.ends_with(',') {
        let open = list_start(head)?;
        let keyword = head[..open].trim_end();
        let lower = keyword.to_ascii_lowercase();
        let rest = lower.strip_suffix("in")?;
        if rest.ends_with(|c: char| c.is_alphanumeric() || c == '_') {
            return None;
        }
        let rest = rest.trim_end();
        let rest = rest
            .strip_suffix("not")
            .filter(|r| !r.ends_with(|c: char| c.is_alphanumeric() || c == '_'))
            .unwrap_or(rest);
        &head[..rest.len()]
    } else {
        return None;
    };
    Some(ValuePosition {
        column: last_identifier(before_operand.trim_end())?,
        word_start,
        in_string,
    })
}

/// The `(` that opens the list `head` ends inside: `head` ends with `(` or with a comma after
/// string literals.
fn list_start(head: &str) -> Option<usize> {
    let mut rest = head;
    loop {
        rest = rest.trim_end();
        if rest.ends_with('(') {
            return Some(rest.len() - 1);
        }
        rest = rest.strip_suffix(',')?.trim_end();
        rest = rest.strip_suffix('\'')?;
        // Back over the literal, whose own quotes are doubled.
        let mut end = rest.len();
        loop {
            end = rest[..end].rfind('\'')?;
            if rest[..end].ends_with('\'') {
                end -= 1;
            } else {
                break;
            }
        }
        rest = &rest[..end];
    }
}

/// The identifier a text ends with (the last part of `t."col"`), quoted (`"`, `` ` `` or `[ ]`) or bare.
fn last_identifier(text: &str) -> Option<Ident> {
    for (open, close) in [('"', '"'), ('`', '`'), ('[', ']')] {
        let Some(body) = text.strip_suffix(close) else {
            continue;
        };
        let mut end = body.len();
        loop {
            end = body[..end].rfind(open)?;
            // A doubled quote is part of the name; brackets do not double.
            if open == close && body[..end].ends_with(open) {
                end -= 1;
            } else {
                break;
            }
        }
        let inner = &body[end + 1..];
        let text = if open == close {
            inner.replace(&format!("{open}{open}"), &open.to_string())
        } else {
            inner.to_owned()
        };
        return Some(Ident { text, quoted: true });
    }
    let start = text
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '_' || *c == '$')
        .last()?
        .0;
    Some(Ident {
        text: text[start..].to_owned(),
        quoted: false,
    })
}

/// The sort bar takes columns, each with `ASC` or `DESC`, and nothing else
/// (`saveslot_core::parse_order`), so nothing else is offered.
fn works_in_a_sort(item: &CompletionItem) -> bool {
    match item.kind {
        CompletionKind::Column => true,
        CompletionKind::Keyword => ["ASC", "DESC"]
            .iter()
            .any(|k| item.label.eq_ignore_ascii_case(k)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::shop;
    use saveslot_core::EngineKind;

    fn users() -> FilterContext {
        let engine = EngineKind::Postgres;
        FilterContext::new(
            Clause::Where,
            "public",
            "users",
            crate::sql_dialect(engine),
            shop(engine),
        )
    }

    #[test]
    fn completion_offers_the_tables_columns_with_ranges_in_the_filter() {
        let c = users();
        let items = c.completions("em", 2);
        let email = items
            .iter()
            .find(|i| i.label == "email")
            .expect("email is offered");
        assert_eq!(email.replace, 0..2);
        assert!(
            !items.iter().any(|i| i.label == "total"),
            "orders.total is not in scope"
        );
        let after = c.completions("id > 5 AND na", 13);
        assert!(
            after
                .iter()
                .any(|i| i.label == "name" && i.replace == (11..13))
        );
    }

    #[test]
    fn names_and_keywords_are_coloured_at_their_place_in_the_filter() {
        use crate::SemanticKind;
        let c = users();
        let text = "email IS NULL AND lower(name) = 'x'";
        let tokens = c.semantic_tokens(text);
        let kind_at = |word: &str| {
            let start = text.find(word).expect("in the text");
            tokens
                .iter()
                .find(|t| t.range == (start..start + word.len()))
                .map(|t| t.kind)
        };
        assert_eq!(kind_at("email"), Some(SemanticKind::Column));
        assert_eq!(kind_at("name"), Some(SemanticKind::Column));
        assert_eq!(kind_at("lower"), Some(SemanticKind::Function));
        // Nothing of the fixed `SELECT * FROM … WHERE ` leaks into the bar's own ranges.
        assert!(
            tokens.iter().all(|t| t.range.end <= text.len()),
            "{tokens:?}"
        );
    }

    #[test]
    fn hover_names_a_column_with_its_range_in_the_filter() {
        let c = users();
        let h = c.hover("id > 5 AND email = 'a'", 13).expect("a column");
        assert_eq!(h.range, 11..16);
        assert!(h.text.contains("email"), "{}", h.text);
        assert!(c.hover("", 0).is_none());
    }

    #[test]
    fn diagnostics_name_unknown_columns_at_their_place_in_the_filter() {
        let c = users();
        assert!(c.diagnostics("email IS NULL AND id > 3").is_empty());
        assert!(c.diagnostics("   ").is_empty());
        let d = c.diagnostics("emial IS NULL");
        assert_eq!(d.len(), 1, "{d:?}");
        assert_eq!(d[0].code, "unknown-column");
        assert_eq!(d[0].range, 0..5);
        let syntax = c.diagnostics("id >");
        assert!(syntax.iter().any(|d| d.code == "syntax"), "{syntax:?}");
        assert!(syntax.iter().all(|d| d.range.end <= 4));
    }

    #[test]
    fn a_table_missing_from_the_model_gives_no_false_alarms() {
        let engine = EngineKind::Postgres;
        let c = FilterContext::new(
            Clause::Where,
            "public",
            "not_loaded",
            crate::sql_dialect(engine),
            shop(engine),
        );
        assert!(
            c.diagnostics("anything = 1")
                .iter()
                .all(|d| d.code != "unknown-relation"),
        );
    }

    fn status_orders() -> FilterContext {
        let engine = EngineKind::Postgres;
        let snapshot = crate::fixtures::ModelBuilder::new(engine)
            .enum_type("public", "OrderStatus", &["pending", "approved", "it's"])
            .enum_type("billing", "plan", &["free", "paid"])
            .table(
                "public",
                "Order",
                &[
                    ("id", "bigint"),
                    ("orderStatus", "\"OrderStatus\""),
                    ("plan", "billing.plan"),
                    ("tags", "\"OrderStatus\"[]"),
                    ("note", "text"),
                ],
            )
            .build();
        FilterContext::new(
            Clause::Where,
            "public",
            "Order",
            crate::sql_dialect(engine),
            snapshot,
        )
    }

    fn values(c: &FilterContext, text: &str) -> Vec<String> {
        c.completions(text, text.len())
            .into_iter()
            .filter(|i| i.kind == CompletionKind::Value)
            .map(|i| i.insert_text)
            .collect()
    }

    #[test]
    fn an_enum_columns_values_are_offered_after_a_comparison() {
        let c = status_orders();
        let all = vec!["'pending'", "'approved'", "'it''s'"];
        assert_eq!(values(&c, "\"orderStatus\"="), all);
        assert_eq!(values(&c, "\"orderStatus\" = "), all);
        assert_eq!(values(&c, "\"orderStatus\" <> "), all);
        assert_eq!(values(&c, "id > 1 and \"orderStatus\" != '"), all);
        // Typing narrows by prefix, in a string or out of one.
        assert_eq!(values(&c, "\"orderStatus\" = 'ap"), vec!["'approved'"]);
        assert_eq!(values(&c, "\"orderStatus\" = AP"), vec!["'approved'"]);
        // An other-schema type, written qualified in the model.
        assert_eq!(values(&c, "plan = "), vec!["'free'", "'paid'"]);
        // Bare names fold, qualified columns use their last part.
        assert_eq!(values(&c, "orderstatus = ").len(), 3);
        assert_eq!(values(&c, "\"Order\".\"orderStatus\" = ").len(), 3);
    }

    #[test]
    fn values_come_from_inline_enum_types_and_check_lists_on_any_engine() {
        // MySQL-style inline types and SQLite's checks, with their own quoting of names.
        for engine in [EngineKind::Sqlite, EngineKind::Postgres] {
            let schema = crate::sql_dialect(engine);
            let main = if engine == EngineKind::Sqlite {
                "main"
            } else {
                "public"
            };
            let snapshot = crate::fixtures::ModelBuilder::new(engine)
                .table(
                    main,
                    "t",
                    &[
                        ("kind", "enum('a','it''s')"),
                        ("state", "text"),
                        ("n", "integer"),
                    ],
                )
                .check(main, "t", "\"state\" IN ('open','closed')")
                .check(main, "t", "n > 0")
                .build();
            let c = FilterContext::new(Clause::Where, main, "t", schema, snapshot);
            assert_eq!(values(&c, "kind = "), vec!["'a'", "'it''s'"], "{engine:?}");
            assert_eq!(
                values(&c, "`kind` = "),
                vec!["'a'", "'it''s'"],
                "{engine:?}"
            );
            assert_eq!(
                values(&c, "[state] in ("),
                vec!["'open'", "'closed'"],
                "{engine:?}"
            );
            assert_eq!(values(&c, "state = 'cl"), vec!["'closed'"], "{engine:?}");
            assert!(values(&c, "n = ").is_empty(), "{engine:?}");
            let detail = c.completions("state = ", 8);
            assert_eq!(detail[0].detail.as_deref(), Some("check constraint"));
        }
    }

    #[test]
    fn the_values_of_an_in_list_are_offered_after_each_comma() {
        let c = status_orders();
        assert_eq!(values(&c, "\"orderStatus\" in (").len(), 3);
        assert_eq!(values(&c, "\"orderStatus\" IN ('pending', ").len(), 3);
        assert_eq!(
            values(&c, "\"orderStatus\" not in ('pending','it''s', 'a"),
            vec!["'approved'"]
        );
        // A list of something else, or a function call, is no list of this column's values.
        assert!(values(&c, "\"orderStatus\" = lower(").is_empty());
        assert!(values(&c, "id in (").is_empty());
    }

    #[test]
    fn no_values_are_offered_where_none_is_expected() {
        let c = status_orders();
        assert!(values(&c, "\"orderStatus\"").is_empty());
        assert!(values(&c, "\"orderStatus\" is ").is_empty());
        assert!(values(&c, "note = ").is_empty(), "text is not an enum");
        assert!(values(&c, "tags = ").is_empty(), "an array is not an enum");
        assert!(values(&c, "id = ").is_empty());
        assert!(values(&c, "nope = ").is_empty());
        // The ORDER BY bar has no values.
        let engine = EngineKind::Postgres;
        let order = FilterContext::new(
            Clause::OrderBy,
            "public",
            "Order",
            crate::sql_dialect(engine),
            status_orders().snapshot.clone(),
        );
        assert!(values(&order, "\"orderStatus\" = ").is_empty());
    }

    #[test]
    fn a_value_replaces_the_word_and_the_closing_quote_after_the_caret() {
        let c = status_orders();
        let text = "\"orderStatus\" = 'ap'";
        let items = c.completions(text, text.len() - 1);
        let approved = items
            .iter()
            .find(|i| i.label == "approved")
            .expect("offered");
        assert_eq!(approved.replace, 16..text.len());
        assert_eq!(approved.detail.as_deref(), Some("OrderStatus"));
    }

    #[test]
    fn the_order_by_clause_completes_and_checks_columns_too() {
        let engine = EngineKind::Postgres;
        let c = FilterContext::new(
            Clause::OrderBy,
            "public",
            "users",
            crate::sql_dialect(engine),
            shop(engine),
        );
        assert!(
            c.completions("id DESC, na", 11)
                .iter()
                .any(|i| i.label == "name" && i.replace == (9..11))
        );
        assert!(c.diagnostics("id DESC, name").is_empty());
        let d = c.diagnostics("nmae");
        assert_eq!(
            d.first().map(|d| (d.code, d.range.clone())),
            Some(("unknown-column", 0..4))
        );
    }

    #[test]
    fn the_sort_offers_only_what_it_accepts() {
        let engine = EngineKind::Postgres;
        let c = FilterContext::new(
            Clause::OrderBy,
            "public",
            "users",
            crate::sql_dialect(engine),
            shop(engine),
        );
        let labels = |text: &str| -> Vec<String> {
            let offered = c.completions(text, text.len());
            offered
                .into_iter()
                .map(|i| i.label.to_ascii_uppercase())
                .collect()
        };
        for text in ["id n", "id desc n", "id l", "id o", "l"] {
            let refused: Vec<String> = labels(text)
                .into_iter()
                .filter(|l| l.starts_with("NULLS") || l == "LIMIT" || l == "OFFSET" || l == "LOWER")
                .collect();
            assert!(refused.is_empty(), "{text:?}: {refused:?}");
        }
        assert!(labels("id d").contains(&"DESC".to_owned()));
        assert!(labels("na").contains(&"NAME".to_owned()));
    }
}
