//! Editable query results in the console (Phase 12j, ADR-044). After a run, each row result is
//! checked: the statement's shape and the columns' origins first (no server needed), then the
//! origin table's description on the console's session. An editable result takes edits like a
//! table tab and applies them with the same planner and `apply`; anything else shows why not.
//!
//! Apply runs its own transaction on the console's session, so it is refused while the console
//! has a transaction open: the apply's `COMMIT` would commit the user's work too.

use saveslot_core::result_edit::{
    NotEditable, OriginTable, origin_columns, origin_table, result_edit,
};
use saveslot_core::timing::ActionTag;
use saveslot_core::{
    ApplyError, ApplyOptions, ApplyOutcome, CellInput, ColumnOrigin, EditPlan, PlanOptions,
    value_edit::editor_kind,
};

use super::*;
use crate::grid::ResultEditing;
use crate::i18n::t;
use crate::review::{ReviewDialog, ReviewEvent};
use crate::value_editor::{SaveFn, ValueEditor};

/// Whether a row result can be edited, as its banner shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditStatus {
    Checking,
    Editable,
    ReadOnly(String),
}

/// The banner's reason for a refusal.
fn reason_text(e: &NotEditable) -> String {
    match e {
        NotEditable::NotSelect => t!("result-edit-not-select"),
        NotEditable::Join => t!("result-edit-join"),
        NotEditable::Grouped => t!("result-edit-grouped"),
        NotEditable::SetOperation => t!("result-edit-set-operation"),
        NotEditable::Derived => t!("result-edit-derived"),
        NotEditable::OriginsUnknown => t!("result-edit-origins-unknown"),
        NotEditable::NoTableColumns => t!("result-edit-no-table-columns"),
        NotEditable::SeveralTables => t!("result-edit-several-tables"),
        NotEditable::UnknownTable => t!("result-edit-unknown-table"),
        NotEditable::NoIdentity { table, reason } => {
            t!(
                "result-edit-no-identity",
                table = table.clone(),
                reason = reason.clone()
            )
        }
        NotEditable::MissingIdentity { columns } => {
            t!("result-edit-missing-identity", columns = columns.join(", "))
        }
    }
}

impl QueryTab {
    /// What can be decided without the server: the connection, the statement and the origins.
    pub(super) fn initial_edit_status(
        &self,
        rs: &ResultSet,
        sql: &str,
        cx: &gpui_kit::App,
    ) -> EditStatus {
        let info = self.conns.read(cx).session.info();
        if info.read_only {
            return EditStatus::ReadOnly(t!("result-edit-read-only-connection"));
        }
        let shape = saveslot_lang::query_shape(sql, saveslot_lang::sql_dialect(info.engine));
        if let Some(e) = NotEditable::of_statement(shape, info.capabilities) {
            return EditStatus::ReadOnly(reason_text(&e));
        }
        let origins: Vec<Option<ColumnOrigin>> =
            rs.columns.iter().map(|c| c.origin.clone()).collect();
        match origin_table(&origins) {
            Ok(_) => EditStatus::Checking,
            Err(e) => EditStatus::ReadOnly(reason_text(&e)),
        }
    }

