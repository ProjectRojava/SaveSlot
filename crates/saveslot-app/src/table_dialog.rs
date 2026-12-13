//! "New table…" and "Modify table…" (Phase 14g, SC-1): a form over a copy of the table, the exact
//! statements it will run, and Execute. The logic is `saveslot_schema::TableDraft`; this file
//! only shows it and runs what it returns.
//!
//! Before running, the schema is read again: if the table changed on the server, the edits are
//! moved onto the new version and nothing is run until the new statements have been seen.
//! Read-only connections cannot run; production ones need the confirmation box.

use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use saveslot_core::{Capabilities, EnvTag, GuardAction, IndexKey, SchemaStatement, dialect_for};
use saveslot_model::{ConstraintKind, GeneratedColumn, Identity, ObjectKind, SchemaModel};
use saveslot_pg::SessionHandle;
use saveslot_schema::{NewPartition, TableDraft, new_constraint, new_index};

use crate::notify::{Notice, Severity, notify};
use crate::profile_connections::{Gone, ProfileConnections, ProfileEvent};
use crate::schema_run_ui;
use crate::state::AppState;

/// Which table the dialog is for.
#[derive(Debug, Clone)]
pub struct TableTarget {
    pub database: String,
    pub schema: String,
    /// `None` creates a new table.
    pub table: Option<String>,
}

/// One text field of the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    Name,
    Comment,
    ColumnName(usize),
    ColumnType(usize),
    ColumnDefault(usize),
    ColumnGenerated(usize),
    ColumnCollation(usize),
    ColumnComment(usize),
    ConstraintName(usize),
    ConstraintColumns(usize),
    Check(usize),
    /// `table` or `schema.table`.
    ForeignTable(usize),
    ForeignColumns(usize),
    IndexName(usize),
    /// `column, column desc, lower(name)`.
    IndexKeys(usize),
    IndexWhere(usize),
    IndexInclude(usize),
    /// `name=value, …`.
    Storage,
    Tablespace,
    PartitionKey,
    PartitionName(usize),
    PartitionBound(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Columns,
    Keys,
    ForeignKeys,
    Checks,
    Indexes,
    Partitioning,
    Options,
    Comment,
}

