//! The "Export…" dialog: format and options, destination file and a scope summary.

use std::path::PathBuf;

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
use saveslot_core::{ConnectionProfile, Secret, export_statement_problem};
use saveslot_transfer::{ExportFormat, ExportOptions, NullRepr};

use crate::export::{ExportJob, ExportTasks, suggested_file_name};
use crate::notify::{Notice, Severity, notify};

/// What is being exported and where the data comes from.
#[derive(Clone)]
pub struct ExportRequest {
    pub title: String,
    pub scope: String,
    pub sql: String,
    /// Text values bound to `$1`, `$2`, … in `sql` (a table's filter-by-value conditions).
    pub params: Vec<String>,
    pub profile: ConnectionProfile,
    pub password: Option<Secret>,
    /// The engine offers contention-free snapshot reads (CockroachDB follower reads).
    pub snapshot_reads: bool,
}

pub struct ExportDialog {
    req: ExportRequest,
    pub options: ExportOptions,
    snapshot: bool,
    path: Entity<InputState>,
    null_text: Entity<InputState>,
    error: Option<String>,
}

const DELIMITERS: [(char, &str); 4] = [
    (',', "Comma"),
    (';', "Semicolon"),
    ('\t', "Tab"),
    ('|', "Pipe"),
];

impl ExportDialog {
    pub fn new(
        req: ExportRequest,
        options: ExportOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let dir = saveslot_store::default_export_dir();
        let name = suggested_file_name(&req.title, options.format.extension());
        let initial = dir.join(name).to_string_lossy().into_owned();
        let path = cx.new(|cx| InputState::new(window, cx).default_value(initial));
        let null_text = cx.new(|cx| InputState::new(window, cx).placeholder("custom NULL text"));
        Self {
            req,
            options,
            snapshot: false,
            path,
            null_text,
            error: None,
        }
    }

    /// Keep the file extension in step with the chosen format (only when it still has ours).
    fn set_format(&mut self, f: ExportFormat, window: &mut Window, cx: &mut Context<Self>) {
        let old = self.options.format;
        self.options.format = f;
        let text = self.path.read(cx).value().to_string();
        let p = PathBuf::from(&text);
        if p.extension().and_then(|e| e.to_str()) == Some(old.extension()) {
            let new = p
                .with_extension(f.extension())
                .to_string_lossy()
                .into_owned();
            self.path.update(cx, |s, cx| s.set_value(new, window, cx));
        }
        cx.notify();
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = PathBuf::from(self.path.read(cx).value().to_string());
        let dir = current
            .parent()
            .filter(|p| p.is_dir())
            .map_or_else(saveslot_store::default_export_dir, PathBuf::from);
        let name = current
            .file_name()
            .map(|n| n.to_string_lossy().into_owned());
        let rx = cx.prompt_for_new_path(&dir, name.as_deref());
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(p))) = rx.await {
                this.update_in(cx, |this, window, cx| {
                    let text = p.to_string_lossy().into_owned();
                    this.path.update(cx, |s, cx| s.set_value(text, window, cx));
                })
                .ok();
            }
        })
        .detach();
    }

    /// Validate and start the export. Returns an error message for the dialog to show.
    pub fn start(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if let Some(p) = export_statement_problem(&self.req.sql) {
            return Err(p);
        }
        let path = self.path.read(cx).value().trim().to_owned();
        if path.is_empty() {
            return Err("Choose a file to write to.".into());
        }
        let path = PathBuf::from(path);
        if path.is_dir() {
            return Err("That is a folder. Add a file name.".into());
        }
        if path
            .parent()
            .is_some_and(|p| !p.as_os_str().is_empty() && !p.is_dir())
        {
            return Err("The folder does not exist.".into());
        }
        let mut options = self.options.clone();
        let custom = self.null_text.read(cx).value().to_string();
        options.csv.null_text = (!custom.is_empty()).then_some(custom);
        let job = ExportJob {
            title: self.req.title.clone(),
            scope: self.req.scope.clone(),
            sql: self.req.sql.clone(),
            params: self.req.params.clone(),
            options,
            path,
            snapshot: self.snapshot && self.req.snapshot_reads,
        };
        let (profile, password) = (self.req.profile.clone(), self.req.password.clone());
        let tasks = ExportTasks::global(cx);
        tasks.update(cx, |t, cx| t.start(job, profile, password, cx))?;
        Ok(())
    }
}

