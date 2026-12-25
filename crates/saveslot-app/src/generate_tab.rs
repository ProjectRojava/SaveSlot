//! The SQL generator tool window (Phase 14l): pick a schema's objects and options, look at the
//! script, and copy it, open it in a console or save it to a file, with the tables' rows if asked.
//! Nothing is run from here. The script is `saveslot_schema::generate_script`; rows are streamed
//! into the file by `saveslot_transfer::sql_script`, on a connection of their own.

use crate::i18n::t;
use saveslot_core::timing::ActionTag;
#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use saveslot_core::tasks::{TaskKind, TaskState};
use saveslot_core::{
    Capabilities, ConnectionProfile, EngineKind, ExecOptions, SchemaStatement, Secret,
    StatementOutcome, dialect_for,
};
use saveslot_model::{Body, ObjectKind, SchemaModel};
use saveslot_pg::{DriverRuntime, SessionHandle};
use saveslot_schema::{DataStyle, GenerateOptions, GeneratedScript, Selection, generate_script};
use saveslot_store::ExportSink;
use saveslot_transfer::sql_script::{ScriptPart, write_sql_script};
use saveslot_transfer::{Control, SqlOptions};

use crate::profile_connections::ProfileConnections;
use crate::state::AppState;
use crate::task_manager::{NewTask, TaskManager};
use crate::ui;

pub enum GenerateTabEvent {
    OpenQuery { database: String, sql: String },
}

impl EventEmitter<GenerateTabEvent> for GenerateTab {}

enum Phase {
    Loading,
    Ready(Box<SchemaModel>),
    Failed(String),
}

/// An object that can be left out of the script.
struct Choice {
    kind: ObjectKind,
    name: String,
    chosen: bool,
}

pub struct GenerateTab {
    conns: Entity<ProfileConnections>,
    database: String,
    schema: String,
    engine: EngineKind,
    phase: Phase,
    choices: Vec<Choice>,
    options: GenerateOptions,
    /// The script for the current choices, or why there is none.
    script: Result<GeneratedScript, String>,
    editor: Option<Entity<EditorState>>,
    /// The preview has to be put into the editor at the next render.
    stale: bool,
    /// The rows written so far while a file is being saved.
    saving: Option<(Control, u64)>,
    message: Option<Result<String, String>>,
}

/// The kinds that are listed one by one; what hangs on them comes along.
fn listed(kind: ObjectKind) -> bool {
    matches!(
        kind,
        ObjectKind::Table
            | ObjectKind::PartitionedTable
            | ObjectKind::View
            | ObjectKind::MaterializedView
            | ObjectKind::Sequence
            | ObjectKind::Function
            | ObjectKind::Procedure
            | ObjectKind::Type
            | ObjectKind::Domain
    )
}

/// The listed objects of `schema`, each chosen when `only` is `None` or names it.
fn choices(schema: &SchemaModel, only: Option<&(ObjectKind, String)>) -> Vec<Choice> {
    let mut out: Vec<Choice> = schema
        .objects
        .iter()
        .filter(|o| listed(o.meta.kind))
        // A partition and a serial column's sequence go with their table.
        .filter(|o| match &o.body {
            Body::Table(t) => t.partition.as_ref().is_none_or(|p| p.parent.is_none()),
            Body::Sequence(q) => q.owned_by.is_none(),
            _ => true,
        })
        .map(|o| Choice {
            kind: o.meta.kind,
            name: o.meta.name.clone(),
            chosen: only.is_none_or(|(k, n)| *k == o.meta.kind && *n == o.meta.name),
        })
        .collect();
    // Overloads share one line.
    out.sort_by(|a, b| (a.kind, &a.name).cmp(&(b.kind, &b.name)));
    out.dedup_by(|a, b| a.kind == b.kind && a.name == b.name);
    out
}

fn written(statements: &[SchemaStatement]) -> String {
    statements
        .iter()
        .map(|s| format!("{}\n\n", s.script()))
        .collect()
}

