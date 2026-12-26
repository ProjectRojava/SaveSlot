//! "Generate test data…" (Phase 13j, GR-16): fill a table with realistic rows. Each column gets a
//! generator suggested from its type and name (`saveslot_core::test_data`), which the user can
//! change with its parameters, NULL share and unique flag. The preview shows the first 20 rows the
//! run will write; the run loads through the import path in the background
//! (`saveslot_transfer::generate`), optionally filling the referenced tables first.
//!
//! Generating writes: a read-only connection refuses it, and a production one needs a
//! confirmation.

use crate::i18n::t;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{IndexPath, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    Window, div, px,
};
use saveslot_core::tasks::TaskKind;
use saveslot_core::test_data::{GenKind, Generator, TablePlan, plan_table};
use saveslot_core::timing::ActionTag;
use saveslot_core::{Cell, ConnectionProfile, EnvTag, RelationRef, Secret};
use saveslot_pg::SessionHandle;
use saveslot_transfer::generate::{GenerateJob, preview};

use crate::dump_dialog::{RunJob, ToolJob, ToolRuns};
use crate::notify::{Notice, Severity, notify};
use crate::profile_connections::ProfileConnections;
use crate::state::AppState;

/// Rows shown in the preview.
const PREVIEW_ROWS: usize = 20;
/// Rows one run may generate per table.
const MAX_ROWS: u64 = 10_000_000;

pub struct TestDataRequest {
    pub profile: ConnectionProfile,
    pub password: Option<Secret>,
    pub table: RelationRef,
}

pub fn request_for(
    conns: &Entity<ProfileConnections>,
    table: RelationRef,
    cx: &App,
) -> TestDataRequest {
    let (profile, password) = conns.read(cx).connection_params(&table.database);
    TestDataRequest {
        profile,
        password,
        table,
    }
}

/// One column's controls.
struct ColumnUi {
    kinds: Vec<GenKind>,
    kind: Entity<SelectState<Vec<String>>>,
    params: Entity<InputState>,
    nulls: Entity<InputState>,
    unique: bool,
    /// The column's place in a foreign key, for "Existing referenced key".
    fk: Option<Generator>,
}

type Preview = (Vec<String>, Vec<Vec<Cell>>);

pub struct TestDataDialog {
    req: TestDataRequest,
    seed: u64,
    /// The suggested plan; the controls change a copy of it.
    plan: Option<TablePlan>,
    columns: Vec<ColumnUi>,
    rows: Entity<InputState>,
    fill_referenced: bool,
    referenced_rows: Entity<InputState>,
    production_confirmed: bool,
    preview: Option<Preview>,
    loading: bool,
    error: Option<String>,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl TestDataDialog {
    pub fn new(req: TestDataRequest, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // A new seed per dialog, so each run differs; the preview and the run share it.
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_nanos() as u64);
        let mut d = Self {
            req,
            seed,
            plan: None,
            columns: Vec::new(),
            rows: cx.new(|cx| InputState::new(window, cx).default_value("1000")),
            fill_referenced: false,
            referenced_rows: cx.new(|cx| InputState::new(window, cx).default_value("100")),
            production_confirmed: false,
            preview: None,
            loading: true,
            error: None,
            _subs: Vec::new(),
            _tasks: Vec::new(),
        };
        d.load(window, cx);
        d
    }