fn choice(
    id: &'static str,
    label: &'static str,
    on: bool,
    cx: &mut Context<ExportDialog>,
    set: impl Fn(&mut ExportDialog) + 'static,
) -> Button {
    let b = Button::new(id).small().label(label);
    let b = b.ghost().selected(on);
    b.on_click(cx.listener(move |this, _, _, cx| {
        set(this);
        cx.notify();
    }))
}

fn flag(
    id: &'static str,
    label: &'static str,
    on: bool,
    cx: &mut Context<ExportDialog>,
    set: impl Fn(&mut ExportDialog, bool) + 'static,
) -> Checkbox {
    Checkbox::new(id)
        .label(label)
        .checked(on)
        .on_click(cx.listener(move |this, v: &bool, _, cx| {
            set(this, *v);
            cx.notify();
        }))
}

impl Render for ExportDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let fmt = self.options.format;

        let formats = h_flex()
            .gap_1()
            .children(ExportFormat::ALL.into_iter().map(|f| {
                let id = match f {
                    ExportFormat::Csv => "fmt-csv",
                    ExportFormat::Json => "fmt-json",
                    ExportFormat::Ndjson => "fmt-ndjson",
                };
                let b = Button::new(id).small().label(f.label());
                let b = b.ghost().selected(f == fmt);
                b.on_click(cx.listener(move |this, _, window, cx| this.set_format(f, window, cx)))
            }));

        let mut body = v_flex()
            .gap_3()
            .w_full()
            .child(
                v_flex()
                    .gap_1()
                    .child(Label::new(self.req.scope.clone()))
                    .child(
                        Label::new("Runs on its own connection, so browsing stays responsive.")
                            .text_color(muted)
                            .text_size(px(12.)),
                    ),
            )
            .child(h_flex().gap_2().child(Label::new("Format")).child(formats));

        if fmt == ExportFormat::Csv {
            let csv = &self.options.csv;
            let delim =
                h_flex()
                    .gap_1()
                    .children(DELIMITERS.iter().enumerate().map(|(i, (c, name))| {
                        let c = *c;
                        let b = Button::new(("delim", i)).small().label(*name);
                        let b = b.ghost().selected(csv.delimiter == c);
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.options.csv.delimiter = c;
                            cx.notify();
                        }))
                    }));
            let null_empty = csv.null == NullRepr::Empty;
            body = body
                .child(h_flex().gap_2().child(Label::new("Delimiter")).child(delim))
                .child(
                    h_flex()
                        .gap_2()
                        .child(Label::new("NULL as"))
                        .child(choice("null-empty", "Empty", null_empty, cx, |d| {
                            d.options.csv.null = NullRepr::Empty
                        }))
                        .child(choice("null-kw", "NULL", !null_empty, cx, |d| {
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
                );
        } else {
            body = body.child(flag(
                "typed",
                "Typed values (numbers, booleans and JSON instead of strings)",
                self.options.json.typed,
                cx,
                |d, v| d.options.json.typed = v,
            ));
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
        body = body.child(
            h_flex()
                .gap_2()
                .child(div().flex_1().child(Input::new(&self.path)))
                .child(
                    Button::new("browse")
                        .small()
                        .label("Browse…")
                        .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                ),
        );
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
    let c = conns.read(cx);
    let (profile, password) = c.connection_params(db);
    ExportRequest {
        title,
        scope,
        sql,
        params: Vec::new(),
        profile,
        password,
        snapshot_reads: c
            .session
            .info()
            .capabilities
            .contains(saveslot_core::Capabilities::SNAPSHOT_READS),
    }
}

/// Open the dialog for `req`.
pub fn open_export_dialog(req: ExportRequest, window: &mut Window, cx: &mut gpui_kit::App) {
    if let Some(problem) = export_statement_problem(&req.sql) {
        notify(
            window,
            cx,
            Notice::new(Severity::Warning, "Cannot export", problem),
        );
        return;
    }
    let dialog = cx.new(|cx| ExportDialog::new(req, ExportOptions::default(), window, cx));
    window.open_dialog(cx, move |d, _, _| {
        d.title("Export").width(px(760.)).child(dialog.clone())
    });
}
