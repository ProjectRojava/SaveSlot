//! The settings dialog. Edits a draft of `settings.toml`; Save validates, persists, and applies
//! what can change immediately (theme, interface size). Session-level settings (time zone,
//! statement timeout) apply to connections opened afterwards.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use saveslot_store::{ThemeChoice, UserSettings};

use crate::notify::{Notice, Severity, notify};
use crate::state::AppState;
use crate::theme;

const FONT_STEPS: [u32; 5] = [100, 125, 150, 175, 200];
const LOG_LEVELS: [&str; 5] = ["error", "warn", "info", "debug", "trace"];
/// Preset hues (degrees) for the SaveSlot pastel themes; any 0–359 can be typed instead.
const PASTEL_HUES: [u16; 12] = [350, 15, 30, 50, 85, 145, 175, 200, 225, 250, 280, 320];

pub struct SettingsView {
    draft: UserSettings,
    /// Theme names per mode (light, dark) and the theme files that could not be used, read when the
    /// dialog opens so newly added files show up.
    theme_names: [Vec<gpui_kit::SharedString>; 2],
    theme_problems: Vec<String>,
    page_size: Entity<InputState>,
    max_rows: Entity<InputState>,
    null_text: Entity<InputState>,
    timezone: Entity<InputState>,
    max_sessions: Entity<InputState>,
    timeout: Entity<InputState>,
    history_max: Entity<InputState>,
    history_days: Entity<InputState>,
    pastel_hue: Entity<InputState>,
}

fn input(window: &mut Window, cx: &mut Context<SettingsView>, v: String) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).default_value(v))
}

impl SettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let draft = cx.global::<AppState>().settings.user.clone();
        let theme_problems = theme::reload_catalog(cx);
        let catalog = cx.global::<theme::ThemeCatalog>();
        let theme_names = [catalog.names(false), catalog.names(true)];
        Self {
            theme_names,
            theme_problems,
            page_size: input(window, cx, draft.data.page_size.to_string()),
            max_rows: input(window, cx, draft.data.max_result_rows.to_string()),
            null_text: input(window, cx, draft.data.null_text.clone()),
            timezone: input(window, cx, draft.data.timezone.clone()),
            max_sessions: input(window, cx, draft.connections.max_sessions.to_string()),
            timeout: input(
                window,
                cx,
                draft.connections.statement_timeout_secs.to_string(),
            ),
            history_max: input(window, cx, draft.history.max_entries.to_string()),
            history_days: input(window, cx, draft.history.max_age_days.to_string()),
            pastel_hue: input(window, cx, draft.general.pastel_hue.to_string()),
            draft,
        }
    }

    /// The draft with the text fields applied. Unparseable numbers keep their previous value;
    /// everything is then clamped into range.
    pub fn collect(&self, cx: &gpui_kit::App) -> UserSettings {
        let mut s = self.draft.clone();
        let text = |e: &Entity<InputState>| e.read(cx).value().trim().to_owned();
        fn num<T: std::str::FromStr>(t: String, old: T) -> T {
            t.parse().unwrap_or(old)
        }
        s.data.page_size = num(text(&self.page_size), s.data.page_size);
        s.data.max_result_rows = num(text(&self.max_rows), s.data.max_result_rows);
        s.data.null_text = self.null_text.read(cx).value().to_string();
        s.data.timezone = text(&self.timezone);
        s.connections.max_sessions = num(text(&self.max_sessions), s.connections.max_sessions);
        s.connections.statement_timeout_secs =
            num(text(&self.timeout), s.connections.statement_timeout_secs);
        s.history.max_entries = num(text(&self.history_max), s.history.max_entries);
        s.history.max_age_days = num(text(&self.history_days), s.history.max_age_days);
        s.general.pastel_hue = num(text(&self.pastel_hue), s.general.pastel_hue);
        s.sanitized()
    }

    #[cfg(test)]
    pub fn set_for_test(&mut self, f: impl FnOnce(&mut UserSettings)) {
        f(&mut self.draft);
    }

    #[cfg(test)]
    pub fn set_text_for_test(
        &mut self,
        field: &str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let e = match field {
            "page_size" => &self.page_size,
            "max_rows" => &self.max_rows,
            "null_text" => &self.null_text,
            "timezone" => &self.timezone,
            "max_sessions" => &self.max_sessions,
            "timeout" => &self.timeout,
            "history_days" => &self.history_days,
            "pastel_hue" => &self.pastel_hue,
            _ => &self.history_max,
        };
        let t = text.to_owned();
        e.update(cx, |s, cx| s.set_value(t, window, cx));
    }

    #[cfg(test)]
    pub fn save_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save(window, cx);
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let new = self.collect(cx);
        let store = cx.global::<AppState>().store.clone();
        if let Err(e) = store.save_settings(&new) {
            notify(
                window,
                cx,
                Notice::new(Severity::Error, "Settings were not saved", e.to_string()),
            );
            return;
        }
        cx.global_mut::<AppState>().settings.user = new.clone();
        apply(&new, window, cx);
        window.close_dialog(cx);
        notify(
            window,
            cx,
            Notice::new(
                Severity::Success,
                "Settings saved",
                "Time zone and statement timeout apply to new connections. Page size, row limit, session limit and history size apply to tabs and sessions opened from now on.",
            ),
        );
    }

    fn clear_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.open_alert_dialog(cx, |alert, _, _| {
            alert
                .title("Clear query history?")
                .description("Every saved statement is deleted. This cannot be undone.")
                .ok_text("Clear history")
                .show_cancel(true)
                .on_ok(|_, window, cx| {
                    let h = cx.global::<AppState>().history.clone();
                    match h.clear() {
                        Ok(()) => notify(
                            window,
                            cx,
                            Notice::new(Severity::Success, "History cleared", ""),
                        ),
                        Err(e) => notify(
                            window,
                            cx,
                            Notice::new(Severity::Error, "Could not clear history", e.to_string()),
                        ),
                    }
                    true
                })
        });
    }
}

