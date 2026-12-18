//! Bulk editing and auto-submit in the data tab (Phase 12h, ADR-042): operations over the selected
//! range, paste into rows or as new rows (with a column-mapping dialog when the pasted columns do
//! not line up), and auto-submit, which applies each finished row change on its own.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{IndexPath, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};
use saveslot_core::bulk::{ColumnMapping, PasteGrid, map_columns, new_rows, parse_paste};
use saveslot_core::{
    ApplyError, ApplyOptions, ApplyOutcome, CellInput, CellRange, ChangeRef, ChangeSet, EditPlan,
    PlanOptions, bulk, plan,
};

use super::DataTab;
use crate::i18n::t;
use crate::notify::{Notice, Severity, notify};
use crate::ui;

/// Pasted rows shown per column in the mapping dialog.
const SAMPLE_ROWS: usize = 3;

impl DataTab {
    /// The selected range, or the cursor cell.
    fn target_range(&self, cx: &App) -> Option<CellRange> {
        self.selection(cx)
    }

    /// Run a range operation on the grid; a refusal becomes a notification. Returns whether it ran.
    pub(super) fn range_op(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        op: impl FnOnce(&mut crate::grid::PagedTableDelegate, CellRange) -> Result<(), String>,
    ) -> bool {
        let Some(range) = self.target_range(cx) else {
            return false;
        };
        let ran = self.edit_op(window, cx, |d, _, _| op(d, range));
        if ran {
            self.after_edit(window, cx);
        }
        ran
    }

    pub fn fill_down(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.range_op(window, cx, |d, r| d.fill_down(r).map(|_| ()));
    }

