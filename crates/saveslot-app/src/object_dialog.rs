//! The create and modify dialogs of everything that is not a table or a routine (Phase 14k): a
//! form whose edits `saveslot_schema::ObjectDraft` turns into statements. What the preview shows
//! is what runs. An object that changed on the server while the form was open is not touched.
//! Read-only connections cannot run; production ones need the confirmation box.

use crate::i18n::t;
use saveslot_core::timing::ActionTag;
use std::time::Duration;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use saveslot_core::{
    Capabilities, EnvTag, ExecOptions, GuardAction, SchemaError, SchemaStatement, StatementOutcome,
};
use saveslot_model::{Body, Level, ObjectKind, SchemaModel, TypeShape};
use saveslot_pg::SessionHandle;
use saveslot_schema::{
    DraftContext, DraftKind, FieldValue, FormField, ObjectDraft, Role, RoleDraft, columns_probe,
};

use crate::notify::{Notice, Severity, notify};
use crate::profile_connections::{ProfileConnections, ProfileEvent};
use crate::schema_run_ui;
use crate::state::AppState;

/// What the dialog is opened for.
#[derive(Debug, Clone)]
pub enum ObjectTarget {
    /// A new object in `schema` (ignored for a new schema).
    New {
        database: String,
        schema: String,
        kind: DraftKind,
    },
    /// The object `name` of `schema`; for an index, `table` is the table it is on. For a schema,
    /// `kind` is `None`.
    Modify {
        database: String,
        schema: String,
        name: String,
        kind: Option<ObjectKind>,
        table: Option<String>,
    },
    Roles {
        database: String,
    },
}

impl ObjectTarget {
    fn database(&self) -> &str {
        match self {
            ObjectTarget::New { database, .. }
            | ObjectTarget::Modify { database, .. }
            | ObjectTarget::Roles { database } => database,
        }
    }

    /// Whether this changes something that exists, which waits for pending edits.
    pub fn modifies(&self) -> bool {
        matches!(self, ObjectTarget::Modify { .. })
    }
}

#[derive(Clone)]
enum Draft {
    Object(Box<ObjectDraft>),
    Role(RoleDraft),
}

impl Draft {
    fn fields(&self) -> &[FormField] {
        match self {
            Draft::Object(d) => d.fields(),
            Draft::Role(d) => d.fields(),
        }
    }

    fn set(&mut self, at: usize, value: &str) {
        match self {
            Draft::Object(d) => d.set(at, value),
            Draft::Role(d) => d.set(at, value),
        }
    }

    fn statements(&self) -> Result<Vec<SchemaStatement>, String> {
        match self {
            Draft::Object(d) => d.statements(),
            Draft::Role(d) => d.statements(),
        }
        .map_err(|e| e.to_string())
    }

    /// The schema to read again afterwards; `None` for the whole database.
    fn schema(&self) -> Option<String> {
        match self {
            Draft::Object(d) if *d.kind() != DraftKind::Schema => Some(d.schema_name().to_owned()),
            _ => None,
        }
    }

    fn done(&self) -> String {
        match self {
            Draft::Object(d) => {
                let verb = if d.is_new() { "created" } else { "changed" };
                format!("The {} was {verb}.", d.kind().label())
            }
            Draft::Role(d) => {
                let verb = if d.is_new() { "created" } else { "changed" };
                format!("The role was {verb}.")
            }
        }
    }
}

struct Ready {
    session: SessionHandle,
    draft: Draft,
    preview: Result<Vec<SchemaStatement>, String>,
}

enum State {
    Loading,
    Ready(Box<Ready>),
    Failed(String),
}

/// The input of one field, when it is typed.
enum FieldInput {
    None,
    Line(Entity<InputState>),
    Text(Entity<EditorState>),
}

/// The columns a view's query returns, or why they cannot be told.
type Columns = Result<Vec<String>, String>;

