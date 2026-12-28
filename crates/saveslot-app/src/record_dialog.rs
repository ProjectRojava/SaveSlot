//! *Record run…* (Phase 17l, ADR-106): the statement to run with its values, and the routines whose
//! steps are recorded. What it starts is one run that is always undone.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{
    Editor, EditorState, IndentInline, Input, InputEvent, InputState, OutdentInline,
};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Div, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    Window, div, px,
};
use saveslot_core::recording::{Limits, RecordedRoutine};
use saveslot_core::timing::ActionTag;
use saveslot_core::{Binds, EnvTag, GuardAction, GuardClass, GuardRules};
use saveslot_lang::{
    FileContext, ModelSnapshot, NotRecordable, Param, ParamKind, ParamPatterns, Recordable,
    SqlDialect, bind, find_params, guard_statement, infer_types, is_secret_parameter, recordable,
};
use saveslot_model::ObjectId;
use saveslot_pg::record::{
    CopyToRun, Found, MOST_ROUTINES, MayNot, NotRun, RecordRequest, check_statement, find_routines,
};
use uuid::Uuid;

use crate::i18n::t;
use crate::keymap::CTX_SETTINGS;
use crate::profile_connections::ProfileConnections;
use crate::query_tab::patterns_for;
use crate::state::AppState;
use crate::ui;

const WIDTH: f32 = 720.;
const STATEMENT_HEIGHT: f32 = 110.;
const LIST_HEIGHT: f32 = 150.;
const LABEL_WIDTH: f32 = 200.;

/// The routine a run is recorded of.
#[derive(Debug, Clone)]
pub struct RecordStart {
    pub database: String,
    /// On the server, if it is there.
    pub id: Option<ObjectId>,
    pub schema: String,
    pub name: String,
    /// One `CREATE OR REPLACE`, compiled or not.
    pub text: String,
    /// What calls it, if that is known.
    pub call: Option<String>,
}

/// What was filled in, for the next run. In memory only.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Filled {
    pub statement: String,
    /// By the parameter's name; `None` is NULL.
    pub values: BTreeMap<String, Option<String>>,
    /// Routines that are not recorded, as they are listed.
    pub unticked: BTreeSet<String>,
}

pub enum RecordEvent {
    Start(Box<(RecordRequest, Filled)>),
}

impl EventEmitter<RecordEvent> for RecordDialog {}

/// What a routine that cannot be recorded says.
pub fn why_not(e: &NotRecordable) -> String {
    match e {
        NotRecordable::NotPlpgsql => t!("record-not-plpgsql"),
        NotRecordable::NotUnderstood { line } => t!("record-not-understood", line = *line),
        NotRecordable::EndsTransaction { line } => t!("record-ends-transaction", line = *line),
    }
}

/// What a statement that cannot be recorded says.
pub fn why_not_run(e: NotRun) -> String {
    match e {
        NotRun::Empty => t!("record-empty"),
        NotRun::MoreThanOne => t!("record-more-than-one"),
        NotRun::EndsTransaction => t!("record-transaction-command"),
        NotRun::NotInTransaction => t!("record-not-in-transaction"),
    }
}

/// Whether the guard rules let copies be made here, and whether they ask first. Production always
/// asks.
pub fn guard(env: EnvTag, cx: &App) -> GuardAction {
    let rules = GuardRules::from_settings(&cx.global::<AppState>().settings.user.guard);
    match rules.action(env, GuardClass::Ddl) {
        GuardAction::Allow if env == EnvTag::Prod => GuardAction::Confirm,
        action => action,
    }
}

/// A parameter of the statement.
struct Field {
    param: Param,
    null: bool,
    input: Entity<InputState>,
}

/// A routine of the list.
struct Line {
    /// With its arguments: overloads are lines of their own.
    title: String,
    /// On the server; `None` for the text of the editor.
    oid: Option<u32>,
    schema: String,
    name: String,
    text: String,
    ready: Result<Recordable, String>,
}

enum Listing {
    Reading,
    Failed(String),
    Ready {
        lines: Vec<Line>,
        more: bool,
        values_are_logged: bool,
    },
}

pub struct RecordDialog {
    start: RecordStart,
    conns: Entity<ProfileConnections>,
    dialect: SqlDialect,
    patterns: ParamPatterns,
    statement: Entity<EditorState>,
    fields: Vec<Field>,
    /// Typed so far, also for parameters that are not in the statement right now.
    typed: BTreeMap<String, Option<String>>,
    listing: Listing,
    unticked: BTreeSet<String>,
    env: EnvTag,
    confirmed: bool,
    _subs: Vec<Subscription>,
    _read: Task<()>,
}

