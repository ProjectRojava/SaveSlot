//! Explain and Explain Analyze in the console (Phase 15k, ADR-075): the plan as a tree with
//! advice, and the wrapping that lets `EXPLAIN ANALYZE` of a write leave the data alone.

use crate::i18n::t;
use saveslot_core::timing::ActionTag;
use std::collections::HashMap;

use saveslot_core::plan::{self, Advice, ExplainPlan, Plan};
use saveslot_core::{Capabilities, EngineKind, EnvTag, ExecOptions, GuardClass};

use super::*;

/// What the Plan panel shows.
pub(super) struct PlanState {
    pub plan: Plan,
    pub advice: Vec<Advice>,
    /// A write was run and rolled back to get these numbers.
    pub wrapped: bool,
    pub note: Option<String>,
    pub selected: Option<usize>,
    pub mode: PlanMode,
    /// The previous plan of the same statement, for Compare (kept in memory only).
    pub previous: Option<Plan>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanMode {
    Tree,
    Diagram,
    Flame,
    Compare,
}

impl PlanMode {
    const ALL: [(PlanMode, &'static str); 4] = [
        (PlanMode::Tree, "Tree"),
        (PlanMode::Diagram, "Diagram"),
        (PlanMode::Flame, "Flame graph"),
        (PlanMode::Compare, "Compare with previous run"),
    ];
}

/// The plan per statement text, kept in memory only (ADR-075 §4; compare in 15l).
pub(super) type LastPlans = HashMap<String, Plan>;

/// Rows of an `EXPLAIN` result as the engine's plan.
fn plan_from(engine: EngineKind, rs: &saveslot_core::ResultSet) -> Plan {
    let rows: Vec<Vec<Option<&str>>> = rs
        .rows
        .iter()
        .map(|r| r.iter().map(|c| c.as_str()).collect())
        .collect();
    plan::parse_rows(engine, &rows)
}

impl QueryTab {
    /// Explain the statement at the caret (or the selection).
    pub fn explain(&mut self, analyze: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.run.is_some() || self.explaining || self.refuse_elsewhere(window, cx) {
            return;
        }
        if self.schema_to_set(cx).is_some() {
            return self.with_schema_set(window, cx, move |this, window, cx| {
                this.explain(analyze, window, cx)
            });
        }
        let Some((sql, _)) = self
            .statements_for(RunScope::Statement, cx)
            .into_iter()
            .next()
        else {
            notify(
                window,
                cx,
                UiNotice::new(
                    Severity::Info,
                    "Nothing to explain",
                    "Put the caret in a statement.",
                ),
            );
            return;
        };
        let dialect = saveslot_lang::sql_dialect(self.conns.read(cx).session.info().engine);
        let guarded = saveslot_lang::guard_statement(&sql, dialect);
        let session = self
            .session
            .clone()
            .unwrap_or_else(|| self.conns.read(cx).session.clone());
        // Where tables have a storage engine, running a write to measure it is only safe when
        // every table it names can undo it: ask the server first.
        let writes = matches!(
            guarded.guard,
            GuardClass::WriteBounded | GuardClass::WriteUnbounded
        );
        if analyze
            && writes
            && session
                .info()
                .capabilities
                .contains(Capabilities::TABLE_OPTIONS)
        {
            let tables: Vec<(Option<String>, String)> = guarded
                .targets
                .iter()
                .map(|t| {
                    (
                        t.schema.as_ref().map(|s| s.text.clone()),
                        t.name.text.clone(),
                    )
                })
                .collect();
            let asked = plan::transactional_check_sql(&tables);
            let named = tables.len();
            self.explaining = true;
            self.explain_task = Some(cx.spawn_in(window, async move |this, cx| {
                let transactional = match asked {
                    Some((check, params)) => {
                        session.query_params(&check, params).await.is_ok_and(|rs| {
                            rs.rows.len() == named
                                && rs
                                    .rows
                                    .iter()
                                    .all(|r| r.first().and_then(|c| c.as_str()) == Some("1"))
                        })
                    }
                    // A write that names no table cannot be checked.
                    None => false,
                };
                this.update_in(cx, |t, w, cx| {
                    t.explaining = false;
                    t.explain_checked(sql, analyze, transactional, w, cx);
                })
                .ok();
            }));
            return;
        }
        self.explain_checked(sql, analyze, true, window, cx);
    }

