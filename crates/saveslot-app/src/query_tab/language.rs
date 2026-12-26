//! The SQL language service of a query tab (Phase 11k): analysis of the script after each edit
//! (debounced, on a background thread, stale results dropped), diagnostics in the editor,
//! completion, hover and formatting.
//!
//! The pure logic lives in `saveslot-lang` and is tested there; this module only connects it to
//! the editor kit's providers. Parameters (`:id`, `${var}`) are masked with same-length filler
//! before analysis so the script parses and every offset stays valid.

use crate::i18n::t;
use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::Result;
use gpui_kit::component::input::{
    CodeActionProvider, CompletionProvider, DefinitionProvider,
    DocumentRangeSemanticTokensProvider, EditorState, FoldRange, HoverProvider, Rope,
};
use lsp_types as lsp;
use saveslot_core::VirtualSchema;
use saveslot_lang::{
    Analysis, FileContext, FormatStyle, ModelSnapshot, ParamPatterns, SqlDialect, mask_params,
    param_ranges,
};
use saveslot_model::DatabaseModel;

use super::editing::{Hint, Problem, StructureRow, flatten};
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
    /// What inspections need to know about the connection (ADR-073).
    production: bool,
    server_version: Option<(u32, u32)>,
    /// MySQL and MariaDB: the server's case rule for tables and the current database.
    name_rules: Option<saveslot_core::NameRules>,
    /// MySQL and MariaDB: the session's `sql_mode`.
    sql_mode: Option<String>,
    /// Where `inspections.toml` is read from, on the analysis thread.
    config_dir: std::path::PathBuf,
    /// The inspection findings of the newest analysis, for the code actions.
    findings: Vec<saveslot_lang::Finding>,
    /// The problems reported while reading `inspections.toml`, so they are logged once.
    profile_problems: Vec<String>,
    /// The shipped templates and the user's `templates/*.toml`, read with each analysis.
    templates: Arc<saveslot_lang::TemplateSet>,
}

impl Language {
    /// See [`SqlProvider::template_at`].
    pub(super) fn template_at(
        &self,
        text: &str,
        offset: usize,
    ) -> Option<(Range<usize>, saveslot_lang::Expansion)> {
        SqlProvider {
            shared: self.shared.clone(),
        }
        .template_at(text, offset)
    }
}

pub(super) struct Language {
    shared: Rc<RefCell<Shared>>,
    /// Counts edits; a result for an older count is dropped.
    version: u64,
    task: Option<Task<()>>,
    /// The diagnostics of the newest analysis, for the Problems panel.
    pub(super) problems: Vec<Problem>,
    /// The Structure panel's rows.
    pub(super) structure: Vec<StructureRow>,
    pub(super) caret_row: Option<usize>,
    pub(super) hint: Option<Hint>,
    pub(super) hints_on: bool,
    /// Selections Extend walked through, so Shrink can walk back.
    pub(super) selection_stack: Vec<Range<usize>>,
    /// The placeholders of the last template expanded: where `Tab` goes next, and the span of
    /// the expansion (leaving it forgets them).
    pub(super) tab_stops: Vec<Range<usize>>,
    pub(super) tab_stop_next: usize,
    pub(super) tab_stop_span: Range<usize>,
}

/// What the connected server told the session, for the rules that depend on it.
pub(super) struct ServerFacts {
    pub(super) version: Option<(u32, u32)>,
    pub(super) name_rules: Option<saveslot_core::NameRules>,
    pub(super) sql_mode: Option<String>,
}

impl Language {
    pub(super) fn new(
        engine: saveslot_core::EngineKind,
        dialect: SqlDialect,
        patterns: ParamPatterns,
        production: bool,
        facts: ServerFacts,
        config_dir: std::path::PathBuf,
    ) -> Self {
        let ServerFacts {
            version: server_version,
            name_rules,
            sql_mode,
        } = facts;
        Self {
            shared: Rc::new(RefCell::new(Shared {
                analysis: None,
                snapshot: Arc::new(ModelSnapshot::empty(engine)),
                model_key: 0,
                engine,
                dialect,
                patterns,
                search_path: Vec::new(),
                production,
                server_version,
                name_rules,
                sql_mode,
                config_dir,
                findings: Vec::new(),
                profile_problems: Vec::new(),
                templates: Arc::new(saveslot_lang::TemplateSet::shipped()),
            })),
            version: 0,
            task: None,
            problems: Vec::new(),
            structure: Vec::new(),
            caret_row: None,
            tab_stops: Vec::new(),
            tab_stop_next: 0,
            tab_stop_span: 0..0,
            hint: None,
            hints_on: true,
            selection_stack: Vec::new(),
        }
    }