pub struct ObjectDialog {
    conns: Entity<ProfileConnections>,
    target: ObjectTarget,
    state: State,
    inputs: Vec<FieldInput>,
    input_events: Vec<Option<Subscription>>,
    columns: Option<Columns>,
    env: EnvTag,
    read_only: bool,
    confirmed: bool,
    running: bool,
    error: Option<String>,
}

fn kind_of(schema: &SchemaModel, kind: ObjectKind, name: &str) -> Result<DraftKind, String> {
    Ok(match kind {
        ObjectKind::View => DraftKind::View,
        ObjectKind::MaterializedView => DraftKind::MaterializedView,
        ObjectKind::Sequence => DraftKind::Sequence,
        ObjectKind::Extension => DraftKind::Extension,
        ObjectKind::Domain => DraftKind::Domain,
        ObjectKind::Type => {
            let shape = schema.objects.iter().find_map(|o| match &o.body {
                Body::Type(t) if o.meta.name == name => Some(&t.shape),
                _ => None,
            });
            match shape {
                Some(TypeShape::Enum(_)) => DraftKind::Enum,
                Some(TypeShape::Composite(_)) => DraftKind::Composite,
                _ => return Err("Only enum and composite types can be changed here.".into()),
            }
        }
        other => return Err(format!("A {} cannot be changed here.", other.label())),
    })
}

/// Read what the form is filled from.
async fn load(
    conns: &gpui_kit::WeakEntity<ProfileConnections>,
    cx: &mut gpui_kit::AsyncApp,
    target: &ObjectTarget,
) -> Result<(SessionHandle, Draft), String> {
    let text = |e| crate::grid::error_text(&e);
    let tag = ActionTag::new(t!("action-open-editor"));
    // The dialog keeps the untagged handle: later clicks (Show columns, Run) are actions of their own.
    let kept = ProfileConnections::session_for_in(conns, cx, target.database(), Some(&tag))
        .await
        .map_err(text)?;
    let session = kept.in_action(&tag);
    let engine = session.info().engine;
    let caps = session.info().capabilities;
    let (database, schema, kind, name, object) = match target {
        ObjectTarget::Roles { .. } => {
            let roles = session.roles().await.map_err(text)?;
            let existing = roles
                .into_iter()
                .map(|r| Role {
                    name: r.name,
                    login: r.login,
                    superuser: r.superuser,
                    create_database: r.create_database,
                    create_role: r.create_role,
                    replication: r.replication,
                    bypass_rls: r.bypass_rls,
                    connection_limit: r.connection_limit,
                    valid_until: r.valid_until,
                    member_of: r.member_of,
                    set_password: false,
                })
                .collect();
            return Ok((kept, Draft::Role(RoleDraft::new(engine, existing))));
        }
        ObjectTarget::New {
            database,
            schema,
            kind,
        } => (database, schema, Some(kind.clone()), None, None),
        ObjectTarget::Modify {
            database,
            schema,
            name,
            kind,
            table,
        } => {
            let draft_kind = match (table, kind) {
                (Some(table), _) => Some(DraftKind::Index {
                    table: table.clone(),
                }),
                (None, None) => Some(DraftKind::Schema),
                (None, Some(_)) => None,
            };
            (database, schema, draft_kind, Some(name), *kind)
        }
    };
    let new_schema = kind == Some(DraftKind::Schema) && name.is_none();
    let read = if new_schema {
        SchemaModel {
            name: String::new(),
            owner: None,
            grants: Vec::new(),
            level: Level::Sources,
            introspected_at: 0,
            fingerprint: None,
            objects: Vec::new(),
            dependencies: Vec::new(),
            below: None,
        }
    } else {
        ProfileConnections::read_table_schema(conns, cx, database, schema, &tag)
            .await
            .map_err(text)?
            .1
    };
    let kind = match (kind, object, name) {
        (Some(kind), ..) => kind,
        (None, Some(object), Some(name)) => kind_of(&read, object, name)?,
        _ => return Err("This cannot be changed here.".into()),
    };
    let extensions = if kind == DraftKind::Extension {
        session.available_extensions().await.map_err(text)?
    } else {
        Vec::new()
    };
    let context = DraftContext {
        extensions,
        concurrent_index: caps.contains(Capabilities::CONCURRENT_INDEX),
        fixed_indexed_types: !caps.contains(Capabilities::RETYPE_INDEXED_COLUMN),
    };
    let draft = match name {
        Some(name) => ObjectDraft::modify(engine, database, read, kind, name, context)
            .map_err(|e| e.to_string())?,
        None => ObjectDraft::create(engine, database, read, kind, context),
    };
    Ok((kept, Draft::Object(Box::new(draft))))
}

