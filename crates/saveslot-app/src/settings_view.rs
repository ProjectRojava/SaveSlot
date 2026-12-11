//! The settings dialog. Edits a draft of `settings.toml`; Save validates, persists, and applies
//! what can change immediately (theme, interface size). Session-level settings (time zone,
//! statement timeout) apply to connections opened afterwards.

use gpui_kit::component::Selectable as _;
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

use crate::i18n::t;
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
    font_family: Entity<InputState>,
    font_size: Entity<InputState>,
    line_height: Entity<InputState>,
    idle_warning: Entity<InputState>,
    schema_refresh: Entity<InputState>,
    tile_url: Entity<InputState>,
    pg_tools_dir: Entity<InputState>,
    tile_attribution: Entity<InputState>,
    search: Entity<InputState>,
    category: Category,
    modified_only: bool,
    _subs: Vec<gpui_kit::Subscription>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    General,
    Editor,
    Data,
    Connections,
    History,
    Advanced,
}

impl Category {
    const ALL: [Category; 6] = [
        Category::General,
        Category::Editor,
        Category::Data,
        Category::Connections,
        Category::History,
        Category::Advanced,
    ];

    fn label(self) -> String {
        t!(match self {
            Category::General => "settings-cat-general",
            Category::Editor => "settings-cat-editor",
            Category::Data => "settings-cat-data",
            Category::Connections => "settings-cat-connections",
            Category::History => "settings-cat-history",
            Category::Advanced => "settings-cat-advanced",
        })
    }
}