    pub(super) fn dialect(&self) -> SqlDialect {
        self.shared.borrow().dialect
    }

    /// Parameter info or the column of the value at `cursor`, from the newest analysis when it
    /// matches the text (nothing while a newer edit is still being analysed).
    pub(super) fn hint_at(&self, text: &str, cursor: usize) -> Option<Hint> {
        let s = self.shared.borrow();
        let masked = mask_params(text, s.dialect, s.patterns);
        let a = s.analysis.as_ref().filter(|a| a.text() == masked)?;
        if let Some(h) = saveslot_lang::signature_help(a, cursor) {
            let sig = h.signatures.get(h.active_signature)?;
            return Some(Hint::Signature {
                label: sig.label.clone(),
                active: sig.parameters.get(h.active_parameter).cloned(),
            });
        }
        saveslot_lang::value_hints(a, cursor..cursor)
            .into_iter()
            .rfind(|h| h.offset <= cursor)
            .map(|h| Hint::Column(h.column))
    }
}

impl Language {
    pub(super) fn set_search_path(&mut self, path: Vec<String>) {
        self.shared.borrow_mut().search_path = path;
    }
}

/// Changes when the model or the virtual keys do.
fn model_key(model: &Option<Arc<DatabaseModel>>, virtual_schema: &Arc<VirtualSchema>) -> usize {
    model.as_ref().map_or(0, |m| Arc::as_ptr(m) as usize)
        ^ (Arc::as_ptr(virtual_schema) as usize).rotate_left(1)
}

/// Everything the background thread needs, so it touches no entity.
struct Job {
    masked: String,
    dialect: SqlDialect,
    engine: saveslot_core::EngineKind,
    model: Option<Arc<DatabaseModel>>,
    virtual_schema: Arc<VirtualSchema>,
    key: usize,
    cached: Option<Arc<ModelSnapshot>>,
    search_path: Vec<String>,
    version: u64,
    production: bool,
    server_version: Option<(u32, u32)>,
    name_rules: Option<saveslot_core::NameRules>,
    sql_mode: Option<String>,
    config_dir: std::path::PathBuf,
    /// The open workspace folder, whose settings lie over the user's.
    workspace: Option<std::path::PathBuf>,
}