    /// Explain `sql`, knowing whether the tables it writes can undo the write.
    fn explain_checked(
        &mut self,
        sql: String,
        analyze: bool,
        transactional: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (info, read_only, env) = {
            let c = self.conns.read(cx);
            (c.session.info(), c.profile.read_only, c.profile.color)
        };
        let engine = info.engine;
        let dialect = saveslot_lang::sql_dialect(engine);
        let guarded = saveslot_lang::guard_statement(&sql, dialect);
        let session = self
            .session
            .clone()
            .unwrap_or_else(|| self.conns.read(cx).session.clone());
        let request = plan::explain_request(
            &sql,
            guarded.guard,
            analyze,
            &plan::ExplainOn {
                engine,
                caps: engine.capabilities(),
                server_version: &info.server_version,
                in_transaction: session.tx_status().is_open(),
                read_only,
                transactional,
            },
        );
        let request = match request {
            Ok(r) => r,
            Err(why) => {
                self.log(true, format!("Explain: {why}"));
                self.show_panel(editing::Panel::Output, cx);
                return;
            }
        };
        if request.wrapped && env == EnvTag::Prod {
            let me = cx.entity();
            window.open_alert_dialog(cx, move |alert, _, _| {
                let (me, sql, request) = (me.clone(), sql.clone(), request.clone());
                alert
                    .title("Run this statement to explain it?")
                    .description("EXPLAIN ANALYZE runs the statement on a production connection and then rolls it back. Sequence values and effects outside the database are not undone.")
                    .ok_text("Explain analyze")
                    .show_cancel(true)
                    .on_ok(move |_, w, cx| {
                        let (me, sql, request) = (me.clone(), sql.clone(), request.clone());
                        me.update(cx, |t, cx| t.run_explain(sql, request, w, cx));
                        true
                    })
            });
            return;
        }
        self.run_explain(sql, request, window, cx);
    }