    fn connect(
        &self,
        cx: &App,
    ) -> impl std::future::Future<Output = Result<SessionHandle, String>> + use<> {
        let runtime = cx.global::<AppState>().runtime.clone();
        let (p, pw) = (self.req.profile.clone(), self.req.password.clone());
        async move {
            crate::op_log::connect_in(&runtime, &p, pw, &ActionTag::new(t!("action-test-data")))
                .await
                .map_err(|e| e.to_string())
        }
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let connect = self.connect(cx);
        let t = self.req.table.clone();
        self._tasks.push(cx.spawn_in(window, async move |this, cx| {
            let result = async {
                let s = connect.await?;
                let d = s
                    .describe_table(&t.database, &t.schema, &t.name)
                    .await
                    .map_err(|e| e.to_string());
                let engine = s.info().engine;
                s.close();
                d.map(|d| plan_table(engine, &d))
            }
            .await;
            this.update_in(cx, |v, window, cx| {
                v.loading = false;
                match result {
                    Ok(plan) => v.set_plan(plan, window, cx),
                    Err(e) => v.error = Some(format!("The table could not be read: {e}")),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn set_plan(&mut self, plan: TablePlan, window: &mut Window, cx: &mut Context<Self>) {
        self.columns.clear();
        self._subs.clear();
        for (i, c) in plan.columns.iter().enumerate() {
            let fk =
                matches!(c.generator, Generator::ForeignKey { .. }).then(|| c.generator.clone());
            let kinds: Vec<GenKind> = GenKind::ALL
                .into_iter()
                .filter(|k| *k != GenKind::ForeignKey || fk.is_some())
                .collect();
            let current = kinds
                .iter()
                .position(|k| *k == c.generator.kind())
                .unwrap_or(0);
            let labels: Vec<String> = kinds.iter().map(|k| k.label().to_owned()).collect();
            let kind =
                cx.new(|cx| SelectState::new(labels, Some(IndexPath::new(current)), window, cx));
            let params_text = params_text(&c.generator, &plan);
            let params = cx.new(|cx| InputState::new(window, cx).default_value(params_text));
            let nulls = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(format!("{}", (c.null_ratio * 100.0).round()))
            });
            self._subs.push(
                cx.subscribe_in(&kind, window, move |this, s, ev, window, cx| {
                    if let SelectEvent::Confirm(Some(_)) = ev {
                        this.kind_changed(i, s, window, cx);
                    }
                }),
            );
            self.columns.push(ColumnUi {
                kinds,
                kind,
                params,
                nulls,
                unique: c.unique,
                fk,
            });
        }
        self.plan = Some(plan);
        self.preview = None;
    }

    /// A new kind starts with its default parameters (the suggested ones when it is the
    /// suggestion again).
    fn kind_changed(
        &mut self,
        i: usize,
        s: &Entity<SelectState<Vec<String>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(col), Some(plan)) = (self.columns.get(i), self.plan.as_ref()) else {
            return;
        };
        let Some(kind) = s
            .read(cx)
            .selected_index(cx)
            .and_then(|ix| col.kinds.get(ix.row).copied())
        else {
            return;
        };
        let text = match plan.columns.get(i) {
            Some(c) if c.generator.kind() == kind => params_text(&c.generator, plan),
            _ if kind == GenKind::ForeignKey => col
                .fk
                .as_ref()
                .map(|g| params_text(g, plan))
                .unwrap_or_default(),
            _ => kind.default_params().to_owned(),
        };
        col.params.update(cx, |p, cx| p.set_value(text, window, cx));
        self.preview = None;
        cx.notify();
    }

    /// The plan as the controls set it.
    fn current_plan(&self, cx: &App) -> Result<TablePlan, String> {
        let mut plan = self.plan.clone().ok_or("The table is still being read.")?;
        for (c, ui) in plan.columns.iter_mut().zip(&self.columns) {
            let kind = ui
                .kind
                .read(cx)
                .selected_index(cx)
                .and_then(|ix| ui.kinds.get(ix.row).copied())
                .unwrap_or(GenKind::Default);
            c.generator = match (kind, &ui.fk) {
                (GenKind::ForeignKey, Some(g)) => g.clone(),
                _ => Generator::parse(kind, ui.params.read(cx).value().as_ref())
                    .map_err(|e| format!("{}: {e}.", c.name))?,
            };
            let nulls = ui.nulls.read(cx).value().trim().to_owned();
            let pct: f64 = if nulls.is_empty() {
                0.0
            } else {
                nulls
                    .parse()
                    .ok()
                    .filter(|p: &f64| (0.0..=100.0).contains(p))
                    .ok_or_else(|| {
                        format!("{}: NULL share must be a percentage from 0 to 100.", c.name)
                    })?
            };
            c.null_ratio = pct / 100.0;
            c.unique = ui.unique;
        }
        Ok(plan)
    }

    fn count(input: &Entity<InputState>, what: &str, cx: &App) -> Result<u64, String> {
        input
            .read(cx)
            .value()
            .trim()
            .replace(['_', ','], "")
            .parse()
            .ok()
            .filter(|n| (1..=MAX_ROWS).contains(n))
            .ok_or_else(|| format!("{what} must be a number from 1 to 10,000,000."))
    }

    pub fn refresh_preview(&mut self, cx: &mut Context<Self>) {
        let plan = match self.current_plan(cx) {
            Ok(p) => p,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        self.error = None;
        let (connect, seed, parents) = (self.connect(cx), self.seed, self.fill_referenced);
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = async {
                let s = connect.await?;
                let r = preview(&s, plan, seed, PREVIEW_ROWS, parents)
                    .await
                    .map_err(|e| e.to_string());
                s.close();
                r
            }
            .await;
            this.update(cx, |v, cx| {
                match result {
                    Ok(p) => v.preview = Some(p),
                    Err(e) => {
                        v.preview = None;
                        v.error = Some(e);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn job(&self, cx: &App) -> Result<ToolJob, String> {
        let p = &self.req.profile;
        if p.read_only {
            return Err("This connection is read-only, so no test data can be generated.".into());
        }
        let plan = self.current_plan(cx)?;
        let rows = Self::count(&self.rows, "Rows", cx)?;
        let referenced_rows = if self.fill_referenced {
            Some(Self::count(
                &self.referenced_rows,
                "Rows per referenced table",
                cx,
            )?)
        } else {
            None
        };
        if p.color == EnvTag::Prod && !self.production_confirmed {
            return Err("This is a production connection: confirm first.".into());
        }
        let t = &self.req.table;
        Ok(ToolJob {
            kind: TaskKind::TestData,
            title: format!("Test data for {}.{}", t.schema, t.name),
            database: t.database.clone(),
            result: None,
            run: RunJob::TestData {
                profile: p.clone(),
                password: self.req.password.clone(),
                job: GenerateJob {
                    plan,
                    rows,
                    seed: self.seed,
                },
                referenced_rows,
            },
        })
    }

    pub fn start(&mut self, cx: &mut Context<Self>) -> Result<u64, String> {
        let job = self.job(cx)?;
        Ok(ToolRuns::global(cx).update(cx, |r, cx| r.start(job, cx)))
    }
}

/// The parameter text of `g`; for a foreign key, the referenced table and column.
fn params_text(g: &Generator, plan: &TablePlan) -> String {
    match g {
        Generator::ForeignKey { key, part } => plan
            .foreign_keys
            .get(*key)
            .map(|f| {
                let col = f.ref_columns.get(*part).map_or("", String::as_str);
                format!("{}.{}({col})", f.ref_schema, f.ref_table)
            })
            .unwrap_or_default(),
        g => g.params(),
    }
}

impl Render for TestDataDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger, warning, border) = (
            cx.theme().muted_foreground,
            cx.theme().danger,
            cx.theme().warning,
            cx.theme().border,
        );
        if self.loading {
            return v_flex().child(Label::new("Reading the table…").text_color(muted));
        }
        let header = h_flex()
            .gap_2()
            .text_size(px(12.))
            .text_color(muted)
            .child(div().w(px(170.)).child("Column"))
            .child(div().w(px(190.)).child("Generator"))
            .child(div().w(px(220.)).child("Parameters"))
            .child(div().w(px(60.)).child("NULL %"))
            .child(div().child("Unique"));
        let plan_cols = self
            .plan
            .as_ref()
            .map(|p| p.columns.clone())
            .unwrap_or_default();
        let mut grid = v_flex()
            .id("test-data-columns")
            .gap_1()
            .max_h(px(300.))
            .overflow_y_scroll()
            .child(header);
        for (i, (c, ui)) in plan_cols.iter().zip(&self.columns).enumerate() {
            let fk = ui
                .kind
                .read(cx)
                .selected_index(cx)
                .and_then(|ix| ui.kinds.get(ix.row))
                == Some(&GenKind::ForeignKey);
            let hint = ui
                .kind
                .read(cx)
                .selected_index(cx)
                .and_then(|ix| ui.kinds.get(ix.row))
                .and_then(|k| k.params_hint());
            grid = grid.child(
                h_flex()
                    .id(("test-data-column", i))
                    .gap_2()
                    .child(
                        v_flex()
                            .w(px(170.))
                            .child(Label::new(c.name.clone()))
                            .child(
                                Label::new(c.type_name.clone())
                                    .text_size(px(11.))
                                    .text_color(muted),
                            ),
                    )
                    .child(div().w(px(190.)).child(Select::new(&ui.kind).small()))
                    .child(
                        v_flex()
                            .w(px(220.))
                            .child(Input::new(&ui.params).small().disabled(fk))
                            .children(
                                hint.map(|h| Label::new(h).text_size(px(11.)).text_color(muted)),
                            ),
                    )
                    .child(div().w(px(60.)).child(Input::new(&ui.nulls).small()))
                    .child(
                        Checkbox::new(("unique", i))
                            .checked(ui.unique)
                            .on_click(cx.listener(move |this, v: &bool, _, cx| {
                                if let Some(ui) = this.columns.get_mut(i) {
                                    ui.unique = *v;
                                }
                                this.preview = None;
                                cx.notify();
                            })),
                    ),
            );
        }
        let warnings = self
            .current_plan(cx)
            .map(|p| p.warnings())
            .unwrap_or_default();
        let mut body = v_flex().gap_2().w_full().child(grid);
        for (n, w) in warnings.into_iter().enumerate() {
            body = body.child(
                Label::new(w)
                    .id(("test-data-warning", n))
                    .text_color(warning),
            );
        }
        if let Some((cols, rows)) = &self.preview {
            let cell = |t: String| {
                div()
                    .w(px(130.))
                    .overflow_x_hidden()
                    .whitespace_nowrap()
                    .child(t)
            };
            let mut table = v_flex()
                .id("test-data-preview")
                .text_size(px(12.))
                .max_h(px(220.))
                .overflow_scroll()
                .border_1()
                .border_color(border)
                .p_1()
                .child(
                    h_flex()
                        .gap_1()
                        .text_color(muted)
                        .children(cols.iter().map(|c| cell(c.clone()))),
                );
            for r in rows {
                table =
                    table.child(h_flex().gap_1().children(r.iter().map(|v| {
                        cell(v.as_str().map_or_else(|| "NULL".to_owned(), str::to_owned))
                    })));
            }
            body = body.child(table);
        }
        body = body
            .child(
                h_flex()
                    .gap_2()
                    .child(Label::new("Rows"))
                    .child(div().w(px(110.)).child(Input::new(&self.rows).small()))
                    .child(div().flex_1())
                    .child(
                        Button::new("test-data-preview-btn")
                            .small()
                            .label("Preview")
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_preview(cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Checkbox::new("test-data-referenced")
                            .label("Also fill the tables it references, with")
                            .checked(self.fill_referenced)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                this.fill_referenced = *v;
                                this.preview = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .w(px(90.))
                            .child(Input::new(&self.referenced_rows).small()),
                    )
                    .child(Label::new("rows each")),
            );
        if self.req.profile.color == EnvTag::Prod {
            body = body.child(
                Checkbox::new("test-data-prod-ok")
                    .label("This is a production connection: write test rows to it anyway")
                    .checked(self.production_confirmed)
                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.production_confirmed = *v;
                        cx.notify();
                    })),
            );
        }
        if let Some(e) = &self.error {
            body = body.child(Label::new(e.clone()).text_color(danger));
        }
        body.child(
            h_flex()
                .gap_2()
                .child(div().flex_1())
                .child(
                    Button::new("test-data-cancel")
                        .small()
                        .label("Cancel")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("test-data-go")
                        .small()
                        .primary()
                        .label("Generate")
                        .on_click(cx.listener(|this, _, window, cx| match this.start(cx) {
                            Ok(_) => {
                                window.close_dialog(cx);
                                notify(
                                    window,
                                    cx,
                                    Notice::new(
                                        Severity::Info,
                                        "Generating test data",
                                        "Its progress is in Background tasks.",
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

pub fn open_test_data_dialog(
    req: TestDataRequest,
    window: &mut Window,
    cx: &mut App,
) -> Entity<TestDataDialog> {
    let title = format!(
        "Generate test data for {}.{}",
        req.table.schema, req.table.name
    );
    let dialog = cx.new(|cx| TestDataDialog::new(req, window, cx));
    let d2 = dialog.clone();
    window.open_dialog(cx, move |d, _, _| {
        d.title(title.clone()).width(px(820.)).child(d2.clone())
    });
    dialog
}

#[cfg(test)]
impl TestDataDialog {
    pub fn loaded_for_test(&self) -> bool {
        !self.loading
    }

    pub fn set_rows_for_test(
        &mut self,
        rows: &str,
        referenced: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = rows.to_owned();
        self.rows.update(cx, |i, cx| i.set_value(r, window, cx));
        self.fill_referenced = referenced.is_some();
        if let Some(n) = referenced {
            let n = n.to_owned();
            self.referenced_rows
                .update(cx, |i, cx| i.set_value(n, window, cx));
        }
    }

    /// Choose `kind` with `params` for `column`.
    pub fn set_generator_for_test(
        &mut self,
        column: &str,
        kind: GenKind,
        params: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self
            .plan
            .as_ref()
            .and_then(|p| p.columns.iter().position(|c| c.name == column))
        else {
            return;
        };
        let Some(ui) = self.columns.get(i) else {
            return;
        };
        let ix = ui.kinds.iter().position(|k| *k == kind);
        ui.kind.update(cx, |s, cx| {
            s.set_selected_index(ix.map(IndexPath::new), window, cx)
        });
        let p = params.to_owned();
        ui.params.update(cx, |s, cx| s.set_value(p, window, cx));
    }

    pub fn preview_for_test(&self) -> Option<&Preview> {
        self.preview.as_ref()
    }

    pub fn error_for_test(&self) -> Option<&str> {
        self.error.as_deref()
    }
}