/// The shipped templates with the user's `templates/*.toml` over them and the workspace's over
/// those, files in name order. A missing folder is the normal case.
fn read_templates(
    config_dir: &std::path::Path,
    workspace: Option<&std::path::Path>,
) -> saveslot_lang::TemplateSet {
    let mut files: Vec<_> = std::fs::read_dir(config_dir.join("templates"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    files.sort();
    let shared = workspace
        .map(|root| saveslot_store::read_workspace_folder(root, "templates", "toml"))
        .unwrap_or_default();
    let texts: Vec<String> = files
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .chain(shared.into_iter().map(|(_, text)| text))
        .collect();
    let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
    saveslot_lang::TemplateSet::from_layers(&refs)
}

struct Done {
    analysis: Arc<Analysis>,
    snapshot: Arc<ModelSnapshot>,
    key: usize,
    diagnostics: Vec<saveslot_lang::Diagnostic>,
    findings: Vec<saveslot_lang::Finding>,
    /// What was wrong with `inspections.toml`, if anything.
    profile_problems: Vec<String>,
    templates: Arc<saveslot_lang::TemplateSet>,
    outline: Vec<saveslot_lang::OutlineItem>,
    folds: Vec<Range<usize>>,
}

impl Job {
    fn run(self) -> Done {
        let snapshot = self.cached.unwrap_or_else(|| {
            Arc::new(match self.model {
                Some(m) => ModelSnapshot::new(self.engine, m)
                    .with_virtual_keys(&self.virtual_schema.foreign_keys),
                None => ModelSnapshot::empty(self.engine),
            })
        });
        let context = FileContext {
            search_path: self.search_path,
            version: self.version,
            production: self.production,
            server_version: self.server_version,
            name_rules: self.name_rules,
            sql_mode: self.sql_mode,
            ..FileContext::default()
        };
        // Read here, off the main thread: a missing file is the normal case.
        let mut profile = saveslot_lang::InspectionProfile::default();
        let mut profile_problems = Vec::new();
        let own = std::fs::read_to_string(self.config_dir.join("inspections.toml")).ok();
        let shared = self
            .workspace
            .as_deref()
            .and_then(|root| saveslot_store::read_workspace_file(root, "inspections.toml"));
        for (text, from) in [(own, ""), (shared, "workspace ")] {
            let Some(text) = text else { continue };
            let (layer, problems) = saveslot_lang::InspectionProfile::read(&text);
            saveslot_lang::Layer::overlay(&mut profile, layer);
            profile_problems.extend(problems.into_iter().map(|p| format!("{from}{p}")));
        }
        let templates = Arc::new(read_templates(&self.config_dir, self.workspace.as_deref()));
        let analysis = Arc::new(Analysis::new(
            &self.masked,
            self.dialect,
            snapshot.clone(),
            context,
        ));
        let findings = saveslot_lang::inspect(&analysis, &profile);
        let mut diagnostics = saveslot_lang::diagnostics(&analysis);
        diagnostics.extend(findings.iter().map(saveslot_lang::Finding::to_diagnostic));
        diagnostics.sort_by_key(|d| (d.range.start, d.range.end));
        Done {
            outline: saveslot_lang::outline(&self.masked, self.dialect),
            folds: {
                let mut folds = saveslot_lang::fold_ranges(&self.masked, self.dialect);
                folds.extend(saveslot_lang::plpgsql_folds(&analysis));
                folds.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
                folds.dedup();
                folds
            },
            diagnostics,
            findings,
            profile_problems,
            templates,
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

/// Quick fixes and code actions (Phase 15d): `Alt+Enter` or the code-action key opens the list.
struct FixProvider {
    shared: Rc<RefCell<Shared>>,
    tab: gpui_kit::WeakEntity<QueryTab>,
    /// What the last request offered; a performed action is looked up here by the index in its `data`.
    offered: RefCell<Vec<saveslot_lang::CodeAction>>,
}

impl FixProvider {
    fn offer(
        &self,
        text: &Rope,
        range: Range<usize>,
        cx: &gpui_kit::App,
    ) -> Vec<saveslot_lang::CodeAction> {
        // A transaction already open, or an engine without transactions, makes the wrap meaningless.
        let tx_blocks_wrap = self
            .tab
            .read_with(cx, |t, cx| {
                t.tx_open()
                    || !t
                        .conns
                        .read(cx)
                        .session
                        .info()
                        .capabilities
                        .contains(saveslot_core::Capabilities::TRANSACTIONS)
            })
            .unwrap_or(true);
        // The dialog for a new table or column changes a database, so it needs a server.
        let runs = self
            .tab
            .read_with(cx, |t, cx| t.conns.read(cx).runs_statements())
            .unwrap_or(false);
        let s = self.shared.borrow();
        let masked = mask_params(&text.to_string(), s.dialect, s.patterns);
        // The findings belong to the newest analysis; a stale one would put edits in the wrong place.
        let Some(a) = s.analysis.as_ref().filter(|a| a.text() == masked) else {
            return Vec::new();
        };
        let mut actions = saveslot_lang::code_actions(a, &s.findings, range);
        actions.retain(|c| {
            use saveslot_lang::{ActionKind, Request};
            let creates = matches!(
                c.request,
                Some(Request::CreateTable { .. } | Request::CreateColumn { .. })
            );
            (c.kind != ActionKind::WrapInTransaction || !tx_blocks_wrap) && (runs || !creates)
        });
        actions
    }
}

impl CodeActionProvider for FixProvider {
    fn id(&self) -> gpui_kit::SharedString {
        "saveslot-fixes".into()
    }

    fn code_actions(
        &self,
        state: gpui_kit::Entity<EditorState>,
        range: Range<usize>,
        _window: &mut Window,
        cx: &mut gpui_kit::App,
    ) -> Task<Result<Vec<lsp::CodeAction>>> {
        let text = state.read(cx).text().clone();
        let actions = self.offer(&text, range, cx);
        let items = actions
            .iter()
            .enumerate()
            .map(|(i, c)| lsp::CodeAction {
                title: c.title.clone(),
                kind: Some(match c.kind {
                    saveslot_lang::ActionKind::QuickFix => lsp::CodeActionKind::QUICKFIX,
                    _ => lsp::CodeActionKind::REFACTOR,
                }),
                data: Some(i.into()),
                ..Default::default()
            })
            .collect();
        *self.offered.borrow_mut() = actions;
        Task::ready(Ok(items))
    }

    fn perform_code_action(
        &self,
        state: gpui_kit::Entity<EditorState>,
        action: lsp::CodeAction,
        _push_to_history: bool,
        window: &mut Window,
        cx: &mut gpui_kit::App,
    ) -> Task<Result<()>> {
        let chosen = action
            .data
            .as_ref()
            .and_then(|d| d.as_u64())
            .and_then(|i| self.offered.borrow().get(i as usize).cloned());
        let Some(chosen) = chosen else {
            return Task::ready(Ok(()));
        };
        if let Some(why) = chosen.refusal {
            let _ = self.tab.update(cx, |t, cx| {
                t.log(true, why);
                t.show_panel(super::editing::Panel::Output, cx);
            });
            return Task::ready(Ok(()));
        }
        if let Some(saveslot_lang::Request::FindUsages(target)) = &chosen.request {
            let target = target.clone();
            let _ = self.tab.update(cx, |t, cx| t.find_usages(&target, cx));
            return Task::ready(Ok(()));
        }
        if let Some(saveslot_lang::Request::Rename(target)) = &chosen.request {
            let target = target.clone();
            let tab = self.tab.clone();
            if let Some(tab) = tab.upgrade() {
                crate::rename_dialog::open(tab, target, window, cx);
            }
            return Task::ready(Ok(()));
        }
        if let Some(request) = chosen.request {
            let target = self.tab.read_with(cx, |t, cx| {
                let conns = t.conns.read(cx);
                let default_schema =
                    saveslot_core::dialect_for(conns.session.info().engine).default_schema();
                let database = t.database.clone();
                match request {
                    saveslot_lang::Request::CreateTable { schema, .. } => {
                        crate::table_dialog::TableTarget {
                            database,
                            schema: schema.unwrap_or_else(|| default_schema.to_owned()),
                            table: None,
                        }
                    }
                    saveslot_lang::Request::CreateColumn { schema, table, .. } => {
                        crate::table_dialog::TableTarget {
                            database,
                            schema,
                            table: Some(table),
                        }
                    }
                    // Handled above: a rename asks for a name, not for a table.
                    saveslot_lang::Request::Rename(_) | saveslot_lang::Request::FindUsages(_) => {
                        crate::table_dialog::TableTarget {
                            database,
                            schema: default_schema.to_owned(),
                            table: None,
                        }
                    }
                }
            });
            if let Ok(target) = target {
                let _ = self
                    .tab
                    .update(cx, |_, cx| cx.emit(QueryEvent::OpenTableDialog(target)));
            }
            return Task::ready(Ok(()));
        }
        if chosen.kind == saveslot_lang::ActionKind::Refactor {
            let label = t!("history-before-action", action = chosen.title.clone());
            let _ = self
                .tab
                .update(cx, |t, cx| t.snapshot_before_refactoring(&label, cx));
        }
        // Later edits first, so the positions of the earlier ones stay valid; all of them are
        // applied in this one call.
        let mut edits = chosen.edits;
        edits.sort_by_key(|e| std::cmp::Reverse(e.range.start));
        let select = chosen.select;
        state.update(cx, |s, cx| {
            let text = s.text().clone();
            let lsp_edits: Vec<lsp::TextEdit> = edits
                .iter()
                .map(|e| lsp::TextEdit::new(lsp_range(&text, &e.range), e.text.clone()))
                .collect();
            s.apply_lsp_edits(&lsp_edits, window, cx);
            if let Some(r) = select {
                s.set_selected_range(r, cx);
            }
        });
        Task::ready(Ok(()))
    }
}

impl SqlProvider {
    /// The template whose abbreviation is exactly the word before `offset`, in the place it
    /// belongs, expanded for the caret: the word's range and what replaces it.
    pub(super) fn template_at(
        &self,
        text: &str,
        offset: usize,
    ) -> Option<(Range<usize>, saveslot_lang::Expansion)> {
        let analysis = self.analysis_for(text);
        let (ctx, word) = saveslot_lang::context_at(&analysis, offset);
        let typed = text.get(word.clone())?.to_ascii_lowercase();
        if typed.is_empty() {
            return None;
        }
        let templates = self.shared.borrow().templates.clone();
        let t = templates
            .iter()
            .find(|t| t.contexts.contains(&ctx) && t.abbreviation.eq_ignore_ascii_case(&typed))?;
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        Some((
            word,
            saveslot_lang::expand_template(t, &analysis, offset, &today),
        ))
    }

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

pub(crate) fn lsp_range(text: &Rope, r: &Range<usize>) -> lsp::Range {
    lsp::Range::new(
        text.offset_to_position(r.start),
        text.offset_to_position(r.end),
    )
}

pub(crate) fn lsp_kind(k: saveslot_lang::CompletionKind) -> lsp::CompletionItemKind {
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
        K::Value => lsp::CompletionItemKind::ENUM_MEMBER,
        K::Operator => lsp::CompletionItemKind::OPERATOR,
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
        let templates = self.shared.borrow().templates.clone();
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let mut found = saveslot_lang::completions(&analysis, offset);
        // Templates and postfix items lead the list: they were typed deliberately.
        let mut leading =
            saveslot_lang::template_completions(&analysis, offset, &templates, &today);
        leading.extend(saveslot_lang::postfix_completions(&analysis, offset));
        leading.append(&mut found);
        let items = leading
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

/// The theme's name for each [`saveslot_lang::SemanticKind`], in the order of `TOKEN_LEGEND`.
/// `unresolved` has none: the diagnostic underline says it, and the syntax colour shows through.
pub(crate) const THEME_NAMES: [&str; 13] = [
    "type",
    "enum",
    "property",
    "variable",
    "constructor",
    "function",
    "variable.special",
    "keyword",
    "hint",
    "type",
    "property",
    "string",
    "number",
];

impl DocumentRangeSemanticTokensProvider for SqlProvider {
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
        _cx: &mut gpui_kit::App,
    ) -> Task<Result<lsp::SemanticTokens>> {
        Task::ready(Ok(lsp::SemanticTokens {
            result_id: None,
            data: self.token_data(text),
        }))
    }
}

impl SqlProvider {
    fn token_data(&self, text: &Rope) -> Vec<lsp::SemanticToken> {
        let analysis = self.analysis_for(&text.to_string());
        encode_semantic_tokens(text, saveslot_lang::semantic_tokens(&analysis))
    }
}

/// The analysis' tokens in the protocol's delta encoding. Names and keywords are one line; the kit
/// decodes single-line tokens only, and the ones the analysis could not decide are left out so
/// the syntax colours show through.
pub(crate) fn encode_semantic_tokens(
    text: &Rope,
    tokens: Vec<saveslot_lang::SemanticToken>,
) -> Vec<lsp::SemanticToken> {
    let mut data = Vec::new();
    let (mut prev_line, mut prev_start) = (0, 0);
    for t in tokens {
        if t.kind == saveslot_lang::SemanticKind::Unresolved {
            continue;
        }
        let start = text.offset_to_position(t.range.start);
        let end = text.offset_to_position(t.range.end);
        if start.line != end.line || end.character <= start.character {
            continue;
        }
        data.push(lsp::SemanticToken {
            delta_line: start.line - prev_line,
            delta_start: if start.line == prev_line {
                start.character - prev_start
            } else {
                start.character
            },
            length: end.character - start.character,
            token_type: t.kind as u32,
            token_modifiers_bitset: t.modifiers,
        });
        (prev_line, prev_start) = (start.line, start.character);
    }
    data
}

/// Scheme of the locations that name a model object: the host opens it in the explorer
/// (`ShowDocumentHandler`), the offset in the path says which name was meant.
const DECLARATION_URI: &str = "saveslot://declaration/";

impl DefinitionProvider for SqlProvider {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        _cx: &mut gpui_kit::App,
    ) -> Task<Result<Vec<lsp::LocationLink>>> {
        let analysis = self.analysis_for(&text.to_string());
        let Some(nav) = saveslot_lang::declaration(&analysis, offset) else {
            return Task::ready(Ok(Vec::new()));
        };
        let (uri, range) = match &nav.target {
            saveslot_lang::Declaration::InFile(r) => {
                ("file:///saveslot/script.sql".to_owned(), lsp_range(text, r))
            }
            _ => (format!("{DECLARATION_URI}{offset}"), lsp::Range::default()),
        };
        let Ok(target_uri) = uri.parse::<lsp::Uri>() else {
            return Task::ready(Ok(Vec::new()));
        };
        Task::ready(Ok(vec![lsp::LocationLink {
            origin_selection_range: Some(lsp_range(text, &nav.from)),
            target_uri,
            target_range: range,
            target_selection_range: range,
        }]))
    }
}

fn lsp_severity(s: saveslot_lang::Severity) -> DiagnosticSeverity {
    match s {
        saveslot_lang::Severity::Error => DiagnosticSeverity::Error,
        saveslot_lang::Severity::Warning => DiagnosticSeverity::Warning,
        saveslot_lang::Severity::WeakWarning => DiagnosticSeverity::Hint,
    }
}

impl QueryTab {
    /// Give the editor its completion and hover providers and analyse what it holds.
    pub(super) fn install_language(&mut self, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        let provider = Rc::new(SqlProvider {
            shared: self.language.shared.clone(),
        });
        let fixes: Rc<dyn CodeActionProvider> = Rc::new(FixProvider {
            shared: self.language.shared.clone(),
            tab: weak.clone(),
            offered: RefCell::new(Vec::new()),
        });
        self.editor.update(cx, |e, _| {
            let lsp = e.lsp_mut();
            lsp.completion_provider = Some(provider.clone());
            lsp.hover_provider = Some(provider.clone());
            lsp.semantic_tokens_provider = Some(provider.clone());
            lsp.definition_provider = Some(provider);
            lsp.code_action_providers.push(fixes.clone());
            let weak = weak.clone();
            lsp.show_document = Some(Rc::new(move |params, window, cx| {
                let Some(offset) = params
                    .uri
                    .as_str()
                    .strip_prefix(DECLARATION_URI)
                    .and_then(|o| o.parse().ok())
                else {
                    return false;
                };
                weak.update(cx, |tab, cx| tab.open_declaration(offset, window, cx))
                    .is_ok()
            }));
        });
        self.schedule_analysis(cx);
    }

    /// The object model of the tab's database changed (or was first loaded): analyse again.
    pub(super) fn language_model_changed(&mut self, cx: &mut Context<Self>) {
        let key = model_key(&self.current_model(cx), &self.conns.read(cx).virtual_schema);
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
        let virtual_schema = self.conns.read(cx).virtual_schema.clone();
        let key = model_key(&model, &virtual_schema);
        Some(Job {
            masked: mask_params(&self.text(cx), s.dialect, s.patterns),
            dialect: s.dialect,
            engine: s.engine,
            model,
            virtual_schema,
            key,
            cached: (key == s.model_key).then(|| s.snapshot.clone()),
            search_path: s.search_path.clone(),
            version,
            production: s.production,
            server_version: s.server_version,
            name_rules: s.name_rules.clone(),
            sql_mode: s.sql_mode.clone(),
            config_dir: s.config_dir.clone(),
            workspace: crate::workspace_state::current(cx).map(|w| w.read(cx).open.root.clone()),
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
            s.findings = done.findings;
            s.templates = done.templates;
        }
        if done.profile_problems != self.language.shared.borrow().profile_problems {
            for p in &done.profile_problems {
                self.log(true, format!("inspections.toml: {p}"));
            }
            self.language.shared.borrow_mut().profile_problems = done.profile_problems;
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
        self.language.problems = diagnostics
            .iter()
            .map(|d| {
                let (line, column) = saveslot_core::sql::byte_to_line_col(&text, d.range.start);
                Problem {
                    range: d.range.clone(),
                    line: line + 1,
                    column: column + 1,
                    severity: d.severity,
                    code: d.code,
                    message: d.message.clone(),
                }
            })
            .collect();
        self.language.structure.clear();
        flatten(&done.outline, 0, &mut self.language.structure);
        let mut folds: Vec<FoldRange> = Vec::new();
        for r in &done.folds {
            let first = saveslot_core::sql::byte_to_line_col(&text, r.start).0;
            let last = saveslot_core::sql::byte_to_line_col(&text, r.end).0;
            // One candidate per start line: the widest wins, and the kit wants them sorted.
            match folds.iter_mut().find(|f| f.start_line == first) {
                Some(f) if f.end_line < last => *f = FoldRange::new(first, last),
                Some(_) => {}
                None if first < last => folds.push(FoldRange::new(first, last)),
                None => {}
            }
        }
        folds.sort_by_key(|f| f.start_line);
        self.editor.update(cx, |e, cx| {
            e.apply_highlighter_fold_candidates(folds, cx);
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
        self.update_caret_state(cx);
    }

    /// Open what the name at `offset` refers to: select an alias or CTE in the script, or ask the
    /// main window to open a table or view of the model.
    pub(super) fn open_declaration(
        &mut self,
        offset: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let provider = SqlProvider {
            shared: self.language.shared.clone(),
        };
        let analysis = provider.analysis_for(&self.text(cx));
        let Some(nav) = saveslot_lang::declaration(&analysis, offset) else {
            return;
        };
        match nav.target {
            saveslot_lang::Declaration::InFile(range) => self.reveal_range(range, window, cx),
            saveslot_lang::Declaration::Object(id)
            | saveslot_lang::Declaration::Column { object: id, .. } => {
                let snapshot = self.language.shared.borrow().snapshot.clone();
                if let Some((schema, object)) = snapshot.index().locate(snapshot.database(), &id) {
                    cx.emit(QueryEvent::OpenObject(crate::sidebar::ObjectRef {
                        database: self.database.clone(),
                        schema: schema.to_owned(),
                        name: object.meta.name.clone(),
                        kind: object.meta.kind,
                        id,
                    }));
                }
            }
        }
    }

    /// Open the completion menu at the caret.
    /// Renames what is at `offset` in the current analysis (Phase 15g). The error is the reason
    /// the dialog shows; nothing changes unless it is `Ok`.
    pub fn rename_at(
        &mut self,
        offset: usize,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> std::result::Result<(), String> {
        let analysis = {
            let s = self.language.shared.borrow();
            let masked = mask_params(&self.text(cx), s.dialect, s.patterns);
            s.analysis.clone().filter(|a| a.text() == masked)
        };
        let Some(analysis) = analysis else {
            return Err("The script is still being analysed. Try again in a moment.".into());
        };
        let edits = saveslot_lang::rename(&analysis, offset, name).map_err(|r| r.0)?;
        let label = t!("usages-before-rename", name = name.to_owned());
        self.snapshot_before_refactoring(&label, cx);
        self.apply_edits(edits, window, cx);
        Ok(())
    }

    /// Lists the usages of `target` in this script in the Output panel (Phase 15h). Other
    /// consoles, drafts and folders are not searched yet.
    pub(super) fn find_usages(
        &mut self,
        target: &saveslot_lang::UsageTarget,
        cx: &mut Context<Self>,
    ) {
        let analysis = {
            let s = self.language.shared.borrow();
            let masked = mask_params(&self.text(cx), s.dialect, s.patterns);
            s.analysis.clone().filter(|a| a.text() == masked)
        };
        let Some(analysis) = analysis else {
            self.log(
                true,
                "The script is still being analysed. Try again in a moment.",
            );
            return;
        };
        let found = saveslot_lang::usages(&analysis, target);
        let text = analysis.text().to_owned();
        let line_of = |at: usize| {
            let before = &text[..at.min(text.len())];
            (
                before.matches('\n').count() + 1,
                before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1,
            )
        };
        if found.is_empty() {
            self.log(false, "No usages in this script.");
        }
        for u in found {
            let (line, col) = line_of(u.range.start);
            let kind = match (u.possible, u.access) {
                (true, _) => "possible",
                (false, saveslot_lang::Access::Write) => "write",
                (false, saveslot_lang::Access::Read) => "read",
            };
            let source_line = text.lines().nth(line - 1).unwrap_or("").trim();
            self.log(false, format!("{line}:{col} [{kind}] {source_line}"));
        }
        self.show_panel(super::editing::Panel::Output, cx);
    }

    /// Applies text edits to the editor together, later ones first so the positions stay valid.
    pub(super) fn apply_edits(
        &mut self,
        mut edits: Vec<saveslot_lang::TextEdit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        edits.sort_by_key(|e| std::cmp::Reverse(e.range.start));
        self.editor.update(cx, |s, cx| {
            let text = s.text().clone();
            let lsp_edits: Vec<lsp::TextEdit> = edits
                .iter()
                .map(|e| lsp::TextEdit::new(lsp_range(&text, &e.range), e.text.clone()))
                .collect();
            s.apply_lsp_edits(&lsp_edits, window, cx);
        });
    }

    /// `Alt+Enter`: the kit's code-action menu, which asks [`FixProvider`] for the entries.
    pub fn show_code_actions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_kit::Action as _;
        let focus = self.editor.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        window.dispatch_action(
            gpui_kit::component::input::ToggleCodeActions.boxed_clone(),
            cx,
        );
    }

    pub fn trigger_completion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |e, cx| e.show_completions(window, cx));
    }

    /// `code-style.toml` from the config folder with the workspace's over it, or the default
    /// style when there is none. A file that does not parse is left out and reported.
    fn format_style(&mut self, cx: &gpui_kit::App) -> FormatStyle {
        let path = cx
            .global::<AppState>()
            .store
            .config_dir
            .join("code-style.toml");
        let own = std::fs::read_to_string(&path).ok();
        let shared =
            crate::workspace_state::current(cx).and_then(|w| w.read(cx).layer("code-style.toml"));
        let texts: Vec<&str> = [&own, &shared]
            .into_iter()
            .flatten()
            .map(|t| t.as_str())
            .collect();
        if texts.is_empty() {
            return FormatStyle::default();
        }
        let (layer, problems): (saveslot_lang::StyleLayer, _) = saveslot_lang::load_layers(&texts);
        for p in problems {
            self.log(true, p);
        }
        layer.style()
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

    /// The newest analysis was made for the newest edit.
    #[cfg(test)]
    pub fn analysis_is_current_for_test(&self) -> bool {
        self.language
            .shared
            .borrow()
            .analysis
            .as_ref()
            .is_some_and(|a| a.version() == self.language.version)
    }

    #[cfg(test)]
    pub fn analysis_for_test(&self) -> Option<Arc<Analysis>> {
        self.language.shared.borrow().analysis.clone()
    }

    /// The semantic tokens of `text` as (word, theme name) pairs.
    #[cfg(test)]
    pub fn semantic_tokens_for_test(&self, text: &str) -> Vec<(String, String)> {
        let p = SqlProvider {
            shared: self.language.shared.clone(),
        };
        let rope = Rope::from(text);
        let (mut line, mut start) = (0u32, 0u32);
        p.token_data(&rope)
            .into_iter()
            .map(|t| {
                if t.delta_line > 0 {
                    line += t.delta_line;
                    start = t.delta_start;
                } else {
                    start += t.delta_start;
                }
                let from = rope.position_to_offset(&lsp::Position::new(line, start));
                let to = rope.position_to_offset(&lsp::Position::new(line, start + t.length));
                (
                    text[from..to].to_owned(),
                    THEME_NAMES[t.token_type as usize].to_owned(),
                )
            })
            .collect()
    }

    #[cfg(test)]
    pub fn analyse_for_test(&mut self, cx: &mut Context<Self>) {
        self.language_model_changed(cx);
    }

    /// The titles of the code actions offered at `offset`.
    #[cfg(test)]
    pub fn code_actions_for_test(
        tab: &gpui_kit::Entity<Self>,
        offset: usize,
        cx: &gpui_kit::App,
    ) -> Vec<String> {
        let t = tab.read(cx);
        let fixes = FixProvider {
            shared: t.language.shared.clone(),
            tab: tab.downgrade(),
            offered: RefCell::default(),
        };
        let text = t.editor.read(cx).text().clone();
        let offered = fixes.offer(&text, offset..offset, cx);
        offered.into_iter().map(|a| a.title).collect()
    }

    #[cfg(test)]
    pub fn completions_for_test(&self, text: &str, offset: usize) -> Vec<String> {
        let p = SqlProvider {
            shared: self.language.shared.clone(),
        };
        let a = p.analysis_for(text);
        let templates = p.shared.borrow().templates.clone();
        let mut all = saveslot_lang::template_completions(&a, offset, &templates, "2026-12-14");
        all.extend(saveslot_lang::postfix_completions(&a, offset));
        all.extend(saveslot_lang::completions(&a, offset));
        all.into_iter().map(|c| c.label).collect()
    }
}
