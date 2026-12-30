//! The "Copy to…" dialog (Phase 13f, IO-6, SC-12): copy tables or a query result to another
//! connection, database, schema or table, with the target's types mapped from the source's
//! (`saveslot-core::table_copy`), a preview of every statement, per-column type overrides for a
//! single table, and the option to copy the structure only. Nothing is written until "Copy",
//! which hands the job to the import/copy task runner.
//!
//! Guard rails apply to the target, as for edits: a read-only target is refused, a production
//! target and replacing a table must be confirmed.

use crate::i18n::t;
use gpui_kit::component::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    px,
};
use saveslot_core::load::{Creates, LoadSpec};
use saveslot_core::table_copy::{
    CopyColumn, CopyExtras, CopyMode, SourceShape, copy_ddl, load_target, map_columns,
    map_result_columns, select_from_query, select_sql,
};
use saveslot_core::timing::ActionTag;
use saveslot_core::type_map::Fidelity;
use saveslot_core::{
    AuthMethod, AuthSource, Capabilities, ColumnDef, ConnectionProfile, EngineKind, EnvTag,
    RelationRef, Secret, dialect_for,
};
use saveslot_transfer::ErrorPolicy;

use crate::import::{CopyStep, ImportJob, ImportTasks, JobSource};
use crate::notify::{Notice, Severity, notify};
use crate::profile_connections::ProfileConnections;
use crate::state::AppState;

/// What is copied.
#[derive(Debug, Clone)]
pub enum CopySource {
    /// Tables of one schema of the source database.
    Tables {
        schema: String,
        tables: Vec<RelationRef>,
    },
    /// The rows of a statement.
    Query { sql: String, label: String },
}

/// Where the dialog was opened.
#[derive(Clone)]
pub struct CopyRequest {
    /// The source connection, pointing at the source database.
    pub profile: ConnectionProfile,
    pub password: Option<Secret>,
    pub engine: EngineKind,
    pub source: CopySource,
    /// A database and schema of this connection to copy into (a table dropped on a schema).
    pub target: Option<(String, String)>,
}

/// One source table or result, once its columns are known.
struct Item {
    /// Name of the source, also the default name of the copy.
    name: String,
    /// `SELECT` of the source rows (in column order).
    sql: String,
    columns: Vec<CopySourceColumn>,
    shape: SourceShape,
}