/// Apply the settings that take effect without a restart.
fn apply(s: &UserSettings, window: &mut Window, cx: &mut gpui_kit::App) {
    match s.general.theme {
        ThemeChoice::Light | ThemeChoice::Dark => {
            let dark = s.general.theme == ThemeChoice::Dark;
            cx.global_mut::<AppState>().remember_dark(dark);
            theme::set_dark(dark, cx);
        }
        ThemeChoice::System => {
            // Forget the remembered toggle and follow the OS again.
            cx.global_mut::<AppState>().settings.state.dark_mode = None;
            theme::init_theme(window, None, cx);
        }
    }
}

fn row(label: &'static str, control: impl IntoElement) -> impl IntoElement {
    h_flex()
        .gap_3()
        .items_center()
        .child(div().w(px(200.)).child(Label::new(label)))
        .child(control)
}

fn heading(text: &'static str, cx: &Context<SettingsView>) -> impl IntoElement {
    Label::new(text).text_color(cx.theme().muted_foreground)
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let g = &self.draft.general;

        let themes = h_flex().gap_1().children(
            [
                (ThemeChoice::System, "System"),
                (ThemeChoice::Light, "Light"),
                (ThemeChoice::Dark, "Dark"),
            ]
            .into_iter()
            .map(|(t, label)| {
                let b = Button::new(("theme", t as usize)).small().label(label);
                let b = if g.theme == t { b.primary() } else { b.ghost() };
                b.on_click(cx.listener(move |this, _, _, cx| {
                    this.draft.general.theme = t;
                    cx.notify();
                }))
            }),
        );
        let picker = |dark: bool, cx: &mut Context<Self>| {
            let current = if dark { &g.dark_theme } else { &g.light_theme };
            h_flex().gap_1().flex_wrap().children(
                self.theme_names[usize::from(dark)]
                    .iter()
                    .enumerate()
                    .map(|(i, name)| {
                        let id = (if dark { "dark-theme" } else { "light-theme" }, i);
                        let b = Button::new(id).small().label(name.clone());
                        let b = if name.as_ref() == current.as_str() {
                            b.primary()
                        } else {
                            b.ghost()
                        };
                        let name = name.to_string();
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            if dark {
                                this.draft.general.dark_theme = name.clone();
                            } else {
                                this.draft.general.light_theme = name.clone();
                            }
                            cx.notify();
                        }))
                    }),
            )
        };
        let hue_now: Option<u16> = self.pastel_hue.read(cx).value().trim().parse().ok();
        let swatches = h_flex()
            .gap_1()
            .items_center()
            .children(PASTEL_HUES.into_iter().map(|h| {
                let selected = hue_now.map(|n| n % 360) == Some(h);
                div()
                    .id(("pastel-hue", usize::from(h)))
                    .size(px(20.))
                    .bg(gpui_kit::hsla(f32::from(h) / 360.0, 0.75, 0.81, 1.0))
                    .border_2()
                    .border_color(if selected {
                        cx.theme().foreground
                    } else {
                        cx.theme().transparent
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.pastel_hue
                            .update(cx, |s, cx| s.set_value(h.to_string(), window, cx));
                        cx.notify();
                    }))
            }))
            .child(div().w(px(56.)).child(Input::new(&self.pastel_hue)))
            .child(Label::new("°").text_color(muted));
        let light_picker = picker(false, cx);
        let dark_picker = picker(true, cx);
        let sizes = h_flex()
            .gap_1()
            .children(FONT_STEPS.into_iter().enumerate().map(|(i, p)| {
                let b = Button::new(("scale", i)).small().label(format!("{p}%"));
                let b = if g.ui_font_percent == p {
                    b.primary()
                } else {
                    b.ghost()
                };
                b.on_click(cx.listener(move |this, _, _, cx| {
                    this.draft.general.ui_font_percent = p;
                    cx.notify();
                }))
            }));
        let levels = h_flex()
            .gap_1()
            .children(LOG_LEVELS.into_iter().enumerate().map(|(i, l)| {
                let b = Button::new(("log", i)).small().label(l);
                let b = if self.draft.advanced.log_level == l {
                    b.primary()
                } else {
                    b.ghost()
                };
                b.on_click(cx.listener(move |this, _, _, cx| {
                    this.draft.advanced.log_level = l.to_owned();
                    cx.notify();
                }))
            }));
        let field = |e: &Entity<InputState>| div().w(px(220.)).child(Input::new(e));

        let store = cx.global::<AppState>().store.clone();
        let (cfg_dir, log_dir, themes_dir) = (
            store.config_dir.clone(),
            store.log_dir(),
            store.themes_dir(),
        );

        v_flex()
            .id("settings")
            .gap_2()
            .w_full()
            .max_h(px(560.))
            .overflow_y_scroll()
            .child(heading("General", cx))
            .child(row("Theme", themes))
            .child(row("Light theme", light_picker))
            .child(row("Dark theme", dark_picker))
            .child(row("SaveSlot Pastel hue", swatches))
            .children(self.theme_problems.iter().map(|p| {
                Label::new(format!("Theme file not used: {p}"))
                    .text_color(cx.theme().danger)
                    .text_size(px(12.))
            }))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(Button::new("open-themes").small().label("Open themes folder").on_click(
                        move |_, _, cx| {
                            // The folder may not exist yet; revealing it is still the useful thing.
                            let _ = std::fs::create_dir_all(&themes_dir);
                            cx.reveal_path(&themes_dir)
                        },
                    ))
                    .child(
                        Label::new("Add theme files (.json), then reopen Settings to pick them.")
                            .text_color(muted)
                            .text_size(px(12.)),
                    ),
            )
            .child(row("Interface size", sizes))
            .child(heading("Data", cx))
            .child(row("Rows per page", field(&self.page_size)))
            .child(row("Max rows in query results", field(&self.max_rows)))
            .child(row("NULL is shown as", field(&self.null_text)))
            .child(row("Session time zone", field(&self.timezone)))
            .child(heading("Connections", cx))
            .child(row("Sessions per connection", field(&self.max_sessions)))
            .child(row("Statement timeout (seconds, 0 = off)", field(&self.timeout)))
            .child(
                Label::new("Time zone and statement timeout apply to new connections.")
                    .text_color(muted)
                    .text_size(px(12.)),
            )
            .child(heading("History", cx))
            .child(row("Keep at most (entries)", field(&self.history_max)))
            .child(row("Delete older than (days, 0 = never)", field(&self.history_days)))
            .child(
                Button::new("clear-history")
                    .small()
                    .label("Clear history…")
                    .on_click(cx.listener(|this, _, window, cx| this.clear_history(window, cx))),
            )
            .child(heading("Advanced", cx))
            .child(row("Log level (next start)", levels))
            .child(
                h_flex()
                    .gap_2()
                    .child(Button::new("open-config").small().label("Open config folder").on_click(
                        {
                            let p = cfg_dir.clone();
                            move |_, _, cx| cx.reveal_path(&p)
                        },
                    ))
                    .child(Button::new("open-logs").small().label("Open log folder").on_click(
                        move |_, _, cx| cx.reveal_path(&log_dir),
                    ))
                    .child(Button::new("about").small().label("About").on_click(
                        |_, window, cx| crate::help::open_about(window, cx),
                    )),
            )
            .child(
                Label::new("Keyboard shortcuts can be overridden in settings.toml under [keybindings] (press F1 to see the current ones).")
                    .text_color(muted)
                    .text_size(px(12.)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1())
                    .child(
                        Button::new("settings-cancel")
                            .small()
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("settings-save")
                            .small()
                            .primary()
                            .label("Save")
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}

pub fn open_settings(window: &mut Window, cx: &mut gpui_kit::App) {
    let view = cx.new(|cx| SettingsView::new(window, cx));
    window.open_dialog(cx, move |d, _, _| {
        d.title("Settings").width(px(640.)).child(view.clone())
    });
}
