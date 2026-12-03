//! Placeholder connection manager screen (real one lands in Phase 1).
//! Also hosts the design §6.1 async pattern demo.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Task,
    Window, div, px,
};
use saveslot_core::EnvironmentTag;

use crate::actions::{NewConnection, OpenWorkspace, RunAsyncDemo, ShowTestNotification};
use crate::keymap::CTX_CONNECTION_MANAGER;
use crate::state::AppState;
use crate::theme::{env_color, env_label, is_dark};

struct DemoConnection {
    name: &'static str,
    detail: &'static str,
    env: EnvironmentTag,
    lock: bool,
}

const DEMOS: [DemoConnection; 3] = [
    DemoConnection {
        name: "Local Postgres",
        detail: "localhost:5432 / postgres",
        env: EnvironmentTag::Dev,
        lock: false,
    },
    DemoConnection {
        name: "Staging CockroachDB",
        detail: "crdb.staging:26257 / defaultdb",
        env: EnvironmentTag::Staging,
        lock: false,
    },
    DemoConnection {
        name: "Production (read-only)",
        detail: "db.prod:5432 / app",
        env: EnvironmentTag::Prod,
        lock: true,
    },
];

pub struct ConnectionManager {
    pub demo_status: String,
    /// In-flight async demo. Replacing it drops (cancels) the superseded task.
    demo_task: Option<Task<()>>,
}

impl ConnectionManager {
    pub fn new() -> Self {
        Self {
            demo_status: "idle".into(),
            demo_task: None,
        }
    }

    /// Design §6.1: store the task, await a `SessionHandle` call, update via `WeakEntity`.
    pub fn run_async_demo(&mut self, cx: &mut Context<Self>) {
        let session = cx.global::<AppState>().demo_session.clone();
        self.demo_status = "running…".into();
        self.demo_task = Some(cx.spawn(async move |this, cx| {
            let res = session.sleep(Duration::from_millis(500)).await;
            let status = match res {
                Ok(rs) => format!("done ({} row)", rs.rows.len()),
                Err(e) => format!("failed: {e}"),
            };
            // A closed screen simply ignores the result: `update` errs on a dead entity.
            this.update(cx, |this, cx| {
                this.demo_status = status;
                this.demo_task = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}

impl Default for ConnectionManager {
    fn default() -> Self {
        Self::new()
    }
}

impl Render for ConnectionManager {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = is_dark(cx);
        let rows = DEMOS.iter().enumerate().map(|(i, c)| {
            let mut tag = div().w(px(6.)).h_full().rounded_sm();
            if let Some(color) = env_color(c.env, dark) {
                tag = tag.bg(color);
            }
            h_flex()
                .id(("conn", i))
                .gap_3()
                .p_3()
                .h(px(56.))
                .border_b_1()
                .border_color(cx.theme().border)
                .child(tag)
                .child(Icon::new(IconName::Database))
                .child(
                    v_flex()
                        .child(Label::new(c.name))
                        .child(Label::new(c.detail).text_color(cx.theme().muted_foreground)),
                )
                .child(div().flex_1())
                .child(Label::new(env_label(c.env)).text_color(cx.theme().muted_foreground))
                .children(c.lock.then(|| Icon::new(IconName::Lock)))
                .child(
                    Button::new(("open", i))
                        .icon(IconName::Play)
                        .label("Open")
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(OpenWorkspace), cx)
                        }),
                )
        });
        v_flex()
            .key_context(CTX_CONNECTION_MANAGER)
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                h_flex()
                    .gap_2()
                    .p_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(Icon::new(IconName::Server))
                    .child(Label::new("Connections"))
                    .child(div().flex_1())
                    .child(
                        Label::new(format!("async demo: {}", self.demo_status))
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(
                        Button::new("async")
                            .label("Async demo")
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(RunAsyncDemo), cx)
                            }),
                    )
                    .child(
                        Button::new("notify")
                            .icon(IconName::Bell)
                            .label("Notify")
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(ShowTestNotification), cx)
                            }),
                    )
                    .child(
                        Button::new("new")
                            .primary()
                            .icon(IconName::Plus)
                            .label("New connection")
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(NewConnection), cx)
                            }),
                    ),
            )
            .child(v_flex().flex_1().children(rows))
    }
}