    /// A new row copied from the cursor's row, selected at its first column.
    pub fn clone_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((row, _)) = self.cursor_cell(cx) else {
            return;
        };
        let mut new_row = 0;
        if self.edit_op(window, cx, |d, _, _| {
            new_row = d.clone_row(row)?;
            Ok(())
        }) && let Some(t) = self.table().cloned()
        {
            t.update(cx, |t, tcx| {
                t.delegate_mut().select_cell(new_row, 0, false);
                t.scroll_to_row(new_row, tcx);
            });
        }
    }

    // ---- set value ------------------------------------------------------------------------------

    /// Ask for a value and set every selected cell to it.
    pub fn set_selection_value(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(why) = self.read_only_reason(cx) {
            notify(
                window,
                cx,
                Notice::new(Severity::Info, "Cannot edit", format!("{why}.")),
            );
            return;
        }
        let Some(range) = self.target_range(cx) else {
            return;
        };
        let me = cx.entity();
        let dialog = cx.new(|cx| SetValueDialog::new(me, range, window, cx));
        let title = t!("bulk-set-title", count = range.cell_count());
        window.open_dialog(cx, move |d, _, _| {
            d.title(title.clone()).width(px(420.)).child(dialog.clone())
        });
    }

    /// Set every cell of `range` to `input` (the Set value dialog, and Set NULL / DEFAULT).
    pub fn set_range(
        &mut self,
        range: CellRange,
        input: CellInput,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.edit_op(window, cx, |d, _, _| d.set_range(range, input).map(|_| ())) {
            self.after_edit(window, cx);
        }
    }

    // ---- paste ----------------------------------------------------------------------------------

    fn clipboard_text(cx: &App) -> Option<String> {
        cx.read_from_clipboard().and_then(|c| c.text())
    }

    /// `Ctrl+V`: paste the clipboard onto the selection (updates and new-row values).
    pub fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = Self::clipboard_text(cx) {
            self.paste_text(&text, window, cx);
        }
    }

    pub fn paste_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_owned();
        self.range_op(window, cx, move |d, r| d.paste_into(&text, r).map(|_| ()));
    }

    /// `Ctrl+Shift+V`: paste the clipboard as new rows.
    pub fn paste_as_new_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = Self::clipboard_text(cx) {
            self.paste_new_rows_text(&text, window, cx);
        }
    }

    /// New rows from pasted text: added directly when the columns line up, else after the user
    /// confirms the column mapping.
    pub fn paste_new_rows_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.table().cloned() else {
            return;
        };
        if let Some(why) = self.read_only_reason(cx) {
            notify(
                window,
                cx,
                Notice::new(Severity::Info, "Cannot edit", format!("{why}.")),
            );
            return;
        }
        let grid = parse_paste(text);
        if grid.is_empty() {
            return;
        }
        let columns = table.read(cx).delegate().insertable_columns();
        let mapping = map_columns(&grid, &columns);
        if mapping.needs_review(columns.len()) {
            let me = cx.entity();
            let dialog = cx.new(|cx| PasteMapping::new(me, grid, columns, mapping, window, cx));
            #[cfg(test)]
            {
                self.paste_mapping = Some(dialog.clone());
            }
            let title = t!("paste-mapping-title");
            window.open_dialog(cx, move |d, _, _| {
                d.title(title.clone()).width(px(640.)).child(dialog.clone())
            });
            return;
        }
        self.add_pasted_rows(&grid, &mapping, &columns, window, cx);
    }

    fn add_pasted_rows(
        &mut self,
        grid: &PasteGrid,
        mapping: &ColumnMapping,
        columns: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = new_rows(grid, mapping, columns);
        if self.edit_op(window, cx, |d, _, _| d.add_new_rows(rows).map(|_| ()))
            && let Some(t) = self.table().cloned()
        {
            t.update(cx, |t, tcx| {
                t.delegate_mut().select_cell(0, 0, false);
                t.scroll_to_row(0, tcx);
            });
            self.after_edit(window, cx);
        }
    }

    #[cfg(test)]
    pub fn paste_mapping_for_test(&self) -> Option<Entity<PasteMapping>> {
        self.paste_mapping.clone()
    }

    // ---- auto-submit ------------------------------------------------------------------------------

    pub fn auto_submit(&self) -> bool {
        self.auto_submit
    }

    /// Turn auto-submit on or off. Refused on read-only grids; on a production-tagged connection
    /// turning it on asks first, since each change is then applied without review.
    pub fn toggle_auto_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.auto_submit {
            self.auto_submit = false;
            cx.notify();
            return;
        }
        if let Some(why) = self.read_only_reason(cx) {
            notify(
                window,
                cx,
                Notice::new(
                    Severity::Info,
                    t!("auto-submit-title"),
                    t!("auto-submit-read-only", reason = why),
                ),
            );
            return;
        }
        let prod = self.conns.read(cx).profile.color == saveslot_core::EnvTag::Prod;
        if !prod {
            self.enable_auto_submit(window, cx);
            return;
        }
        let me = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let me = me.clone();
            alert
                .title(t!("auto-submit-prod-title"))
                .description(t!("auto-submit-prod-body"))
                .ok_text(t!("auto-submit-prod-ok"))
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    me.update(cx, |t, cx| t.enable_auto_submit(window, cx));
                    true
                })
        });
    }

    fn enable_auto_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.auto_submit = true;
        cx.notify();
        self.submit_next(window, cx);
    }

    /// After an edit was stored: with auto-submit on, apply what is ready.
    pub(super) fn after_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.table().cloned() {
            t.update(cx, |t, _| t.delegate_mut().refresh_find());
        }
        if self.auto_submit {
            self.submit_next(window, cx);
        }
    }

    /// Apply the next ready change on its own, in its own transaction, then the next one.
    pub(super) fn submit_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.auto_submit || self.applying {
            return;
        }
        let (Some(table), Some(session)) = (self.table().cloned(), self.session.clone()) else {
            return;
        };
        let editing = table.read(cx).delegate().editing_cell().is_some();
        if editing {
            return;
        }
        let focus_row = self.cursor_cell(cx).map(|(r, _)| r);
        let (r, one, plan) = {
            let d = table.read(cx).delegate();
            let Some(r) = d.next_submit(focus_row) else {
                return;
            };
            let Some(desc) = d.description().cloned() else {
                return;
            };
            let one = bulk::only(d.changes(), &r);
            let engine = self.conns.read(cx).session.info().engine;
            let plan = plan(
                &desc,
                &one,
                PlanOptions {
                    read_only: false,
                    engine,
                },
            );
            (r, one, plan)
        };
        let plan = match plan {
            Ok(p) => p,
            Err(e) => {
                table.update(cx, |t, tcx| {
                    t.delegate_mut()
                        .edit
                        .errors
                        .insert(r.clone(), e.to_string().into());
                    tcx.notify();
                });
                return;
            }
        };
        self.applying = true;
        cx.notify();
        let tag = self.new_apply_action();
        let session = session.in_action(&tag);
        self.apply_action = Some(tag);
        self.apply_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = session.apply(plan.clone(), ApplyOptions::default()).await;
            this.update_in(cx, |t, window, cx| {
                t.on_submitted(r, one, plan, res, window, cx)
            })
            .ok();
        }));
    }

    fn on_submitted(
        &mut self,
        r: ChangeRef,
        one: ChangeSet,
        plan: EditPlan,
        res: Result<ApplyOutcome, ApplyError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.applying = false;
        self.apply_task = None;
        let tag = self.apply_action.take();
        let Some(table) = self.table().cloned() else {
            return;
        };
        match res {
            Ok(out) => {
                self.record_applied(&plan, cx);
                self.last_apply = Some(out);
                self.show_saved(cx);
                table.update(cx, |t, tcx| {
                    t.delegate_mut().forget_applied(&r, &one);
                    match tag {
                        Some(tag) => t.delegate_mut().refresh_in(tag, tcx),
                        None => t.delegate_mut().refresh(tcx),
                    }
                });
                self.submit_next(window, cx);
            }
            Err(e) => {
                // The change stays pending, marked, and is not submitted again until it is edited.
                // An ambiguous commit is never retried (design §10): auto-submit turns off.
                if matches!(e, ApplyError::Ambiguous(_)) {
                    self.auto_submit = false;
                }
                self.report_apply_error(e, window, cx);
                table.update(cx, |t, tcx| {
                    t.delegate_mut()
                        .edit
                        .errors
                        .entry(r)
                        .or_insert_with(|| t!("auto-submit-not-applied").into());
                    tcx.notify();
                });
            }
        }
        cx.notify();
    }
}

