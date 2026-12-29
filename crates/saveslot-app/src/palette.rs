//! Go to Object, Find Action, Search Everywhere and search in sources (NAV-1…NAV-5): one palette
//! with tabs. Matching is `saveslot_model::SearchIndex` for objects and sources and the same fuzzy
//! matcher for actions and settings; the palette only collects input and shows results.

use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use saveslot_core::external_tool::ExternalTool;
use saveslot_lang::SymbolKind;
use saveslot_model::{Boosts, ObjectId, SearchIndex, fuzzy_match};
use saveslot_store::LoadedTools;

use crate::actions::*;
use crate::i18n::t;
use crate::keymap::{ActionEntry, CTX_PALETTE, ONLY_WITHOUT_SERVER, action_entries, needs_server};
use crate::profile_connections::ProfileConnections;
use crate::run_configs::Listed;
use crate::settings_view::{SETTINGS, Setting};
use crate::sidebar::ObjectRef;
use crate::ui;
use crate::workspace_state::Index;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteTab {
    All,
    Objects,
    Files,
    Symbols,
    Actions,
    Settings,
    Sources,
    /// Run configurations alone, opened by its own command: not one of [`ALL`](Self::ALL).
    Configurations,
    /// External tools alone, in the same way.
    Tools,
}

impl PaletteTab {
    pub const ALL: [PaletteTab; 7] = [
        PaletteTab::All,
        PaletteTab::Objects,
        PaletteTab::Files,
        PaletteTab::Symbols,
        PaletteTab::Actions,
        PaletteTab::Settings,
        PaletteTab::Sources,
    ];

    fn label(self) -> &'static str {
        match self {
            PaletteTab::All => "All",
            PaletteTab::Objects => "Objects",
            PaletteTab::Files => "Files",
            PaletteTab::Symbols => "Symbols",
            PaletteTab::Actions => "Actions",
            PaletteTab::Settings => "Settings",
            PaletteTab::Sources => "Sources",
            PaletteTab::Configurations => "Configurations",
            PaletteTab::Tools => "External tools",
        }
    }

    fn icon(self) -> IconName {
        match self {
            PaletteTab::All => IconName::Search,
            PaletteTab::Objects => IconName::Table,
            PaletteTab::Files => IconName::FileCode,
            PaletteTab::Symbols => IconName::Braces,
            PaletteTab::Actions => IconName::Zap,
            PaletteTab::Settings => IconName::Settings,
            PaletteTab::Sources => IconName::ScrollText,
            PaletteTab::Configurations => IconName::Play,
            PaletteTab::Tools => IconName::Wrench,
        }
    }

    fn placeholder(self) -> String {
        match self {
            PaletteTab::All => "Search objects, actions and settings",
            PaletteTab::Objects => "Go to object (kind:view, schema.name, ord_it)",
            PaletteTab::Files => "Go to file",
            PaletteTab::Symbols => "Go to symbol in the workspace's files",
            PaletteTab::Actions => "Find action",
            PaletteTab::Settings => "Find setting",
            PaletteTab::Sources => "Search in view, routine and trigger sources",
            PaletteTab::Configurations => return t!("run-config-choose"),
            PaletteTab::Tools => return t!("tools-choose"),
        }
        .to_owned()
    }
}

