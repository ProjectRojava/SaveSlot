//! Find usages and rename (Phase 15h, ADR-074): where a table, view, sequence or column is named
//! in the open consoles and an optional folder of `.sql` files, and a rename that rewrites those
//! occurrences and the database object. Nothing is applied by surprise: every occurrence has a
//! checkbox, scripts and the database change by separate buttons, and the database statement
//! goes through the schema runner with the usual guards.

use crate::i18n::t;
use saveslot_core::timing::ActionTag;
use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Task, WeakEntity, Window, div, px,
};
use saveslot_core::{EnvTag, GuardAction, SchemaError, SchemaStatement};
use saveslot_lang::{
    Access, Analysis, FileContext, ModelSnapshot, SearchSource, TextEdit, UsageTarget,
};
use saveslot_store::{
    ScriptFile, SnapshotReason, TextFile, read_folder, read_text, save_all_or_none,
    write_all_or_none,
};

use crate::history_view;
use crate::notify::{Notice, Severity, notify};
use crate::profile_connections::ProfileConnections;
use crate::query_tab::QueryTab;
use crate::schema_run_ui;

/// An open console or file tab whose text is searched and may be rewritten.
#[derive(Clone, Default)]
pub struct ConsoleSource {
    pub tab_id: u64,
    pub title: String,
    pub text: String,
    /// Set for a file tab: the file is then not read from disk.
    pub path: Option<PathBuf>,
    /// The schema unqualified names are looked for in.
    pub search_path: Vec<String>,
    /// The tab, to notice a change between the search and the rewrite.
    pub tab: Option<WeakEntity<QueryTab>>,
}

/// How many scripts are searched between two progress reports.
const CHUNK: usize = 50;

/// Something to search.
struct Todo {
    origin: Origin,
    label: String,
    /// `None`: a file still to be read.
    text: Option<String>,
    path: PathBuf,
    search_path: Vec<String>,
}

pub enum UsagesEvent {
    OpenInConsole {
        database: String,
        sql: String,
    },
    /// New text for these consoles (tab id, text): the main window sets it.
    ApplyToConsoles(Vec<(u64, String)>),
}

