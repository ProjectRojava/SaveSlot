//! Editing in the data tab: cell edits, row operations, review & apply, and the guard rails that
//! stop pending changes from being lost silently (design §10).

use saveslot_core::timing::ActionTag;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::label::Label;
use gpui_kit::component::table::TableState;
use gpui_kit::component::{Sizable as _, v_flex};
use gpui_kit::{AppContext as _, Context, ParentElement as _, Styled as _, Window, px};
use saveslot_core::value_edit::{EditorKind, editor_kind};
use saveslot_core::{
    ApplyError, ApplyOptions, ApplyOutcome, CellInput, EditPlan, PlanOptions, TypeClass,
    dialect_for, plan,
};
use saveslot_store::HistoryEntry;

use super::DataTab;
use crate::grid::PagedTableDelegate;
use crate::i18n::t;
use crate::notify::{Notice, Severity, notify};
use crate::review::{ReviewDialog, ReviewEvent};
use crate::state::AppState;
use crate::value_editor::{SaveFn, ValueCheck, ValueEditor};

/// Run after the user has dealt with pending changes.
pub type Proceed = Rc<dyn Fn(&mut DataTab, &mut Window, &mut Context<DataTab>)>;

type TableCx<'a> = Context<'a, TableState<PagedTableDelegate>>;

impl DataTab {
    pub fn pending_count(&self, cx: &gpui_kit::App) -> usize {
        self.table()
            .map_or(0, |t| t.read(cx).delegate().pending_count())
    }

    pub fn is_editable(&self, cx: &gpui_kit::App) -> bool {
        self.table()
            .is_some_and(|t| t.read(cx).delegate().is_editable())
    }

    /// The grid's reason for being read-only (shown in the banner), if any.
    pub fn read_only_reason(&self, cx: &gpui_kit::App) -> Option<String> {
        self.table()
            .and_then(|t| t.read(cx).delegate().read_only_reason())
    }

    pub(super) fn cursor_cell(&self, cx: &gpui_kit::App) -> Option<(usize, usize)> {
        let t = self.table()?.read(cx);
        t.delegate().focus.or_else(|| t.selected_cell())
    }

