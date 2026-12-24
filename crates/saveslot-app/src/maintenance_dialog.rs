//! Maintenance actions of a relation (Phase 15q, ADR-077): choose the scope and the action, set
//! its options, read the exact statement, then copy it, open it in a console, or run it as a
//! background task. What runs is the previewed text.

use crate::i18n::t;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, EventEmitter, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, Window, div, px,
};
use saveslot_core::maintenance::{
    Action, Refusal, Statement, Target, VacuumOptions, offered, statement,
};
use saveslot_core::tasks::TaskKind;
use saveslot_core::timing::ActionTag;
use saveslot_core::{Capabilities, EngineKind, EnvTag, RelationKind, RelationRef};
use saveslot_store::HistoryEntry;

use crate::dump_dialog::{RunJob, ToolJob, ToolRuns};
use crate::notify::{Notice, Severity, notify};
use crate::profile_connections::ProfileConnections;
use crate::state::AppState;

pub enum MaintenanceEvent {
    /// Put this statement in a new console without running it.
    OpenInConsole { database: String, sql: String },
}

/// What the dialog was opened on: a table or view, an index, a schema or the database.
#[derive(Clone)]
pub enum Origin {
    Relation(RelationRef),
    Index {
        database: String,
        schema: String,
        table: String,
        name: String,
    },
    Schema {
        database: String,
        schema: String,
    },
    Database(String),
}