/// The statements and tables of `script` as the parts of a file.
fn parts(
    engine: EngineKind,
    schema: &str,
    header: String,
    script: &GeneratedScript,
    data: DataStyle,
) -> Result<Vec<ScriptPart>, String> {
    let dialect = dialect_for(engine);
    let quote = |n: &str| dialect.quote_ident(n).map_err(|e| e.to_string());
    let mut out = vec![ScriptPart::Text(header + &written(&script.before))];
    for table in &script.tables {
        let columns = table
            .columns
            .iter()
            .map(|c| quote(c))
            .collect::<Result<Vec<_>, _>>()?
            .join(", ");
        let qualified = format!("{}.{}", quote(schema)?, quote(&table.name)?);
        let query = format!("SELECT {columns} FROM {qualified}");
        out.push(match data {
            DataStyle::Copy => ScriptPart::Copy {
                query,
                target: format!("{qualified} ({columns})"),
            },
            _ => ScriptPart::Insert {
                query,
                options: SqlOptions {
                    target: engine,
                    table: vec![schema.to_owned(), table.name.clone()],
                    overriding: table.overriding,
                    ..SqlOptions::default()
                },
            },
        });
    }
    out.push(ScriptPart::Text(written(&script.after)));
    Ok(out)
}

/// Where the rows are read from.
enum Source {
    /// A session of its own.
    Connect {
        runtime: Arc<DriverRuntime>,
        profile: Box<ConnectionProfile>,
        password: Option<Secret>,
    },
    /// The one session of a data source without a server. It has no rows, so nothing is asked of
    /// it, and it stays open.
    Shared(SessionHandle),
}

/// Connect and write the file; a partial file is removed. SQLite reads every table in one
/// transaction. A server's stream is a read-only transaction of its own, so there each table is
/// read as it is when its turn comes.
async fn save(
    source: Source,
    parts: Vec<ScriptPart>,
    path: PathBuf,
    control: Control,
    session_slot: Arc<Mutex<Option<SessionHandle>>>,
) -> Result<(), String> {
    let sink = ExportSink::create(&path, Arc::new(AtomicU64::new(0)))
        .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    let session = match source {
        Source::Shared(session) => {
            return write_sql_script(&session, parts, sink, &control, ExportSink::commit)
                .await
                .map_err(|e| e.to_string());
        }
        Source::Connect {
            runtime,
            profile,
            password,
        } => {
            let tag = ActionTag::new(t!("action-generate"));
            crate::op_log::connect_in(&runtime, &profile, password, &tag)
                .await
                .map_err(|e| e.to_string())?
        }
    };
    if let Ok(mut slot) = session_slot.lock() {
        *slot = Some(session.clone());
    }
    if session
        .info()
        .capabilities
        .contains(Capabilities::LOCAL_FILE)
    {
        let begun = session
            .execute("BEGIN", ExecOptions::default())
            .await
            .map_err(|e| e.to_string())?;
        if let StatementOutcome::Error(e) = begun.outcome {
            return Err(e.message);
        }
    }
    let done = write_sql_script(&session, parts, sink, &control, ExportSink::commit)
        .await
        .map_err(|e| e.to_string());
    // Nothing was changed, and closing ends the transaction anyway.
    session.close();
    done
}

