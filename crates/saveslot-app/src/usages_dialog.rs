//! Find usages and rename (Phase 15h, ADR-074): where a table, view, sequence or column is named
//! in the open consoles and an optional folder of `.sql` files, and a rename that rewrites those
//! occurrences and the database object. Nothing is applied by surprise: every occurrence has a
//! checkbox, scripts and the database change by separate buttons, and the database statement
//! goes through the schema runner with the usual guards.

use crate::i18n::t;
use saveslot_core::timing::ActionTag;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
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
    Styled as _, Task, Window, div, px,
};
use saveslot_core::{EnvTag, GuardAction, SchemaError, SchemaStatement};
use saveslot_lang::{
    Access, Analysis, FileContext, ModelSnapshot, SearchSource, TextEdit, UsageTarget,
};
use saveslot_store::{ScriptFile, read_folder, write_all_or_none};

use crate::notify::{Notice, Severity, notify};
use crate::profile_connections::ProfileConnections;
use crate::schema_run_ui;

/// An open console whose text is searched and may be rewritten.
#[derive(Clone)]
pub struct ConsoleSource {
    pub tab_id: u64,
    pub title: String,
    pub text: String,
}

pub enum UsagesEvent {
    OpenInConsole {
        database: String,
        sql: String,
    },
    /// New text for these consoles (tab id, text): the workspace sets it.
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

#[derive(Clone)]
enum Origin {
    Console(u64),
    File(usize),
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
    new_name: Entity<InputState>,
    folder: Entity<InputState>,
    env: EnvTag,
    read_only: bool,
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

impl UsagesDialog {
    pub fn new(
        conns: Entity<ProfileConnections>,
        target: UsagesTarget,
        consoles: Vec<ConsoleSource>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (env, read_only, engine, snapshot) = {
            let c = conns.read(cx);
            let engine = c.session.info().engine;
            let snapshot = c
                .models
                .get(&target.database)
                .and_then(|m| m.model.clone())
                .map(|m| Arc::new(ModelSnapshot::new(engine, m)));
            (c.profile.color, c.profile.read_only, engine, snapshot)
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
            new_name,
            folder,
            env,
            read_only,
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

    fn sources(&self) -> Vec<SearchSource> {
        let mut out: Vec<SearchSource> = self
            .consoles
            .iter()
            .map(|c| SearchSource {
                id: format!("console:{}", c.tab_id),
                text: c.text.clone(),
            })
            .collect();
        out.extend(self.files.iter().enumerate().map(|(i, f)| SearchSource {
            id: format!("file:{i}"),
            text: f.text.clone(),
        }));
        out
    }

    fn group_for(&self, id: &str) -> Option<(String, Origin, String)> {
        if let Some(n) = id
            .strip_prefix("console:")
            .and_then(|n| n.parse::<u64>().ok())
        {
            let c = self.consoles.iter().find(|c| c.tab_id == n)?;
            return Some((c.title.clone(), Origin::Console(n), c.text.clone()));
        }
        let i = id.strip_prefix("file:")?.parse::<usize>().ok()?;
        let f = self.files.get(i)?;
        Some((
            f.path.display().to_string(),
            Origin::File(i),
            f.text.clone(),
        ))
    }

    /// Read the folder (when one is typed) and search every source.
    fn search(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.snapshot.clone() else {
            return;
        };
        let folder = self.folder.read(cx).value().trim().to_owned();
        let (target, engine) = (self.target.target.clone(), self.engine);
        let consoles = self.consoles.clone();
        self.busy = true;
        self.previewing = false;
        self.message = Some("Searching…".into());
        self._task = Some(cx.spawn(async move |this, cx| {
            let cancel = Arc::new(AtomicBool::new(false));
            let c2 = cancel.clone();
            let found = cx
                .background_spawn(async move {
                    let files = if folder.is_empty() {
                        Vec::new()
                    } else {
                        read_folder(&PathBuf::from(&folder), &c2)
                    };
                    let mut sources: Vec<SearchSource> = consoles
                        .iter()
                        .map(|c| SearchSource {
                            id: format!("console:{}", c.tab_id),
                            text: c.text.clone(),
                        })
                        .collect();
                    sources.extend(files.iter().enumerate().map(|(i, f)| SearchSource {
                        id: format!("file:{i}"),
                        text: f.text.clone(),
                    }));
                    let hits = saveslot_lang::search(
                        &sources,
                        &snapshot,
                        saveslot_lang::sql_dialect(engine),
                        &target,
                        &c2,
                    );
                    (files, hits)
                })
                .await;
            this.update(cx, |d, cx| {
                let (files, hits) = found;
                d.files = files;
                d.groups = hits
                    .iter()
                    .filter_map(|h| {
                        let (label, origin, text) = d.group_for(&h.source)?;
                        let items = occurrences(&text, &h.usages);
                        Some(Group {
                            label,
                            origin,
                            text,
                            items,
                        })
                    })
                    .collect();
                d.busy = false;
                let n: usize = d.groups.iter().map(|g| g.items.len()).sum();
                d.message = Some(format!("{n} usage(s) in {} script(s).", d.groups.len()));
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
        let name = self.new_name.read(cx).value().trim().to_owned();
        let (target, engine) = (self.target.target.clone(), self.engine);
        let sources = self.sources();
        self.busy = true;
        self._task = Some(cx.spawn(async move |this, cx| {
            let n2 = name.clone();
            let plan = cx
                .background_spawn(async move {
                    saveslot_lang::rename_plan(
                        &sources,
                        &snapshot,
                        saveslot_lang::sql_dialect(engine),
                        &target,
                        &n2,
                        &AtomicBool::new(false),
                    )
                })
                .await;
            this.update(cx, |d, cx| {
                d.busy = false;
                match plan {
                    Err(e) => d.message = Some(e.0),
                    Ok(plan) => {
                        d.groups = plan
                            .iter()
                            .filter_map(|(id, edits)| {
                                let (label, origin, text) = d.group_for(id)?;
                                let items = edits
                                    .iter()
                                    .map(|e| {
                                        let (line, column, context) =
                                            saveslot_lang::locate(&text, e.range.start);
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
                                Some(Group {
                                    label,
                                    origin,
                                    text,
                                    items,
                                })
                            })
                            .collect();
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
    fn rewrites(&self) -> Result<Vec<(Origin, String)>, String> {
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
            out.push((g.origin.clone(), text));
        }
        Ok(out)
    }

    /// Change the scripts: the consoles through the workspace, the files all or none.
    fn apply_scripts(&mut self, cx: &mut Context<Self>) {
        let rewrites = match self.rewrites() {
            Ok(r) if !r.is_empty() => r,
            Ok(_) => {
                self.message = Some("Preview a rename and tick something first.".into());
                cx.notify();
                return;
            }
            Err(m) => {
                self.message = Some(m);
                cx.notify();
                return;
            }
        };
        let consoles: Vec<(u64, String)> = rewrites
            .iter()
            .filter_map(|(o, t)| match o {
                Origin::Console(id) => Some((*id, t.clone())),
                Origin::File(_) => None,
            })
            .collect();
        let files: Vec<(ScriptFile, String)> = rewrites
            .iter()
            .filter_map(|(o, t)| match o {
                Origin::File(i) => self.files.get(*i).map(|f| (f.clone(), t.clone())),
                Origin::Console(_) => None,
            })
            .collect();
        // Files first: if they cannot all be written, no console is touched either.
        let (n_files, n_consoles) = (files.len(), consoles.len());
        self.busy = true;
        self._task = Some(cx.spawn(async move |this, cx| {
            let written = if files.is_empty() {
                Ok(())
            } else {
                cx.background_spawn(async move { write_all_or_none(&files) }).await
            };
            this.update(cx, |d, cx| {
                d.busy = false;
                match written {
                    Ok(()) => {
                        if !consoles.is_empty() {
                            cx.emit(UsagesEvent::ApplyToConsoles(consoles));
                        }
                        d.message = Some(format!(
                            "Changed {n_files} file(s) and {n_consoles} console(s). The database has not been renamed yet."
                        ));
                        d.groups.clear();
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
            list = list.child(Label::new(g.label.clone()).font_semibold());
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
                    .gap_2()
                    .child(
                        Checkbox::new(SharedString::from(format!("occ-{gi}-{ii}")))
                            .checked(o.checked)
                            .disabled(o.possible)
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
        let mut col = v_flex()
            .gap_2()
            .p_2()
            .child(Label::new(self.target.label.clone()).font_semibold())
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.folder)))
                    .child(
                        Button::new("usages-search")
                            .small()
                            .label("Search")
                            .disabled(self.busy)
                            .on_click(cx.listener(|d, _, _, cx| d.search(cx))),
                    ),
            );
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
                col = col.child(Label::new("The database will run:").text_color(muted));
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
        if self.read_only {
            col = col.child(
                Label::new("This connection is read-only, so the database cannot be renamed.")
                    .text_color(danger),
            );
        }
        let guard = self.guard(cx);
        let (copy, console, database) =
            (script.clone(), script.clone(), self.target.database.clone());
        let mut footer = h_flex().gap_2().items_center();
        if guard == GuardAction::Confirm {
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
            .child(
                Button::new("usages-rename")
                    .small()
                    .primary()
                    .label("Rename in database")
                    .disabled(!self.can_rename(cx))
                    .on_click(cx.listener(|d, _, window, cx| d.rename_database(window, cx))),
            );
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
