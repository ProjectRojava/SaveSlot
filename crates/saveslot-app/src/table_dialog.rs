//! "New table…" and "Modify table…" (Phase 14g, SC-1): a form over a copy of the table, the exact
//! statements it will run, and Execute. The logic is `saveslot_schema::TableDraft`; this file
//! only shows it and runs what it returns.
//!
//! The form does not know where it is shown: a new table opens it in a dialog, a modified one in
//! the table's Structure tab (ADR-071). It reports that it is finished with [`TableEditorEvent`]
//! and its host closes it.
//!
//! Before running, the schema is read again: if the table changed on the server, the edits are
//! moved onto the new version and nothing is run until the new statements have been seen.
//! Read-only connections cannot run; production ones need the confirmation box.
//!
//! The form has a connection of its own, closed when the form and any run it started are gone:
//! the explorer's model reads share the database's metadata connection, one request at a time,
//! and on a remote server the form would wait behind them.

use crate::i18n::t;
use saveslot_core::timing::ActionTag;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, Icon, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Div, Entity, EventEmitter,
    FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use saveslot_core::{Capabilities, EnvTag, GuardAction, IndexKey, SchemaStatement, dialect_for};
use saveslot_model::{ConstraintKind, GeneratedColumn, Identity, ObjectKind, SchemaModel};
use saveslot_pg::SessionHandle;
use saveslot_schema::{
    NewPartition, OnlineAlgorithm, OnlineLock, TableDraft, new_constraint, new_index,
};

use crate::notify::{Notice, Severity, notify};
use crate::profile_connections::{Gone, ProfileConnections, ProfileEvent};
use crate::schema_run_ui;
use crate::state::AppState;
use crate::ui;

/// Which table the dialog is for.
#[derive(Debug, Clone)]
pub struct TableTarget {
    pub database: String,
    pub schema: String,
    /// `None` creates a new table.
    pub table: Option<String>,
}

/// The form is finished; its host closes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableEditorEvent {
    /// The statements ran. `renamed` is the table's new name when it changed.
    Done { renamed: Option<String> },
    /// Cancelled, or its statements went to a console instead.
    Closed,
}

/// Whether something else stops the change from running (unapplied data edits); asked again on
/// Execute because, in a tab, the user can edit data while the form is open.
pub type Blocker = Rc<dyn Fn(&App) -> bool>;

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
    /// MySQL and MariaDB table options.
    MysqlEngine,
    MysqlCharset,
    MysqlCollation,
    MysqlRowFormat,
    /// The first `AUTO_INCREMENT` value of a new table.
    MysqlAutoIncrement,
    /// `CURRENT_TIMESTAMP` or another expression the server stores on update.
    ColumnOnUpdate(usize),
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

    fn icon(self) -> IconName {
        match self {
            Tab::Columns => IconName::Columns3,
            Tab::Keys => IconName::KeyRound,
            Tab::ForeignKeys => IconName::Link,
            Tab::Checks => IconName::ShieldCheck,
            Tab::Indexes => IconName::ListTree,
            Tab::Partitioning => IconName::Layers,
            Tab::Options => IconName::Settings,
            Tab::Comment => IconName::FileCode,
        }
    }

    fn count(self, draft: &TableDraft) -> usize {
        let kind = |wanted: &[ConstraintKind]| {
            draft
                .constraints
                .iter()
                .filter(|c| wanted.contains(&c.kind))
                .count()
        };
        match self {
            Tab::Columns => draft.columns.len(),
            Tab::Keys => kind(&[ConstraintKind::PrimaryKey, ConstraintKind::Unique]),
            Tab::ForeignKeys => kind(&[ConstraintKind::ForeignKey]),
            Tab::Checks => kind(&[ConstraintKind::Check]),
            Tab::Indexes => draft.indexes.len(),
            Tab::Partitioning | Tab::Options | Tab::Comment => 0,
        }
    }
}

/// Which MySQL and MariaDB controls the form shows. Decided from the capabilities alone, so an
/// engine that lacks one never sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MysqlControls {
    table_options: bool,
    online_ddl: bool,
    unsigned_and_on_update: bool,
    auto_increment: bool,
    invisible: bool,
}

impl MysqlControls {
    fn of(caps: Capabilities, new_table: bool) -> Self {
        Self {
            table_options: caps.contains(Capabilities::TABLE_OPTIONS),
            // The algorithm and lock belong to an `ALTER TABLE`, which a new table has none of.
            online_ddl: caps.contains(Capabilities::ONLINE_DDL_OPTIONS) && !new_table,
            unsigned_and_on_update: caps.contains(Capabilities::TABLE_OPTIONS),
            auto_increment: caps.contains(Capabilities::AUTO_INCREMENT),
            invisible: caps.contains(Capabilities::INVISIBLE_COLUMNS),
        }
    }
}

/// How wide a cell of a form grid is.
#[derive(Clone, Copy)]
enum W {
    Px(f32),
    Fill,
}