impl Tab {
    const ALL: [(Tab, &'static str); 8] = [
        (Tab::Columns, "Columns"),
        (Tab::Keys, "Keys"),
        (Tab::ForeignKeys, "Foreign keys"),
        (Tab::Checks, "Checks"),
        (Tab::Indexes, "Indexes"),
        (Tab::Partitioning, "Partitioning"),
        (Tab::Options, "Options"),
        (Tab::Comment, "Comment"),
    ];
}

const ACTIONS: [&str; 5] = [
    "NO ACTION",
    "RESTRICT",
    "CASCADE",
    "SET NULL",
    "SET DEFAULT",
];

/// A table another one can point at: `(schema, table, columns)`.
type Target = (String, String, Vec<String>);

struct Ready {
    session: SessionHandle,
    draft: TableDraft,
    targets: Vec<Target>,
    /// What Execute runs, or why it cannot.
    preview: Result<Vec<SchemaStatement>, String>,
}

enum State {
    Loading,
    Ready(Box<Ready>),
    Failed(String),
}

fn split_list(text: &str) -> Vec<String> {
    saveslot_core::split_top_level(text)
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

fn key_of(text: &str) -> IndexKey {
    let lower = text.to_ascii_lowercase();
    let descending = lower.ends_with(" desc");
    let cut = if descending {
        text.len() - " desc".len()
    } else if lower.ends_with(" asc") {
        text.len() - " asc".len()
    } else {
        text.len()
    };
    IndexKey {
        expr: text.get(..cut).unwrap_or(text).trim().to_owned(),
        descending,
        ..IndexKey::default()
    }
}

fn keys_text(keys: &[IndexKey]) -> String {
    keys.iter()
        .map(|k| {
            if k.descending {
                format!("{} desc", k.expr)
            } else {
                k.expr.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn optional(text: &str) -> Option<String> {
    Some(text.to_owned()).filter(|t| !t.trim().is_empty())
}

pub struct TableDialog {
    conns: Entity<ProfileConnections>,
    target: TableTarget,
    state: State,
    tab: Tab,
    inputs: HashMap<Field, (Entity<InputState>, Subscription)>,
    /// The field that last had the focus, for its suggestions.
    focused: Option<Field>,
    env: EnvTag,
    read_only: bool,
    confirmed: bool,
    running: bool,
    error: Option<String>,
    /// Shown after the server's table turned out to have changed.
    changed: Option<Vec<String>>,
}

impl TableDialog {
    pub fn new(
        conns: Entity<ProfileConnections>,
        target: TableTarget,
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
            let read =
                ProfileConnections::read_table_schema(&weak, cx, &wanted.database, &wanted.schema)
                    .await;
            this.update_in(cx, |t, window, cx| {
                t.state = match read {
                    Ok((session, schema)) => t.ready(session, schema, &wanted, cx),
                    Err(e) => State::Failed(crate::grid::error_text(&e)),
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
            tab: Tab::Columns,
            inputs: HashMap::new(),
            focused: None,
            env,
            read_only,
            confirmed: false,
            running: false,
            error: None,
            changed: None,
        }
    }

    fn ready(
        &self,
        session: SessionHandle,
        schema: SchemaModel,
        wanted: &TableTarget,
        cx: &mut Context<Self>,
    ) -> State {
        let engine = session.info().engine;
        let mut targets: Vec<Target> = Vec::new();
        let tables = |s: &SchemaModel, out: &mut Vec<Target>| {
            for o in &s.objects {
                if let saveslot_model::Body::Table(t) = &o.body {
                    let columns = t
                        .columns
                        .iter()
                        .filter(|c| !c.hidden)
                        .map(|c| c.name.clone())
                        .collect();
                    out.push((s.name.clone(), o.meta.name.clone(), columns));
                }
            }
        };
        tables(&schema, &mut targets);
        if let Some(model) = self
            .conns
            .read(cx)
            .models
            .get(&wanted.database)
            .and_then(|m| m.model.clone())
        {
            for s in model.schemas.iter().filter(|s| s.name != schema.name) {
                tables(s, &mut targets);
            }
        }
        let draft = match &wanted.table {
            Some(table) => TableDraft::modify(engine, &wanted.database, schema, table),
            None => Ok(TableDraft::create(engine, &wanted.database, schema)),
        };
        match draft {
            Ok(draft) => {
                let preview = draft.statements().map_err(|e| e.to_string());
                State::Ready(Box::new(Ready {
                    session,
                    draft,
                    targets,
                    preview,
                }))
            }
            Err(e) => State::Failed(e.to_string()),
        }
    }

    fn draft(&self) -> Option<&TableDraft> {
        match &self.state {
            State::Ready(r) => Some(&r.draft),
            _ => None,
        }
    }

    fn value(&self, field: Field) -> String {
        let Some(d) = self.draft() else {
            return String::new();
        };
        let column = |i: usize| d.columns.get(i).map(|c| &c.column);
        let constraint = |i: usize| d.constraints.get(i);
        let index = |i: usize| d.indexes.get(i);
        match field {
            Field::Name => d.name.clone(),
            Field::Comment => d.comment.clone(),
            Field::ColumnName(i) => column(i).map(|c| c.name.clone()).unwrap_or_default(),
            Field::ColumnType(i) => column(i).map(|c| c.type_name.clone()).unwrap_or_default(),
            Field::ColumnDefault(i) => column(i)
                .and_then(|c| c.default.clone())
                .unwrap_or_default(),
            Field::ColumnGenerated(i) => column(i)
                .and_then(|c| c.generated.as_ref().map(|g| g.expr.clone()))
                .unwrap_or_default(),
            Field::ColumnCollation(i) => column(i)
                .and_then(|c| c.collation.clone())
                .unwrap_or_default(),
            Field::ColumnComment(i) => column(i)
                .and_then(|c| c.comment.clone())
                .unwrap_or_default(),
            Field::ConstraintName(i) => constraint(i).map(|c| c.name.clone()).unwrap_or_default(),
            Field::ConstraintColumns(i) => constraint(i)
                .map(|c| c.columns.join(", "))
                .unwrap_or_default(),
            Field::Check(i) => constraint(i)
                .and_then(|c| c.check_expr.clone())
                .unwrap_or_default(),
            Field::ForeignTable(i) => constraint(i)
                .and_then(|c| c.foreign.as_ref())
                .map(|f| {
                    if f.table.is_empty() || f.schema == d.schema_name() {
                        f.table.clone()
                    } else {
                        format!("{}.{}", f.schema, f.table)
                    }
                })
                .unwrap_or_default(),
            Field::ForeignColumns(i) => constraint(i)
                .and_then(|c| c.foreign.as_ref())
                .map(|f| f.columns.join(", "))
                .unwrap_or_default(),
            Field::IndexName(i) => index(i).map(|x| x.name.clone()).unwrap_or_default(),
            Field::IndexKeys(i) => index(i).map(|x| keys_text(&x.keys)).unwrap_or_default(),
            Field::IndexWhere(i) => index(i)
                .and_then(|x| x.predicate.clone())
                .unwrap_or_default(),
            Field::IndexInclude(i) => index(i).map(|x| x.include.join(", ")).unwrap_or_default(),
            Field::Storage => d.options().storage.join(", "),
            Field::Tablespace => d.options().tablespace.clone().unwrap_or_default(),
            Field::PartitionKey => d
                .options()
                .partition
                .as_ref()
                .and_then(|p| p.key.clone())
                .unwrap_or_default(),
            Field::PartitionName(i) => d
                .partitions
                .get(i)
                .map(|p| p.name.clone())
                .unwrap_or_default(),
            Field::PartitionBound(i) => d
                .partitions
                .get(i)
                .map(|p| p.bound.clone())
                .unwrap_or_default(),
        }
    }

    /// Change the draft and compute the statements again.
    fn edit(&mut self, change: impl FnOnce(&mut TableDraft), cx: &mut Context<Self>) {
        let State::Ready(r) = &mut self.state else {
            return;
        };
        change(&mut r.draft);
        r.preview = r.draft.statements().map_err(|e| e.to_string());
        self.error = None;
        cx.notify();
    }

    /// Put `text` into one field of the draft.
    fn apply(&mut self, field: Field, text: String, cx: &mut Context<Self>) {
        self.edit(
            |d| {
                let schema = d.schema_name().to_owned();
                match field {
                    Field::Storage => d.set_storage(split_list(&text)),
                    Field::Tablespace => d.set_tablespace(&text),
                    Field::PartitionKey => {
                        let strategy = d
                            .options()
                            .partition
                            .as_ref()
                            .and_then(|p| p.strategy.clone());
                        d.set_partitioning(strategy.as_deref(), &text);
                    }
                    Field::PartitionName(i) => {
                        if let Some(p) = d.partitions.get_mut(i) {
                            p.name = text;
                        }
                    }
                    Field::PartitionBound(i) => {
                        if let Some(p) = d.partitions.get_mut(i) {
                            p.bound = text;
                        }
                    }
                    Field::Name => d.name = text,
                    Field::Comment => d.comment = text,
                    Field::ColumnName(i) => d.rename_column(i, &text),
                    Field::ColumnType(i)
                    | Field::ColumnDefault(i)
                    | Field::ColumnGenerated(i)
                    | Field::ColumnCollation(i)
                    | Field::ColumnComment(i) => {
                        let Some(c) = d.columns.get_mut(i).map(|c| &mut c.column) else {
                            return;
                        };
                        match field {
                            Field::ColumnType(_) => c.type_name = text,
                            Field::ColumnDefault(_) => c.default = optional(&text),
                            Field::ColumnGenerated(_) => {
                                let stored = c.generated.as_ref().is_none_or(|g| g.stored);
                                c.generated =
                                    optional(&text).map(|expr| GeneratedColumn { expr, stored });
                            }
                            Field::ColumnCollation(_) => c.collation = optional(&text),
                            _ => c.comment = optional(&text),
                        }
                    }
                    Field::ConstraintName(i)
                    | Field::ConstraintColumns(i)
                    | Field::Check(i)
                    | Field::ForeignTable(i)
                    | Field::ForeignColumns(i) => {
                        let Some(c) = d.constraints.get_mut(i) else {
                            return;
                        };
                        match (field, &mut c.foreign) {
                            (Field::ConstraintName(_), _) => c.name = text,
                            (Field::ConstraintColumns(_), _) => c.columns = split_list(&text),
                            (Field::Check(_), _) => {
                                c.check_expr = Some(text);
                                c.definition.clear();
                            }
                            (Field::ForeignTable(_), Some(f)) => {
                                let (s, t) = text.split_once('.').unwrap_or((&schema, &text));
                                f.schema = s.trim().to_owned();
                                f.table = t.trim().to_owned();
                            }
                            (Field::ForeignColumns(_), Some(f)) => f.columns = split_list(&text),
                            _ => {}
                        }
                    }
                    Field::IndexName(i)
                    | Field::IndexKeys(i)
                    | Field::IndexWhere(i)
                    | Field::IndexInclude(i) => {
                        let Some(x) = d.indexes.get_mut(i) else {
                            return;
                        };
                        match field {
                            Field::IndexName(_) => x.name = text,
                            Field::IndexKeys(_) => {
                                x.keys = split_list(&text).iter().map(|k| key_of(k)).collect();
                            }
                            Field::IndexWhere(_) => x.predicate = optional(&text),
                            _ => x.include = split_list(&text),
                        }
                    }
                }
            },
            cx,
        );
    }

    /// The fields the draft has now.
    fn fields(&self) -> Vec<Field> {
        let Some(d) = self.draft() else {
            return Vec::new();
        };
        let mut out = vec![
            Field::Name,
            Field::Comment,
            Field::Storage,
            Field::Tablespace,
            Field::PartitionKey,
        ];
        for i in 0..d.partitions.len() {
            out.extend([Field::PartitionName(i), Field::PartitionBound(i)]);
        }
        for i in 0..d.columns.len() {
            out.extend([
                Field::ColumnName(i),
                Field::ColumnType(i),
                Field::ColumnDefault(i),
                Field::ColumnGenerated(i),
                Field::ColumnCollation(i),
                Field::ColumnComment(i),
            ]);
        }
        for i in 0..d.constraints.len() {
            out.extend([
                Field::ConstraintName(i),
                Field::ConstraintColumns(i),
                Field::Check(i),
                Field::ForeignTable(i),
                Field::ForeignColumns(i),
            ]);
        }
        for i in 0..d.indexes.len() {
            out.extend([
                Field::IndexName(i),
                Field::IndexKeys(i),
                Field::IndexWhere(i),
                Field::IndexInclude(i),
            ]);
        }
        out
    }

    /// New inputs after rows were added, removed or moved.
    fn rebuild_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inputs.clear();
        for field in self.fields() {
            let value = self.value(field);
            let placeholder = match field {
                Field::ColumnDefault(_) => "default",
                Field::ColumnGenerated(_) => "generated as",
                Field::ColumnCollation(_) => "collation",
                Field::ColumnComment(_) => "comment",
                Field::ConstraintName(_) | Field::IndexName(_) => "name (chosen if empty)",
                Field::ConstraintColumns(_) | Field::ForeignColumns(_) => "columns",
                Field::Check(_) => "expression",
                Field::ForeignTable(_) => "table",
                Field::IndexKeys(_) => "columns, e.g. a, b desc",
                Field::IndexWhere(_) => "where (partial index)",
                Field::IndexInclude(_) => "include",
                Field::Storage => "fillfactor=70",
                Field::Tablespace => "the database's default",
                Field::PartitionKey => "column or expression",
                Field::PartitionName(_) => "partition name",
                Field::PartitionBound(_) => "FOR VALUES FROM (1) TO (100), or DEFAULT",
                _ => "",
            };
            let input = cx.new(|cx| {
                let mut s = InputState::new(window, cx).placeholder(placeholder);
                s.set_value(value, window, cx);
                s
            });
            let watch = cx.subscribe(&input, move |this, input, ev: &InputEvent, cx| match ev {
                InputEvent::Change => {
                    let text = input.read(cx).value().to_string();
                    // Filling an input reports a change too.
                    if text != this.value(field) {
                        this.apply(field, text, cx);
                    }
                }
                InputEvent::Focus => {
                    this.focused = Some(field);
                    cx.notify();
                }
                _ => {}
            });
            self.inputs.insert(field, (input, watch));
        }
    }

    /// Change the rows of the form, then make the inputs again.
    fn restructure(
        &mut self,
        change: impl FnOnce(&mut TableDraft),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit(change, cx);
        self.focused = None;
        self.rebuild_inputs(window, cx);
    }

    fn suggestions(&self, field: Field) -> Vec<String> {
        let State::Ready(r) = &self.state else {
            return Vec::new();
        };
        let typed = self.value(field).to_lowercase();
        match field {
            Field::ColumnType(_) => dialect_for(r.draft.engine())
                .type_catalog()
                .iter()
                .filter(|t| t.to_lowercase().starts_with(&typed) && t.to_lowercase() != typed)
                .take(8)
                .map(|t| (*t).to_owned())
                .collect(),
            Field::Check(_) => r
                .draft
                .columns
                .iter()
                .map(|c| c.column.name.clone())
                .take(12)
                .collect(),
            Field::ForeignTable(_) => r
                .targets
                .iter()
                .map(|(s, t, _)| {
                    if s == r.draft.schema_name() {
                        t.clone()
                    } else {
                        format!("{s}.{t}")
                    }
                })
                .filter(|t| t.to_lowercase().contains(&typed) && t.to_lowercase() != typed)
                .take(8)
                .collect(),
            Field::ForeignColumns(i) => {
                let Some(f) = r.draft.constraints.get(i).and_then(|c| c.foreign.as_ref()) else {
                    return Vec::new();
                };
                r.targets
                    .iter()
                    .find(|(s, t, _)| *s == f.schema && *t == f.table)
                    .map(|(_, _, c)| c.clone())
                    .unwrap_or_default()
            }
            _ => Vec::new(),
        }
    }

    /// A chosen suggestion replaces the text, or is appended to a list or expression.
    fn choose(&mut self, field: Field, choice: &str, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.value(field);
        let text = match field {
            Field::Check(_) if !current.is_empty() => format!("{current} {choice}"),
            Field::ForeignColumns(_) if !current.is_empty() => format!("{current}, {choice}"),
            _ => choice.to_owned(),
        };
        self.apply(field, text.clone(), cx);
        if let Some((input, _)) = self.inputs.get(&field) {
            input.update(cx, |s, cx| s.set_value(text, window, cx));
        }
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

    fn script_text(&self) -> String {
        schema_run_ui::script_text(self.statements().unwrap_or_default())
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
        let (session, draft) = (r.session.clone(), r.draft.clone());
        self.running = true;
        self.error = None;
        self.changed = None;
        let conns = self.conns.clone();
        let weak = conns.downgrade();
        let target = self.target.clone();
        let handle = window.window_handle();
        // Detached: the refresh and the history line must happen even if the dialog is closed.
        cx.spawn(async move |this, cx| {
            let fresh =
                ProfileConnections::read_table_schema(&weak, cx, &target.database, &target.schema)
                    .await;
            let checked = match fresh {
                Ok((_, fresh)) => match draft.changed_on_server(&fresh) {
                    Ok(changes) if changes.is_empty() => Ok(None),
                    Ok(changes) => draft.rebase(fresh).map(|d| Some((d, changes))),
                    Err(e) => Err(e),
                }
                .map_err(|e| e.to_string()),
                Err(e) => Err(crate::grid::error_text(&e)),
            };
            match checked {
                Ok(None) => {}
                Ok(Some((rebased, changes))) => {
                    handle
                        .update(cx, |_, window, cx| {
                            this.update(cx, |t, cx| {
                                t.running = false;
                                t.confirmed = false;
                                t.changed = Some(changes);
                                t.restructure(|d| *d = rebased, window, cx);
                            })
                            .ok();
                        })
                        .ok();
                    return;
                }
                Err(message) => {
                    this.update(cx, |t, cx| {
                        t.running = false;
                        t.error = Some(message);
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            }
            let started = std::time::Instant::now();
            let sql = statements
                .iter()
                .map(|s| s.sql.as_str())
                .collect::<Vec<_>>()
                .join(";\n");
            let res = session.run_schema(statements).await;
            let outcome = if res.is_ok() { "ok" } else { "error" };
            // A renamed table's tabs would show a name that is gone.
            let renamed = match (&target.table, outcome) {
                (Some(old), "ok") if *old != draft.name.trim() => Some(old.clone()),
                _ => None,
            };
            let duration = started.elapsed();
            cx.update(|cx| {
                schema_run_ui::record(
                    &conns,
                    &target.database,
                    Some(std::slice::from_ref(&target.schema)),
                    sql,
                    duration,
                    &res,
                    cx,
                );
                if let Some(name) = renamed {
                    conns.update(cx, |_, cx| {
                        cx.emit(ProfileEvent::Dropped {
                            database: target.database.clone(),
                            objects: vec![Gone {
                                schema: target.schema.clone(),
                                name,
                                kind: ObjectKind::Table,
                                id: None,
                            }],
                        });
                    });
                }
            });
            match res {
                Ok(_) => {
                    let name = format!("{}.{}", target.schema, draft.name.trim());
                    let title = if draft.is_new() {
                        "Table created"
                    } else {
                        "Table changed"
                    };
                    handle
                        .update(cx, |_, window, cx| {
                            window.close_dialog(cx);
                            notify(window, cx, Notice::new(Severity::Success, title, name));
                        })
                        .ok();
                }
                Err(e) => {
                    let text = schema_run_ui::failure_text(&e);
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

    fn open_in_console(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (database, sql) = (self.target.database.clone(), self.script_text());
        self.conns.update(cx, |_, cx| {
            cx.emit(ProfileEvent::OpenSql { database, sql });
        });
        window.close_dialog(cx);
    }

    // ---- view ------------------------------------------------------------------------------

    fn input(&self, field: Field, width: f32) -> AnyElement {
        match self.inputs.get(&field) {
            Some((input, _)) => div()
                .w(px(width))
                .child(Input::new(input).small())
                .into_any_element(),
            None => div().into_any_element(),
        }
    }

    fn suggestion_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(field) = self.focused else {
            return div().into_any_element();
        };
        let choices = self.suggestions(field);
        h_flex()
            .gap_1()
            .flex_wrap()
            .children(choices.into_iter().enumerate().map(|(n, choice)| {
                let text = choice.clone();
                Button::new(SharedString::from(format!("suggest-{n}")))
                    .xsmall()
                    .ghost()
                    .label(choice)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose(field, &text, window, cx);
                    }))
            }))
            .into_any_element()
    }

    fn remove_button(
        &self,
        id: String,
        remove: impl Fn(&mut TableDraft) + 'static,
        cx: &mut Context<Self>,
    ) -> Button {
        Button::new(SharedString::from(id))
            .xsmall()
            .ghost()
            .label("Remove")
            .on_click(cx.listener(move |this, _, window, cx| {
                this.restructure(&remove, window, cx);
            }))
    }

    fn add_button(
        &self,
        id: &'static str,
        label: &'static str,
        add: fn(&mut TableDraft),
        cx: &mut Context<Self>,
    ) -> Button {
        Button::new(id)
            .small()
            .label(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.restructure(add, window, cx);
            }))
    }

    fn columns_tab(&self, r: &Ready, cx: &mut Context<Self>) -> gpui_kit::Div {
        let caps = r.session.info().capabilities;
        let mut col = v_flex().gap_2();
        for (i, c) in r.draft.columns.iter().enumerate() {
            let column = &c.column;
            let name = column.name.clone();
            let in_key = r.draft.primary_key().contains(&name);
            let mut first = h_flex()
                .gap_2()
                .items_center()
                .child(self.input(Field::ColumnName(i), 170.))
                .child(self.input(Field::ColumnType(i), 170.))
                .child(
                    Checkbox::new(SharedString::from(format!("null-{i}")))
                        .label("Nullable")
                        .checked(column.nullable && !in_key)
                        .disabled(in_key)
                        .on_click(cx.listener(move |this, v: &bool, _, cx| {
                            let v = *v;
                            this.edit(
                                |d| {
                                    if let Some(c) = d.columns.get_mut(i) {
                                        c.column.nullable = v;
                                    }
                                },
                                cx,
                            );
                        })),
                )
                .child(
                    Checkbox::new(SharedString::from(format!("pk-{i}")))
                        .label("Primary key")
                        .checked(in_key)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let name = name.clone();
                            this.restructure(|d| d.toggle_primary_key(&name), window, cx);
                        })),
                )
                .child(div().flex_1());
            if r.draft.can_reorder() {
                for (up, label) in [(true, "Up"), (false, "Down")] {
                    first = first.child(
                        Button::new(SharedString::from(format!("move-{label}-{i}")))
                            .xsmall()
                            .ghost()
                            .label(label)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.restructure(|d| d.move_column(i, up), window, cx);
                            })),
                    );
                }
            }
            first = first.child(self.remove_button(
                format!("remove-column-{i}"),
                move |d| d.remove_column(i),
                cx,
            ));
            let mut second = h_flex()
                .gap_2()
                .items_center()
                .pl_4()
                .child(self.input(Field::ColumnDefault(i), 150.))
                .child(self.input(Field::ColumnGenerated(i), 150.))
                .child(self.input(Field::ColumnCollation(i), 110.));
            if caps.contains(Capabilities::COMMENTS) {
                second = second.child(self.input(Field::ColumnComment(i), 160.));
            }
            if caps.contains(Capabilities::IDENTITY_COLUMNS) {
                let label = match &column.identity {
                    Some(id) if id.always => "Identity: always",
                    Some(_) => "Identity: by default",
                    None => "Identity: none",
                };
                second = second.child(
                    Button::new(SharedString::from(format!("identity-{i}")))
                        .xsmall()
                        .label(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.edit(
                                |d| {
                                    let Some(c) = d.columns.get_mut(i) else {
                                        return;
                                    };
                                    let sequence =
                                        c.column.identity.as_ref().and_then(|x| x.sequence.clone());
                                    c.column.identity = match c.column.identity.as_ref() {
                                        None => Some(Identity {
                                            always: false,
                                            sequence,
                                        }),
                                        Some(x) if !x.always => Some(Identity {
                                            always: true,
                                            sequence,
                                        }),
                                        Some(_) => None,
                                    };
                                },
                                cx,
                            );
                        })),
                );
            }
            col = col.child(first).child(second);
        }
        col.child(self.add_button("add-column", "Add column", TableDraft::add_column, cx))
    }

    fn keys_tab(&self, r: &Ready, cx: &mut Context<Self>) -> gpui_kit::Div {
        let muted = cx.theme().muted_foreground;
        let mut col = v_flex().gap_2();
        for (i, c) in r.draft.constraints.iter().enumerate() {
            let kind = match c.kind {
                ConstraintKind::PrimaryKey => "Primary key",
                ConstraintKind::Unique => "Unique",
                _ => continue,
            };
            col = col.child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().w(px(90.)).child(Label::new(kind).text_color(muted)))
                    .child(self.input(Field::ConstraintName(i), 200.))
                    .child(self.input(Field::ConstraintColumns(i), 260.))
                    .child(self.remove_button(
                        format!("remove-key-{i}"),
                        move |d| {
                            d.constraints.remove(i);
                        },
                        cx,
                    )),
            );
        }
        col.child(self.add_button(
            "add-unique",
            "Add unique key",
            |d| d.constraints.push(new_constraint(ConstraintKind::Unique)),
            cx,
        ))
    }

