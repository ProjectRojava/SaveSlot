//! The "Import data…" wizard (Phase 13e): source file and how to read it → target table (the one
//! it was opened on, or a new one with an editable `CREATE TABLE`) → column mapping with
//! transforms and a preview of the first 100 mapped rows, problems highlighted → options (error
//! policy, transactions, truncate, triggers). Nothing is written until "Import", which hands the
//! job to [`ImportTasks`](crate::import::ImportTasks).
//!
//! Guard rails as for edits: a read-only profile cannot open it, a production profile must be
//! confirmed, and emptying the table first must be confirmed too.

use crate::i18n::t;
use saveslot_core::timing::ActionTag;
use std::path::{Path, PathBuf};

use gpui_kit::component::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    px,
};
use saveslot_core::load::{
    Creates, LoadColumn, LoadSpec, LoadTarget, Transform, auto_match, check_value,
    create_table_sql, infer, new_column_names,
};
use saveslot_core::{
    Capabilities, Cell, ConnectionProfile, EngineKind, EnvTag, RelationRef, Secret, TableColumn,
    dialect_for,
};
use saveslot_transfer::import::ColumnMap;
use saveslot_transfer::read::encoding::CHOICES;
use saveslot_transfer::read::sniff::DELIMITERS;
use saveslot_transfer::read::{
    ImportFormat, ReadOptions, SourceRow, guess_text, preview, sheet_names,
};
use saveslot_transfer::{ErrorPolicy, RowError};

use crate::import::{ImportJob, ImportTasks, JobSource};
use crate::notify::{Notice, Severity, notify};

/// Rows shown in the previews.
pub const PREVIEW_ROWS: usize = 100;

/// Where the dialog was opened and on what connection.
#[derive(Clone)]
pub struct ImportRequest {
    pub profile: ConnectionProfile,
    pub password: Option<Secret>,
    pub engine: EngineKind,
    pub capabilities: Capabilities,
    pub production: bool,
    pub schema: String,
    /// The table it was opened on; `None` imports into a new table.
    pub table: Option<RelationRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Source,
    Target,
    Columns,
    Options,
}

impl Step {
    const ALL: [Step; 4] = [Step::Source, Step::Target, Step::Columns, Step::Options];
    fn label(self) -> &'static str {
        match self {
            Step::Source => "1. File",
            Step::Target => "2. Table",
            Step::Columns => "3. Columns",
            Step::Options => "4. Options",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyKind {
    Stop,
    Skip,
    Rejects,
}

/// One column of the load: a column of the existing table, or of the new one.
struct MapRow {
    /// Existing table: the column's name; new table: an input.
    name: Option<Entity<InputState>>,
    target_name: String,
    /// Existing table: the column's type; new table: an input (the inferred type at first).
    type_input: Option<Entity<InputState>>,
    type_name: String,
    type_oid: u32,
    /// Index of the file column, `None`: not loaded (the column gets its default).
    source: Option<usize>,
    transform: Transform,
    pattern: Entity<InputState>,
}

pub struct ImportDialog {
    req: ImportRequest,
    pub step: Step,
    path: Entity<InputState>,
    pub read: ReadOptions,
    /// Found in the file when `read.encoding` is `None`.
    detected: Option<&'static str>,
    sheets: Vec<String>,
    skip_rows: Entity<InputState>,
    null_text: Entity<InputState>,
    columns: Vec<String>,
    rows: Vec<SourceRow>,
    read_errors: Vec<RowError>,
    loading: bool,
    /// The file the preview was read from: a different path is guessed afresh.
    last_path: PathBuf,
    /// The file's columns or the target changed: the column rows are rebuilt on the next remap.
    table_changed: bool,
    /// Import into the table it was opened on (else a new table).
    pub existing: bool,
    table_columns: Vec<TableColumn>,
    new_schema: Entity<InputState>,
    new_name: Entity<InputState>,
    map: Vec<MapRow>,
    ddl: Entity<EditorState>,
    ddl_edited: bool,
    setting_ddl: bool,
    /// The first rows as they will be loaded: each cell's text and its problem.
    mapped: Vec<Vec<(Option<String>, Option<String>)>>,
    pub policy: PolicyKind,
    max_errors: Entity<InputState>,
    rejects_path: Entity<InputState>,
    commit_every: Entity<InputState>,
    pub truncate: bool,
    pub truncate_confirmed: bool,
    pub disable_triggers: bool,
    pub production_confirmed: bool,
    error: Option<String>,
    _subs: Vec<Subscription>,
    /// The column rows' inputs; replaced when the rows are rebuilt.
    map_subs: Vec<Subscription>,
}

impl ImportDialog {
    pub fn new(req: ImportRequest, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            |placeholder: &str, value: &str, window: &mut Window, cx: &mut Context<Self>| {
                let (p, v) = (placeholder.to_owned(), value.to_owned());
                cx.new(|cx| {
                    let mut s = InputState::new(window, cx).placeholder(p);
                    s.set_value(v, window, cx);
                    s
                })
            };
        let path = input("File to import", "", window, cx);
        let skip_rows = input("0", "0", window, cx);
        let null_text = input("empty", "", window, cx);
        let new_schema = input("Schema", &req.schema, window, cx);
        let new_name = input("New table name", "", window, cx);
        let max_errors = input("100", "100", window, cx);
        let rejects_path = input("Rejects file", "", window, cx);
        let commit_every = input("one transaction", "", window, cx);
        let ddl = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("sql")
                .line_number(true)
        });
        let mut subs = Vec::new();
        for i in [&path, &skip_rows, &null_text] {
            subs.push(
                cx.subscribe_in(i, window, |this, _, ev: &InputEvent, window, cx| {
                    if matches!(ev, InputEvent::Change) {
                        this.reload(window, cx);
                    }
                }),
            );
        }
        for i in [&new_name, &new_schema] {
            subs.push(
                cx.subscribe_in(i, window, |this, _, ev: &InputEvent, window, cx| {
                    if matches!(ev, InputEvent::Change) {
                        this.remap(window, cx);
                    }
                }),
            );
        }
        subs.push(
            cx.subscribe_in(&ddl, window, |this, _, ev: &InputEvent, _, _| {
                if matches!(ev, InputEvent::Change) && !this.setting_ddl {
                    this.ddl_edited = true;
                }
            }),
        );
        let existing = req.table.is_some();
        let mut d = Self {
            read: ReadOptions::new(ImportFormat::Csv),
            req,
            step: Step::Source,
            path,
            detected: None,
            sheets: Vec::new(),
            skip_rows,
            null_text,
            columns: Vec::new(),
            rows: Vec::new(),
            read_errors: Vec::new(),
            loading: false,
            last_path: PathBuf::new(),
            table_changed: false,
            existing,
            table_columns: Vec::new(),
            new_schema,
            new_name,
            map: Vec::new(),
            ddl,
            ddl_edited: false,
            setting_ddl: false,
            mapped: Vec::new(),
            policy: PolicyKind::Stop,
            max_errors,
            rejects_path,
            commit_every,
            truncate: false,
            truncate_confirmed: false,
            disable_triggers: false,
            production_confirmed: false,
            error: None,
            _subs: subs,
            map_subs: Vec::new(),
        };
        d.load_table_columns(cx);
        d
    }