enum CopySourceColumn {
    Table(ColumnDef),
    Result { name: String, type_name: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Probe {
    Idle,
    /// The target's password is needed before it can be reached.
    NeedsPassword,
    Connecting,
    Ready {
        engine: EngineKind,
        password: Option<Secret>,
    },
    Failed(String),
}

pub struct CopyDialog {
    req: CopyRequest,
    /// Index 0 is the source connection itself.
    targets: Vec<ConnectionProfile>,
    folders: Vec<saveslot_core::folders::FolderMeta>,
    pub target_ix: usize,
    target_db: Entity<InputState>,
    target_schema: Entity<InputState>,
    target_table: Entity<InputState>,
    password: Entity<InputState>,
    probe: Probe,
    items: Vec<Item>,
    loading: usize,
    /// Per column of a single source: the type to use instead of the mapped one.
    overrides: Vec<Entity<InputState>>,
    pub mode: CopyMode,
    pub extras: CopyExtras,
    pub structure_only: bool,
    pub skip_bad_rows: bool,
    max_errors: Entity<InputState>,
    pub production_confirmed: bool,
    pub replace_confirmed: bool,
    error: Option<String>,
    _subs: Vec<Subscription>,
    override_subs: Vec<Subscription>,
}

impl CopyDialog {
    pub fn new(req: CopyRequest, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            |value: &str, placeholder: &str, window: &mut Window, cx: &mut Context<Self>| {
                let (v, p) = (value.to_owned(), placeholder.to_owned());
                cx.new(|cx| {
                    let mut s = InputState::new(window, cx).placeholder(p);
                    s.set_value(v, window, cx);
                    s
                })
            };
        let schema = match (&req.target, &req.source) {
            (Some((_, s)), _) => s.clone(),
            (None, CopySource::Tables { schema, .. }) => schema.clone(),
            (None, CopySource::Query { .. }) => dialect_for(req.engine).default_schema().to_owned(),
        };
        let db = req
            .target
            .as_ref()
            .map_or(&req.profile.database, |(d, _)| d);
        let target_db = input(db, "Database", window, cx);
        let target_schema = input(&schema, "Schema", window, cx);
        let target_table = input("", "Table name", window, cx);
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Password of the target connection")
        });
        let max_errors = input("100", "100", window, cx);
        let mut subs = Vec::new();
        for i in [&target_schema, &target_table] {
            subs.push(cx.subscribe(i, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }));
        }
        subs.push(cx.subscribe(&target_db, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Blur) {
                this.probe(cx);
            }
        }));
        let mut d = Self {
            targets: vec![req.profile.clone()],
            req,
            folders: Vec::new(),
            target_ix: 0,
            target_db,
            target_schema,
            target_table,
            password,
            probe: Probe::Idle,
            items: Vec::new(),
            loading: 0,
            overrides: Vec::new(),
            mode: CopyMode::Create,
            extras: CopyExtras {
                indexes: true,
                foreign_keys: false,
            },
            structure_only: false,
            skip_bad_rows: false,
            max_errors,
            production_confirmed: false,
            replace_confirmed: false,
            error: None,
            _subs: subs,
            override_subs: Vec::new(),
        };
        d.load_targets(cx);
        d.load_sources(window, cx);
        d.probe(cx);
        d
    }

    /// The saved connections (read off the UI thread) that rows can be written to.
    fn load_targets(&mut self, cx: &mut Context<Self>) {
        let store = cx.global::<AppState>().store.clone();
        let own = self.req.profile.id;
        let shared: Vec<ConnectionProfile> = crate::workspace_state::current(cx)
            .map(|w| w.read(cx).sources().cloned().collect())
            .unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move { store.load_connections() })
                .await;
            this.update(cx, |this, cx| {
                let mut others: Vec<ConnectionProfile> = loaded
                    .profiles
                    .into_iter()
                    .chain(shared)
                    .filter(|p| p.id != own)
                    .filter(|p| p.capabilities().contains(Capabilities::RUNS_STATEMENTS))
                    .collect();
                others.sort_by_key(|a| a.name.to_lowercase());
                this.targets.truncate(1);
                this.targets.extend(others);
                this.folders = loaded.folders;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Read the source's columns, keys and indexes (tables) or result columns (a query).
    fn load_sources(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (rt, profile, password) = (
            cx.global::<AppState>().runtime.clone(),
            self.req.profile.clone(),
            self.req.password.clone(),
        );
        let source = self.req.source.clone();
        let db = self.req.profile.database.clone();
        self.loading = 1;
        cx.spawn_in(window, async move |this, cx| {
            let items = async {
                let s = crate::op_log::connect_in(
                    &rt,
                    &profile,
                    password,
                    &ActionTag::new(t!("action-prepare-copy")),
                )
                .await?;
                let mut items = Vec::new();
                match &source {
                    CopySource::Tables { schema, tables } => {
                        for t in tables {
                            let d = s.describe_table(&db, schema, &t.name).await?;
                            let columns: Vec<ColumnDef> =
                                d.columns.iter().filter(|c| !c.hidden).cloned().collect();
                            items.push(Item {
                                name: t.name.clone(),
                                sql: String::new(),
                                shape: SourceShape::of(&d),
                                columns: columns.into_iter().map(CopySourceColumn::Table).collect(),
                            });
                        }
                    }
                    CopySource::Query { sql, label } => {
                        let probe = format!("SELECT * FROM ({sql}) AS saveslot_t LIMIT 0");
                        let rs = s.query(&probe, 1).await?;
                        items.push(Item {
                            name: label.clone(),
                            sql: sql.clone(),
                            shape: SourceShape::default(),
                            columns: rs
                                .columns
                                .iter()
                                .map(|c| CopySourceColumn::Result {
                                    name: c.name.clone(),
                                    type_name: c.type_name.clone().unwrap_or_else(|| "text".into()),
                                })
                                .collect(),
                        });
                    }
                }
                s.close();
                Ok::<_, saveslot_core::CoreError>(items)
            }
            .await;
            this.update_in(cx, |this, window, cx| {
                this.loading = 0;
                match items {
                    Ok(items) => {
                        if let [one] = items.as_slice() {
                            let name = default_copy_name(one, &this.req);
                            this.target_table
                                .update(cx, |s, cx| s.set_value(name, window, cx));
                            this.make_overrides(one.columns.len(), window, cx);
                        }
                        this.items = items;
                    }
                    Err(e) => this.error = Some(format!("The source could not be read: {e}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn make_overrides(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.overrides = (0..n)
            .map(|_| cx.new(|cx| InputState::new(window, cx).placeholder("mapped type")))
            .collect();
        self.override_subs = self
            .overrides
            .iter()
            .map(|i| {
                cx.subscribe(i, |_, _, ev: &InputEvent, cx| {
                    if matches!(ev, InputEvent::Change) {
                        cx.notify();
                    }
                })
            })
            .collect();
    }

    fn target_profile(&self, cx: &gpui_kit::App) -> Option<ConnectionProfile> {
        let mut p = self.targets.get(self.target_ix)?.clone();
        let db = self.target_db.read(cx).value().trim().to_owned();
        if !db.is_empty() && p.engine.is_networked() {
            p.database = db;
        }
        let st = cx.global::<AppState>();
        st.settings.user.apply_to_profile(&mut p);
        st.with_proxy_secret(&mut p);
        p.color =
            saveslot_core::folders::effective_color(p.color, p.folder.as_deref(), &self.folders);
        Some(p)
    }

    pub fn choose_target(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.target_ix = ix;
        let db = self
            .targets
            .get(ix)
            .map(|p| p.database.clone())
            .unwrap_or_default();
        self.target_db
            .update(cx, |s, cx| s.set_value(db, window, cx));
        if ix != 0 {
            let schema = self
                .targets
                .get(ix)
                .map(|p| dialect_for(p.engine).default_schema().to_owned())
                .unwrap_or_default();
            self.target_schema
                .update(cx, |s, cx| s.set_value(schema, window, cx));
        }
        self.password
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.probe(cx);
    }

    /// Reach the target once, for its engine (the types and DDL depend on it), using the
    /// password the connection is set up with or the one typed in the dialog.
    fn probe(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.target_profile(cx) else {
            return;
        };
        let typed = self.password.read(cx).value().to_string();
        let password = if self.target_ix == 0 {
            Some(self.req.password.clone())
        } else if profile.auth != AuthMethod::Password {
            Some(None)
        } else if !typed.is_empty() {
            Some(Some(Secret::new(typed)))
        } else {
            let st = cx.global::<AppState>();
            match &profile.auth_source {
                AuthSource::AskEveryTime => None,
                AuthSource::RememberUntilRestart => st.session_secret(profile.id).map(Some),
                AuthSource::Keychain => st.secret_for(&profile).map(Some),
                AuthSource::PgPass
                | AuthSource::EnvVar { .. }
                | AuthSource::Command { .. }
                | AuthSource::MyCnf => {
                    // Looked up by the connect below, off the UI thread.
                    Some(None)
                }
            }
        };
        let Some(password) = password else {
            self.probe = Probe::NeedsPassword;
            cx.notify();
            return;
        };
        let external = self.target_ix != 0
            && profile.auth == AuthMethod::Password
            && profile.auth_source.is_external()
            && password.is_none();
        self.probe = Probe::Connecting;
        let rt = cx.global::<AppState>().runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = async {
                let password = if external {
                    let p = profile.clone();
                    let s = cx
                        .background_spawn(async move { saveslot_store::resolve_external(&p) })
                        .await
                        .map_err(|e| format!("The password could not be looked up: {e}"))?;
                    Some(s)
                } else {
                    password
                };
                let s = crate::op_log::connect_in(
                    &rt,
                    &profile,
                    password.clone(),
                    &ActionTag::new(t!("action-test-connection-plain")),
                )
                .await
                .map_err(|e| e.to_string())?;
                let engine = s.info().engine;
                s.close();
                Ok::<_, String>((engine, password))
            }
            .await;
            this.update(cx, |this, cx| {
                this.probe = match res {
                    Ok((engine, password)) => Probe::Ready { engine, password },
                    Err(e) => Probe::Failed(e),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn target_engine(&self) -> Option<EngineKind> {
        match &self.probe {
            Probe::Ready { engine, .. } => Some(*engine),
            _ => None,
        }
    }

    /// The copy as set up: one step per source, the foreign keys and what was skipped.
    pub fn plan(&self, cx: &gpui_kit::App) -> Result<CopyPlan, String> {
        let to = self
            .target_engine()
            .ok_or("The target connection has not been reached yet.")?;
        if self.items.is_empty() {
            return Err(if self.loading > 0 {
                "Reading the source…".into()
            } else {
                "There is nothing to copy.".into()
            });
        }
        let schema = self.target_schema.read(cx).value().trim().to_owned();
        let schema = (!schema.is_empty()).then_some(schema);
        let single = self.items.len() == 1;
        let mut plan = CopyPlan::default();
        for item in &self.items {
            let name = if single {
                self.target_table.read(cx).value().trim().to_owned()
            } else {
                item.name.clone()
            };
            if name.is_empty() {
                return Err("Name the target table.".into());
            }
            let overrides: Vec<Option<String>> = if single {
                self.overrides
                    .iter()
                    .map(|i| {
                        let v = i.read(cx).value().trim().to_owned();
                        (!v.is_empty()).then_some(v)
                    })
                    .collect()
            } else {
                vec![]
            };
            let columns = columns_of(item, self.req.engine, to, &overrides);
            let target = load_target(schema.as_deref(), &name, &columns);
            let ddl = copy_ddl(to, &target, &columns, self.mode, &item.shape, self.extras)
                .map_err(|e| e.to_string())?;
            let from = self.req.engine;
            let sql = match &self.req.source {
                CopySource::Tables { schema, .. } => {
                    select_sql(from, to, schema, &item.name, &columns)
                }
                CopySource::Query { .. } => select_from_query(from, to, &item.sql, &columns),
            }
            .map_err(|e| e.to_string())?;
            plan.script.push(ddl.script());
            plan.skipped
                .extend(ddl.skipped.iter().map(|s| format!("{name}: {s}")));
            plan.foreign_keys.extend(ddl.foreign_keys);
            plan.columns.push(columns);
            plan.steps.push(CopyStep {
                sql,
                structure_only: self.structure_only,
                spec: LoadSpec {
                    target,
                    creates: match self.mode {
                        CopyMode::Create => Some(Creates::NewTable),
                        CopyMode::Replace => Some(Creates::Replacement),
                        CopyMode::Append => None,
                    },
                    setup_sql: ddl.setup,
                    finish_sql: ddl.finish,
                    truncate: false,
                    disable_triggers: false,
                    commit_every: None,
                },
            });
        }
        Ok(plan)
    }

    /// The job as set up, or what is missing.
    pub fn job(
        &self,
        cx: &gpui_kit::App,
    ) -> Result<(ImportJob, ConnectionProfile, Option<Secret>), String> {
        let profile = self
            .target_profile(cx)
            .ok_or("Choose a target connection.")?;
        if profile.read_only {
            return Err(format!(
                "{} is read-only, so nothing can be copied into it.",
                profile.name
            ));
        }
        let Probe::Ready { password, .. } = &self.probe else {
            return Err("The target connection has not been reached yet.".into());
        };
        if profile.color == EnvTag::Prod && !self.production_confirmed {
            return Err("The target is a production connection: confirm the copy first.".into());
        }
        if self.mode == CopyMode::Replace && !self.replace_confirmed {
            return Err("Confirm that the target table is dropped and created again.".into());
        }
        if self.structure_only && self.mode == CopyMode::Append {
            return Err(
                "Copying the structure only needs a new table: choose create or replace.".into(),
            );
        }
        let plan = self.plan(cx)?;
        let policy = if self.skip_bad_rows {
            ErrorPolicy::SkipAndLog {
                max_errors: self
                    .max_errors
                    .read(cx)
                    .value()
                    .trim()
                    .parse()
                    .map_err(|_| "The most rows to skip must be a number.".to_owned())?,
            }
        } else {
            ErrorPolicy::Stop
        };
        let title = plan
            .steps
            .iter()
            .map(|s| match &s.spec.target.schema {
                Some(sc) => format!("{sc}.{}", s.spec.target.table),
                None => s.spec.target.table.clone(),
            })
            .collect::<Vec<_>>()
            .join(", ");
        let label = match &self.req.source {
            CopySource::Tables { schema, .. } => {
                format!(
                    "{} ({}, {schema})",
                    self.req.profile.name, self.req.profile.database
                )
            }
            CopySource::Query { label, .. } => format!("{label} on {}", self.req.profile.name),
        };
        let job = ImportJob {
            title,
            database: profile.database.clone(),
            source: JobSource::Copy {
                profile: Box::new(self.req.profile.clone()),
                password: self.req.password.clone(),
                label,
                steps: plan.steps,
                foreign_keys: plan.foreign_keys,
            },
            policy,
        };
        Ok((job, profile, password.clone()))
    }

    pub fn start(&mut self, cx: &mut Context<Self>) -> Result<u64, String> {
        let (job, profile, password) = self.job(cx)?;
        let tasks = ImportTasks::global(cx);
        Ok(tasks.update(cx, |t, cx| t.start(job, profile, password, cx)))
    }
}

/// Everything the dialog would do.
#[derive(Debug, Default)]
pub struct CopyPlan {
    pub steps: Vec<CopyStep>,
    pub foreign_keys: Vec<String>,
    pub skipped: Vec<String>,
    pub script: Vec<String>,
    pub columns: Vec<Vec<CopyColumn>>,
}

fn columns_of(
    item: &Item,
    from: EngineKind,
    to: EngineKind,
    overrides: &[Option<String>],
) -> Vec<CopyColumn> {
    let defs: Vec<ColumnDef> = item
        .columns
        .iter()
        .filter_map(|c| match c {
            CopySourceColumn::Table(d) => Some(d.clone()),
            CopySourceColumn::Result { .. } => None,
        })
        .collect();
    if defs.len() == item.columns.len() {
        return map_columns(from, to, &defs, overrides);
    }
    let pairs: Vec<(String, String)> = item
        .columns
        .iter()
        .map(|c| match c {
            CopySourceColumn::Table(d) => (d.name.clone(), d.type_name.clone()),
            CopySourceColumn::Result { name, type_name } => (name.clone(), type_name.clone()),
        })
        .collect();
    map_result_columns(from, to, &pairs, overrides)
}

/// The copy's name: the source's, or `<name>_copy` when it would land on itself.
fn default_copy_name(item: &Item, req: &CopyRequest) -> String {
    match &req.source {
        CopySource::Tables { schema, .. }
            if req
                .target
                .as_ref()
                .is_none_or(|(d, t)| t == schema && *d == req.profile.database) =>
        {
            format!("{}_copy", item.name)
        }
        CopySource::Tables { .. } => item.name.clone(),
        CopySource::Query { .. } => "query_result".into(),
    }
}

fn choice(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    cx: &mut Context<CopyDialog>,
    set: impl Fn(&mut CopyDialog, &mut Window, &mut Context<CopyDialog>) + 'static,
) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .label(label)
        .selected(on)
        .on_click(cx.listener(move |this, _, window, cx| {
            set(this, window, cx);
            cx.notify();
        }))
}

fn flag(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<String>,
    on: bool,
    cx: &mut Context<CopyDialog>,
    set: impl Fn(&mut CopyDialog, bool) + 'static,
) -> Checkbox {
    Checkbox::new(id)
        .label(label.into())
        .checked(on)
        .on_click(cx.listener(move |this, v: &bool, _, cx| {
            set(this, *v);
            cx.notify();
        }))
}

#[track_caller]
fn row(label: &'static str) -> gpui_kit::Div {
    h_flex()
        .gap_2()
        .items_start()
        .child(div().w(px(120.)).child(crate::ui::named_label(label)))
}

impl Render for CopyDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger, warning, border) = (
            cx.theme().muted_foreground,
            cx.theme().danger,
            cx.theme().warning,
            cx.theme().border,
        );
        let single = self.items.len() == 1;
        let source = match &self.req.source {
            CopySource::Tables { schema, tables } if tables.len() == 1 => {
                format!(
                    "Table {schema}.{} on {}",
                    tables[0].name, self.req.profile.name
                )
            }
            CopySource::Tables { schema, tables } => {
                format!(
                    "{} tables of {schema} on {}",
                    tables.len(),
                    self.req.profile.name
                )
            }
            CopySource::Query { label, .. } => format!("{label} on {}", self.req.profile.name),
        };
        let mut body = v_flex()
            .gap_2()
            .w_full()
            .child(row("Copy").child(Label::new(source)));
        // Target connection.
        let targets = h_flex().gap_1().flex_wrap().max_w(px(640.)).children(
            self.targets.iter().enumerate().map(|(i, p)| {
                let label = if i == 0 {
                    format!("This connection ({})", p.name)
                } else {
                    p.name.clone()
                };
                choice(
                    ("target", i),
                    label,
                    i == self.target_ix,
                    cx,
                    move |d, w, cx| d.choose_target(i, w, cx),
                )
            }),
        );
        body = body.child(row("To connection").child(targets));
        let is_file_target = self
            .targets
            .get(self.target_ix)
            .is_some_and(|p| !p.engine.is_networked());
        if !is_file_target {
            body = body
                .child(row("Database").child(div().w(px(240.)).child(Input::new(&self.target_db))));
        }
        body = body
            .child(row("Schema").child(div().w(px(240.)).child(Input::new(&self.target_schema))));
        if single {
            body = body
                .child(row("Table").child(div().w(px(240.)).child(Input::new(&self.target_table))));
        } else if !self.items.is_empty() {
            body = body.child(
                row("Tables").child(Label::new("Each table keeps its name.").text_color(muted)),
            );
        }
        let status: Option<(String, gpui_kit::Hsla)> = match &self.probe {
            Probe::Idle => None,
            Probe::Connecting => Some(("Connecting to the target…".into(), muted)),
            Probe::NeedsPassword => Some(("This connection asks for its password:".into(), muted)),
            Probe::Ready { engine, .. } => {
                Some((format!("Target: {}", engine.display_name()), muted))
            }
            Probe::Failed(e) => Some((format!("The target cannot be reached: {e}"), danger)),
        };
        if let Some((text, color)) = status {
            body = body.child(row("").child(Label::new(text).text_color(color)));
        }
        if matches!(self.probe, Probe::NeedsPassword | Probe::Failed(_)) && self.target_ix != 0 {
            body = body.child(
                row("Password").child(
                    h_flex()
                        .gap_2()
                        .child(div().w(px(240.)).child(Input::new(&self.password)))
                        .child(
                            Button::new("copy-connect")
                                .small()
                                .label("Connect")
                                .on_click(cx.listener(|this, _, _, cx| this.probe(cx))),
                        ),
                ),
            );
        }
        // Mode and options.
        body = body
            .child(
                row("Table").child(h_flex().gap_1().children(CopyMode::ALL.iter().map(|&m| {
                    choice(m.label(), m.label(), m == self.mode, cx, move |d, _, _| {
                        d.mode = m
                    })
                }))),
            )
            .child(
                row("Options").child(
                    v_flex()
                        .gap_1()
                        .child(flag(
                            "idx",
                            "Copy indexes and unique keys",
                            self.extras.indexes,
                            cx,
                            |d, v| d.extras.indexes = v,
                        ))
                        .child(flag(
                            "fks",
                            "Copy foreign keys (to tables of the same names next to the copy)",
                            self.extras.foreign_keys,
                            cx,
                            |d, v| d.extras.foreign_keys = v,
                        ))
                        .child(flag(
                            "structure",
                            "Structure only: create the table, copy no rows",
                            self.structure_only,
                            cx,
                            |d, v| d.structure_only = v,
                        ))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(flag(
                                    "skip",
                                    "Skip rows the target refuses, stop after",
                                    self.skip_bad_rows,
                                    cx,
                                    |d, v| d.skip_bad_rows = v,
                                ))
                                .child(div().w(px(80.)).child(Input::new(&self.max_errors))),
                        ),
                ),
            );
        if self.mode == CopyMode::Replace {
            body = body.child(flag(
                "replace-ok",
                "I understand the target table is dropped and created again",
                self.replace_confirmed,
                cx,
                |d, v| d.replace_confirmed = v,
            ));
        }
        if self
            .target_profile(cx)
            .is_some_and(|p| p.color == EnvTag::Prod)
        {
            body = body.child(flag(
                "prod-ok",
                "The target is a production connection: I want to write to it",
                self.production_confirmed,
                cx,
                |d, v| d.production_confirmed = v,
            ));
        }
        let plan = self.plan(cx);
        // Columns and their mapped types (one source: with overrides).
        if let Ok(p) = &plan
            && single
            && let Some(cols) = p.columns.first()
        {
            let mut list = v_flex()
                .id("copy-cols")
                .max_h(px(180.))
                .overflow_y_scroll()
                .gap_1();
            for (i, c) in cols.iter().enumerate() {
                let mark = match c.target.fidelity {
                    Fidelity::Exact => "",
                    Fidelity::Approximate => "  ≈ may change values",
                    Fidelity::Chosen => "  (your choice)",
                };
                list = list.child(
                    h_flex()
                        .id(("copy-col", i))
                        .gap_2()
                        .child(div().w(px(160.)).child(c.name.clone()))
                        .child(
                            div()
                                .w(px(180.))
                                .text_color(muted)
                                .child(c.source_type.clone()),
                        )
                        .child(div().w(px(16.)).child("→"))
                        .child(div().w(px(160.)).child(c.target.name.clone()))
                        .when_some(self.overrides.get(i), |r, input| {
                            r.child(div().w(px(150.)).child(Input::new(input)))
                        })
                        .child(Label::new(mark).text_color(warning)),
                );
            }
            body = body.child(row("Columns").child(list));
        }
        match &plan {
            Ok(p) => {
                let text = p.script.join("\n\n");
                if !text.is_empty() {
                    body = body.child(
                        div()
                            .id("copy-ddl")
                            .max_h(px(200.))
                            .overflow_y_scroll()
                            .border_1()
                            .border_color(border)
                            .p_2()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(px(12.))
                            .child(text),
                    );
                }
                body = body.children(p.skipped.iter().enumerate().map(|(n, s)| {
                    Label::new(format!("Not copied: {s}"))
                        .id(("not-copied", n))
                        .text_color(warning)
                }));
            }
            Err(e) if !matches!(self.probe, Probe::Failed(_) | Probe::NeedsPassword) => {
                body = body.child(Label::new(e.clone()).text_color(muted));
            }
            Err(_) => {}
        }
        if let Some(e) = &self.error {
            body = body.child(Label::new(e.clone()).text_color(danger));
        }
        body.child(
            h_flex()
                .gap_2()
                .child(div().flex_1())
                .child(
                    Button::new("copy-cancel")
                        .small()
                        .label("Cancel")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("copy-go")
                        .small()
                        .primary()
                        .label("Copy")
                        .on_click(cx.listener(|this, _, window, cx| match this.start(cx) {
                            Ok(_) => {
                                window.close_dialog(cx);
                                notify(
                                    window,
                                    cx,
                                    Notice::new(
                                        Severity::Info,
                                        "Copy started",
                                        "Progress is shown in the status bar.",
                                    ),
                                );
                            }
                            Err(e) => {
                                this.error = Some(e);
                                cx.notify();
                            }
                        })),
                ),
        )
    }
}

/// The request for copying from database `db` of the connected profile.
pub fn request_for(
    conns: &Entity<ProfileConnections>,
    db: &str,
    source: CopySource,
    target: Option<(String, String)>,
    cx: &gpui_kit::App,
) -> CopyRequest {
    let c = conns.read(cx);
    let (profile, password) = c.connection_params(db);
    CopyRequest {
        profile,
        password,
        engine: c.session.info().engine,
        source,
        target,
    }
}

pub fn open_copy_dialog(
    req: CopyRequest,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Entity<CopyDialog> {
    let dialog = cx.new(|cx| CopyDialog::new(req, window, cx));
    let d2 = dialog.clone();
    window.open_dialog(cx, move |d, _, _| {
        d.title("Copy to…").width(px(860.)).child(d2.clone())
    });
    dialog
}

#[cfg(test)]
impl CopyDialog {
    pub fn ready_for_test(&self) -> bool {
        self.loading == 0 && !self.items.is_empty() && self.target_engine().is_some()
    }

    pub fn set_target_for_test(
        &mut self,
        schema: &str,
        table: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (s, t) = (schema.to_owned(), table.to_owned());
        self.target_schema
            .update(cx, |i, cx| i.set_value(s, window, cx));
        self.target_table
            .update(cx, |i, cx| i.set_value(t, window, cx));
    }

    pub fn set_override_for_test(
        &mut self,
        column: usize,
        ty: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ty = ty.to_owned();
        if let Some(i) = self.overrides.get(column) {
            i.update(cx, |i, cx| i.set_value(ty, window, cx));
        }
    }

    pub fn script_for_test(&self, cx: &gpui_kit::App) -> Result<String, String> {
        self.plan(cx).map(|p| p.script.join("\n\n"))
    }

    pub fn target_names_for_test(&self) -> Vec<String> {
        self.targets.iter().map(|p| p.name.clone()).collect()
    }
}
