//! Live administration views of a data source (Phase 15n–15p, ADR-076): activity, locks, server
//! settings, top statements and roles. Everything is read now and never cached; a missing
//! privilege is a note above the list, not an error. Nothing here changes server state except
//! cancel and terminate, which are always confirmed.

use crate::i18n::t;
use saveslot_core::timing::ActionTag;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, ElementId, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window, div, px,
};
use saveslot_core::{Capabilities, EnvTag};
use saveslot_model::{
    ActivityRow, ActivityView, AdminRead, AdminView, BlockRow, RoleInfo, SettingRow, StatementStat,
    TopSort, activity_view, blocking_tree, needs_message, settings_view, sort_statements,
};

use crate::profile_connections::ProfileConnections;
use crate::ui;

pub enum AdminEvent {
    /// Put this text in a new console without running it.
    OpenInConsole { database: String, sql: String },
    /// Open a console on the query and run Explain on it (the plan tab shows the result).
    Explain { database: String, sql: String },
}

enum Data {
    Loading,
    Failed(String),
    Activity(AdminRead<ActivityRow>),
    Locks(AdminRead<BlockRow>),
    Settings(AdminRead<SettingRow>),
    Statements(AdminRead<StatementStat>),
    Roles(AdminRead<RoleInfo>),
}

/// A cancel or terminate waiting for the user's confirmation.
#[derive(Clone)]
struct Pending {
    id: String,
    terminate: bool,
    description: String,
}

pub struct AdminTab {
    conns: Entity<ProfileConnections>,
    database: String,
    view: AdminView,
    data: Data,
    activity: ActivityView,
    changed_only: bool,
    sort: TopSort,
    pending: Option<Pending>,
    message: Option<String>,
    auto_refresh: bool,
    /// Whether the tab is the one on screen; a hidden tab skips its timed refresh.
    visible: bool,
    /// The view's own connection: a slow statistics query never holds up the explorer, and a
    /// refresh never queues behind a table's data. Closed with the tab.
    session: Option<saveslot_pg::SessionHandle>,
    /// One text filter for every view: Activity queries, settings, statements, role names.
    filter: Entity<InputState>,
    filter_text: String,
    _filter_sub: Subscription,
    _task: Option<Task<()>>,
    _timer: Option<Task<()>>,
}

impl EventEmitter<AdminEvent> for AdminTab {}

impl Drop for AdminTab {
    fn drop(&mut self) {
        if let Some(s) = self.session.take() {
            s.close();
        }
    }
}

/// The refresh period of Activity and Locks while auto-refresh is on.
const REFRESH: Duration = Duration::from_secs(5);