/// One row of the form. `key` is the `settings.toml` key (`None` for buttons that are not settings).
struct Field {
    key: Option<&'static str>,
    category: Category,
    label: &'static str,
    control: gpui_kit::AnyElement,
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
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("settings-search")));
        let subs = vec![cx.subscribe(
            &search,
            |_, _, ev: &gpui_kit::component::input::InputEvent, cx| {
                if matches!(ev, gpui_kit::component::input::InputEvent::Change) {
                    cx.notify();
                }
            },
        )];
        Self {
            search,
            category: Category::General,
            modified_only: false,
            _subs: subs,
            font_family: input(window, cx, draft.editor.font_family.clone()),
            font_size: input(window, cx, draft.editor.font_size.to_string()),
            line_height: input(window, cx, draft.editor.line_height_percent.to_string()),
            idle_warning: input(
                window,
                cx,
                draft
                    .connections
                    .idle_transaction_warning_minutes
                    .to_string(),
            ),
            schema_refresh: input(
                window,
                cx,
                draft.connections.schema_refresh_minutes.to_string(),
            ),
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
            tile_url: input(window, cx, draft.map.tile_url.clone()),
            pg_tools_dir: input(window, cx, draft.advanced.pg_tools_dir.clone()),
            tile_attribution: input(window, cx, draft.map.tile_attribution.clone()),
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
        s.map.tile_url = text(&self.tile_url);
        s.advanced.pg_tools_dir = text(&self.pg_tools_dir);
        s.map.tile_attribution = text(&self.tile_attribution);
        s.connections.max_sessions = num(text(&self.max_sessions), s.connections.max_sessions);
        s.connections.statement_timeout_secs =
            num(text(&self.timeout), s.connections.statement_timeout_secs);
        s.history.max_entries = num(text(&self.history_max), s.history.max_entries);
        s.history.max_age_days = num(text(&self.history_days), s.history.max_age_days);
        s.general.pastel_hue = num(text(&self.pastel_hue), s.general.pastel_hue);
        s.editor.font_family = text(&self.font_family);
        s.editor.font_size = num(text(&self.font_size), s.editor.font_size);
        s.editor.line_height_percent = num(text(&self.line_height), s.editor.line_height_percent);
        s.connections.idle_transaction_warning_minutes = num(
            text(&self.idle_warning),
            s.connections.idle_transaction_warning_minutes,
        );
        s.connections.schema_refresh_minutes = num(
            text(&self.schema_refresh),
            s.connections.schema_refresh_minutes,
        );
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
            "font_family" => &self.font_family,
            "font_size" => &self.font_size,
            "line_height" => &self.line_height,
            "idle_warning" => &self.idle_warning,
            "schema_refresh" => &self.schema_refresh,
            "tile_url" => &self.tile_url,
            "pg_tools_dir" => &self.pg_tools_dir,
            "tile_attribution" => &self.tile_attribution,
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

    /// Put the text fields back in step with `d` (after a reset).
    fn load_inputs(&self, d: &UserSettings, window: &mut Window, cx: &mut Context<Self>) {
        let pairs = [
            (&self.page_size, d.data.page_size.to_string()),
            (&self.max_rows, d.data.max_result_rows.to_string()),
            (&self.null_text, d.data.null_text.clone()),
            (&self.timezone, d.data.timezone.clone()),
            (&self.tile_url, d.map.tile_url.clone()),
            (&self.pg_tools_dir, d.advanced.pg_tools_dir.clone()),
            (&self.tile_attribution, d.map.tile_attribution.clone()),
            (&self.max_sessions, d.connections.max_sessions.to_string()),
            (
                &self.timeout,
                d.connections.statement_timeout_secs.to_string(),
            ),
            (&self.history_max, d.history.max_entries.to_string()),
            (&self.history_days, d.history.max_age_days.to_string()),
            (&self.pastel_hue, d.general.pastel_hue.to_string()),
            (&self.font_family, d.editor.font_family.clone()),
            (&self.font_size, d.editor.font_size.to_string()),
            (&self.line_height, d.editor.line_height_percent.to_string()),
            (
                &self.idle_warning,
                d.connections.idle_transaction_warning_minutes.to_string(),
            ),
            (
                &self.schema_refresh,
                d.connections.schema_refresh_minutes.to_string(),
            ),
        ];
        for (e, v) in pairs {
            e.update(cx, |s, cx| s.set_value(v, window, cx));
        }
    }

    /// Set one setting back to its default.
    fn reset(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut d = self.collect(cx);
        d.reset_key(key);
        self.load_inputs(&d, window, cx);
        self.draft = d;
        cx.notify();
    }

    #[cfg(test)]
    pub fn reset_for_test(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.reset(key, window, cx);
    }

    #[cfg(test)]
    pub fn modified_for_test(&self, cx: &gpui_kit::App) -> Vec<String> {
        self.collect(cx).modified_keys()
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
                let b = b.ghost().selected(g.theme == t);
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
                        let b = b.ghost().selected(name.as_ref() == current.as_str());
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
                let b = b.ghost().selected(g.ui_font_percent == p);
                b.on_click(cx.listener(move |this, _, _, cx| {
                    this.draft.general.ui_font_percent = p;
                    cx.notify();
                }))
            }));
        let levels = h_flex()
            .gap_1()
            .children(LOG_LEVELS.into_iter().enumerate().map(|(i, l)| {
                let b = Button::new(("log", i)).small().label(l);
                let b = b.ghost().selected(self.draft.advanced.log_level == l);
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

        let toggle = |id: &'static str,
                      on: bool,
                      cx: &mut Context<Self>,
                      set: fn(&mut UserSettings, bool)| {
            h_flex()
                .gap_1()
                .children(
                    [(true, "On"), (false, "Off")]
                        .into_iter()
                        .map(move |(v, label)| {
                            let b = Button::new((id, usize::from(v))).small().label(label);
                            let b = b.ghost().selected(on == v);
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                set(&mut this.draft, v);
                                cx.notify();
                            }))
                        }),
                )
        };
        let ligatures = toggle("ligatures", self.draft.editor.ligatures, cx, |d, v| {
            d.editor.ligatures = v
        });

        let fk_new_tab = toggle(
            "fk-new-tab",
            self.draft.data.fk_open_in_new_tab,
            cx,
            |d, v| d.data.fk_open_in_new_tab = v,
        );

        let map_tiles = toggle("map-tiles", self.draft.map.tiles, cx, |d, v| {
            d.map.tiles = v
        });

        let note = |text: &'static str| {
            Label::new(text)
                .text_color(muted)
                .text_size(px(12.))
                .into_any_element()
        };
        let fields: Vec<Field> = vec![
            Field { key: Some("general.theme"), category: Category::General, label: "Theme", control: themes.into_any_element() },
            Field { key: Some("general.light_theme"), category: Category::General, label: "Light theme", control: light_picker.into_any_element() },
            Field { key: Some("general.dark_theme"), category: Category::General, label: "Dark theme", control: dark_picker.into_any_element() },
            Field { key: Some("general.pastel_hue"), category: Category::General, label: "SaveSlot Pastel hue", control: swatches.into_any_element() },
            Field {
                key: None,
                category: Category::General,
                label: "Theme files",
                control: v_flex()
                    .gap_1()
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
                            .child(note("Add theme files (.json), then reopen Settings to pick them.")),
                    )
                    .into_any_element(),
            },
            Field { key: Some("general.ui_font_percent"), category: Category::General, label: "Interface size", control: sizes.into_any_element() },
            Field { key: Some("editor.font_family"), category: Category::Editor, label: "Editor font (empty = default monospace)", control: field(&self.font_family).into_any_element() },
            Field { key: Some("editor.font_size"), category: Category::Editor, label: "Editor font size", control: field(&self.font_size).into_any_element() },
            Field { key: Some("editor.line_height_percent"), category: Category::Editor, label: "Line height (% of font size)", control: field(&self.line_height).into_any_element() },
            Field { key: Some("editor.ligatures"), category: Category::Editor, label: "Font ligatures", control: ligatures.into_any_element() },
            Field { key: Some("data.page_size"), category: Category::Data, label: "Rows per page", control: field(&self.page_size).into_any_element() },
            Field { key: Some("data.max_result_rows"), category: Category::Data, label: "Max rows in query results", control: field(&self.max_rows).into_any_element() },
            Field { key: Some("data.null_text"), category: Category::Data, label: "NULL is shown as", control: field(&self.null_text).into_any_element() },
            Field { key: Some("data.timezone"), category: Category::Data, label: "Session time zone", control: field(&self.timezone).into_any_element() },
            Field { key: Some("data.fk_open_in_new_tab"), category: Category::Data, label: "Foreign-key navigation opens a new tab", control: fk_new_tab.into_any_element() },
            Field { key: Some("map.tiles"), category: Category::Data, label: "Map tiles under geometry", control: v_flex().gap_1().child(map_tiles).child(note("Off by default. When on, the geo view downloads map images from the server below, which then sees the areas you look at.")).into_any_element() },
            Field { key: Some("map.tile_url"), category: Category::Data, label: "Map tile URL template ({z}, {x}, {y})", control: field(&self.tile_url).into_any_element() },
            Field { key: Some("map.tile_attribution"), category: Category::Data, label: "Map tile attribution", control: field(&self.tile_attribution).into_any_element() },
            Field { key: Some("connections.max_sessions"), category: Category::Connections, label: "Sessions per connection", control: field(&self.max_sessions).into_any_element() },
            Field { key: Some("connections.statement_timeout_secs"), category: Category::Connections, label: "Statement timeout (seconds, 0 = off)", control: field(&self.timeout).into_any_element() },
            Field { key: Some("connections.idle_transaction_warning_minutes"), category: Category::Connections, label: "Warn about an idle transaction after (minutes, 0 = never)", control: field(&self.idle_warning).into_any_element() },
            Field { key: Some("connections.schema_refresh_minutes"), category: Category::Connections, label: "Check schemas for outside changes every (minutes, 0 = off)", control: field(&self.schema_refresh).into_any_element() },
            Field { key: Some("history.max_entries"), category: Category::History, label: "Keep at most (entries)", control: field(&self.history_max).into_any_element() },
            Field { key: Some("history.max_age_days"), category: Category::History, label: "Delete older than (days, 0 = never)", control: field(&self.history_days).into_any_element() },
            Field {
                key: None,
                category: Category::History,
                label: "Clear history",
                control: Button::new("clear-history")
                    .small()
                    .label("Clear history…")
                    .on_click(cx.listener(|this, _, window, cx| this.clear_history(window, cx)))
                    .into_any_element(),
            },
            Field { key: Some("advanced.log_level"), category: Category::Advanced, label: "Log level (next start)", control: levels.into_any_element() },
            Field { key: Some("advanced.pg_tools_dir"), category: Category::Advanced, label: "PostgreSQL client tools folder (empty = search)", control: field(&self.pg_tools_dir).into_any_element() },
            Field {
                key: None,
                category: Category::Advanced,
                label: "Folders",
                control: h_flex()
                    .gap_2()
                    .child(Button::new("open-config").small().label("Open config folder").on_click({
                        let p = cfg_dir.clone();
                        move |_, _, cx| cx.reveal_path(&p)
                    }))
                    .child(Button::new("open-logs").small().label("Open log folder").on_click(
                        move |_, _, cx| cx.reveal_path(&log_dir),
                    ))
                    .child(Button::new("about").small().label("About").on_click(
                        |_, window, cx| crate::help::open_about(window, cx),
                    ))
                    .into_any_element(),
            },
            Field {
                key: None,
                category: Category::Advanced,
                label: "Keyboard shortcuts",
                control: note("Override shortcuts in settings.toml under [keybindings] (F1 shows the current ones).")
                    .into_any_element(),
            },
        ];

        // Filtering: a search or the Modified filter looks across every category; otherwise the
        // selected category is shown.
        let query = self.search.read(cx).value().trim().to_lowercase();
        let modified = self.collect(cx).modified_keys();
        let searching = !query.is_empty() || self.modified_only;
        let shown: Vec<Field> = fields
            .into_iter()
            .filter(|f| {
                if searching {
                    let hit = query.is_empty()
                        || f.label.to_lowercase().contains(&query)
                        || f.key.is_some_and(|k| k.contains(&query));
                    let mod_ok = !self.modified_only
                        || f.key.is_some_and(|k| modified.iter().any(|m| m == k));
                    hit && mod_ok
                } else {
                    f.category == self.category
                }
            })
            .collect();

        let mut form = v_flex()
            .id("settings-form")
            .gap_2()
            .flex_1()
            .max_h(px(460.))
            .overflow_y_scroll();
        if shown.is_empty() {
            form = form.child(Label::new(t!("settings-nothing-found")).text_color(muted));
        }
        let mut last = None;
        for (i, f) in shown.into_iter().enumerate() {
            if searching && last != Some(f.category as usize) {
                last = Some(f.category as usize);
                form = form.child(Label::new(f.category.label()).text_color(muted));
            }
            let mut line = h_flex()
                .gap_3()
                .items_center()
                .child(div().w(px(200.)).child(Label::new(f.label)))
                .child(div().flex_1().child(f.control));
            if let Some(key) = f.key
                && modified.iter().any(|m| m == key)
            {
                line = line.child(
                    Button::new(("reset", i))
                        .small()
                        .ghost()
                        .label(t!("settings-reset"))
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.reset(key, window, cx)),
                        ),
                );
            }
            form = form.child(line);
        }

        let tree = v_flex()
            .gap_1()
            .w(px(130.))
            .children(Category::ALL.into_iter().map(|c| {
                let b = Button::new(("category", c as usize))
                    .small()
                    .label(c.label());
                let b = b.ghost().selected(!searching && self.category == c);
                b.on_click(cx.listener(move |this, _, _, cx| {
                    this.category = c;
                    this.modified_only = false;
                    cx.notify();
                }))
            }));

        v_flex()
            .id("settings")
            .gap_2()
            .w_full()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().child(Input::new(&self.search)))
                    .child({
                        let b = Button::new("modified-only")
                            .small()
                            .label(t!("settings-modified-only"));
                        let b = b.ghost().selected(self.modified_only);
                        b.on_click(cx.listener(|this, _, _, cx| {
                            this.modified_only = !this.modified_only;
                            cx.notify();
                        }))
                    }),
            )
            .child(h_flex().gap_3().items_start().child(tree).child(form))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1())
                    .child(
                        Button::new("settings-cancel")
                            .small()
                            .label(t!("settings-cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("settings-save")
                            .small()
                            .primary()
                            .label(t!("settings-save"))
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}

/// Every setting the dialog offers, for "Search everywhere": key, label, category. Keep in step
/// with the fields built in `render` (the test below checks the labels).
pub const SETTING_ENTRIES: &[(&str, &str, &str)] = &[
    ("general.theme", "Theme", "General"),
    ("general.light_theme", "Light theme", "General"),
    ("general.dark_theme", "Dark theme", "General"),
    ("general.pastel_hue", "SaveSlot Pastel hue", "General"),
    ("general.ui_font_percent", "Interface size", "General"),
    ("editor.font_family", "Editor font", "Editor"),
    ("editor.font_size", "Editor font size", "Editor"),
    ("editor.line_height_percent", "Line height", "Editor"),
    ("editor.ligatures", "Font ligatures", "Editor"),
    ("data.page_size", "Rows per page", "Data"),
    ("data.max_result_rows", "Max rows in query results", "Data"),
    ("data.null_text", "NULL is shown as", "Data"),
    ("data.timezone", "Session time zone", "Data"),
    (
        "data.fk_open_in_new_tab",
        "Foreign-key navigation opens a new tab",
        "Data",
    ),
    ("map.tiles", "Map tiles under geometry", "Data"),
    ("map.tile_url", "Map tile URL template", "Data"),
    ("map.tile_attribution", "Map tile attribution", "Data"),
    (
        "connections.max_sessions",
        "Sessions per connection",
        "Connections",
    ),
    (
        "connections.statement_timeout_secs",
        "Statement timeout",
        "Connections",
    ),
    (
        "connections.idle_transaction_warning_minutes",
        "Idle transaction warning",
        "Connections",
    ),
    (
        "connections.schema_refresh_minutes",
        "Check schemas for outside changes",
        "Connections",
    ),
    (
        "history.max_entries",
        "History: keep at most (entries)",
        "History",
    ),
    (
        "history.max_age_days",
        "History: delete older than (days)",
        "History",
    ),
    ("advanced.log_level", "Log level", "Advanced"),
    (
        "advanced.pg_tools_dir",
        "PostgreSQL client tools folder (pg_dump, pg_restore, psql)",
        "Advanced",
    ),
];

/// Open the settings dialog with `query` typed into its search box.
pub fn open_settings_for(query: &str, window: &mut Window, cx: &mut gpui_kit::App) {
    let view = cx.new(|cx| SettingsView::new(window, cx));
    let q = query.to_owned();
    view.update(cx, |v, cx| {
        v.search.update(cx, |s, cx| s.set_value(q, window, cx));
    });
    window.open_dialog(cx, move |d, _, _| {
        d.title(t!("settings-title"))
            .width(px(820.))
            .child(view.clone())
    });
}

pub fn open_settings(window: &mut Window, cx: &mut gpui_kit::App) {
    let view = cx.new(|cx| SettingsView::new(window, cx));
    window.open_dialog(cx, move |d, _, _| {
        d.title(t!("settings-title"))
            .width(px(820.))
            .child(view.clone())
    });
}