    fn run_explain(
        &mut self,
        statement: String,
        request: ExplainPlan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.explaining = true;
        let session = self
            .session
            .clone()
            .unwrap_or_else(|| self.conns.read(cx).session.clone())
            .in_action(&ActionTag::new(t!("action-explain")));
        let engine = self.conns.read(cx).session.info().engine;
        let began = std::time::Instant::now();
        self.explain_task = Some(cx.spawn_in(window, async move |this, cx| {
            let mut failure: Option<String> = None;
            for sql in &request.before {
                if let Err(e) = session.execute(sql, ExecOptions::default()).await {
                    failure = Some(e.to_string());
                    break;
                }
            }
            let mut result = None;
            if failure.is_none() {
                match session.query(&request.explain, 10_000).await {
                    Ok(rs) => result = Some(rs),
                    Err(e) => failure = Some(e.to_string()),
                }
            }
            // Undo the wrapping whatever happened: a failed EXPLAIN leaves the transaction aborted.
            let mut undo_failed = None;
            if request.wrapped || !request.after.is_empty() {
                for sql in &request.after {
                    if let Err(e) = session.execute(sql, ExecOptions::default()).await {
                        undo_failed = Some(e.to_string());
                    }
                }
            }
            this.update_in(cx, |t, w, cx| {
                t.explaining = false;
                // The statement as explained: parameters stay as the placeholders they were.
                let ok = failure.is_none() && result.is_some();
                t.record_history(
                    &request.explain,
                    began.elapsed().as_millis() as u64,
                    if ok { "ok" } else { "error" },
                    None,
                    false,
                    cx,
                );
                if let Some(e) = undo_failed {
                    t.log(true, format!("Explain: could not undo the wrapping ({e}). Nothing was committed by SaveSlot; check the transaction state."));
                }
                match (result, failure) {
                    (Some(rs), None) => {
                        let plan = plan_from(engine, &rs);
                        let previous = t.last_plans.insert(statement.clone(), plan.clone());
                        t.plan = Some(PlanState {
                            advice: plan::advise(&plan),
                            plan,
                            wrapped: request.wrapped,
                            note: request.note.clone(),
                            selected: Some(0),
                            mode: PlanMode::Tree,
                            previous,
                        });
                        t.show_panel(editing::Panel::Plan, cx);
                    }
                    (_, failure) => {
                        t.log(true, format!("Explain failed: {}", failure.unwrap_or_default()));
                        t.show_panel(editing::Panel::Output, cx);
                    }
                }
                let _ = w;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub(super) fn render_plan(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let Some(state) = &self.plan else {
            return editing::panel_note(
                IconName::ListTree,
                "Explain a statement to see its plan here.".into(),
                cx,
            );
        };
        let (muted, hover, active, warn) = (
            cx.theme().muted_foreground,
            cx.theme().list_hover,
            cx.theme().list_active,
            cx.theme().warning,
        );
        let nodes = state.plan.nodes();
        let kids = state.plan.child_ids();
        // Depth per node from the pre-order child lists.
        let mut depth = vec![0usize; nodes.len()];
        for (i, c) in kids.iter().enumerate() {
            for &k in c {
                depth[k] = depth[i] + 1;
            }
        }
        let fmt = |v: Option<f64>| {
            v.map_or("–".to_owned(), |v| {
                if v.fract() == 0.0 {
                    format!("{v:.0}")
                } else {
                    format!("{v:.1}")
                }
            })
        };
        let ms = |v: Option<f64>| v.map_or("–".to_owned(), |v| format!("{v:.2}"));
        let mut header = Vec::new();
        if let Some(p) = state.plan.planning_ms {
            header.push(format!("planning {p:.2} ms"));
        }
        if let Some(e) = state.plan.execution_ms {
            header.push(format!("execution {e:.2} ms"));
        }
        if !state.plan.analyzed {
            header.push("estimates only: the statement was not run".into());
        }
        match state.mode {
            PlanMode::Tree => {}
            PlanMode::Diagram => {
                return self.render_plan_with(self.render_diagram(state, cx), state, cx);
            }
            PlanMode::Flame => {
                return self.render_plan_with(self.render_flame(state, cx), state, cx);
            }
            PlanMode::Compare => {
                return self.render_plan_with(self.render_compare(state, cx), state, cx);
            }
        }
        let mut column = v_flex()
            .id("plan")
            .overflow_y_scroll()
            .size_full()
            .p(ui::space::SM)
            .gap(px(2.));
        column = column.child(self.plan_toolbar(state, header.join(" · "), cx));
        if state.wrapped {
            column = column.child(
                div()
                    .text_size(ui::text::MD)
                    .text_color(warn)
                    .child("Executed and rolled back. A rollback does not undo sequence values or effects outside the database."),
            );
        }
        if let Some(note) = &state.note {
            column = column.child(
                div()
                    .text_size(ui::text::MD)
                    .text_color(muted)
                    .child(note.clone()),
            );
        }
        for a in &state.advice {
            let node = a.node;
            column = column.child(
                h_flex()
                    .id(("plan-advice", node))
                    .gap(ui::space::SM)
                    .text_size(ui::text::MD)
                    .cursor_pointer()
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .size_3p5()
                            .text_color(warn),
                    )
                    .child(format!("{}: {}", a.rule, a.message))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(p) = this.plan.as_mut() {
                            p.selected = Some(node);
                        }
                        cx.notify();
                    })),
            );
        }
        column = column.child(
            h_flex()
                .text_size(ui::text::SM)
                .text_color(muted)
                .gap(ui::space::SM)
                .child(div().flex_1().child("Operation"))
                .child(div().w(px(70.)).child("Est. rows"))
                .child(div().w(px(70.)).child("Rows"))
                .child(div().w(px(50.)).child("Off by"))
                .child(div().w(px(50.)).child("Loops"))
                .child(div().w(px(70.)).child("Self ms"))
                .child(div().w(px(70.)).child("Total ms")),
        );
        for (i, n) in nodes.iter().enumerate() {
            let share = state.plan.share(i).unwrap_or(0.0);
            let label = {
                let mut s = n.op.clone();
                if let Some(r) = &n.relation {
                    s.push_str(&format!(" on {r}"));
                }
                if let Some(ix) = &n.index {
                    s.push_str(&format!(" using {ix}"));
                }
                s
            };
            let off = n
                .misestimate()
                .filter(|r| *r >= 2.0)
                .map(|r| format!("{r:.0}x"));
            column = column.child(
                h_flex()
                    .id(("plan-node", i))
                    .gap(ui::space::SM)
                    .h(px(24.))
                    .text_size(ui::text::MD)
                    .cursor_pointer()
                    .hover(|s| s.bg(hover))
                    .when(state.selected == Some(i), |r| r.bg(active))
                    .when(share >= 0.3, |r| r.text_color(warn))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(p) = this.plan.as_mut() {
                            p.selected = Some(i);
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .pl(px(12. * depth[i] as f32))
                            .child(label),
                    )
                    .child(div().w(px(70.)).child(fmt(n.est_rows)))
                    .child(div().w(px(70.)).child(fmt(n.actual_rows)))
                    .child(div().w(px(50.)).child(off.unwrap_or_default()))
                    .child(div().w(px(50.)).child(fmt(n.loops)))
                    .child(div().w(px(70.)).child(ms(n.self_ms())))
                    .child(div().w(px(70.)).child(ms(n.total_ms()))),
            );
        }
        if let Some(n) = state.selected.and_then(|i| nodes.get(i)) {
            let mut details = n
                .extra
                .iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect::<Vec<_>>();
            if let Some(b) = n.buffers {
                details.insert(
                    0,
                    format!(
                        "buffers: hit {} read {} written {}",
                        b.hit, b.read, b.written
                    ),
                );
            }
            column = column.child(
                v_flex()
                    .mt(ui::space::SM)
                    .pt(ui::space::SM)
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .text_size(ui::text::SM)
                    .text_color(muted)
                    .children(details.into_iter().map(|d| div().child(d))),
            );
        }
        column.into_any_element()
    }

    fn plan_toolbar(
        &self,
        state: &PlanState,
        header: String,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let muted = cx.theme().muted_foreground;
        h_flex()
            .gap(ui::space::SM)
            .items_center()
            .flex_wrap()
            .children(PlanMode::ALL.iter().map(|&(mode, label)| {
                let mut b = Button::new(("plan-mode", mode as usize))
                    .small()
                    .label(label)
                    .disabled(mode == PlanMode::Compare && state.previous.is_none());
                if state.mode == mode {
                    b = b.primary();
                }
                b.on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = this.plan.as_mut() {
                        p.mode = mode;
                    }
                    cx.notify();
                }))
            }))
            .child(
                div()
                    .flex_1()
                    .text_size(ui::text::MD)
                    .text_color(muted)
                    .child(header),
            )
            .child(
                Button::new("plan-copy")
                    .small()
                    .label("Copy plan text")
                    .on_click(cx.listener(|this, _, _, cx| this.copy_plan_text(cx))),
            )
            .children(
                self.conns
                    .read(cx)
                    .session
                    .info()
                    .capabilities
                    .contains(saveslot_core::Capabilities::DISTSQL_PLAN)
                    .then(|| {
                        Button::new("plan-distsql")
                            .small()
                            .label("Copy DistSQL link")
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.copy_distsql_link(window, cx)
                                }),
                            )
                    }),
            )
            .child(
                Button::new("plan-save")
                    .small()
                    .label("Save plan…")
                    .on_click(cx.listener(|this, _, _, cx| this.save_plan(cx))),
            )
    }

    /// A view of the plan under the same toolbar.
    fn render_plan_with(
        &self,
        body: gpui_kit::AnyElement,
        state: &PlanState,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let header = state
            .plan
            .execution_ms
            .map(|e| format!("execution {e:.2} ms"))
            .unwrap_or_default();
        v_flex()
            .size_full()
            .p(ui::space::SM)
            .gap(ui::space::SM)
            .child(self.plan_toolbar(state, header, cx))
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    fn node_label(n: &plan::PlanNode) -> String {
        match &n.relation {
            Some(r) => format!("{} on {r}", n.op),
            None => n.op.clone(),
        }
    }

    /// Top-down boxes, colour by self time; scrolls in both directions.
    fn render_diagram(&self, state: &PlanState, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let (border, warn, bg, active) = (
            cx.theme().border,
            cx.theme().warning,
            cx.theme().secondary,
            cx.theme().list_active,
        );
        let placed = plan::tree_layout(&state.plan);
        let nodes = state.plan.nodes();
        let kids = state.plan.child_ids();
        let (bw, bh, gx, gy) = (170.0f32, 54.0f32, 16.0f32, 34.0f32);
        let width = placed.iter().map(|p| p.x).fold(0.0, f64::max) as f32 * (bw + gx) + bw;
        let height = placed.iter().map(|p| p.y).max().unwrap_or(0) as f32 * (bh + gy) + bh;
        let mut canvas = div().relative().w(px(width + 8.0)).h(px(height + 8.0));
        for (i, n) in nodes.iter().enumerate() {
            let at = placed[i];
            let (x, y) = (at.x as f32 * (bw + gx), at.y as f32 * (bh + gy));
            // A line from the middle of the bottom edge to each child's top.
            for &k in &kids[i] {
                let (cx_, cy) = (
                    placed[k].x as f32 * (bw + gx) + bw / 2.0,
                    placed[k].y as f32 * (bh + gy),
                );
                let (px_, py) = (x + bw / 2.0, y + bh);
                let thick = n
                    .actual_rows
                    .or(n.est_rows)
                    .map_or(1.0, |r| (r.max(1.0).log10() as f32 / 2.0).clamp(1.0, 5.0));
                canvas = canvas
                    .child(
                        div()
                            .absolute()
                            .left(px(px_.min(cx_)))
                            .top(px(py + (cy - py) / 2.0))
                            .w(px((cx_ - px_).abs().max(thick)))
                            .h(px(thick))
                            .bg(border),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(px_))
                            .top(px(py))
                            .w(px(thick))
                            .h(px((cy - py) / 2.0 + thick))
                            .bg(border),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(cx_))
                            .top(px(py + (cy - py) / 2.0))
                            .w(px(thick))
                            .h(px((cy - py) / 2.0))
                            .bg(border),
                    );
            }
            let hot = state.plan.share(i).unwrap_or(0.0);
            canvas = canvas.child(
                v_flex()
                    .id(("plan-box", i))
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(bw))
                    .h(px(bh))
                    .px(px(6.))
                    .border_1()
                    .border_color(if state.selected == Some(i) {
                        active
                    } else {
                        border
                    })
                    .rounded(px(4.))
                    .bg(if hot >= 0.3 {
                        crate::theme::tint(warn, 0.35, cx)
                    } else {
                        bg
                    })
                    .text_size(ui::text::SM)
                    .cursor_pointer()
                    .overflow_hidden()
                    .child(div().truncate().child(Self::node_label(n)))
                    .child(div().truncate().child(format!(
                            "{} rows · self {} ms",
                            n.actual_rows
                                .or(n.est_rows)
                                .map_or("–".into(), |r| format!("{r:.0}")),
                            n.self_ms().map_or("–".into(), |s| format!("{s:.2}"))
                        )))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(p) = this.plan.as_mut() {
                            p.selected = Some(i);
                        }
                        cx.notify();
                    })),
            );
        }
        div()
            .id("plan-diagram")
            .size_full()
            .overflow_scroll()
            .child(canvas)
            .into_any_element()
    }

    /// Width by total time; click a bar to select it, and its details show under the graph.
    fn render_flame(&self, state: &PlanState, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let (border, warn, bg, active, muted) = (
            cx.theme().border,
            cx.theme().warning,
            cx.theme().secondary,
            cx.theme().list_active,
            cx.theme().muted_foreground,
        );
        let bars = plan::flame(&state.plan);
        if bars.is_empty() {
            return editing::panel_note(
                IconName::ListTree,
                "This plan has no timings or costs to draw.".into(),
                cx,
            );
        }
        let nodes = state.plan.nodes();
        let depth = bars.iter().map(|b| b.depth).max().unwrap_or(0);
        let mut canvas = div().relative().w_full().h(px((depth as f32 + 1.0) * 26.0));
        for b in &bars {
            let n = nodes[b.id];
            canvas = canvas.child(
                div()
                    .id(("plan-flame", b.id))
                    .absolute()
                    .top(px(b.depth as f32 * 26.0))
                    .left(gpui_kit::relative(b.from as f32))
                    .w(gpui_kit::relative((b.to - b.from).max(0.0) as f32))
                    .h(px(24.))
                    .border_1()
                    .border_color(if state.selected == Some(b.id) {
                        active
                    } else {
                        border
                    })
                    .bg(if b.self_share >= 0.3 {
                        crate::theme::tint(warn, 0.45, cx)
                    } else {
                        bg
                    })
                    .text_size(ui::text::SM)
                    .overflow_hidden()
                    .cursor_pointer()
                    .child(div().px(px(4.)).truncate().child(format!(
                        "{} · self {:.0}%",
                        Self::node_label(n),
                        b.self_share * 100.0
                    )))
                    .on_click({
                        let id = b.id;
                        cx.listener(move |this, _, _, cx| {
                            if let Some(p) = this.plan.as_mut() {
                                p.selected = Some(id);
                            }
                            cx.notify();
                        })
                    }),
            );
        }
        let detail = state.selected.and_then(|i| nodes.get(i)).map(|n| {
            format!(
                "{} · total {} ms · self {} ms",
                Self::node_label(n),
                n.total_ms().map_or("–".into(), |v| format!("{v:.2}")),
                n.self_ms().map_or("–".into(), |v| format!("{v:.2}"))
            )
        });
        v_flex()
            .size_full()
            .gap(ui::space::SM)
            .child(canvas)
            .child(
                div()
                    .text_size(ui::text::MD)
                    .text_color(muted)
                    .child(detail.unwrap_or_default()),
            )
            .into_any_element()
    }

    /// Matched nodes with their deltas, then what was added and removed.
    fn render_compare(&self, state: &PlanState, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let (muted, warn) = (cx.theme().muted_foreground, cx.theme().warning);
        let Some(prev) = &state.previous else {
            return editing::panel_note(
                IconName::ListTree,
                "Run this statement a second time to compare it with the first.".into(),
                cx,
            );
        };
        let (na, nb) = (prev.nodes(), state.plan.nodes());
        let signed =
            |v: Option<f64>, unit: &str| v.map_or("–".to_owned(), |v| format!("{v:+.2}{unit}"));
        let mut column = v_flex()
            .id("plan-compare")
            .overflow_y_scroll()
            .size_full()
            .gap(px(2.));
        column = column.child(
            div()
                .text_size(ui::text::MD)
                .text_color(muted)
                .child(format!(
                    "Previous run: {} · this run: {}",
                    prev.execution_ms
                        .map_or("not analysed".into(), |e| format!("{e:.2} ms")),
                    state
                        .plan
                        .execution_ms
                        .map_or("not analysed".into(), |e| format!("{e:.2} ms")),
                )),
        );
        for d in plan::compare(prev, &state.plan) {
            let (label, tag) = match (d.a, d.b) {
                (Some(_), Some(b)) => (Self::node_label(nb[b]), "matched"),
                (None, Some(b)) => (Self::node_label(nb[b]), "added"),
                (Some(a), None) => (Self::node_label(na[a]), "removed"),
                (None, None) => continue,
            };
            let changed = tag != "matched"
                || d.rows.is_some_and(|r| r != 0.0)
                || d.total_ms.is_some_and(|t| t.abs() > 0.05);
            column = column.child(
                h_flex()
                    .gap(ui::space::SM)
                    .h(px(24.))
                    .text_size(ui::text::MD)
                    .when(changed, |r| r.text_color(warn))
                    .child(div().w(px(70.)).child(tag))
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(
                        div()
                            .w(px(110.))
                            .child(format!("rows {}", signed(d.rows, ""))),
                    )
                    .child(
                        div()
                            .w(px(110.))
                            .child(format!("self {}", signed(d.self_ms, " ms"))),
                    )
                    .child(
                        div()
                            .w(px(110.))
                            .child(format!("total {}", signed(d.total_ms, " ms"))),
                    ),
            );
        }
        column.into_any_element()
    }

    /// Asks CockroachDB for `EXPLAIN (DISTSQL)` of the statement at the caret and copies the link
    /// it returns. The link opens a page on an external site that draws the plan, so it is only
    /// copied: SaveSlot never fetches or opens it, and the statement itself is not run.
    pub fn copy_distsql_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((sql, _)) = self
            .statements_for(RunScope::Statement, cx)
            .into_iter()
            .next()
        else {
            return;
        };
        let dialect = self.conns.read(cx).session.info().sql_dialect();
        let class = saveslot_lang::guard_statement(&sql, dialect).guard;
        let request = match saveslot_core::plan::distsql_request(&sql, class) {
            Ok(r) => r,
            Err(why) => {
                self.log(true, format!("DistSQL: {why}"));
                self.show_panel(editing::Panel::Output, cx);
                return;
            }
        };
        let session = self
            .session
            .clone()
            .unwrap_or_else(|| self.conns.read(cx).session.clone())
            .in_action(&ActionTag::new(t!("action-distsql")));
        let _ = window;
        cx.spawn(async move |this, cx| {
            let found = session.query(&request, 100).await;
            this.update(cx, |t, cx| {
                match found.map(|rs| saveslot_core::plan::distsql_url(&rs)) {
                    Ok(Some(url)) => {
                        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(url));
                        t.log(false, "DistSQL link copied. It opens a page on an external site that draws the plan; paste it into a browser only if you want that.".to_owned());
                    }
                    Ok(None) => t.log(true, "DistSQL: the server returned no link.".to_owned()),
                    Err(e) => t.log(true, format!("DistSQL failed: {e}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Writes the server's own text of the plan where the user chooses: an explicit save, since a
    /// plan can hold bound values.
    pub fn save_plan(&mut self, cx: &mut Context<Self>) {
        let Some(raw) = self.plan.as_ref().map(|p| p.plan.raw.clone()) else {
            return;
        };
        let asked = cx.prompt_for_new_path(&saveslot_store::default_export_dir(), Some("plan.txt"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = asked.await else {
                return;
            };
            let written = cx
                .background_spawn(async move { std::fs::write(&path, raw).map(|()| path) })
                .await;
            this.update(cx, |t, cx| {
                match written {
                    Ok(path) => t.log(false, format!("Saved the plan to {}", path.display())),
                    Err(e) => t.log(true, format!("Could not save the plan: {e}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Copies the server's own text of the last plan (an explicit act: it can hold bound values).
    pub fn copy_plan_text(&self, cx: &mut Context<Self>) {
        if let Some(p) = &self.plan {
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(p.plan.raw.clone()));
        }
    }

    #[cfg(test)]
    pub fn plan_for_test(&self) -> Option<(&Plan, bool)> {
        self.plan.as_ref().map(|p| (&p.plan, p.wrapped))
    }

    #[cfg(test)]
    pub fn has_previous_plan_for_test(&self) -> bool {
        self.plan.as_ref().is_some_and(|p| p.previous.is_some())
    }

    #[cfg(test)]
    pub fn set_plan_mode_for_test(&mut self, mode: PlanMode, cx: &mut Context<Self>) {
        if let Some(p) = self.plan.as_mut() {
            p.mode = mode;
        }
        cx.notify();
    }

    #[cfg(test)]
    pub fn messages_for_test(&self) -> Vec<String> {
        self.messages.iter().map(|m| m.text.to_string()).collect()
    }

    #[cfg(test)]
    pub fn is_explaining_for_test(&self) -> bool {
        self.explaining
    }
}
