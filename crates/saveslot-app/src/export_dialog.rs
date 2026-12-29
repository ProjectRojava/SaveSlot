//! The "Export…" dialog: what is exported (a table, a query, a result, or several tables of a
//! schema), the format and its options, compression, and the destination (a file, a folder with
//! one file per table, or the clipboard for small text results).

use std::path::{Path, PathBuf};

use gpui_kit::component::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Window,
    div, px,
};
use saveslot_core::{ConnectionProfile, EngineKind, RelationRef, Secret, export_statement_problem};
use saveslot_transfer::template::Template;
use saveslot_transfer::{Compression, ExportFormat, ExportOptions, NullRepr, SQL_TARGETS, SqlKind};

use crate::export::{ExportJob, ExportTarget, ExportTasks, suggested_file_name, target_table};
use crate::notify::{Notice, Severity, notify};

/// One thing to export: a statement, and the table it reads when it is one.
#[derive(Clone)]
pub struct ExportSource {
    /// Short name, also the file name in a folder export ("public.orders").
    pub title: String,
    pub sql: String,
    /// Text values bound to `$1`, `$2`, … in `sql` (a table's filter-by-value conditions).
    pub params: Vec<String>,
    pub relation: Option<RelationRef>,
}

/// What is being exported and where the data comes from.
#[derive(Clone)]
pub struct ExportRequest {
    pub title: String,
    pub scope: String,
    /// One source, or several tables (each to its own file in a folder).
    pub sources: Vec<ExportSource>,
    pub profile: ConnectionProfile,
    pub password: Option<Secret>,
    /// The engine the rows come from (how typed formats read them, the default SQL dialect).
    pub engine: EngineKind,
    /// The engine offers contention-free snapshot reads (CockroachDB follower reads).
    pub snapshot_reads: bool,
}

impl ExportRequest {
    fn single(&self) -> bool {
        self.sources.len() == 1
    }

    /// Bind `params` to the single source's `$1`, `$2`, ….
    pub fn with_params(mut self, params: Vec<String>) -> Self {
        if let [s] = self.sources.as_mut_slice() {
            s.params = params;
        }
        self
    }

    /// Mark the single source as reading `rel` (SQL formats then know its name and key).
    pub fn with_relation(mut self, rel: RelationRef) -> Self {
        if let [s] = self.sources.as_mut_slice() {
            s.relation = Some(rel);
        }
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    File,
    /// One file per source, named after it.
    Folder,
    Clipboard,
}

pub struct ExportDialog {
    req: ExportRequest,
    pub options: ExportOptions,
    pub compression: Compression,
    pub destination: Destination,
    /// Which sources are exported (all of them at first).
    pub chosen: Vec<bool>,
    pub reveal: bool,
    snapshot: bool,
    /// The user extractors that compile, read when the dialog opens.
    templates: Vec<Template>,
    path: Entity<InputState>,
    null_text: Entity<InputState>,
    xml_root: Entity<InputState>,
    xml_row: Entity<InputState>,
    sql_table: Entity<InputState>,
    sql_key: Entity<InputState>,
    sql_batch: Entity<InputState>,
    error: Option<String>,
}

const DELIMITERS: [(char, &str); 4] = [
    (',', "Comma"),
    (';', "Semicolon"),
    ('\t', "Tab"),
    ('|', "Pipe"),
];

/// `orders.csv.gz`: the format's (or template's) extension and the compression's suffix.
fn full_extension(o: &ExportOptions, c: Compression) -> String {
    let c = if o.format.is_text() {
        c
    } else {
        Compression::None
    };
    format!("{}{}", o.extension(), c.suffix())
}

/// Comma-separated names, trimmed, empty ones dropped.
fn names(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

impl ExportDialog {
    pub fn new(
        req: ExportRequest,
        mut options: ExportOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        options.source = req.engine;
        options.sql.target = req.engine;
        let dir = saveslot_store::default_export_dir();
        let destination = if req.single() {
            Destination::File
        } else {
            Destination::Folder
        };
        let initial = match destination {
            Destination::File => dir.join(suggested_file_name(
                &req.title,
                &full_extension(&options, Compression::None),
            )),
            _ => dir,
        };
        let initial = initial.to_string_lossy().into_owned();
        let input = |window: &mut Window, cx: &mut Context<Self>, value: String, hint: &str| {
            let hint = hint.to_owned();
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .default_value(value)
            })
        };
        let path = input(window, cx, initial, "");
        let null_text = input(window, cx, String::new(), "custom NULL text");
        let xml_root = input(window, cx, options.xml.root.clone(), "root element");
        let xml_row = input(window, cx, options.xml.row.clone(), "row element");
        let table = match req.sources.as_slice() {
            [
                ExportSource {
                    relation: Some(r), ..
                },
            ] => target_table(r, req.engine).join("."),
            _ => String::new(),
        };
        let sql_table = input(window, cx, table, "schema.table to write to");
        let key_hint = if req.sources.iter().all(|s| s.relation.is_some()) {
            "the table's primary key"
        } else {
            "key columns, comma-separated"
        };
        let sql_key = input(window, cx, String::new(), key_hint);
        let sql_batch = input(
            window,
            cx,
            options.sql.rows_per_statement.to_string(),
            "rows",
        );
        let chosen = vec![true; req.sources.len()];
        Self {
            req,
            options,
            compression: Compression::None,
            destination,
            chosen,
            reveal: false,
            snapshot: false,
            templates: crate::extractors::Extractors::usable(cx),
            path,
            null_text,
            xml_root,
            xml_row,
            sql_table,
            sql_key,
            sql_batch,
            error: None,
        }
    }