type Scopes = Vec<(&'static str, Target)>;

impl Origin {
    /// The relation the dialog keeps for its title and checks, and the scopes it can act on,
    /// narrowest first. Only a table or view has a name of its own.
    fn into_parts(self) -> (RelationRef, Scopes) {
        let bare = |database: &str, schema: &str, name: &str| RelationRef {
            database: database.to_owned(),
            schema: schema.to_owned(),
            name: name.to_owned(),
            kind: RelationKind::Table,
        };
        match self {
            Origin::Relation(table) => {
                let mv = table.kind == RelationKind::MaterializedView;
                let (schema, name) = (table.schema.clone(), table.name.clone());
                let own = if mv {
                    Target::MaterializedView { schema, name }
                } else {
                    Target::Table { schema, name }
                };
                let scopes = vec![
                    (if mv { "This view" } else { "This table" }, own),
                    ("Its schema", Target::Schema(table.schema.clone())),
                    ("The database", Target::Database(table.database.clone())),
                ];
                (table, scopes)
            }
            Origin::Index {
                database,
                schema,
                table,
                name,
            } => (
                bare(&database, &schema, &name),
                vec![
                    (
                        "This index",
                        Target::Index {
                            schema: schema.clone(),
                            table,
                            name,
                        },
                    ),
                    ("Its schema", Target::Schema(schema)),
                    ("The database", Target::Database(database)),
                ],
            ),
            Origin::Schema { database, schema } => (
                bare(&database, &schema, ""),
                vec![
                    ("This schema", Target::Schema(schema)),
                    ("The database", Target::Database(database)),
                ],
            ),
            Origin::Database(database) => (
                bare(&database, "", ""),
                vec![("The database", Target::Database(database))],
            ),
        }
    }

    fn title(&self) -> String {
        match self {
            Origin::Relation(t) => format!("{}.{}", t.schema, t.name),
            Origin::Index { schema, name, .. } => format!("{schema}.{name}"),
            Origin::Schema { schema, .. } => format!("schema {schema}"),
            Origin::Database(d) => format!("database {d}"),
        }
    }
}

/// Which tree nodes besides tables have something to maintain.
pub(crate) struct MaintenanceMenus {
    pub schema: bool,
    pub database: bool,
    pub index: bool,
}

pub(crate) fn maintenance_menus(engine: EngineKind) -> MaintenanceMenus {
    let has = |target: Target| !offered(engine, &target).is_empty();
    MaintenanceMenus {
        schema: has(Target::Schema(String::new())),
        database: has(Target::Database(String::new())),
        index: has(Target::Index {
            schema: String::new(),
            table: String::new(),
            name: String::new(),
        }),
    }
}

pub struct MaintenanceDialog {
    conns: Entity<ProfileConnections>,
    table: RelationRef,
    engine: EngineKind,
    pg_major: Option<u32>,
    scopes: Vec<(&'static str, Target)>,
    scope: usize,
    /// Index into the actions the scope offers.
    choice: usize,
    vacuum: VacuumOptions,
    verbose: bool,
    concurrently: bool,
    split: Entity<InputState>,
    unique_index: bool,
    confirmed: bool,
    message: Option<String>,
}

impl EventEmitter<MaintenanceEvent> for MaintenanceDialog {}

fn major(version: &str) -> Option<u32> {
    version.split('.').next()?.parse().ok()
}

impl MaintenanceDialog {
    pub fn new(
        conns: Entity<ProfileConnections>,
        origin: Origin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (table, mut scopes) = origin.into_parts();
        let (engine, version, caps) = {
            let c = conns.read(cx);
            let info = c.session.info();
            (info.engine, info.server_version.clone(), info.capabilities)
        };
        // Some engines maintain tables only: offer no scope that would have nothing to do.
        if scopes.iter().any(|(_, t)| !offered(engine, t).is_empty()) {
            scopes.retain(|(_, t)| !offered(engine, t).is_empty());
        }
        let split =
            cx.new(|cx| InputState::new(window, cx).placeholder("Key values, comma-separated"));
        let mut this = Self {
            conns,
            table,
            engine,
            pg_major: major(&version).filter(|_| caps.contains(Capabilities::VACUUM_OPTIONS)),
            scopes,
            scope: 0,
            choice: 0,
            vacuum: VacuumOptions::default(),
            verbose: false,
            concurrently: false,
            split,
            unique_index: false,
            confirmed: false,
            message: None,
        };
        this.read_unique_index(cx);
        this
    }

    /// Whether a materialised view can refresh concurrently: the server knows.
    fn read_unique_index(&mut self, cx: &mut Context<Self>) {
        if self.table.kind != RelationKind::MaterializedView {
            return;
        }
        let weak = self.conns.downgrade();
        let (db, schema, name) = (
            self.table.database.clone(),
            self.table.schema.clone(),
            self.table.name.clone(),
        );
        cx.spawn(async move |this, cx| {
            let found = async {
                let tag = ActionTag::new(t!("action-check-table", target = name.clone()));
                let s = ProfileConnections::session_in(&weak, cx, &db, &tag).await?;
                s.has_unique_index(&schema, &name).await
            }
            .await
            .unwrap_or(false);
            this.update(cx, |t, cx| {
                t.unique_index = found;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn actions(&self) -> Vec<Action> {
        offered(self.engine, &self.scopes[self.scope].1)
    }

    /// The action as the options have it.
    fn action(&self, cx: &gpui_kit::App) -> Option<Action> {
        let base = self.actions().into_iter().nth(self.choice)?;
        Some(match base {
            Action::Vacuum(_) => Action::Vacuum(self.vacuum.clone()),
            Action::Analyze { .. } => Action::Analyze {
                verbose: self.verbose,
            },
            Action::Reindex { .. } => Action::Reindex {
                concurrently: self.concurrently,
            },
            Action::Refresh { .. } => Action::Refresh {
                concurrently: self.concurrently,
            },
            Action::SplitAt { .. } => Action::SplitAt {
                values: self
                    .split
                    .read(cx)
                    .value()
                    .split(',')
                    .map(|v| v.trim().to_owned())
                    .filter(|v| !v.is_empty())
                    .collect(),
            },
            other => other,
        })
    }

    pub fn statement(&self, cx: &gpui_kit::App) -> Result<Statement, Refusal> {
        let action = self
            .action(cx)
            .ok_or_else(|| Refusal("Nothing to do here.".into()))?;
        statement(
            self.engine,
            self.pg_major,
            &self.scopes[self.scope].1,
            &action,
            self.unique_index,
        )
    }

    fn refusal(&self, cx: &gpui_kit::App) -> Option<&'static str> {
        let c = self.conns.read(cx);
        c.profile
            .read_only
            .then_some("This connection is read-only, so maintenance cannot run on it.")
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(why) = self.refusal(cx) {
            self.message = Some(why.to_owned());
            cx.notify();
            return;
        }
        let Ok(st) = self.statement(cx) else { return };
        let (profile, password) = self.conns.read(cx).connection_params(&self.table.database);
        if profile.color == EnvTag::Prod && !self.confirmed {
            self.message = Some("This is a production connection: confirm first.".into());
            cx.notify();
            return;
        }
        // The history keeps the statement; it holds no values or secrets.
        let entry = HistoryEntry {
            ts: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            profile_id: self.conns.read(cx).profile.id.to_string(),
            database: self.table.database.clone(),
            sql: st.sql.clone(),
            duration_ms: 0,
            outcome: "unknown".into(),
            rows: None,
            truncated: false,
        };
        if let Err(e) = cx.global::<AppState>().history.append(entry.clone()) {
            tracing::warn!(error = %e, "could not write query history");
        }
        let job = ToolJob {
            kind: TaskKind::Maintenance,
            title: format!("Maintenance: {}", st.sql),
            database: self.table.database.clone(),
            result: None,
            run: RunJob::Statements {
                profile,
                password,
                statements: vec![st.sql],
            },
        };
        ToolRuns::global(cx).update(cx, |r, cx| r.start_recorded(job, entry, cx));
        window.close_dialog(cx);
        notify(
            window,
            cx,
            Notice::new(
                Severity::Info,
                "Maintenance started",
                "Follow it in Background tasks.",
            ),
        );
    }

    #[cfg(test)]
    pub fn scopes_for_test(&self) -> Vec<&'static str> {
        self.scopes.iter().map(|(label, _)| *label).collect()
    }

    #[cfg(test)]
    pub fn run_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run(window, cx)
    }

    #[cfg(test)]
    pub fn message_for_test(&self) -> Option<&str> {
        self.message.as_deref()
    }
}

fn action_label(a: &Action) -> &'static str {
    match a {
        Action::Vacuum(_) => "Vacuum",
        Action::Analyze { .. } => "Analyze",
        Action::Reindex { .. } => "Reindex",
        Action::Refresh { .. } => "Refresh",
        Action::SplitAt { .. } => "Split at",
        Action::Scatter => "Scatter",
        Action::Optimize => "Optimize",
        Action::Check => "Check",
        Action::Repair => "Repair",
    }
}

impl Render for MaintenanceDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger, warning) = {
            let t = cx.theme();
            (t.muted_foreground, t.danger, t.warning)
        };
        let prod = self.conns.read(cx).profile.color == EnvTag::Prod;
        let mut scopes = h_flex()
            .gap_1()
            .child(Label::new("Scope").text_color(muted));
        for (i, (label, _)) in self.scopes.iter().enumerate() {
            scopes = scopes.child(
                Button::new(SharedString::from(format!("maint-scope-{i}")))
                    .small()
                    .ghost()
                    .selected(self.scope == i)
                    .label(*label)
                    .on_click(cx.listener(move |t, _, _, cx| {
                        t.scope = i;
                        t.choice = 0;
                        cx.notify();
                    })),
            );
        }
        let mut actions = h_flex()
            .gap_1()
            .child(Label::new("Action").text_color(muted));
        for (i, a) in self.actions().iter().enumerate() {
            actions = actions.child(
                Button::new(SharedString::from(format!("maint-action-{i}")))
                    .small()
                    .ghost()
                    .selected(self.choice == i)
                    .label(action_label(a))
                    .on_click(cx.listener(move |t, _, _, cx| {
                        t.choice = i;
                        cx.notify();
                    })),
            );
        }
        let mut options = h_flex().gap_3();
        let check = |id: &'static str,
                     label: &'static str,
                     on: bool,
                     cx: &mut Context<Self>,
                     f: fn(&mut Self, bool)| {
            Checkbox::new(id)
                .label(label)
                .checked(on)
                .on_click(cx.listener(move |t, v: &bool, _, cx| {
                    f(t, *v);
                    cx.notify();
                }))
        };
        match self.actions().into_iter().nth(self.choice) {
            Some(Action::Vacuum(_)) => {
                if self
                    .conns
                    .read(cx)
                    .session
                    .info()
                    .capabilities
                    .contains(Capabilities::VACUUM_OPTIONS)
                {
                    options = options
                        .child(check("m-full", "Full", self.vacuum.full, cx, |t, v| {
                            t.vacuum.full = v
                        }))
                        .child(check(
                            "m-freeze",
                            "Freeze",
                            self.vacuum.freeze,
                            cx,
                            |t, v| t.vacuum.freeze = v,
                        ))
                        .child(check(
                            "m-analyze",
                            "Analyze",
                            self.vacuum.analyze,
                            cx,
                            |t, v| t.vacuum.analyze = v,
                        ))
                        .child(check(
                            "m-verbose",
                            "Verbose",
                            self.vacuum.verbose,
                            cx,
                            |t, v| t.vacuum.verbose = v,
                        ))
                        .child(check(
                            "m-nocleanup",
                            "Skip index cleanup",
                            self.vacuum.index_cleanup == Some(false),
                            cx,
                            |t, v| t.vacuum.index_cleanup = v.then_some(false),
                        ));
                }
            }
            Some(Action::Analyze { .. })
                if self
                    .conns
                    .read(cx)
                    .session
                    .info()
                    .capabilities
                    .contains(Capabilities::VACUUM_OPTIONS) =>
            {
                options =
                    options.child(check("m-averbose", "Verbose", self.verbose, cx, |t, v| {
                        t.verbose = v
                    }));
            }
            Some(Action::Reindex { .. }) | Some(Action::Refresh { .. })
                if self
                    .conns
                    .read(cx)
                    .session
                    .info()
                    .capabilities
                    .contains(Capabilities::CONCURRENT_INDEX) =>
            {
                options = options.child(check(
                    "m-conc",
                    "Concurrently",
                    self.concurrently,
                    cx,
                    |t, v| t.concurrently = v,
                ));
            }
            Some(Action::SplitAt { .. }) => {
                options = options.child(div().w(px(420.)).child(Input::new(&self.split)));
            }
            _ => {}
        }
        let statement = self.statement(cx);
        let preview = match &statement {
            Ok(s) => Label::new(s.sql.clone()),
            Err(e) => Label::new(e.to_string()).text_color(danger),
        };
        let mut col = v_flex()
            .gap_2()
            .p_2()
            .child(Label::new(format!(
                "{}.{}",
                self.table.schema, self.table.name
            )))
            .child(scopes)
            .child(actions)
            .child(options)
            .child(Label::new("This statement will run:").text_color(muted))
            .child(preview);
        if let Ok(s) = &statement {
            if s.alone {
                col = col.child(
                    Label::new(
                        "It cannot run inside a transaction, so it runs on a session of its own.",
                    )
                    .text_color(muted),
                );
            }
            if let Some(w) = s.warning {
                col = col.child(Label::new(w).text_color(warning));
            }
        }
        if let Some(m) = &self.message {
            col = col.child(Label::new(m.clone()).text_color(danger));
        }
        let sql = statement.as_ref().ok().map(|s| s.sql.clone());
        let (copy_sql, console_sql) = (sql.clone(), sql.clone());
        let database = self.table.database.clone();
        let mut footer = h_flex().gap_2().items_center();
        if prod {
            footer = footer.child(
                Checkbox::new("maint-prod")
                    .label("I'm changing PROD")
                    .checked(self.confirmed)
                    .on_click(cx.listener(|t, v: &bool, _, cx| {
                        t.confirmed = *v;
                        cx.notify();
                    })),
            );
        }
        footer = footer
            .child(div().flex_1())
            .child(
                Button::new("maint-copy")
                    .small()
                    .label("Copy SQL")
                    .disabled(sql.is_none())
                    .on_click(move |_, _, cx| {
                        if let Some(s) = &copy_sql {
                            cx.write_to_clipboard(ClipboardItem::new_string(s.clone()));
                        }
                    }),
            )
            .child(
                Button::new("maint-console")
                    .small()
                    .label("Open in console")
                    .disabled(sql.is_none())
                    .on_click(cx.listener(move |_, _, window, cx| {
                        if let Some(s) = &console_sql {
                            cx.emit(MaintenanceEvent::OpenInConsole {
                                database: database.clone(),
                                sql: s.clone(),
                            });
                            window.close_dialog(cx);
                        }
                    })),
            )
            .child(
                Button::new("maint-run")
                    .small()
                    .primary()
                    .label("Run")
                    .disabled(statement.is_err() || (prod && !self.confirmed))
                    .on_click(cx.listener(|t, _, window, cx| t.run(window, cx))),
            );
        col.child(footer)
    }
}

pub fn open_maintenance_dialog(
    conns: Entity<ProfileConnections>,
    origin: Origin,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Entity<MaintenanceDialog> {
    let title = format!("Maintenance: {}", origin.title());
    let dialog = cx.new(|cx| MaintenanceDialog::new(conns, origin, window, cx));
    let d2 = dialog.clone();
    window.open_dialog(cx, move |d, _, _| {
        d.title(title.clone()).width(px(720.)).child(d2.clone())
    });
    dialog
}
