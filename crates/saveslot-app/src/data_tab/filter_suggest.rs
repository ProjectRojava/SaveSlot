//! The filter and `ORDER BY` bars' language support (Phase 12d): completion of the table's columns,
//! functions and keywords in a list under the field, and the text's problems (unknown column,
//! syntax) for a line under the bar. The analysis is `saveslot_lang::FilterContext`, tested there; this module
//! only connects it to the field's list popup (`Input::list`).

use std::sync::Arc;

use gpui_kit::component::IndexPath;
use gpui_kit::component::input::InputState;
use gpui_kit::component::list::{ListDelegate, ListItem, ListState};
use gpui_kit::{App, Context, Entity, ParentElement as _, Task, Window, div};
use lsp_types as lsp;
use saveslot_lang::{
    Clause, CompletionItem, CompletionKind, Diagnostic, FilterContext, ModelSnapshot,
};
use saveslot_model::DatabaseModel;

use crate::profile_connections::ProfileConnections;

/// Completions shown at most.
/// (An enum's values are listed whole up to this; the popup scrolls.)
const MAX_ITEMS: usize = 50;

/// The table the filter applies to, and where its database's model is kept.
pub(super) struct Target {
    pub clause: Clause,
    pub conns: Entity<ProfileConnections>,
    pub database: String,
    pub schema: String,
    pub table: String,
    pub engine: saveslot_core::EngineKind,
}

pub(super) struct FilterSuggest {
    input: Entity<InputState>,
    /// The analysis context, rebuilt when the model changes (keyed by its `Arc` address).
    context: Option<(usize, FilterContext)>,
    items: Vec<CompletionItem>,
    selected: Option<IndexPath>,
    /// The text last analysed and its problems; the field may have been set since (a recent
    /// filter chip), so the bar shows them only while the text still matches.
    analysed: String,
    problems: Vec<Diagnostic>,
    target: Target,
}

impl FilterSuggest {
    pub fn new(input: Entity<InputState>, target: Target) -> Self {
        Self {
            input,
            context: None,
            items: Vec::new(),
            selected: None,
            analysed: String::new(),
            problems: Vec::new(),
            target,
        }
    }

    /// The first problem of `text`, if it is the text last analysed. Advisory: the model may be
    /// stale, so applying the filter is never blocked; the server has the last word.
    pub fn problem(&self, text: &str) -> Option<&Diagnostic> {
        (self.analysed == text)
            .then(|| self.problems.first())
            .flatten()
    }

    /// Analyses the field's text as it is now. The popup searches on the trimmed text and skips a
    /// search whose trimmed text did not change, so after `and ` (a word, then a space) it would
    /// keep offering `and`, and after `= ` it would never get to offer the column's values.
    pub fn refresh(&mut self, cx: &App) {
        let (text, caret) = {
            let input = self.input.read(cx);
            (input.value().to_string(), input.cursor())
        };
        let model = self.model(cx);
        self.analyse(&text, caret.min(text.len()), model);
    }

    #[cfg(test)]
    pub fn labels_for_test(&self) -> Vec<String> {
        self.items.iter().map(|i| i.label.clone()).collect()
    }

    /// The newest model of the table's database (the explorer may refresh it while the tab is
    /// open), or none before the explorer has loaded one.
    fn model(&self, cx: &App) -> Option<Arc<DatabaseModel>> {
        self.target
            .conns
            .read(cx)
            .models
            .get(&self.target.database)
            .and_then(|m| m.model.clone())
    }

    fn context(&mut self, model: Option<Arc<DatabaseModel>>) -> &FilterContext {
        let key = model.as_ref().map_or(0, |m| Arc::as_ptr(m) as usize);
        if self.context.as_ref().is_none_or(|(k, _)| *k != key) {
            let engine = self.target.engine;
            let snapshot = Arc::new(match &model {
                Some(m) => ModelSnapshot::new(engine, m.clone()),
                None => ModelSnapshot::empty(engine),
            });
            let ctx = FilterContext::new(
                self.target.clause,
                &self.target.schema,
                &self.target.table,
                saveslot_lang::sql_dialect(engine),
                snapshot,
            );
            self.context = Some((key, ctx));
        }
        let (_, ctx) = self
            .context
            .as_ref()
            .expect("set just above when missing or stale");
        ctx
    }