    /// Keep the file extension in step with the format and compression (only when it still has
    /// ours, so a name the user typed is left alone).
    fn retarget(&mut self, old: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.destination != Destination::File {
            return;
        }
        let new = full_extension(&self.options, self.compression);
        let text = self.path.read(cx).value().to_string();
        if let Some(stem) = text.strip_suffix(&format!(".{old}"))
            && old != new
        {
            let value = format!("{stem}.{new}");
            self.path.update(cx, |s, cx| s.set_value(value, window, cx));
        }
    }

    pub fn set_format(&mut self, f: ExportFormat, window: &mut Window, cx: &mut Context<Self>) {
        let old = full_extension(&self.options, self.compression);
        self.options.format = f;
        if f != ExportFormat::Template {
            self.options.template = None;
        }
        if !f.is_text() && self.destination == Destination::Clipboard {
            self.set_destination(Destination::File, window, cx);
        }
        self.retarget(old, window, cx);
        cx.notify();
    }

    /// Export with user extractor `t`.
    pub fn set_template(&mut self, t: Template, window: &mut Window, cx: &mut Context<Self>) {
        let old = full_extension(&self.options, self.compression);
        self.options.format = ExportFormat::Template;
        self.options.template = Some(t);
        self.retarget(old, window, cx);
        cx.notify();
    }

    pub fn set_compression(&mut self, c: Compression, window: &mut Window, cx: &mut Context<Self>) {
        let old = full_extension(&self.options, self.compression);
        self.compression = c;
        self.retarget(old, window, cx);
        cx.notify();
    }