/// The lines of the list, the routine itself first.
fn lines(start: &RecordStart, found: Found) -> Vec<Line> {
    let may = |m: Result<(), MayNot>| {
        m.map_err(|why| match why {
            MayNot::NotOwner(owner) => t!("record-not-owner", owner = owner),
            MayNot::NoCreate(schema) => t!("record-no-create", schema = schema),
        })
    };
    // Under another name it is a new one, whatever the old one allows.
    let own = found
        .root
        .filter(|r| r.schema == start.schema && r.name == start.name);
    let own = own.map_or(Ok(()), |r| may(r.may_replace));
    let line = |title, oid, schema, name, text: String, may: Result<(), String>| Line {
        title,
        oid,
        schema,
        name,
        ready: may.and_then(|()| recordable(&text).map_err(|e| why_not(&e))),
        text,
    };
    let title = format!("{}.{}", start.schema, start.name);
    let first = line(
        title,
        None,
        start.schema.clone(),
        start.name.clone(),
        start.text.clone(),
        own,
    );
    let others = found.others.into_iter().map(|r| {
        let arguments: Vec<&str> = r.arguments.iter().map(|a| a.shown.as_str()).collect();
        let title = format!("{}.{}({})", r.schema, r.name, arguments.join(", "));
        line(
            title,
            Some(r.oid),
            r.schema,
            r.name,
            r.definition,
            may(r.may_replace),
        )
    });
    std::iter::once(first).chain(others).collect()
}

