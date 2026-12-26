//! The grants editor (Phase 15p, ADR-076): roles × privileges for a table, view or schema, with
//! grant option and column privileges. The `GRANT`/`REVOKE` statements update as cells change;
//! Execute runs exactly that text through the schema runner, so a failure rolls everything back.

use crate::i18n::t;
use saveslot_core::timing::ActionTag;
use std::time::Instant;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window, div, px,
};
use saveslot_core::{Capabilities, EnvTag, GuardAction, SchemaError, SchemaStatement};
use saveslot_model::DefaultPrivilege;
use saveslot_schema::{
    GrantCell, GrantKind, GrantsEditor, default_privilege_statements, default_privileges_text,
    parse_default_privileges,
};

use crate::notify::{Notice, Severity, notify};
use crate::profile_connections::ProfileConnections;
use crate::schema_run_ui;

pub enum GrantsEvent {
    OpenInConsole { database: String, sql: String },
}

/// What the dialog edits.
#[derive(Clone)]
pub struct GrantsTarget {
    pub database: String,
    pub schema: String,
    /// `None`: the schema itself.
    pub name: Option<String>,
}

enum State {
    Loading,
    Failed(String),
    Ready(Box<GrantsEditor>),
}

pub struct GrantsDialog {
    conns: Entity<ProfileConnections>,
    target: GrantsTarget,
    state: State,
    columns: Entity<InputState>,
    columns_error: Option<String>,
    /// Default privileges of the schema (schema targets only): what the server has, the typed
    /// lines and why they do not parse.
    defaults: Entity<InputState>,
    defaults_original: Vec<DefaultPrivilege>,
    defaults_wanted: Option<Vec<DefaultPrivilege>>,
    defaults_error: Option<String>,
    engine: saveslot_core::EngineKind,
    env: EnvTag,
    read_only: bool,
    confirmed: bool,
    running: bool,
    error: Option<String>,
    _task: Option<Task<()>>,
    _sub: Subscription,
    _dsub: Subscription,
}

impl EventEmitter<GrantsEvent> for GrantsDialog {}