impl AdminTab {
    pub fn new(
        conns: Entity<ProfileConnections>,
        database: String,
        view: AdminView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter…"));
        let sub = cx.subscribe(&filter, |t, input, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                t.filter_text = input.read(cx).value().to_string();
                t.activity.text = t.filter_text.clone();
                cx.notify();
            }
        });
        let mut this = Self {
            filter,
            filter_text: String::new(),
            _filter_sub: sub,
            conns,
            database,
            view,
            data: Data::Loading,
            activity: ActivityView {
                hide_idle: true,
                hide_own: true,
                ..Default::default()
            },
            changed_only: true,
            sort: TopSort::TotalTime,
            pending: None,
            message: None,
            auto_refresh: false,
            visible: true,
            session: None,
            _task: None,
            _timer: None,
        };
        this.refresh(cx);
        this
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    pub fn database(&self) -> &str {
        &self.database
    }

    pub fn view_kind(&self) -> AdminView {
        self.view
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_as(false, cx);
    }

    /// Re-read the view. A `background` refresh (auto-refresh) is logged as background work, so
    /// it never takes over the status bar's last operation (ADR-079).
    fn refresh_as(&mut self, background: bool, cx: &mut Context<Self>) {
        let (db, view) = (self.database.clone(), self.view);
        let (profile, password) = self.conns.read(cx).connection_params(&db);
        let runtime = cx.global::<crate::state::AppState>().runtime.clone();
        let existing = self.session.clone();
        // A refresh the user asked for is an action; an auto-refresh is background work.
        let tag = (!background)
            .then(|| ActionTag::new(t!("action-admin-refresh", target = view.title())));
        self._task = Some(cx.spawn(async move |this, cx| {
            let res: Result<(Data, saveslot_pg::SessionHandle), saveslot_core::CoreError> = async {
                let s = match existing {
                    Some(s) => s,
                    None => {
                        saveslot_pg::SessionHandle::connect_in(
                            &runtime,
                            &profile,
                            password,
                            tag.as_ref(),
                        )
                        .await?
                    }
                };
                // The tab keeps the untagged session; this refresh uses a tagged clone.
                let kept = s.clone();
                let s = match &tag {
                    Some(tag) => s.in_action(tag),
                    None => s.background(),
                };
                let data = match view {
                    AdminView::Activity => Data::Activity(s.list_activity().await?),
                    AdminView::Locks => {
                        let pairs = s.list_blocking().await?;
                        Data::Locks(AdminRead {
                            rows: blocking_tree(&pairs.rows),
                            needs: pairs.needs,
                        })
                    }
                    AdminView::Settings => Data::Settings(s.list_settings().await?),
                    AdminView::Statements => Data::Statements(s.top_statements().await?),
                    AdminView::Roles => Data::Roles(s.role_overview().await?),
                };
                Ok((data, kept))
            }
            .await;
            this.update(cx, |t, cx| {
                t.data = match res {
                    Ok((data, s)) => {
                        t.session = Some(s);
                        data
                    }
                    Err(e) => {
                        // A broken connection is replaced by the next refresh.
                        if let Some(s) = t.session.take() {
                            s.close();
                        }
                        Data::Failed(crate::grid::error_text(&e))
                    }
                };
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn set_auto_refresh(&mut self, on: bool, cx: &mut Context<Self>) {
        self.auto_refresh = on;
        self._timer = on.then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(REFRESH).await;
                    // The loop ends with the tab (closing it drops the entity) or when switched off.
                    if !this
                        .update(cx, |t, cx| {
                            if t.auto_refresh && t.visible {
                                t.refresh_as(true, cx);
                            }
                            t.auto_refresh
                        })
                        .unwrap_or(false)
                    {
                        break;
                    }
                }
            })
        });
        cx.notify();
    }

    /// Why cancel and terminate are refused on this profile, if they are.
    fn signal_refusal(&self, cx: &gpui_kit::App) -> Option<&'static str> {
        let c = self.conns.read(cx);
        if c.profile.read_only {
            Some("This profile is read-only: sessions cannot be cancelled or ended from it.")
        } else if !c
            .session
            .info()
            .capabilities
            .contains(Capabilities::CANCEL_SESSIONS)
        {
            Some("This server does not support cancelling sessions.")
        } else {
            None
        }
    }

    fn ask(&mut self, row: &ActivityRow, terminate: bool, cx: &mut Context<Self>) {
        if let Some(why) = self.signal_refusal(cx) {
            self.message = Some(why.to_owned());
        } else if row.this_session {
            self.message = Some("This is the session SaveSlot reads this list with.".to_owned());
        } else {
            let production = self.conns.read(cx).profile.color == EnvTag::Prod;
            self.pending = Some(Pending {
                id: row.id.clone(),
                terminate,
                description: format!(
                    "{} session {} (user {}){}",
                    if terminate {
                        "End"
                    } else {
                        "Cancel the query of"
                    },
                    row.id,
                    row.user,
                    if production {
                        ". This is a production connection"
                    } else {
                        ""
                    },
                ),
            });
        }
        cx.notify();
    }

    fn signal(&mut self, p: Pending, cx: &mut Context<Self>) {
        self.pending = None;
        if let Some(why) = self.signal_refusal(cx) {
            self.message = Some(why.to_owned());
            return;
        }
        let needs = self.conns.read(cx).session.signal_needs();
        let weak = self.conns.downgrade();
        let db = self.database.clone();
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = async {
                let tag = ActionTag::new(t!("action-admin-signal"));
                let s = ProfileConnections::session_in(&weak, cx, &db, &tag).await?;
                s.signal_session(&p.id, p.terminate).await
            }
            .await;
            this.update(cx, |t, cx| {
                t.message = Some(match res {
                    Ok(true) => "Done.".to_owned(),
                    Ok(false) => format!("The server did not do it: {}", needs_message(needs)),
                    Err(e) => crate::grid::error_text(&e),
                });
                t.refresh(cx);
            })
            .ok();
        }));
    }

    fn open_in_console(&mut self, sql: String, cx: &mut Context<Self>) {
        cx.emit(AdminEvent::OpenInConsole {
            database: self.database.clone(),
            sql,
        });
    }

    /// Explain a statistics query. One with `$n` parameters has to be a generic plan, which the
    /// server returns as text, so that one opens in the console unrun; any other goes to the plan
    /// tab. Nothing here ever runs the statement itself (no ANALYZE).
    fn explain(&mut self, text: String, placeholders: bool, cx: &mut Context<Self>) {
        if placeholders {
            self.message = Some(
                "This is a statement digest: its values are shown as ?, so it cannot be explained. Explain the statement with real values in the console.".to_owned(),
            );
            cx.notify();
        } else if text.starts_with("EXPLAIN") || text.contains('$') {
            self.open_in_console(text, cx);
        } else {
            cx.emit(AdminEvent::Explain {
                database: self.database.clone(),
                sql: text,
            });
        }
    }

    /// The statement an Explain click opens: a generic plan for a parameterised PostgreSQL
    /// query, the query itself where the server has no generic plan. It is never run for you.
    fn explain_text(&self, q: &str, cx: &gpui_kit::App) -> String {
        let generic = q.contains('$')
            && self
                .conns
                .read(cx)
                .session
                .info()
                .capabilities
                .contains(Capabilities::GENERIC_PLAN);
        if generic {
            format!("EXPLAIN (GENERIC_PLAN) {q}")
        } else {
            q.to_owned()
        }
    }

    #[cfg(test)]
    pub fn data_summary_for_test(&self) -> String {
        match &self.data {
            Data::Loading => "loading".into(),
            Data::Failed(e) => format!("failed: {e}"),
            Data::Activity(a) => format!("activity {} {:?}", a.rows.len(), a.needs),
            Data::Locks(a) => format!("locks {} {:?}", a.rows.len(), a.needs),
            Data::Settings(a) => format!("settings {} {:?}", a.rows.len(), a.needs),
            Data::Statements(a) => format!("statements {} {:?}", a.rows.len(), a.needs),
            Data::Roles(a) => format!("roles {} {:?}", a.rows.len(), a.needs),
        }
    }

    #[cfg(test)]
    pub fn explain_for_test(&mut self, text: &str, placeholders: bool, cx: &mut Context<Self>) {
        self.explain(text.to_owned(), placeholders, cx);
    }

    #[cfg(test)]
    pub fn ask_for_test(&mut self, id: &str, terminate: bool, cx: &mut Context<Self>) {
        let row = ActivityRow {
            id: id.into(),
            user: "u".into(),
            ..Default::default()
        };
        self.ask(&row, terminate, cx);
    }

    #[cfg(test)]
    pub fn pending_for_test(&self) -> Option<String> {
        self.pending.as_ref().map(|p| p.description.clone())
    }

    #[cfg(test)]
    pub fn message_for_test(&self) -> Option<&str> {
        self.message.as_deref()
    }

    #[cfg(test)]
    pub fn auto_refresh_for_test(&self) -> bool {
        self.auto_refresh
    }

    #[cfg(test)]
    pub fn auto_refresh_tick_for_test(&mut self, cx: &mut Context<Self>) {
        self.refresh_as(true, cx);
    }

    #[cfg(test)]
    pub fn set_auto_refresh_for_test(&mut self, on: bool, cx: &mut Context<Self>) {
        self.set_auto_refresh(on, cx);
    }
}

