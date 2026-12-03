//! Root content view: switches between the connection manager and the workspace and
//! handles app-wide actions.

use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::{
    AnyView, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Styled as _, Window, div,
};

use crate::actions::*;
use crate::connection_manager::ConnectionManager;
use crate::notify::{Notice, Severity, notify};
use crate::state::AppState;
use crate::theme;
use crate::workspace::Workspace;
use saveslot_store::WindowState;

pub enum Screen {
    Connections,
    Workspace,
}

pub struct AppView {
    pub screen: Screen,
    pub connections: Entity<ConnectionManager>,
    workspace: Entity<Workspace>,
    focus: FocusHandle,
}

impl AppView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // Persist geometry whenever the window moves or resizes.
        cx.observe_window_bounds(window, |_, window, cx| {
            let b = window.bounds();
            cx.global_mut::<AppState>().remember_window(WindowState {
                x: b.origin.x.into(),
                y: b.origin.y.into(),
                width: b.size.width.into(),
                height: b.size.height.into(),
            });
        })
        .detach();
        Self {
            screen: Screen::Connections,
            connections: cx.new(|_| ConnectionManager::new()),
            workspace: cx.new(|_| Workspace),
            focus,
        }
    }

    pub fn show_crash_notice(&mut self, window: &mut Window, cx: &mut Context<Self>, count: usize) {
        notify(
            window,
            cx,
            Notice::new(
                Severity::Warning,
                "SaveSlot crashed last time",
                format!("{count} crash report(s) were saved in the data directory."),
            ),
        );
    }

    fn current_view(&self) -> AnyView {
        match self.screen {
            Screen::Connections => self.connections.clone().into(),
            Screen::Workspace => self.workspace.clone().into(),
        }
    }
}

impl Focusable for AppView {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for AppView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("app")
            .track_focus(&self.focus)
            .size_full()
            .bg(cx.theme().background)
            .on_action(cx.listener(|_, _: &Quit, _, cx| {
                cx.global::<AppState>().flush();
                cx.quit();
            }))
            .on_action(cx.listener(|_, _: &ToggleTheme, _, cx| {
                let dark = theme::toggle(cx);
                cx.global_mut::<AppState>().remember_dark(dark);
                cx.notify();
            }))
            .on_action(cx.listener(|_, _: &ShowTestNotification, window, cx| {
                notify(
                    window,
                    cx,
                    Notice::new(
                        Severity::Info,
                        "Hello from SaveSlot",
                        "This is a test notification.",
                    ),
                );
            }))
            .on_action(cx.listener(|_, _: &NewConnection, window, cx| {
                notify(
                    window,
                    cx,
                    Notice::new(
                        Severity::Info,
                        "New connection",
                        "The connection form arrives in Phase 1.",
                    ),
                );
            }))
            .on_action(cx.listener(|this, _: &RunAsyncDemo, _, cx| {
                this.connections.update(cx, |c, cx| c.run_async_demo(cx));
            }))
            .on_action(cx.listener(|this, _: &OpenWorkspace, _, cx| {
                this.screen = Screen::Workspace;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &BackToConnections, _, cx| {
                this.screen = Screen::Connections;
                cx.notify();
            }))
            .on_action(cx.listener(|_, _: &ForcePanic, _, _| {
                panic!("forced panic (Phase 0 crash-handler check)");
            }))
            .child(self.current_view())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::TestAppContext;
    use saveslot_pg::{DriverRuntime, SessionHandle};
    use saveslot_store::Store;

    use super::*;
    use crate::state::Settings;

    fn setup(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("saveslot-ui-test-{}", std::process::id()));
        let runtime = Arc::new(DriverRuntime::new(1).unwrap());
        let session = SessionHandle::fake(&runtime);
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(AppState {
                store: Store::new(dir.join("cfg"), dir.join("data")),
                settings: Settings::default(),
                runtime,
                demo_session: session,
            });
        });
    }

    /// Proves the GPUI test harness works in CI: dispatching `ToggleTheme` flips the theme.
    #[gpui_kit::test]
    fn toggle_theme_action_flips_the_theme(cx: &mut TestAppContext) {
        setup(cx);
        let window = cx.add_window(AppView::new);
        cx.update(|cx| theme::set_dark(false, cx));
        assert!(!cx.update(|cx| theme::is_dark(cx)));

        cx.dispatch_action(window.into(), ToggleTheme);
        assert!(cx.update(|cx| theme::is_dark(cx)));
        cx.dispatch_action(window.into(), ToggleTheme);
        assert!(!cx.update(|cx| theme::is_dark(cx)));
    }

    #[gpui_kit::test]
    fn open_workspace_then_escape_returns(cx: &mut TestAppContext) {
        setup(cx);
        let window = cx.add_window(AppView::new);
        cx.dispatch_action(window.into(), OpenWorkspace);
        let on_ws = window
            .read_with(cx, |v, _| matches!(v.screen, Screen::Workspace))
            .unwrap();
        assert!(on_ws);
        cx.dispatch_action(window.into(), BackToConnections);
        let on_cm = window
            .read_with(cx, |v, _| matches!(v.screen, Screen::Connections))
            .unwrap();
        assert!(on_cm);
    }

    /// Design §6.1: the async demo awaits a driver-runtime actor and updates via WeakEntity.
    #[gpui_kit::test]
    fn async_demo_completes_through_driver_runtime(cx: &mut TestAppContext) {
        setup(cx);
        let window = cx.add_window(AppView::new);
        cx.dispatch_action(window.into(), RunAsyncDemo);
        let conns = window.read_with(cx, |v, _| v.connections.clone()).unwrap();
        assert_eq!(
            conns.read_with(cx, |c, _| c.demo_status.clone()),
            "running…"
        );
        // The fake session runs on a real tokio thread; wait for the reply.
        for _ in 0..100 {
            cx.executor().allow_parking();
            std::thread::sleep(std::time::Duration::from_millis(20));
            cx.run_until_parked();
            if conns.read_with(cx, |c, _| c.demo_status.starts_with("done")) {
                return;
            }
        }
        panic!("async demo did not finish");
    }
}
