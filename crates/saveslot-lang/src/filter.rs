//! A data view's filter and `ORDER BY` bars as expression contexts (Phase 12d): the bar's text is
//! analysed as the `WHERE` (or `ORDER BY`) clause of `SELECT * FROM <schema>.<table> …`, so
//! completion offers the table's columns, functions and keywords, and diagnostics name unknown
//! columns, all with ranges in the bar's own text. The same shape the page query gives the text,
//! without its alias.

use std::sync::Arc;

use crate::SqlDialect;
use crate::analysis::{Analysis, FileContext};
use crate::completion::{CompletionItem, completions};
use crate::insight::{Diagnostic, diagnostics};
use crate::snapshot::ModelSnapshot;

/// Which clause the bar's text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clause {
    Where,
    OrderBy,
}

pub struct FilterContext {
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
        let quote = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
        let keyword = match clause {
            Clause::Where => "WHERE",
            Clause::OrderBy => "ORDER BY",
        };
        Self {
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
        let shift = self.prefix.len();
        let analysis = self.analyse(filter);
        completions(&analysis, shift + offset.min(filter.len()))
            .into_iter()
            .filter(|c| c.replace.start >= shift)
            .map(|mut c| {
                c.replace = c.replace.start - shift..c.replace.end - shift;
                c
            })
            .collect()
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
                d.range = d.range.start.max(shift).min(end) - shift..d.range.end.min(end) - shift;
                d
            })
            .collect()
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
}