/// What choosing a result does.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Object(ObjectRef),
    Action(&'static str),
    /// The label of a setting; the settings dialog opens with it in the search box.
    Setting(&'static str),
    Source {
        object: ObjectRef,
        line: usize,
    },
    /// A file of the workspace.
    File(PathBuf),
    /// A place in a file: a byte offset in its text.
    Symbol {
        path: PathBuf,
        offset: usize,
    },
    RunConfiguration(Box<Listed>),
    ExternalTool(Box<ExternalTool>),
}

/// What runs a script or a program when it is chosen.
pub struct ToRun {
    pub configurations: Vec<Listed>,
    pub tools: LoadedTools,
}

pub enum PaletteEvent {
    Choose(Target),
}

impl EventEmitter<PaletteEvent> for SearchPalette {}

/// A setting entry with its match score and highlighted ranges.
type ScoredSetting = (i32, &'static Setting, Vec<Range<usize>>);

#[derive(Debug, Clone)]
struct ResultRow {
    title: String,
    detail: String,
    tag: &'static str,
    highlight: Vec<Range<usize>>,
    target: Target,
}

/// The workspace's folder and its files, once read.
fn indexed(cx: &App) -> Option<(PathBuf, Arc<Index>)> {
    let workspace = crate::workspace_state::current(cx)?;
    let workspace = workspace.read(cx);
    Some((workspace.open.root.clone(), workspace.index()?.clone()))
}

/// The `limit` best matches: highest score, then the shortest text.
fn best<T>(mut found: Vec<(i32, &str, T)>, limit: usize) -> Vec<(i32, &str, T)> {
    found.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.len().cmp(&b.1.len()))
            .then_with(|| a.1.cmp(b.1))
    });
    found.truncate(limit);
    found
}

/// The palette's own keys do nothing once it is closed.
fn offered(a: &ActionEntry) -> bool {
    !a.action.starts_with("Palette")
}