    /// After a run: describe the origin table of every result still being checked, one after
    /// the other on the console's session.
    pub(super) fn check_editable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let session = match self.check_action.take() {
            Some(tag) => session.in_action(&tag),
            None => session,
        }
        .step(t!("step-check-editable"));
        let engine = self.conns.read(cx).session.info().engine;
        let todo: Vec<_> = self
            .results
            .iter()
            .filter_map(|r| match &r.body {
                ResultBody::Rows {
                    table,
                    sql,
                    edit: EditStatus::Checking,
                    ..
                } => {
                    let origins: Vec<Option<ColumnOrigin>> = table
                        .read(cx)
                        .delegate()
                        .result_set()
                        .columns
                        .iter()
                        .map(|c| c.origin.clone())
                        .collect();
                    Some((table.clone(), sql.clone(), origins))
                }
                _ => None,
            })
            .collect();
        if todo.is_empty() {
            return;
        }
        let database = self.database.clone();
        self.edit_check_task = Some(cx.spawn_in(window, async move |this, cx| {
            for (table, sql, origins) in todo {
                let shape = saveslot_lang::query_shape(&sql, saveslot_lang::sql_dialect(engine));
                let outcome: Result<ResultEditing, String> = async {
                    let target = origin_table(&origins).map_err(|e| reason_text(&e))?;
                    let (schema, name, info) = match target {
                        OriginTable::Oid(oid) => {
                            let info = session
                                .origin_table(oid)
                                .await
                                .map_err(|e| t!("result-edit-check-failed", error = e.to_string()))?
                                .ok_or_else(|| reason_text(&NotEditable::UnknownTable))?;
                            (info.schema.clone(), info.table.clone(), Some(info))
                        }
                        OriginTable::Named { schema, table } => (schema, table, None),
                    };
                    let desc = session
                        .describe_table(&database, &schema, &name)
                        .await
                        .map_err(|e| t!("result-edit-check-failed", error = e.to_string()))?;
                    let columns = origin_columns(&origins, info.as_ref());
                    let map = result_edit(shape, &columns, &desc).map_err(|e| reason_text(&e))?;
                    Ok(ResultEditing::new(map, desc))
                }
                .await;
                let gone = this
                    .update(cx, |q, cx| q.on_edit_checked(&table, outcome, cx))
                    .is_err();
                if gone {
                    return;
                }
            }
            this.update(cx, |q, _| q.edit_check_task = None).ok();
        }));
    }

    fn on_edit_checked(
        &mut self,
        table: &Entity<TableState<ResultSetDelegate>>,
        outcome: Result<ResultEditing, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = self.results.iter_mut().find_map(|r| match &mut r.body {
            ResultBody::Rows { table: t, edit, .. } if t == table => Some(edit),
            _ => None,
        }) else {
            return;
        };
        *edit = match outcome {
            Ok(editing) => {
                table.update(cx, |t, cx| {
                    t.delegate_mut().set_editing(Some(editing));
                    cx.notify();
                });
                EditStatus::Editable
            }
            Err(reason) => EditStatus::ReadOnly(reason),
        };
        cx.notify();
    }

    /// Unapplied changes across this console's results.
    pub fn pending_result_changes(&self, cx: &gpui_kit::App) -> usize {
        self.results
            .iter()
            .map(|r| match &r.body {
                ResultBody::Rows { table, .. } => table.read(cx).delegate().pending_count(),
                _ => 0,
            })
            .sum()
    }

    fn selected_editable(
        &self,
    ) -> Option<(usize, Entity<TableState<ResultSetDelegate>>, usize, usize)> {
        let (tab, r, c) = self.selected_cell?;
        match &self.results.get(tab)?.body {
            ResultBody::Rows {
                table,
                edit: EditStatus::Editable,
                ..
            } => Some((tab, table.clone(), r, c)),
            _ => None,
        }
    }

    /// Double-click or Edit cell: the value editor on an editable cell, the inspector otherwise.
    pub fn edit_result_cell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, table, row, col)) = self.selected_editable() else {
            return self.inspect_cell(window, cx);
        };
        let d = table.read(cx).delegate();
        let name = match d.editable_cell(row, col) {
            Ok(n) => n,
            Err(m) => return self.edit_refused(m, window, cx),
        };
        let ty = d
            .column_meta(col)
            .and_then(|m| m.type_name.clone())
            .unwrap_or_default();
        // A pending value is edited further; otherwise the loaded one.
        let value = d.raw(row, col).flatten();
        let kind = editor_kind(
            d.engine(),
            d.class(col),
            d.category(col),
            &ty,
            &[],
            value.as_deref(),
        );
        let on_save: SaveFn = Rc::new(move |input, w, cx| {
            table
                .update(cx, |t, tcx| {
                    let r = t.delegate_mut().set_input(row, col, input);
                    tcx.notify();
                    r
                })
                .unwrap_or_else(|m| {
                    notify(
                        w,
                        cx,
                        UiNotice::new(Severity::Warning, t!("result-edit-cannot-edit"), m),
                    )
                });
        });
        let title = t!("value-edit-title", column = name.clone());
        let editor = cx.new(|cx| ValueEditor::new(name, ty, kind, value, on_save, window, cx));
        window.open_dialog(cx, move |d, _, _| {
            d.title(title.clone()).width(px(760.)).child(editor.clone())
        });
        cx.notify();
    }

    fn edit_refused(&mut self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        notify(
            window,
            cx,
            UiNotice::new(Severity::Warning, t!("result-edit-cannot-edit"), message),
        );
    }

    /// Run `op` on the selected cell of an editable result.
    fn result_edit_op(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        op: impl FnOnce(&mut ResultSetDelegate, usize, usize) -> Result<(), String>,
    ) {
        let Some((_, table, row, col)) = self.selected_editable() else {
            return;
        };
        let r = table.update(cx, |t, tcx| {
            let r = op(t.delegate_mut(), row, col);
            tcx.notify();
            r
        });
        if let Err(m) = r {
            self.edit_refused(m, window, cx);
        }
        cx.notify();
    }

    pub fn set_result_null(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.result_edit_op(window, cx, |d, r, c| d.set_input(r, c, CellInput::Null));
    }

    pub fn revert_result_cell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.result_edit_op(window, cx, |d, r, c| {
            d.revert_cell(r, c);
            Ok(())
        });
    }

    pub fn delete_result_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.result_edit_op(window, cx, |d, r, _| d.toggle_delete(r));
    }

    pub fn discard_result_changes(&mut self, tab: usize, cx: &mut Context<Self>) {
        if let Some(ResultBody::Rows { table, .. }) = self.results.get(tab).map(|r| &r.body) {
            table.update(cx, |t, cx| {
                t.delegate_mut().discard_changes();
                cx.notify();
            });
            cx.notify();
        }
    }

    pub fn discard_all_result_changes(&mut self, cx: &mut Context<Self>) {
        for tab in 0..self.results.len() {
            self.discard_result_changes(tab, cx);
        }
    }

    fn result_plan(
        &self,
        table: &Entity<TableState<ResultSetDelegate>>,
        cx: &gpui_kit::App,
    ) -> Result<EditPlan, saveslot_core::PlanError> {
        let d = table.read(cx).delegate();
        let e = d.editing().ok_or(saveslot_core::PlanError::Empty)?;
        let info = self.conns.read(cx).session.info();
        saveslot_core::plan(
            &e.desc,
            &e.changes,
            PlanOptions {
                read_only: info.read_only,
                engine: info.engine,
            },
        )
    }

    /// Show what would be written and let the user apply it.
    pub fn review_result_changes(
        &mut self,
        tab: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ResultBody::Rows { table, .. }) = self.results.get(tab).map(|r| &r.body) else {
            return;
        };
        let table = table.clone();
        let plan = match self.result_plan(&table, cx) {
            Ok(p) => p,
            Err(e) => {
                return notify(
                    window,
                    cx,
                    UiNotice::new(Severity::Info, t!("result-edit-nothing"), e.to_string()),
                );
            }
        };
        let prod = self.conns.read(cx).profile.color == saveslot_core::EnvTag::Prod;
        let review = {
            let d = table.read(cx).delegate();
            let e = d
                .editing()
                .expect("a plan exists only for an editable result, so its editing state is set");
            let (desc, changes) = (e.desc.clone(), e.changes.clone());
            cx.new(|cx| ReviewDialog::new(&desc, &changes, &plan, prod, window, cx))
        };
        self.review_sub = Some(cx.subscribe_in(
            &review,
            window,
            move |this, _, ev: &ReviewEvent, window, cx| match ev {
                ReviewEvent::Apply => {
                    window.close_dialog(cx);
                    this.apply_result_changes(table.clone(), plan.clone(), window, cx);
                }
            },
        ));
        window.open_dialog(cx, move |d, _, _| {
            d.title("Review changes")
                .width(px(820.))
                .child(review.clone())
        });
    }

    /// Show "Changes applied" on the edit line while the saved animation plays, and a moment after.
    fn show_result_saved(&mut self, cx: &mut Context<Self>) {
        self.edit_saved_count += 1;
        let n = self.edit_saved_count;
        self.edit_saved = Some(n);
        let shown = crate::anim::Art::Saved.intro_duration() + Duration::from_millis(1200);
        self.edit_saved_clear = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(shown).await;
            this.update(cx, |q, cx| {
                if q.edit_saved == Some(n) {
                    q.edit_saved = None;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Apply in one transaction on the console's session, then run the query again.
    pub(super) fn apply_result_changes(
        &mut self,
        table: Entity<TableState<ResultSetDelegate>>,
        plan: EditPlan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session.clone() else {
            return;
        };
        if self.run.is_some() || self.edit_apply_task.is_some() {
            return notify(
                window,
                cx,
                UiNotice::new(
                    Severity::Info,
                    t!("result-edit-nothing"),
                    t!("result-edit-running"),
                ),
            );
        }
        // The session's live status: another console may share it.
        if session.tx_status().is_open() || self.tx.is_open() {
            return notify(
                window,
                cx,
                UiNotice::new(
                    Severity::Warning,
                    t!("result-edit-tx-open-title"),
                    t!("result-edit-tx-open"),
                ),
            );
        }
        let sql = self.results.iter().find_map(|r| match &r.body {
            ResultBody::Rows { table: t, sql, .. } if *t == table => Some(sql.clone()),
            _ => None,
        });
        let max_rows = self.max_rows;
        // The apply and the re-run that shows its result are one action (ADR-080).
        let tag = ActionTag::new(t!("action-apply-results"));
        let session = session.in_action(&tag);
        self.check_action = Some(tag);
        self.edit_apply_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = session.apply(plan.clone(), ApplyOptions::default()).await;
            let rerun = match (&res, sql) {
                (Ok(_), Some(sql)) => Some(
                    session
                        .step(t!("step-rerun"))
                        .execute(
                            &sql,
                            ExecOptions {
                                max_rows: Some(max_rows),
                                statement_timeout: None,
                            },
                        )
                        .await,
                ),
                _ => None,
            };
            this.update_in(cx, |q, window, cx| {
                q.on_result_applied(table, plan, res, rerun, window, cx)
            })
            .ok();
        }));
        cx.notify();
    }

    fn on_result_applied(
        &mut self,
        table: Entity<TableState<ResultSetDelegate>>,
        plan: EditPlan,
        res: Result<ApplyOutcome, ApplyError>,
        rerun: Option<Result<ExecResult, saveslot_core::CoreError>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit_apply_task = None;
        if let Some(s) = &self.session {
            self.tx = s.tx_status();
        }
        match res {
            Ok(out) => {
                self.record_result_apply(&plan, cx);
                self.show_result_saved(cx);
                table.update(cx, |t, cx| {
                    t.delegate_mut().discard_changes();
                    cx.notify();
                });
                notify(
                    window,
                    cx,
                    UiNotice::new(
                        Severity::Success,
                        t!("result-edit-applied"),
                        t!("result-edit-applied-body", count = out.statements),
                    ),
                );
                match rerun.map(|r| r.map(|r| r.outcome)) {
                    Some(Ok(StatementOutcome::Rows(rs))) => {
                        self.replace_result_rows(&table, rs, window, cx)
                    }
                    Some(Ok(StatementOutcome::Error(e))) => {
                        self.log(true, t!("result-edit-rerun-failed", error = e.message))
                    }
                    Some(Err(e)) => {
                        self.log(true, t!("result-edit-rerun-failed", error = e.to_string()))
                    }
                    _ => {}
                }
            }
            Err(e) => self.report_result_apply_error(&table, e, window, cx),
        }
        cx.notify();
    }

    /// The re-run's rows replace the result's; its editability is checked again.
    fn replace_result_rows(
        &mut self,
        table: &Entity<TableState<ResultSetDelegate>>,
        rs: Arc<ResultSet>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let engine = self.conns.read(cx).session.info().engine;
        let Some(ix) = self
            .results
            .iter()
            .position(|r| matches!(&r.body, ResultBody::Rows { table: t, .. } if t == table))
        else {
            return;
        };
        let ResultBody::Rows { sql, .. } = &self.results[ix].body else {
            return;
        };
        let status = self.initial_edit_status(&rs, &sql.clone(), cx);
        let count = rs.rows.len();
        let trunc = rs.truncated;
        table.update(cx, |t, cx| {
            *t.delegate_mut() = ResultSetDelegate::new(rs, saveslot_core::dialect_for(engine));
            t.refresh(cx);
            cx.notify();
        });
        let rs = table.read(cx).delegate().result_set().clone();
        if let ResultBody::Rows {
            edit,
            rows,
            truncated,
            chart,
            mappable,
            geo,
            ..
        } = &mut self.results[ix].body
        {
            *edit = status;
            *rows = count;
            *truncated = trunc;
            let dialect = saveslot_core::dialect_for(engine);
            *mappable = crate::geo::mappable(&rs, dialect);
            if let Some(geo) = geo {
                geo.update(cx, |g, cx| g.set_rows(dialect, window, cx));
            }
            if let Some(chart) = chart {
                chart.update(cx, |c, cx| c.set_rows(rs, dialect, window, cx));
            }
        }
        if self.selected_cell.is_some_and(|(t, ..)| t == ix) {
            self.selected_cell = None;
        }
        self.check_editable(window, cx);
    }

    fn report_result_apply_error(
        &mut self,
        table: &Entity<TableState<ResultSetDelegate>>,
        e: ApplyError,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (title, msg, origin) = match &e {
            ApplyError::Conflict { origin } => ("Conflict".to_owned(), "This row changed (or was deleted) since it was loaded. Nothing was applied: run the query again and edit again.".to_owned(), Some(origin.clone())),
            ApplyError::Db { origin, error } => ("Change rejected".to_owned(), format!("{} (SQLSTATE {})", error.message, error.sqlstate), origin.clone()),
            ApplyError::Ambiguous(m) => ("Result unknown".to_owned(), format!("The connection failed around COMMIT: the changes may or may not have been applied ({m}). Run the query again and check before trying again."), None),
            ApplyError::RetriesExhausted { attempts } => ("Too much contention".to_owned(), format!("The transaction kept being rolled back by the server ({attempts} attempts). Nothing was applied."), None),
            ApplyError::ReadOnly => ("Read-only".to_owned(), "This connection is read-only.".to_owned(), None),
            ApplyError::Session(m) => ("Connection problem".to_owned(), m.clone(), None),
        };
        if let Some(o) = origin {
            table.update(cx, |t, cx| {
                if let Some(e) = t.delegate_mut().editing_mut() {
                    e.errors.insert(o, msg.clone().into());
                }
                cx.notify();
            });
        }
        notify(window, cx, UiNotice::new(Severity::Error, title, msg));
    }

    fn record_result_apply(&self, plan: &EditPlan, cx: &mut Context<Self>) {
        let st = cx.global::<AppState>();
        let profile = self.conns.read(cx).profile.id.to_string();
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        for s in &plan.statements {
            let _ = st.history.append(HistoryEntry {
                ts,
                profile_id: profile.clone(),
                database: self.database.clone(),
                sql: s.sql.clone(),
                duration_ms: 0,
                outcome: "ok".into(),
                rows: Some(1),
                truncated: false,
            });
        }
    }

    /// The line above an editable or read-only result.
    pub(super) fn render_edit_banner(
        &self,
        tab: usize,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        let ResultBody::Rows { table, edit, .. } = &self.results.get(tab)?.body else {
            return None;
        };
        let muted = cx.theme().muted_foreground;
        let row = h_flex()
            .flex_shrink_0()
            .gap(ui::space::SM)
            .px(ui::space::MD)
            .py(ui::space::XS)
            .text_size(ui::text::SM)
            .text_color(muted);
        Some(match edit {
            EditStatus::Checking => row.child(t!("result-edit-checking")).into_any_element(),
            EditStatus::ReadOnly(reason) => row
                .child(Icon::new(IconName::Info).size_3())
                .child(t!("result-edit-read-only", reason = reason.clone()))
                .into_any_element(),
            EditStatus::Editable => {
                let d = table.read(cx).delegate();
                let e = d.editing()?;
                let pending = d.pending_count();
                let key = e
                    .desc
                    .row_identity
                    .columns()
                    .map(|c| c.join(", "))
                    .unwrap_or_default();
                let name = format!("{}.{}", e.desc.object.schema, e.desc.object.name);
                row.child(Icon::new(IconName::Pencil).size_3())
                    .child(t!("result-edit-editable", table = name, key = key))
                    .child(ui::spacer())
                    .when(self.edit_apply_task.is_some(), |r| {
                        r.child(crate::anim::art(
                            ("result-saving-art", tab),
                            crate::anim::Art::Saving,
                            1,
                        ))
                        .child(t!("data-applying"))
                    })
                    .when_some(
                        self.edit_saved.filter(|_| self.edit_apply_task.is_none()),
                        |r, n| {
                            r.child(crate::anim::art(
                                ("result-saved-art", n),
                                crate::anim::Art::Saved,
                                1,
                            ))
                            .child(t!("data-applied"))
                        },
                    )
                    .when(pending > 0, |r| {
                        r.child(
                            div()
                                .text_color(cx.theme().warning)
                                .child(t!("result-edit-pending", count = pending)),
                        )
                        .child(
                            Button::new(("result-edit-discard", tab))
                                .xsmall()
                                .map(|b| ui::label_font(b, cx))
                                .label(t!("result-edit-discard"))
                                .with_variant(crate::ui::destructive(cx))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.discard_result_changes(tab, cx)
                                })),
                        )
                        .child(
                            Button::new(("result-edit-review", tab))
                                .xsmall()
                                .primary()
                                .map(|b| ui::label_font(b, cx))
                                .label(t!("result-edit-review"))
                                .disabled(self.edit_apply_task.is_some())
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.review_result_changes(tab, w, cx)
                                })),
                        )
                    })
                    .into_any_element()
            }
        })
    }

    #[cfg(test)]
    pub fn edit_status_for_test(&self, tab: usize) -> Option<EditStatus> {
        match &self.results.get(tab)?.body {
            ResultBody::Rows { edit, .. } => Some(edit.clone()),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn result_table_for_test(
        &self,
        tab: usize,
    ) -> Option<Entity<TableState<ResultSetDelegate>>> {
        match &self.results.get(tab)?.body {
            ResultBody::Rows { table, .. } => Some(table.clone()),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn select_cell_for_test(&mut self, tab: usize, row: usize, col: usize) {
        self.selected_cell = Some((tab, row, col));
    }

    #[cfg(test)]
    pub fn apply_result_for_test(
        &mut self,
        tab: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ResultBody::Rows { table, .. }) = self.results.get(tab).map(|r| &r.body) else {
            return;
        };
        let table = table.clone();
        match self.result_plan(&table, cx) {
            Ok(plan) => self.apply_result_changes(table, plan, window, cx),
            Err(e) => panic!("no plan: {e}"),
        }
    }

    #[cfg(test)]
    pub fn edit_busy_for_test(&self) -> bool {
        self.edit_check_task.is_some() || self.edit_apply_task.is_some()
    }
}
