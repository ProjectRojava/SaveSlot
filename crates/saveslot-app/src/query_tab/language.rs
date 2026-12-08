//! The SQL language service of a query tab (Phase 11k): analysis of the script after each edit
//! (debounced, on a background thread, stale results dropped), diagnostics in the editor,
//! completion, hover and formatting.
//!
//! The pure logic lives in `saveslot-lang` and is tested there; this module only connects it to
//! the editor kit's providers. Parameters (`:id`, `${var}`) are masked with same-length filler
//! before analysis so the script parses and every offset stays valid.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::Result;
use gpui_kit::component::input::{CompletionProvider, HoverProvider, Rope};
use lsp_types as lsp;
use saveslot_lang::{
    Analysis, FileContext, FormatStyle, ModelSnapshot, ParamPatterns, SqlDialect, mask_params,
    param_ranges,
};
use saveslot_model::DatabaseModel;

use super::params::patterns_for;
use super::*;

/// Edits are analysed after this much quiet.
const DEBOUNCE: Duration = Duration::from_millis(100);

/// What the editor's providers read: the newest finished analysis and what it was built with.
pub(super) struct Shared {
    analysis: Option<Arc<Analysis>>,
    snapshot: Arc<ModelSnapshot>,
    /// Identity of the model the snapshot was built from (`Arc` address), to rebuild only on change.
    model_key: usize,
    engine: saveslot_core::EngineKind,
    dialect: SqlDialect,
    patterns: ParamPatterns,
    /// The console's `search_path`, when the user chose a schema.
    search_path: Vec<String>,
}

pub(super) struct Language {
    shared: Rc<RefCell<Shared>>,
    /// Counts edits; a result for an older count is dropped.
    version: u64,
    task: Option<Task<()>>,
}

impl Language {
    pub(super) fn new(
        engine: saveslot_core::EngineKind,
        dialect: SqlDialect,
        patterns: ParamPatterns,
    ) -> Self {
        Self {
            shared: Rc::new(RefCell::new(Shared {
                analysis: None,
                snapshot: Arc::new(ModelSnapshot::empty(engine)),
                model_key: 0,
                engine,
                dialect,
                patterns,
                search_path: Vec::new(),
            })),
            version: 0,
            task: None,
        }
    }
}

impl Language {
    pub(super) fn set_search_path(&mut self, path: Vec<String>) {
        self.shared.borrow_mut().search_path = path;
    }
}

fn model_key(model: &Option<Arc<DatabaseModel>>) -> usize {
    model.as_ref().map_or(0, |m| Arc::as_ptr(m) as usize)
}

/// Everything the background thread needs, so it touches no entity.
struct Job {
    masked: String,
    dialect: SqlDialect,
    engine: saveslot_core::EngineKind,
    model: Option<Arc<DatabaseModel>>,
    key: usize,
    cached: Option<Arc<ModelSnapshot>>,
    search_path: Vec<String>,
    version: u64,
}

struct Done {
    analysis: Arc<Analysis>,
    snapshot: Arc<ModelSnapshot>,
    key: usize,
    diagnostics: Vec<saveslot_lang::Diagnostic>,
}

impl Job {
    fn run(self) -> Done {
        let snapshot = self.cached.unwrap_or_else(|| {
            Arc::new(match self.model {
                Some(m) => ModelSnapshot::new(self.engine, m),
                None => ModelSnapshot::empty(self.engine),
            })
        });
        let context = FileContext {
            search_path: self.search_path,
            version: self.version,
            ..FileContext::default()
        };
        let analysis = Arc::new(Analysis::new(
            &self.masked,
            self.dialect,
            snapshot.clone(),
            context,
        ));
        Done {
            diagnostics: saveslot_lang::diagnostics(&analysis),
            analysis,
            snapshot,
            key: self.key,
        }
    }
}

/// The provider the editor calls: it reads [`Shared`] and, when the text moved on since the last
/// analysis (typing is faster than the debounce), analyses the current text itself, which takes
/// milliseconds for a script.
struct SqlProvider {
    shared: Rc<RefCell<Shared>>,
}

impl SqlProvider {
    fn analysis_for(&self, text: &str) -> Arc<Analysis> {
        let s = self.shared.borrow();
        let masked = mask_params(text, s.dialect, s.patterns);
        match &s.analysis {
            Some(a) if a.text() == masked => a.clone(),
            _ => Arc::new(Analysis::new(
                &masked,
                s.dialect,
                s.snapshot.clone(),
                FileContext::default(),
            )),
        }
    }
}