    pub fn set_destination(&mut self, d: Destination, window: &mut Window, cx: &mut Context<Self>) {
        if d == self.destination {
            return;
        }
        let text = self.path.read(cx).value().to_string();
        let p = PathBuf::from(&text);
        let value = match (self.destination, d) {
            (Destination::File, _) => p.parent().map(Path::to_path_buf),
            (_, Destination::File) => Some(p.join(suggested_file_name(
                &self.req.title,
                &full_extension(&self.options, self.compression),
            ))),
            _ => None,
        };
        self.destination = d;
        if let Some(v) = value {
            let v = v.to_string_lossy().into_owned();
            self.path.update(cx, |s, cx| s.set_value(v, window, cx));
        }
        cx.notify();
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = PathBuf::from(self.path.read(cx).value().to_string());
        let folder = self.destination == Destination::Folder;
        let dir = if folder && current.is_dir() {
            current.clone()
        } else {
            current
                .parent()
                .filter(|p| p.is_dir())
                .map_or_else(saveslot_store::default_export_dir, PathBuf::from)
        };
        let set = |p: PathBuf, this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let text = p.to_string_lossy().into_owned();
            this.path.update(cx, |s, cx| s.set_value(text, window, cx));
        };
        if folder {
            let rx = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: None,
            });
            cx.spawn_in(window, async move |this, cx| {
                if let Ok(Ok(Some(mut p))) = rx.await
                    && let Some(p) = p.pop()
                {
                    this.update_in(cx, |this, window, cx| set(p, this, window, cx))
                        .ok();
                }
            })
            .detach();
            return;
        }
        let name = current
            .file_name()
            .map(|n| n.to_string_lossy().into_owned());
        let rx = cx.prompt_for_new_path(&dir, name.as_deref());
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(p))) = rx.await {
                this.update_in(cx, |this, window, cx| set(p, this, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// The options as set in the dialog, with the text inputs read in.
    fn read_options(&self, cx: &Context<Self>) -> Result<ExportOptions, String> {
        let mut o = self.options.clone();
        let text = |i: &Entity<InputState>| i.read(cx).value().trim().to_owned();
        let custom = self.null_text.read(cx).value().to_string();
        o.csv.null_text = (!custom.is_empty()).then_some(custom);
        if o.format == ExportFormat::Xml {
            o.xml.root = text(&self.xml_root);
            o.xml.row = text(&self.xml_row);
            if o.xml.root.is_empty() || o.xml.row.is_empty() {
                return Err("Name the root and row elements.".into());
            }
        }
        if let Some(kind) = o.format.sql_kind() {
            let batch = text(&self.sql_batch);
            o.sql.rows_per_statement = match batch.parse::<usize>() {
                Ok(n) if n > 0 => n,
                _ => return Err("Rows per statement must be a whole number above 0.".into()),
            };
            o.sql.key = names(&text(&self.sql_key));
            if self.req.single() {
                // Unquoted parts: "public.orders"; the writer quotes each.
                o.sql.table = text(&self.sql_table)
                    .split('.')
                    .map(|p| p.trim().to_owned())
                    .filter(|p| !p.is_empty())
                    .collect();
                if o.sql.table.is_empty() {
                    return Err("Name the table the SQL should write to.".into());
                }
            }
            let has_table = self.req.sources.iter().all(|s| s.relation.is_some());
            if kind != SqlKind::Insert && o.sql.key.is_empty() && !has_table {
                return Err(
                    "UPDATE and upsert need key columns: name them (comma-separated).".into(),
                );
            }
        }
        Ok(o)
    }

    /// Validate and start the export(s). Returns an error message for the dialog to show.
    pub fn start(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let sources: Vec<ExportSource> = self
            .req
            .sources
            .iter()
            .zip(&self.chosen)
            .filter(|(_, on)| **on)
            .map(|(s, _)| s.clone())
            .collect();
        if sources.is_empty() {
            return Err("Choose at least one table.".into());
        }
        for s in &sources {
            if let Some(p) = export_statement_problem(&s.sql) {
                return Err(p);
            }
        }
        let options = self.read_options(cx)?;
        let compression = if options.format.is_text() {
            self.compression
        } else {
            Compression::None
        };
        let path = PathBuf::from(self.path.read(cx).value().trim());
        let targets: Vec<ExportTarget> = match self.destination {
            Destination::Clipboard => {
                if !options.format.is_text() || sources.len() > 1 {
                    return Err("Only one text export can go to the clipboard.".into());
                }
                vec![ExportTarget::Clipboard]
            }
            Destination::File => {
                if sources.len() > 1 {
                    return Err("Several tables export to a folder.".into());
                }
                if path.as_os_str().is_empty() {
                    return Err("Choose a file to write to.".into());
                }
                if path.is_dir() {
                    return Err("That is a folder. Add a file name.".into());
                }
                if path
                    .parent()
                    .is_some_and(|p| !p.as_os_str().is_empty() && !p.is_dir())
                {
                    return Err("The folder does not exist.".into());
                }
                vec![ExportTarget::File(path)]
            }
            Destination::Folder => {
                if !path.is_dir() {
                    return Err("Choose an existing folder.".into());
                }
                let ext = full_extension(&options, compression);
                sources
                    .iter()
                    .map(|s| ExportTarget::File(path.join(suggested_file_name(&s.title, &ext))))
                    .collect()
            }
        };
        let tasks = ExportTasks::global(cx);
        let reveal = self.reveal && self.destination != Destination::Clipboard;
        for (s, target) in sources.into_iter().zip(targets) {
            let mut options = options.clone();
            options.title = s.title.clone();
            options.source_kind = if s.relation.is_some() {
                "table"
            } else {
                "query"
            };
            let scope = if self.req.single() {
                self.req.scope.clone()
            } else {
                format!("Table {}", s.title)
            };
            let job = ExportJob {
                title: s.title,
                scope,
                sql: s.sql,
                params: s.params,
                options,
                compression,
                target,
                relation: s.relation,
                reveal,
                snapshot: self.snapshot && self.req.snapshot_reads,
            };
            let (profile, password) = (self.req.profile.clone(), self.req.password.clone());
            tasks.update(cx, |t, cx| t.start(job, profile, password, cx))?;
        }
        Ok(())
    }
}

fn choice(
    id: impl Into<gpui_kit::ElementId>,
    label: &'static str,
    on: bool,
    cx: &mut Context<ExportDialog>,
    set: impl Fn(&mut ExportDialog, &mut Window, &mut Context<ExportDialog>) + 'static,
) -> Button {
    let b = Button::new(id).small().label(label);
    let b = b.ghost().selected(on);
    b.on_click(cx.listener(move |this, _, window, cx| {
        set(this, window, cx);
        cx.notify();
    }))
}

fn flag(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<String>,
    on: bool,
    cx: &mut Context<ExportDialog>,
    set: impl Fn(&mut ExportDialog, bool) + 'static,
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
        .child(div().w(px(110.)).child(crate::ui::named_label(label)))
}

impl ExportDialog {
    fn csv_options(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let csv = &self.options.csv;
        let mut body = v_flex().gap_2();
        if self.options.format == ExportFormat::Csv {
            let delim =
                h_flex()
                    .gap_1()
                    .children(DELIMITERS.iter().enumerate().map(|(i, (c, name))| {
                        let c = *c;
                        choice(
                            ("delim", i),
                            name,
                            csv.delimiter == c,
                            cx,
                            move |d, _, _| d.options.csv.delimiter = c,
                        )
                    }));
            body = body.child(row("Delimiter").child(delim));
        }
        let null_empty = csv.null == NullRepr::Empty;
        body.child(
            row("NULL as")
                .child(choice("null-empty", "Empty", null_empty, cx, |d, _, _| {
                    d.options.csv.null = NullRepr::Empty
                }))
                .child(choice("null-kw", "NULL", !null_empty, cx, |d, _, _| {
                    d.options.csv.null = NullRepr::Keyword
                }))
                .child(div().w(px(160.)).child(Input::new(&self.null_text))),
        )
        .child(
            h_flex()
                .gap_4()
                .child(flag("hdr", "Header row", csv.header, cx, |d, v| {
                    d.options.csv.header = v
                }))
                .child(flag(
                    "qall",
                    "Quote every field",
                    csv.quote_always,
                    cx,
                    |d, v| d.options.csv.quote_always = v,
                ))
                .child(flag("crlf", "CRLF line endings", csv.crlf, cx, |d, v| {
                    d.options.csv.crlf = v
                }))
                .child(flag("bom", "UTF-8 BOM (Excel)", csv.bom, cx, |d, v| {
                    d.options.csv.bom = v
                })),
        )
    }

    fn sql_options(&self, kind: SqlKind, cx: &mut Context<Self>) -> gpui_kit::Div {
        let muted = cx.theme().muted_foreground;
        let sql = &self.options.sql;
        let targets = h_flex().gap_1().children(SQL_TARGETS.iter().map(|&e| {
            choice(
                ("sql-target", e as usize),
                e.display_name(),
                sql.target == e,
                cx,
                move |d, _, _| d.options.sql.target = e,
            )
        }));
        let mut body = v_flex().gap_2().child(row("Dialect").child(targets));
        if self.req.single() {
            body = body
                .child(row("Table").child(div().w(px(320.)).child(Input::new(&self.sql_table))));
        }
        if kind != SqlKind::Update {
            body = body.child(
                row("Per statement")
                    .child(div().w(px(100.)).child(Input::new(&self.sql_batch)))
                    .child(Label::new("rows").text_color(muted)),
            );
        }
        if kind == SqlKind::Insert {
            body = body.child(flag(
                "sql-cols",
                "List the columns",
                sql.column_list,
                cx,
                |d, v| d.options.sql.column_list = v,
            ));
        } else {
            body = body.child(row("Key").child(div().w(px(320.)).child(Input::new(&self.sql_key))));
        }
        if kind == SqlKind::Upsert
            && let Some(w) = sql.upsert_warning()
        {
            body = body.child(
                Label::new(w)
                    .text_color(cx.theme().warning)
                    .text_size(px(12.)),
            );
        }
        body
    }
}

impl Render for ExportDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let fmt = self.options.format;

        let formats = h_flex()
            .gap_1()
            .flex_wrap()
            .children(ExportFormat::ALL.iter().map(|&f| {
                let b = Button::new(format!("fmt-{}", f.key()))
                    .small()
                    .label(f.label());
                let b = b.ghost().selected(f == fmt);
                b.on_click(cx.listener(move |this, _, window, cx| this.set_format(f, window, cx)))
            }));
        let chosen = self.options.template.as_ref().map(|t| t.name().to_owned());
        let templates = h_flex()
            .gap_1()
            .flex_wrap()
            .children(self.templates.iter().enumerate().map(|(i, t)| {
                let t = t.clone();
                let on = fmt == ExportFormat::Template && chosen.as_deref() == Some(t.name());
                Button::new(("tpl", i))
                    .small()
                    .ghost()
                    .label(t.name().to_owned())
                    .selected(on)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_template(t.clone(), window, cx)
                    }))
            }))
            .child(
                Button::new("tpl-edit")
                    .small()
                    .ghost()
                    .label("Edit templates…")
                    .on_click(|_, window, cx| {
                        window.close_dialog(cx);
                        window.dispatch_action(Box::new(crate::actions::EditTemplates), cx);
                    }),
            );

        let mut body = v_flex().gap_3().w_full().child(
            v_flex()
                .gap_1()
                .child(Label::new(self.req.scope.clone()))
                .child(
                    Label::new("Runs on its own connection, so browsing stays responsive.")
                        .text_color(muted)
                        .text_size(px(12.)),
                ),
        );
        if !self.req.single() {
            let tables =
                h_flex()
                    .gap_3()
                    .flex_wrap()
                    .children(self.req.sources.iter().enumerate().map(|(i, s)| {
                        flag(
                            ("export-table", i),
                            s.title.clone(),
                            self.chosen.get(i).copied().unwrap_or(false),
                            cx,
                            move |d, v| {
                                if let Some(c) = d.chosen.get_mut(i) {
                                    *c = v;
                                }
                            },
                        )
                    }));
            body = body.child(v_flex().gap_1().child(Label::new("Tables")).child(tables));
        }
        body = body
            .child(row("Format").child(formats))
            .child(row("Templates").child(templates));

        body = match fmt {
            ExportFormat::Csv | ExportFormat::Tsv => body.child(self.csv_options(cx)),
            ExportFormat::Json | ExportFormat::Ndjson => body.child(flag(
                "typed",
                "Typed values (numbers, booleans and JSON instead of strings)",
                self.options.json.typed,
                cx,
                |d, v| d.options.json.typed = v,
            )),
            ExportFormat::Xml => body.child(
                row("Elements")
                    .child(div().w(px(160.)).child(Input::new(&self.xml_root)))
                    .child(div().w(px(160.)).child(Input::new(&self.xml_row))),
            ),
            ExportFormat::Excel => body.child(
                Label::new(
                    "Numbers, booleans and dates become typed cells. Past 1,048,576 rows the \
                     export continues on a new sheet.",
                )
                .text_color(muted)
                .text_size(px(12.)),
            ),
            f if f.sql_kind().is_some() => {
                body.child(self.sql_options(f.sql_kind().unwrap_or(SqlKind::Insert), cx))
            }
            f if !f.is_text() => body.child(
                Label::new(
                    "Typed columns; exact decimals and other types without a Parquet \
                     equivalent are kept as text.",
                )
                .text_color(muted)
                .text_size(px(12.)),
            ),
            _ => body,
        };

        let dest = self.destination;
        let mut dests = h_flex().gap_1();
        if self.req.single() {
            dests = dests.child(choice(
                "dest-file",
                "File",
                dest == Destination::File,
                cx,
                |d, w, cx| d.set_destination(Destination::File, w, cx),
            ));
        }
        dests = dests.child(choice(
            "dest-folder",
            "Folder",
            dest == Destination::Folder,
            cx,
            |d, w, cx| d.set_destination(Destination::Folder, w, cx),
        ));
        if self.req.single() && fmt.is_text() {
            dests = dests.child(choice(
                "dest-clip",
                "Clipboard",
                dest == Destination::Clipboard,
                cx,
                |d, w, cx| d.set_destination(Destination::Clipboard, w, cx),
            ));
        }
        body = body.child(row("Destination").child(dests));

        if dest != Destination::Clipboard {
            if fmt.is_text() {
                let c = self.compression;
                let comps = h_flex()
                    .gap_1()
                    .children(Compression::ALL.into_iter().map(|x| {
                        let label = match x {
                            Compression::None => "None",
                            Compression::Gzip => "gzip",
                            Compression::Zstd => "zstd",
                        };
                        choice(
                            ("compress", x as usize),
                            label,
                            c == x,
                            cx,
                            move |d, w, cx| d.set_compression(x, w, cx),
                        )
                    }));
                body = body.child(row("Compression").child(comps));
            }
            body = body
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().child(Input::new(&self.path)))
                        .child(
                            Button::new("browse").small().label("Browse…").on_click(
                                cx.listener(|this, _, window, cx| this.browse(window, cx)),
                            ),
                        ),
                )
                .child(flag(
                    "reveal",
                    "Open the folder when done",
                    self.reveal,
                    cx,
                    |d, v| d.reveal = v,
                ));
        } else {
            body = body.child(
                Label::new("Up to 8 MB of text; larger results need a file.")
                    .text_color(muted)
                    .text_size(px(12.)),
            );
        }
        if self.req.snapshot_reads {
            body = body.child(flag(
                "snapshot",
                "Consistent snapshot, slightly stale (follower read; avoids retries on busy clusters)",
                self.snapshot,
                cx,
                |d, v| d.snapshot = v,
            ));
        }
        if let Some(e) = &self.error {
            body = body.child(Label::new(e.clone()).text_color(danger));
        }
        body.child(
            h_flex()
                .gap_2()
                .child(div().flex_1())
                .child(
                    Button::new("export-cancel")
                        .small()
                        .label("Cancel")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("export-go")
                        .small()
                        .primary()
                        .label("Export")
                        .on_click(cx.listener(|this, _, window, cx| match this.start(cx) {
                            Ok(()) => {
                                window.close_dialog(cx);
                                notify(
                                    window,
                                    cx,
                                    Notice::new(
                                        Severity::Info,
                                        "Export started",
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

/// Build a request for `sql` run against database `db` of the connected profile.
pub fn request_for(
    conns: &Entity<crate::profile_connections::ProfileConnections>,
    db: &str,
    title: String,
    scope: String,
    sql: String,
    cx: &gpui_kit::App,
) -> ExportRequest {
    let source = ExportSource {
        title: title.clone(),
        sql,
        params: Vec::new(),
        relation: None,
    };
    request_with(conns, db, title, scope, vec![source], cx)
}

/// Build a request exporting each of `tables` (of database `db`) to its own file.
pub fn request_for_tables(
    conns: &Entity<crate::profile_connections::ProfileConnections>,
    db: &str,
    schema: &str,
    tables: Vec<RelationRef>,
    cx: &gpui_kit::App,
) -> ExportRequest {
    let d = conns.read(cx).session.info().dialect();
    let sources = tables
        .into_iter()
        .map(|t| ExportSource {
            title: format!("{}.{}", t.schema, t.name),
            sql: t.export_all_sql(d),
            params: Vec::new(),
            relation: Some(t),
        })
        .collect::<Vec<_>>();
    let scope = format!("{} tables of schema {schema}, all rows", sources.len());
    request_with(conns, db, schema.to_owned(), scope, sources, cx)
}

fn request_with(
    conns: &Entity<crate::profile_connections::ProfileConnections>,
    db: &str,
    title: String,
    scope: String,
    sources: Vec<ExportSource>,
    cx: &gpui_kit::App,
) -> ExportRequest {
    let c = conns.read(cx);
    let (profile, password) = c.connection_params(db);
    let info = c.session.info();
    ExportRequest {
        title,
        scope,
        sources,
        profile,
        password,
        engine: info.engine,
        snapshot_reads: info
            .capabilities
            .contains(saveslot_core::Capabilities::SNAPSHOT_READS),
    }
}

/// Open the dialog for `req`. Returns the dialog, or `None` when the statement cannot be exported
/// (the reason is shown as a notification).
pub fn open_export_dialog(
    req: ExportRequest,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Option<Entity<ExportDialog>> {
    if req.sources.is_empty() {
        notify(
            window,
            cx,
            Notice::new(
                Severity::Info,
                "Nothing to export",
                "The schema has no tables.",
            ),
        );
        return None;
    }
    if let Some(problem) = req
        .sources
        .iter()
        .find_map(|s| export_statement_problem(&s.sql))
    {
        notify(
            window,
            cx,
            Notice::new(Severity::Warning, "Cannot export", problem),
        );
        return None;
    }
    let dialog = cx.new(|cx| ExportDialog::new(req, ExportOptions::default(), window, cx));
    let d2 = dialog.clone();
    window.open_dialog(cx, move |d, _, _| {
        d.title("Export").width(px(760.)).child(d2.clone())
    });
    Some(dialog)
}

#[cfg(test)]
impl ExportDialog {
    pub fn set_path_for_test(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let v = path.to_owned();
        self.path.update(cx, |s, cx| s.set_value(v, window, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_follow_format_and_compression() {
        let o = |format| ExportOptions {
            format,
            ..ExportOptions::default()
        };
        assert_eq!(
            full_extension(&o(ExportFormat::Csv), Compression::Gzip),
            "csv.gz"
        );
        assert_eq!(
            full_extension(&o(ExportFormat::Excel), Compression::Zstd),
            "xlsx"
        );
        let (name, source) = saveslot_transfer::template::EXAMPLES[2];
        let py = ExportOptions {
            template: Some(Template::compile(name, source).unwrap()),
            ..o(ExportFormat::Template)
        };
        assert_eq!(full_extension(&py, Compression::Gzip), "py.gz");
        assert_eq!(names(" id, , tenant ,"), ["id", "tenant"]);
    }
}