impl RecordDialog {
    fn new(
        start: RecordStart,
        last: Option<Filled>,
        conns: Entity<ProfileConnections>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (engine, env) = {
            let c = conns.read(cx);
            (c.session.info().engine, c.profile.color)
        };
        let dialect = saveslot_lang::sql_dialect(engine);
        let patterns = patterns_for(dialect, &cx.global::<AppState>().settings.user.parameters);
        let filled = last.unwrap_or_else(|| Filled {
            statement: start.call.clone().unwrap_or_default(),
            ..Filled::default()
        });
        let statement = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("sql")
                .default_value(filled.statement)
        });
        let changed = cx.subscribe_in(
            &statement,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.find_fields(window, cx);
                }
            },
        );
        let read = Self::read(&start, &conns, cx);
        let mut this = Self {
            start,
            conns,
            dialect,
            patterns,
            statement,
            fields: Vec::new(),
            typed: filled.values,
            listing: Listing::Reading,
            unticked: filled.unticked,
            env,
            confirmed: false,
            _subs: vec![changed],
            _read: read,
        };
        this.find_fields(window, cx);
        this
    }

    /// Ask the server for the routines the text reaches.
    fn read(
        start: &RecordStart,
        conns: &Entity<ProfileConnections>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let (weak, start) = (conns.downgrade(), start.clone());
        cx.spawn(async move |this, cx| {
            let tag = ActionTag::new(t!("action-read-routines", target = start.name.clone()));
            let root = match &start.id {
                Some(ObjectId::Oid { oid, .. }) => Some(*oid),
                _ => None,
            };
            let found = async {
                let s = ProfileConnections::session_in(&weak, cx, &start.database, &tag).await?;
                find_routines(&s, root, &start.text, &saveslot_lang::reached).await
            }
            .await;
            let listing = match found {
                Ok(found) => {
                    let (more, values_are_logged) = (found.more, found.values_are_logged);
                    let lines = cx
                        .background_spawn(async move { lines(&start, found) })
                        .await;
                    Listing::Ready {
                        lines,
                        more,
                        values_are_logged,
                    }
                }
                Err(e) => Listing::Failed(crate::grid::error_text(&e).to_string()),
            };
            this.update(cx, |this, cx| {
                this.listing = listing;
                cx.notify();
            })
            .ok();
        })
    }

    /// The first value, or else the statement.
    fn focus_first(&self, window: &mut Window, cx: &mut App) {
        match self.fields.first() {
            Some(f) => f.input.update(cx, |i, cx| i.focus(window, cx)),
            None => self.statement.update(cx, |e, cx| e.focus(window, cx)),
        }
    }

    fn sql(&self, cx: &App) -> String {
        self.statement.read(cx).value().to_string()
    }

    fn keep_typed(&mut self, cx: &App) {
        for f in &self.fields {
            let value = (!f.null).then(|| f.input.read(cx).value().to_string());
            self.typed.insert(f.param.name.clone(), value);
        }
    }

    /// A field for each parameter the statement has now, with what was typed for its name.
    fn find_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_typed(cx);
        let sql = self.sql(cx);
        let mut found = find_params(&sql, self.dialect, self.patterns);
        let snapshot = {
            let c = self.conns.read(cx);
            let engine = c.session.info().engine;
            let model = c.models.get(&self.start.database);
            Arc::new(match model.and_then(|m| m.model.clone()) {
                Some(m) => ModelSnapshot::new(engine, m),
                None => ModelSnapshot::empty(engine),
            })
        };
        let context = FileContext::default();
        infer_types(
            &sql,
            self.dialect,
            self.patterns,
            &mut found,
            &snapshot,
            &context,
        );
        let mut old = std::mem::take(&mut self.fields);
        for param in found.into_iter().filter(|p| p.kind == ParamKind::Bound) {
            // The same field, so that it keeps the focus and the cursor.
            if let Some(i) = old.iter().position(|f| f.param.name == param.name) {
                self.fields.push(Field {
                    param,
                    ..old.swap_remove(i)
                });
                continue;
            }
            let before = self.typed.get(&param.name).cloned();
            let secret = is_secret_parameter(&param.name);
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(secret)
                    .default_value(before.clone().flatten().unwrap_or_default())
            });
            self._subs.push(cx.subscribe_in(
                &input,
                window,
                |this, _, ev: &InputEvent, window, cx| match ev {
                    InputEvent::PressEnter { .. } => this.record(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ));
            self.fields.push(Field {
                param,
                null: matches!(before, Some(None)),
                input,
            });
        }
        cx.notify();
    }

    /// Why the statement cannot be run as it is. An empty one is not a mistake yet.
    fn wrong(&self, cx: &App) -> Option<(bool, String)> {
        let sql = self.sql(cx);
        let pasted = find_params(&sql, self.dialect, self.patterns)
            .into_iter()
            .any(|p| p.kind == ParamKind::Text);
        if pasted {
            return Some((true, t!("record-no-pasted")));
        }
        if let Err(why) = check_statement(&sql) {
            return Some((why != NotRun::Empty, why_not_run(why)));
        }
        // It really runs until it is undone. A rule that only asks is content with that.
        let class = guard_statement(&sql, self.dialect).guard;
        let rules = GuardRules::from_settings(&cx.global::<AppState>().settings.user.guard);
        let is_blocked = rules.action(self.env, class) == GuardAction::Block;
        is_blocked.then(|| {
            (
                true,
                t!("record-statement-blocked", what = class.describe()),
            )
        })
    }

    fn request(&mut self, cx: &App) -> Option<(RecordRequest, Filled)> {
        let asks = guard(self.env, cx) != GuardAction::Allow;
        if self.wrong(cx).is_some() || (asks && !self.confirmed) {
            return None;
        }
        self.keep_typed(cx);
        let Listing::Ready { lines, .. } = &self.listing else {
            return None;
        };
        let sql = self.sql(cx);
        let params: Vec<Param> = self.fields.iter().map(|f| f.param.clone()).collect();
        let value = |name: &str| self.typed.get(name).cloned();
        let bound = bind(&sql, self.dialect, self.patterns, &params, &value).ok()?;
        let mark = Uuid::new_v4().simple().to_string();
        let mut copies = Vec::new();
        let mut next: u32 = 0;
        for line in lines.iter().filter(|l| !self.unticked.contains(&l.title)) {
            let Ok(known) = &line.ready else { continue };
            copies.push(CopyToRun {
                oid: line.oid,
                sql: known.copy(&mark, next),
                routine: RecordedRoutine {
                    schema: line.schema.clone(),
                    name: line.name.clone(),
                    text: line.text.clone(),
                    steps: known.steps.clone(),
                },
            });
            next = next.checked_add(u32::try_from(known.steps.len()).ok()?)?;
        }
        if copies.is_empty() {
            return None;
        }
        let shown: BTreeMap<_, _> = params
            .iter()
            .filter_map(|p| Some((p.name.clone(), self.typed.get(&p.name)?.clone())))
            .collect();
        let filled = Filled {
            statement: sql,
            values: shown,
            unticked: self.unticked.clone(),
        };
        let request = RecordRequest {
            mark,
            copies,
            statement: bound.sql,
            binds: Binds {
                values: bound.values,
                hints: bound.hints,
            },
            limits: Limits::default(),
        };
        Some((request, filled))
    }

    fn can_record(&self, cx: &App) -> bool {
        let asks = guard(self.env, cx) != GuardAction::Allow;
        let some = match &self.listing {
            Listing::Ready { lines, .. } => lines
                .iter()
                .any(|l| l.ready.is_ok() && !self.unticked.contains(&l.title)),
            _ => false,
        };
        some && self.wrong(cx).is_none() && (!asks || self.confirmed)
    }

    fn record(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ready) = self.request(cx) {
            window.close_dialog(cx);
            cx.emit(RecordEvent::Start(Box::new(ready)));
        }
    }

    fn field(&self, i: usize, f: &Field, cx: &mut Context<Self>) -> Div {
        let kind = match f.param.ty.name() {
            n if n.is_empty() => "text".to_owned(),
            n => n,
        };
        let label = format!("{} ({kind})", f.param.notation());
        h_flex()
            .gap(ui::space::SM)
            .child(
                div()
                    .w(px(LABEL_WIDTH))
                    .child(ui::named_label(label.clone())),
            )
            .child(
                div().flex_1().child(
                    Input::new(&f.input)
                        .id(("record-value", i))
                        .aria_label(label.clone())
                        .small()
                        .disabled(f.null),
                ),
            )
            .child(
                Checkbox::new(("record-null", i))
                    .label("NULL")
                    .accessibility_label(t!("record-null", name = label))
                    .checked(f.null)
                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                        if let Some(f) = this.fields.get_mut(i) {
                            f.null = *on;
                        }
                        cx.notify();
                    })),
            )
    }

    fn line(&self, i: usize, l: &Line, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = l.title.clone();
        let why = l.ready.as_ref().err().cloned();
        let said = why
            .clone()
            .map_or(l.title.clone(), |w| format!("{}, {w}", l.title));
        h_flex()
            .id(("record-routine-row", i))
            .gap(ui::space::SM)
            .child(
                Checkbox::new(("record-routine", i))
                    .label(l.title.clone())
                    .accessibility_label(said)
                    .checked(why.is_none() && !self.unticked.contains(&l.title))
                    .disabled(why.is_some())
                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                        match on {
                            true => this.unticked.remove(&title),
                            false => this.unticked.insert(title.clone()),
                        };
                        cx.notify();
                    })),
            )
            .child(ui::spacer())
            .children(why.map(|w| ui::caption(w, cx)))
    }

    fn list(&self, cx: &mut Context<Self>) -> Div {
        let (warning, danger) = (cx.theme().warning, cx.theme().danger);
        let body = v_flex()
            .gap(ui::space::XS)
            .child(ui::named_label(t!("record-routines")));
        match &self.listing {
            Listing::Reading => body.child(ui::loading_inline(t!("record-reading"), cx)),
            Listing::Failed(why) => body.child(
                ui::named_label(t!("record-list-failed", why = why.clone())).text_color(danger),
            ),
            Listing::Ready {
                lines,
                more,
                values_are_logged,
            } => {
                let rows: Vec<_> = lines
                    .iter()
                    .enumerate()
                    .map(|(i, l)| self.line(i, l, cx))
                    .collect();
                body.child(
                    v_flex()
                        .id("record-routines")
                        .max_h(px(LIST_HEIGHT))
                        .overflow_y_scroll()
                        .children(rows),
                )
                .children(more.then(|| ui::caption(t!("record-more", most = MOST_ROUTINES), cx)))
                .children(
                    values_are_logged
                        .then(|| ui::named_label(t!("record-logged")).text_color(warning)),
                )
            }
        }
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        h_flex()
            // Enter presses the button that has the focus.
            .key_context(CTX_SETTINGS)
            .w_full()
            .gap(ui::space::SM)
            .child(ui::spacer())
            .child(
                Button::new("record-cancel")
                    .small()
                    .label(t!("connections-cancel"))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                Button::new("record-go")
                    .small()
                    .primary()
                    .label(t!("record-go"))
                    .disabled(!self.can_record(cx))
                    .on_click(cx.listener(|this, _, window, cx| this.record(window, cx))),
            )
    }
}