// ---- the Set value dialog -----------------------------------------------------------------------

pub struct SetValueDialog {
    tab: Entity<DataTab>,
    range: CellRange,
    input: Entity<InputState>,
    _sub: Subscription,
}

impl SetValueDialog {
    fn new(
        tab: Entity<DataTab>,
        range: CellRange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        input.update(cx, |i, cx| i.focus(window, cx));
        let _sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.set(window, cx);
            }
        });
        Self {
            tab,
            range,
            input,
            _sub,
        }
    }

    fn set(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.input.read(cx).value().to_string();
        let range = self.range;
        window.close_dialog(cx);
        self.tab.update(cx, |t, cx| {
            t.set_range(range, CellInput::Value(value), window, cx)
        });
    }
}

impl Render for SetValueDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap(ui::space::SM)
            .child(Input::new(&self.input))
            .child(
                h_flex()
                    .gap(ui::space::SM)
                    .child(div().flex_1())
                    .child(
                        Button::new("bulk-set-cancel")
                            .small()
                            .ghost()
                            .label(t!("value-cancel"))
                            .on_click(|_, w, cx| w.close_dialog(cx)),
                    )
                    .child(
                        Button::new("bulk-set")
                            .small()
                            .primary()
                            .label(t!("bulk-set"))
                            .on_click(cx.listener(|this, _, w, cx| this.set(w, cx))),
                    ),
            )
    }
}

// ---- the paste mapping dialog -------------------------------------------------------------------

type TargetSelect = Entity<SelectState<Vec<SharedString>>>;

/// Shown when pasted columns do not line up with the table's: each pasted column gets a target
/// column (or Skip), with a few sample values; a recognised header row can be switched off.
pub struct PasteMapping {
    tab: Entity<DataTab>,
    grid: PasteGrid,
    columns: Vec<String>,
    header: bool,
    targets: Vec<TargetSelect>,
}

