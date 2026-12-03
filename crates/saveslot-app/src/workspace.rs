//! Workspace: `ProfileConnections` (owns the sessions of one profile) plus the placeholder layout
//! (sidebar + resizable main area + tab bar + status bar).

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, Icon, IndexPath, Sizable as _, WindowExt as _, h_flex, h_resizable,
    resizable_panel, v_flex,
};
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Task, Window, div, px,
};
use saveslot_core::{ConnectionProfile, Secret};
use saveslot_pg::{SessionHandle, SessionState};

use crate::actions::*;
use crate::connect::{describe_failure, flavor_name, tls_label};
use crate::keymap::CTX_WORKSPACE;
use crate::state::AppState;
use crate::theme::{env_color, is_dark};

pub enum ProfileEvent {
    ConnectionLost,
    Reconnected,
}

impl EventEmitter<ProfileEvent> for ProfileConnections {}

/// Owns the session handles for one profile. Phase 1 has the metadata session only.
pub struct ProfileConnections {
    pub profile: ConnectionProfile,
    password: Option<Secret>,
    pub session: SessionHandle,
    pub lost: bool,
    pub reconnecting: bool,
    pub reconnect_error: Option<SharedString>,
    watch_task: Option<Task<()>>,
    reconnect_task: Option<Task<()>>,
}

impl ProfileConnections {
    pub fn new(
        profile: ConnectionProfile,
        password: Option<Secret>,
        session: SessionHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            profile,
            password,
            session,
            lost: false,
            reconnecting: false,
            reconnect_error: None,
            watch_task: None,
            reconnect_task: None,
        };
        this.watch(cx);
        this
    }

    pub fn session_count(&self) -> usize {
        usize::from(!self.lost)
    }

    pub fn busy(&self) -> bool {
        self.session.state() == SessionState::Busy
    }

    /// Watch the session's liveness; emits `ConnectionLost` when the connection ends.
    fn watch(&mut self, cx: &mut Context<Self>) {
        let mut rx = self.session.watch_state();
        self.watch_task = Some(cx.spawn(async move |this, cx| {
            loop {
                if *rx.borrow_and_update() == SessionState::Broken {
                    break;
                }
                if rx.changed().await.is_err() {
                    break;
                }
            }
            this.update(cx, |this, cx| {
                this.lost = true;
                cx.emit(ProfileEvent::ConnectionLost);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Re-run the bootstrap (connect + init) for this profile.
    pub fn reconnect(&mut self, cx: &mut Context<Self>) {
        if self.reconnecting {
            return;
        }
        self.reconnecting = true;
        self.reconnect_error = None;
        let rt = cx.global::<AppState>().runtime.clone();
        let (profile, password) = (self.profile.clone(), self.password.clone());
        self.reconnect_task = Some(cx.spawn(async move |this, cx| {
            let res = SessionHandle::connect(&rt, &profile, password).await;
            this.update(cx, |this, cx| {
                this.reconnecting = false;
                match res {
                    Ok(s) => {
                        this.session = s;
                        this.lost = false;
                        this.watch(cx);
                        cx.emit(ProfileEvent::Reconnected);
                    }
                    Err(e) => {
                        let (title, hint, _) = describe_failure(&e, this.profile.expected_flavor);
                        this.reconnect_error = Some(format!("{title}. {hint}").into());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub fn close(&mut self) {
        self.session.close();
    }
}

pub enum WorkspaceEvent {
    /// The user disconnected; return to the connection manager.
    Closed,
}

impl EventEmitter<WorkspaceEvent> for Workspace {}

pub struct Workspace {
    pub conns: Entity<ProfileConnections>,
    /// Database switcher: shows only the current database until Phase 2.
    db_select: Entity<SelectState<Vec<String>>>,
    focus: FocusHandle,
    _sub: Subscription,
}

impl Workspace {
    pub fn new(
        conns: Entity<ProfileConnections>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let db = conns.read(cx).session.info().current_database.clone();
        let db_select =
            cx.new(|cx| SelectState::new(vec![db], Some(IndexPath::new(0)), window, cx));
        let sub = cx.observe(&conns, |_, _, cx| cx.notify());
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            conns,
            db_select,
            focus,
            _sub: sub,
        }
    }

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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let c = self.conns.read(cx);
        let info = c.session.info().clone();
        let profile = c.profile.clone();
        let lost = c.lost;
        let reconnecting = c.reconnecting;
        let reconnect_error = c.reconnect_error.clone();
        let sessions = c.session_count();
        let dark = is_dark(cx);

        let tree_row = |icon: IconName, text: String, indent: f32| {
            h_flex()
                .gap_2()
                .pl(px(indent))
                .py_1()
                .child(Icon::new(icon))
                .child(Label::new(text))
        };
        let sidebar = v_flex()
            .size_full()
            .p_2()
            .child(tree_row(
                IconName::Database,
                info.current_database.clone(),
                0.,
            ))
            .child(
                Label::new("Schema browsing arrives in Phase 2.")
                    .text_color(muted)
                    .text_size(px(11.)),
            );

        let mut main = v_flex().size_full().child(
            TabBar::new("tabs")
                .selected_index(0)
                .child(Tab::new().label(profile.name.clone())),
        );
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
        main = main.child(div().flex_1().p_4().child(
            Label::new("Table data and the SQL editor arrive in Phases 3 and 4.").text_color(muted),
        ));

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
            .child(
                h_flex()
                    .gap_2()
                    .p_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(Icon::new(IconName::Server))
                    .child(Label::new(profile.name.clone()))
                    .child(div().w(px(200.)).child(Select::new(&self.db_select)))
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
                        .child(resizable_panel().size(px(260.)).child(sidebar))
                        .child(resizable_panel().child(main)),
                ),
            )
            .child(status_wrap)
    }
}
