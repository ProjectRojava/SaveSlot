//! Root content view: switches between the connection manager and the main window and
//! handles app-wide actions.

use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::{
    AnyElement, AnyView, AppContext as _, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render,
    Styled as _, Subscription, Task, Window, div,
};
use saveslot_core::timing::ActionTag;
use saveslot_core::{ConnectionProfile, Secret};
use saveslot_pg::SessionHandle;
use saveslot_store::WindowState;

use crate::actions::*;
use crate::connection_manager::{ConnectionManager, ManagerEvent};
use crate::i18n::t;
use crate::keymap::{self, Keymap};
use crate::main_window::{After, MainWindow, MainWindowEvent};
use crate::notify::{Notice, Severity, notify};
use crate::profile_connections::{ProfileConnections, ProfileEvent};
use crate::state::AppState;
use crate::ui;
use crate::workspace_state::WorkspaceState;
use crate::{theme, theme_watch};
use gpui_kit::component::label::Label;
use gpui_kit::component::{StyledExt as _, TitleBar, WindowExt as _, h_flex, v_flex};

pub enum Screen {
    /// The splash played at start (a setting); any key or click skips it.
    Splash,
    Connections,
    MainWindow,
}

/// How long the splash stays: its intro (the name spelled out, 1.9 s), then "PRESS START" blinks.
/// The clock starts before the window is on screen, so a slow first frame eats into it.
const SPLASH_DURATION: std::time::Duration = std::time::Duration::from_secs(5);

/// Who made SaveSlot, shown on the splash.
const AUTHOR_LINE: &str = "Uditt Lamba · uditt.lamba@pm.me";

pub struct AppView {
    pub screen: Screen,
    pub connections: Entity<ConnectionManager>,
    pub main_window: Option<Entity<MainWindow>>,
    focus: FocusHandle,
    /// Ends the splash screen when it has played.
    splash_timer: Option<Task<()>>,
    /// What to show once the data source it was switched to is connected.
    reopen: Option<(uuid::Uuid, After)>,
    _subs: Vec<Subscription>,
    main_subs: Vec<Subscription>,
}

/// How long the focus may be nowhere before the app takes it: a closing dialog gives it back to
/// what had it, but only after its animation and only if nothing else took it.
pub(crate) const FOCUS_GRACE: std::time::Duration = std::time::Duration::from_millis(500);