#[cfg(test)]
impl RecordDialog {
    pub fn reads_for_test(&self) -> bool {
        matches!(self.listing, Listing::Reading)
    }

    pub fn statement_for_test(&self, cx: &App) -> String {
        self.sql(cx)
    }

    pub fn can_record_for_test(&self, cx: &App) -> bool {
        self.can_record(cx)
    }

    pub fn fields_for_test(&self) -> Vec<String> {
        self.fields.iter().map(|f| f.param.name.clone()).collect()
    }

    fn field_for_test(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.param.name == name)
    }

    pub fn value_for_test(&self, name: &str, cx: &App) -> Option<String> {
        let value = |f: &Field| f.input.read(cx).value().to_string();
        self.field_for_test(name).map(value)
    }

    pub fn set_value_for_test(
        &mut self,
        name: &str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.field_for_test(name).map(|f| f.input.clone());
        let value = value.to_owned();
        input
            .expect("the parameter")
            .update(cx, |i, cx| i.set_value(value, window, cx));
    }

    pub fn set_statement_for_test(
        &mut self,
        sql: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sql = sql.to_owned();
        self.statement
            .update(cx, |e, cx| e.set_value(sql, window, cx));
        self.find_fields(window, cx);
    }
}

impl Render for RecordDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (danger, warning) = (cx.theme().danger, cx.theme().warning);
        let fields: Vec<_> = self
            .fields
            .iter()
            .enumerate()
            .map(|(i, f)| self.field(i, f, cx))
            .collect();
        let wrong = self.wrong(cx).map(|(mistake, why)| match mistake {
            true => ui::named_label(why).text_color(danger),
            false => ui::caption(why, cx),
        });
        let asks = guard(self.env, cx) != GuardAction::Allow;
        let ask = asks.then(|| {
            let why = match self.env {
                EnvTag::Prod => t!("record-production"),
                _ => t!("record-guard-asks"),
            };
            v_flex()
                .gap(ui::space::XS)
                .child(ui::named_label(why).text_color(warning))
                .child(
                    Checkbox::new("record-confirm")
                        .label(t!("record-confirm"))
                        .checked(self.confirmed)
                        .on_click(cx.listener(|this, on: &bool, _, cx| {
                            this.confirmed = *on;
                            cx.notify();
                        })),
                )
        });
        v_flex()
            .gap(ui::space::MD)
            .child(
                v_flex()
                    .gap(ui::space::XS)
                    .child(ui::named_label(t!("record-statement")))
                    .child(
                        div()
                            .id("record-statement")
                            .h(px(STATEMENT_HEIGHT))
                            // Here Tab leaves the field, as it does everywhere else in a dialog.
                            .capture_action(|_: &IndentInline, window, cx| {
                                cx.stop_propagation();
                                window.focus_next(cx);
                            })
                            .capture_action(|_: &OutdentInline, window, cx| {
                                cx.stop_propagation();
                                window.focus_prev(cx);
                            })
                            .child(
                                Editor::new(&self.statement)
                                    .aria_label(t!("record-statement"))
                                    .h(gpui_kit::relative(1.)),
                            ),
                    )
                    .children(wrong),
            )
            .children(fields)
            .child(self.list(cx))
            .child(ui::caption(t!("record-undone"), cx))
            .children(ask)
    }
}

pub fn open(
    start: RecordStart,
    last: Option<Filled>,
    conns: Entity<ProfileConnections>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<RecordDialog> {
    let title = t!("record-title", name = start.name.clone());
    let view = cx.new(|cx| RecordDialog::new(start, last, conns, window, cx));
    let (shown, content) = (view.downgrade(), view.clone());
    window.open_dialog(cx, move |d, _, cx| {
        let footer = shown.upgrade().map(|d| d.update(cx, |d, cx| d.footer(cx)));
        d.title(title.clone())
            .width(px(WIDTH))
            // Only its buttons act, and Enter in a value.
            .on_ok(|_, _, _| false)
            .child(content.clone())
            .children(footer.map(|f| f.pt(ui::space::MD)))
    });
    // The dialog puts the focus on its first field, once it is drawn.
    let shown = view.downgrade();
    window.defer(cx, move |window, cx| {
        if let Some(d) = shown.upgrade() {
            d.update(cx, |d, cx| d.focus_first(window, cx));
        }
    });
    view
}