    /// Read the existing table's columns (names, types) on the profile's own session.
    fn load_table_columns(&mut self, cx: &mut Context<Self>) {
        let Some(rel) = self.req.table.clone() else {
            return;
        };
        let (rt, profile, password) = (
            cx.global::<crate::state::AppState>().runtime.clone(),
            self.req.profile.clone(),
            self.req.password.clone(),
        );
        cx.spawn(async move |this, cx| {
            let cols = async {
                let s = crate::op_log::connect_in(
                    &rt,
                    &profile,
                    password,
                    &ActionTag::new(t!("action-read-columns")),
                )
                .await?;
                let cols = s.table_columns(&rel.schema, &rel.name).await;
                s.close();
                cols
            }
            .await;
            this.update(cx, |this, cx| match cols {
                Ok(c) => {
                    this.table_columns = c.into_iter().filter(|c| !c.hidden).collect();
                    this.table_changed = true;
                    cx.notify();
                }
                Err(e) => {
                    this.error = Some(format!("The table's columns could not be read: {e}"));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn file(&self, cx: &gpui_kit::App) -> PathBuf {
        PathBuf::from(self.path.read(cx).value().trim())
    }

    pub fn set_path(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let text = path.to_string_lossy().into_owned();
        self.path.update(cx, |s, cx| s.set_value(text, window, cx));
        self.reload(window, cx);
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut p))) = rx.await
                && let Some(p) = p.pop()
            {
                this.update_in(cx, |this, window, cx| this.set_path(&p, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    pub fn set_format(&mut self, f: ImportFormat, window: &mut Window, cx: &mut Context<Self>) {
        let csv = self.read.csv.clone();
        self.read = ReadOptions {
            csv,
            encoding: self.read.encoding,
            ..ReadOptions::new(f)
        };
        if f == ImportFormat::Tsv {
            self.read.csv.delimiter = '\t';
        }
        // The sheets are listed by the next read, off the UI thread.
        self.sheets.clear();
        self.reload(window, cx);
    }

    /// Read the first rows again with the current options. Everything that touches the file runs
    /// on a background thread: for a file not seen before, its format (from the name), encoding,
    /// delimiter, quote and header are guessed first, and a workbook's sheets are listed.
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.file(cx);
        self.read.csv.skip_rows = self.skip_rows.read(cx).value().trim().parse().unwrap_or(0);
        let null = self.null_text.read(cx).value().to_string();
        self.read.csv.null_text = (!null.is_empty()).then_some(null);
        if path.as_os_str().is_empty() || !path.is_file() {
            self.columns.clear();
            self.rows.clear();
            self.remap(window, cx);
            return;
        }
        let fresh = path != self.last_path;
        self.last_path = path.clone();
        let (opts, need_sheets) = (self.read.clone(), self.sheets.is_empty());
        self.loading = true;
        cx.spawn_in(window, async move |this, cx| {
            let r = cx
                .background_spawn(async move {
                    let mut opts = opts;
                    let mut detected = None;
                    let mut sheets = None;
                    if fresh && let Some(f) = ImportFormat::detect(&path) {
                        opts = ReadOptions {
                            csv: opts.csv,
                            ..ReadOptions::new(f)
                        };
                        if f == ImportFormat::Tsv {
                            opts.csv.delimiter = '\t';
                        }
                    }
                    if opts.format.is_text()
                        && let Ok(g) = guess_text(&path)
                    {
                        if fresh {
                            if opts.format == ImportFormat::Csv {
                                opts.csv.delimiter = g.csv.delimiter;
                            }
                            opts.csv.quote = g.csv.quote;
                            opts.csv.header = g.csv.header;
                        }
                        detected = Some(g.encoding.name());
                    }
                    if opts.format == ImportFormat::Excel && (fresh || need_sheets) {
                        let names = sheet_names(&path).unwrap_or_default();
                        if opts.sheet.as_ref().is_none_or(|s| !names.contains(s)) {
                            opts.sheet = names.first().cloned();
                        }
                        sheets = Some(names);
                    }
                    let r = preview(&path, &opts, PREVIEW_ROWS);
                    (opts, detected, sheets, r)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                let (opts, detected, sheets, r) = r;
                this.loading = false;
                this.read = opts;
                if detected.is_some() {
                    this.detected = detected;
                }
                if let Some(s) = sheets {
                    this.sheets = s;
                }
                match r {
                    Ok(saveslot_transfer::read::Preview {
                        columns: cols,
                        rows,
                        errors,
                    }) => {
                        this.error = None;
                        if cols != this.columns {
                            this.table_changed = true;
                        }
                        this.columns = cols;
                        this.rows = rows;
                        this.read_errors = errors;
                    }
                    Err(e) => {
                        this.columns.clear();
                        this.rows.clear();
                        this.read_errors.clear();
                        this.error = Some(format!("The file cannot be read: {e}"));
                    }
                }
                this.remap(window, cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Rebuild the column rows when the file's columns or the target changed.
    fn rebuild_map(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.map.clear();
        let pattern = |window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder("date pattern, e.g. %d.%m.%Y"))
        };
        let mut subs = Vec::new();
        if self.existing {
            let names: Vec<String> = self.table_columns.iter().map(|c| c.name.clone()).collect();
            let matched = auto_match(&self.columns, &names);
            for c in &self.table_columns {
                let i = self.map.len();
                let source = matched.iter().position(|m| *m == Some(i));
                let p = pattern(window, cx);
                subs.push(p.clone());
                self.map.push(MapRow {
                    name: None,
                    target_name: c.name.clone(),
                    type_input: None,
                    type_name: c.type_name.clone(),
                    type_oid: c.type_oid,
                    source,
                    transform: Transform::default(),
                    pattern: p,
                });
            }
        } else {
            let names = new_column_names(&self.columns);
            for (i, n) in names.into_iter().enumerate() {
                let kind = infer(
                    self.rows
                        .iter()
                        .map(|r| r.cells.get(i).and_then(Cell::as_str)),
                );
                let ty = kind.type_name(self.req.engine).to_owned();
                let name = {
                    let n = n.clone();
                    cx.new(|cx| {
                        let mut s = InputState::new(window, cx);
                        s.set_value(n, window, cx);
                        s
                    })
                };
                let type_input = {
                    let t = ty.clone();
                    cx.new(|cx| {
                        let mut s = InputState::new(window, cx);
                        s.set_value(t, window, cx);
                        s
                    })
                };
                let p = pattern(window, cx);
                subs.extend([name.clone(), type_input.clone(), p.clone()]);
                self.map.push(MapRow {
                    name: Some(name),
                    target_name: n,
                    type_input: Some(type_input),
                    type_name: ty,
                    type_oid: 0,
                    source: Some(i),
                    transform: Transform::default(),
                    pattern: p,
                });
            }
            self.ddl_edited = false;
        }
        self.map_subs = subs
            .into_iter()
            .map(|e| {
                cx.subscribe_in(&e, window, |this, _, ev: &InputEvent, window, cx| {
                    if matches!(ev, InputEvent::Change) {
                        this.remap(window, cx);
                    }
                })
            })
            .collect();
    }

    /// Read the column inputs, then recompute the mapped preview and the `CREATE TABLE`.
    fn remap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.table_changed) {
            self.rebuild_map(window, cx);
        }
        for m in &mut self.map {
            if let Some(n) = &m.name {
                m.target_name = n.read(cx).value().trim().to_owned();
            }
            if let Some(t) = &m.type_input {
                m.type_name = t.read(cx).value().trim().to_owned();
            }
            let p = m.pattern.read(cx).value().trim().to_owned();
            m.transform.date_pattern = (!p.is_empty()).then_some(p);
        }
        let engine = self.req.engine;
        self.mapped = self
            .rows
            .iter()
            .map(|r| {
                self.map
                    .iter()
                    .filter(|m| m.source.is_some())
                    .map(|m| {
                        let cell = m
                            .source
                            .and_then(|s| r.cells.get(s).cloned())
                            .unwrap_or(Cell::Null);
                        match m.transform.apply(cell) {
                            Ok(c) => {
                                let text = c.as_str().map(str::to_owned);
                                let problem = text
                                    .as_deref()
                                    .and_then(|t| check_value(engine, m.type_oid, &m.type_name, t));
                                (text, problem)
                            }
                            Err(e) => (None, Some(e)),
                        }
                    })
                    .collect()
            })
            .collect();
        if !self.existing && !self.ddl_edited {
            let text = self
                .target(cx)
                .ok()
                .and_then(|t| create_table_sql(dialect_for(self.req.engine), &t).ok())
                .unwrap_or_default();
            self.setting_ddl = true;
            self.ddl.update(cx, |e, cx| e.set_value(text, window, cx));
            self.setting_ddl = false;
        }
        cx.notify();
    }

    /// The table and the columns that receive values.
    fn target(&self, cx: &gpui_kit::App) -> Result<LoadTarget, String> {
        let columns: Vec<LoadColumn> = self
            .map
            .iter()
            .filter(|m| m.source.is_some())
            .map(|m| LoadColumn {
                name: m.target_name.clone(),
                type_name: m.type_name.clone(),
            })
            .collect();
        if columns.is_empty() {
            return Err("Choose at least one column to load.".into());
        }
        let (schema, table) = match (&self.req.table, self.existing) {
            (Some(t), true) => (t.schema.clone(), t.name.clone()),
            _ => (
                self.new_schema.read(cx).value().trim().to_owned(),
                self.new_name.read(cx).value().trim().to_owned(),
            ),
        };
        if table.is_empty() {
            return Err("Name the new table.".into());
        }
        if let Some(c) = columns.iter().find(|c| c.name.is_empty()) {
            return Err(format!("A column of type {} has no name.", c.type_name));
        }
        Ok(LoadTarget {
            schema: (!schema.is_empty()).then_some(schema),
            table,
            columns,
        })
    }

    fn policy(&self, cx: &gpui_kit::App) -> Result<ErrorPolicy, String> {
        Ok(match self.policy {
            PolicyKind::Stop => ErrorPolicy::Stop,
            PolicyKind::Skip => ErrorPolicy::SkipAndLog {
                max_errors: self
                    .max_errors
                    .read(cx)
                    .value()
                    .trim()
                    .parse()
                    .map_err(|_| "The most rows to skip must be a number.".to_owned())?,
            },
            PolicyKind::Rejects => {
                let p = self.rejects_path.read(cx).value().trim().to_owned();
                if p.is_empty() {
                    return Err("Choose where to write the rejected rows.".into());
                }
                ErrorPolicy::WriteRejects { path: p.into() }
            }
        })
    }

    /// The job as set up, or what is missing.
    pub fn job(&self, cx: &gpui_kit::App) -> Result<ImportJob, String> {
        let path = self.file(cx);
        if !path.is_file() {
            return Err("Choose a file to import.".into());
        }
        if self.columns.is_empty() {
            return Err("The file has no columns SaveSlot can read.".into());
        }
        if self.req.production && !self.production_confirmed {
            return Err("This is a production connection: confirm the import first.".into());
        }
        let target = self.target(cx)?;
        let truncate = self.existing && self.truncate;
        if truncate && !self.truncate_confirmed {
            return Err("Confirm that every row of the table is deleted first.".into());
        }
        let commit = self.commit_every.read(cx).value().trim().to_owned();
        let commit_every = if commit.is_empty() {
            None
        } else {
            Some(
                commit
                    .parse::<u64>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or("Commit every … rows must be a number above 0.")?,
            )
        };
        let disable_triggers = self.existing
            && self.disable_triggers
            && self
                .req
                .capabilities
                .contains(Capabilities::DISABLE_TRIGGERS);
        if disable_triggers && commit_every.is_some() {
            return Err(
                "Triggers can only be turned off when everything loads in one transaction.".into(),
            );
        }
        let setup_sql = if self.existing {
            vec![]
        } else {
            vec![self.ddl.read(cx).value().to_string()]
        };
        let columns = self
            .map
            .iter()
            .filter_map(|m| {
                m.source.map(|source| ColumnMap {
                    source,
                    transform: m.transform.clone(),
                })
            })
            .collect();
        let title = match &target.schema {
            Some(s) => format!("{s}.{}", target.table),
            None => target.table.clone(),
        };
        Ok(ImportJob {
            title,
            database: self.req.profile.database.clone(),
            source: JobSource::File {
                path,
                read: self.read.clone(),
                spec: LoadSpec {
                    target,
                    creates: (!self.existing).then_some(Creates::NewTable),
                    setup_sql,
                    finish_sql: vec![],
                    truncate,
                    disable_triggers,
                    commit_every,
                },
                columns,
            },
            policy: self.policy(cx)?,
        })
    }

    pub fn start(&mut self, cx: &mut Context<Self>) -> Result<u64, String> {
        let job = self.job(cx)?;
        let (profile, password) = (self.req.profile.clone(), self.req.password.clone());
        let tasks = ImportTasks::global(cx);
        Ok(tasks.update(cx, |t, cx| t.start(job, profile, password, cx)))
    }

    fn go(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        self.step = step;
        self.remap(window, cx);
    }
}

#[track_caller]
fn row(label: &'static str) -> gpui_kit::Div {
    h_flex()
        .gap_2()
        .items_start()
        .child(div().w(px(120.)).child(crate::ui::named_label(label)))
}

fn choice(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    cx: &mut Context<ImportDialog>,
    set: impl Fn(&mut ImportDialog, &mut Window, &mut Context<ImportDialog>) + 'static,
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
    cx: &mut Context<ImportDialog>,
    set: impl Fn(&mut ImportDialog, bool, &mut Window, &mut Context<ImportDialog>) + 'static,
) -> Checkbox {
    Checkbox::new(id)
        .label(label.into())
        .checked(on)
        .on_click(cx.listener(move |this, v: &bool, window, cx| {
            set(this, *v, window, cx);
            cx.notify();
        }))
}

/// A small table: a header row and rows of cells, each cell optionally marked as a problem.
fn grid(
    id: &'static str,
    header: Vec<String>,
    rows: Vec<Vec<(Option<String>, Option<String>)>>,
    cx: &Context<ImportDialog>,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let theme = cx.theme();
    let (border, muted, danger) = (theme.border, theme.muted_foreground, theme.danger);
    let cell = |text: String, color| {
        div()
            .w(px(130.))
            .flex_shrink_0()
            .px_1()
            .overflow_hidden()
            .text_color(color)
            .child(text.replace(['\n', '\r'], " "))
    };
    v_flex()
        .id(id)
        .max_h(px(220.))
        .overflow_scroll()
        .border_1()
        .border_color(border)
        .text_size(px(12.))
        .child(
            h_flex()
                .border_b_1()
                .border_color(border)
                .children(header.into_iter().map(|h| cell(h, muted))),
        )
        .children(rows.into_iter().map(|r| {
            h_flex().children(r.into_iter().map(|(v, problem)| match (v, problem) {
                (_, Some(p)) => cell(p, danger),
                (Some(v), None) => cell(v, theme.foreground),
                (None, None) => cell("NULL".into(), muted),
            }))
        }))
}

impl ImportDialog {
    fn render_source(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let f = self.read.format;
        let mut body = v_flex().gap_2().child(
            row("File").child(
                h_flex()
                    .gap_2()
                    .flex_1()
                    .child(div().flex_1().child(Input::new(&self.path)))
                    .child(
                        Button::new("import-browse")
                            .small()
                            .label("Browse…")
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    ),
            ),
        );
        body = body.child(row("Format").child(h_flex().gap_1().flex_wrap().children(
            ImportFormat::ALL.iter().enumerate().map(|(i, &x)| {
                choice(("ifmt", i), x.label(), x == f, cx, move |d, w, cx| {
                    d.set_format(x, w, cx)
                })
            }),
        )));
        if f.is_text() {
            let detected = self.detected.unwrap_or("not checked yet");
            let auto = format!("Detect ({detected})");
            let enc = self.read.encoding.map(|e| e.name());
            body = body.child(
                row("Encoding").child(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .child(choice("enc-auto", auto, enc.is_none(), cx, |d, w, cx| {
                            d.read.encoding = None;
                            d.reload(w, cx)
                        }))
                        .children(CHOICES.iter().enumerate().map(|(i, label)| {
                            let e = saveslot_transfer::read::encoding::by_label(label);
                            let on = enc.is_some() && e.map(|e| e.name()) == enc;
                            choice(("enc", i), *label, on, cx, move |d, w, cx| {
                                d.read.encoding = e;
                                d.reload(w, cx)
                            })
                        })),
                ),
            );
        }
        if matches!(f, ImportFormat::Csv | ImportFormat::Tsv) {
            let csv = &self.read.csv;
            let mut opts = h_flex().gap_1().flex_wrap();
            if f == ImportFormat::Csv {
                opts = opts.children(DELIMITERS.iter().enumerate().map(|(i, &c)| {
                    let label = if c == '\t' {
                        "Tab".to_owned()
                    } else {
                        c.to_string()
                    };
                    choice(
                        ("delim", i),
                        label,
                        csv.delimiter == c,
                        cx,
                        move |d, w, cx| {
                            d.read.csv.delimiter = c;
                            d.reload(w, cx)
                        },
                    )
                }));
            }
            body = body
                .child(row("Delimiter").child(opts))
                .child(
                    row("Quote").child(
                        h_flex().gap_1().children(
                            [('"', "\" double"), ('\'', "' single")]
                                .into_iter()
                                .enumerate()
                                .map(|(i, (q, label))| {
                                    choice(
                                        ("quote", i),
                                        label,
                                        csv.quote == q,
                                        cx,
                                        move |d, w, cx| {
                                            d.read.csv.quote = q;
                                            d.reload(w, cx)
                                        },
                                    )
                                }),
                        ),
                    ),
                )
                .child(
                    row("Rows").child(
                        h_flex()
                            .gap_2()
                            .child(flag(
                                "header",
                                "First row holds the column names",
                                csv.header,
                                cx,
                                |d, v, w, cx| {
                                    d.read.csv.header = v;
                                    d.reload(w, cx)
                                },
                            ))
                            .child(Label::new("Skip"))
                            .child(div().w(px(60.)).child(Input::new(&self.skip_rows)))
                            .child(Label::new("rows first; NULL is"))
                            .child(div().w(px(90.)).child(Input::new(&self.null_text))),
                    ),
                );
        }
        if f == ImportFormat::Excel {
            let sheet = self.read.sheet.clone();
            body = body
                .child(row("Sheet").child(h_flex().gap_1().flex_wrap().children(
                    self.sheets.iter().enumerate().map(|(i, s)| {
                        let name = s.clone();
                        choice(
                            ("sheet", i),
                            s.clone(),
                            sheet.as_ref() == Some(s),
                            cx,
                            move |d, w, cx| {
                                d.read.sheet = Some(name.clone());
                                d.reload(w, cx)
                            },
                        )
                    }),
                )))
                .child(flag(
                    "xheader",
                    "First row holds the column names",
                    self.read.excel_header,
                    cx,
                    |d, v, w, cx| {
                        d.read.excel_header = v;
                        d.reload(w, cx)
                    },
                ));
        }
        if !self.columns.is_empty() {
            let rows = self
                .rows
                .iter()
                .take(10)
                .map(|r| {
                    r.cells
                        .iter()
                        .map(|c| (c.as_str().map(str::to_owned), None))
                        .collect()
                })
                .collect();
            body = body.child(Label::new(format!(
                "The first rows as read ({} columns):",
                self.columns.len()
            )));
            body = body.child(grid("src-grid", self.columns.clone(), rows, cx));
        }
        if !self.read_errors.is_empty() {
            let danger = cx.theme().danger;
            body = body.children(self.read_errors.iter().take(5).enumerate().map(|(n, e)| {
                Label::new(e.to_string())
                    .id(("read-error", n))
                    .text_color(danger)
                    .text_size(px(12.))
            }));
        }
        body
    }

    fn render_target(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let mut body = v_flex().gap_2();
        if let Some(t) = &self.req.table {
            let label = format!("{}.{}", t.schema, t.name);
            body = body.child(
                row("Load into").child(
                    h_flex()
                        .gap_1()
                        .child(choice(
                            "tgt-existing",
                            label,
                            self.existing,
                            cx,
                            |d, w, cx| {
                                d.existing = true;
                                d.table_changed = true;
                                d.remap(w, cx)
                            },
                        ))
                        .child(choice(
                            "tgt-new",
                            "A new table",
                            !self.existing,
                            cx,
                            |d, w, cx| {
                                d.existing = false;
                                d.table_changed = true;
                                d.remap(w, cx)
                            },
                        )),
                ),
            );
        }
        if !self.existing {
            body = body
                .child(row("Schema").child(div().w(px(240.)).child(Input::new(&self.new_schema))))
                .child(row("Table name").child(div().w(px(240.)).child(Input::new(&self.new_name))))
                .child(
                    Label::new(
                        "Column names and types are chosen in the next step; the table is created \
                         in the same transaction as the load.",
                    )
                    .text_color(cx.theme().muted_foreground),
                );
        } else {
            body = body.child(Label::new(format!(
                "{} columns; values are cast to each column's type by the server.",
                self.table_columns.len()
            )));
        }
        body
    }

    fn render_columns(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let muted = cx.theme().muted_foreground;
        let mut body = v_flex().gap_2();
        let mut list = v_flex()
            .id("map-list")
            .max_h(px(260.))
            .overflow_y_scroll()
            .gap_1();
        for (i, m) in self.map.iter().enumerate() {
            let mut r = h_flex().gap_2();
            if self.existing {
                r = r.child(
                    div()
                        .w(px(200.))
                        .child(format!("{} ({})", m.target_name, m.type_name)),
                );
                // The file column feeding it: buttons over the file's columns, or not loaded.
                let current = m.source;
                let mut pick = h_flex().gap_1().flex_wrap().max_w(px(380.)).child(choice(
                    ("skip", i),
                    "not loaded",
                    current.is_none(),
                    cx,
                    move |d, w, cx| {
                        if let Some(m) = d.map.get_mut(i) {
                            m.source = None;
                        }
                        d.remap(w, cx)
                    },
                ));
                for (j, c) in self.columns.iter().enumerate() {
                    pick = pick.child(choice(
                        ("src", i * 10_000 + j),
                        c.clone(),
                        current == Some(j),
                        cx,
                        move |d, w, cx| {
                            if let Some(m) = d.map.get_mut(i) {
                                m.source = Some(j);
                            }
                            d.remap(w, cx)
                        },
                    ));
                }
                r = r.child(pick);
            } else {
                let source = m
                    .source
                    .and_then(|s| self.columns.get(s))
                    .cloned()
                    .unwrap_or_default();
                r = r
                    .child(flag(
                        ("inc", i),
                        source,
                        m.source.is_some(),
                        cx,
                        move |d, v, w, cx| {
                            if let Some(m) = d.map.get_mut(i) {
                                m.source = v.then_some(i);
                            }
                            d.remap(w, cx)
                        },
                    ))
                    .when_some(m.name.as_ref(), |r, n| {
                        r.child(div().w(px(150.)).child(Input::new(n)))
                    })
                    .when_some(m.type_input.as_ref(), |r, t| {
                        r.child(div().w(px(150.)).child(Input::new(t)))
                    });
            }
            let t = &m.transform;
            r = r
                .child(flag(("trim", i), "trim", t.trim, cx, move |d, v, w, cx| {
                    if let Some(m) = d.map.get_mut(i) {
                        m.transform.trim = v;
                    }
                    d.remap(w, cx)
                }))
                .child(flag(
                    ("enull", i),
                    "empty → NULL",
                    t.empty_as_null,
                    cx,
                    move |d, v, w, cx| {
                        if let Some(m) = d.map.get_mut(i) {
                            m.transform.empty_as_null = v;
                        }
                        d.remap(w, cx)
                    },
                ))
                .child(flag(
                    ("words", i),
                    "yes/no",
                    t.bool_words,
                    cx,
                    move |d, v, w, cx| {
                        if let Some(m) = d.map.get_mut(i) {
                            m.transform.bool_words = v;
                        }
                        d.remap(w, cx)
                    },
                ))
                .child(div().w(px(170.)).child(Input::new(&m.pattern)));
            list = list.child(r);
        }
        body = body.child(list);
        if !self.existing {
            body = body
                .child(Label::new("CREATE TABLE (you can edit it):").text_color(muted))
                .child(
                    div()
                        .h(px(120.))
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(Editor::new(&self.ddl)),
                );
        }
        let header = self
            .map
            .iter()
            .filter(|m| m.source.is_some())
            .map(|m| m.target_name.clone())
            .collect();
        let problems = self
            .mapped
            .iter()
            .flatten()
            .filter(|(_, p)| p.is_some())
            .count();
        body = body.child(Label::new(format!(
            "The first {} rows as they will be loaded{}:",
            self.mapped.len(),
            if problems > 0 {
                format!(" ({problems} values look wrong, shown in red)")
            } else {
                String::new()
            }
        )));
        body.child(grid("map-grid", header, self.mapped.clone(), cx))
    }

    fn render_options(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let (muted, warning) = (cx.theme().muted_foreground, cx.theme().warning);
        let p = self.policy;
        let mut body = v_flex()
            .gap_2()
            .child(
                row("Bad rows").child(
                    v_flex()
                        .gap_1()
                        .child(choice(
                            "pol-stop",
                            "Stop and load nothing (default)",
                            p == PolicyKind::Stop,
                            cx,
                            |d, _, _| d.policy = PolicyKind::Stop,
                        ))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(choice(
                                    "pol-skip",
                                    "Skip them, stop after",
                                    p == PolicyKind::Skip,
                                    cx,
                                    |d, _, _| d.policy = PolicyKind::Skip,
                                ))
                                .child(div().w(px(80.)).child(Input::new(&self.max_errors))),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .child(choice(
                                    "pol-rej",
                                    "Skip them and write them to",
                                    p == PolicyKind::Rejects,
                                    cx,
                                    |d, _, _| d.policy = PolicyKind::Rejects,
                                ))
                                .child(div().w(px(300.)).child(Input::new(&self.rejects_path))),
                        ),
                ),
            )
            .child(
                row("Transactions").child(
                    h_flex()
                        .gap_2()
                        .child(Label::new("Commit every"))
                        .child(div().w(px(120.)).child(Input::new(&self.commit_every)))
                        .child(
                            Label::new("rows (empty: everything in one transaction)")
                                .text_color(muted),
                        ),
                ),
            );
        if let Some(note) = load_note(self.req.capabilities) {
            body = body.child(row("Loading").child(Label::new(note).text_color(muted)));
        }
        if self.existing {
            body = body.child(flag(
                "truncate",
                "Delete every row of the table first",
                self.truncate,
                cx,
                |d, v, _, _| d.truncate = v,
            ));
            if self.truncate {
                body = body.child(flag(
                    "truncate-ok",
                    "I understand the table's rows are deleted (in the same transaction)",
                    self.truncate_confirmed,
                    cx,
                    |d, v, _, _| d.truncate_confirmed = v,
                ));
            }
            if self
                .req
                .capabilities
                .contains(Capabilities::DISABLE_TRIGGERS)
            {
                body = body.child(flag(
                    "triggers",
                    "Turn the table's triggers off during the load",
                    self.disable_triggers,
                    cx,
                    |d, v, _, _| d.disable_triggers = v,
                ));
                if self.disable_triggers {
                    body = body.child(
                        Label::new("Triggers will not run for the imported rows (audit logs, derived columns). Needs the table's owner; only with one transaction.")
                            .text_color(warning),
                    );
                }
            }
        }
        if self.req.production {
            body = body.child(flag(
                "prod-ok",
                "This is a production connection: I want to write these rows to it",
                self.production_confirmed,
                cx,
                |d, v, _, _| d.production_confirmed = v,
            ));
        }
        body
    }
}

/// Why an import into a server that has `LOAD DATA` (the family whose DDL commits by itself) will
/// use the slower path.
fn load_note(caps: Capabilities) -> Option<&'static str> {
    (caps.contains(Capabilities::IMPLICIT_COMMIT_DDL) && !caps.contains(Capabilities::LOCAL_INFILE))
        .then_some(
            "Fast load (LOAD DATA) is off on this server (local_infile); rows are sent in batches.",
        )
}

impl Render for ImportDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        let step = self.step;
        let steps = h_flex().gap_1().children(Step::ALL.iter().map(|&s| {
            choice(s.label(), s.label(), s == step, cx, move |d, w, cx| {
                d.go(s, w, cx)
            })
        }));
        let content = match step {
            Step::Source => self.render_source(cx),
            Step::Target => self.render_target(cx),
            Step::Columns => self.render_columns(cx),
            Step::Options => self.render_options(cx),
        };
        let at = Step::ALL.iter().position(|s| *s == step).unwrap_or(0);
        let mut buttons = h_flex()
            .gap_2()
            .child(div().flex_1().when(self.loading, |d| {
                d.child(Label::new("Reading the file…").text_color(muted))
            }))
            .child(
                Button::new("import-cancel")
                    .small()
                    .label("Cancel")
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            );
        if at > 0 {
            let prev = Step::ALL[at - 1];
            buttons = buttons.child(
                Button::new("import-back")
                    .small()
                    .label("Back")
                    .on_click(cx.listener(move |this, _, w, cx| this.go(prev, w, cx))),
            );
        }
        if let Some(&next) = Step::ALL.get(at + 1) {
            buttons = buttons.child(
                Button::new("import-next")
                    .small()
                    .primary()
                    .label("Next")
                    .on_click(cx.listener(move |this, _, w, cx| this.go(next, w, cx))),
            );
        } else {
            buttons = buttons.child(
                Button::new("import-go")
                    .small()
                    .primary()
                    .label("Import")
                    .on_click(cx.listener(|this, _, window, cx| match this.start(cx) {
                        Ok(_) => {
                            window.close_dialog(cx);
                            notify(
                                window,
                                cx,
                                Notice::new(
                                    Severity::Info,
                                    "Import started",
                                    "Progress is shown in the status bar.",
                                ),
                            );
                        }
                        Err(e) => {
                            this.error = Some(e);
                            cx.notify();
                        }
                    })),
            );
        }
        let mut body = v_flex().gap_3().w_full().child(steps).child(content);
        if let Some(e) = &self.error {
            body = body.child(Label::new(e.clone()).text_color(danger));
        }
        body.child(buttons)
    }
}

/// The request for importing into `table` (or a new table in `schema` when `None`), on database
/// `db` of the connected profile.
pub fn request_for(
    conns: &Entity<crate::profile_connections::ProfileConnections>,
    db: &str,
    schema: &str,
    table: Option<RelationRef>,
    cx: &gpui_kit::App,
) -> ImportRequest {
    let c = conns.read(cx);
    let (profile, password) = c.connection_params(db);
    let info = c.session.info();
    ImportRequest {
        production: profile.color == EnvTag::Prod,
        profile,
        password,
        engine: info.engine,
        capabilities: info.capabilities,
        schema: if schema.is_empty() {
            dialect_for(info.engine).default_schema().to_owned()
        } else {
            schema.to_owned()
        },
        table,
    }
}

/// Open the wizard; a read-only connection is refused with a notice.
pub fn open_import_dialog(
    req: ImportRequest,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Option<Entity<ImportDialog>> {
    if req.profile.read_only {
        notify(
            window,
            cx,
            Notice::new(
                Severity::Info,
                "Cannot import",
                "This connection is read-only. Turn read-only off in its settings to load data.",
            ),
        );
        return None;
    }
    let dialog = cx.new(|cx| ImportDialog::new(req, window, cx));
    let d2 = dialog.clone();
    window.open_dialog(cx, move |d, _, _| {
        d.title("Import data").width(px(900.)).child(d2.clone())
    });
    Some(dialog)
}

#[cfg(test)]
impl ImportDialog {
    pub fn set_new_table_for_test(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let n = name.to_owned();
        self.existing = false;
        self.table_changed = true;
        self.new_name.update(cx, |s, cx| s.set_value(n, window, cx));
        self.remap(window, cx);
    }

    pub fn loaded_for_test(&self) -> bool {
        !self.loading && !self.columns.is_empty()
    }

    pub fn table_columns_for_test(&self) -> usize {
        self.table_columns.len()
    }

    pub fn ddl_for_test(&self, cx: &gpui_kit::App) -> String {
        self.ddl.read(cx).value().to_string()
    }

    pub fn mapped_for_test(&self) -> &[Vec<(Option<String>, Option<String>)>] {
        &self.mapped
    }

    pub fn set_transform_for_test(
        &mut self,
        column: usize,
        t: Transform,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(p) = t.date_pattern.clone()
            && let Some(m) = self.map.get(column)
        {
            m.pattern.update(cx, |s, cx| s.set_value(p, window, cx));
        }
        if let Some(m) = self.map.get_mut(column) {
            m.transform = t;
        }
        self.remap(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slower_load_is_said_only_where_the_server_could_offer_the_fast_one() {
        let family = Capabilities::IMPLICIT_COMMIT_DDL;
        assert!(load_note(family).is_some_and(|n| n.contains("local_infile")));
        assert_eq!(load_note(family | Capabilities::LOCAL_INFILE), None);
        assert_eq!(load_note(Capabilities::COPY_FROM_STDIN), None);
    }
}