    fn foreign_tab(&self, r: &Ready, cx: &mut Context<Self>) -> gpui_kit::Div {
        let mut col = v_flex().gap_2();
        for (i, c) in r.draft.constraints.iter().enumerate() {
            let Some(f) = &c.foreign else { continue };
            let action = |update: bool, current: &str, cx: &mut Context<Self>| {
                let label = if update { "On update" } else { "On delete" };
                Button::new(SharedString::from(format!("{label}-{i}")))
                    .xsmall()
                    .label(format!("{label}: {current}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.edit(
                            |d| {
                                let Some(f) =
                                    d.constraints.get_mut(i).and_then(|c| c.foreign.as_mut())
                                else {
                                    return;
                                };
                                let action = if update {
                                    &mut f.on_update
                                } else {
                                    &mut f.on_delete
                                };
                                let next = ACTIONS
                                    .iter()
                                    .position(|a| a == action)
                                    .map_or(0, |n| (n + 1) % ACTIONS.len());
                                *action = ACTIONS[next].to_owned();
                            },
                            cx,
                        );
                    }))
            };
            let on_delete = action(false, &f.on_delete, cx);
            let on_update = action(true, &f.on_update, cx);
            col = col
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(self.input(Field::ConstraintName(i), 190.))
                        .child(self.input(Field::ConstraintColumns(i), 140.))
                        .child(Label::new("references"))
                        .child(self.input(Field::ForeignTable(i), 160.))
                        .child(self.input(Field::ForeignColumns(i), 120.)),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .pl_4()
                        .child(on_delete)
                        .child(on_update)
                        .child(self.remove_button(
                            format!("remove-fk-{i}"),
                            move |d| {
                                d.constraints.remove(i);
                            },
                            cx,
                        )),
                );
        }
        col.child(self.add_button(
            "add-fk",
            "Add foreign key",
            |d| {
                d.constraints
                    .push(new_constraint(ConstraintKind::ForeignKey))
            },
            cx,
        ))
    }

    fn checks_tab(&self, r: &Ready, cx: &mut Context<Self>) -> gpui_kit::Div {
        let mut col = v_flex().gap_2();
        for (i, c) in r.draft.constraints.iter().enumerate() {
            if c.kind != ConstraintKind::Check {
                continue;
            }
            col = col.child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(self.input(Field::ConstraintName(i), 190.))
                    .child(self.input(Field::Check(i), 380.))
                    .child(self.remove_button(
                        format!("remove-check-{i}"),
                        move |d| {
                            d.constraints.remove(i);
                        },
                        cx,
                    )),
            );
        }
        col.child(self.add_button(
            "add-check",
            "Add check",
            |d| d.constraints.push(new_constraint(ConstraintKind::Check)),
            cx,
        ))
    }

    fn indexes_tab(&self, r: &Ready, cx: &mut Context<Self>) -> gpui_kit::Div {
        let mut col = v_flex().gap_2();
        for (i, x) in r.draft.indexes.iter().enumerate() {
            col = col
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(self.input(Field::IndexName(i), 190.))
                        .child(self.input(Field::IndexKeys(i), 250.))
                        .child(
                            Checkbox::new(SharedString::from(format!("unique-{i}")))
                                .label("Unique")
                                .checked(x.unique)
                                .on_click(cx.listener(move |this, v: &bool, _, cx| {
                                    let v = *v;
                                    this.edit(
                                        |d| {
                                            if let Some(x) = d.indexes.get_mut(i) {
                                                x.unique = v;
                                            }
                                        },
                                        cx,
                                    );
                                })),
                        )
                        .child(self.remove_button(
                            format!("remove-index-{i}"),
                            move |d| {
                                d.indexes.remove(i);
                            },
                            cx,
                        )),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .pl_4()
                        .child(self.input(Field::IndexWhere(i), 250.))
                        .child(self.input(Field::IndexInclude(i), 180.)),
                );
        }
        col.child(self.add_button(
            "add-index",
            "Add index",
            |d| d.indexes.push(new_index()),
            cx,
        ))
    }

    fn partitioning_tab(&self, r: &Ready, cx: &mut Context<Self>) -> gpui_kit::Div {
        let muted = cx.theme().muted_foreground;
        let partition = r.draft.options().partition.as_ref();
        let strategy = partition.and_then(|p| p.strategy.clone());
        let mut col = v_flex().gap_2();
        if r.draft.is_new() {
            let mut row = h_flex().gap_1();
            for (choice, label) in [
                (None, "Not partitioned"),
                (Some("range"), "Range"),
                (Some("list"), "List"),
                (Some("hash"), "Hash"),
            ] {
                row = row.child(
                    Button::new(SharedString::from(label))
                        .small()
                        .ghost()
                        .selected(strategy.as_deref() == choice)
                        .label(label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let key = this.value(Field::PartitionKey);
                            this.restructure(
                                |d| {
                                    d.set_partitioning(choice, &key);
                                    if choice.is_none() {
                                        d.partitions.clear();
                                    }
                                },
                                window,
                                cx,
                            );
                        })),
                );
            }
            col = col.child(row);
            if strategy.is_some() {
                col = col.child(self.input(Field::PartitionKey, 300.));
            }
        } else if let Some(p) = partition.filter(|p| p.strategy.is_some()) {
            let kind = strategy.clone().unwrap_or_default();
            let key = p.key.clone().unwrap_or_default();
            let existing: Vec<_> = p.children.iter().map(|(_, t)| t.as_str()).collect();
            col = col
                .child(Label::new(format!("Partitioned by {kind} {key}.")))
                .child(
                    Label::new(format!("Partitions: {}", existing.join(", "))).text_color(muted),
                );
        } else {
            return col
                .child(Label::new("A table that exists cannot be partitioned.").text_color(muted));
        }
        if strategy.is_none() {
            return col;
        }
        for i in 0..r.draft.partitions.len() {
            col = col.child(
                h_flex()
                    .gap_2()
                    .child(self.input(Field::PartitionName(i), 200.))
                    .child(self.input(Field::PartitionBound(i), 340.))
                    .child(self.remove_button(
                        format!("remove-partition-{i}"),
                        move |d| {
                            d.partitions.remove(i);
                        },
                        cx,
                    )),
            );
        }
        col.child(self.add_button(
            "add-partition",
            "Add partition",
            |d| d.partitions.push(NewPartition::default()),
            cx,
        ))
    }

    fn options_tab(&self, r: &Ready, cx: &mut Context<Self>) -> gpui_kit::Div {
        let caps = r.session.info().capabilities;
        let options = r.draft.options();
        let check =
            |id: &'static str, label: &'static str, on: bool, set: fn(&mut TableDraft, bool)| {
                Checkbox::new(id)
                    .label(label)
                    .checked(on)
                    .on_click(cx.listener(move |this, v: &bool, _, cx| {
                        let v = *v;
                        this.edit(|d| set(d, v), cx);
                    }))
            };
        let mut col = v_flex().gap_2();
        if caps.contains(Capabilities::TABLE_STORAGE) {
            col = col
                .child(Label::new("Storage parameters"))
                .child(self.input(Field::Storage, 460.))
                .child(Label::new("Tablespace"))
                .child(self.input(Field::Tablespace, 300.))
                .child(check(
                    "unlogged",
                    "Unlogged",
                    options.unlogged,
                    TableDraft::set_unlogged,
                ));
        }
        if caps.contains(Capabilities::ROW_SECURITY) {
            col = col
                .child(check(
                    "row-security",
                    "Row-level security",
                    options.row_security,
                    TableDraft::set_row_security,
                ))
                .child(check(
                    "force-row-security",
                    "Apply row-level security to the owner too",
                    options.force_row_security,
                    TableDraft::set_force_row_security,
                ));
        }
        col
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
        if !r
            .session
            .info()
            .capabilities
            .contains(Capabilities::TRANSACTIONAL_DDL)
            && statements.len() > 1
        {
            col = col.child(
                Label::new(
                    "These statements run one by one. If one fails, those before it stay applied.",
                )
                .text_color(warning),
            );
        }
        col = col.child(Label::new("These statements will run:").text_color(muted));
        let mut list = v_flex().gap_1();
        for s in statements {
            list = list.child(Label::new(s.sql.clone()));
            if let Some(why) = &s.destructive {
                list = list.child(Label::new(format!("Careful: {why}.")).text_color(warning));
            }
        }
        col.child(
            div()
                .id("table-preview")
                .max_h(px(180.))
                .overflow_y_scroll()
                .child(list),
        )
    }

    fn form(&self, r: &Ready, cx: &mut Context<Self>) -> gpui_kit::Div {
        let caps = r.session.info().capabilities;
        let tabs = Tab::ALL
            .into_iter()
            .filter(|(tab, _)| match tab {
                Tab::Comment => caps.contains(Capabilities::COMMENTS),
                Tab::Partitioning => caps.contains(Capabilities::PARTITIONS),
                Tab::Options => {
                    caps.contains(Capabilities::TABLE_STORAGE)
                        || caps.contains(Capabilities::ROW_SECURITY)
                }
                _ => true,
            })
            .map(|(tab, label)| {
                Button::new(SharedString::from(label))
                    .small()
                    .ghost()
                    .selected(self.tab == tab)
                    .label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tab = tab;
                        this.focused = None;
                        cx.notify();
                    }))
            })
            .collect::<Vec<_>>();
        let body = match self.tab {
            Tab::Columns => self.columns_tab(r, cx),
            Tab::Keys => self.keys_tab(r, cx),
            Tab::ForeignKeys => self.foreign_tab(r, cx),
            Tab::Checks => self.checks_tab(r, cx),
            Tab::Indexes => self.indexes_tab(r, cx),
            Tab::Partitioning => self.partitioning_tab(r, cx),
            Tab::Options => self.options_tab(r, cx),
            Tab::Comment => v_flex().child(self.input(Field::Comment, 500.)),
        };
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(Label::new(format!("Table {}.", r.draft.schema_name())))
                    .child(self.input(Field::Name, 260.)),
            )
            .child(h_flex().gap_1().children(tabs))
            .child(
                div()
                    .id("table-form")
                    .h(px(260.))
                    .overflow_y_scroll()
                    .child(body),
            )
            .child(self.suggestion_row(cx))
            .child(self.preview(r, cx))
    }

    #[cfg(test)]
    pub fn column_count_for_test(&self) -> usize {
        self.draft().map_or(0, |d| d.columns.len())
    }

    #[cfg(test)]
    pub fn preview_for_test(&self) -> Option<Result<Vec<String>, String>> {
        match &self.state {
            State::Ready(r) => Some(
                r.preview
                    .clone()
                    .map(|s| s.into_iter().map(|s| s.sql).collect()),
            ),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn edit_for_test(
        &mut self,
        change: impl FnOnce(&mut TableDraft),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.restructure(change, window, cx);
    }

    /// Type into a field, as the user would.
    #[cfg(test)]
    pub fn type_for_test(
        &mut self,
        field: Field,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((input, _)) = self.inputs.get(&field) {
            let text = text.to_owned();
            input.update(cx, |s, cx| s.set_value(text, window, cx));
        }
        self.apply(field, text.to_owned(), cx);
    }

    #[cfg(test)]
    pub fn show_for_test(&mut self, tab: Tab, focused: Option<Field>, cx: &mut Context<Self>) {
        self.tab = tab;
        self.focused = focused;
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
        self.execute(window, cx);
    }

    #[cfg(test)]
    pub fn outcome_for_test(&self) -> (bool, Option<String>, Option<Vec<String>>) {
        (self.running, self.error.clone(), self.changed.clone())
    }
}

impl Render for TableDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let warning = cx.theme().warning;
        let mut col = v_flex().gap_2().p_2();
        col = match &self.state {
            State::Loading => col.child(Label::new("Reading the schema…").text_color(muted)),
            State::Failed(e) => col.child(Label::new(e.clone()).text_color(danger)),
            State::Ready(r) => col.child(self.form(r, cx)),
        };
        if let Some(changes) = &self.changed {
            col = col.child(
                Label::new(format!(
                    "The table changed on the server while this was open, so nothing was run. Your \
                     edits were moved to the new version; check the statements and run again. On \
                     the server: {}",
                    changes.join("; ")
                ))
                .text_color(warning),
            );
        }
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
        let text = self.script_text();
        let footer = h_flex()
            .gap_2()
            .items_center()
            .when(guard == GuardAction::Confirm, |f| {
                f.child(
                    Checkbox::new("confirm-table")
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
                Button::new("table-copy")
                    .small()
                    .label("Copy SQL")
                    .disabled(empty)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    }),
            )
            .child(
                Button::new("table-console")
                    .small()
                    .label("Open in console")
                    .disabled(empty)
                    .on_click(cx.listener(|this, _, window, cx| this.open_in_console(window, cx))),
            );
        let footer = if self.running {
            footer.child(
                Button::new("table-stop")
                    .small()
                    .label("Stop")
                    .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
            )
        } else {
            footer.child(
                Button::new("table-cancel")
                    .small()
                    .label("Cancel")
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
        };
        col.child(
            footer.child(
                Button::new("table-run")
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
pub fn open_table_dialog(
    conns: Entity<ProfileConnections>,
    target: TableTarget,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) {
    let title = if target.table.is_some() {
        "Modify table"
    } else {
        "New table"
    };
    let dialog = cx.new(|cx| TableDialog::new(conns, target, window, cx));
    window.open_dialog(cx, move |d, _, _| {
        d.title(title).width(px(860.)).child(dialog.clone())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_keys_are_read_from_one_line() {
        let keys: Vec<_> = split_list("a, lower(b, c) DESC, d asc,")
            .iter()
            .map(|k| key_of(k))
            .collect();
        assert_eq!(keys_text(&keys), "a, lower(b, c) desc, d");
    }
}
