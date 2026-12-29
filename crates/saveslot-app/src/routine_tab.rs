//! definition, Compile through the schema runner, the server's error underlined where it says,
//! Run through a console's parameter dialog, and the versions compiled before.
//!
//! What to run is `saveslot_schema::routine`; this file only shows it and runs what it returns.
//! Read-only connections cannot compile; production ones need the confirmation box.

use crate::i18n::t;
use saveslot_core::timing::ActionTag;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::highlighter::{Diagnostic, DiagnosticSeverity};
use gpui_kit::component::input::{Editor, EditorState, InputEvent, RopeExt as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use saveslot_core::routine::{Location, error_location, underline};
use saveslot_core::{Capabilities, EngineKind, EnvTag, GuardAction, SchemaError, SchemaStatement};
use saveslot_lang::{NotRecordable, recordable};
use saveslot_model::{Body, ObjectId, ObjectKind, SchemaModel, mentions};
use saveslot_schema::routine;
use saveslot_store::{HistoryEntry, RoutineVersion, RoutineVersions};

use crate::profile_connections::ProfileConnections;
use crate::record_dialog::{self, RecordStart};
use crate::sidebar::ObjectRef;
use crate::state::AppState;
use crate::ui;

/// What the tab is for.
#[derive(Debug, Clone)]
pub enum RoutineTarget {
    /// An object that is on the server.
    Existing(ObjectRef),
    /// A new one, started from a template.
    New {
        database: String,
        schema: String,
        kind: ObjectKind,
        text: String,
    },
}

pub enum RoutineTabEvent {
    /// Run the script in a new console: its parameter dialog asks for the arguments.
    Run { database: String, sql: String },
    /// Open another routine beside this one (a trigger's function).
    OpenBeside(ObjectRef),
    /// Record a run of it.
    Record(Box<RecordStart>),
    /// Whether there are changes that are not compiled.
    Dirty(bool),
}

impl EventEmitter<RoutineTabEvent> for RoutineTab {}

enum Phase {
    Loading,
    Ready,
    Failed(String),
}

pub struct RoutineTab {
    conns: Entity<ProfileConnections>,
    database: String,
    schema: String,
    kind: ObjectKind,
    /// The object on the server; `None` until a new one is compiled.
    name: Option<String>,
    id: Option<ObjectId>,
    phase: Phase,
    /// The signature line above the editor.
    header: String,
    /// The text as last read or compiled: what the editor is compared with.
    compiled: String,
    /// Text to put into the editor at the next render.
    pending_text: Option<String>,
    editor: Option<Entity<EditorState>>,
    /// What the PL/pgSQL inspections found in the text last analysed.
    #[cfg(test)]
    plpgsql_findings: Vec<(&'static str, std::ops::Range<usize>)>,
    _editor_events: Option<Subscription>,
    /// The call a Run button opens.
    call: Option<String>,
    /// Whether the text can be recorded as it is now.
    recordable: Result<(), NotRecordable>,
    dirty: bool,
    running: bool,
    confirmed: bool,
    error: Option<(String, Option<Location>)>,
    /// The error has not been underlined yet (done once, so the cursor is moved once).
    mark: bool,
    /// The next read follows a compile.
    just_compiled: bool,
    /// The objects of this name and kind before the last compile: a new one is what it made.
    known: Vec<ObjectId>,
    message: Option<String>,
    versions: Vec<RoutineVersion>,
    show_versions: bool,
    env: EnvTag,
    read_only: bool,
    engine: EngineKind,
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl RoutineTab {
    pub fn new(
        target: RoutineTarget,
        conns: Entity<ProfileConnections>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (env, read_only, engine) = {
            let c = conns.read(cx);
            (
                c.profile.color,
                c.session.info().read_only,
                c.session.info().engine,
            )
        };
        let (database, schema, kind, name, id) = match &target {
            RoutineTarget::Existing(o) => (
                o.database.clone(),
                o.schema.clone(),
                o.kind,
                Some(o.name.clone()),
                Some(o.id.clone()),
            ),
            RoutineTarget::New {
                database,
                schema,
                kind,
                ..
            } => (database.clone(), schema.clone(), *kind, None, None),
        };
        let mut tab = Self {
            conns,
            database,
            schema,
            kind,
            name,
            id,
            phase: Phase::Loading,
            header: String::new(),
            compiled: String::new(),
            pending_text: None,
            editor: None,
            #[cfg(test)]
            plpgsql_findings: Vec::new(),
            _editor_events: None,
            call: None,
            recordable: Err(NotRecordable::NotPlpgsql),
            dirty: false,
            running: false,
            confirmed: false,
            error: None,
            mark: false,
            just_compiled: false,
            known: Vec::new(),
            message: None,
            versions: Vec::new(),
            show_versions: false,
            env,
            read_only,
            engine,
        };
        match target {
            RoutineTarget::Existing(_) => tab.load(true, cx),
            RoutineTarget::New { text, .. } => {
                tab.header = format!("New {} in {}", tab.kind.label(), tab.schema);
                tab.pending_text = Some(text);
                tab.phase = Phase::Ready;
                tab.check_recordable(cx);
                // Nothing of it is on the server yet.
                tab.dirty = true;
            }
        }
        tab
    }

    pub fn is_for(&self, o: &ObjectRef) -> bool {
        self.database == o.database && self.id.as_ref() == Some(&o.id)
    }

    /// The object on the server this tab edits, once there is one.
    pub fn object(&self) -> Option<ObjectRef> {
        Some(ObjectRef {
            database: self.database.clone(),
            schema: self.schema.clone(),
            name: self.name.clone()?,
            kind: self.kind,
            id: self.id.clone()?,
        })
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }

    pub fn title(&self) -> String {
        match &self.name {
            Some(name) => format!("{name} (edit)"),
            None => format!("new {}", self.kind.label()),
        }
    }

    /// Where the versions of this object are kept. Overloads of a name share their list.
    fn version_key(&self) -> Option<String> {
        let name = self.name.as_ref()?;
        Some(format!(
            "{}/{}/{}/{name}",
            self.database,
            self.schema,
            self.kind.label()
        ))
    }

    fn versions_store(&self, cx: &gpui_kit::App) -> (RoutineVersions, Option<String>) {
        let profile = self.conns.read(cx).profile.id.to_string();
        let store = RoutineVersions::new(cx.global::<AppState>().db.clone());
        (store, self.version_key().map(|k| format!("{profile}/{k}")))
    }

    fn read_versions(&mut self, cx: &mut Context<Self>) {
        let (store, key) = self.versions_store(cx);
        self.versions = key
            .and_then(|k| {
                store
                    .list(&k)
                    .map_err(|e| tracing::warn!(error = %e, "could not read routine versions"))
                    .ok()
            })
            .unwrap_or_default();
    }

    /// Read the schema and take the object from it. `replace_text`: put the server's definition
    /// into the editor; after a compile the text stays as typed.
    fn load(&mut self, replace_text: bool, cx: &mut Context<Self>) {
        let weak = self.conns.downgrade();
        let (database, schema) = (self.database.clone(), self.schema.clone());
        cx.spawn(async move |this, cx| {
            let tag = ActionTag::new(t!("action-read-schema", target = schema.clone()));
            let read =
                ProfileConnections::read_table_schema(&weak, cx, &database, &schema, &tag).await;
            this.update(cx, |t, cx| {
                match read {
                    Ok((_, schema)) => t.found(&schema, replace_text, cx),
                    Err(e) if replace_text => {
                        t.phase = Phase::Failed(crate::grid::error_text(&e));
                    }
                    Err(e) => {
                        t.message = Some(format!(
                            "Compiled, but the definition could not be read again: {}",
                            crate::grid::error_text(&e)
                        ));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn found(&mut self, schema: &SchemaModel, replace_text: bool, cx: &mut Context<Self>) {
        let named: Vec<_> = schema
            .objects
            .iter()
            .filter(|o| o.meta.kind == self.kind && Some(&o.meta.name) == self.name.as_ref())
            .collect();
        // Changed arguments make another overload beside the old one: the compile made it.
        let made = named
            .iter()
            .find(|o| self.just_compiled && !self.known.contains(&o.meta.id));
        let object = made
            .copied()
            .or_else(|| {
                named
                    .iter()
                    .copied()
                    .find(|o| Some(&o.meta.id) == self.id.as_ref())
            })
            .or_else(|| named.first().copied());
        let Some(object) = object else {
            if replace_text {
                self.phase = Phase::Failed("It is not on the server any more.".into());
            }
            return;
        };
        self.known = named.iter().map(|o| o.meta.id.clone()).collect();
        self.id = Some(object.meta.id.clone());
        let name = object.meta.name.clone();
        self.name = Some(name.clone());
        self.call = None;
        self.header = match &object.body {
            Body::Routine(r) => {
                let returns = r.returns.as_deref();
                if returns != Some("trigger") {
                    let set =
                        returns.is_some_and(|r| r.starts_with("SETOF ") || r.starts_with("TABLE"));
                    self.call = routine::call_script(
                        self.engine,
                        self.kind == ObjectKind::Procedure,
                        set,
                        &self.schema,
                        &name,
                        &r.arguments,
                    )
                    .ok();
                }
                let returns = returns.map_or_else(String::new, |r| format!(" returns {r}"));
                format!("{}.{name}{}{returns}", self.schema, r.arguments)
            }
            Body::Trigger(t) => format!(
                "{}.{name}: {} {} on {}",
                self.schema,
                t.timing,
                t.events.join(" or "),
                t.table.1
            ),
            _ => format!("{}.{name}", self.schema),
        };
        if replace_text {
            match object.source() {
                Some(source) => {
                    let text = routine::editable(self.engine, source);
                    self.compiled = text.clone();
                    self.pending_text = Some(text);
                    self.phase = Phase::Ready;
                    self.check_recordable(cx);
                    // A trigger is read together with the function it calls.
                    if matches!(object.body, Body::Trigger(_)) {
                        let called = schema.objects.iter().find(|o| {
                            o.meta.kind == ObjectKind::Function && mentions(source, &o.meta.name)
                        });
                        if let Some(f) = called {
                            cx.emit(RoutineTabEvent::OpenBeside(ObjectRef {
                                database: self.database.clone(),
                                schema: self.schema.clone(),
                                name: f.meta.name.clone(),
                                kind: f.meta.kind,
                                id: f.meta.id.clone(),
                            }));
                        }
                    }
                }
                None => {
                    self.phase = Phase::Failed("It has no definition to edit.".into());
                }
            }
        }
        self.just_compiled = false;
        self.read_versions(cx);
    }

    fn text(&self, cx: &gpui_kit::App) -> String {
        match (&self.pending_text, &self.editor) {
            (Some(text), _) => text.clone(),
            (None, Some(editor)) => editor.read(cx).value().to_string(),
            (None, None) => self.compiled.clone(),
        }
    }

    fn set_dirty(&mut self, dirty: bool, cx: &mut Context<Self>) {
        if self.dirty != dirty {
            self.dirty = dirty;
            cx.emit(RoutineTabEvent::Dirty(dirty));
        }
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        let dirty = self.name.is_none() || self.text(cx) != self.compiled;
        self.set_dirty(dirty, cx);
        self.check_recordable(cx);
        self.underline_plpgsql(cx);
        cx.notify();
    }

    /// Underlines what the PL/pgSQL inspections find in the definition (Phase 15e). The text is
    /// one routine, so this runs on the main thread; a server error from Compile is replaced by
    /// the next edit, as it always was.
    fn underline_plpgsql(&mut self, cx: &mut Context<Self>) {
        let text = self.text(cx);
        let conns = self.conns.read(cx);
        let engine = conns.session.info().engine;
        let model = conns
            .models
            .get(&self.database)
            .and_then(|m| m.model.clone());
        let snapshot = std::sync::Arc::new(match model {
            Some(m) => saveslot_lang::ModelSnapshot::new(engine, m),
            None => saveslot_lang::ModelSnapshot::empty(engine),
        });
        let dialect = saveslot_lang::sql_dialect(engine);
        let version = saveslot_lang::parse_server_version(&conns.session.info().server_version);
        let analysis = saveslot_lang::Analysis::new(
            &text,
            dialect,
            snapshot,
            saveslot_lang::FileContext {
                server_version: version,
                ..Default::default()
            },
        );
        let findings = saveslot_lang::plpgsql_findings(&analysis);
        #[cfg(test)]
        {
            self.plpgsql_findings = findings
                .iter()
                .map(|f| (f.inspection, f.range.clone()))
                .collect();
        }
        let Some(editor) = self.editor.clone() else {
            return;
        };
        editor.update(cx, |e, cx| {
            let rope = e.text().clone();
            if let Some(set) = e.diagnostics_mut() {
                set.clear();
                for f in &findings {
                    let mut d = Diagnostic::new(
                        rope.offset_to_position(f.range.start)
                            ..rope.offset_to_position(f.range.end),
                        format!("{} ({})", f.message, f.inspection),
                    );
                    d.severity = match f.severity {
                        saveslot_lang::Severity::Error => DiagnosticSeverity::Error,
                        saveslot_lang::Severity::Warning => DiagnosticSeverity::Warning,
                        saveslot_lang::Severity::WeakWarning => DiagnosticSeverity::Hint,
                    };
                    set.push(d);
                }
            }
            cx.notify();
        });
    }

    /// Whether the guard rules ask or refuse. Production always asks, whatever the rules say
    /// (CLAUDE.md §5).
    fn guard(&self, cx: &gpui_kit::App) -> GuardAction {
        record_dialog::guard(self.env, cx)
    }

    fn check_recordable(&mut self, cx: &gpui_kit::App) {
        self.recordable = recordable(&self.text(cx)).map(|_| ());
    }

    /// `None` where no run can be recorded at all; else why not of this text, if not.
    fn record_state(&self, cx: &gpui_kit::App) -> Option<Result<(), String>> {
        let needed = Capabilities::ROUTINES | Capabilities::TRANSACTIONAL_DDL;
        let offered = matches!(self.kind, ObjectKind::Function | ObjectKind::Procedure)
            && self
                .conns
                .read(cx)
                .session
                .info()
                .capabilities
                .contains(needed)
            && self.recordable != Err(NotRecordable::NotPlpgsql);
        offered.then(|| {
            if self.read_only {
                return Err(t!("record-read-only"));
            }
            if self.guard(cx) == GuardAction::Block {
                return Err(t!("record-blocked"));
            }
            self.recordable
                .as_ref()
                .copied()
                .map_err(record_dialog::why_not)
        })
    }

    /// What *Record run…* would record. An error says why it cannot be recorded; without a text,
    /// it is nothing that ever could.
    pub fn record_start(&self, cx: &gpui_kit::App) -> Result<RecordStart, Option<String>> {
        self.record_state(cx).ok_or(None)?.map_err(Some)?;
        let text = self.text(cx);
        let statements = self.statements(&text).map_err(Some)?;
        let statement = statements.into_iter().next_back().ok_or(None)?;
        let typed = routine::defined_name(self.engine, self.kind, &text);
        let (schema, name) = typed.map_or((None, None), |(s, n)| (s, Some(n)));
        Ok(RecordStart {
            database: self.database.clone(),
            id: self.id.clone(),
            schema: schema.unwrap_or_else(|| self.schema.clone()),
            name: name.or_else(|| self.name.clone()).unwrap_or_default(),
            text: statement.sql,
            call: self.call.clone(),
        })
    }

    /// Ask for the dialog of *Record run…*, or say why not as [`Self::record_start`] does.
    pub fn record(&mut self, cx: &mut Context<Self>) -> Result<(), Option<String>> {
        let start = self.record_start(cx)?;
        cx.emit(RoutineTabEvent::Record(Box::new(start)));
        Ok(())
    }

    fn can_compile(&self, cx: &gpui_kit::App) -> bool {
        let guard = self.guard(cx);
        matches!(self.phase, Phase::Ready)
            && !self.running
            && !self.read_only
            && guard != GuardAction::Block
            && (guard == GuardAction::Allow || self.confirmed)
    }

    /// The statements Compile runs for `text`, or why it cannot.
    fn statements(&self, text: &str) -> Result<Vec<SchemaStatement>, String> {
        let typed = routine::defined_name(self.engine, self.kind, text);
        let name = typed
            .map(|(_, name)| name)
            .or_else(|| self.name.clone())
            .unwrap_or_default();
        // A renamed object is a new one: there is nothing to drop first.
        let exists = self.name.as_deref() == Some(name.as_str());
        routine::compile(self.engine, self.kind, &self.schema, &name, exists, text)
            .map_err(|e| e.to_string())
    }

    pub fn compile(&mut self, cx: &mut Context<Self>) {
        if !self.can_compile(cx) {
            return;
        }
        let text = self.text(cx);
        let statements = match self.statements(&text) {
            Ok(s) => s,
            Err(why) => {
                self.error = Some((why, None));
                self.mark = true;
                cx.notify();
                return;
            }
        };
        let typed = routine::defined_name(self.engine, self.kind, &text);
        self.running = true;
        self.error = None;
        self.mark = true;
        self.message = None;
        let weak = self.conns.downgrade();
        let database = self.database.clone();
        cx.spawn(async move |this, cx| {
            let started = std::time::Instant::now();
            let sql = statements
                .iter()
                .map(|s| s.sql.as_str())
                .collect::<Vec<_>>()
                .join(";\n");
            let tag = ActionTag::new(t!("action-compile"));
            let res = match ProfileConnections::session_in(&weak, cx, &database, &tag).await {
                Ok(session) => session.run_schema(statements.clone()).await,
                Err(e) => Err(SchemaError::Session(crate::grid::error_text(&e))),
            };
            let duration = started.elapsed();
            this.update(cx, |t, cx| {
                t.compiled_with(&res, &statements, text, typed, sql, duration, cx)
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn compiled_with(
        &mut self,
        res: &Result<saveslot_core::SchemaOutcome, SchemaError>,
        statements: &[SchemaStatement],
        text: String,
        typed: Option<(Option<String>, String)>,
        sql: String,
        duration: Duration,
        cx: &mut Context<Self>,
    ) {
        self.running = false;
        self.confirmed = false;
        self.mark = true;
        let outcome = match res {
            Ok(_) => "ok",
            Err(SchemaError::Ambiguous { .. }) => "unknown",
            Err(_) => "error",
        };
        let changed = matches!(res, Ok(_) | Err(SchemaError::Ambiguous { .. }));
        let database = self.database.clone();
        let schema = self.schema.clone();
        self.conns.update(cx, |c, cx| {
            let entry = HistoryEntry {
                ts: unix_now(),
                profile_id: c.profile.id.to_string(),
                database: database.clone(),
                sql,
                duration_ms: u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
                outcome: outcome.into(),
                rows: None,
                truncated: false,
            };
            if let Err(e) = cx.global::<AppState>().history.append(entry) {
                tracing::warn!(error = %e, "could not write query history");
            }
            if changed {
                c.ddl_executed(&database, Some(std::slice::from_ref(&schema)), cx);
            }
        });
        match res {
            Ok(_) => {
                if let Some((written, name)) = typed {
                    if let Some(s) = written {
                        self.schema = s;
                    }
                    if self.name.as_deref() != Some(name.as_str()) {
                        self.name = Some(name);
                        self.id = None;
                    }
                }
                self.compiled = text.clone();
                let dirty = self.text(cx) != self.compiled;
                self.set_dirty(dirty, cx);
                self.message = Some("Compiled.".into());
                self.just_compiled = true;
                // Filed now: reading the definition back can fail.
                let (store, key) = self.versions_store(cx);
                if let Some(key) = key
                    && let Err(e) = store.add(&key, &text)
                {
                    tracing::warn!(error = %e, "could not keep the compiled version");
                }
                self.read_versions(cx);
                self.load(false, cx);
            }
            Err(SchemaError::Db {
                statement, error, ..
            }) => {
                // A position belongs to the statement that failed; the editor holds the last one.
                let location = statements
                    .get(*statement)
                    .filter(|_| *statement + 1 == statements.len())
                    .and_then(|s| {
                        let lead = text.find(s.sql.as_str())?;
                        let lines = u32::try_from(text[..lead].matches('\n').count()).ok()?;
                        error_location(&s.sql, error).map(|l| Location {
                            line: l.line + lines,
                            ..l
                        })
                    });
                self.error = Some((
                    format!("{} (SQLSTATE {})", error.message, error.sqlstate),
                    location,
                ));
            }
            Err(e @ SchemaError::Ambiguous { .. }) => {
                self.error = Some((
                    format!("{e}. Check the definition on the server before compiling again."),
                    None,
                ));
            }
            Err(e) => self.error = Some((e.to_string(), None)),
        }
        cx.notify();
    }

    pub(crate) fn run_call(&mut self, cx: &mut Context<Self>) {
        if let Some(sql) = self.call.clone() {
            cx.emit(RoutineTabEvent::Run {
                database: self.database.clone(),
                sql,
            });
        }
    }

    /// Underline the error and put the cursor on it.
    fn show_error(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.clone() else {
            return;
        };
        if !std::mem::take(&mut self.mark) {
            return;
        }
        let found = self
            .error
            .as_ref()
            .and_then(|(message, at)| Some((message.clone(), (*at)?)));
        editor.update(cx, |e, cx| {
            let marked = found.map(|(message, at)| {
                let range = underline(&e.value(), at);
                let start = e.text().offset_to_position(range.start);
                let end = e.text().offset_to_position(range.end);
                let mut diagnostic = Diagnostic::new(start..end, message);
                diagnostic.severity = DiagnosticSeverity::Error;
                (start, diagnostic)
            });
            let cursor = marked.as_ref().map(|(start, _)| *start);
            if let Some(set) = e.diagnostics_mut() {
                set.clear();
                if let Some((_, diagnostic)) = marked {
                    set.push(diagnostic);
                }
            }
            if let Some(position) = cursor {
                e.set_cursor_position(position, window, cx);
            }
            cx.notify();
        });
    }

    fn ensure_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<EditorState> {
        let editor = self
            .editor
            .get_or_insert_with(|| {
                cx.new(|cx| {
                    EditorState::new(window, cx)
                        .language("sql")
                        .line_number(true)
                })
            })
            .clone();
        if let Some(text) = self.pending_text.take() {
            editor.update(cx, |e, cx| e.set_value(text, window, cx));
        }
        if self._editor_events.is_none() {
            self._editor_events =
                Some(
                    cx.subscribe_in(&editor, window, |this, _, ev: &InputEvent, _, cx| {
                        if matches!(ev, InputEvent::Change) {
                            this.edited(cx);
                        }
                    }),
                );
        }
        editor
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let warning = cx.theme().warning;
        let guard = self.guard(cx);
        let runnable = self.call.is_some() && !self.running;
        h_flex()
            .gap_2()
            .flex_wrap()
            .items_center()
            .child(
                Button::new("routine-compile")
                    .primary()
                    .small()
                    .label(if self.running {
                        "Compiling…"
                    } else {
                        "Compile"
                    })
                    .disabled(!self.can_compile(cx))
                    .on_click(cx.listener(|this, _, _, cx| this.compile(cx))),
            )
            .when(self.call.is_some(), |row| {
                row.child(
                    Button::new("routine-run")
                        .small()
                        .label("Run")
                        .disabled(!runnable)
                        .on_click(cx.listener(|this, _, _, cx| this.run_call(cx))),
                )
            })
            .children(self.record_state(cx).map(|state| {
                let button = Button::new("routine-record")
                    .small()
                    .label(t!("record-run"))
                    .disabled(state.is_err() || self.running)
                    .on_click(cx.listener(|this, _, _, cx| {
                        // The button is off for what is known before; this is about the text.
                        if let Err(Some(why)) = this.record(cx) {
                            this.error = Some((why, None));
                            cx.notify();
                        }
                    }));
                match state {
                    Ok(()) => button,
                    Err(why) => button.tooltip(why),
                }
            }))
            .child(
                Button::new("routine-versions")
                    .small()
                    .label(format!("Earlier versions ({})", self.versions.len()))
                    .disabled(self.versions.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_versions = !this.show_versions;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("routine-copy")
                    .small()
                    .label("Copy SQL")
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(this.text(cx)));
                    })),
            )
            .when(self.dirty, |row| {
                row.child(Label::new("Modified, not compiled").text_color(warning))
            })
            .when(self.read_only, |row| {
                row.child(Label::new("This connection is read-only.").text_color(warning))
            })
            .when(guard == GuardAction::Block, |row| {
                row.child(
                    Label::new("Your guard rules refuse schema changes here.").text_color(warning),
                )
            })
            .when(guard == GuardAction::Confirm && !self.read_only, |row| {
                row.child(
                    Checkbox::new("routine-confirm")
                        .label("Compile on this production connection")
                        .checked(self.confirmed)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.confirmed = *checked;
                            cx.notify();
                        })),
                )
            })
    }

    fn version_list(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let now = unix_now();
        let mut list = v_flex().gap_1();
        for (i, v) in self.versions.iter().enumerate() {
            let minutes = now.saturating_sub(v.compiled) / 60;
            let age = match minutes {
                0 => "just now".to_owned(),
                1..=59 => format!("{minutes} min ago"),
                60..=1439 => format!("{} h ago", minutes / 60),
                _ => format!("{} days ago", minutes / 1440),
            };
            list = list.child(
                Button::new(("routine-version", i))
                    .small()
                    .ghost()
                    .label(format!("Compiled {age}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(v) = this.versions.get(i) {
                            this.pending_text = Some(v.source.clone());
                            this.show_versions = false;
                            this.edited(cx);
                        }
                    })),
            );
        }
        div()
            .id("routine-version-list")
            .max_h(px(140.))
            .overflow_y_scroll()
            .child(list)
    }

    #[cfg(test)]
    pub fn text_for_test(&self, cx: &gpui_kit::App) -> Option<String> {
        matches!(self.phase, Phase::Ready).then(|| self.text(cx))
    }

    #[cfg(test)]
    pub fn set_text_for_test(&mut self, text: &str, cx: &mut Context<Self>) {
        self.pending_text = Some(text.to_owned());
        self.edited(cx);
    }

    #[cfg(test)]
    pub fn plpgsql_findings_for_test(&self) -> Vec<(&'static str, std::ops::Range<usize>)> {
        self.plpgsql_findings.clone()
    }

    #[cfg(test)]
    pub fn error_for_test(&self) -> Option<(String, Option<Location>)> {
        self.error.clone()
    }

    #[cfg(test)]
    pub fn record_state_for_test(&self, cx: &gpui_kit::App) -> Option<Result<(), String>> {
        self.record_state(cx)
    }

    #[cfg(test)]
    pub fn call_for_test(&self) -> Option<&str> {
        self.call.as_deref()
    }

    #[cfg(test)]
    pub fn can_compile_for_test(&self, cx: &gpui_kit::App) -> bool {
        self.can_compile(cx)
    }

    #[cfg(test)]
    pub fn confirm_for_test(&mut self) {
        self.confirmed = true;
    }

    #[cfg(test)]
    pub fn versions_for_test(&self) -> usize {
        self.versions.len()
    }

    #[cfg(test)]
    pub fn is_running_for_test(&self) -> bool {
        self.running
    }
}

impl Render for RoutineTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.phase {
            Phase::Loading => return ui::loading("Reading the definition…", cx).into_any_element(),
            Phase::Failed(e) => {
                return ui::error_state("Cannot edit this", e.clone(), Vec::new(), cx)
                    .into_any_element();
            }
            Phase::Ready => {}
        }
        let editor = self.ensure_editor(window, cx);
        self.show_error(window, cx);
        let danger = cx.theme().danger;
        let muted = cx.theme().muted_foreground;
        let error = self.error.as_ref().map(|(message, at)| match at {
            Some(at) => format!("Line {}, column {}: {message}", at.line, at.column),
            None => message.clone(),
        });
        let versions = self.show_versions.then(|| self.version_list(cx));
        v_flex()
            .size_full()
            .gap_2()
            .p_2()
            .child(Label::new(self.header.clone()).text_color(muted))
            .child(self.toolbar(cx))
            .children(versions)
            .children(error.map(|e| Label::new(e).text_color(danger)))
            .children(
                self.message
                    .clone()
                    .map(|m| Label::new(m).text_color(muted)),
            )
            .child(
                div()
                    .flex_1()
                    .child(Editor::new(&editor).h(gpui_kit::relative(1.))),
            )
            .into_any_element()
    }
}