impl AppView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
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
        // The window's close button: unapplied edits get an Apply / Discard / Cancel prompt first.
        let me = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            me.update(cx, |v, cx| v.guard_quit(window, cx))
                .unwrap_or(true)
        });
        // With the focus nowhere, keys would reach neither the shortcuts nor their handlers.
        let lost = cx.on_focus_lost(window, |_, window, cx| {
            // In a dialog this is the dialog, or a part of it that is still there.
            let around = window.focus_lost_restore_target(cx);
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(FOCUS_GRACE).await;
                this.update_in(cx, |v, window, cx| {
                    if window.context_stack().is_empty() {
                        if window.has_active_dialog(cx) {
                            // Never what is behind it.
                            if let Some(around) = around {
                                window.focus(&around, cx);
                            }
                            return;
                        }
                        let handle = match (&v.screen, &v.main_window) {
                            (Screen::MainWindow, Some(ws)) => ws.read(cx).focus_handle(cx),
                            (Screen::Connections, _) => v.connections.read(cx).focus_handle(cx),
                            _ => v.focus.clone(),
                        };
                        window.focus(&handle, cx);
                    }
                })
                .ok();
            })
            .detach();
        });
        // macOS takes the keys of a menu item from the keymap at the moment the menus are set.
        let keys = cx.observe_global::<Keymap>(|this, cx| this.set_menus(cx));
        let [second_step, wait] = keymap::watch_two_steps(window, cx);
        let connections = cx.new(|cx| ConnectionManager::new(window, cx));
        let sub = cx.subscribe_in(&connections, window, Self::on_manager_event);
        theme_watch::ensure(window, cx);
        let system = cx.observe_window_appearance(window, |_, window, cx| {
            theme::follow_system(window, cx);
            theme_watch::tell(window, cx);
        });
        let manager_focus = connections.read(cx).focus_handle(cx);
        window.focus(&manager_focus, cx);
        Self {
            screen: Screen::Connections,
            connections,
            main_window: None,
            focus,
            splash_timer: None,
            reopen: None,
            _subs: vec![sub, lost, keys, second_step, wait, system],
            main_subs: Vec::new(),
        }
    }

    /// May the app close now? With unapplied table edits this opens the Apply / Discard / Cancel
    /// dialog instead and returns `false`; "Discard" quits afterwards.
    pub fn guard_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(ws) = self.main_window.clone() else {
            return true;
        };
        // Whatever the user answers below, the consoles' text is kept for the next start.
        ws.update(cx, |w, cx| w.save_drafts(cx));
        if let Some(why) = ws.read(cx).unkept().map(str::to_owned) {
            ws.update(cx, |w, cx| w.dismiss_unkept(window, cx));
            let me = cx.entity();
            window.open_alert_dialog(cx, move |alert, _, _| {
                let me = me.clone();
                alert
                    .title(t!("unkept-quit-title"))
                    .description(t!("unkept-quit-body", why = why.as_str()))
                    .ok_text(t!("file-quit-ok"))
                    .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
                    .show_cancel(true)
                    .on_ok(move |_, window, cx| {
                        me.update(cx, |a, cx| a.quit_unless_guarded(window, cx));
                        true
                    })
            });
            return false;
        }
        self.guard_other_work(window, cx)
    }

    /// Called from a dialog's button. The dialog closes the topmost one after it, so the next
    /// question must not be open yet.
    fn quit_unless_guarded(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.defer_in(window, |a, window, cx| {
            if a.guard_other_work(window, cx) {
                cx.global::<AppState>().flush();
                cx.quit();
            }
        });
    }

    /// The rest of [`Self::guard_quit`], once the text of consoles and files is kept or given up.
    fn guard_other_work(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(ws) = self.main_window.clone() else {
            return true;
        };
        // Unapplied edits in query results (Phase 12j): discard them first, then ask again.
        let n = ws.read(cx).pending_result_changes(cx);
        if n > 0 {
            let (me, ws) = (cx.entity(), ws.clone());
            crate::main_window::guard_result_changes(window, cx, n, move |window, cx| {
                ws.update(cx, |w, cx| w.discard_all_result_changes(cx));
                me.update(cx, |a, cx| a.quit_unless_guarded(window, cx));
            });
            return false;
        }
        let (uncompiled, table_edits) = {
            let w = ws.read(cx);
            (w.uncompiled(cx), w.table_edits(cx))
        };
        if uncompiled > 0 || table_edits > 0 {
            let (title, description) = if uncompiled > 0 {
                (
                    "Quit without compiling?",
                    "Changes in a routine editor are not compiled. Quitting discards them.",
                )
            } else {
                (
                    "Quit without running your table changes?",
                    "Changes to a table have not been run. Quitting discards them.",
                )
            };
            window.open_alert_dialog(cx, move |alert, _, _| {
                alert
                    .title(title)
                    .description(description)
                    .ok_text("Quit")
                    .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
                    .show_cancel(true)
                    .on_ok(|_, _, cx| {
                        cx.global::<AppState>().flush();
                        cx.quit();
                        true
                    })
            });
            return false;
        }
        let manager = crate::task_manager::TaskManager::global(cx);
        let titles = manager.read(cx).active_titles();
        if !titles.is_empty() {
            let n = titles.len();
            window.open_alert_dialog(cx, move |alert, _, _| {
                let list = titles
                    .iter()
                    .take(5)
                    .map(|t| format!("• {t}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let more = if n > 5 {
                    format!("\n{}", t!("tasks-quit-more", count = n - 5))
                } else {
                    String::new()
                };
                alert
                    .title(t!("tasks-quit-title"))
                    .description(format!("{list}{more}\n{}", t!("tasks-quit-description")))
                    .ok_text(t!("tasks-quit-ok"))
                    .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
                    .cancel_text(t!("tasks-quit-keep"))
                    .show_cancel(true)
                    .on_ok(|_, _, cx| {
                        cx.global::<AppState>().flush();
                        cx.quit();
                        true
                    })
            });
            return false;
        }
        // Files whose text could not be kept were asked about already.
        let unsaved = ws.read(cx).unsaved_files(cx);
        if unsaved > 0 && ws.read(cx).unkept().is_none() {
            window.open_alert_dialog(cx, move |alert, _, _| {
                alert
                    .title(t!("file-quit-title"))
                    .description(t!("file-quit-body", count = unsaved))
                    .ok_text(t!("file-quit-ok"))
                    .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
                    .show_cancel(true)
                    .on_ok(|_, _, cx| {
                        cx.global::<AppState>().flush();
                        cx.quit();
                        true
                    })
            });
            return false;
        }
        let Some(data) = ws.read(cx).first_pending(cx) else {
            return true;
        };
        data.update(cx, |d, cx| {
            d.guard_pending(
                window,
                cx,
                std::rc::Rc::new(|_, _, cx| {
                    cx.global::<AppState>().flush();
                    cx.quit();
                }),
            );
        });
        false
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

    fn on_manager_event(
        &mut self,
        _: &Entity<ConnectionManager>,
        ev: &ManagerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            ManagerEvent::OpenFolder(path) => self.open_folder(path.clone(), window, cx),
            ManagerEvent::Opened {
                profile,
                password,
                session,
                action,
            } => {
                self.open_main_window_in(
                    profile.clone(),
                    password.clone(),
                    session.clone(),
                    Some(action.clone()),
                    window,
                    cx,
                );
            }
        }
    }

    /// Bootstrap: create the `ProfileConnections` entity and switch to the main window.
    #[cfg(test)]
    pub fn open_main_window(
        &mut self,
        profile: ConnectionProfile,
        password: Option<Secret>,
        session: SessionHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_main_window_in(profile, password, session, None, window, cx);
    }

    /// Create the `ProfileConnections` entity and switch to the main window. After a connect
    /// `action`, the first list of databases and object load, which the sidebar starts right
    /// away, count towards it (ADR-080).
    pub fn open_main_window_in(
        &mut self,
        profile: ConnectionProfile,
        password: Option<Secret>,
        session: SessionHandle,
        action: Option<ActionTag>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let profile_id = profile.id;
        let conns = cx.new(|cx| ProfileConnections::new(profile, password, session, cx));
        if let Some(tag) = action {
            conns.update(cx, |c, _| c.adopt_action(tag));
        }
        let ws = cx.new(|cx| MainWindow::new(conns.clone(), window, cx));
        let s1 = cx.subscribe_in(
            &ws,
            window,
            |this, _, ev: &MainWindowEvent, window, cx| match ev {
                MainWindowEvent::Closed => this.close_main_window(window, cx),
                MainWindowEvent::SwitchTo { profile, after } => {
                    this.close_main_window(window, cx);
                    this.reopen = Some((*profile, after.clone()));
                    let profile = *profile;
                    this.connections.update(cx, |m, cx| {
                        if m.select_profile(profile, cx) {
                            m.connect_selected(window, cx);
                        }
                    });
                }
            },
        );
        let s2 = cx.subscribe_in(
            &conns,
            window,
            |_, _, ev: &ProfileEvent, window, cx| match ev {
                ProfileEvent::ConnectionLost => notify(
                    window,
                    cx,
                    Notice::new(
                        Severity::Error,
                        "Connection lost",
                        "The database connection was closed. Use Reconnect.",
                    ),
                ),
                ProfileEvent::Notice { title, text } => notify(
                    window,
                    cx,
                    Notice::new(Severity::Warning, title.to_string(), text.to_string()),
                ),
                ProfileEvent::Reconnected => notify(
                    window,
                    cx,
                    Notice::new(Severity::Success, "Reconnected", "The connection is back."),
                ),
                // The main window closes and opens the tabs.
                ProfileEvent::Dropped { .. } | ProfileEvent::OpenSql { .. } => {}
            },
        );
        self.main_subs = vec![s1, s2];
        let restored = ws.read(cx).restored_consoles;
        // Any other connection forgets what was waiting.
        if let Some((wanted, after)) = self.reopen.take()
            && wanted == profile_id
        {
            ws.update(cx, |ws, cx| match after {
                After::File(path) => ws.open_file(path, window, cx),
                After::Configuration(place, id) => ws.show_configuration(place, id, window, cx),
            });
        }
        self.main_window = Some(ws);
        self.set_menus(cx);
        self.screen = Screen::MainWindow;
        if restored > 0 {
            notify(
                window,
                cx,
                Notice::new(
                    Severity::Info,
                    "Consoles restored",
                    format!(
                        "{restored} console{} from your last session {} back, with the text you had typed.",
                        if restored == 1 { "" } else { "s" },
                        if restored == 1 { "is" } else { "are" }
                    ),
                ),
            );
        }
        cx.notify();
    }

    /// Play the splash, then go on to the connections by itself (or at the first key or click).
    pub fn show_splash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.screen = Screen::Splash;
        window.focus(&self.focus, cx);
        self.splash_timer = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SPLASH_DURATION).await;
            this.update_in(cx, |v, window, cx| v.end_splash(window, cx))
                .ok();
        }));
        cx.notify();
    }

    fn end_splash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.splash_timer = None;
        if !matches!(self.screen, Screen::Splash) {
            return;
        }
        self.screen = Screen::Connections;
        let f = self.connections.read(cx).focus_handle(cx);
        window.focus(&f, cx);
        cx.notify();
    }

    fn render_splash(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .id("splash")
            .size_full()
            .items_center()
            .justify_center()
            .gap(ui::space::XL)
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, window, cx| v.end_splash(window, cx)),
            )
            .child(crate::anim::art(
                "splash-screen",
                crate::anim::Art::Splash,
                6,
            ))
            .child(
                v_flex()
                    .items_center()
                    .child(ui::caption(AUTHOR_LINE, cx))
                    .child(ui::caption(crate::help::version_line(), cx)),
            )
            .into_any_element()
    }

    #[cfg(test)]
    pub fn on_splash_for_test(&self) -> bool {
        matches!(self.screen, Screen::Splash)
    }

    /// Ask for a folder and open it as the workspace.
    pub fn pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t!("workspace-open-folder").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut paths))) = picked.await
                && let Some(path) = paths.pop()
            {
                this.update_in(cx, |v, window, cx| v.open_folder(path, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// Open `path` as the workspace. This connects to nothing and runs nothing (ADR-085).
    pub fn open_folder(
        &mut self,
        path: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let store = cx.global::<AppState>().store.clone();
        match WorkspaceState::load(&path, &store) {
            Ok(state) => {
                let st = cx.global_mut::<AppState>();
                st.settings.state.remember_workspace(&state.open.root);
                st.flush();
                let workspace = cx.new(|_| state);
                workspace.update(cx, |w, cx| w.start_index(cx));
                cx.global_mut::<AppState>().workspace = Some(workspace);
                self.workspace_changed(cx);
            }
            Err(e) => notify(
                window,
                cx,
                Notice::new(
                    Severity::Error,
                    t!("workspace-open-failed"),
                    format!("{} {e}", path.display()),
                ),
            ),
        }
        cx.notify();
    }

    pub fn close_folder(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.global_mut::<AppState>().workspace = None;
        self.workspace_changed(cx);
        cx.notify();
    }

    fn workspace_changed(&mut self, cx: &mut Context<Self>) {
        self.connections.update(cx, |m, cx| m.load_workspace(cx));
        if let Some(main) = &self.main_window {
            let (files, configs) = {
                let main = main.read(cx);
                (main.files.clone(), main.run_configs.clone())
            };
            files.update(cx, |f, cx| f.reload(cx));
            configs.update(cx, |c, cx| c.refresh(cx));
        }
    }

    pub fn close_main_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.main_window = None;
        self.set_menus(cx);
        self.main_subs.clear();
        self.screen = Screen::Connections;
        // What was said about that connection must not stand over the next one.
        window.clear_notifications(cx);
        window.set_window_title("SaveSlot");
        let f = self.connections.read(cx).focus_handle(cx);
        window.focus(&f, cx);
        cx.notify();
    }

    /// The menu bar for what is open, with the keys in use.
    fn set_menus(&self, cx: &mut Context<Self>) {
        let runs = self
            .main_window
            .as_ref()
            .is_none_or(|w| w.read(cx).conns.read(cx).runs_statements());
        cx.set_menus(crate::menus(runs));
    }

    fn current_view(&self) -> AnyView {
        match (&self.screen, &self.main_window) {
            (Screen::MainWindow, Some(ws)) => ws.clone().into(),
            _ => self.connections.clone().into(),
        }
    }
}

impl Focusable for AppView {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Client-side decorations (Wayland, and X11 without a window manager frame) leave the
        // app to draw the window controls; the title bar also moves and double-click-maximises.
        // Connected, it is also the main window's toolbar (ADR-032).
        let bar: AnyElement = match (&self.screen, &self.main_window) {
            (Screen::MainWindow, Some(ws)) => {
                ws.update(cx, |w, cx| w.title_bar_content(window, cx))
            }
            _ => h_flex()
                .size_full()
                .gap(ui::space::SM)
                .child(
                    Label::new(saveslot_store::APP_NAME)
                        .text_size(ui::text::MD)
                        .font_semibold(),
                )
                .child(ui::spacer())
                .child(crate::main_window::app_buttons(cx))
                .into_any_element(),
        };
        let content = v_flex()
            .size_full()
            .child(
                TitleBar::new()
                    .pr(ui::space::XS)
                    .child(div().size_full().pr(ui::space::SM).child(bar)),
            )
            .child(div().flex_1().min_h_0().child(match self.screen {
                Screen::Splash => self.render_splash(cx),
                _ => self.current_view().into_any_element(),
            }));
        div()
            .id("app")
            .track_focus(&self.focus)
            .size_full()
            .bg(cx.theme().background)
            .on_key_down(cx.listener(|v, _: &KeyDownEvent, window, cx| {
                if matches!(v.screen, Screen::Splash) {
                    v.end_splash(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Quit, window, cx| {
                if this.guard_quit(window, cx) {
                    cx.global::<AppState>().flush();
                    cx.quit();
                }
            }))
            .on_action(cx.listener(|_, _: &ToggleTheme, window, cx| {
                let dark = theme::toggle(cx);
                theme_watch::tell(window, cx);
                let state = cx.global_mut::<AppState>();
                // An explicit Light/Dark setting follows the toggle, or the next start would
                // undo it; with `System` it lasts until the system changes.
                let general = &mut state.settings.user.general;
                if general.theme != saveslot_store::ThemeChoice::System {
                    general.theme = if dark {
                        saveslot_store::ThemeChoice::Dark
                    } else {
                        saveslot_store::ThemeChoice::Light
                    };
                    let (store, user) = (state.store.clone(), state.settings.user.clone());
                    if let Err(e) = store.save_settings(&user) {
                        notify(
                            window,
                            cx,
                            Notice::new(
                                Severity::Warning,
                                "Theme not saved",
                                format!("It applies until you quit: {e}"),
                            ),
                        );
                    }
                }
                cx.notify();
            }))
            .on_action(cx.listener(|_, _: &ShowShortcuts, window, cx| {
                crate::help::open_shortcuts(window, cx);
            }))
            .on_action(cx.listener(|_, _: &ShowAbout, window, cx| {
                crate::help::open_about(window, cx);
            }))
            .on_action(cx.listener(|_, _: &ReportBug, _, cx| crate::help::report_bug(cx)))
            .on_action(cx.listener(|v, _: &OpenFolder, window, cx| v.pick_folder(window, cx)))
            .on_action(cx.listener(|v, _: &CloseWorkspace, window, cx| v.close_folder(window, cx)))
            .on_action(cx.listener(|_, _: &OpenSettings, window, cx| {
                crate::settings_view::open_settings(window, cx);
            }))
            .on_action(cx.listener(|_, _: &EditExternalTools, window, cx| {
                use crate::settings_view::{Page, open_settings_page};
                open_settings_page(Page::Tools, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ExportSettings, window, cx| {
                crate::archive_dialogs::start_export(&this.connections, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ImportSettings, window, cx| {
                crate::archive_dialogs::start_import(&this.connections, window, cx);
            }))
            .child(content)
    }
}
