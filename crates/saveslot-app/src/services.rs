//! The Services window: every live session of the connected data source, grouped by database,
//! with its state and the consoles using it. Cancel interrupts a running statement; the active
//! console can be attached to another console's session (shared transaction) or detached again.

use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Subscription, Task, WeakEntity, Window,
    div, px,
};
use saveslot_core::TxStatus;
use saveslot_pg::SessionState;

use crate::i18n::t;
use crate::main_window::MainWindow;
use crate::notify::{Notice, Severity, notify};
use crate::profile_connections::{ProfileConnections, SessionKind, SessionRow};
use crate::state::AppState;

/// How often the states are re-read while the window is open.
const REFRESH: Duration = Duration::from_millis(500);

pub struct Services {
    conns: Entity<ProfileConnections>,
    main_window: WeakEntity<MainWindow>,
    _sub: Subscription,
    _refresh: Task<()>,
}

impl Services {
    pub fn new(
        conns: Entity<ProfileConnections>,
        main_window: WeakEntity<MainWindow>,
        cx: &mut Context<Self>,
    ) -> Self {
        let sub = cx.observe(&conns, |_, _, cx| cx.notify());
        let refresh = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        Self {
            conns,
            main_window,
            _sub: sub,
            _refresh: refresh,
        }
    }
}

fn state_label(row: &SessionRow) -> String {
    t!(match row.handle.state() {
        SessionState::Broken => "services-state-broken",
        SessionState::Busy => "services-state-busy",
        SessionState::Idle => match row.handle.tx_status() {
            TxStatus::Idle => "services-state-idle",
            TxStatus::InTransaction => "services-state-in-transaction",
            TxStatus::Failed => "services-state-failed-transaction",
        },
    })
}

impl Render for Services {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        let (rows, lost, reconnecting, profile_name) = {
            let c = self.conns.read(cx);
            (
                c.session_rows(),
                c.lost,
                c.reconnecting,
                c.profile.name.clone(),
            )
        };
        let tabs = self
            .main_window
            .upgrade()
            .map(|w| w.read(cx).tab_infos(cx))
            .unwrap_or_default();
        let active = tabs.iter().find(|t| t.active).cloned();

        let mut list = v_flex()
            .id("services-list")
            .gap_2()
            .w_full()
            .max_h(px(420.))
            .overflow_y_scroll()
            .child(Label::new(profile_name).text_color(muted));
        if lost {
            list = list.child(
                h_flex()
                    .gap_2()
                    .child(Label::new(t!("services-lost")).text_color(danger).flex_1())
                    .child(
                        Button::new("services-reconnect")
                            .small()
                            .label(if reconnecting {
                                t!("services-reconnecting")
                            } else {
                                t!("services-reconnect")
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.conns.update(cx, |c, cx| c.reconnect(cx));
                            })),
                    ),
            );
        }
        for (i, row) in rows.iter().enumerate() {
            let state = state_label(row);
            let title = match row.kind {
                SessionKind::Metadata => t!("services-schema-browser"),
                SessionKind::Console => row
                    .consoles
                    .iter()
                    .map(|id| {
                        tabs.iter()
                            .find(|t| t.id == *id)
                            .map_or_else(|| format!("tab {id}"), |t| t.title.clone())
                    })
                    .collect::<Vec<_>>()
                    .join(" + "),
            };
            let mut line = h_flex().gap_2().child(
                div().flex_1().child(
                    v_flex()
                        .gap_px()
                        .child(Label::new(format!("{}: {title}", row.database)))
                        .child(
                            Label::new(match row.kind {
                                SessionKind::Console if row.consoles.len() > 1 => {
                                    t!(
                                        "services-shared-by",
                                        state = state.clone(),
                                        count = row.consoles.len()
                                    )
                                }
                                _ => state.clone(),
                            })
                            .text_color(if row.handle.state() == SessionState::Broken {
                                danger
                            } else {
                                muted
                            })
                            .text_size(px(12.)),
                        ),
                ),
            );
            if row.handle.state() == SessionState::Busy {
                let handle = row.handle.clone();
                line = line.child(
                    Button::new(("services-cancel", i))
                        .small()
                        .label(t!("tasks-cancel"))
                        .with_variant(crate::ui::destructive(cx))
                        .on_click(move |_, _, cx| {
                            let (h, rt) = (handle.clone(), cx.global::<AppState>().runtime.clone());
                            cx.background_spawn(async move {
                                let _ = h.cancel_until_idle(&rt, Duration::from_secs(10)).await;
                            })
                            .detach();
                        }),
                );
            }
            if row.kind == SessionKind::Console
                && let Some(a) = active.as_ref().filter(|a| a.is_console)
            {
                let owner = row.consoles[0];
                let owner_is_console = tabs.iter().any(|t| t.id == owner && t.is_console);
                if row.consoles.contains(&a.id) {
                    if row.consoles.len() > 1 {
                        let ws = self.main_window.clone();
                        line = line.child(
                            Button::new(("services-detach", i))
                                .small()
                                .label(t!("services-detach", tab = a.title.clone()))
                                .with_variant(crate::ui::destructive(cx))
                                .on_click(move |_, _, cx| {
                                    if let Some(w) = ws.upgrade() {
                                        w.update(cx, |w, cx| w.detach_active_console(cx));
                                    }
                                }),
                        );
                    }
                } else if owner_is_console {
                    let ws = self.main_window.clone();
                    line = line.child(
                        Button::new(("services-attach", i))
                            .small()
                            .label(t!("services-attach", tab = a.title.clone()))
                            .on_click(move |_, window, cx| {
                                let Some(w) = ws.upgrade() else { return };
                                let res = w
                                    .update(cx, |w, cx| w.attach_active_console(owner, window, cx));
                                if let Err(m) = res {
                                    notify(
                                        window,
                                        cx,
                                        Notice::new(
                                            Severity::Warning,
                                            t!("services-cannot-attach"),
                                            m,
                                        ),
                                    );
                                }
                            }),
                    );
                }
            }
            list = list.child(line);
        }
        v_flex().gap_2().w_full().child(list).child(
            h_flex().gap_2().child(div().flex_1()).child(
                Button::new("services-close")
                    .small()
                    .primary()
                    .label(t!("tasks-close"))
                    .with_variant(crate::ui::destructive(cx))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            ),
        )
    }
}

pub fn open_services(
    conns: Entity<ProfileConnections>,
    main_window: WeakEntity<MainWindow>,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) {
    let view = cx.new(|cx| Services::new(conns, main_window, cx));
    window.open_dialog(cx, move |d, _, _| {
        d.title(t!("services-title"))
            .width(px(720.))
            .child(view.clone())
    });
}