pub struct SearchPalette {
    input: Entity<InputState>,
    tab: PaletteTab,
    index: SearchIndex,
    actions: Vec<ActionEntry>,
    favorites: HashSet<ObjectId>,
    recent: Vec<ObjectId>,
    to_run: ToRun,
    /// Something was chosen: a second press or click is not a second run.
    chosen: bool,
    results: Vec<ResultRow>,
    selected: usize,
    /// Objects without source text in the index, shown beside source results.
    note: Option<String>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl SearchPalette {
    pub fn new(
        conns: &Entity<ProfileConnections>,
        tab: PaletteTab,
        favorites: HashSet<ObjectId>,
        recent: Vec<ObjectId>,
        to_run: ToRun,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (index, runs) = {
            let c = conns.read(cx);
            let models = c.models.values().filter_map(|m| m.model.as_deref());
            (SearchIndex::build(models), c.runs_statements())
        };
        let actions: Vec<ActionEntry> = action_entries(crate::keymap::table(cx))
            .into_iter()
            .filter(offered)
            .filter(|a| {
                if runs {
                    !ONLY_WITHOUT_SERVER.contains(&a.action)
                } else {
                    !needs_server(a.action)
                }
            })
            .collect();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tab.placeholder()));
        let s1 = cx.subscribe(&input, |this: &mut Self, _, ev: &InputEvent, cx| match ev {
            InputEvent::Change => this.refresh(cx),
            InputEvent::PressEnter { .. } => this.choose(cx),
            _ => {}
        });
        let mut this = Self {
            input,
            tab,
            index,
            actions,
            favorites,
            recent,
            to_run,
            chosen: false,
            results: Vec::new(),
            selected: 0,
            note: None,
            focus: cx.focus_handle(),
            _subs: vec![s1],
        };
        if let Some(workspace) = crate::workspace_state::current(cx) {
            // The first read may finish, or files change, while the palette is open.
            this._subs
                .push(cx.observe(&workspace, |this: &mut Self, _, cx| this.refresh(cx)));
        }
        this.refresh(cx);
        this
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        let h = self.input.read(cx).focus_handle(cx);
        window.focus(&h, cx);
    }

    #[cfg(test)]
    pub fn set_query_for_test(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let t = text.to_owned();
        self.input.update(cx, |s, cx| s.set_value(t, window, cx));
        self.refresh(cx);
    }

    fn set_tab(&mut self, tab: PaletteTab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        self.input
            .update(cx, |s, cx| s.set_placeholder(tab.placeholder(), window, cx));
        self.refresh(cx);
    }

    fn query(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    fn object_rows(&self, q: &str, limit: usize) -> Vec<ResultRow> {
        let boosts = Boosts {
            favorites: Some(&self.favorites),
            recent: &self.recent,
        };
        self.index
            .search(q, boosts, limit)
            .into_iter()
            .map(|h| {
                let e = &self.index.entries()[h.entry];
                ResultRow {
                    title: e.name.clone(),
                    detail: format!("{} · {}", e.kind.label(), e.qualified()),
                    tag: "Object",
                    highlight: h.highlight,
                    target: Target::Object(ObjectRef {
                        database: e.database.clone(),
                        schema: e.schema.clone(),
                        name: e.name.clone(),
                        kind: e.kind,
                        id: e.id.clone(),
                    }),
                }
            })
            .collect()
    }

    /// All with their scores in common: choosing a configuration runs a whole script, and a tool a
    /// program, so one comes before the actions only when it fits clearly better than all of them.
    fn runs_and_actions(&self, q: &str, runs: usize, actions: usize) -> Vec<ResultRow> {
        let actions = self.action_rows(q, actions);
        // One kind of match is at least this far from the next; less is only a longer title.
        let clearly = actions.first().map(|(best, _)| best + 100);
        let (mut rows, rest): (Vec<_>, Vec<_>) = self
            .rows_to_run(q, runs, self.configurations().chain(self.tools()))
            .into_iter()
            .partition(|(score, _)| clearly.is_none_or(|clearly| *score > clearly));
        rows.extend(actions);
        rows.extend(rest);
        rows.into_iter().map(|(_, row)| row).collect()
    }

    fn configurations(&self) -> impl Iterator<Item = ResultRow> {
        self.to_run.configurations.iter().map(|l| ResultRow {
            title: t!("run-config-run-named", name = l.config.name.clone()),
            detail: l.detail(),
            tag: "Run",
            highlight: Vec::new(),
            target: Target::RunConfiguration(Box::new(l.clone())),
        })
    }

    fn tools(&self) -> impl Iterator<Item = ResultRow> {
        self.to_run.tools.tools.iter().map(|tool| ResultRow {
            title: tool.name.clone(),
            detail: t!("tools-one"),
            tag: "Tool",
            highlight: Vec::new(),
            target: Target::ExternalTool(Box::new(tool.clone())),
        })
    }

    /// The rows that fit `q`, the best first, with their scores.
    fn rows_to_run(
        &self,
        q: &str,
        limit: usize,
        all: impl Iterator<Item = ResultRow>,
    ) -> Vec<(i32, ResultRow)> {
        let mut found: Vec<(i32, ResultRow)> = all
            .filter_map(|mut row| {
                if q.trim().is_empty() {
                    return Some((0, row));
                }
                let (score, highlight) = fuzzy_match(&row.title, q)?;
                row.highlight = highlight;
                Some((score, row))
            })
            .collect();
        found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        found.truncate(limit);
        found
    }

    fn action_rows(&self, q: &str, limit: usize) -> Vec<(i32, ResultRow)> {
        let mut scored: Vec<(i32, &ActionEntry, Vec<Range<usize>>)> = self
            .actions
            .iter()
            .filter_map(|a| fuzzy_match(&a.title, q).map(|(s, h)| (s, a, h)))
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));
        scored
            .into_iter()
            .take(limit)
            .map(|(score, a, h)| {
                let row = ResultRow {
                    title: a.title.clone(),
                    detail: if a.keys.is_empty() {
                        a.where_.clone()
                    } else {
                        a.keys.join("  ·  ")
                    },
                    tag: "Action",
                    highlight: h,
                    target: Target::Action(a.action),
                };
                (score, row)
            })
            .collect()
    }

    fn setting_rows(&self, q: &str, limit: usize) -> Vec<ResultRow> {
        // Only stored settings: the action rows (open a folder, clear history) are not settings.
        let mut scored: Vec<ScoredSetting> = SETTINGS
            .iter()
            .filter(|e| e.key.is_some())
            .filter_map(|e| fuzzy_match(e.label, q).map(|(s, h)| (s, e, h)))
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.label.cmp(b.1.label)));
        scored
            .into_iter()
            .take(limit)
            .map(|(_, e, h)| ResultRow {
                title: e.label.to_owned(),
                detail: format!("Settings · {}", e.page.label()),
                tag: "Setting",
                highlight: h,
                target: Target::Setting(e.label),
            })
            .collect()
    }

    fn file_rows(&self, q: &str, limit: usize, cx: &App) -> Vec<ResultRow> {
        let Some((root, index)) = indexed(cx) else {
            return Vec::new();
        };
        let found = index
            .files()
            .filter_map(|(path, _)| {
                let (score, highlight) = if q.trim().is_empty() {
                    (0, Vec::new())
                } else {
                    fuzzy_match(path.as_str(), q)?
                };
                Some((score, path.as_str(), highlight))
            })
            .collect();
        best(found, limit)
            .into_iter()
            .map(|(_, path, highlight)| ResultRow {
                title: path.to_owned(),
                detail: String::new(),
                tag: "File",
                highlight,
                target: Target::File(root.join(path)),
            })
            .collect()
    }

    /// What the files declare: created objects, `WITH` names and, with `statements`, statements.
    fn symbol_rows(&self, q: &str, limit: usize, statements: bool, cx: &App) -> Vec<ResultRow> {
        let Some((root, index)) = indexed(cx) else {
            return Vec::new();
        };
        let found = index
            .files()
            .flat_map(|(path, entry)| entry.symbols.iter().map(move |s| (path.as_str(), s)))
            .filter(|(_, s)| match s.kind {
                SymbolKind::Created | SymbolKind::Cte => true,
                SymbolKind::Statement => statements,
                SymbolKind::Referenced => false,
            })
            .filter_map(|(path, s)| {
                let (score, highlight) = fuzzy_match(&s.name, q)?;
                Some((score, s.name.as_str(), (highlight, path, s)))
            })
            .collect();
        best(found, limit)
            .into_iter()
            .map(|(_, name, (highlight, path, s))| {
                let kind = match s.kind {
                    SymbolKind::Created => "Created",
                    SymbolKind::Cte => "WITH",
                    SymbolKind::Statement | SymbolKind::Referenced => "Statement",
                };
                ResultRow {
                    title: name.to_owned(),
                    detail: format!("{kind} · {path}:{}", s.line),
                    tag: "Symbol",
                    highlight,
                    target: Target::Symbol {
                        path: root.join(path),
                        offset: s.offset,
                    },
                }
            })
            .collect()
    }

    fn source_rows(&mut self, q: &str, limit: usize) -> Vec<ResultRow> {
        let total = self.index.len();
        let with = self.index.searchable_sources();
        self.note = (!q.trim().is_empty()).then(|| {
            format!(
                "Searching the source of {with} objects; the structure of {total} objects is known."
            )
        });
        self.index
            .search_sources(q, limit)
            .into_iter()
            .map(|h| {
                let e = &self.index.entries()[h.entry];
                ResultRow {
                    title: h.text.trim().to_owned(),
                    detail: format!("{} · {}:{}", e.kind.label(), e.qualified(), h.line),
                    tag: "Source",
                    highlight: {
                        let lead = h.text.len() - h.text.trim_start().len();
                        std::iter::once(
                            h.range.start.saturating_sub(lead)..h.range.end.saturating_sub(lead),
                        )
                        .collect()
                    },
                    target: Target::Source {
                        object: ObjectRef {
                            database: e.database.clone(),
                            schema: e.schema.clone(),
                            name: e.name.clone(),
                            kind: e.kind,
                            id: e.id.clone(),
                        },
                        line: h.line,
                    },
                }
            })
            .collect()
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let q = self.query(cx);
        self.note = None;
        let workspace = crate::workspace_state::current(cx);
        if matches!(self.tab, PaletteTab::Files | PaletteTab::Symbols) {
            self.note = match &workspace {
                None => Some("Open a folder as a workspace to search its files.".to_owned()),
                Some(w) if w.read(cx).index().is_none() => {
                    Some("Still reading the workspace…".to_owned())
                }
                Some(_) => None,
            };
        }
        if self.tab == PaletteTab::Configurations && self.to_run.configurations.is_empty() {
            self.note = Some(t!("run-config-none"));
        }
        if self.tab == PaletteTab::Tools {
            let LoadedTools { tools, notes } = &self.to_run.tools;
            self.note = match (tools.is_empty(), notes.is_empty()) {
                (_, false) => Some(notes.join("\n")),
                (true, true) => Some(t!("tools-none-to-run")),
                (false, true) => None,
            };
        }
        let lists_all = matches!(
            self.tab,
            PaletteTab::Objects
                | PaletteTab::Files
                | PaletteTab::Configurations
                | PaletteTab::Tools
        );
        self.results = if q.trim().is_empty() && !lists_all {
            Vec::new()
        } else {
            match self.tab {
                PaletteTab::Objects => self.object_rows(&q, 50),
                PaletteTab::Files => self.file_rows(&q, 50, cx),
                PaletteTab::Symbols => self.symbol_rows(&q, 50, true, cx),
                PaletteTab::Actions => self.runs_and_actions(&q, 10, 50),
                PaletteTab::Configurations => {
                    let all = self.rows_to_run(&q, usize::MAX, self.configurations());
                    all.into_iter().map(|(_, row)| row).collect()
                }
                PaletteTab::Tools => {
                    let all = self.rows_to_run(&q, usize::MAX, self.tools());
                    all.into_iter().map(|(_, row)| row).collect()
                }
                PaletteTab::Settings => self.setting_rows(&q, 50),
                PaletteTab::Sources => self.source_rows(&q, 50),
                PaletteTab::All => {
                    let mut v = self.object_rows(&q, 8);
                    v.extend(self.file_rows(&q, 5, cx));
                    v.extend(self.symbol_rows(&q, 5, false, cx));
                    v.extend(self.runs_and_actions(&q, 5, 5));
                    v.extend(self.setting_rows(&q, 3));
                    v
                }
            }
        };
        self.selected = 0;
        cx.notify();
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.results.is_empty() {
            return;
        }
        let n = self.results.len() as isize;
        self.selected = (self.selected as isize + delta).rem_euclid(n) as usize;
        cx.notify();
    }

    fn cycle_tab(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let ix = PaletteTab::ALL
            .iter()
            .position(|t| *t == self.tab)
            .unwrap_or(0) as isize;
        let next = (ix + delta).rem_euclid(PaletteTab::ALL.len() as isize) as usize;
        self.set_tab(PaletteTab::ALL[next], window, cx);
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        if self.chosen {
            return;
        }
        if let Some(r) = self.results.get(self.selected) {
            self.chosen = true;
            cx.emit(PaletteEvent::Choose(r.target.clone()));
        }
    }

    /// The actions Find Action can list.
    #[cfg(test)]
    pub fn actions_for_test(&self) -> Vec<&'static str> {
        self.actions.iter().map(|a| a.action).collect()
    }

    #[cfg(test)]
    pub fn results_for_test(&self) -> Vec<(String, Target)> {
        self.results
            .iter()
            .map(|r| (r.title.clone(), r.target.clone()))
            .collect()
    }

    #[cfg(test)]
    pub fn state_for_test(&self) -> (PaletteTab, usize) {
        (self.tab, self.selected)
    }

    #[cfg(test)]
    pub fn choose_for_test(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.selected = ix;
        self.choose(cx)
    }
}