impl GrantsDialog {
    pub fn new(
        conns: Entity<ProfileConnections>,
        target: GrantsTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (env, read_only) = {
            let c = conns.read(cx);
            (c.profile.color, c.profile.read_only)
        };
        let columns = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Column privileges, e.g. alice: SELECT (id, name); bob: UPDATE (name)")
        });
        let sub = cx.subscribe(&columns, |this, input, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let text = input.read(cx).value().replace(';', "\n");
                if let State::Ready(e) = &mut this.state {
                    this.columns_error = e.set_column_text(&text).err().map(|e| e.to_string());
                }
                cx.notify();
            }
        });
        let defaults = cx.new(|cx| InputState::new(window, cx).placeholder("Default privileges, e.g. owner TABLES alice SELECT, INSERT; owner SEQUENCES alice USAGE"));
        let dsub = cx.subscribe(&defaults, |this, input, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let text = input.read(cx).value().replace(';', "\n");
                match parse_default_privileges(&text, Some(&this.target.schema)) {
                    Ok(v) => {
                        this.defaults_wanted = Some(v);
                        this.defaults_error = None;
                    }
                    Err(e) => this.defaults_error = Some(e.to_string()),
                }
                cx.notify();
            }
        });
        let engine = conns.read(cx).session.info().engine;
        let mut this = Self {
            conns,
            target,
            state: State::Loading,
            columns,
            columns_error: None,
            defaults,
            defaults_original: Vec::new(),
            defaults_wanted: None,
            defaults_error: None,
            engine,
            _dsub: dsub,
            env,
            read_only,
            confirmed: false,
            running: false,
            error: None,
            _task: None,
            _sub: sub,
        };
        this.load(window, cx);
        this
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let weak = self.conns.downgrade();
        let t = self.target.clone();
        let handle = window.window_handle();
        self._task = Some(cx.spawn(async move |this, cx| {
            let res: Result<(GrantsEditor, Vec<DefaultPrivilege>), String> = async {
                let text = |e| crate::grid::error_text(&e);
                let tag = ActionTag::new(t!("action-read-grants"));
                let s = ProfileConnections::session_in(&weak, cx, &t.database, &tag)
                    .await
                    .map_err(text)?;
                let caps = s.info().capabilities;
                let columns = caps.contains(Capabilities::COLUMN_PRIVILEGES);
                let grants = s
                    .object_grants(&t.schema, t.name.as_deref(), columns)
                    .await
                    .map_err(text)?;
                let roles = s
                    .list_roles()
                    .await
                    .map_err(text)?
                    .into_iter()
                    .map(|r| r.name)
                    .collect();
                let info = s.info();
                let hosts = caps.contains(Capabilities::ACCOUNTS_WITH_HOSTS);
                // How a MySQL database grant is written depends on what the server holds.
                let form = if hosts && t.name.is_none() {
                    Some(s.schema_grant_form(&t.schema).await.map_err(text)?)
                } else {
                    None
                };
                let kind = if t.name.is_some() {
                    GrantKind::Relation
                } else {
                    GrantKind::Schema
                };
                let defaults = if t.name.is_none() && !hosts {
                    s.list_default_privileges()
                        .await
                        .map_err(text)?
                        .into_iter()
                        .filter(|d| d.schema.as_deref() == Some(t.schema.as_str()))
                        .collect()
                } else {
                    Vec::new()
                };
                GrantsEditor::new(
                    s.info().engine,
                    kind,
                    &t.schema,
                    t.name.as_deref(),
                    grants,
                    roles,
                    columns,
                )
                .map(|e| {
                    let mode = info.mysql.as_ref().map_or("", |m| m.sql_mode.as_str());
                    let e = match hosts {
                        true => e.with_dialect(saveslot_core::mysql::dialect_for_server(
                            info.engine,
                            mode,
                        )),
                        false => e,
                    };
                    let e = match form {
                        Some(f) => e.with_schema_form(f.escape, f.literal_for),
                        None => e,
                    };
                    (e, defaults)
                })
                .map_err(|e| e.to_string())
            }
            .await;
            let _ = handle;
            this.update(cx, |d, cx| {
                d.state = match res {
                    Ok((e, defaults)) => {
                        d.defaults_original = defaults;
                        State::Ready(Box::new(e))
                    }
                    Err(m) => State::Failed(m),
                };
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn statements(&self) -> Option<Result<Vec<SchemaStatement>, String>> {
        let State::Ready(e) = &self.state else {
            return None;
        };
        Some(e.statements().map_err(|e| e.to_string()).and_then(|mut s| {
            if let Some(wanted) = &self.defaults_wanted {
                s.extend(
                    default_privilege_statements(self.engine, &self.defaults_original, wanted)
                        .map_err(|e| e.to_string())?,
                );
            }
            Ok(s)
        }))
    }

    fn guard(&self, cx: &gpui_kit::App) -> GuardAction {
        let st = self.statements().and_then(Result::ok);
        schema_run_ui::guard(self.env, st.as_deref(), cx)
    }

    fn can_run(&self, cx: &gpui_kit::App) -> bool {
        let guard = self.guard(cx);
        self.statements()
            .and_then(Result::ok)
            .is_some_and(|s| !s.is_empty())
            && self.columns_error.is_none()
            && self.defaults_error.is_none()
            && !self.running
            && !self.read_only
            && guard != GuardAction::Block
            && (guard == GuardAction::Allow || self.confirmed)
    }

    fn execute(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_run(cx) {
            return;
        }
        let Some(Ok(statements)) = self.statements() else {
            return;
        };
        self.running = true;
        self.error = None;
        let conns = self.conns.clone();
        let weak = conns.downgrade();
        let t = self.target.clone();
        let handle = window.window_handle();
        let sql = statements
            .iter()
            .map(|s| s.sql.as_str())
            .collect::<Vec<_>>()
            .join(";\n");
        cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let res = async {
                let tag = ActionTag::new(t!("action-run-change"));
                let s = ProfileConnections::session_in(&weak, cx, &t.database, &tag)
                    .await
                    .map_err(|e| SchemaError::Session(e.to_string()))?;
                s.run_schema(statements).await
            }
            .await;
            let duration = started.elapsed();
            let schemas = [t.schema.clone()];
            cx.update(|cx| {
                schema_run_ui::record(&conns, &t.database, Some(&schemas), sql, duration, &res, cx)
            });
            match res {
                Ok(_) => {
                    handle
                        .update(cx, |_, window, cx| {
                            window.close_dialog(cx);
                            notify(
                                window,
                                cx,
                                Notice::new(
                                    Severity::Success,
                                    "Privileges changed",
                                    t.name.clone().unwrap_or(t.schema.clone()),
                                ),
                            );
                        })
                        .ok();
                }
                Err(e) => {
                    let text = match &e {
                        SchemaError::Db { .. } | SchemaError::Ambiguous { .. } => {
                            schema_run_ui::failure_text(&e)
                        }
                        _ => e.to_string(),
                    };
                    this.update(cx, |d, cx| {
                        d.running = false;
                        d.error = Some(text);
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
    pub fn loaded_for_test(&self) -> bool {
        matches!(self.state, State::Ready(_) | State::Failed(_))
    }

    #[cfg(test)]
    pub fn failure_for_test(&self) -> Option<&str> {
        match &self.state {
            State::Failed(m) => Some(m),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn cycle_for_test(&mut self, role: &str, privilege: &str, cx: &mut Context<Self>) {
        if let State::Ready(e) = &mut self.state {
            e.cycle(role, privilege);
        }
        cx.notify();
    }

    #[cfg(test)]
    pub fn set_defaults_for_test(&mut self, text: &str, cx: &mut Context<Self>) {
        match parse_default_privileges(text, Some(&self.target.schema)) {
            Ok(v) => self.defaults_wanted = Some(v),
            Err(e) => self.defaults_error = Some(e.to_string()),
        }
        cx.notify();
    }

    #[cfg(test)]
    pub fn confirm_for_test(&mut self) {
        self.confirmed = true;
    }

    #[cfg(test)]
    pub fn can_run_for_test(&self, cx: &gpui_kit::App) -> bool {
        self.can_run(cx)
    }

    #[cfg(test)]
    pub fn execute_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.execute(window, cx)
    }

    #[cfg(test)]
    pub fn error_for_test(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

impl Render for GrantsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger, border) = {
            let t = cx.theme();
            (t.muted_foreground, t.danger, t.border)
        };
        let title = match &self.target.name {
            Some(n) => format!("{}.{n}", self.target.schema),
            None => format!("schema {}", self.target.schema),
        };
        let editor = match &self.state {
            State::Loading => {
                return v_flex()
                    .p_2()
                    .child(Label::new("Reading privileges…").text_color(muted));
            }
            State::Failed(m) => {
                return v_flex()
                    .p_2()
                    .child(Label::new(m.clone()).text_color(danger));
            }
            State::Ready(e) => e,
        };
        let privileges = editor.privileges();
        // MySQL has many more privilege columns.
        let width = px(if privileges.len() > 8 { 72. } else { 84. });
        let mut head = h_flex().gap_1().child(
            div()
                .w(px(160.))
                .child(Label::new("Role").text_color(muted)),
        );
        for p in privileges {
            head = head.child(
                div().w(width).child(
                    crate::ui::named_label(*p)
                        .text_color(muted)
                        .text_size(px(11.)),
                ),
            );
        }
        let mut grid = v_flex()
            .id("grants-grid")
            .max_h(px(300.))
            .overflow_scroll()
            .gap_1()
            .child(head);
        for role in editor.roles() {
            let mut row = h_flex()
                .id(SharedString::from(format!("role-{role}")))
                .gap_1()
                .h(px(26.))
                .border_b_1()
                .border_color(border)
                .child(div().w(px(160.)).child(Label::new(role.clone())));
            for p in privileges {
                let label = match editor.cell(role, p) {
                    GrantCell::None => "·",
                    GrantCell::Granted => "✓",
                    GrantCell::WithGrantOption => "✓ + option",
                };
                let (r, pr) = (role.clone(), (*p).to_owned());
                row = row.child(
                    div().w(width).child(
                        Button::new(SharedString::from(format!("grant-{role}-{p}")))
                            .small()
                            .ghost()
                            .label(label)
                            .disabled(self.read_only)
                            .on_click(cx.listener(move |d, _, _, cx| {
                                if let State::Ready(e) = &mut d.state {
                                    e.cycle(&r, &pr);
                                }
                                cx.notify();
                            })),
                    ),
                );
            }
            grid = grid.child(row);
        }
        let statements = editor.statements();
        let mut col = v_flex()
            .gap_2()
            .p_2()
            .child(Label::new(title))
            .child(
                Label::new("Click a cell: granted, granted with grant option, none.")
                    .text_color(muted),
            )
            .child(grid);
        if editor.has_column_privileges() {
            col = col.child(div().w_full().child(Input::new(&self.columns)));
            if let Some(e) = &self.columns_error {
                col = col.child(Label::new(e.clone()).text_color(danger));
            }
        }
        if self
            .engine
            .capabilities()
            .contains(Capabilities::IMPLICIT_COMMIT_DDL)
        {
            col = col.child(
                Label::new(
                    "Each statement takes effect at once: if one fails, the ones before it stay.",
                )
                .text_color(muted),
            );
        }
        if editor.has_default_privileges() {
            if self.defaults.read(cx).value().is_empty() && !self.defaults_original.is_empty() {
                let text = default_privileges_text(&self.defaults_original).replace('\n', "; ");
                let input = self.defaults.clone();
                window.defer(cx, move |window, cx| {
                    input.update(cx, |i, cx| i.set_value(text, window, cx));
                });
            }
            col = col
                .child(
                    Label::new("Default privileges of objects created later in this schema:")
                        .text_color(muted),
                )
                .child(div().w_full().child(Input::new(&self.defaults)));
            if let Some(e) = &self.defaults_error {
                col = col.child(Label::new(e.clone()).text_color(danger));
            }
        }
        col = col.child(Label::new("These statements will run:").text_color(muted));
        let script = match &statements {
            Ok(s) if s.is_empty() => {
                col = col.child(Label::new("No changes yet.").text_color(muted));
                String::new()
            }
            Ok(s) => {
                for (n, st) in s.iter().enumerate() {
                    col = col.child(Label::new(st.sql.clone()).id(("statement", n)));
                }
                schema_run_ui::script_text(s)
            }
            Err(e) => {
                col = col.child(Label::new(e.to_string()).text_color(danger));
                String::new()
            }
        };
        if self.read_only {
            col = col.child(
                Label::new("This connection is read-only, so privileges cannot be changed.")
                    .text_color(danger),
            );
        }
        if let Some(e) = &self.error {
            col = col.child(Label::new(e.clone()).text_color(danger));
        }
        let guard = self.guard(cx);
        let (copy, console, database) =
            (script.clone(), script.clone(), self.target.database.clone());
        let mut footer = h_flex().gap_2().items_center();
        if guard == GuardAction::Confirm {
            footer = footer.child(
                Checkbox::new("grants-confirm")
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
                Button::new("grants-copy")
                    .small()
                    .label("Copy SQL")
                    .disabled(script.is_empty())
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                    }),
            )
            .child(
                Button::new("grants-console")
                    .small()
                    .label("Open in console")
                    .disabled(script.is_empty())
                    .on_click(cx.listener(move |_, _, window, cx| {
                        cx.emit(GrantsEvent::OpenInConsole {
                            database: database.clone(),
                            sql: console.clone(),
                        });
                        window.close_dialog(cx);
                    })),
            )
            .child(
                Button::new("grants-run")
                    .small()
                    .primary()
                    .label("Execute")
                    .disabled(!self.can_run(cx))
                    .on_click(cx.listener(|d, _, window, cx| d.execute(window, cx))),
            );
        col.child(footer)
    }
}

pub fn open_grants_dialog(
    conns: Entity<ProfileConnections>,
    target: GrantsTarget,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Entity<GrantsDialog> {
    let dialog = cx.new(|cx| GrantsDialog::new(conns, target, window, cx));
    let d2 = dialog.clone();
    window.open_dialog(cx, move |d, _, _| {
        d.title("Grants").width(px(920.)).child(d2.clone())
    });
    dialog
}