    /// Analyse `text` with the caret at `caret`: completions for the word being typed (none
    /// between words, so the list stays out of the way) and the text's problems, except one
    /// ending at the caret: that word or clause is still being typed.
    fn analyse(&mut self, text: &str, caret: usize, model: Option<Arc<DatabaseModel>>) {
        let ctx = self.context(model);
        let items: Vec<CompletionItem> = ctx
            .completions(text, caret)
            .into_iter()
            // Between words there is nothing to complete, except a value after `=`.
            .filter(|c| !c.replace.is_empty() || c.kind == CompletionKind::Value)
            .take(MAX_ITEMS)
            .collect();
        let problems = ctx
            .diagnostics(text)
            .into_iter()
            .filter(|d| d.range.end != caret)
            .collect();
        self.items = items;
        self.analysed = text.to_owned();
        self.problems = problems;
        self.selected = None;
    }
}

impl ListDelegate for FilterSuggest {
    type Item = ListItem;

    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        let caret = self.input.read(cx).cursor().min(query.len());
        let model = self.model(cx);
        // A filter is one short expression: analysing it takes well under a millisecond.
        self.analyse(query, caret, model);
        cx.notify();
        Task::ready(())
    }

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.items.len()
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let item = self.items.get(ix.row)?;
        let detail = item
            .detail
            .clone()
            .unwrap_or_else(|| item.kind.label().to_owned());
        Some(
            ListItem::new(ix.row)
                .child(div().child(item.label.clone()))
                .suffix(move |_, _| div().child(detail.clone())),
        )
    }

    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.selected = ix;
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        let Some(item) = self.selected.and_then(|ix| self.items.get(ix.row)).cloned() else {
            return;
        };
        self.input.update(cx, |input, cx| {
            let text = input.value().to_string();
            let Some(spliced) = splice(&text, &item) else {
                return;
            };
            input.replace_all(spliced.text.as_str(), window, cx);
            // Columns count characters, so a multi-byte name before the caret is handled.
            let column = spliced
                .text
                .get(..spliced.caret)
                .map_or(0, |s| s.chars().count());
            input.set_cursor_position(lsp::Position::new(0, column as u32), window, cx);
        });
    }
}

/// The field's text with `item` applied, and where the caret goes.
#[derive(Debug, PartialEq, Eq)]
struct Spliced {
    text: String,
    caret: usize,
}

fn splice(text: &str, item: &CompletionItem) -> Option<Spliced> {
    let (start, end) = (item.replace.start, item.replace.end);
    let (before, after) = (text.get(..start)?, text.get(end..)?);
    // A keyword at the end of the text is followed by whatever comes next (`AND`, `OR`, `NOT`): the
    // space lets the next word complete without the user typing it first.
    let space = item.kind == CompletionKind::Keyword
        && after.is_empty()
        && item.caret.is_none()
        && !item.insert_text.ends_with(' ');
    let caret = start
        + item
            .caret
            .unwrap_or(item.insert_text.len() + usize::from(space));
    Some(Spliced {
        text: format!(
            "{before}{}{}{after}",
            item.insert_text,
            if space { " " } else { "" }
        ),
        caret,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(insert: &str, replace: std::ops::Range<usize>, caret: Option<usize>) -> CompletionItem {
        CompletionItem {
            kind: CompletionKind::Column,
            label: insert.into(),
            detail: None,
            documentation: None,
            insert_text: insert.into(),
            replace,
            caret,
        }
    }

    #[test]
    fn a_completion_replaces_the_word_and_puts_the_caret_after_it() {
        assert_eq!(
            splice("id > 5 AND na", &item("name", 11..13, None)),
            Some(Spliced {
                text: "id > 5 AND name".into(),
                caret: 15
            })
        );
        assert_eq!(
            splice("lo(x)", &item("lower()", 0..2, Some(6))).map(|s| s.caret),
            Some(6)
        );
        // A keyword at the end gets a space so the next word completes; a function keeps its caret.
        let mut and = item("and", 7..9, None);
        and.kind = CompletionKind::Keyword;
        assert_eq!(
            splice("id = 1 an", &and),
            Some(Spliced {
                text: "id = 1 and ".into(),
                caret: 11
            })
        );
        assert_eq!(
            splice("id = 1 an x", &and).map(|s| s.text),
            Some("id = 1 and x".into())
        );
        // A range that is not on a character boundary is refused, never split.
        assert_eq!(splice("é", &item("x", 1..2, None)), None);
    }
}