impl PasteMapping {
    fn new(
        tab: Entity<DataTab>,
        grid: PasteGrid,
        columns: Vec<String>,
        mapping: ColumnMapping,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut options: Vec<SharedString> = vec![t!("paste-skip").into()];
        options.extend(columns.iter().cloned().map(SharedString::from));
        let targets = (0..grid.width())
            .map(|i| {
                // Option 0 is Skip; column `c` is option `c + 1`.
                let ix = mapping
                    .targets
                    .get(i)
                    .copied()
                    .flatten()
                    .map_or(0, |c| c + 1);
                let options = options.clone();
                cx.new(|cx| SelectState::new(options, Some(IndexPath::new(ix)), window, cx))
            })
            .collect();
        Self {
            tab,
            grid,
            columns,
            header: mapping.header,
            targets,
        }
    }

    /// The mapping as chosen in the dialog.
    fn mapping(&self, cx: &App) -> ColumnMapping {
        ColumnMapping {
            header: self.header,
            targets: self
                .targets
                .iter()
                .map(|s| {
                    s.read(cx)
                        .selected_index(cx)
                        .and_then(|ix| ix.row.checked_sub(1))
                })
                .collect(),
        }
    }

    fn row_count(&self) -> usize {
        self.grid.height() - usize::from(self.header)
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mapping = self.mapping(cx);
        let (grid, columns) = (self.grid.clone(), self.columns.clone());
        window.close_dialog(cx);
        self.tab.update(cx, |t, cx| {
            t.add_pasted_rows(&grid, &mapping, &columns, window, cx)
        });
    }

    #[cfg(test)]
    pub fn mapping_for_test(&self, cx: &App) -> ColumnMapping {
        self.mapping(cx)
    }

    #[cfg(test)]
    pub fn map_for_test(
        &mut self,
        source: usize,
        target: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(s) = self.targets.get(source) {
            let ix = IndexPath::new(target.map_or(0, |c| c + 1));
            s.update(cx, |s, cx| s.set_selected_index(Some(ix), window, cx));
        }
    }

    #[cfg(test)]
    pub fn confirm_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm(window, cx);
    }
}

impl Render for PasteMapping {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let skip = usize::from(self.header);
        let mut columns = h_flex()
            .id("paste-columns")
            .gap(ui::space::SM)
            .overflow_x_scroll()
            .max_w_full();
        for (i, select) in self.targets.iter().enumerate() {
            let mut col = v_flex()
                .w(px(150.))
                .flex_shrink_0()
                .gap(ui::space::XS)
                .child(Select::new(select).small());
            if self.header
                && let Some(Some(name)) = self.grid.rows.first().and_then(|r| r.get(i))
            {
                col = col.child(
                    div()
                        .text_size(ui::text::SM)
                        .text_color(muted)
                        .child(t!("paste-header-cell", name = name.clone())),
                );
            }
            for row in self.grid.rows.iter().skip(skip).take(SAMPLE_ROWS) {
                let v = row.get(i).cloned().flatten();
                col = col.child(
                    div()
                        .text_size(ui::text::SM)
                        .truncate()
                        .text_color(if v.is_none() {
                            muted
                        } else {
                            cx.theme().foreground
                        })
                        .child(v.unwrap_or_else(|| "NULL".into())),
                );
            }
            columns = columns.child(col);
        }
        let n = self.row_count();
        v_flex()
            .gap(ui::space::MD)
            .child(
                div()
                    .text_size(ui::text::SM)
                    .text_color(muted)
                    .child(t!("paste-mapping-help")),
            )
            .child(columns)
            .child(
                Checkbox::new("paste-header")
                    .label(t!("paste-first-row-header"))
                    .checked(self.header)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.header = *checked;
                        cx.notify();
                    })),
            )
            .child(
                h_flex()
                    .gap(ui::space::SM)
                    .child(div().flex_1())
                    .child(
                        Button::new("paste-cancel")
                            .small()
                            .ghost()
                            .label(t!("value-cancel"))
                            .on_click(|_, w, cx| w.close_dialog(cx)),
                    )
                    .child(
                        Button::new("paste-add")
                            .small()
                            .primary()
                            .label(t!("paste-add-rows", count = n))
                            .on_click(cx.listener(|this, _, w, cx| this.confirm(w, cx))),
                    ),
            )
    }
}