fn cell(w: W, child: impl IntoElement) -> Div {
    let d = div().flex_shrink_0();
    match w {
        W::Px(n) => d.w(px(n)),
        W::Fill => d.flex_1().min_w(px(140.)),
    }
    .child(child)
}

/// The frame of a grid: a bordered box whose rows are divided by hairlines.
fn grid(cx: &App) -> Div {
    v_flex()
        .border_1()
        .border_color(cx.theme().border)
        .rounded(ui::RADIUS)
        .overflow_hidden()
}

/// The column titles of a grid.
fn grid_header(cells: &[(&'static str, W)], cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .gap(ui::space::SM)
        .px(ui::space::SM)
        .py(px(6.))
        .bg(theme.table_head)
        .text_size(ui::text::XS)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.muted_foreground)
        .children(
            cells
                .iter()
                .map(|(label, w)| cell(*w, label.to_uppercase())),
        )
}

/// One row of a grid.
fn grid_row(id: impl Into<gpui_kit::ElementId>, cx: &App) -> gpui_kit::Stateful<Div> {
    let theme = cx.theme();
    h_flex()
        .id(id)
        .gap(ui::space::SM)
        .items_center()
        .px(ui::space::SM)
        .py(px(4.))
        .border_t_1()
        .border_color(crate::theme::edge(theme.border, 0.6, cx))
        .hover(|s| s.bg(theme.list_hover))
}

/// A grid with nothing in it yet: what goes there.
fn grid_empty(text: &'static str, cx: &App) -> Div {
    div()
        .px(ui::space::MD)
        .py(ui::space::MD)
        .border_t_1()
        .border_color(crate::theme::edge(cx.theme().border, 0.6, cx))
        .child(ui::caption(text, cx))
}

/// A labelled field of a column's details.
#[track_caller]
fn labelled(label: &'static str, field: AnyElement, cx: &App) -> Div {
    v_flex()
        .gap(px(3.))
        .child(ui::caption(label, cx))
        .child(field)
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
    /// Columns whose details (generated, collation, comment, identity) are open.
    expanded: std::collections::HashSet<usize>,
    /// Shown in a tab rather than a dialog: it fills the space it is given.
    in_tab: bool,
    blocker: Option<Blocker>,
}

impl EventEmitter<TableEditorEvent> for TableDialog {}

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
        let (profile, password) = conns.read(cx).connection_params(&target.database);
        let rt = cx.global::<AppState>().runtime.clone();
        let wanted = target.clone();
        cx.spawn_in(window, async move |this, cx| {
            let started = std::time::Instant::now();
            let read = async {
                let tag = ActionTag::new(t!("action-open-editor"));
                let session = SessionHandle::connect_in(&rt, &profile, password, Some(&tag))
                    .await?
                    .in_action(&tag);
                let schema = session
                    .read_table_form_schema(
                        &wanted.schema,
                        wanted.table.as_deref(),
                        crate::profile_connections::unix_now(),
                    )
                    .await?;
                Ok::<_, saveslot_core::CoreError>((session, schema))
            }
            .await;
            tracing::info!(elapsed = ?started.elapsed(), "table form: schema read");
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
            expanded: Default::default(),
            in_tab: false,
            blocker: None,
        }
    }

    /// The form for a table's Structure tab: it fills the tab, and `blocker` is asked before
    /// anything runs.
    pub fn in_tab(mut self, blocker: Blocker) -> Self {
        self.in_tab = true;
        self.blocker = Some(blocker);
        self
    }

    /// Edits not yet run: the draft makes statements, or cannot (it is half-typed).
    pub fn dirty(&self) -> bool {
        match &self.state {
            State::Ready(r) => {
                r.preview.as_ref().is_ok_and(|s| !s.is_empty()) || r.preview.is_err()
            }
            _ => false,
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
        // The form reads only the table and what depends on it (ADR-072): the other tables a key
        // can point at come from the explorer's model.
        if let Some(model) = self
            .conns
            .read(cx)
            .models
            .get(&wanted.database)
            .and_then(|m| m.model.clone())
        {
            let mut others = Vec::new();
            for s in &model.schemas {
                tables(s, &mut others);
            }
            others.retain(|(s, t, _)| !targets.iter().any(|(s2, t2, _)| s == s2 && t == t2));
            targets.extend(others);
        }
        let draft = match &wanted.table {
            Some(table) => TableDraft::modify(engine, &wanted.database, schema, table),
            None => Ok(TableDraft::create(engine, &wanted.database, schema)),
        };
        match draft {
            Ok(mut draft) => {
                draft.set_capabilities(session.info().capabilities);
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
            Field::MysqlEngine => d.mysql_options().engine,
            Field::MysqlCharset => d.mysql_options().charset,
            Field::MysqlCollation => d.mysql_options().collation,
            Field::MysqlRowFormat => d.mysql_options().row_format,
            Field::MysqlAutoIncrement => d
                .mysql_options()
                .auto_increment
                .map(|n| n.to_string())
                .unwrap_or_default(),
            Field::ColumnOnUpdate(i) => column(i)
                .and_then(|c| c.on_update.clone())
                .unwrap_or_default(),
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
                    Field::MysqlEngine
                    | Field::MysqlCharset
                    | Field::MysqlCollation
                    | Field::MysqlRowFormat
                    | Field::MysqlAutoIncrement => {
                        let mut o = d.mysql_options();
                        let t = text.trim().to_owned();
                        match field {
                            Field::MysqlEngine => o.engine = t,
                            Field::MysqlCharset => o.charset = t,
                            Field::MysqlCollation => o.collation = t,
                            Field::MysqlRowFormat => o.row_format = t,
                            _ => o.auto_increment = t.parse().ok().filter(|n| *n > 0),
                        }
                        d.set_mysql_options(o);
                    }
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
                    | Field::ColumnOnUpdate(i)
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
                            Field::ColumnOnUpdate(_) => c.on_update = optional(&text),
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
            Field::MysqlEngine,
            Field::MysqlCharset,
            Field::MysqlCollation,
            Field::MysqlRowFormat,
            Field::MysqlAutoIncrement,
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
                Field::ColumnOnUpdate(i),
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
                Field::MysqlEngine => "InnoDB",
                Field::MysqlCharset => "the database's default",
                Field::MysqlCollation => "the database's default",
                Field::MysqlRowFormat => "the engine's default",
                Field::MysqlAutoIncrement => "1",
                Field::ColumnOnUpdate(_) => "on update, e.g. CURRENT_TIMESTAMP",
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
        // Rows may have moved: what was open belongs to another column now.
        self.expanded.clear();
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
        if self.blocker.as_ref().is_some_and(|b| b(cx)) {
            self.error = Some(
                "Apply or discard your pending data changes before changing the table.".into(),
            );
            cx.notify();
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
        self.changed = None;
        let conns = self.conns.clone();
        let target = self.target.clone();
        let handle = window.window_handle();
        // Detached: the refresh and the history line must happen even if the dialog is closed.
        cx.spawn(async move |this, cx| {
            let fresh = session
                .read_table_form_schema(
                    &target.schema,
                    target.table.as_deref(),
                    crate::profile_connections::unix_now(),
                )
                .await;
            let checked = match fresh {
                Ok(fresh) => match draft.changed_on_server(&fresh) {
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
                // Before `Dropped`, which closes the old name's tab: the host can open the new
                // name's first.
                if res.is_ok() {
                    let renamed = renamed.as_ref().map(|_| draft.name.trim().to_owned());
                    this.update(cx, |t, cx| {
                        t.running = false;
                        cx.emit(TableEditorEvent::Done { renamed });
                    })
                    .ok();
                }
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

    fn open_in_console(&mut self, cx: &mut Context<Self>) {
        let (database, sql) = (self.target.database.clone(), self.script_text());
        self.conns.update(cx, |_, cx| {
            cx.emit(ProfileEvent::OpenSql { database, sql });
        });
        cx.emit(TableEditorEvent::Closed);
    }

    /// Cancel: in a tab, edits are asked about first; a dialog's are in plain sight.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !(self.in_tab && self.dirty()) {
            return cx.emit(TableEditorEvent::Closed);
        }
        let me = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let me = me.clone();
            alert
                .title("Discard your changes to the table?")
                .description("Nothing has been run. Your edits in this form are discarded.")
                .ok_text("Discard")
                .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    me.update(cx, |_, cx| cx.emit(TableEditorEvent::Closed));
                    true
                })
        });
    }

    // ---- view ------------------------------------------------------------------------------

    /// The whole form while there is no table to show yet: what is going on, centred, and a
    /// button to leave.
    fn waiting(&self, state: Div, leave: &'static str, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .when(self.in_tab, |v| v.size_full())
            .when(!self.in_tab, |v| v.h(px(320.)))
            .p_2()
            .child(div().flex_1().min_h_0().child(state))
            .child(
                h_flex().justify_center().pb(ui::space::LG).child(
                    Button::new("table-leave")
                        .small()
                        .label(leave)
                        .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))),
                ),
            )
            .into_any_element()
    }

    fn input(&self, field: Field, width: f32) -> AnyElement {
        match self.inputs.get(&field) {
            Some((input, _)) => div()
                .w(px(width))
                .child(Input::new(input).small())
                .into_any_element(),
            None => div().into_any_element(),
        }
    }

    /// An input as wide as its grid cell.
    fn field(&self, field: Field) -> AnyElement {
        match self.inputs.get(&field) {
            Some((input, _)) => Input::new(input).small().into_any_element(),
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
        tooltip: &'static str,
        remove: impl Fn(&mut TableDraft) + 'static,
        cx: &mut Context<Self>,
    ) -> Button {
        Button::new(SharedString::from(id))
            .xsmall()
            .icon(IconName::Trash)
            .tooltip(tooltip)
            .with_variant(crate::ui::destructive(cx))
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
    ) -> Div {
        h_flex().child(
            Button::new(id)
                .small()
                .ghost()
                .icon(IconName::Plus)
                .label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.restructure(add, window, cx);
                })),
        )
    }

    /// A choice between a few values, as a row of toggles.
    fn segmented(
        id: &str,
        options: &[&'static str],
        chosen: usize,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut TableDraft, usize) + Clone + 'static,
    ) -> Div {
        h_flex()
            .gap(px(2.))
            .children(options.iter().enumerate().map(|(n, label)| {
                let pick = pick.clone();
                Button::new(SharedString::from(format!("{id}-{n}")))
                    .xsmall()
                    .ghost()
                    .selected(n == chosen)
                    .label(*label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let pick = pick.clone();
                        this.edit(move |d| pick(d, n), cx);
                    }))
            }))
    }

    /// A checkbox that sets a flag of column `at`.
    fn column_flag(
        &self,
        id: String,
        label: &'static str,
        on: bool,
        set: impl Fn(&mut saveslot_model::Column, bool) + Clone + 'static,
        at: usize,
        cx: &mut Context<Self>,
    ) -> Checkbox {
        Checkbox::new(SharedString::from(id))
            .label(label)
            .checked(on)
            .on_click(cx.listener(move |this, v: &bool, _, cx| {
                let (v, set) = (*v, set.clone());
                this.edit(
                    move |d| {
                        if let Some(c) = d.columns.get_mut(at) {
                            set(&mut c.column, v);
                        }
                    },
                    cx,
                );
            }))
    }

    fn columns_tab(&self, r: &Ready, cx: &mut Context<Self>) -> gpui_kit::Div {
        let caps = r.session.info().capabilities;
        let reorder = r.draft.can_reorder();
        let is_new_table = r.draft.is_new();
        let (primary, muted) = (cx.theme().primary, cx.theme().muted_foreground);
        let actions = if reorder { 116. } else { 60. };
        let mut g = grid(cx).child(grid_header(
            &[
                ("#", W::Px(28.)),
                ("Name", W::Px(200.)),
                ("Type", W::Px(200.)),
                ("Not null", W::Px(64.)),
                ("Key", W::Px(36.)),
                ("Default", W::Fill),
                ("", W::Px(actions)),
            ],
            cx,
        ));
        if r.draft.columns.is_empty() {
            g = g.child(grid_empty("No columns yet.", cx));
        }
        for (i, c) in r.draft.columns.iter().enumerate() {
            let column = &c.column;
            let name = column.name.clone();
            let in_key = r.draft.primary_key().contains(&name);
            let added = c.origin.is_none() && !is_new_table;
            let open = self.expanded.contains(&i);
            let details = column.generated.is_some()
                || column.collation.is_some()
                || column.comment.is_some()
                || column.identity.is_some();
            let number = div()
                .text_size(ui::text::SM)
                .text_color(if added { primary } else { muted })
                .child(if added {
                    "new".to_owned()
                } else {
                    (i + 1).to_string()
                });
            let fixed = in_key && !r.draft.key_takes_null(c);
            let not_null = Checkbox::new(SharedString::from(format!("null-{i}")))
                .checked(!column.nullable || fixed)
                .disabled(fixed)
                .on_click(cx.listener(move |this, v: &bool, _, cx| {
                    let v = *v;
                    this.edit(
                        |d| {
                            if let Some(c) = d.columns.get_mut(i) {
                                c.column.nullable = !v;
                            }
                        },
                        cx,
                    );
                }));
            let key = Button::new(SharedString::from(format!("pk-{i}")))
                .xsmall()
                .ghost()
                .icon(IconName::KeyRound)
                .selected(in_key)
                .tooltip(if in_key {
                    "In the primary key: click to take it out"
                } else {
                    "Add to the primary key"
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    let name = name.clone();
                    this.restructure(|d| d.toggle_primary_key(&name), window, cx);
                }));
            let mut tools = h_flex().gap(px(2.)).justify_end().child(
                Button::new(SharedString::from(format!("details-{i}")))
                    .xsmall()
                    .ghost()
                    .icon(if open {
                        IconName::ChevronUp
                    } else {
                        IconName::SlidersHorizontal
                    })
                    .selected(open || details)
                    .tooltip(if details {
                        "More: generated, collation, comment, identity (some are set)"
                    } else {
                        "More: generated, collation, comment, identity"
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.expanded.remove(&i) {
                            this.expanded.insert(i);
                        }
                        cx.notify();
                    })),
            );
            if reorder {
                for (up, icon, tip) in [
                    (true, IconName::ChevronUp, "Move up"),
                    (false, IconName::ChevronDown, "Move down"),
                ] {
                    tools = tools.child(
                        Button::new(SharedString::from(format!("move-{up}-{i}")))
                            .xsmall()
                            .ghost()
                            .icon(icon)
                            .tooltip(tip)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.restructure(|d| d.move_column(i, up), window, cx);
                            })),
                    );
                }
            }
            tools = tools.child(self.remove_button(
                format!("remove-column-{i}"),
                "Remove the column",
                move |d| d.remove_column(i),
                cx,
            ));
            g = g.child(
                grid_row(("column", i), cx)
                    .when(open, |row| row.bg(cx.theme().list_hover))
                    .child(cell(W::Px(28.), number))
                    .child(cell(W::Px(200.), self.field(Field::ColumnName(i))))
                    .child(cell(W::Px(200.), self.field(Field::ColumnType(i))))
                    .child(cell(W::Px(64.), h_flex().justify_center().child(not_null)))
                    .child(cell(W::Px(36.), key))
                    .child(cell(W::Fill, self.field(Field::ColumnDefault(i))))
                    .child(cell(W::Px(actions), tools)),
            );
            if !open {
                continue;
            }
            let mut more = h_flex()
                .gap(ui::space::MD)
                .flex_wrap()
                .items_end()
                .pl(px(44.))
                .pr(ui::space::SM)
                .pt(px(2.))
                .pb(ui::space::SM)
                .bg(cx.theme().list_hover)
                .child(labelled(
                    "Generated as",
                    self.input(Field::ColumnGenerated(i), 240.),
                    cx,
                ))
                .child(labelled(
                    "Collation",
                    self.input(Field::ColumnCollation(i), 140.),
                    cx,
                ));
            if caps.contains(Capabilities::IDENTITY_COLUMNS) {
                let chosen = match &column.identity {
                    None => 0,
                    Some(x) if !x.always => 1,
                    Some(_) => 2,
                };
                more = more.child(labelled(
                    "Identity",
                    Self::segmented(
                        &format!("identity-{i}"),
                        &["None", "By default", "Always"],
                        chosen,
                        cx,
                        move |d, n| {
                            let Some(c) = d.columns.get_mut(i) else {
                                return;
                            };
                            let sequence =
                                c.column.identity.as_ref().and_then(|x| x.sequence.clone());
                            c.column.identity = (n > 0).then_some(Identity {
                                always: n == 2,
                                sequence,
                            });
                        },
                    )
                    .into_any_element(),
                    cx,
                ));
            }
            let mysql = MysqlControls::of(caps, r.draft.is_new());
            if mysql.unsigned_and_on_update {
                more = more.child(labelled(
                    "On update",
                    self.input(Field::ColumnOnUpdate(i), 200.),
                    cx,
                ));
                more = more.child(self.column_flag(
                    format!("unsigned-{i}"),
                    "Unsigned",
                    column.unsigned,
                    move |c, v| c.unsigned = v,
                    i,
                    cx,
                ));
            }
            if mysql.auto_increment {
                more = more.child(self.column_flag(
                    format!("auto-increment-{i}"),
                    "Auto-increment",
                    column.auto_increment,
                    move |c, v| c.auto_increment = v,
                    i,
                    cx,
                ));
            }
            if mysql.invisible {
                more = more.child(self.column_flag(
                    format!("invisible-{i}"),
                    "Invisible",
                    column.invisible,
                    move |c, v| c.invisible = v,
                    i,
                    cx,
                ));
            }
            if caps.contains(Capabilities::COMMENTS) {
                more = more.child(div().flex_1().min_w(px(200.)).child(labelled(
                    "Comment",
                    self.field(Field::ColumnComment(i)),
                    cx,
                )));
            }
            g = g.child(more);
        }
        v_flex().gap(ui::space::SM).child(g).child(self.add_button(
            "add-column",
            "Add column",
            TableDraft::add_column,
            cx,
        ))
    }

    fn keys_tab(&self, r: &Ready, cx: &mut Context<Self>) -> gpui_kit::Div {
        let (warning, primary) = (cx.theme().warning, cx.theme().primary);
        let mut g = grid(cx).child(grid_header(
            &[
                ("Kind", W::Px(100.)),
                ("Name", W::Px(220.)),
                ("Columns", W::Fill),
                ("", W::Px(28.)),
            ],
            cx,
        ));
        let mut any = false;
        for (i, c) in r.draft.constraints.iter().enumerate() {
            let kind = match c.kind {
                ConstraintKind::PrimaryKey => ui::badge("PRIMARY KEY", warning, cx),
                ConstraintKind::Unique => ui::badge("UNIQUE", primary, cx),
                _ => continue,
            };
            any = true;
            g = g.child(
                grid_row(("key", i), cx)
                    .child(cell(W::Px(100.), h_flex().child(kind)))
                    .child(cell(W::Px(220.), self.field(Field::ConstraintName(i))))
                    .child(cell(W::Fill, self.field(Field::ConstraintColumns(i))))
                    .child(cell(
                        W::Px(28.),
                        self.remove_button(
                            format!("remove-key-{i}"),
                            "Remove the key",
                            move |d| {
                                d.constraints.remove(i);
                            },
                            cx,
                        ),
                    )),
            );
        }
        if !any {
            g = g.child(grid_empty(
                "No keys. Tick the key of a column on Columns for a primary key.",
                cx,
            ));
        }
        v_flex().gap(ui::space::SM).child(g).child(self.add_button(
            "add-unique",
            "Add unique key",
            |d| d.constraints.push(new_constraint(ConstraintKind::Unique)),
            cx,
        ))
    }

    fn foreign_tab(&self, r: &Ready, cx: &mut Context<Self>) -> gpui_kit::Div {
        let me = cx.entity().downgrade();
        let mut g = grid(cx).child(grid_header(
            &[
                ("Name", W::Px(170.)),
                ("Columns", W::Px(140.)),
                ("", W::Px(16.)),
                ("References", W::Fill),
                ("Their columns", W::Px(130.)),
                ("On delete", W::Px(110.)),
                ("On update", W::Px(110.)),
                ("", W::Px(28.)),
            ],
            cx,
        ));
        let mut any = false;
        for (i, c) in r.draft.constraints.iter().enumerate() {
            let Some(f) = &c.foreign else { continue };
            any = true;
            let action = |update: bool, current: &str| {
                let me = me.clone();
                let current = current.to_owned();
                Button::new(SharedString::from(format!("fk-action-{update}-{i}")))
                    .xsmall()
                    .outline()
                    .label(current.clone())
                    .dropdown_menu(move |menu, _, _| {
                        let mut menu = menu;
                        for a in ACTIONS {
                            let me = me.clone();
                            menu = menu.item(PopupMenuItem::new(a).checked(a == current).on_click(
                                move |_, _, cx| {
                                    me.update(cx, |this, cx| {
                                        this.edit(
                                            |d| {
                                                if let Some(f) = d
                                                    .constraints
                                                    .get_mut(i)
                                                    .and_then(|c| c.foreign.as_mut())
                                                {
                                                    let slot = if update {
                                                        &mut f.on_update
                                                    } else {
                                                        &mut f.on_delete
                                                    };
                                                    *slot = a.to_owned();
                                                }
                                            },
                                            cx,
                                        );
                                    })
                                    .ok();
                                },
                            ));
                        }
                        menu
                    })
            };
            g = g.child(
                grid_row(("fk", i), cx)
                    .child(cell(W::Px(170.), self.field(Field::ConstraintName(i))))
                    .child(cell(W::Px(140.), self.field(Field::ConstraintColumns(i))))
                    .child(cell(
                        W::Px(16.),
                        Icon::new(IconName::ArrowUpRight)
                            .size_3p5()
                            .text_color(cx.theme().muted_foreground),
                    ))
                    .child(cell(W::Fill, self.field(Field::ForeignTable(i))))
                    .child(cell(W::Px(130.), self.field(Field::ForeignColumns(i))))
                    .child(cell(W::Px(110.), action(false, &f.on_delete)))
                    .child(cell(W::Px(110.), action(true, &f.on_update)))
                    .child(cell(
                        W::Px(28.),
                        self.remove_button(
                            format!("remove-fk-{i}"),
                            "Remove the foreign key",
                            move |d| {
                                d.constraints.remove(i);
                            },
                            cx,
                        ),
                    )),
            );
        }
        if !any {
            g = g.child(grid_empty("No foreign keys.", cx));
        }
        v_flex().gap(ui::space::SM).child(g).child(self.add_button(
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
        let mut g = grid(cx).child(grid_header(
            &[
                ("Name", W::Px(220.)),
                ("Expression", W::Fill),
                ("", W::Px(28.)),
            ],
            cx,
        ));
        let mut any = false;
        for (i, c) in r.draft.constraints.iter().enumerate() {
            if c.kind != ConstraintKind::Check {
                continue;
            }
            any = true;
            g = g.child(
                grid_row(("check", i), cx)
                    .child(cell(W::Px(220.), self.field(Field::ConstraintName(i))))
                    .child(cell(W::Fill, self.field(Field::Check(i))))
                    .child(cell(
                        W::Px(28.),
                        self.remove_button(
                            format!("remove-check-{i}"),
                            "Remove the check",
                            move |d| {
                                d.constraints.remove(i);
                            },
                            cx,
                        ),
                    )),
            );
        }
        if !any {
            g = g.child(grid_empty("No checks.", cx));
        }
        v_flex().gap(ui::space::SM).child(g).child(self.add_button(
            "add-check",
            "Add check",
            |d| d.constraints.push(new_constraint(ConstraintKind::Check)),
            cx,
        ))
    }

    fn indexes_tab(&self, r: &Ready, cx: &mut Context<Self>) -> gpui_kit::Div {
        let mut g = grid(cx).child(grid_header(
            &[
                ("Name", W::Px(190.)),
                ("Columns", W::Fill),
                ("Unique", W::Px(52.)),
                ("Where (partial)", W::Px(200.)),
                ("Include", W::Px(150.)),
                ("", W::Px(28.)),
            ],
            cx,
        ));
        for (i, x) in r.draft.indexes.iter().enumerate() {
            g = g.child(
                grid_row(("index", i), cx)
                    .child(cell(W::Px(190.), self.field(Field::IndexName(i))))
                    .child(cell(W::Fill, self.field(Field::IndexKeys(i))))
                    .child(cell(
                        W::Px(52.),
                        h_flex().justify_center().child(
                            Checkbox::new(SharedString::from(format!("unique-{i}")))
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
                        ),
                    ))
                    .child(cell(W::Px(200.), self.field(Field::IndexWhere(i))))
                    .child(cell(W::Px(150.), self.field(Field::IndexInclude(i))))
                    .child(cell(
                        W::Px(28.),
                        self.remove_button(
                            format!("remove-index-{i}"),
                            "Remove the index",
                            move |d| {
                                d.indexes.remove(i);
                            },
                            cx,
                        ),
                    )),
            );
        }
        if r.draft.indexes.is_empty() {
            g = g.child(grid_empty(
                "No indexes of their own. Those behind keys are on Keys.",
                cx,
            ));
        }
        v_flex().gap(ui::space::SM).child(g).child(self.add_button(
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
                        "Remove the partition",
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

    /// MySQL and MariaDB: how the server may run the `ALTER TABLE`. Only for a table that exists.
    fn online_options(&self, r: &Ready, cx: &mut Context<Self>) -> Option<gpui_kit::Div> {
        let caps = r.session.info().capabilities;
        if !MysqlControls::of(caps, r.draft.is_new()).online_ddl {
            return None;
        }

        let algorithm = match r.draft.algorithm {
            None => 0,
            Some(OnlineAlgorithm::Default) => 1,
            Some(OnlineAlgorithm::Instant) => 2,
            Some(OnlineAlgorithm::Inplace) => 3,
            Some(OnlineAlgorithm::Copy) => 4,
        };
        let lock = match r.draft.lock {
            None => 0,
            Some(OnlineLock::Default) => 1,
            Some(OnlineLock::None) => 2,
            Some(OnlineLock::Shared) => 3,
            Some(OnlineLock::Exclusive) => 4,
        };
        Some(
            v_flex()
                .gap_2()
                .child(Label::new("Algorithm"))
                .child(Self::segmented(
                    "algorithm",
                    &["Server's choice", "Default", "Instant", "Inplace", "Copy"],
                    algorithm,
                    cx,
                    |d, n| {
                        d.algorithm = [
                            None,
                            Some(OnlineAlgorithm::Default),
                            Some(OnlineAlgorithm::Instant),
                            Some(OnlineAlgorithm::Inplace),
                            Some(OnlineAlgorithm::Copy),
                        ]
                        .get(n)
                        .copied()
                        .flatten();
                    },
                ))
                .child(Label::new("Lock"))
                .child(Self::segmented(
                    "lock",
                    &["Server's choice", "Default", "None", "Shared", "Exclusive"],
                    lock,
                    cx,
                    |d, n| {
                        d.lock = [
                            None,
                            Some(OnlineLock::Default),
                            Some(OnlineLock::None),
                            Some(OnlineLock::Shared),
                            Some(OnlineLock::Exclusive),
                        ]
                        .get(n)
                        .copied()
                        .flatten();
                    },
                ))
                .child(
                    Label::new(
                        "The server refuses a choice the change cannot honour, and says why.",
                    )
                    .text_color(cx.theme().muted_foreground),
                ),
        )
    }

    fn options_tab(&self, r: &Ready, cx: &mut Context<Self>) -> gpui_kit::Div {
        let caps = r.session.info().capabilities;
        let options = r.draft.options();
        let online = self.online_options(r, cx);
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
        if MysqlControls::of(caps, r.draft.is_new()).table_options {
            col = col
                .child(Label::new("Storage engine"))
                .child(self.input(Field::MysqlEngine, 200.))
                .child(Label::new("Character set"))
                .child(self.input(Field::MysqlCharset, 200.))
                .child(Label::new("Collation"))
                .child(self.input(Field::MysqlCollation, 260.))
                .child(Label::new("Row format"))
                .child(self.input(Field::MysqlRowFormat, 200.));
            if r.draft.is_new() {
                col = col
                    .child(Label::new("First AUTO_INCREMENT value"))
                    .child(self.input(Field::MysqlAutoIncrement, 120.));
            }
        }
        if let Some(online) = online {
            col = col.child(online);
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
        if let Some(notice) =
            saveslot_core::partial_failure_notice(statements, r.session.info().capabilities)
        {
            col = col.child(Label::new(notice).text_color(warning));
        }
        col = col.child(ui::caption("These statements will run", cx));
        let theme = cx.theme();
        let mut list = v_flex().gap(ui::space::SM).p(ui::space::SM);
        for s in statements {
            list = list.child(
                v_flex()
                    .child(
                        div()
                            .font_family(theme.mono_font_family.clone())
                            .text_size(ui::text::MD)
                            .child(s.sql.clone()),
                    )
                    .children(s.destructive.as_ref().map(|why| {
                        div()
                            .text_size(ui::text::SM)
                            .text_color(warning)
                            .child(format!("Careful: {why}."))
                    })),
            );
        }
        col.child(
            div()
                .id("table-preview")
                .max_h(px(if self.in_tab { 240. } else { 180. }))
                .overflow_y_scroll()
                .border_1()
                .border_color(theme.border)
                .rounded(ui::RADIUS)
                .bg(theme.secondary.opacity(0.35))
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
                        || MysqlControls::of(caps, false).table_options
                        || MysqlControls::of(caps, false).online_ddl
                }
                _ => true,
            })
            .map(|(tab, label)| {
                ui::strip_tab(label, tab.icon(), label, self.tab == tab, cx)
                    .children(ui::count(tab.count(&r.draft), cx))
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
        let pending = r.preview.as_ref().map(Vec::len);
        let (status, colour) = match pending {
            Err(_) => ("Incomplete".to_owned(), cx.theme().danger),
            Ok(0) => ("No changes".to_owned(), cx.theme().muted_foreground),
            Ok(1) => ("1 statement to run".to_owned(), cx.theme().primary),
            Ok(n) => (format!("{n} statements to run"), cx.theme().primary),
        };
        v_flex()
            .gap_2()
            .when(self.in_tab, |v| v.flex_1().min_h_0())
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .text_size(ui::text::LG)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if r.draft.is_new() {
                                "New table"
                            } else {
                                "Modify table"
                            }),
                    )
                    .child(ui::caption(format!("{}.", r.draft.schema_name()), cx))
                    .child(self.input(Field::Name, 260.))
                    .child(ui::spacer())
                    .child(ui::badge(status, colour, cx)),
            )
            .child(
                h_flex()
                    .h(ui::TAB_HEIGHT)
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .children(tabs),
            )
            .child(
                div()
                    .id("table-form")
                    .when(self.in_tab, |d| d.flex_1().min_h(px(160.)))
                    .when(!self.in_tab, |d| d.h(px(260.)))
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
    pub fn expand_for_test(&mut self, column: usize, cx: &mut Context<Self>) {
        self.expanded.insert(column);
        cx.notify();
    }

    #[cfg(test)]
    pub fn cancel_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel(window, cx);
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
        let danger = cx.theme().danger;
        let warning = cx.theme().warning;
        let mut col = v_flex().gap_2().p_2().when(self.in_tab, |c| c.size_full());
        col = match &self.state {
            // Nothing to copy, confirm or run yet: only a way out.
            State::Loading => {
                return self.waiting(ui::loading("Reading the schema…", cx), "Cancel", cx);
            }
            State::Failed(e) => {
                let state =
                    ui::error_state("The table could not be read", e.clone(), Vec::new(), cx);
                return self.waiting(state, "Close", cx);
            }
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
            .pt(ui::space::SM)
            .border_t_1()
            .border_color(cx.theme().border)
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
                    .on_click(cx.listener(|this, _, _, cx| this.open_in_console(cx))),
            );
        let footer = if self.running {
            footer.child(
                Button::new("table-stop")
                    .small()
                    .label("Stop")
                    .with_variant(crate::ui::destructive(cx))
                    .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
            )
        } else {
            footer.child(
                Button::new("table-cancel")
                    .small()
                    .label("Cancel")
                    .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))),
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
        .into_any_element()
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
    let handle = window.window_handle();
    cx.subscribe(&dialog, move |_, _: &TableEditorEvent, cx| {
        handle
            .update(cx, |_, window, cx| window.close_dialog(cx))
            .ok();
    })
    .detach();
    window.open_dialog(cx, move |d, window, _| {
        d.title(title)
            .width(px(1040.).min(window.viewport_size().width - px(48.)))
            .child(dialog.clone())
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

#[cfg(test)]
mod mysql_controls_tests {
    use super::*;
    #[test]
    fn the_table_dialog_shows_mysql_fields_only_with_the_capabilities() {
        // A server without any of the MySQL family's capabilities shows none of its fields.
        let c = MysqlControls::of(Capabilities::NONE, false);
        assert!(
            !(c.table_options
                || c.online_ddl
                || c.unsigned_and_on_update
                || c.invisible
                || c.auto_increment),
            "{c:?}"
        );
        let caps = Capabilities::TABLE_OPTIONS
            | Capabilities::ONLINE_DDL_OPTIONS
            | Capabilities::INVISIBLE_COLUMNS;
        let existing = MysqlControls::of(caps, false);
        assert!(existing.table_options && existing.online_ddl && existing.invisible);
        // A new table has no `ALTER TABLE`, so no algorithm or lock to choose.
        assert!(!MysqlControls::of(caps, true).online_ddl);
        // A server that predates invisible columns does not offer them.
        let old = caps.without(Capabilities::INVISIBLE_COLUMNS);
        assert!(!MysqlControls::of(old, false).invisible);
    }
}