impl GenerateTab {
    pub fn new(
        conns: Entity<ProfileConnections>,
        database: String,
        schema: String,
        only: Option<(ObjectKind, String)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let engine = conns.read(cx).session.info().engine;
        let weak = conns.downgrade();
        let (db, name) = (database.clone(), schema.clone());
        cx.spawn(async move |this, cx| {
            let tag = ActionTag::new(t!("action-read-schema", target = name.clone()));
            let read = ProfileConnections::read_table_schema(&weak, cx, &db, &name, &tag).await;
            this.update(cx, |t, cx| {
                match read {
                    Ok((_, schema)) => {
                        t.choices = choices(&schema, only.as_ref());
                        t.phase = Phase::Ready(Box::new(schema));
                        t.generate(cx);
                    }
                    Err(e) => t.phase = Phase::Failed(crate::grid::error_text(&e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self {
            conns,
            database,
            schema,
            engine,
            phase: Phase::Loading,
            choices: Vec::new(),
            options: GenerateOptions {
                comments: true,
                ..GenerateOptions::default()
            },
            script: Ok(GeneratedScript::default()),
            editor: None,
            stale: false,
            saving: None,
            message: None,
        }
    }

    fn selection(&self) -> Option<Selection> {
        if self.choices.iter().all(|c| c.chosen) {
            return None;
        }
        Some(
            self.choices
                .iter()
                .filter(|c| c.chosen)
                .map(|c| (c.kind, c.name.clone()))
                .collect(),
        )
    }

    fn generate(&mut self, cx: &mut Context<Self>) {
        let Phase::Ready(schema) = &self.phase else {
            return;
        };
        self.script = generate_script(
            self.engine,
            &self.database,
            schema,
            self.selection().as_ref(),
            &self.options,
        )
        .map_err(|e| e.to_string());
        self.stale = true;
        self.message = None;
        cx.notify();
    }

    fn header(&self) -> String {
        format!(
            "-- Schema {} of database {}, written by SaveSlot.\n\n",
            self.schema, self.database
        )
    }

    /// The script without rows, saying where they would be.
    fn preview_text(&self) -> String {
        match &self.script {
            Err(why) => format!("-- {why}"),
            Ok(script) => {
                let rows = match script.tables.len() {
                    0 => String::new(),
                    n => format!("-- Save to file writes the rows of {n} table(s) here.\n\n"),
                };
                format!(
                    "{}{}{rows}{}",
                    self.header(),
                    written(&script.before),
                    written(&script.after)
                )
            }
        }
    }

    fn choose_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = saveslot_store::default_export_dir();
        let name = crate::export::suggested_file_name(&self.schema, "sql");
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.await {
                this.update(cx, |t, cx| t.save_to(path, cx)).ok();
            }
        })
        .detach();
    }

    fn save_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.saving.is_some() {
            return;
        }
        let parts = self.script.as_ref().map_err(Clone::clone).and_then(|s| {
            parts(
                self.engine,
                &self.schema,
                self.header(),
                s,
                self.options.data,
            )
        });
        let parts = match parts {
            Ok(parts) => parts,
            Err(why) => {
                self.message = Some(Err(why));
                cx.notify();
                return;
            }
        };
        let runtime = cx.global::<AppState>().runtime.clone();
        let c = self.conns.read(cx);
        let source = if c.runs_statements() {
            let (profile, password) = c.connection_params(&self.database);
            Source::Connect {
                runtime: runtime.clone(),
                profile: Box::new(profile),
                password,
            }
        } else {
            Source::Shared(c.session.clone())
        };
        let control = Control::default();
        let session = Arc::new(Mutex::new(None::<SessionHandle>));
        let manager = TaskManager::global(cx);
        let id = manager.update(cx, |m, cx| {
            let (control, session) = (control.clone(), session.clone());
            let info = NewTask {
                kind: TaskKind::Export,
                title: format!("SQL of {}", self.schema),
                detail: path.display().to_string(),
                unit: "rows",
                result: Some(path.clone()),
            };
            let id = m.register(
                info,
                move |cx| {
                    control.cancel.store(true, Ordering::SeqCst);
                    let running = session.lock().ok().and_then(|s| s.clone());
                    if let Some(s) = running {
                        let rt = runtime.clone();
                        cx.background_executor()
                            .spawn(async move {
                                let _ = s.cancel_until_idle(&rt, Duration::from_secs(10)).await;
                            })
                            .detach();
                    }
                },
                cx,
            );
            m.start(id, cx);
            id
        });
        self.saving = Some((control.clone(), id));
        self.message = None;
        self.tick(cx);
        let written = path.clone();
        cx.spawn(async move |this, cx| {
            let c2 = control.clone();
            let done = cx
                .background_spawn(save(source, parts, path, c2, session))
                .await;
            let rows = control.rows.load(Ordering::Relaxed);
            let cancelled = control.cancelled();
            let state = match &done {
                Ok(()) => TaskState::Done,
                Err(_) if cancelled => TaskState::Cancelled,
                Err(e) => TaskState::Failed(e.clone()),
            };
            // The task ends even when the tab has been closed.
            cx.update(|cx| {
                TaskManager::global(cx).update(cx, |m, cx| {
                    m.set_progress(id, rows, None, cx);
                    m.finish(id, state, cx);
                });
            });
            this.update(cx, |t, cx| {
                t.saving = None;
                t.message = Some(match done {
                    Ok(()) => Ok(format!("Saved {} ({rows} rows).", written.display())),
                    Err(_) if cancelled => Err("Cancelled. No file was written.".into()),
                    Err(e) => Err(e),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Publish the row count while a file is being written.
    fn tick(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let going = this.update(cx, |t, cx| {
                    let Some((control, id)) = &t.saving else {
                        return false;
                    };
                    let (rows, id) = (control.rows.load(Ordering::Relaxed), *id);
                    TaskManager::global(cx).update(cx, |m, cx| m.set_progress(id, rows, None, cx));
                    cx.notify();
                    true
                });
                if !going.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn toggle(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        set: fn(&mut GenerateOptions, bool),
        cx: &mut Context<Self>,
    ) -> Checkbox {
        Checkbox::new(id)
            .label(label)
            .checked(on)
            .on_click(cx.listener(move |this, v: &bool, _, cx| {
                set(&mut this.options, *v);
                this.generate(cx);
            }))
    }

    fn options_row(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let caps = self.engine.capabilities();
        let o = self.options;
        let mut row = h_flex()
            .gap_3()
            .flex_wrap()
            .child(self.toggle("drops", "Drop first", o.drops, |o, v| o.drops = v, cx))
            .child(self.toggle(
                "if-not-exists",
                "IF NOT EXISTS",
                o.if_not_exists,
                |o, v| o.if_not_exists = v,
                cx,
            ))
            .when(caps.contains(Capabilities::ROLES), |row| {
                row.child(
                    self.toggle("owners", "Owners", o.owners, |o, v| o.owners = v, cx)
                        .debug_selector(|| "generate-owners".into()),
                )
                .child(self.toggle(
                    "grants",
                    "Grants",
                    o.grants,
                    |o, v| o.grants = v,
                    cx,
                ))
            })
            .when(caps.contains(Capabilities::COMMENTS), |row| {
                row.child(
                    self.toggle(
                        "comments",
                        "Comments",
                        o.comments,
                        |o, v| o.comments = v,
                        cx,
                    )
                    .debug_selector(|| "generate-comments".into()),
                )
            });
        // Files hold no rows.
        if !self.conns.read(cx).runs_statements() {
            return row;
        }
        row = row.child(Label::new("Data:"));
        let mut styles = vec![(DataStyle::None, "None"), (DataStyle::Insert, "INSERT")];
        if caps.contains(Capabilities::COPY_FROM_STDIN) {
            styles.push((DataStyle::Copy, "COPY (for psql)"));
        }
        for (style, label) in styles {
            row = row.child(
                Button::new(SharedString::from(label))
                    .small()
                    .ghost()
                    .selected(o.data == style)
                    .debug_selector(|| format!("generate-data-{label}"))
                    .label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.options.data = style;
                        this.generate(cx);
                    })),
            );
        }
        row
    }

    fn object_list(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let all = self.choices.iter().all(|c| c.chosen);
        let mut list = v_flex().gap_1().child(
            Checkbox::new("all-objects")
                .label("Everything in the schema")
                .checked(all)
                .on_click(cx.listener(|this, v: &bool, _, cx| {
                    for c in &mut this.choices {
                        c.chosen = *v;
                    }
                    this.generate(cx);
                })),
        );
        for (i, c) in self.choices.iter().enumerate() {
            list = list.child(
                Checkbox::new(("object", i))
                    .label(format!("{} ({})", c.name, c.kind.label()))
                    .checked(c.chosen)
                    .on_click(cx.listener(move |this, v: &bool, _, cx| {
                        if let Some(c) = this.choices.get_mut(i) {
                            c.chosen = *v;
                        }
                        this.generate(cx);
                    })),
            );
        }
        div()
            .id("generate-objects")
            .w(px(260.))
            .h_full()
            .overflow_y_scroll()
            .child(list)
    }

    #[cfg(test)]
    pub fn text_for_test(&self) -> Option<String> {
        matches!(self.phase, Phase::Ready(_)).then(|| self.preview_text())
    }

    #[cfg(test)]
    pub fn set_for_test(
        &mut self,
        change: impl FnOnce(&mut GenerateOptions),
        cx: &mut Context<Self>,
    ) {
        change(&mut self.options);
        self.generate(cx);
    }

    #[cfg(test)]
    pub fn save_for_test(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.save_to(path.to_owned(), cx);
    }

    #[cfg(test)]
    pub fn cancel_for_test(&self) {
        if let Some((control, _)) = &self.saving {
            control.cancel.store(true, Ordering::SeqCst);
        }
    }

    #[cfg(test)]
    pub fn outcome_for_test(&self) -> Option<Result<String, String>> {
        self.message.clone()
    }
}

impl Render for GenerateTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.phase {
            Phase::Loading => return ui::loading("Reading the schema…", cx).into_any_element(),
            Phase::Failed(e) => {
                return ui::error_state("Cannot generate SQL", e.clone(), Vec::new(), cx)
                    .into_any_element();
            }
            Phase::Ready(_) => {}
        }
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
        if std::mem::take(&mut self.stale) {
            let text = self.preview_text();
            editor.update(cx, |e, cx| e.set_value(text, window, cx));
        }
        let danger = cx.theme().danger;
        let muted = cx.theme().muted_foreground;
        let failed = self.script.is_err();
        let toolbar = h_flex()
            .gap_2()
            .items_center()
            .child(
                Button::new("generate-copy")
                    .small()
                    .label("Copy SQL")
                    .disabled(failed)
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(this.preview_text()));
                    })),
            )
            .child(
                Button::new("generate-console")
                    .small()
                    .label("Open in console")
                    .disabled(failed)
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.emit(GenerateTabEvent::OpenQuery {
                            database: this.database.clone(),
                            sql: this.preview_text(),
                        });
                    })),
            )
            .child(
                Button::new("generate-save")
                    .small()
                    .primary()
                    .label("Save to file…")
                    .disabled(failed || self.saving.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.choose_file(window, cx))),
            )
            .when_some(self.saving.clone(), |row, (control, id)| {
                row.child(Label::new(format!(
                    "Writing… {} rows",
                    control.rows.load(Ordering::Relaxed)
                )))
                .child(
                    Button::new("generate-cancel")
                        .small()
                        .label("Cancel")
                        .with_variant(crate::ui::destructive(cx))
                        .on_click(move |_, _, cx| {
                            TaskManager::global(cx).update(cx, |m, cx| m.cancel(id, cx));
                        }),
                )
            });
        let message = self.message.clone().map(|m| match m {
            Ok(text) => Label::new(text).text_color(muted),
            Err(text) => Label::new(text).text_color(danger),
        });
        h_flex()
            .size_full()
            .gap_2()
            .p_2()
            .items_start()
            .child(self.object_list(cx))
            .child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .gap_2()
                    .child(self.options_row(cx))
                    .child(toolbar)
                    .children(message)
                    .child(
                        div()
                            .flex_1()
                            .child(Editor::new(&editor).h(gpui_kit::relative(1.))),
                    ),
            )
            .into_any_element()
    }
}
