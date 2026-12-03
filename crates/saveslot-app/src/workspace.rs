//! Workspace: sidebar (schema tree) + tab strip + tab content + status bar.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, Icon, IndexPath, ResizablePanelEvent, ResizableState, Sizable as _,
    WindowExt as _, h_flex, h_resizable, resizable_panel, v_flex,
};
use gpui_kit::{
    AnyView, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use saveslot_core::RelationRef;

use crate::actions::*;
use crate::connect::{flavor_name, tls_label};
use crate::keymap::CTX_WORKSPACE;
use crate::profile_connections::ProfileConnections;
use crate::sidebar::{SchemaSidebar, SidebarEvent};
use crate::state::AppState;
use crate::tabs::{SubView, TableTab};
use crate::theme::{env_color, is_dark};

pub enum WorkspaceEvent {
    /// The user disconnected; return to the connection manager.
    Closed,
    /// A notice to show (e.g. features that arrive in later phases).
    Notice(SharedString),
}

impl EventEmitter<WorkspaceEvent> for Workspace {}

pub struct WorkspaceTab {
    pub id: u64,
    pub object: RelationRef,
    pub view: Entity<TableTab>,
    pub dirty: bool,
}

pub struct Workspace {
    pub conns: Entity<ProfileConnections>,
    pub sidebar: Entity<SchemaSidebar>,
    pub tabs: Vec<WorkspaceTab>,
    pub active: Option<usize>,
    next_tab_id: u64,
    /// Database switcher: expands + scrolls to the database in the tree.
    db_select: Entity<SelectState<Vec<String>>>,
    db_names: Vec<String>,
    panel_state: Entity<ResizableState>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl Workspace {
    pub fn new(
        conns: Entity<ProfileConnections>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let primary = conns.read(cx).primary_database();
        let db_select = cx
            .new(|cx| SelectState::new(vec![primary.clone()], Some(IndexPath::new(0)), window, cx));
        let sidebar = cx.new(|cx| SchemaSidebar::new(conns.clone(), window, cx));
        let panel_state = cx.new(|_| ResizableState::default());

        let mut subs = Vec::new();
        subs.push(cx.observe_in(&conns, window, |this, _, window, cx| {
            this.sync_database_list(window, cx);
            cx.notify();
        }));
        subs.push(cx.subscribe_in(
            &sidebar,
            window,
            |this, _, ev: &SidebarEvent, window, cx| match ev {
                SidebarEvent::Open { target, sub } => {
                    this.open_relation(target.clone(), *sub, window, cx)
                }
                SidebarEvent::SelectStar(t) => {
                    cx.emit(WorkspaceEvent::Notice(
                        format!(
                            "SELECT * FROM {} needs the SQL editor (Phase 4).",
                            t.qualified()
                        )
                        .into(),
                    ));
                }
            },
        ));
        subs.push(cx.subscribe_in(
            &db_select,
            window,
            |this, _, ev: &SelectEvent<Vec<String>>, _, cx| {
                let SelectEvent::Confirm(Some(db)) = ev else {
                    return;
                };
                let db = db.clone();
                this.sidebar.update(cx, |s, cx| s.reveal_database(&db, cx));
            },
        ));
        subs.push(
            cx.subscribe(&panel_state, |this, state, _: &ResizablePanelEvent, cx| {
                if let Some(w) = state.read(cx).sizes().first() {
                    let w: f32 = (*w).into();
                    this.remember_sidebar_width(w, cx);
                }
            }),
        );
        let focus = cx.focus_handle();
        let sidebar_focus = sidebar.read(cx).focus_handle(cx);
        window.focus(&sidebar_focus, cx);
        let mut this = Self {
            conns,
            sidebar,
            tabs: Vec::new(),
            active: None,
            next_tab_id: 1,
            db_select,
            db_names: vec![primary],
            panel_state,
            focus,
            _subs: subs,
        };
        this.sync_database_list(window, cx);
        this
    }

    fn remember_sidebar_width(&mut self, w: f32, cx: &mut Context<Self>) {
        if w > 1.0 {
            cx.global_mut::<AppState>().settings.state.sidebar_width = Some(w);
        }
    }

    /// Keep the switcher's items in step with the loaded database list.
    fn sync_database_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let names: Vec<String> = self
            .conns
            .read(cx)
            .cache
            .databases
            .data()
            .map(|d| d.iter().map(|d| d.name.clone()).collect())
            .unwrap_or_default();
        if names.is_empty() || names == self.db_names {
            return;
        }
        let primary = self.conns.read(cx).primary_database();
        let ix = names.iter().position(|n| *n == primary).map(IndexPath::new);
        self.db_names = names.clone();
        self.db_select.update(cx, |s, cx| {
            s.set_items(names, window, cx);
            s.set_selected_index(ix, window, cx);
        });
    }

    // ---- tabs ------------------------------------------------------------------------------

    /// Open a relation. An already-open relation focuses its tab instead of duplicating it.
    pub fn open_relation(
        &mut self,
        target: RelationRef,
        sub: SubView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = self.tabs.iter().position(|t| t.object == target) {
            self.tabs[ix].view.update(cx, |t, cx| {
                t.sub = sub;
                cx.notify();
            });
            self.active = Some(ix);
        } else {
            let id = self.next_tab_id;
            self.next_tab_id += 1;
            let conns = self.conns.clone();
            let view = cx.new(|cx| TableTab::new(target.clone(), sub, conns, id, window, cx));
            self.tabs.push(WorkspaceTab {
                id,
                object: target,
                view,
                dirty: false,
            });
            self.active = Some(self.tabs.len() - 1);
        }
        cx.notify();
    }

    pub fn close_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        let closed = self.tabs.remove(ix);
        // The tab's dedicated data session goes with it.
        self.conns
            .update(cx, |c, cx| c.close_data_session(closed.id, cx));
        self.active = match (self.active, self.tabs.len()) {
            (_, 0) => None,
            (Some(a), _) if a > ix => Some(a - 1),
            (Some(a), n) => Some(a.min(n - 1)),
            (None, _) => None,
        };
        cx.notify();
    }

    pub fn close_active_tab(&mut self, cx: &mut Context<Self>) {
        if let Some(a) = self.active {
            self.close_tab(a, cx);
        }
    }

    /// Reorder: move the active tab one position left (-1) or right (+1).
    pub fn move_active_tab(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(a) = self.active else { return };
        let to = a as isize + delta;
        if to < 0 || to >= self.tabs.len() as isize {
            return;
        }
        self.tabs.swap(a, to as usize);
        self.active = Some(to as usize);
        cx.notify();
    }

    pub fn select_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.tabs.len() {
            self.active = Some(ix);
            cx.notify();
        }
    }

    // ---- disconnect --------------------------------------------------------------------------

    /// Disconnect, asking first when a query is running.
    pub fn disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.conns.read(cx).busy() {
            let me = cx.entity();
            window.open_alert_dialog(cx, move |alert, _, _| {
                let me = me.clone();
                alert
                    .title("Disconnect?")
                    .description("A query is still running. Disconnecting will stop it.")
                    .ok_text("Disconnect")
                    .show_cancel(true)
                    .on_ok(move |_, _, cx| {
                        me.update(cx, |w, cx| w.do_disconnect(cx));
                        true
                    })
            });
        } else {
            self.do_disconnect(cx);
        }
    }

    /// Disconnect without confirmation.
    #[cfg(test)]
    pub fn disconnect_now(&mut self, cx: &mut Context<Self>) {
        self.do_disconnect(cx);
    }

    fn do_disconnect(&mut self, cx: &mut Context<Self>) {
        self.conns.update(cx, |c, _| c.close());
        cx.emit(WorkspaceEvent::Closed);
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let c = self.conns.read(cx);
        let info = c.session.info().clone();
        let profile = c.profile.clone();
        let lost = c.lost;
        let reconnecting = c.reconnecting;
        let reconnect_error = c.reconnect_error.clone();
        let sessions = c.session_count();
        let dark = is_dark(cx);
        let sidebar_w = cx.global::<AppState>().sidebar_width();

        // Tab strip: select on click, close with × or middle click, scrolls horizontally on overflow.
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(ix, t)| {
                let active = self.active == Some(ix);
                let mut el = h_flex()
                    .id(("tab", t.id))
                    .gap_1()
                    .px_2()
                    .h(px(30.))
                    .flex_shrink_0()
                    .border_r_1()
                    .border_color(border)
                    .cursor_pointer()
                    .child(Icon::new(IconName::Table).size_3())
                    .child(Label::new(format!(
                        "{}{}",
                        t.object.name,
                        if t.dirty { " ●" } else { "" }
                    )));
                if active {
                    el = el
                        .bg(cx.theme().background)
                        .border_b_2()
                        .border_color(cx.theme().primary);
                } else {
                    el = el.bg(cx.theme().muted).text_color(muted);
                }
                el.on_click(cx.listener(move |this, _, _, cx| this.select_tab(ix, cx)))
                    .on_mouse_up(
                        MouseButton::Middle,
                        cx.listener(move |this, _, _, cx| this.close_tab(ix, cx)),
                    )
                    .child(
                        Button::new(("close-tab", t.id))
                            .ghost()
                            .xsmall()
                            .icon(IconName::X)
                            .on_click(cx.listener(move |this, _, _, cx| this.close_tab(ix, cx))),
                    )
            })
            .collect();
        let strip = h_flex()
            .id("tab-strip")
            .overflow_x_scroll()
            .w_full()
            .bg(cx.theme().muted)
            .children(tabs);

        let mut main = v_flex().size_full().child(strip);
        if lost {
            main = main.child(
                h_flex()
                    .gap_2()
                    .p_3()
                    .bg(cx.theme().danger.opacity(0.15))
                    .child(Icon::new(IconName::TriangleAlert))
                    .child(Label::new("Connection lost"))
                    .child(div().flex_1())
                    .children(reconnect_error.map(|e| Label::new(e).text_color(cx.theme().danger)))
                    .child(
                        Button::new("reconnect")
                            .primary()
                            .small()
                            .label(if reconnecting {
                                "Reconnecting…"
                            } else {
                                "Reconnect"
                            })
                            .disabled(reconnecting)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.conns.update(cx, |c, cx| c.reconnect(cx));
                            })),
                    ),
            );
        }
        let content: gpui_kit::AnyElement = match self.active.and_then(|a| self.tabs.get(a)) {
            Some(t) => AnyView::from(t.view.clone()).into_any_element(),
            None => div()
                .p_6()
                .child(
                    Label::new("Open a table or view from the sidebar (double-click or Enter).")
                        .text_color(muted),
                )
                .into_any_element(),
        };
        main = main.child(div().flex_1().child(content));

        // Status bar: flavor + version, user, database, session count, read-only badge, env tint.
        let mut status = StatusBar::new()
            .left(Label::new(format!(
                "{} {}",
                flavor_name(info.flavor),
                info.server_version
            )))
            .left(Label::new(format!(
                "{}@{}",
                info.current_user, info.current_database
            )))
            .left(Label::new(tls_label(info.tls)))
            .right(Label::new(format!(
                "{sessions} session{}",
                if sessions == 1 { "" } else { "s" }
            )));
        if info.read_only {
            status = status.right(
                h_flex()
                    .gap_1()
                    .child(Icon::new(IconName::Lock))
                    .child(Label::new("Read-only")),
            );
        }
        let mut status_wrap = div().w_full().child(status);
        if let Some(tint) = env_color(profile.color, dark) {
            status_wrap = status_wrap
                .border_t_2()
                .border_color(tint)
                .bg(tint.opacity(0.10));
        }
        let _ = window;

        v_flex()
            .id("workspace")
            .key_context(CTX_WORKSPACE)
            .track_focus(&self.focus)
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_action(cx.listener(|this, _: &Disconnect, window, cx| this.disconnect(window, cx)))
            .on_action(
                cx.listener(|this, _: &BackToConnections, window, cx| this.disconnect(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Reconnect, _, cx| {
                this.conns.update(cx, |c, cx| c.reconnect(cx));
            }))
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| this.close_active_tab(cx)))
            .on_action(cx.listener(|this, _: &MoveTabLeft, _, cx| this.move_active_tab(-1, cx)))
            .on_action(cx.listener(|this, _: &MoveTabRight, _, cx| this.move_active_tab(1, cx)))
            .on_action(cx.listener(|this, _: &FocusSidebarFilter, window, cx| {
                this.sidebar.update(cx, |s, cx| s.focus_filter(window, cx));
            }))
            .child(
                h_flex()
                    .gap_2()
                    .p_2()
                    .border_b_1()
                    .border_color(border)
                    .child(Icon::new(IconName::Server))
                    .child(Label::new(profile.name.clone()))
                    .child(div().w(px(220.)).child(Select::new(&self.db_select)))
                    .child(div().flex_1())
                    .child(
                        Button::new("disconnect")
                            .small()
                            .label("Disconnect")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.disconnect(window, cx)),
                            ),
                    ),
            )
            .child(
                div().flex_1().child(
                    h_resizable("workspace-split")
                        .with_state(&self.panel_state)
                        .child(
                            resizable_panel()
                                .size(px(sidebar_w))
                                .child(self.sidebar.clone()),
                        )
                        .child(resizable_panel().child(main)),
                ),
            )
            .child(status_wrap)
    }
}