/// Each piece's id is where it starts in `text`.
fn highlighted(text: &str, ranges: &[Range<usize>], cx: &App) -> gpui_kit::AnyElement {
    let hl = crate::theme::tint(cx.theme().warning, 0.35, cx);
    let mut row = h_flex();
    let mut at = 0;
    for r in ranges {
        if r.start < at
            || r.end > text.len()
            || !text.is_char_boundary(r.start)
            || !text.is_char_boundary(r.end)
        {
            continue;
        }
        if r.start > at {
            row = row.child(Label::new(text[at..r.start].to_owned()).id(at));
        }
        row = row.child(
            div()
                .bg(hl)
                .child(Label::new(text[r.clone()].to_owned()).id(r.start)),
        );
        at = r.end;
    }
    if at < text.len() {
        row = row.child(Label::new(text[at..].to_owned()).id(at));
    }
    row.into_any_element()
}

impl Focusable for SearchPalette {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SearchPalette {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, chosen, hover, band, border) = {
            let t = cx.theme();
            (
                t.muted_foreground,
                t.list_active,
                t.list_hover,
                t.secondary,
                t.border,
            )
        };
        let tabs = PaletteTab::ALL.iter().map(|t| {
            let t = *t;
            let id = SharedString::from(format!("palette-{}", t.label()));
            ui::strip_tab(id, t.icon(), t.label(), t == self.tab, cx)
                .role(gpui_kit::Role::Tab)
                .aria_label(t.label())
                .aria_selected(t == self.tab)
                .on_click(cx.listener(move |this, _, window, cx| this.set_tab(t, window, cx)))
        });
        // A band of its own: these say where to look, the lines below are what was found.
        let tabs = h_flex()
            .h(ui::TAB_HEIGHT)
            .border_1()
            .border_color(border)
            .bg(band)
            .children(tabs);
        let mut list = v_flex()
            .id("palette-results")
            .max_h(px(380.))
            .overflow_y_scroll();
        for (i, r) in self.results.iter().enumerate() {
            let row = h_flex()
                .id(SharedString::from(format!("palette-row-{i}")))
                .gap(ui::space::SM)
                .px(ui::space::MD)
                .h(px(30.))
                .cursor_pointer()
                .map(|el| match i == self.selected {
                    true => el.bg(chosen),
                    false => el.hover(move |s| s.bg(hover)),
                })
                .child(div().w(px(56.)).child(ui::caption(r.tag, cx)))
                .child(
                    div()
                        .flex_1()
                        .child(highlighted(&r.title, &r.highlight, cx)),
                )
                .child(ui::caption(r.detail.clone(), cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected = i;
                    this.choose(cx);
                }));
            list = list.child(row);
        }
        let empty = self.results.is_empty();
        let query_empty = self.query(cx).trim().is_empty();
        v_flex()
            .key_context(CTX_PALETTE)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &PaletteUp, _, cx| this.move_selection(-1, cx)))
            .on_action(cx.listener(|this, _: &PaletteDown, _, cx| this.move_selection(1, cx)))
            .on_action(
                cx.listener(|this, _: &PaletteNextTab, window, cx| this.cycle_tab(1, window, cx)),
            )
            .on_action(cx.listener(|this, _: &PalettePreviousTab, window, cx| {
                this.cycle_tab(-1, window, cx)
            }))
            .gap_2()
            .p_2()
            .child(Input::new(&self.input))
            .child(tabs)
            .child(list)
            .children(
                (empty && !query_empty).then(|| Label::new("Nothing matches.").text_color(muted)),
            )
            .children(self.note.clone().map(|n| Label::new(n).text_color(muted)))
    }
}

/// Open the palette on `tab`, prefilled with `query`.
pub fn open_palette(
    conns: &Entity<ProfileConnections>,
    tab: PaletteTab,
    favorites: HashSet<ObjectId>,
    recent: Vec<ObjectId>,
    to_run: ToRun,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SearchPalette> {
    let palette =
        cx.new(|cx| SearchPalette::new(conns, tab, favorites, recent, to_run, window, cx));
    let p = palette.clone();
    window.open_dialog(cx, move |d, _, _| {
        // Enter belongs to the search field. If the dialog also closed on it, the focus would not
        // be back in time for the chosen action, which would then reach nothing.
        d.title("Search")
            .width(px(720.))
            .on_ok(|_, _, _| false)
            .child(p.clone())
    });
    palette.update(cx, |p, cx| p.focus_input(window, cx));
    palette
}

/// Close the palette's dialog.
pub fn close_palette(window: &mut Window, cx: &mut App) {
    window.close_dialog(cx);
}