impl ObjectDialog {
    pub fn new(
        conns: Entity<ProfileConnections>,
        target: ObjectTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (env, read_only) = {
            let c = conns.read(cx);
            (c.profile.color, c.session.info().read_only)
        };
        let weak = conns.downgrade();
        let wanted = target.clone();
        cx.spawn_in(window, async move |this, cx| {
            let loaded = load(&weak, cx, &wanted).await;
            this.update_in(cx, |t, window, cx| {
                t.state = match loaded {
                    Ok((session, draft)) => State::Ready(Box::new(Ready {
                        session,
                        preview: draft.statements(),
                        draft,
                    })),
                    Err(e) => State::Failed(e),
                };
                t.rebuild_inputs(window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self {
            conns,
            target,
            state: State::Loading,
            inputs: Vec::new(),
            input_events: Vec::new(),
            columns: None,
            env,
            read_only,
            confirmed: false,
            running: false,
            error: None,
        }
    }

    fn rebuild_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let State::Ready(r) = &self.state else {
            return;
        };
        let fields = r.draft.fields().to_vec();
        (self.inputs, self.input_events) = fields
            .iter()
            .enumerate()
            .map(|(at, field)| match &field.value {
                _ if field.locked => (FieldInput::None, None),
                FieldValue::Line(value) | FieldValue::Secret(value) => {
                    let (value, hint) = (value.clone(), field.hint);
                    let secret = matches!(field.value, FieldValue::Secret(_));
                    let input = cx.new(|cx| {
                        InputState::new(window, cx)
                            .default_value(value)
                            .placeholder(hint)
                            .masked(secret)
                    });
                    let events = cx.subscribe_in(&input, window, move |t, i, ev, _, cx| {
                        if matches!(ev, InputEvent::Change) {
                            let value = i.read(cx).value().to_string();
                            t.set(at, &value, cx);
                        }
                    });
                    (FieldInput::Line(input), Some(events))
                }
                FieldValue::Text(value) => {
                    let value = value.clone();
                    let editor = cx.new(|cx| {
                        EditorState::new(window, cx)
                            .language("sql")
                            .default_value(value)
                    });
                    let events = cx.subscribe_in(&editor, window, move |t, e, ev, _, cx| {
                        if matches!(ev, InputEvent::Change) {
                            let value = e.read(cx).value().to_string();
                            t.set(at, &value, cx);
                        }
                    });
                    (FieldInput::Text(editor), Some(events))
                }
                _ => (FieldInput::None, None),
            })
            .unzip();
    }

    fn set(&mut self, at: usize, value: &str, cx: &mut Context<Self>) {
        if let State::Ready(r) = &mut self.state {
            r.draft.set(at, value);
            r.preview = r.draft.statements();
            self.error = None;
            self.columns = None;
            // What was confirmed is not what would run now.
            self.confirmed = false;
            cx.notify();
        }
    }

    /// A choice may change which fields there are (another role).
    fn choose(&mut self, at: usize, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.set(at, value, cx);
        self.rebuild_inputs(window, cx);
    }

    fn statements(&self) -> Option<&[SchemaStatement]> {
        match &self.state {
            State::Ready(r) => r.preview.as_deref().ok(),
            _ => None,
        }
    }

    fn guard(&self, cx: &gpui_kit::App) -> GuardAction {
        schema_run_ui::guard(self.env, self.statements(), cx)
    }

    fn can_run(&self, cx: &gpui_kit::App) -> bool {
        let guard = self.guard(cx);
        self.statements().is_some_and(|s| !s.is_empty())
            && !self.running
            && !self.read_only
            && guard != GuardAction::Block
            && (guard == GuardAction::Allow || self.confirmed)
    }

    fn execute(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_run(cx) {
            return;
        }
        let State::Ready(r) = &self.state else {
            return;
        };
        let Ok(statements) = r.preview.clone() else {
            return;
        };
        let tag = ActionTag::new(t!("action-run-change"));
        let (session, draft) = (r.session.in_action(&tag), r.draft.clone());
        self.running = true;
        self.error = None;
        let conns = self.conns.clone();
        let weak = conns.downgrade();
        let database = self.target.database().to_owned();
        let handle = window.window_handle();
        // Detached: the refresh and the history line must happen even if the dialog is closed.
        cx.spawn(async move |this, cx| {
            let stale = match &draft {
                Draft::Object(d) if !d.is_new() => {
                    // A schema's own draft reads itself; everything else its schema.
                    ProfileConnections::read_table_schema(
                        &weak,
                        cx,
                        &database,
                        d.schema_name(),
                        &tag,
                    )
                    .await
                    .map_err(|e| crate::grid::error_text(&e))
                    .and_then(|(_, fresh)| {
                        if d.changed_on_server(&fresh) {
                            Err("It changed on the server while this was open, so nothing \
                                     was run. Close this and open it again."
                                .into())
                        } else {
                            Ok(())
                        }
                    })
                }
                _ => Ok(()),
            };
            if let Err(message) = stale {
                this.update(cx, |t, cx| {
                    t.running = false;
                    t.error = Some(message);
                    cx.notify();
                })
                .ok();
                return;
            }
            let started = std::time::Instant::now();
            let sql = statements
                .iter()
                .map(|s| s.sql.as_str())
                .collect::<Vec<_>>()
                .join(";\n");
            // A role's password goes into the statement only now; the preview, the history
            // line and every message keep the masked text (ADR-076). PostgreSQL is sent a
            // SCRAM verifier computed here; MySQL and MariaDB take the password itself.
            let secret = match &draft {
                Draft::Role(d) => d.password().map(|p| secret_clause(&session, p)),
                _ => None,
            };
            let statements = match &secret {
                Some(s) => statements
                    .into_iter()
                    .map(|mut statement| {
                        statement.sql = statement.sql.replace(s.mask, &s.clause);
                        statement
                    })
                    .collect(),
                None => statements,
            };
            let mut res = session.run_schema(statements).await;
            if let Some(s) = &secret {
                for hidden in &s.hidden {
                    res = res.map_err(|e| e.scrubbed(hidden));
                }
            }
            let duration = started.elapsed();
            let schema = draft.schema();
            cx.update(|cx| {
                schema_run_ui::record(
                    &conns,
                    &database,
                    schema.as_ref().map(std::slice::from_ref),
                    sql,
                    duration,
                    &res,
                    cx,
                );
            });
            match res {
                Ok(_) => {
                    let done = draft.done();
                    handle
                        .update(cx, |_, window, cx| {
                            window.close_dialog(cx);
                            notify(window, cx, Notice::new(Severity::Success, "Done", done));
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
                    this.update(cx, |t, cx| {
                        t.running = false;
                        t.error = Some(text);
                        cx.notify();
                    })
                    .ok();
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        let State::Ready(r) = &self.state else {
            return;
        };
        let (session, rt) = (r.session.clone(), cx.global::<AppState>().runtime.clone());
        cx.spawn(async move |_, _| {
            let _ = session
                .cancel_until_idle(&rt, Duration::from_secs(15))
                .await;
        })
        .detach();
    }

    /// Ask the server which columns the view's query returns, without reading any row.
    fn show_columns(&mut self, cx: &mut Context<Self>) {
        let State::Ready(r) = &self.state else {
            return;
        };
        let definition = r.draft.fields().iter().find_map(|f| match &f.value {
            FieldValue::Text(t) => Some(t.clone()),
            _ => None,
        });
        let Some(definition) = definition else {
            return;
        };
        let session = r
            .session
            .in_action(&ActionTag::new(t!("action-read-columns")));
        let probe = match columns_probe(session.info().engine, &definition) {
            Ok(probe) => probe,
            Err(e) => {
                self.columns = Some(Err(e.to_string()));
                cx.notify();
                return;
            }
        };
        cx.spawn(async move |this, cx| {
            let columns = match session.execute(&probe, ExecOptions::default()).await {
                Ok(result) => match result.outcome {
                    StatementOutcome::Rows(rows) => {
                        Ok(rows.columns.iter().map(|c| c.name.clone()).collect())
                    }
                    StatementOutcome::Error(e) => Err(e.message),
                    _ => Err("The query returns no columns.".into()),
                },
                Err(e) => Err(crate::grid::error_text(&e)),
            };
            this.update(cx, |t, cx| {
                t.columns = Some(columns);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_in_console(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let database = self.target.database().to_owned();
        let sql = schema_run_ui::script_text(self.statements().unwrap_or_default());
        self.conns.update(cx, |_, cx| {
            cx.emit(ProfileEvent::OpenSql { database, sql });
        });
        window.close_dialog(cx);
    }

    fn field(&self, at: usize, field: &FormField, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = ("object-field", at);
        let muted = cx.theme().muted_foreground;
        let label = Label::new(field.label).text_color(muted);
        let control: gpui_kit::AnyElement = match (&field.value, self.inputs.get(at)) {
            (FieldValue::Flag(on), _) => {
                return h_flex().id(id).child(
                    Checkbox::new(SharedString::from(field.label))
                        .label(field.label)
                        .checked(*on)
                        .on_click(cx.listener(move |this, v: &bool, _, cx| {
                            this.set(at, if *v { "true" } else { "false" }, cx)
                        })),
                );
            }
            (FieldValue::Choice { value, options }, _) if !field.locked => {
                let mut row = h_flex().gap_1().flex_wrap();
                for (n, option) in options.iter().enumerate() {
                    let chosen = option.clone();
                    row = row.child(
                        Button::new((SharedString::from(field.label), n))
                            .small()
                            .ghost()
                            .selected(option == value)
                            .label(option.clone())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.choose(at, &chosen, window, cx)
                            })),
                    );
                }
                div()
                    .id(SharedString::from(format!("choices-{at}")))
                    .max_h(px(96.))
                    .overflow_y_scroll()
                    .child(row)
                    .into_any_element()
            }
            (_, Some(FieldInput::Line(input))) => div()
                .w(px(460.))
                .child(Input::new(input).small())
                .into_any_element(),
            (_, Some(FieldInput::Text(editor))) => div()
                .h(px(130.))
                .child(Editor::new(editor).h(gpui_kit::relative(1.)))
                .into_any_element(),
            (FieldValue::Secret(_), _) => Label::new("••••••••").into_any_element(),
            (
                FieldValue::Line(v) | FieldValue::Text(v) | FieldValue::Choice { value: v, .. },
                _,
            ) => Label::new(v.clone()).into_any_element(),
        };
        v_flex().id(id).gap_1().child(label).child(control)
    }

    fn preview(&self, r: &Ready, cx: &mut Context<Self>) -> gpui_kit::Div {
        let muted = cx.theme().muted_foreground;
        let warning = cx.theme().warning;
        let danger = cx.theme().danger;
        let mut col = v_flex().gap_1();
        let statements = match &r.preview {
            Err(why) => return col.child(Label::new(why.clone()).text_color(danger)),
            Ok(s) if s.is_empty() => {
                return col.child(Label::new("No changes yet.").text_color(muted));
            }
            Ok(s) => s,
        };
        if let Some(notice) =
            saveslot_core::partial_failure_notice(statements, r.session.info().capabilities)
        {
            col = col.child(Label::new(notice).text_color(warning));
        }
        if statements
            .iter()
            .any(|s| s.placement == saveslot_core::Placement::Alone)
        {
            col = col.child(
                Label::new(
                    "This runs on its own, outside a transaction. If it fails, the server can \
                     leave an invalid index behind that has to be dropped.",
                )
                .text_color(warning),
            );
        }
        col = col.child(Label::new("These statements will run:").text_color(muted));
        let mut list = v_flex().gap_1();
        for (n, s) in statements.iter().enumerate() {
            list = list.child(Label::new(s.sql.clone()).id(("statement", n)));
            if let Some(why) = &s.destructive {
                list = list.child(
                    Label::new(format!("Careful: {why}."))
                        .id(("statement-warning", n))
                        .text_color(warning),
                );
            }
        }
        col.child(
            div()
                .id("object-preview")
                .max_h(px(180.))
                .overflow_y_scroll()
                .child(list),
        )
    }

    fn form(&self, r: &Ready, cx: &mut Context<Self>) -> gpui_kit::Div {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let fields = r.draft.fields().to_vec();
        let mut col = v_flex().gap_2();
        if let Some(schema) = r.draft.schema() {
            col = col.child(Label::new(format!("In schema {schema}")).text_color(muted));
        }
        for (at, field) in fields.iter().enumerate() {
            col = col.child(self.field(at, field, cx));
        }
        let view = matches!(&r.draft, Draft::Object(d)
            if matches!(d.kind(), DraftKind::View | DraftKind::MaterializedView));
        if view {
            col = col.child(
                h_flex().child(
                    Button::new("object-columns")
                        .small()
                        .label("Show columns")
                        .on_click(cx.listener(|this, _, _, cx| this.show_columns(cx))),
                ),
            );
            col = match &self.columns {
                Some(Ok(columns)) => {
                    col.child(Label::new(format!("Columns: {}", columns.join(", "))))
                }
                Some(Err(e)) => col.child(Label::new(e.clone()).text_color(danger)),
                None => col,
            };
        }
        col.child(self.preview(r, cx))
    }

    #[cfg(test)]
    pub fn preview_for_test(&self) -> Option<Result<Vec<String>, String>> {
        let State::Ready(r) = &self.state else {
            return None;
        };
        Some(
            r.preview
                .clone()
                .map(|s| s.into_iter().map(|s| s.sql).collect()),
        )
    }

    /// Set the field labelled `label`, the way typing or picking it does.
    #[cfg(test)]
    pub fn set_for_test(
        &mut self,
        label: &str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let State::Ready(r) = &self.state else {
            panic!("not loaded");
        };
        let at = r
            .draft
            .fields()
            .iter()
            .position(|f| f.label == label)
            .unwrap_or_else(|| panic!("no field {label}"));
        self.choose(at, value, window, cx);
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
        self.execute(window, cx);
    }

    #[cfg(test)]
    pub fn error_for_test(&self) -> Option<String> {
        match &self.state {
            State::Failed(e) => Some(e.clone()),
            _ => self.error.clone(),
        }
    }

    #[cfg(test)]
    pub fn columns_for_test(&mut self, cx: &mut Context<Self>) {
        self.show_columns(cx);
    }

    #[cfg(test)]
    pub fn shown_columns_for_test(&self) -> Option<Columns> {
        self.columns.clone()
    }
}

impl Render for ObjectDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let mut col = v_flex().gap_2().p_2();
        col = match &self.state {
            State::Loading => col.child(Label::new("Reading the schema…").text_color(muted)),
            State::Failed(e) => col.child(Label::new(e.clone()).text_color(danger)),
            State::Ready(r) => col.child(
                div()
                    .id("object-form")
                    .max_h(px(520.))
                    .overflow_y_scroll()
                    .child(self.form(r, cx)),
            ),
        };
        let guard = self.guard(cx);
        if self.read_only {
            col = col.child(
                Label::new("This connection is read-only, so nothing can be run.")
                    .text_color(danger),
            );
        }
        if guard == GuardAction::Block {
            col = col.child(
                Label::new(
                    "The guard rules block this change on this connection. See [guard] in \
                     settings.toml.",
                )
                .text_color(danger),
            );
        }
        if let Some(e) = &self.error {
            col = col.child(Label::new(e.clone()).text_color(danger));
        }
        let empty = self.statements().is_none_or(<[_]>::is_empty);
        let text = schema_run_ui::script_text(self.statements().unwrap_or_default());
        let footer = h_flex()
            .gap_2()
            .items_center()
            .when(guard == GuardAction::Confirm, |f| {
                f.child(
                    Checkbox::new("confirm-object")
                        .label(if self.env == EnvTag::Prod {
                            "I'm changing PROD"
                        } else {
                            "Yes, change the schema"
                        })
                        .checked(self.confirmed)
                        .on_click(cx.listener(|this, v: &bool, _, cx| {
                            this.confirmed = *v;
                            cx.notify();
                        })),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("object-copy")
                    .small()
                    .label("Copy SQL")
                    .disabled(empty)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    }),
            )
            .child(
                Button::new("object-console")
                    .small()
                    .label("Open in console")
                    .disabled(empty)
                    .on_click(cx.listener(|this, _, window, cx| this.open_in_console(window, cx))),
            );
        let footer = if self.running {
            footer.child(
                Button::new("object-stop")
                    .small()
                    .label("Stop")
                    .with_variant(crate::ui::destructive(cx))
                    .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
            )
        } else {
            footer.child(
                Button::new("object-cancel")
                    .small()
                    .label("Cancel")
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
        };
        col.child(
            footer.child(
                Button::new("object-run")
                    .small()
                    .primary()
                    .label("Execute")
                    .disabled(!self.can_run(cx))
                    .on_click(cx.listener(|this, _, window, cx| this.execute(window, cx))),
            ),
        )
    }
}

/// Open the dialog for `target`.
pub fn open_object_dialog(
    conns: Entity<ProfileConnections>,
    target: ObjectTarget,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) {
    let title = match &target {
        ObjectTarget::New { kind, .. } => format!("New {}", kind.label()),
        ObjectTarget::Modify { name, .. } => format!("Modify {name}"),
        ObjectTarget::Roles { .. } => "Roles".to_owned(),
    };
    let dialog = cx.new(|cx| ObjectDialog::new(conns, target, window, cx));
    window.open_dialog(cx, move |d, _, _| {
        d.title(title.clone()).width(px(760.)).child(dialog.clone())
    });
}

/// The text that replaces a statement's masked password, and what no message may repeat.
struct SecretClause {
    mask: &'static str,
    clause: String,
    hidden: Vec<String>,
}

fn secret_clause(session: &SessionHandle, password: &str) -> SecretClause {
    let info = session.info();
    if info
        .capabilities
        .contains(Capabilities::ACCOUNTS_WITH_HOSTS)
    {
        let mode = info.mysql.as_ref().map_or("", |m| m.sql_mode.as_str());
        let literal = saveslot_core::mysql::dialect_for_server(info.engine, mode).literal(password);
        SecretClause {
            mask: saveslot_schema::MYSQL_PASSWORD_MASK,
            clause: format!("IDENTIFIED BY {literal}"),
            hidden: vec![literal, password.to_owned()],
        }
    } else {
        let verifier = saveslot_pg::scram_verifier(password);
        SecretClause {
            mask: saveslot_schema::PASSWORD_MASK,
            clause: format!("PASSWORD {}", saveslot_core::quote_literal(&verifier)),
            hidden: vec![verifier],
        }
    }
}
