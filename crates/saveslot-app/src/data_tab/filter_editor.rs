//! The filter and `ORDER BY` bars as one-line editors (Phase 12d, reworked): the same engine as the
//! console, so the text is coloured by what the analysis found its names to be, completes
//! columns, functions, keywords and the values a column is limited to, shows what a name is on
//! hover and underlines what is wrong. The analysis is `saveslot_lang::FilterContext`, tested
//! there; this module only connects it to the editor's providers.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::input::{Diagnostic, DiagnosticSeverity};
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{
    CompletionProvider, DocumentRangeSemanticTokensProvider, Editor, EditorState, HoverProvider,
    Rope, RopeExt as _,
};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, ParentElement as _, Result, Styled as _,
    Task, Window, div, px,
};
use lsp_types as lsp;
use saveslot_lang::{Clause, CompletionItem, CompletionKind, FilterContext, ModelSnapshot};
use saveslot_model::DatabaseModel;

use crate::profile_connections::ProfileConnections;
use crate::query_tab::language::{THEME_NAMES, encode_semantic_tokens, lsp_kind, lsp_range};
use crate::state::AppState;

/// Completions shown at most (an enum's values are listed whole up to this; the menu scrolls).
const MAX_ITEMS: usize = 50;

/// The table a bar applies to, and where its database's model is kept.
pub(super) struct Target {
    pub clause: Clause,
    pub conns: Entity<ProfileConnections>,
    pub database: String,
    pub schema: String,
    pub table: String,
    pub engine: saveslot_core::EngineKind,
}

/// What the editor asks of the analysis: completion, hover and colours for the bar's text.
pub(super) struct BarProvider {
    target: Target,
    /// The analysis context, rebuilt when the model changes (keyed by its `Arc` address).
    context: RefCell<Option<(usize, Rc<FilterContext>)>>,
}

impl BarProvider {
    pub fn new(target: Target) -> Rc<Self> {
        Rc::new(Self {
            target,
            context: RefCell::new(None),
        })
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

    fn context(&self, cx: &App) -> Rc<FilterContext> {
        let model = self.model(cx);
        let key = model.as_ref().map_or(0, |m| Arc::as_ptr(m) as usize);
        let mut slot = self.context.borrow_mut();
        if slot.as_ref().is_none_or(|(k, _)| *k != key) {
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
            *slot = Some((key, Rc::new(ctx)));
        }
        let (_, ctx) = slot.as_ref().expect("set just above when missing or stale");
        ctx.clone()
    }

    /// Completions for the word being typed at byte `caret` of `text` (none between words, so the
    /// menu stays out of the way, except a column's operators and its values after a comparison).
    /// A keyword at the end of the text brings a space so the next word completes straight away.
    pub fn completions(&self, text: &str, caret: usize, cx: &App) -> Vec<CompletionItem> {
        self.context(cx)
            .completions(text, caret)
            .into_iter()
            .filter(|c| {
                !c.replace.is_empty()
                    || matches!(c.kind, CompletionKind::Value | CompletionKind::Operator)
            })
            .take(MAX_ITEMS)
            .map(|mut c| {
                let at_end = text.get(c.replace.end..).is_some_and(str::is_empty);
                if c.kind == CompletionKind::Keyword
                    && at_end
                    && c.caret.is_none()
                    && !c.insert_text.ends_with(' ')
                {
                    c.insert_text.push(' ');
                }
                c
            })
            .collect()
    }

    /// The problems of `text`, except one ending at `typing_at`: that word or clause is still being
    /// typed. Advisory: the model may be stale, so applying is never blocked; the server has the
    /// last word.
    pub fn problems(
        &self,
        text: &str,
        typing_at: Option<usize>,
        cx: &App,
    ) -> Vec<saveslot_lang::Diagnostic> {
        self.context(cx)
            .diagnostics(text)
            .into_iter()
            .filter(|d| Some(d.range.end) != typing_at)
            .collect()
    }
}

impl CompletionProvider for BarProvider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: lsp::CompletionContext,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<lsp::CompletionResponse>> {
        let source = text.to_string();
        let items = BarProvider::completions(self, &source, offset, cx)
            .into_iter()
            .enumerate()
            .map(|(i, c)| lsp::CompletionItem {
                detail: Some(match &c.detail {
                    // What an operator means says enough.
                    Some(d) if c.kind == CompletionKind::Operator => d.clone(),
                    Some(d) => format!("{} · {d}", c.kind.label()),
                    None => c.kind.label().to_owned(),
                }),
                kind: Some(lsp_kind(c.kind)),
                documentation: c.documentation.map(|d| {
                    lsp::Documentation::MarkupContent(lsp::MarkupContent {
                        kind: lsp::MarkupKind::Markdown,
                        value: d,
                    })
                }),
                sort_text: Some(format!("{i:05}")),
                text_edit: Some(lsp::CompletionTextEdit::Edit(lsp::TextEdit {
                    range: lsp_range(text, &c.replace),
                    new_text: c.insert_text,
                })),
                label: c.label,
                ..lsp::CompletionItem::default()
            })
            .collect();
        Task::ready(Ok(lsp::CompletionResponse::Array(items)))
    }