fn lsp_range(text: &Rope, r: &Range<usize>) -> lsp::Range {
    lsp::Range::new(
        text.offset_to_position(r.start),
        text.offset_to_position(r.end),
    )
}

fn lsp_kind(k: saveslot_lang::CompletionKind) -> lsp::CompletionItemKind {
    use saveslot_lang::CompletionKind as K;
    match k {
        K::Keyword => lsp::CompletionItemKind::KEYWORD,
        K::Schema => lsp::CompletionItemKind::MODULE,
        K::Table | K::Cte => lsp::CompletionItemKind::CLASS,
        K::View => lsp::CompletionItemKind::INTERFACE,
        K::Column => lsp::CompletionItemKind::FIELD,
        K::Function => lsp::CompletionItemKind::FUNCTION,
        K::Alias => lsp::CompletionItemKind::VARIABLE,
        K::Snippet => lsp::CompletionItemKind::SNIPPET,
    }
}

impl CompletionProvider for SqlProvider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: lsp::CompletionContext,
        _window: &mut Window,
        _cx: &mut gpui_kit::App,
    ) -> Task<Result<lsp::CompletionResponse>> {
        let analysis = self.analysis_for(&text.to_string());
        let items = saveslot_lang::completions(&analysis, offset)
            .into_iter()
            .enumerate()
            .map(|(i, c)| lsp::CompletionItem {
                // The menu shows no icon per kind (kit gap, spike S14): the kind leads the detail.
                detail: Some(match &c.detail {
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

    fn is_completion_trigger(
        &self,
        _offset: usize,
        new_text: &str,
        _cx: &mut gpui_kit::App,
    ) -> bool {
        !new_text.is_empty()
            && new_text
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '"'))
    }
}

impl HoverProvider for SqlProvider {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        _cx: &mut gpui_kit::App,
    ) -> Task<Result<Option<lsp::Hover>>> {
        let analysis = self.analysis_for(&text.to_string());
        let hover = saveslot_lang::hover(&analysis, offset).map(|h| lsp::Hover {
            range: Some(lsp_range(text, &h.range)),
            contents: lsp::HoverContents::Markup(lsp::MarkupContent {
                kind: lsp::MarkupKind::Markdown,
                value: h.text,
            }),
        });
        Task::ready(Ok(hover))
    }
}

fn lsp_severity(s: saveslot_lang::Severity) -> DiagnosticSeverity {
    match s {
        saveslot_lang::Severity::Error => DiagnosticSeverity::Error,
        saveslot_lang::Severity::Warning => DiagnosticSeverity::Warning,
    }
}

impl QueryTab {
    /// Give the editor its completion and hover providers and analyse what it holds.
    pub(super) fn install_language(&mut self, cx: &mut Context<Self>) {
        let provider = Rc::new(SqlProvider {
            shared: self.language.shared.clone(),
        });
        self.editor.update(cx, |e, _| {
            let lsp = e.lsp_mut();
            lsp.completion_provider = Some(provider.clone());
            lsp.hover_provider = Some(provider);
        });
        self.schedule_analysis(cx);
    }

    /// The object model of the tab's database changed (or was first loaded): analyse again.
    pub(super) fn language_model_changed(&mut self, cx: &mut Context<Self>) {
        let key = model_key(&self.current_model(cx));
        if key != self.language.shared.borrow().model_key {
            self.schedule_analysis(cx);
        }
    }

    pub(super) fn current_model(&self, cx: &gpui_kit::App) -> Option<Arc<DatabaseModel>> {
        self.conns
            .read(cx)
            .models
            .get(&self.database)
            .and_then(|m| m.model.clone())
    }

    /// Analyse after the edits settle. Each call supersedes the one before it.
    pub(super) fn schedule_analysis(&mut self, cx: &mut Context<Self>) {
        self.language.version += 1;
        let version = self.language.version;
        self.language.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let Ok(Some(job)) = this.update(cx, |t, cx| t.analysis_job(version, cx)) else {
                return;
            };
            let done = cx
                .background_executor()
                .spawn(async move { job.run() })
                .await;
            this.update(cx, |t, cx| t.analysis_done(version, done, cx))
                .ok();
        }));
    }

    fn analysis_job(&self, version: u64, cx: &gpui_kit::App) -> Option<Job> {
        if version != self.language.version {
            return None;
        }
        let s = self.language.shared.borrow();
        let model = self.current_model(cx);
        let key = model_key(&model);
        Some(Job {
            masked: mask_params(&self.text(cx), s.dialect, s.patterns),
            dialect: s.dialect,
            engine: s.engine,
            model,
            key,
            cached: (key == s.model_key).then(|| s.snapshot.clone()),
            search_path: s.search_path.clone(),
            version,
        })
    }

    fn analysis_done(&mut self, version: u64, done: Done, cx: &mut Context<Self>) {
        if version != self.language.version {
            return;
        }
        {
            let mut s = self.language.shared.borrow_mut();
            s.analysis = Some(done.analysis);
            s.snapshot = done.snapshot;
            s.model_key = done.key;
        }
        let text = self.text(cx);
        let (dialect, patterns) = {
            let s = self.language.shared.borrow();
            (s.dialect, s.patterns)
        };
        // A message inside a parameter is about the filler, not what the user wrote.
        let params = param_ranges(&text, dialect, patterns);
        let diagnostics: Vec<_> = done
            .diagnostics
            .into_iter()
            .filter(|d| {
                !params
                    .iter()
                    .any(|p| p.start < d.range.end && d.range.start < p.end)
            })
            .collect();
        self.editor.update(cx, |e, cx| {
            let rope = e.text().clone();
            if let Some(set) = e.diagnostics_mut() {
                set.reset(&rope);
                for d in diagnostics {
                    let range = rope.offset_to_position(d.range.start)
                        ..rope.offset_to_position(d.range.end);
                    let mut diag = Diagnostic::new(range, d.message);
                    diag.severity = lsp_severity(d.severity);
                    diag.code = Some(d.code.into());
                    diag.source = Some("saveslot".into());
                    set.push(diag);
                }
            }
            cx.notify();
        });
    }

    /// Open the completion menu at the caret.
    pub fn trigger_completion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |e, cx| e.show_completions(window, cx));
    }

    /// The `code-style.toml` in the config folder, or the default style when there is none or it
    /// does not parse (the problem is reported in the messages).
    fn format_style(&mut self, cx: &gpui_kit::App) -> FormatStyle {
        let path = cx
            .global::<AppState>()
            .store
            .config_dir
            .join("code-style.toml");
        match std::fs::read_to_string(&path) {
            Ok(text) => FormatStyle::from_toml(&text).unwrap_or_else(|e| {
                self.log(true, format!("code-style.toml was not used: {e}"));
                FormatStyle::default()
            }),
            Err(_) => FormatStyle::default(),
        }
    }

    /// Format the selection, or the whole script when nothing is selected. One undo step.
    pub fn format_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text(cx);
        let dialect = self.language.shared.borrow().dialect;
        let style = self.format_style(cx);
        let sel = self.editor.read(cx).selected_range();
        let edit = if sel.is_empty() {
            let formatted = saveslot_lang::format_text(&text, dialect, &style);
            (formatted != text).then_some(saveslot_lang::TextEdit {
                range: 0..text.len(),
                text: formatted,
            })
        } else {
            saveslot_lang::format_range(&text, dialect, &style, sel)
        };
        let Some(edit) = edit else {
            return;
        };
        self.editor.update(cx, |e, cx| {
            let rope = e.text().clone();
            let range = lsp::Range::new(
                rope.offset_to_position(edit.range.start),
                rope.offset_to_position(edit.range.end),
            );
            e.apply_lsp_edits(
                &vec![lsp::TextEdit {
                    range,
                    new_text: edit.text,
                }],
                window,
                cx,
            );
        });
    }

    /// The patterns this tab's dialect uses for parameters, from the settings.
    pub(super) fn language_patterns(dialect: SqlDialect, cx: &gpui_kit::App) -> ParamPatterns {
        patterns_for(dialect, &cx.global::<AppState>().settings.user.parameters)
    }

    #[cfg(test)]
    pub fn search_path_for_test(&self) -> Vec<String> {
        self.language.shared.borrow().search_path.clone()
    }

    #[cfg(test)]
    pub fn analysis_for_test(&self) -> Option<Arc<Analysis>> {
        self.language.shared.borrow().analysis.clone()
    }

    #[cfg(test)]
    pub fn completions_for_test(&self, text: &str, offset: usize) -> Vec<String> {
        let p = SqlProvider {
            shared: self.language.shared.clone(),
        };
        let a = p.analysis_for(text);
        saveslot_lang::completions(&a, offset)
            .into_iter()
            .map(|c| c.label)
            .collect()
    }
}