/// A cell of a list row. Its label takes the caller's line as its id, so the cells of one row
/// differ whatever they hold; the row's own id tells the rows apart.
#[track_caller]
fn cell(text: impl Into<SharedString>, w: f32) -> gpui_kit::Div {
    div().w(px(w)).overflow_hidden().child(Label::new(text))
}

fn secs(d: Option<f64>) -> String {
    match d {
        Some(s) if s >= 3600.0 => format!("{:.1} h", s / 3600.0),
        Some(s) if s >= 60.0 => format!("{:.1} min", s / 60.0),
        Some(s) => format!("{s:.1} s"),
        None => String::new(),
    }
}

/// The first line of a statement, cut at a character boundary.
fn one_line(q: &str, max: usize) -> String {
    let line = q.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        line
    } else {
        format!("{}…", line.chars().take(max).collect::<String>())
    }
}

impl Render for AdminTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger, border) = {
            let t = cx.theme();
            (t.muted_foreground, t.danger, t.border)
        };
        let live = matches!(self.view, AdminView::Activity | AdminView::Locks);
        let mut bar = h_flex()
            .gap_2()
            .child(Label::new(format!(
                "{} on {}",
                self.view.title(),
                self.database
            )))
            .child(div().flex_1())
            .child(div().w(px(220.)).child(Input::new(&self.filter)));
        match self.view {
            AdminView::Activity => {
                bar = bar
                    .child(
                        Button::new("hide-idle")
                            .small()
                            .ghost()
                            .label(if self.activity.hide_idle {
                                "Idle hidden"
                            } else {
                                "Idle shown"
                            })
                            .on_click(cx.listener(|t, _, _, cx| {
                                t.activity.hide_idle = !t.activity.hide_idle;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("filter-user")
                            .small()
                            .ghost()
                            .label(format!(
                                "User: {}",
                                self.activity.user.as_deref().unwrap_or("all")
                            ))
                            .on_click(cx.listener(|t, _, _, cx| {
                                if let Data::Activity(a) = &t.data {
                                    let opts = saveslot_model::distinct_values(
                                        a.rows.iter().map(|r| r.user.as_str()),
                                    );
                                    t.activity.user = saveslot_model::next_choice(
                                        t.activity.user.as_deref(),
                                        &opts,
                                    );
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("filter-db")
                            .small()
                            .ghost()
                            .label(format!(
                                "Database: {}",
                                self.activity.database.as_deref().unwrap_or("all")
                            ))
                            .on_click(cx.listener(|t, _, _, cx| {
                                if let Data::Activity(a) = &t.data {
                                    let opts = saveslot_model::distinct_values(
                                        a.rows.iter().map(|r| r.database.as_str()),
                                    );
                                    t.activity.database = saveslot_model::next_choice(
                                        t.activity.database.as_deref(),
                                        &opts,
                                    );
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("hide-own")
                            .small()
                            .ghost()
                            .label(if self.activity.hide_own {
                                "SaveSlot's hidden"
                            } else {
                                "SaveSlot's shown"
                            })
                            .on_click(cx.listener(|t, _, _, cx| {
                                t.activity.hide_own = !t.activity.hide_own;
                                cx.notify();
                            })),
                    );
            }
            AdminView::Settings => {
                bar = bar.child(
                    Button::new("changed-only")
                        .small()
                        .ghost()
                        .label(if self.changed_only {
                            "Changed from default"
                        } else {
                            "All settings"
                        })
                        .on_click(cx.listener(|t, _, _, cx| {
                            t.changed_only = !t.changed_only;
                            cx.notify();
                        })),
                );
            }
            AdminView::Statements => {
                for (id, label, s) in [
                    ("by-total", "Total time", TopSort::TotalTime),
                    ("by-mean", "Mean time", TopSort::MeanTime),
                    ("by-calls", "Calls", TopSort::Calls),
                    ("by-rows", "Rows", TopSort::Rows),
                ] {
                    bar = bar.child(
                        Button::new(id)
                            .small()
                            .ghost()
                            .label(if self.sort == s {
                                format!("{label} ▾")
                            } else {
                                label.to_owned()
                            })
                            .on_click(cx.listener(move |t, _, _, cx| {
                                t.sort = s;
                                cx.notify();
                            })),
                    );
                }
            }
            _ => {}
        }
        if live {
            bar = bar.child(
                Button::new("auto")
                    .small()
                    .ghost()
                    .label(if self.auto_refresh {
                        "Pause refresh"
                    } else {
                        "Auto-refresh"
                    })
                    .on_click(cx.listener(|t, _, _, cx| {
                        let on = !t.auto_refresh;
                        t.set_auto_refresh(on, cx);
                    })),
            );
        }
        bar = bar.child(
            Button::new("admin-refresh")
                .small()
                .label("Refresh")
                .on_click(cx.listener(|t, _, _, cx| t.refresh(cx))),
        );
        let mut col = v_flex().size_full().gap_1().p_2().child(bar);
        if let Some(m) = &self.message {
            col = col.child(Label::new(m.clone()).text_color(muted));
        }
        if let Some(p) = self.pending.clone() {
            let p2 = p.clone();
            col = col.child(
                h_flex()
                    .gap_2()
                    .p_2()
                    .border_1()
                    .border_color(danger)
                    .child(Label::new(format!("{}?", p.description)))
                    .child(
                        Button::new("signal-confirm")
                            .small()
                            .danger()
                            .label(if p.terminate {
                                "End session"
                            } else {
                                "Cancel query"
                            })
                            .on_click(cx.listener(move |t, _, _, cx| t.signal(p2.clone(), cx))),
                    )
                    .child(
                        Button::new("signal-back")
                            .small()
                            .label("Keep it")
                            .on_click(cx.listener(|t, _, _, cx| {
                                t.pending = None;
                                cx.notify();
                            })),
                    ),
            );
        }
        let needs = match &self.data {
            Data::Activity(a) => a.needs,
            Data::Locks(a) => a.needs,
            Data::Settings(a) => a.needs,
            Data::Statements(a) => a.needs,
            Data::Roles(a) => a.needs,
            _ => None,
        };
        if let Some(n) = needs {
            col = col.child(Label::new(needs_message(n)).text_color(muted));
        }
        let mut list = v_flex().id("admin-list").flex_1().overflow_y_scroll();
        let row = |id: ElementId| {
            h_flex()
                .id(id)
                .gap_2()
                .h(px(28.))
                .border_b_1()
                .border_color(border)
        };
        match &self.data {
            Data::Loading => {
                return col.child(div().flex_1().min_h_0().child(ui::loading("Loading…", cx)));
            }
            Data::Failed(e) => {
                return col.child(div().flex_1().min_h_0().child(ui::error_state(
                    "Could not read the server",
                    e.clone(),
                    Vec::new(),
                    cx,
                )));
            }
            Data::Activity(a) => {
                for r in activity_view(&a.rows, &self.activity) {
                    let (r1, r2, r3) = (r.clone(), r.clone(), r.clone());
                    list = list.child(
                        row(SharedString::from(format!("session-{}", r.id)).into())
                            .child(cell(r.id.clone(), 90.))
                            .child(cell(r.user.clone(), 90.))
                            .child(cell(r.application.clone(), 110.))
                            .child(cell(r.state.clone(), 80.))
                            .child(cell(r.wait.clone(), 100.))
                            .child(cell(secs(r.duration_secs), 70.))
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .child(Label::new(one_line(&r.query, 160)).text_color(muted)),
                            )
                            .child(
                                Button::new(SharedString::from(format!("open-{}", r.id)))
                                    .small()
                                    .ghost()
                                    .label("Open in console")
                                    .on_click(cx.listener(move |t, _, _, cx| {
                                        t.open_in_console(r1.query.clone(), cx)
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!("cancel-{}", r.id)))
                                    .small()
                                    .label("Cancel query")
                                    .with_variant(crate::ui::destructive(cx))
                                    .on_click(
                                        cx.listener(move |t, _, _, cx| t.ask(&r2, false, cx)),
                                    ),
                            )
                            .child(
                                Button::new(SharedString::from(format!("end-{}", r.id)))
                                    .small()
                                    .label("End session")
                                    .with_variant(crate::ui::destructive(cx))
                                    .on_click(cx.listener(move |t, _, _, cx| t.ask(&r3, true, cx))),
                            ),
                    );
                }
            }
            Data::Locks(a) => {
                if a.rows.is_empty() && a.needs.is_none() {
                    list =
                        list.child(Label::new("Nothing is blocked right now.").text_color(muted));
                }
                for (i, r) in a.rows.iter().enumerate() {
                    let r1 = ActivityRow {
                        id: r.id.clone(),
                        ..Default::default()
                    };
                    let r2 = r1.clone();
                    let wait = if r.depth == 0 {
                        "blocks others".to_owned()
                    } else {
                        format!("waits for {} ({})", r.relation, r.mode)
                    };
                    list = list.child(
                        row(("lock", i).into())
                            .child(div().w(px(16. * r.depth as f32)))
                            .child(cell(
                                if r.cycle {
                                    format!("{} (deadlock)", r.id)
                                } else {
                                    r.id.clone()
                                },
                                200.,
                            ))
                            .child(div().flex_1().child(Label::new(wait).text_color(muted)))
                            .child(
                                Button::new(SharedString::from(format!(
                                    "lcancel-{}-{}",
                                    r.id, r.depth
                                )))
                                .small()
                                .label("Cancel query")
                                .with_variant(crate::ui::destructive(cx))
                                .on_click(cx.listener(move |t, _, _, cx| t.ask(&r1, false, cx))),
                            )
                            .child(
                                Button::new(SharedString::from(format!(
                                    "lend-{}-{}",
                                    r.id, r.depth
                                )))
                                .small()
                                .label("End session")
                                .with_variant(crate::ui::destructive(cx))
                                .on_click(cx.listener(move |t, _, _, cx| t.ask(&r2, true, cx))),
                            ),
                    );
                }
            }
            Data::Settings(a) => {
                for r in settings_view(&a.rows, self.changed_only, None, &self.filter_text) {
                    let engine = self.conns.read(cx).session.info().engine;
                    let stmt = saveslot_core::dialect_for(engine)
                        .set_setting_sql(&r.name, r.value.as_deref().unwrap_or(""));
                    list = list.child(
                        row(SharedString::from(format!("setting-{}", r.name)).into())
                            .child(cell(r.name.clone(), 260.))
                            .child(cell(
                                r.value.clone().unwrap_or_else(|| "(hidden)".into()),
                                140.,
                            ))
                            .child(cell(r.unit.clone(), 50.))
                            .child(cell(
                                if r.pending_restart {
                                    format!("{} (restart pending)", r.source)
                                } else {
                                    r.source.clone()
                                },
                                130.,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .child(Label::new(r.description.clone()).text_color(muted)),
                            )
                            .child(
                                Button::new(SharedString::from(format!("set-{}", r.name)))
                                    .small()
                                    .ghost()
                                    .label("Copy SET")
                                    .on_click(cx.listener(move |t, _, _, cx| {
                                        t.open_in_console(stmt.clone(), cx)
                                    })),
                            ),
                    );
                }
            }
            Data::Statements(a) => {
                let mut rows = saveslot_model::filter_statements(&a.rows, &self.filter_text);
                sort_statements(&mut rows, self.sort);
                for (i, r) in rows.iter().enumerate() {
                    let (q1, q2) = (r.query.clone(), self.explain_text(&r.query, cx));
                    let placeholders = r.placeholders;
                    let extra = r
                        .extra
                        .iter()
                        .map(|(k, v)| format!("{k} {v}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    list = list.child(
                        row(("statement", i).into())
                            .child(cell(format!("{:.0}", r.calls), 70.))
                            .child(cell(format!("{:.1} ms", r.total_ms), 100.))
                            .child(cell(format!("{:.2} ms", r.mean_ms), 90.))
                            .child(cell(format!("{:.0}", r.rows), 70.))
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .child(Label::new(one_line(&r.query, 160))),
                            )
                            .child(cell(extra, 160.))
                            .child(
                                Button::new(SharedString::from(format!("sopen-{i}")))
                                    .small()
                                    .ghost()
                                    .label("Open in console")
                                    .on_click(cx.listener(move |t, _, _, cx| {
                                        t.open_in_console(q1.clone(), cx)
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!("sexplain-{i}")))
                                    .small()
                                    .ghost()
                                    .label("Explain")
                                    .on_click(cx.listener(move |t, _, _, cx| {
                                        t.explain(q2.clone(), placeholders, cx)
                                    })),
                            ),
                    );
                }
            }
            Data::Roles(a) => {
                let roles = &a.rows;
                let needle = self.filter_text.to_lowercase();
                for r in roles
                    .iter()
                    .filter(|r| needle.is_empty() || r.name.to_lowercase().contains(&needle))
                {
                    let attrs = [
                        (r.login, "login"),
                        (r.superuser, "superuser"),
                        (r.create_role, "create role"),
                        (r.create_db, "create db"),
                        (r.replication, "replication"),
                        (r.bypass_rls, "bypass RLS"),
                    ]
                    .iter()
                    .filter(|(on, _)| *on)
                    .map(|(_, n)| *n)
                    .collect::<Vec<_>>()
                    .join(", ");
                    let member = r
                        .member_of
                        .iter()
                        .map(|m| {
                            if m.admin_option {
                                format!("{} (admin)", m.role)
                            } else {
                                m.role.clone()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    list = list.child(
                        row(SharedString::from(format!("role-{}", r.name)).into())
                            .child(cell(r.name.clone(), 200.))
                            .child(cell(attrs, 280.))
                            .child(cell(
                                r.connection_limit
                                    .map_or(String::new(), |n| format!("limit {n}")),
                                80.,
                            ))
                            .child(cell(r.valid_until.clone().unwrap_or_default(), 160.))
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .child(Label::new(member).text_color(muted)),
                            ),
                    );
                }
                let tree = saveslot_model::membership_tree(roles);
                if !tree.is_empty() {
                    list = list.child(Label::new("Membership").text_color(muted));
                    for (i, r) in tree.into_iter().enumerate() {
                        let text = format!(
                            "{}{}{}{}",
                            "    ".repeat(r.depth),
                            r.role,
                            if r.admin_option {
                                " (admin option)"
                            } else {
                                ""
                            },
                            if r.cycle {
                                " (already shown above)"
                            } else {
                                ""
                            }
                        );
                        list = list.child(Label::new(text).id(("membership", i)));
                    }
                }
            }
        }
        col.child(list)
    }
}