#[derive(Clone)]
pub struct UsagesTarget {
    pub database: String,
    pub schema: String,
    pub target: UsageTarget,
    /// What the dialog calls it: `public.orders` or `public.orders.total`.
    pub label: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Origin {
    Console(u64),
    /// A file of the typed folder.
    File(usize),
    /// A file of the workspace.
    Project,
    /// The source of an object in the database: listed, never rewritten.
    Database,
}

#[derive(Clone)]
struct Occurrence {
    range: Range<usize>,
    line: usize,
    column: usize,
    context: String,
    access: Option<Access>,
    /// Spelled like the target but not resolved to it: found, never rewritten.
    possible: bool,
    /// The replacement, once a rename is previewed.
    after: Option<String>,
    checked: bool,
}

#[derive(Clone)]
struct Group {
    label: String,
    origin: Origin,
    text: String,
    search_path: Vec<String>,
    /// A workspace file as it was read, for writing it back.
    file: Option<(PathBuf, TextFile)>,
    items: Vec<Occurrence>,
}

pub struct UsagesDialog {
    conns: Entity<ProfileConnections>,
    target: UsagesTarget,
    snapshot: Option<Arc<ModelSnapshot>>,
    engine: saveslot_core::EngineKind,
    consoles: Vec<ConsoleSource>,
    files: Vec<ScriptFile>,
    groups: Vec<Group>,
    /// What the last search found; a preview starts from it.
    found: Vec<Group>,
    /// A workspace is open: its files are searched instead of a typed folder.
    in_workspace: bool,
    cancel: Arc<AtomicBool>,
    searching: bool,
    /// The last search did not finish.
    partial: bool,
    new_name: Entity<InputState>,
    folder: Entity<InputState>,
    env: EnvTag,
    read_only: bool,
    /// Whether there is a database to rename the object in.
    runs: bool,
    confirmed: bool,
    busy: bool,
    message: Option<String>,
    /// Whether the occurrences shown are a rename preview (they carry replacements).
    previewing: bool,
    _task: Option<Task<()>>,
}

impl EventEmitter<UsagesEvent> for UsagesDialog {}

/// Lines and columns for the hits of one source.
fn occurrences(text: &str, usages: &[saveslot_lang::Usage]) -> Vec<Occurrence> {
    usages
        .iter()
        .map(|u| {
            let (line, column, context) = saveslot_lang::locate(text, u.range.start);
            Occurrence {
                range: u.range.clone(),
                line,
                column,
                context,
                access: Some(u.access),
                possible: u.possible,
                after: None,
                checked: !u.possible,
            }
        })
        .collect()
}

fn context(search_path: &[String]) -> FileContext {
    FileContext {
        search_path: search_path.to_vec(),
        ..FileContext::default()
    }
}

/// Read what is still on disk and search; only scripts with a hit come back.
fn search_chunk(
    chunk: Vec<Todo>,
    snapshot: &Arc<ModelSnapshot>,
    engine: saveslot_core::EngineKind,
    target: &UsageTarget,
    cancel: &AtomicBool,
) -> Vec<Group> {
    chunk
        .into_iter()
        .filter_map(|todo| {
            let (text, file) = match todo.text {
                Some(text) => (text, None),
                None => {
                    let read = read_text(&todo.path).ok()?;
                    (read.text.clone(), Some((todo.path, read)))
                }
            };
            let source = SearchSource {
                id: String::new(),
                text,
                context: context(&todo.search_path),
            };
            let hits = saveslot_lang::search(
                std::slice::from_ref(&source),
                snapshot,
                saveslot_lang::sql_dialect(engine),
                target,
                cancel,
            );
            let items = occurrences(&source.text, &hits.first()?.usages);
            Some(Group {
                label: todo.label,
                origin: todo.origin,
                text: source.text,
                search_path: todo.search_path,
                file,
                items,
            })
        })
        .collect()
}

impl UsagesDialog {
    pub fn new(
        conns: Entity<ProfileConnections>,
        target: UsagesTarget,
        consoles: Vec<ConsoleSource>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (env, read_only, runs, engine, snapshot) = {
            let c = conns.read(cx);
            let engine = c.session.info().engine;
            let snapshot = c
                .models
                .get(&target.database)
                .and_then(|m| m.model.clone())
                .map(|m| Arc::new(ModelSnapshot::new(engine, m)));
            let runs = c.runs_statements();
            (c.profile.color, c.profile.read_only, runs, engine, snapshot)
        };
        let new_name = cx.new(|cx| InputState::new(window, cx).placeholder("New name"));
        let folder = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Folder of .sql scripts to search too (optional)")
        });
        let mut this = Self {
            conns,
            target,
            snapshot,
            engine,
            consoles,
            files: Vec::new(),
            groups: Vec::new(),
            found: Vec::new(),
            in_workspace: crate::workspace_state::current(cx).is_some(),
            cancel: Arc::default(),
            searching: false,
            partial: false,
            new_name,
            folder,
            env,
            read_only,
            runs,
            confirmed: false,
            busy: false,
            message: None,
            previewing: false,
            _task: None,
        };
        if this.snapshot.is_none() {
            this.message =
                Some("The object model is not loaded yet; read the schema first.".into());
        } else {
            this.search(cx);
        }
        this
    }

    /// Said of the objects' sources, which are listed and never rewritten.
    pub fn object_note(&self) -> String {
        if self.runs {
            t!("usages-in-database")
        } else {
            t!("usages-from-ddl")
        }
    }

    /// What is searched when a workspace is open.
    pub fn scope_note(&self) -> String {
        if self.runs {
            t!("usages-scope")
        } else {
            t!("usages-scope-ddl")
        }
    }

    /// The workspace's files that belong to this data source and database, and how many are
    /// mapped elsewhere. `Err` while the workspace is still being read.
    fn workspace_files(&self, cx: &gpui_kit::App) -> Result<(Vec<Todo>, usize), ()> {
        let Some(workspace) = crate::workspace_state::current(cx) else {
            return Ok((Vec::new(), 0));
        };
        let workspace = workspace.read(cx);
        let index = workspace.index().ok_or(())?;
        let profile = self.conns.read(cx).profile.id;
        let open: HashSet<&PathBuf> = self
            .consoles
            .iter()
            .filter_map(|c| c.path.as_ref())
            .collect();
        let (mut todo, mut elsewhere) = (Vec::new(), 0);
        for (rel, _) in index.files() {
            let path = workspace.open.root.join(rel.as_str());
            let sql = path
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("sql"));
            if !sql || open.contains(&path) {
                continue;
            }
            // A file for another data source or database names other tables.
            let mapping = workspace.mapping_for(&path);
            let other_source = mapping
                .source
                .is_some_and(|id| workspace.source_in_file(id).map(|p| p.id) != Some(profile));
            let other_database = mapping
                .database
                .as_ref()
                .is_some_and(|d| *d != self.target.database);
            if other_source || other_database {
                elsewhere += 1;
                continue;
            }
            todo.push(Todo {
                origin: Origin::Project,
                label: rel.as_str().to_owned(),
                text: None,
                path,
                search_path: mapping.schema.into_iter().collect(),
            });
        }
        Ok((todo, elsewhere))
    }

    /// The source of the database's views and routines.
    fn database_sources(&self, cx: &gpui_kit::App) -> Vec<Todo> {
        let c = self.conns.read(cx);
        let Some(model) = c
            .models
            .get(&self.target.database)
            .and_then(|m| m.model.as_ref())
        else {
            return Vec::new();
        };
        model
            .schemas
            .iter()
            .flat_map(|s| s.objects.iter().map(move |o| (s, o)))
            .filter_map(|(s, o)| {
                Some(Todo {
                    origin: Origin::Database,
                    label: format!("{} {}.{}", o.meta.kind.label(), s.name, o.meta.name),
                    text: Some(o.source()?.to_owned()),
                    path: PathBuf::new(),
                    search_path: vec![s.name.clone()],
                })
            })
            .collect()
    }

    /// Search every script, a few at a time, so that progress shows and it can be cancelled.
    fn search(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.snapshot.clone() else {
            return;
        };
        let Ok((project, elsewhere)) = self.workspace_files(cx) else {
            self.message = Some("The workspace is still being read; search again.".into());
            cx.notify();
            return;
        };
        let folder = if self.in_workspace {
            String::new()
        } else {
            self.folder.read(cx).value().trim().to_owned()
        };
        let mut todo: Vec<Todo> = self
            .consoles
            .iter()
            .map(|c| Todo {
                origin: Origin::Console(c.tab_id),
                label: c.title.clone(),
                text: Some(c.text.clone()),
                path: PathBuf::new(),
                search_path: c.search_path.clone(),
            })
            .collect();
        todo.extend(project);
        let database = self.database_sources(cx);
        let (target, engine) = (self.target.target.clone(), self.engine);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.busy = true;
        self.searching = true;
        self.partial = false;
        self.previewing = false;
        self.groups.clear();
        self.found.clear();
        self.message = Some("Searching…".into());
        self._task = Some(cx.spawn(async move |this, cx| {
            if !folder.is_empty() {
                let stop = cancel.clone();
                let files = cx
                    .background_spawn(async move { read_folder(&PathBuf::from(&folder), &stop) })
                    .await;
                todo.extend(files.iter().enumerate().map(|(i, f)| Todo {
                    origin: Origin::File(i),
                    label: f.path.display().to_string(),
                    text: Some(f.text.clone()),
                    path: PathBuf::new(),
                    search_path: Vec::new(),
                }));
                if this.update(cx, |d, _| d.files = files).is_err() {
                    return;
                }
            }
            todo.extend(database);
            let total = todo.len();
            let mut done = 0;
            let mut todo = todo.into_iter();
            while !cancel.load(Ordering::Relaxed) && done < total {
                let chunk: Vec<Todo> = todo.by_ref().take(CHUNK).collect();
                done += chunk.len();
                let (snapshot, target, stop) = (snapshot.clone(), target.clone(), cancel.clone());
                let groups = cx
                    .background_spawn(async move {
                        search_chunk(chunk, &snapshot, engine, &target, &stop)
                    })
                    .await;
                let went_on = this.update(cx, |d, cx| {
                    d.groups.extend(groups);
                    d.message = Some(format!("Searching… {done} of {total}"));
                    cx.notify();
                });
                if went_on.is_err() {
                    return;
                }
            }
            this.update(cx, |d, cx| {
                d.busy = false;
                d.searching = false;
                d.partial = cancel.load(Ordering::Relaxed);
                d.found = d.groups.clone();
                let n: usize = d.groups.iter().map(|g| g.items.len()).sum();
                let mut said = if d.partial {
                    format!("Search cancelled after {done} of {total}: {n} usage(s) so far.")
                } else {
                    format!("{n} usage(s) in {} script(s).", d.groups.len())
                };
                if elsewhere > 0 {
                    said.push_str(&format!(
                        " {elsewhere} file(s) mapped elsewhere were not searched."
                    ));
                }
                d.message = Some(said);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The rename's edits in every source, shown as occurrences with their replacements.
    fn preview_rename(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.snapshot.clone() else {
            return;
        };
        if self.busy {
            return;
        }
        if self.partial {
            self.message = Some("The search was cancelled. Search again before renaming.".into());
            cx.notify();
            return;
        }
        let name = self.new_name.read(cx).value().trim().to_owned();
        let (target, engine) = (self.target.target.clone(), self.engine);
        let found = self.found.clone();
        self.busy = true;
        self._task = Some(cx.spawn(async move |this, cx| {
            let plan = cx
                .background_spawn(async move {
                    let sources: Vec<SearchSource> = found
                        .iter()
                        .enumerate()
                        .filter(|(_, g)| g.origin != Origin::Database)
                        .map(|(i, g)| SearchSource {
                            id: i.to_string(),
                            text: g.text.clone(),
                            context: context(&g.search_path),
                        })
                        .collect();
                    let plan = saveslot_lang::rename_plan(
                        &sources,
                        &snapshot,
                        saveslot_lang::sql_dialect(engine),
                        &target,
                        &name,
                        &AtomicBool::new(false),
                    )?;
                    Ok::<_, saveslot_lang::Refusal>(
                        plan.into_iter()
                            .filter_map(|(id, edits)| {
                                let g = found.get(id.parse::<usize>().ok()?)?;
                                let items = edits
                                    .iter()
                                    .map(|e| {
                                        let (line, column, context) =
                                            saveslot_lang::locate(&g.text, e.range.start);
                                        Occurrence {
                                            range: e.range.clone(),
                                            line,
                                            column,
                                            context,
                                            access: None,
                                            possible: false,
                                            after: Some(e.text.clone()),
                                            checked: true,
                                        }
                                    })
                                    .collect();
                                Some(Group { items, ..g.clone() })
                            })
                            .collect::<Vec<Group>>(),
                    )
                })
                .await;
            this.update(cx, |d, cx| {
                d.busy = false;
                match plan {
                    Err(e) => d.message = Some(e.0),
                    Ok(groups) => {
                        d.groups = groups;
                        d.previewing = true;
                        let n: usize = d.groups.iter().map(|g| g.items.len()).sum();
                        d.message = Some(format!(
                            "{n} occurrence(s) will change; untick any to keep."
                        ));
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// What the checked occurrences do to each script: its new text.
    fn rewrites(&self) -> Result<Vec<(&Group, String)>, String> {
        let mut out = Vec::new();
        for g in &self.groups {
            let edits: Vec<TextEdit> = g
                .items
                .iter()
                .filter(|o| o.checked)
                .filter_map(|o| {
                    o.after.as_ref().map(|t| TextEdit {
                        range: o.range.clone(),
                        text: t.clone(),
                    })
                })
                .collect();
            if edits.is_empty() {
                continue;
            }
            let text = saveslot_lang::apply_edits(&g.text, &edits).map_err(|e| e.0)?;
            out.push((g, text));
        }
        Ok(out)
    }

    /// The open tab whose text is no longer what was searched, if there is one.
    fn changed_tab(&self, rewrites: &[(&Group, String)], cx: &gpui_kit::App) -> Option<String> {
        rewrites.iter().find_map(|(g, _)| {
            let Origin::Console(id) = g.origin else {
                return None;
            };
            let tab = self.consoles.iter().find(|c| c.tab_id == id)?;
            let text = tab.tab.as_ref()?.upgrade()?.read(cx).text(cx);
            (text != g.text).then(|| tab.title.clone())
        })
    }

    /// Change the scripts: the consoles through the main window, the files all or none.
    fn apply_scripts(&mut self, cx: &mut Context<Self>) {
        let checked = self.rewrites().and_then(|r| {
            if r.is_empty() {
                Err("Preview a rename and tick something first.".to_owned())
            } else if let Some(title) = self.changed_tab(&r, cx) {
                Err(format!(
                    "{title} changed since it was searched; search again. Every file is as it was."
                ))
            } else {
                Ok(r)
            }
        });
        let rewrites = match checked {
            Ok(r) => r,
            Err(m) => {
                self.message = Some(m);
                cx.notify();
                return;
            }
        };
        let consoles: Vec<(u64, String)> = rewrites
            .iter()
            .filter_map(|(g, t)| match g.origin {
                Origin::Console(id) => Some((id, t.clone())),
                _ => None,
            })
            .collect();
        let folder: Vec<(ScriptFile, String)> = rewrites
            .iter()
            .filter_map(|(g, t)| match g.origin {
                Origin::File(i) => self.files.get(i).map(|f| (f.clone(), t.clone())),
                _ => None,
            })
            .collect();
        let project: Vec<(PathBuf, TextFile, String)> = rewrites
            .iter()
            .filter_map(|(g, t)| {
                let (path, read) = g.file.clone()?;
                Some((path, read, t.clone()))
            })
            .collect();
        // What is rewritten can be got back from the local history.
        let label = t!(
            "usages-before-rename",
            name = self.new_name.read(cx).value().trim().to_owned()
        );
        let paths: Vec<PathBuf> = project
            .iter()
            .map(|(p, ..)| p.clone())
            .chain(folder.iter().map(|(f, _)| f.path.clone()))
            .collect();
        if !history_view::snapshot_before(&paths, SnapshotReason::Refactor, &label, cx) {
            self.message = Some(t!("history-not-kept"));
            cx.notify();
            return;
        }
        let tabs: Vec<WeakEntity<QueryTab>> = self
            .consoles
            .iter()
            .filter(|c| consoles.iter().any(|(id, _)| *id == c.tab_id))
            .filter_map(|c| c.tab.clone())
            .collect();
        // Files first: if they cannot all be written, no tab is touched either.
        let (n_files, n_consoles) = (project.len() + folder.len(), consoles.len());
        self.busy = true;
        self._task = Some(cx.spawn(async move |this, cx| {
            let written = cx
                .background_spawn(async move {
                    if !folder.is_empty() {
                        write_all_or_none(&folder).map_err(|e| e.to_string())?;
                    }
                    save_all_or_none(&project)
                        .map_err(|(path, e)| format!("{}: {e}", path.display()))
                })
                .await;
            this.update(cx, |d, cx| {
                d.busy = false;
                match written {
                    Ok(()) => {
                        for tab in tabs {
                            tab.update(cx, |q, cx| q.snapshot(SnapshotReason::Refactor, cx))
                                .ok();
                        }
                        if !consoles.is_empty() {
                            cx.emit(UsagesEvent::ApplyToConsoles(consoles));
                        }
                        let changed =
                            format!("Changed {n_files} file(s) and {n_consoles} console(s).");
                        d.message = Some(if d.runs {
                            format!("{changed} The database has not been renamed yet.")
                        } else {
                            changed
                        });
                        d.groups.clear();
                        d.found.clear();
                        d.previewing = false;
                    }
                    Err(e) => {
                        d.message = Some(format!("{e}. Every file is as it was."));
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The `ALTER … RENAME` for the database object, checked against the model.
    pub fn statement(&self, cx: &gpui_kit::App) -> Result<SchemaStatement, String> {
        let snapshot = self
            .snapshot
            .clone()
            .ok_or("The object model is not loaded.")?;
        let name = self.new_name.read(cx).value().trim().to_owned();
        let a = Analysis::new(
            "",
            saveslot_lang::sql_dialect(self.engine),
            snapshot,
            FileContext::default(),
        );
        saveslot_lang::rename_statement(&a, &self.target.target, &name)
            .map(|sql| SchemaStatement::new(sql, self.target.label.clone()))
            .map_err(|e| e.0)
    }

    fn guard(&self, cx: &gpui_kit::App) -> GuardAction {
        schema_run_ui::guard(
            self.env,
            self.statement(cx).ok().as_ref().map(std::slice::from_ref),
            cx,
        )
    }

    fn can_rename(&self, cx: &gpui_kit::App) -> bool {
        let g = self.guard(cx);
        self.statement(cx).is_ok()
            && !self.busy
            && !self.read_only
            && self.runs
            && g != GuardAction::Block
            && (g == GuardAction::Allow || self.confirmed)
    }

    fn rename_database(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_rename(cx) {
            return;
        }
        let Ok(statement) = self.statement(cx) else {
            return;
        };
        self.busy = true;
        let conns = self.conns.clone();
        let weak = conns.downgrade();
        let t = self.target.clone();
        let handle = window.window_handle();
        let sql = statement.sql.clone();
        cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let res = async {
                let tag = ActionTag::new(t!("action-run-change"));
                let s = ProfileConnections::session_in(&weak, cx, &t.database, &tag)
                    .await
                    .map_err(|e| SchemaError::Session(e.to_string()))?;
                s.run_schema(vec![statement]).await
            }
            .await;
            let schemas = [t.schema.clone()];
            cx.update(|cx| {
                schema_run_ui::record(
                    &conns,
                    &t.database,
                    Some(&schemas),
                    sql,
                    started.elapsed(),
                    &res,
                    cx,
                )
            });
            match res {
                Ok(_) => {
                    handle
                        .update(cx, |_, window, cx| {
                            window.close_dialog(cx);
                            notify(
                                window,
                                cx,
                                Notice::new(Severity::Success, "Renamed", t.label.clone()),
                            );
                        })
                        .ok();
                }
                Err(e) => {
                    this.update(cx, |d, cx| {
                        d.busy = false;
                        d.message = Some(schema_run_ui::failure_text(&e));
                        cx.notify();
                    })
                    .ok();
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn tick_group(&mut self, group: usize, checked: bool, cx: &mut Context<Self>) {
        if let Some(g) = self.groups.get_mut(group) {
            for o in g.items.iter_mut().filter(|o| !o.possible) {
                o.checked = checked;
            }
        }
        cx.notify();
    }

    /// Stop a search; what it found so far stays listed.
    fn stop(&mut self, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        cx.notify();
    }

    #[cfg(test)]
    pub fn counts_for_test(&self) -> (usize, usize, bool) {
        (
            self.groups.len(),
            self.groups.iter().map(|g| g.items.len()).sum(),
            self.busy,
        )
    }

    #[cfg(test)]
    pub fn message_for_test(&self) -> Option<&str> {
        self.message.as_deref()
    }

    #[cfg(test)]
    pub fn set_name_for_test(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let n = name.to_owned();
        self.new_name.update(cx, |i, cx| i.set_value(n, window, cx));
    }

    #[cfg(test)]
    pub fn set_folder_for_test(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let p = path.to_owned();
        self.folder.update(cx, |i, cx| i.set_value(p, window, cx));
    }

    #[cfg(test)]
    pub fn search_for_test(&mut self, cx: &mut Context<Self>) {
        self.search(cx);
    }

    #[cfg(test)]
    pub fn preview_for_test(&mut self, cx: &mut Context<Self>) {
        self.preview_rename(cx);
    }

    #[cfg(test)]
    pub fn untick_for_test(&mut self, group: usize, item: usize, cx: &mut Context<Self>) {
        if let Some(o) = self
            .groups
            .get_mut(group)
            .and_then(|g| g.items.get_mut(item))
        {
            o.checked = false;
        }
        cx.notify();
    }

    #[cfg(test)]
    pub fn untick_file_for_test(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some(i) = self.groups.iter().position(|g| g.label.ends_with(name)) {
            self.tick_group(i, false, cx);
        }
    }

    #[cfg(test)]
    pub fn cancel_for_test(&mut self, cx: &mut Context<Self>) {
        self.stop(cx);
    }

    #[cfg(test)]
    pub fn apply_scripts_for_test(&mut self, cx: &mut Context<Self>) {
        self.apply_scripts(cx);
    }

    #[cfg(test)]
    pub fn confirm_for_test(&mut self) {
        self.confirmed = true;
    }

    #[cfg(test)]
    pub fn can_rename_for_test(&self, cx: &gpui_kit::App) -> bool {
        self.can_rename(cx)
    }

    #[cfg(test)]
    pub fn rename_database_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rename_database(window, cx);
    }
}

impl Render for UsagesDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger) = {
            let t = cx.theme();
            (t.muted_foreground, t.danger)
        };
        let mut list = v_flex()
            .id("usages-list")
            .max_h(px(320.))
            .overflow_y_scroll()
            .gap_1();
        for (gi, g) in self.groups.iter().enumerate() {
            let in_database = g.origin == Origin::Database;
            let all = g.items.iter().any(|o| o.checked)
                && g.items.iter().all(|o| o.checked || o.possible);
            list = list.child(
                h_flex()
                    .id(("usages-group", gi))
                    .gap_2()
                    .child(
                        Checkbox::new(SharedString::from(format!("group-{gi}")))
                            .checked(all && !in_database)
                            .disabled(in_database)
                            .on_click(
                                cx.listener(move |d, v: &bool, _, cx| d.tick_group(gi, *v, cx)),
                            ),
                    )
                    .child(Label::new(g.label.clone()).font_semibold())
                    .children(
                        in_database.then(|| Label::new(self.object_note()).text_color(muted)),
                    ),
            );
            for (ii, o) in g.items.iter().enumerate() {
                let kind = match (o.access, o.possible) {
                    (_, true) => "possible",
                    (Some(Access::Write), _) => "write",
                    (Some(Access::Read), _) => "read",
                    (None, _) => "rename",
                };
                let text = match &o.after {
                    Some(after) => {
                        format!("{}:{}  {} → {after}", o.line, o.column, o.context.trim())
                    }
                    None => format!("{}:{}  [{kind}]  {}", o.line, o.column, o.context.trim()),
                };
                let row = h_flex()
                    .id(SharedString::from(format!("usage-{gi}-{ii}")))
                    .gap_2()
                    .child(
                        Checkbox::new(SharedString::from(format!("occ-{gi}-{ii}")))
                            .checked(o.checked && !in_database)
                            .disabled(o.possible || in_database)
                            .on_click(cx.listener(move |d, v: &bool, _, cx| {
                                if let Some(o) =
                                    d.groups.get_mut(gi).and_then(|g| g.items.get_mut(ii))
                                {
                                    o.checked = *v;
                                }
                                cx.notify();
                            })),
                    )
                    .child(Label::new(text));
                list = list.child(row);
            }
        }
        let statement = self.statement(cx);
        let scope = if self.in_workspace {
            div()
                .flex_1()
                .child(Label::new(self.scope_note()).text_color(muted))
        } else {
            div().flex_1().child(Input::new(&self.folder))
        };
        let search = if self.searching {
            Button::new("usages-cancel")
                .small()
                .label("Cancel")
                .with_variant(crate::ui::destructive(cx))
                .on_click(cx.listener(|d, _, _, cx| d.stop(cx)))
        } else {
            Button::new("usages-search")
                .small()
                .label("Search")
                .disabled(self.busy)
                .on_click(cx.listener(|d, _, _, cx| d.search(cx)))
        };
        let mut col = v_flex()
            .gap_2()
            .p_2()
            .child(Label::new(self.target.label.clone()).font_semibold())
            .child(h_flex().gap_2().child(scope).child(search));
        if let Some(m) = &self.message {
            col = col.child(Label::new(m.clone()).text_color(muted));
        }
        col = col.child(list).child(
            h_flex()
                .gap_2()
                .child(div().flex_1().child(Input::new(&self.new_name)))
                .child(
                    Button::new("usages-preview")
                        .small()
                        .label("Preview rename")
                        .disabled(self.busy)
                        .on_click(cx.listener(|d, _, _, cx| d.preview_rename(cx))),
                )
                .child(
                    Button::new("usages-scripts")
                        .small()
                        .label("Change scripts")
                        .disabled(self.busy || !self.previewing)
                        .on_click(cx.listener(|d, _, _, cx| d.apply_scripts(cx))),
                ),
        );
        let script = match &statement {
            Ok(s) => {
                if self.runs {
                    col = col.child(Label::new("The database will run:").text_color(muted));
                }
                col = col.child(Label::new(s.sql.clone()));
                format!("{};\n", s.sql)
            }
            Err(e) => {
                if !self.new_name.read(cx).value().trim().is_empty() {
                    col = col.child(Label::new(e.clone()).text_color(danger));
                }
                String::new()
            }
        };
        if self.read_only && self.runs {
            col = col.child(
                Label::new("This connection is read-only, so the database cannot be renamed.")
                    .text_color(danger),
            );
        }
        let guard = self.guard(cx);
        let (copy, console, database) =
            (script.clone(), script.clone(), self.target.database.clone());
        let mut footer = h_flex().gap_2().items_center();
        if guard == GuardAction::Confirm && self.runs {
            footer = footer.child(
                Checkbox::new("usages-confirm")
                    .label("I'm changing PROD")
                    .checked(self.confirmed)
                    .on_click(cx.listener(|d, v: &bool, _, cx| {
                        d.confirmed = *v;
                        cx.notify();
                    })),
            );
        }
        footer = footer
            .child(div().flex_1())
            .child(
                Button::new("usages-copy")
                    .debug_selector(|| "usages-copy".into())
                    .small()
                    .label("Copy SQL")
                    .disabled(script.is_empty())
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                    }),
            )
            .child(
                Button::new("usages-console")
                    .small()
                    .label("Open in console")
                    .disabled(script.is_empty())
                    .on_click(cx.listener(move |_, _, window, cx| {
                        cx.emit(UsagesEvent::OpenInConsole {
                            database: database.clone(),
                            sql: console.clone(),
                        });
                        window.close_dialog(cx);
                    })),
            )
            .children(self.runs.then(|| {
                Button::new("usages-rename")
                    .debug_selector(|| "usages-rename".into())
                    .small()
                    .primary()
                    .label("Rename in database")
                    .disabled(!self.can_rename(cx))
                    .on_click(cx.listener(|d, _, window, cx| d.rename_database(window, cx)))
            }));
        col.child(footer)
    }
}

pub fn open_usages_dialog(
    conns: Entity<ProfileConnections>,
    target: UsagesTarget,
    consoles: Vec<ConsoleSource>,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Entity<UsagesDialog> {
    let title = format!("Usages: {}", target.label);
    let dialog = cx.new(|cx| UsagesDialog::new(conns, target, consoles, window, cx));
    let d2 = dialog.clone();
    window.open_dialog(cx, move |d, _, _| {
        d.title(title.clone()).width(px(900.)).child(d2.clone())
    });
    dialog
}