    /// Any typed text: between words the analysis offers only a column's operators or values, so
    /// the menu opens after `id ` or `=` and closes by itself where there is nothing to say.
    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        !new_text.is_empty()
    }
}

impl HoverProvider for BarProvider {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Option<lsp::Hover>>> {
        let hover = self
            .context(cx)
            .hover(&text.to_string(), offset)
            .map(|h| lsp::Hover {
                range: Some(lsp_range(text, &h.range)),
                contents: lsp::HoverContents::Markup(lsp::MarkupContent {
                    kind: lsp::MarkupKind::Markdown,
                    value: h.text,
                }),
            });
        Task::ready(Ok(hover))
    }
}

impl DocumentRangeSemanticTokensProvider for BarProvider {
    fn legend(&self) -> lsp::SemanticTokensLegend {
        lsp::SemanticTokensLegend {
            token_types: THEME_NAMES
                .iter()
                .map(|n| lsp::SemanticTokenType::new(n))
                .collect(),
            token_modifiers: Vec::new(),
        }
    }

    fn semantic_tokens(
        &self,
        text: &Rope,
        _range: Range<usize>,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<lsp::SemanticTokens>> {
        let tokens = self.context(cx).semantic_tokens(&text.to_string());
        Task::ready(Ok(lsp::SemanticTokens {
            result_id: None,
            data: encode_semantic_tokens(text, tokens),
        }))
    }
}

/// A one-line editor for a bar: SQL colours, no gutter, Enter applies (`PressEnter`) instead of
/// starting a second line.
pub(super) fn new_bar(
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<super::DataTab>,
) -> Entity<EditorState> {
    cx.new(|cx| {
        EditorState::new(window, cx)
            .language("sql")
            .line_number(false)
            .folding(false)
            .indent_guides(false)
            .searchable(false)
            .soft_wrap(false)
            .submit_on_enter(true)
            // No closing quote or bracket after the caret: the Enter key also types a line break
            // into this multi-line engine, and one inside a pair would shift the range of the menu
            // row that Enter accepts. (`bar_edited` takes the break out.)
            .auto_close(false)
            .smart_indent(false)
            .placeholder(placeholder)
    })
}

/// Gives `state` the provider's completion, hover and colours.
pub(super) fn install<T: 'static>(
    state: &Entity<EditorState>,
    provider: &Rc<BarProvider>,
    cx: &mut Context<T>,
) {
    state.update(cx, |e, _| {
        let lsp = e.lsp_mut();
        lsp.completion_provider = Some(provider.clone());
        lsp.hover_provider = Some(provider.clone());
        lsp.semantic_tokens_provider = Some(provider.clone());
    });
}

/// Underlines `problems` in the bar (replacing the earlier ones).
pub(super) fn show_problems<T: 'static>(
    state: &Entity<EditorState>,
    problems: &[saveslot_lang::Diagnostic],
    cx: &mut Context<T>,
) {
    state.update(cx, |e, cx| {
        let rope = e.text().clone();
        if let Some(set) = e.diagnostics_mut() {
            set.reset(&rope);
            for d in problems {
                let range =
                    rope.offset_to_position(d.range.start)..rope.offset_to_position(d.range.end);
                let mut diag = Diagnostic::new(range, d.message.clone());
                diag.severity = match d.severity {
                    saveslot_lang::Severity::Error => DiagnosticSeverity::Error,
                    saveslot_lang::Severity::Warning => DiagnosticSeverity::Warning,
                    saveslot_lang::Severity::WeakWarning => DiagnosticSeverity::Hint,
                };
                diag.code = Some(d.code.into());
                diag.source = Some("saveslot".into());
                set.push(diag);
            }
        }
        cx.notify();
    });
}

/// A bar as it sits in the toolbar: an icon and the editor, in a bordered box that shows focus.
pub(super) fn render_bar(
    state: &Entity<EditorState>,
    icon: IconName,
    window: &Window,
    cx: &App,
) -> gpui_kit::Div {
    let theme = cx.theme();
    let focused = state.read(cx).focus_handle(cx).is_focused(window);
    let (ed, ui_percent) = {
        let u = &cx.global::<AppState>().settings.user;
        (u.editor.clone(), u.general.ui_font_percent)
    };
    let mut editor = Editor::new(state)
        .bordered(false)
        .h(gpui_kit::relative(1.))
        .small()
        .text_size(px(ed.font_size as f32 * ui_percent as f32 / 100.0));
    if !ed.font_family.is_empty() {
        editor = editor.font_family(ed.font_family.clone());
    }
    if !ed.ligatures {
        editor = editor.font_features(gpui_kit::FontFeatures::disable_ligatures());
    }
    h_flex()
        .h(px(28.))
        .px_2()
        .gap_1()
        .items_center()
        .rounded(theme.radius)
        .border_1()
        .border_color(if focused { theme.ring } else { theme.input })
        .bg(theme.background)
        .child(Icon::new(icon).size_3().text_color(theme.muted_foreground))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h(px(20.))
                .overflow_hidden()
                .child(editor),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    // The analysis itself is tested in `saveslot-lang`; the wiring is proved by the UI tests.
    #[test]
    fn the_legend_matches_the_consoles() {
        assert_eq!(THEME_NAMES.len(), saveslot_lang::TOKEN_LEGEND.len());
    }
}