    /// Run an editing operation on the delegate; a refusal becomes a notification.
    pub(super) fn edit_op(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        op: impl FnOnce(&mut PagedTableDelegate, &mut Window, &mut TableCx<'_>) -> Result<(), String>,
    ) -> bool {
        let Some(table) = self.table().cloned() else {
            return false;
        };
        let res = table.update(cx, |t, tcx| {
            let r = op(t.delegate_mut(), window, tcx);
            tcx.notify();
            r
        });
        cx.notify();
        match res {
            Ok(()) => true,
            Err(msg) => {
                notify(window, cx, Notice::new(Severity::Info, "Cannot edit", msg));
                false
            }
        }
    }

    // ---- cell edits ---------------------------------------------------------------------------------

    /// `Enter` / `F2` / double click: edit in place, or in the value editor for JSON, XML, binary
    /// and enum columns and for long or multi-line values. Read-only grids inspect instead (and
    /// explain why once).
    pub fn edit_cell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(table), Some((row, col))) = (self.table().cloned(), self.cursor_cell(cx)) else {
            return;
        };
        // Enter goes to the text field of an open editor and then on to the grid, which would open
        // the editor again with the stored value and lose what was typed. F2 would do the same.
        if table.read(cx).delegate().editing_cell().is_some() {
            return;
        }
        if table.read(cx).delegate().is_virtual_col(col) {
            return self.inspect(window, cx);
        }
        if let Some(why) = self.read_only_reason(cx) {
            if !self.notified_read_only {
                self.notified_read_only = true;
                notify(
                    window,
                    cx,
                    Notice::new(
                        Severity::Info,
                        "Read-only",
                        format!("This table cannot be edited: {why}."),
                    ),
                );
            }
            return self.inspect(window, cx);
        }
        let (needs_inspector, class) = {
            let d = table.read(cx).delegate();
            (d.needs_inspector(row, col), d.column_class(col))
        };
        if class == TypeClass::Bool {
            return self.toggle_bool(window, cx);
        }
        let value = table.read(cx).delegate().raw_value(row, col).flatten();
        let kind = self.editor_kind_at(col, value.as_deref(), cx);
        // Dates and one-dimensional arrays stay in the cell on Enter, where most edits are small;
        // Shift+Enter opens their calendar or list.
        let in_dialog = needs_inspector
            || matches!(
                kind,
                EditorKind::Json
                    | EditorKind::Xml
                    | EditorKind::Binary
                    | EditorKind::Enum(_)
                    | EditorKind::Set(_)
                    | EditorKind::Bit { .. }
                    | EditorKind::Nested
            );
        if in_dialog {
            self.open_full_editor(row, col, kind, value, window, cx);
            return;
        }
        self.begin_inline(row, col, None, window, cx);
    }

    /// The value editor for column `col` holding `value` (ADR-041).
    fn editor_kind_at(&self, col: usize, value: Option<&str>, cx: &gpui_kit::App) -> EditorKind {
        let Some(table) = self.table() else {
            return EditorKind::Text;
        };
        let d = table.read(cx).delegate();
        let (ty, labels) = d.column_meta(col).map_or((String::new(), &[][..]), |m| {
            (
                m.type_name.clone(),
                self.enum_labels
                    .get(&m.type_oid)
                    .map_or(&[][..], Vec::as_slice),
            )
        });
        editor_kind(
            d.engine(),
            d.column_class(col),
            d.column_category(col),
            &ty,
            labels,
            value,
        )
    }

    /// Edit a cell in the value editor dialog, starting from `value`; Save puts the result in the
    /// pending changes.
    fn open_full_editor(
        &mut self,
        row: usize,
        col: usize,
        kind: EditorKind,
        value: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(table) = self.table().cloned() else {
            return;
        };
        let (name, ty, check) = {
            let d = table.read(cx).delegate();
            let ty = d
                .column_meta(col)
                .map(|m| m.type_name.clone())
                .unwrap_or_default();
            let check = dialect_for(d.engine())
                .cast_check_sql(&ty)
                .map(|sql| ValueCheck {
                    session: d.session(),
                    sql,
                });
            (d.column_name(col).unwrap_or("").to_owned(), ty, check)
        };
        let me = cx.entity();
        let on_save: SaveFn = Rc::new(move |input, w, cx| {
            me.update(cx, |t, cx| t.save_cell_value(row, col, input, w, cx));
        });
        let title = t!("value-edit-title", column = name.clone());
        let editor = cx.new(|cx| {
            ValueEditor::new(name, ty, kind, value, on_save, window, cx).checked_by(check)
        });
        #[cfg(test)]
        {
            self.value_editor = Some(editor.clone());
        }
        window.open_dialog(cx, move |d, _, _| {
            d.title(title.clone()).width(px(760.)).child(editor.clone())
        });
    }

    /// Let go of the editor a test is holding, so that closing the dialog releases it.
    #[cfg(test)]
    pub fn forget_value_editor_for_test(&mut self) {
        self.value_editor = None;
    }

    #[cfg(test)]
    pub fn value_editor_for_test(&self) -> Option<gpui_kit::Entity<ValueEditor>> {
        self.value_editor.clone()
    }

    /// Shift+Enter or the expand button in the cell editor: carry on in the value editor with what
    /// was typed so far. Shift+Enter on a cell opens it on the cell's value. Nothing is stored
    /// until the value editor saves.
    pub fn open_cell_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.table().cloned() else {
            return;
        };
        self.edit_sub = None;
        let Some((row, col, text)) = table.update(cx, |t, tcx| {
            let r = t.delegate_mut().take_edit(tcx);
            tcx.notify();
            r
        }) else {
            let Some((row, col)) = self.cursor_cell(cx) else {
                return;
            };
            if self.read_only_reason(cx).is_some() || table.read(cx).delegate().is_virtual_col(col)
            {
                return self.inspect(window, cx);
            }
            let value = table.read(cx).delegate().raw_value(row, col).flatten();
            let kind = self.editor_kind_at(col, value.as_deref(), cx);
            self.open_full_editor(row, col, kind, value, window, cx);
            return;
        };
        window.focus(&self.focus, cx);
        let kind = self.editor_kind_at(col, Some(&text), cx);
        self.open_full_editor(row, col, kind, Some(text), window, cx);
    }

    /// Start editing a cell in place; `initial` replaces the value (typing on a selected cell).
    pub fn begin_inline(
        &mut self,
        row: usize,
        col: usize,
        initial: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.edit_op(window, cx, |d, w, tcx| {
            d.begin_edit(row, col, initial, w, tcx)
        }) {
            return;
        }
        let Some(input) = self
            .table()
            .and_then(|t| t.read(cx).delegate().editing_input())
        else {
            return;
        };
        // Only the value editor checks a nested value, so typing and Tab carry on there.
        if self.editor_kind_at(col, None, cx) == EditorKind::Nested {
            return self.open_cell_editor(window, cx);
        }
        self.edit_sub = Some(cx.subscribe_in(
            &input,
            window,
            |this, _, ev: &gpui_kit::component::input::InputEvent, window, cx| {
                use gpui_kit::component::input::InputEvent;
                match ev {
                    InputEvent::PressEnter { shift: true, .. } => this.open_cell_editor(window, cx),
                    InputEvent::PressEnter { .. } => this.commit_cell_edit(None, window, cx),
                    // Clicking elsewhere keeps what was typed (as a pending change, like Enter)
                    // and leaves focus where the click put it. GPUI also blurs when the whole
                    // window is deactivated: switching apps keeps the editor open.
                    InputEvent::Blur if window.is_window_active() => {
                        this.finish_cell_edit(None, false, window, cx);
                    }
                    _ => {}
                }
            },
        ));
    }

    /// Enter / Tab / Shift+Tab in the cell editor. `advance`: columns to move afterwards (±1).
    pub fn commit_cell_edit(
        &mut self,
        advance: Option<isize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_cell_edit(advance, true, window, cx);
    }

    /// Store the cell editor's text. `refocus`: give the keyboard back to the grid (not when the
    /// user clicked somewhere else). `false` when the text was refused, which a notice explains.
    pub(super) fn finish_cell_edit(
        &mut self,
        advance: Option<isize>,
        refocus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(table) = self.table().cloned() else {
            return true;
        };
        self.edit_sub = None;
        let res = table.update(cx, |t, tcx| {
            let r = t.delegate_mut().commit_edit(tcx);
            tcx.notify();
            r
        });
        if refocus {
            window.focus(&self.focus, cx);
        }
        let stored = res.is_ok();
        match res {
            Ok(Some((row, col))) => {
                self.after_edit(window, cx);
                if let Some(step) = advance {
                    let cols = table.read(cx).delegate().columns_len();
                    let rows = table.read(cx).delegate().display_rows();
                    let mut c = col as isize + step;
                    let mut r = row as isize;
                    if c < 0 {
                        c = cols as isize - 1;
                        r -= 1;
                    } else if c >= cols as isize {
                        c = 0;
                        r += 1;
                    }
                    if r >= 0 && (r as usize) < rows {
                        let (r, c) = (r as usize, c as usize);
                        table.update(cx, |t, tcx| {
                            t.delegate_mut().select_cell(r, c, false);
                            t.set_selected_cell(r, c, tcx);
                        });
                        self.begin_inline(r, c, None, window, cx);
                    }
                }
            }
            Ok(None) => {}
            Err(msg) => notify(window, cx, Notice::new(Severity::Info, "Cannot edit", msg)),
        }
        cx.notify();
        stored
    }

    pub fn cancel_cell_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_sub = None;
        if let Some(t) = self.table().cloned() {
            t.update(cx, |t, tcx| {
                t.delegate_mut().cancel_edit();
                tcx.notify();
            });
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Set a cell from outside the inline editor (the inspector's Save).
    pub fn set_cell_value(
        &mut self,
        row: usize,
        col: usize,
        input: CellInput,
        cx: &mut Context<Self>,
    ) {
        if let Some(t) = self.table().cloned() {
            let res = t.update(cx, |t, tcx| {
                let r = t.delegate_mut().set_input(row, col, input);
                tcx.notify();
                r
            });
            self.last_edit_error = res.err();
            cx.notify();
        }
    }

    /// [`Self::set_cell_value`] followed by auto-submit (the value editor's Save).
    fn save_cell_value(
        &mut self,
        row: usize,
        col: usize,
        input: CellInput,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_cell_value(row, col, input, cx);
        if self.last_edit_error.is_none() {
            self.after_edit(window, cx);
        }
    }

    /// Set NULL in every selected cell.
    pub fn set_null(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.range_op(window, cx, |d, r| {
            d.set_range(r, CellInput::Null).map(|_| ())
        });
    }

    /// Set DEFAULT in every selected cell (new rows only).
    pub fn set_default(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.range_op(window, cx, |d, r| {
            d.set_range(r, CellInput::Default).map(|_| ())
        });
    }

    pub fn toggle_bool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((r, c)) = self.cursor_cell(cx)
            && self.edit_op(window, cx, |d, _, _| d.toggle_bool(r, c))
        {
            self.after_edit(window, cx);
        }
    }

    pub fn revert_cell(&mut self, cx: &mut Context<Self>) {
        if let (Some(t), Some(range)) = (self.table().cloned(), self.selection(cx)) {
            t.update(cx, |t, tcx| {
                t.delegate_mut().revert_range(range);
                tcx.notify();
            });
            cx.notify();
        }
    }

    pub fn revert_row(&mut self, cx: &mut Context<Self>) {
        if let (Some(t), Some(range)) = (self.table().cloned(), self.selection(cx)) {
            t.update(cx, |t, tcx| {
                t.delegate_mut().revert_rows(range);
                tcx.notify();
            });
            cx.notify();
        }
    }

    /// Mark the selected rows for deletion (again: unmark them).
    pub fn delete_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.range_op(window, cx, |d, r| d.delete_rows(r).map(|_| ()));
    }

    pub fn insert_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.edit_op(window, cx, |d, _, _| d.insert_row().map(|_| ()))
            && let Some(t) = self.table().cloned()
        {
            t.update(cx, |t, tcx| {
                t.delegate_mut().select_cell(0, 0, false);
                t.scroll_to_row(0, tcx);
            });
        }
    }

    // ---- review & apply -------------------------------------------------------------------------------

    pub fn plan(&self, cx: &gpui_kit::App) -> Result<EditPlan, saveslot_core::PlanError> {
        let table = self.table().ok_or(saveslot_core::PlanError::Empty)?;
        let d = table.read(cx).delegate();
        let desc = d.description().ok_or_else(|| {
            saveslot_core::PlanError::NotEditable(d.read_only_reason().unwrap_or_default())
        })?;
        let read_only = d
            .read_only_reason()
            .is_some_and(|r| r.contains("read-only") && r.contains("connection"));
        let engine = self.conns.read(cx).session.info().engine;
        plan(desc, d.changes(), PlanOptions { read_only, engine })
    }

    /// `Ctrl+S`: show what would be written and let the user apply it.
    pub fn review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.applying {
            return;
        }
        let Some(table) = self.table().cloned() else {
            return;
        };
        let plan = match self.plan(cx) {
            Ok(p) => p,
            Err(e) => {
                notify(
                    window,
                    cx,
                    Notice::new(Severity::Info, "Nothing to apply", e.to_string()),
                );
                return;
            }
        };
        let (desc, changes) = {
            let d = table.read(cx).delegate();
            (
                d.description()
                    .cloned()
                    .expect("a plan exists only for a described table, so the description is set"),
                d.changes().clone(),
            )
        };
        let prod = self.conns.read(cx).profile.color == saveslot_core::EnvTag::Prod;
        let review = cx.new(|cx| ReviewDialog::new(&desc, &changes, &plan, prod, window, cx));
        self.review_sub = Some(cx.subscribe_in(
            &review,
            window,
            move |this, _, ev: &ReviewEvent, window, cx| match ev {
                ReviewEvent::Apply => {
                    window.close_dialog(cx);
                    this.apply(plan.clone(), window, cx);
                }
            },
        ));
        window.open_dialog(cx, move |d, _, _| {
            d.title("Review changes")
                .width(px(820.))
                .child(review.clone())
        });
    }

    /// The action of applying this tab's changes (ADR-080).
    pub(super) fn new_apply_action(&self) -> ActionTag {
        ActionTag::new(t!(
            "action-apply",
            target = format!("{}.{}", self.object.schema, self.object.name)
        ))
    }

    /// Run the plan in one transaction on the tab's session.
    pub fn apply(&mut self, plan: EditPlan, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else {
            return;
        };
        self.applying = true;
        cx.notify();
        let tag = self.new_apply_action();
        let session = session.in_action(&tag);
        self.apply_action = Some(tag);
        self.apply_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = session.apply(plan.clone(), ApplyOptions::default()).await;
            this.update_in(cx, |t, window, cx| t.on_applied(plan, res, window, cx))
                .ok();
        }));
    }

    fn on_applied(
        &mut self,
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
                let n = table.read(cx).delegate().pending_count();
                // The re-read is part of applying (ADR-080).
                table.update(cx, |t, tcx| {
                    t.delegate_mut().discard_changes();
                    match tag {
                        Some(tag) => t.delegate_mut().refresh_in(tag, tcx),
                        None => t.delegate_mut().refresh(tcx),
                    }
                });
                // Estimates (row counts) may have changed.
                let o = &self.object;
                let (db, schema) = (o.database.clone(), o.schema.clone());
                self.conns
                    .update(cx, |c, cx| c.rows_changed(&db, &schema, cx));
                let retries = out.attempts.saturating_sub(1);
                let body = if retries == 0 {
                    String::new()
                } else {
                    format!(
                        " ({retries} retr{})",
                        if retries == 1 { "y" } else { "ies" }
                    )
                };
                self.last_apply = Some(out);
                self.show_saved(cx);
                notify(
                    window,
                    cx,
                    Notice::new(
                        Severity::Success,
                        "Changes applied",
                        format!("Applied {n} change{}{body}.", if n == 1 { "" } else { "s" }),
                    ),
                );
            }
            Err(e) => self.report_apply_error(e, window, cx),
        }
        cx.notify();
    }

    #[cfg(test)]
    pub fn saved_for_test(&self) -> bool {
        self.saved.is_some()
    }

    /// Show "Changes applied" in the toolbar while the saved animation plays, and a moment after.
    pub(super) fn show_saved(&mut self, cx: &mut Context<Self>) {
        self.saved_count += 1;
        let n = self.saved_count;
        self.saved = Some(n);
        let shown =
            crate::anim::Art::Saved.intro_duration() + std::time::Duration::from_millis(1200);
        self.saved_clear = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(shown).await;
            this.update(cx, |t, cx| {
                if t.saved == Some(n) {
                    t.saved = None;
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// Show an apply failure on the change it belongs to and as a notification.
    pub(super) fn report_apply_error(
        &mut self,
        e: ApplyError,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(table) = self.table().cloned() else {
            return;
        };
        let (title, msg, origin) = match &e {
                    ApplyError::Conflict { origin } => ("Conflict".to_owned(), "This row changed (or was deleted) since it was loaded. Nothing was applied: reload it and edit again.".to_owned(), Some(origin.clone())),
                    ApplyError::Db { origin, error } => ("Change rejected".to_owned(), format!("{} (SQLSTATE {})", error.message, error.sqlstate), origin.clone()),
                    ApplyError::Ambiguous(m) => ("Result unknown".to_owned(), format!("The connection failed around COMMIT: the changes may or may not have been applied ({m}). The table was reloaded; review it before trying again."), None),
                    ApplyError::RetriesExhausted { attempts } => ("Too much contention".to_owned(), format!("The transaction kept being rolled back by the server ({attempts} attempts). Nothing was applied."), None),
                    ApplyError::ReadOnly => ("Read-only".to_owned(), "This connection is read-only.".to_owned(), None),
                    ApplyError::Session(m) => ("Connection problem".to_owned(), m.clone(), None),
                };
        table.update(cx, |t, tcx| {
            if let Some(o) = &origin {
                t.delegate_mut()
                    .edit
                    .errors
                    .insert(o.clone(), msg.clone().into());
            }
            if matches!(e, ApplyError::Ambiguous(_)) {
                t.delegate_mut().refresh(tcx);
            }
            tcx.notify();
        });
        notify(
            window,
            cx,
            Notice::new(
                if matches!(e, ApplyError::Ambiguous(_)) {
                    Severity::Warning
                } else {
                    Severity::Error
                },
                title,
                msg,
            ),
        );
        cx.notify();
    }

    /// History records the parameterised statements only: never the values.
    pub(super) fn record_applied(&self, plan: &EditPlan, cx: &mut Context<Self>) {
        let st = cx.global::<AppState>();
        let profile = self.conns.read(cx).profile.id.to_string();
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        for s in &plan.statements {
            let _ = st.history.append(HistoryEntry {
                ts,
                profile_id: profile.clone(),
                database: self.object.database.clone(),
                sql: s.sql.clone(),
                duration_ms: 0,
                outcome: "ok".into(),
                rows: Some(1),
                truncated: false,
            });
        }
    }

    // ---- guard rails ----------------------------------------------------------------------------------------

    pub fn discard(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = self.table().cloned() {
            t.update(cx, |t, tcx| {
                t.delegate_mut().discard_changes();
                tcx.notify();
            });
        }
        self.edit_sub = None;
        cx.notify();
    }

    /// Run `proceed` now, or after asking what to do with the pending changes (Apply / Discard / Cancel).
    pub fn guard_pending(&mut self, window: &mut Window, cx: &mut Context<Self>, proceed: Proceed) {
        let n = self.pending_count(cx);
        if n == 0 {
            return proceed(self, window, cx);
        }
        let me = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (m_ok, m_review, proceed) = (me.clone(), me.clone(), proceed.clone());
            alert
                .title("Pending changes")
                .description(
                    v_flex()
                        .gap_2()
                        .child(Label::new(format!(
                            "{n} change{} not applied yet. Discarding loses them.",
                            if n == 1 { "" } else { "s" }
                        )))
                        .child(
                            Button::new("guard-review")
                                .small()
                                .label("Review & apply…")
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    m_review.update(cx, |t, cx| t.review(window, cx));
                                }),
                        ),
                )
                .ok_text("Discard")
                .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    m_ok.update(cx, |t, cx| {
                        t.discard(cx);
                        proceed(t, window, cx);
                    });
                    true
                })
        });
    }

    /// Typing on a selected cell replaces its value.
    pub fn type_to_edit(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .table()
            .is_none_or(|t| t.read(cx).delegate().editing_cell().is_some())
            || !self.is_editable(cx)
        {
            return;
        }
        if let Some((r, c)) = self.cursor_cell(cx) {
            self.begin_inline(r, c, Some(key.to_owned()), window, cx);
        }
    }

    #[cfg(test)]
    pub fn last_apply_attempts(&self) -> Option<u32> {
        self.last_apply.as_ref().map(|o| o.attempts)
    }

    #[cfg(test)]
    pub fn notified_read_only(&self) -> bool {
        self.notified_read_only
    }

    #[cfg(test)]
    pub fn applying(&self) -> bool {
        self.applying
    }
}
