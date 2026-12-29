//! The settings dialog. Edits a draft of `settings.toml`; Save validates, persists, and applies
//! what can change immediately (theme, interface size). Session-level settings (time zone,
//! statement timeout) apply to connections opened afterwards.
//!
//! Every row is described once in [`SETTINGS`] (page, group, label, description); the sidebar,
//! the search, the Modified filter and "Search everywhere" all read that table, and `render` only
//! supplies the control for each row.

use gpui_kit::assets::IconName;
use gpui_kit::component::Selectable as _;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState, NumberInput};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Div, Entity, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, px,
};
use saveslot_store::{SqlPart, ThemeChoice, UserSettings};

use crate::actions::{ExportSettings, ImportSettings};
use crate::i18n::t;
use crate::keymap_page::KeymapPage;
use crate::notify::{Notice, Severity, notify};
use crate::state::AppState;
use crate::tools_page::ToolsPage;
use crate::{theme, theme_watch, ui};

mod sql_colors;
use sql_colors::{SqlColors, part_label};

const FONT_STEPS: [u32; 5] = [100, 125, 150, 175, 200];
const LOG_LEVELS: [&str; 5] = ["error", "warn", "info", "debug", "trace"];
/// Preset hues (degrees) for the SaveSlot pastel themes; any 0–359 can be typed instead.
const PASTEL_HUES: [u16; 12] = [350, 15, 30, 50, 85, 145, 175, 200, 225, 250, 280, 320];
const DIALOG_WIDTH: f32 = 980.;
const DIALOG_HEIGHT: f32 = 640.;
/// Room for the reset button, kept even when it is hidden so controls line up.
const RESET_SLOT: f32 = 28.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Page {
    Appearance,
    Editor,
    Data,
    Connections,
    History,
    Keymap,
    Tools,
    Advanced,
}

impl Page {
    const ALL: [Page; 8] = [
        Page::Appearance,
        Page::Editor,
        Page::Data,
        Page::Connections,
        Page::History,
        Page::Keymap,
        Page::Tools,
        Page::Advanced,
    ];

    pub(crate) fn label(self) -> String {
        t!(match self {
            Page::Appearance => "settings-cat-appearance",
            Page::Editor => "settings-cat-editor",
            Page::Data => "settings-cat-data",
            Page::Connections => "settings-cat-connections",
            Page::History => "settings-cat-history",
            Page::Keymap => "settings-cat-keymap",
            Page::Tools => "settings-cat-tools",
            Page::Advanced => "settings-cat-advanced",
        })
    }

    fn description(self) -> &'static str {
        match self {
            Page::Appearance => "Themes, colours and the size of the interface.",
            Page::Editor => "How SQL looks in query consoles.",
            Page::Data => "How table data and query results are fetched and shown.",
            Page::Connections => "Sessions, timeouts and checks for every connection.",
            Page::History => "The statements SaveSlot remembers for you.",
            Page::Keymap => "Find a command and click it to change its shortcut.",
            Page::Tools => {
                "Your own programs, to run on the file, selection or data source in front of you."
            }
            Page::Advanced => "Logging, client tools and where SaveSlot keeps its files.",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Page::Appearance => IconName::Palette,
            Page::Editor => IconName::SquareTerminal,
            Page::Data => IconName::Table,
            Page::Connections => IconName::Plug,
            Page::History => IconName::RotateCcwClock,
            Page::Keymap => IconName::Keyboard,
            Page::Tools => IconName::Play,
            Page::Advanced => IconName::Wrench,
        }
    }
}

/// One row of the dialog. `key` is the `settings.toml` key; `None` marks a row that is an action
/// (open a folder, clear history) rather than a stored value.
pub(crate) struct Setting {
    pub key: Option<&'static str>,
    pub page: Page,
    pub group: &'static str,
    pub label: &'static str,
    pub description: &'static str,
}

const fn row(
    key: &'static str,
    page: Page,
    group: &'static str,
    label: &'static str,
    description: &'static str,
) -> Setting {
    Setting {
        key: Some(key),
        page,
        group,
        label,
        description,
    }
}

const fn action(
    page: Page,
    group: &'static str,
    label: &'static str,
    description: &'static str,
) -> Setting {
    Setting {
        key: None,
        page,
        group,
        label,
        description,
    }
}

// Labels of the action rows, matched in `control`.
const THEME_FILES: &str = "Theme files";
/// The key of the row whose parts the search looks at too.
const SQL_COLORS: &str = "editor.colors";
const CLEAR_HISTORY: &str = "Clear history";
const FOLDERS: &str = "Configuration and logs";
const SHORTCUTS: &str = "Keyboard shortcuts";
const EXTERNAL_TOOLS: &str = "External tools";
const ARCHIVE: &str = "Export and import";
const ABOUT: &str = "About SaveSlot";

/// Every row, in display order (grouped by page, then by group).
pub(crate) const SETTINGS: &[Setting] = &[
    row(
        "general.theme",
        Page::Appearance,
        "Theme",
        "Theme",
        "Follow the system, or always use the light or the dark theme.",
    ),
    row(
        "general.light_theme",
        Page::Appearance,
        "Theme",
        "Light theme",
        "Used while the interface is light.",
    ),
    row(
        "general.dark_theme",
        Page::Appearance,
        "Theme",
        "Dark theme",
        "Used while the interface is dark.",
    ),
    row(
        "general.pastel_hue",
        Page::Appearance,
        "Theme",
        "SaveSlot Pastel hue",
        "The accent colour of the two SaveSlot Pastel themes, 0–359°.",
    ),
    action(
        Page::Appearance,
        "Theme",
        THEME_FILES,
        "Add .json theme files to the themes folder. Changes show as soon as you save a file.",
    ),
    row(
        "general.ui_font_percent",
        Page::Appearance,
        "Interface",
        "Interface size",
        "Scales all text and controls. With a SaveSlot Pixel theme, 100 % and 200 % are the sharpest.",
    ),
    row(
        "general.reduce_motion",
        Page::Appearance,
        "Interface",
        "Reduce motion",
        "Show the loading, saving and other animations as still pictures.",
    ),
    row(
        "general.regular_label_font",
        Page::Appearance,
        "Interface",
        "Regular font for labels",
        "With a SaveSlot Pixel theme, show buttons, tabs and headers in the regular font instead of the pixel font.",
    ),
    row(
        "general.splash_screen",
        Page::Appearance,
        "Interface",
        "Splash screen",
        "Play the SaveSlot splash when the app starts. Any key or click skips it.",
    ),
    row(
        "editor.font_family",
        Page::Editor,
        "Font",
        "Editor font",
        "Leave empty to use the default monospace font.",
    ),
    row(
        "editor.font_size",
        Page::Editor,
        "Font",
        "Editor font size",
        "In pixels, 8–32.",
    ),
    row(
        "editor.line_height_percent",
        Page::Editor,
        "Font",
        "Line height",
        "Space between lines, 100–250% of the font size.",
    ),
    row(
        "editor.ligatures",
        Page::Editor,
        "Font",
        "Font ligatures",
        "Draw pairs such as != and => as one symbol, when the font has them.",
    ),
    row(
        SQL_COLORS,
        Page::Editor,
        "SQL colours",
        "SQL colours",
        "Your colours replace the theme's wherever SaveSlot shows code, and stay when you change the theme.",
    ),
    row(
        "data.page_size",
        Page::Data,
        "Table grid",
        "Rows per page",
        "Rows fetched at a time while you scroll a table, 50–5,000.",
    ),
    row(
        "data.null_text",
        Page::Data,
        "Table grid",
        "NULL is shown as",
        "Up to 16 characters.",
    ),
    row(
        "data.fk_open_in_new_tab",
        Page::Data,
        "Table grid",
        "Foreign-key navigation opens a new tab",
        "Following a foreign key opens the referenced rows in a tab of their own.",
    ),
    row(
        "data.max_result_rows",
        Page::Data,
        "Query results",
        "Max rows in query results",
        "Rows a console fetches per result, 100–100,000. Longer results are cut off.",
    ),
    row(
        "data.timezone",
        Page::Data,
        "Dates and times",
        "Session time zone",
        "Such as UTC or Europe/Berlin. Applies to connections opened after saving.",
    ),
    row(
        "map.tiles",
        Page::Data,
        "Maps",
        "Map tiles under geometry",
        "Off by default. When on, the geo view downloads map images from the server below, which then sees the areas you look at.",
    ),
    row(
        "map.tile_url",
        Page::Data,
        "Maps",
        "Map tile URL template",
        "Use {z}, {x} and {y} for the position of a tile.",
    ),
    row(
        "map.tile_attribution",
        Page::Data,
        "Maps",
        "Map tile attribution",
        "The credit shown on the map, as the tile provider asks.",
    ),
    row(
        "connections.max_sessions",
        Page::Connections,
        "Sessions",
        "Sessions per connection",
        "The most sessions one connection opens at once, 2–32.",
    ),
    row(
        "connections.statement_timeout_secs",
        Page::Connections,
        "Sessions",
        "Statement timeout",
        "Stop a statement that runs longer than this. 0 turns it off. Applies to new connections.",
    ),
    row(
        "connections.idle_transaction_warning_minutes",
        Page::Connections,
        "Checks",
        "Idle transaction warning",
        "Warn when a transaction stays open and idle this long. 0 never warns.",
    ),
    row(
        "connections.schema_refresh_minutes",
        Page::Connections,
        "Checks",
        "Check schemas for outside changes",
        "How often to look for changes made outside SaveSlot. 0 turns it off.",
    ),
    row(
        "history.max_entries",
        Page::History,
        "Query history",
        "Keep at most",
        "The oldest entries are removed past this number, 100–1,000,000.",
    ),
    row(
        "history.max_age_days",
        Page::History,
        "Query history",
        "Delete entries older than",
        "0 keeps entries until the limit above removes them.",
    ),
    action(
        Page::History,
        "Query history",
        CLEAR_HISTORY,
        "Delete every saved statement. This cannot be undone.",
    ),
    row(
        "history.snapshot_minutes",
        Page::History,
        "File history",
        "Keep a snapshot while editing every",
        "Files and consoles are also kept on save and on run. 0 turns the timed ones off.",
    ),
    row(
        "history.snapshot_days",
        Page::History,
        "File history",
        "Delete snapshots older than",
        "Snapshots you named are kept. 0 keeps all, up to the size limit.",
    ),
    row(
        "history.snapshot_max_mb",
        Page::History,
        "File history",
        "Use at most",
        "The oldest unnamed snapshots go first.",
    ),
    row(
        "advanced.log_level",
        Page::Advanced,
        "Diagnostics",
        "Log level",
        "How much SaveSlot writes to its log. Takes effect at the next start.",
    ),
    row(
        "advanced.pg_tools_dir",
        Page::Advanced,
        "Tools",
        "PostgreSQL client tools folder",
        "Where pg_dump, pg_restore and psql are. Leave empty to search for them.",
    ),
    row(
        "advanced.mysql_tools_dir",
        Page::Advanced,
        "Tools",
        "MySQL and MariaDB client tools folder",
        "Where mysqldump and mysql, or mariadb-dump and mariadb, are. Leave empty to search for them.",
    ),
    action(
        Page::Advanced,
        "Tools",
        EXTERNAL_TOOLS,
        "Run your own programs from the search. They are kept in tools.toml.",
    ),
    action(
        Page::Advanced,
        "Files",
        FOLDERS,
        "settings.toml lives in the configuration folder.",
    ),
    action(
        Page::Advanced,
        "Files",
        SHORTCUTS,
        "Choose a keymap and change single shortcuts. They are kept in keymap.toml.",
    ),
    action(
        Page::Advanced,
        "Files",
        ARCHIVE,
        "Take your settings, files, tools and connections to another computer in one file, without passwords.",
    ),
    action(
        Page::Advanced,
        "Files",
        ABOUT,
        "Version, licences and links.",
    ),
];

impl Setting {
    fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || [self.label, self.description, self.group]
                .iter()
                .any(|s| s.to_lowercase().contains(query))
            || self.key.is_some_and(|k| k.contains(query))
            || self.page.label().to_lowercase().contains(query)
            || (self.key == Some(SQL_COLORS)
                && SqlPart::ALL
                    .iter()
                    .any(|p| part_label(*p).to_lowercase().contains(query)))
    }
}

pub struct SettingsView {
    draft: UserSettings,
    sql_colors: SqlColors,
    page_size: Entity<InputState>,
    max_rows: Entity<InputState>,
    null_text: Entity<InputState>,
    timezone: Entity<InputState>,
    max_sessions: Entity<InputState>,
    timeout: Entity<InputState>,
    history_max: Entity<InputState>,
    history_days: Entity<InputState>,
    snapshot_minutes: Entity<InputState>,
    snapshot_days: Entity<InputState>,
    snapshot_max: Entity<InputState>,
    pastel_hue: Entity<InputState>,
    font_family: Entity<InputState>,
    font_size: Entity<InputState>,
    line_height: Entity<InputState>,
    idle_warning: Entity<InputState>,
    schema_refresh: Entity<InputState>,
    tile_url: Entity<InputState>,
    pg_tools_dir: Entity<InputState>,
    mysql_tools_dir: Entity<InputState>,
    tile_attribution: Entity<InputState>,
    search: Entity<InputState>,
    keymap: Entity<KeymapPage>,
    tools: Entity<ToolsPage>,
    save_focus: gpui_kit::FocusHandle,
    page: Page,
    modified_only: bool,
    /// The form's scroll position; a new page or search starts at the top.
    scroll: gpui_kit::ScrollHandle,
    _subs: Vec<gpui_kit::Subscription>,
    _tasks: Vec<gpui_kit::Task<()>>,
}

fn input(window: &mut Window, cx: &mut Context<SettingsView>, v: String) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).default_value(v))
}

/// A number field: the stepper and Up/Down move by `step` inside `min..=max` (the store clamps
/// again on save, so typed text out of range is harmless).
fn number(
    window: &mut Window,
    cx: &mut Context<SettingsView>,
    v: String,
    min: f64,
    max: f64,
    step: f64,
) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(v)
            .step(step)
            .min(min)
            .max(max)
    })
}

impl SettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let draft = cx.global::<AppState>().settings.user.clone();
        // A file that is a link to another folder changes without a report: look again now.
        let read = cx.global::<AppState>().store.read_theme_files();
        theme_watch::take(read, true, window, cx);
        theme_watch::ensure(window, cx);
        let mut subs = vec![
            cx.observe_global_in::<theme::ThemeCatalog>(window, |this, window, cx| {
                this.sync_colors(&[], window, cx)
            }),
        ];
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("settings-search")));
        let keymap = cx.new(|cx| KeymapPage::new(window, cx));
        let tools = cx.new(|cx| ToolsPage::new(window, cx));
        let c = &draft.connections;
        let mut this = Self {
            font_family: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Default monospace")
                    .default_value(draft.editor.font_family.clone())
            }),
            font_size: number(window, cx, draft.editor.font_size.to_string(), 8., 32., 1.),
            line_height: number(
                window,
                cx,
                draft.editor.line_height_percent.to_string(),
                100.,
                250.,
                5.,
            ),
            idle_warning: number(
                window,
                cx,
                c.idle_transaction_warning_minutes.to_string(),
                0.,
                1_440.,
                1.,
            ),
            schema_refresh: number(
                window,
                cx,
                c.schema_refresh_minutes.to_string(),
                0.,
                1_440.,
                1.,
            ),
            sql_colors: SqlColors::new(window, &mut subs, cx),
            page_size: number(
                window,
                cx,
                draft.data.page_size.to_string(),
                50.,
                5_000.,
                50.,
            ),
            max_rows: number(
                window,
                cx,
                draft.data.max_result_rows.to_string(),
                100.,
                100_000.,
                100.,
            ),
            null_text: input(window, cx, draft.data.null_text.clone()),
            timezone: input(window, cx, draft.data.timezone.clone()),
            max_sessions: number(window, cx, c.max_sessions.to_string(), 2., 32., 1.),
            timeout: number(
                window,
                cx,
                c.statement_timeout_secs.to_string(),
                0.,
                86_400.,
                5.,
            ),
            history_max: number(
                window,
                cx,
                draft.history.max_entries.to_string(),
                100.,
                1_000_000.,
                1_000.,
            ),
            history_days: number(
                window,
                cx,
                draft.history.max_age_days.to_string(),
                0.,
                36_500.,
                1.,
            ),
            snapshot_minutes: number(
                window,
                cx,
                draft.history.snapshot_minutes.to_string(),
                0.,
                1_440.,
                1.,
            ),
            snapshot_days: number(
                window,
                cx,
                draft.history.snapshot_days.to_string(),
                0.,
                36_500.,
                1.,
            ),
            snapshot_max: number(
                window,
                cx,
                draft.history.snapshot_max_mb.to_string(),
                10.,
                10_000.,
                10.,
            ),
            pastel_hue: number(
                window,
                cx,
                draft.general.pastel_hue.to_string(),
                0.,
                359.,
                5.,
            ),
            tile_url: input(window, cx, draft.map.tile_url.clone()),
            pg_tools_dir: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Search automatically")
                    .default_value(draft.advanced.pg_tools_dir.clone())
            }),
            mysql_tools_dir: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Search automatically")
                    .default_value(draft.advanced.mysql_tools_dir.clone())
            }),
            tile_attribution: input(window, cx, draft.map.tile_attribution.clone()),
            search,
            keymap,
            tools,
            save_focus: cx.focus_handle(),
            page: Page::Appearance,
            modified_only: false,
            scroll: gpui_kit::ScrollHandle::new(),
            _subs: subs,
            _tasks: Vec::new(),
            draft,
        };
        this.sync_colors(&SqlPart::ALL, window, cx);
        this._subs
            .push(cx.observe(&this.keymap, |_, _, cx| cx.notify()));
        this._subs
            .push(cx.observe(&this.tools, |_, _, cx| cx.notify()));
        // Any typed change can alter the modified markers and the unsaved count.
        let inputs = this.inputs().map(|(e, _)| e.clone());
        this._subs.push(cx.subscribe(
            &this.search,
            |this, _, ev: &gpui_kit::component::input::InputEvent, cx| {
                if matches!(ev, gpui_kit::component::input::InputEvent::Change) {
                    this.scroll_to_top();
                    cx.notify();
                }
            },
        ));
        for e in inputs {
            this._subs.push(cx.subscribe(
                &e,
                |_, _, ev: &gpui_kit::component::input::InputEvent, cx| {
                    if matches!(ev, gpui_kit::component::input::InputEvent::Change) {
                        cx.notify();
                    }
                },
            ));
        }
        this
    }

    /// Every text field with the value it shows for `d`.
    fn inputs_for(&self, d: &UserSettings) -> [(&Entity<InputState>, String); 21] {
        [
            (&self.page_size, d.data.page_size.to_string()),
            (&self.max_rows, d.data.max_result_rows.to_string()),
            (&self.null_text, d.data.null_text.clone()),
            (&self.timezone, d.data.timezone.clone()),
            (&self.tile_url, d.map.tile_url.clone()),
            (&self.pg_tools_dir, d.advanced.pg_tools_dir.clone()),
            (&self.mysql_tools_dir, d.advanced.mysql_tools_dir.clone()),
            (&self.tile_attribution, d.map.tile_attribution.clone()),
            (&self.max_sessions, d.connections.max_sessions.to_string()),
            (
                &self.timeout,
                d.connections.statement_timeout_secs.to_string(),
            ),
            (&self.history_max, d.history.max_entries.to_string()),
            (&self.history_days, d.history.max_age_days.to_string()),
            (
                &self.snapshot_minutes,
                d.history.snapshot_minutes.to_string(),
            ),
            (&self.snapshot_days, d.history.snapshot_days.to_string()),
            (&self.snapshot_max, d.history.snapshot_max_mb.to_string()),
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
        ]
    }

    fn inputs(&self) -> [(&Entity<InputState>, String); 21] {
        self.inputs_for(&self.draft)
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
        s.advanced.mysql_tools_dir = text(&self.mysql_tools_dir);
        s.map.tile_attribution = text(&self.tile_attribution);
        s.connections.max_sessions = num(text(&self.max_sessions), s.connections.max_sessions);
        s.connections.statement_timeout_secs =
            num(text(&self.timeout), s.connections.statement_timeout_secs);
        s.history.max_entries = num(text(&self.history_max), s.history.max_entries);
        s.history.max_age_days = num(text(&self.history_days), s.history.max_age_days);
        s.history.snapshot_minutes = num(text(&self.snapshot_minutes), s.history.snapshot_minutes);
        s.history.snapshot_days = num(text(&self.snapshot_days), s.history.snapshot_days);
        s.history.snapshot_max_mb = num(text(&self.snapshot_max), s.history.snapshot_max_mb);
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

    fn unsaved(&self, collected: &UserSettings, cx: &gpui_kit::App) -> usize {
        self.unsaved_keys(collected, cx).len()
            + self.keymap.read(cx).changed()
            + self.tools.read(cx).changed()
    }

    /// Keys whose value differs from what is saved now.
    fn unsaved_keys(&self, collected: &UserSettings, cx: &gpui_kit::App) -> Vec<String> {
        let saved = cx.global::<AppState>().settings.user.flat();
        collected
            .flat()
            .into_iter()
            .filter(|(k, v)| saved.get(k) != Some(v))
            .map(|(k, _)| k)
            .collect()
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
            "snapshot_minutes" => &self.snapshot_minutes,
            "pastel_hue" => &self.pastel_hue,
            "font_family" => &self.font_family,
            "font_size" => &self.font_size,
            "line_height" => &self.line_height,
            "idle_warning" => &self.idle_warning,
            "schema_refresh" => &self.schema_refresh,
            "tile_url" => &self.tile_url,
            "pg_tools_dir" => &self.pg_tools_dir,
            "mysql_tools_dir" => &self.mysql_tools_dir,
            "tile_attribution" => &self.tile_attribution,
            _ => &self.history_max,
        };
        let t = text.to_owned();
        e.update(cx, |s, cx| s.set_value(t, window, cx));
    }

    #[cfg(test)]
    pub fn save_focused_for_test(&self, window: &Window) -> bool {
        self.save_focus.is_focused(window)
    }

    #[cfg(test)]
    pub fn keymap_for_test(&self) -> Entity<KeymapPage> {
        self.keymap.clone()
    }

    #[cfg(test)]
    pub fn tools_for_test(&self) -> Entity<ToolsPage> {
        self.tools.clone()
    }

    #[cfg(test)]
    pub fn save_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save(window, cx);
    }

    #[cfg(test)]
    pub fn unsaved_for_test(&self, cx: &gpui_kit::App) -> Vec<String> {
        self.unsaved_keys(&self.collect(cx), cx)
    }

    /// The labels of the rows on screen (the page, or every match while searching).
    #[cfg(test)]
    pub fn shown_for_test(&self, cx: &gpui_kit::App) -> Vec<&'static str> {
        self.shown(cx).iter().map(|s| s.label).collect()
    }

    #[cfg(test)]
    pub fn show_page_for_test(&mut self, page: Page, cx: &mut Context<Self>) {
        self.show_page(page, cx);
    }

    #[cfg(test)]
    pub fn search_for_test(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let t = text.to_owned();
        self.search.update(cx, |s, cx| s.set_value(t, window, cx));
    }

    #[cfg(test)]
    pub fn modified_only_for_test(&mut self, on: bool) {
        self.modified_only = on;
    }

    #[cfg(test)]
    pub fn reset_page_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_page(window, cx);
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Looked at before anything is written.
        if self.tools.update(cx, |t, cx| t.show_problem(window, cx)) {
            self.search.update(cx, |s, cx| s.set_value("", window, cx));
            return self.show_page(Page::Tools, cx);
        }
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
        let user = &mut cx.global_mut::<AppState>().settings.user;
        let before = std::mem::replace(user, new.clone()).general.theme;
        apply(&new, before, window, cx);
        if let Err(e) = self.keymap.update(cx, |k, cx| k.save(cx)) {
            let notice = Notice::new(Severity::Error, t!("keymap-not-saved"), e.to_string());
            notify(window, cx, notice);
            return;
        }
        if let Err(e) = self.tools.update(cx, |t, cx| t.save(cx)) {
            let notice = Notice::new(Severity::Error, t!("tools-not-saved"), e.to_string());
            notify(window, cx, notice);
            return;
        }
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
        for (e, v) in self.inputs_for(d) {
            if e.read(cx).value().trim() != v.trim() {
                e.update(cx, |s, cx| s.set_value(v, window, cx));
            }
        }
    }

    /// Set settings back to their defaults.
    fn reset_keys(&mut self, keys: &[&str], window: &mut Window, cx: &mut Context<Self>) {
        let mut d = self.collect(cx);
        for key in keys {
            d.reset_key(key);
        }
        self.load_inputs(&d, window, cx);
        self.draft = d;
        let all: &[SqlPart] = if keys.contains(&SQL_COLORS) {
            &SqlPart::ALL
        } else {
            &[]
        };
        self.sync_colors(all, window, cx);
    }

    fn reset(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_keys(&[key], window, cx);
    }

    /// Reset every setting of the page on display.
    fn reset_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = self.page;
        let keys: Vec<&str> = SETTINGS
            .iter()
            .filter(|s| s.page == page)
            .filter_map(|s| s.key)
            .collect();
        self.reset_keys(&keys, window, cx);
    }

    #[cfg(test)]
    pub fn reset_for_test(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.reset(key, window, cx);
    }

    #[cfg(test)]
    pub fn modified_for_test(&self, cx: &gpui_kit::App) -> Vec<String> {
        self.collect(cx).modified_keys()
    }

    fn show_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        self.modified_only = false;
        self.keymap.update(cx, |k, _| k.stop_listening());
        self.scroll_to_top();
        cx.notify();
    }

    fn scroll_to_top(&self) {
        self.scroll.set_offset(gpui_kit::point(px(0.), px(0.)));
    }

    fn searching(&self, cx: &gpui_kit::App) -> bool {
        self.modified_only || !self.search.read(cx).value().trim().is_empty()
    }

    /// The rows on screen: the page, or every match while searching or filtering.
    fn shown(&self, cx: &gpui_kit::App) -> Vec<&'static Setting> {
        let query = self.search.read(cx).value().trim().to_lowercase();
        if !self.searching(cx) {
            return SETTINGS.iter().filter(|s| s.page == self.page).collect();
        }
        let modified = self.collect(cx).modified_keys();
        SETTINGS
            .iter()
            .filter(|s| s.matches(&query))
            .filter(|s| {
                !self.modified_only || s.key.is_some_and(|k| modified.iter().any(|m| m == k))
            })
            .collect()
    }

    fn clear_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.open_alert_dialog(cx, |alert, _, _| {
            alert
                .title("Clear query history?")
                .description("Every saved statement is deleted. This cannot be undone.")
                .ok_text("Clear history")
                .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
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

    /// Close Settings and run `action`, unless there are changes that would be lost or left out.
    fn leave_for(
        &mut self,
        action: Box<dyn gpui_kit::Action>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.unsaved(&self.collect(cx), cx) > 0 {
            let notice = Notice::new(Severity::Warning, t!("archive-save-first"), "");
            return notify(window, cx, notice);
        }
        window.close_dialog(cx);
        window.defer(cx, move |window, cx| window.dispatch_action(action, cx));
    }

    /// Choose the folder of the PostgreSQL client tools, or with `mysql` of MySQL's.
    fn browse_tools(&mut self, mysql: bool, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        self._tasks.push(cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut p))) = rx.await
                && let Some(p) = p.pop()
            {
                this.update_in(cx, |v, window, cx| {
                    let text = p.display().to_string();
                    let input = if mysql {
                        &v.mysql_tools_dir
                    } else {
                        &v.pg_tools_dir
                    };
                    input.update(cx, |s, cx| s.set_value(text, window, cx));
                    cx.notify();
                })
                .ok();
            }
        }));
    }
}

/// Apply the settings that take effect without a restart. `before` is the theme choice they replace.
pub(crate) fn apply(
    s: &UserSettings,
    before: ThemeChoice,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) {
    cx.set_reduce_motion(s.general.reduce_motion);
    // The label font is read at render time; the setting is already in `AppState` by now.
    cx.refresh_windows();
    if s.general.theme == ThemeChoice::System && before == ThemeChoice::System {
        // Follows it already: a switch by the shortcut lasts until the system changes.
        theme::set_dark(theme::is_dark(cx), cx);
    } else {
        theme::init_theme(window, theme::initial_dark(s.general.theme), cx);
    }
    theme_watch::tell(window, cx);
}

/// A colour from a theme file (`#rrggbb[aa]`), or `fallback` when it is missing or unreadable.
fn theme_color(hex: Option<&SharedString>, fallback: Hsla) -> Hsla {
    hex.and_then(|h| gpui_kit::Rgba::try_from(h.as_ref()).ok())
        .map_or(fallback, Hsla::from)
}

/// A row of buttons of which one is on; `on_pick` gets the index clicked.
fn segmented(
    id: &'static str,
    labels: Vec<(SharedString, Option<IconName>)>,
    selected: usize,
    cx: &mut Context<SettingsView>,
    on_pick: fn(&mut SettingsView, usize, &mut Window, &mut Context<SettingsView>),
) -> ButtonGroup {
    let me = cx.entity().downgrade();
    // The chosen segment is filled; the outline style alone does not show a selection.
    ButtonGroup::new(id)
        .small()
        .children(labels.into_iter().enumerate().map(|(i, (label, icon))| {
            let b = Button::new((id, i))
                .label(label)
                .when_some(icon, |b, icon| b.icon(icon))
                .selected(i == selected);
            if i == selected {
                b.primary()
            } else {
                b.outline()
            }
        }))
        .on_click(move |picked: &Vec<usize>, window, cx| {
            if let Some(&i) = picked.first() {
                me.update(cx, |v, cx| {
                    on_pick(v, i, window, cx);
                    cx.notify();
                })
                .ok();
            }
        })
}

impl SettingsView {
    fn text_field(e: &Entity<InputState>, width: f32) -> AnyElement {
        div()
            .w(px(width))
            .child(Input::new(e).small())
            .into_any_element()
    }

    fn number_field(e: &Entity<InputState>, unit: &'static str, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        h_flex()
            .gap_2()
            .items_center()
            .child(div().w(px(130.)).child(NumberInput::new(e).small()))
            .child(div().w(px(52.)).text_xs().text_color(muted).child(unit))
            .into_any_element()
    }

    fn switch(
        id: &'static str,
        on: bool,
        cx: &mut Context<Self>,
        set: fn(&mut UserSettings, bool),
    ) -> AnyElement {
        Switch::new(id)
            .checked(on)
            .on_click(cx.listener(move |this, v: &bool, _, cx| {
                set(&mut this.draft, *v);
                cx.notify();
            }))
            .into_any_element()
    }

    pub(crate) fn pick_theme(
        &mut self,
        dark: bool,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let general = &mut self.draft.general;
        if dark {
            general.dark_theme = name;
        } else {
            general.light_theme = name;
        }
        self.sync_colors(&[], window, cx);
    }

    /// The themes of one mode as small previews: background, text and accent of each.
    fn theme_tiles(&self, dark: bool, cx: &mut Context<Self>) -> AnyElement {
        let current = if dark {
            self.draft.general.dark_theme.clone()
        } else {
            self.draft.general.light_theme.clone()
        };
        let (fallback_bg, fallback_fg) = if dark {
            (
                gpui_kit::rgb(0x18181b).into(),
                gpui_kit::rgb(0xfafafa).into(),
            )
        } else {
            (
                gpui_kit::rgb(0xffffff).into(),
                gpui_kit::rgb(0x09090b).into(),
            )
        };
        let (ring, muted) = (cx.theme().primary, cx.theme().muted_foreground);
        let names = cx.global::<theme::ThemeCatalog>().names(dark);
        let tiles: Vec<AnyElement> = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let cfg = cx.global::<theme::ThemeCatalog>().resolve(name, dark);
                let c = &cfg.colors;
                let bg = theme_color(c.background.as_ref(), fallback_bg);
                let fg = theme_color(c.foreground.as_ref(), fallback_fg);
                let primary = theme_color(c.primary.as_ref(), fg);
                let edge = theme_color(c.border.as_ref(), fg.opacity(0.15));
                let selected = name.as_ref() == current.as_str();
                let id = (if dark { "dark-theme" } else { "light-theme" }, i);
                let pick = name.to_string();
                v_flex()
                    .id(id)
                    .w(px(124.))
                    .gap_1()
                    .cursor_pointer()
                    .child(
                        div()
                            .h(px(58.))
                            .rounded_md()
                            .p(px(2.))
                            .border_2()
                            .border_color(if selected {
                                ring
                            } else {
                                cx.theme().transparent
                            })
                            .child(
                                v_flex()
                                    .size_full()
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(edge)
                                    .bg(bg)
                                    .p_2()
                                    .gap(px(5.))
                                    .child(div().h(px(5.)).w(px(56.)).rounded_full().bg(fg))
                                    .child(
                                        div()
                                            .h(px(5.))
                                            .w(px(80.))
                                            .rounded_full()
                                            .bg(fg.opacity(0.35)),
                                    )
                                    .child(
                                        h_flex()
                                            .gap_1()
                                            .child(
                                                div().h(px(8.)).w(px(28.)).rounded_sm().bg(primary),
                                            )
                                            .child(
                                                div()
                                                    .h(px(8.))
                                                    .w(px(16.))
                                                    .rounded_sm()
                                                    .border_1()
                                                    .border_color(edge),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .px(px(2.))
                            .child(
                                div().flex_1().min_w_0().child(
                                    ui::named_label(name.clone())
                                        .line_clamp(2)
                                        .text_xs()
                                        .when(selected, |d| d.font_medium())
                                        .when(!selected, |d| d.text_color(muted)),
                                ),
                            )
                            .when(selected, |d| {
                                d.child(Icon::new(IconName::Check).size_3().text_color(ring))
                            }),
                    )
                    .hover(|s| s.opacity(0.85))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.pick_theme(dark, pick.clone(), window, cx);
                    }))
                    .into_any_element()
            })
            .collect();
        h_flex()
            .flex_wrap()
            .items_start()
            .gap_x_3()
            .gap_y_3()
            .children(tiles)
            .into_any_element()
    }

    fn hue_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let hue_now: Option<u16> = self.pastel_hue.read(cx).value().trim().parse().ok();
        let (ring, bg) = (cx.theme().foreground, cx.theme().background);
        h_flex()
            .gap_1p5()
            .items_center()
            .children(PASTEL_HUES.into_iter().map(|h| {
                let selected = hue_now.map(|n| n % 360) == Some(h);
                div()
                    .id(("pastel-hue", usize::from(h)))
                    .size(px(22.))
                    .rounded_full()
                    .p(px(2.))
                    .border_2()
                    .border_color(if selected { ring } else { bg })
                    .cursor_pointer()
                    .child(div().size_full().rounded_full().bg(gpui_kit::hsla(
                        f32::from(h) / 360.0,
                        0.75,
                        0.75,
                        1.0,
                    )))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.pastel_hue
                            .update(cx, |s, cx| s.set_value(h.to_string(), window, cx));
                        cx.notify();
                    }))
            }))
            .child(
                div()
                    .ml_2()
                    .w(px(96.))
                    .child(NumberInput::new(&self.pastel_hue).small().suffix("°")),
            )
            .into_any_element()
    }

    /// The control of one row, and whether it needs the full width under the label.
    fn control(&mut self, s: &Setting, cx: &mut Context<Self>) -> (AnyElement, bool) {
        let d = &self.draft;
        let line = |e: AnyElement| (e, false);
        match (s.key, s.label) {
            (Some("general.theme"), _) => {
                let selected = match d.general.theme {
                    ThemeChoice::System => 0,
                    ThemeChoice::Light => 1,
                    ThemeChoice::Dark => 2,
                };
                line(
                    segmented(
                        "theme",
                        vec![
                            ("System".into(), Some(IconName::Monitor)),
                            ("Light".into(), Some(IconName::Sun)),
                            ("Dark".into(), Some(IconName::Moon)),
                        ],
                        selected,
                        cx,
                        |v, i, _, _| {
                            v.draft.general.theme =
                                [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark]
                                    [i.min(2)];
                        },
                    )
                    .into_any_element(),
                )
            }
            (Some("general.light_theme"), _) => (self.theme_tiles(false, cx), true),
            (Some("general.dark_theme"), _) => (self.theme_tiles(true, cx), true),
            (Some("general.pastel_hue"), _) => line(self.hue_picker(cx)),
            (Some("general.ui_font_percent"), _) => {
                let selected = FONT_STEPS
                    .iter()
                    .position(|p| *p == d.general.ui_font_percent)
                    .unwrap_or(usize::MAX);
                line(
                    segmented(
                        "scale",
                        FONT_STEPS
                            .iter()
                            .map(|p| (format!("{p}%").into(), None))
                            .collect(),
                        selected,
                        cx,
                        |v, i, _, _| {
                            if let Some(p) = FONT_STEPS.get(i) {
                                v.draft.general.ui_font_percent = *p;
                            }
                        },
                    )
                    .into_any_element(),
                )
            }
            (Some("editor.font_family"), _) => line(Self::text_field(&self.font_family, 240.)),
            (Some("editor.font_size"), _) => line(Self::number_field(&self.font_size, "px", cx)),
            (Some("editor.line_height_percent"), _) => {
                line(Self::number_field(&self.line_height, "%", cx))
            }
            (Some("general.reduce_motion"), _) => line(Self::switch(
                "reduce-motion",
                d.general.reduce_motion,
                cx,
                |d, v| d.general.reduce_motion = v,
            )),
            (Some("general.regular_label_font"), _) => line(Self::switch(
                "regular-label-font",
                d.general.regular_label_font,
                cx,
                |d, v| d.general.regular_label_font = v,
            )),
            (Some("general.splash_screen"), _) => line(Self::switch(
                "splash-screen",
                d.general.splash_screen,
                cx,
                |d, v| d.general.splash_screen = v,
            )),
            (Some("editor.ligatures"), _) => {
                line(Self::switch("ligatures", d.editor.ligatures, cx, |d, v| {
                    d.editor.ligatures = v
                }))
            }
            (Some(SQL_COLORS), _) => (self.render_sql_colors(cx), true),
            (Some("data.page_size"), _) => line(Self::number_field(&self.page_size, "rows", cx)),
            (Some("data.null_text"), _) => line(Self::text_field(&self.null_text, 140.)),
            (Some("data.fk_open_in_new_tab"), _) => line(Self::switch(
                "fk-new-tab",
                d.data.fk_open_in_new_tab,
                cx,
                |d, v| d.data.fk_open_in_new_tab = v,
            )),
            (Some("data.max_result_rows"), _) => {
                line(Self::number_field(&self.max_rows, "rows", cx))
            }
            (Some("data.timezone"), _) => line(Self::text_field(&self.timezone, 200.)),
            (Some("map.tiles"), _) => line(Self::switch("map-tiles", d.map.tiles, cx, |d, v| {
                d.map.tiles = v
            })),
            (Some("map.tile_url"), _) => line(Self::text_field(&self.tile_url, 320.)),
            (Some("map.tile_attribution"), _) => {
                line(Self::text_field(&self.tile_attribution, 320.))
            }
            (Some("connections.max_sessions"), _) => {
                line(Self::number_field(&self.max_sessions, "sessions", cx))
            }
            (Some("connections.statement_timeout_secs"), _) => {
                line(Self::number_field(&self.timeout, "seconds", cx))
            }
            (Some("connections.idle_transaction_warning_minutes"), _) => {
                line(Self::number_field(&self.idle_warning, "minutes", cx))
            }
            (Some("connections.schema_refresh_minutes"), _) => {
                line(Self::number_field(&self.schema_refresh, "minutes", cx))
            }
            (Some("history.max_entries"), _) => {
                line(Self::number_field(&self.history_max, "entries", cx))
            }
            (Some("history.max_age_days"), _) => {
                line(Self::number_field(&self.history_days, "days", cx))
            }
            (Some("history.snapshot_minutes"), _) => {
                line(Self::number_field(&self.snapshot_minutes, "minutes", cx))
            }
            (Some("history.snapshot_days"), _) => {
                line(Self::number_field(&self.snapshot_days, "days", cx))
            }
            (Some("history.snapshot_max_mb"), _) => {
                line(Self::number_field(&self.snapshot_max, "MiB", cx))
            }
            (Some("advanced.log_level"), _) => {
                let selected = LOG_LEVELS
                    .iter()
                    .position(|l| *l == d.advanced.log_level)
                    .unwrap_or(usize::MAX);
                line(
                    segmented(
                        "log",
                        LOG_LEVELS
                            .iter()
                            .map(|l| (SharedString::from(*l), None))
                            .collect(),
                        selected,
                        cx,
                        |v, i, _, _| {
                            if let Some(l) = LOG_LEVELS.get(i) {
                                v.draft.advanced.log_level = (*l).to_owned();
                            }
                        },
                    )
                    .into_any_element(),
                )
            }
            (Some("advanced.pg_tools_dir"), _) => line(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .w(px(260.))
                            .child(Input::new(&self.pg_tools_dir).small()),
                    )
                    .child(
                        Button::new("browse-pg-tools")
                            .small()
                            .outline()
                            .icon(IconName::FolderOpen)
                            .label("Browse…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.browse_tools(false, window, cx)
                            })),
                    )
                    .into_any_element(),
            ),
            (Some("advanced.mysql_tools_dir"), _) => line(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .w(px(260.))
                            .child(Input::new(&self.mysql_tools_dir).small()),
                    )
                    .child(
                        Button::new("browse-mysql-tools")
                            .small()
                            .outline()
                            .icon(IconName::FolderOpen)
                            .label("Browse…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.browse_tools(true, window, cx)
                            })),
                    )
                    .into_any_element(),
            ),
            (None, THEME_FILES) => {
                let themes_dir = cx.global::<AppState>().store.themes_dir();
                let danger = cx.theme().danger;
                let problems = cx.global::<theme::ThemeCatalog>().problems.clone();
                line(
                    v_flex()
                        .items_end()
                        .gap_1()
                        .child(
                            Button::new("open-themes")
                                .small()
                                .outline()
                                .icon(IconName::FolderOpen)
                                .label("Open themes folder")
                                .on_click(move |_, window, cx| {
                                    // The folder may not exist yet; revealing it is still the
                                    // useful thing.
                                    let _ = std::fs::create_dir_all(&themes_dir);
                                    theme_watch::ensure(window, cx);
                                    cx.reveal_path(&themes_dir)
                                }),
                        )
                        .children(
                            problems
                                .into_iter()
                                .map(|p| ui::named_label(p).text_xs().text_color(danger)),
                        )
                        .into_any_element(),
                )
            }
            (None, CLEAR_HISTORY) => line(
                Button::new("clear-history")
                    .small()
                    .danger()
                    .outline()
                    .icon(IconName::Trash)
                    .label("Clear history…")
                    .on_click(cx.listener(|this, _, window, cx| this.clear_history(window, cx)))
                    .into_any_element(),
            ),
            (None, FOLDERS) => {
                let store = cx.global::<AppState>().store.clone();
                let (cfg_dir, log_dir) = (store.config_dir.clone(), store.log_dir());
                line(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("open-config")
                                .small()
                                .outline()
                                .icon(IconName::FolderOpen)
                                .label("Configuration folder")
                                .on_click(move |_, _, cx| cx.reveal_path(&cfg_dir)),
                        )
                        .child(
                            Button::new("open-logs")
                                .small()
                                .outline()
                                .icon(IconName::FolderOpen)
                                .label("Log folder")
                                .on_click(move |_, _, cx| cx.reveal_path(&log_dir)),
                        )
                        .into_any_element(),
                )
            }
            (None, SHORTCUTS) => line(
                Button::new("change-shortcuts")
                    .small()
                    .outline()
                    .icon(IconName::Keyboard)
                    .label(t!("keymap-change"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.search.update(cx, |s, cx| s.set_value("", window, cx));
                        this.show_page(Page::Keymap, cx);
                    }))
                    .into_any_element(),
            ),
            (None, EXTERNAL_TOOLS) => line(
                Button::new("open-external-tools")
                    .debug_selector(|| "open-external-tools".into())
                    .small()
                    .outline()
                    .icon(IconName::Wrench)
                    .label(t!("tools-edit"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.search.update(cx, |s, cx| s.set_value("", window, cx));
                        this.show_page(Page::Tools, cx);
                    }))
                    .into_any_element(),
            ),
            (None, ARCHIVE) => line(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("export-settings")
                            .debug_selector(|| "export-settings".into())
                            .small()
                            .outline()
                            .label(t!("archive-export-settings"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.leave_for(Box::new(ExportSettings), window, cx)
                            })),
                    )
                    .child(
                        Button::new("import-settings")
                            .debug_selector(|| "import-settings".into())
                            .small()
                            .outline()
                            .label(t!("archive-import-settings"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.leave_for(Box::new(ImportSettings), window, cx)
                            })),
                    )
                    .into_any_element(),
            ),
            (None, ABOUT) => line(
                Button::new("about")
                    .small()
                    .outline()
                    .icon(IconName::Info)
                    .label("About")
                    .on_click(|_, window, cx| crate::help::open_about(window, cx))
                    .into_any_element(),
            ),
            _ => line(div().into_any_element()),
        }
    }

    /// One row: label and description on the left, the control and its reset on the right.
    fn render_row(
        &mut self,
        ix: usize,
        s: &'static Setting,
        modified: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let (control, wide) = self.control(s, cx);
        let theme = cx.theme();
        let (muted, primary) = (theme.muted_foreground, theme.primary);
        let reset = match s.key {
            Some(key) if modified => Button::new(("reset", ix))
                .xsmall()
                .ghost()
                .icon(IconName::Undo2)
                .tooltip(t!("settings-reset"))
                .on_click(cx.listener(move |this, _, window, cx| this.reset(key, window, cx)))
                .into_any_element(),
            _ => div().into_any_element(),
        };
        let text = v_flex()
            .flex_1()
            .min_w_0()
            .gap_0p5()
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(div().text_sm().font_medium().child(s.label))
                    .when(modified, |d| {
                        d.child(div().size(px(6.)).rounded_full().bg(primary))
                    }),
            )
            .child(div().text_xs().text_color(muted).child(s.description));
        let reset_slot = h_flex()
            .w(px(RESET_SLOT))
            .flex_shrink_0()
            .justify_end()
            .child(reset);
        if wide {
            v_flex()
                .px_4()
                .py_3()
                .gap_3()
                .child(h_flex().gap_4().items_start().child(text).child(reset_slot))
                .child(control)
        } else {
            h_flex()
                .px_4()
                .py_3()
                .gap_4()
                .items_center()
                .child(text)
                .child(div().flex_shrink_0().child(control))
                .child(reset_slot)
        }
    }

    fn render_sidebar(&self, searching: bool, modified: &[String], cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let (active_bg, active_fg, hover) = (
            theme.sidebar_accent,
            theme.sidebar_accent_foreground,
            theme.sidebar_accent.opacity(0.6),
        );
        let own_keys = self.keymap.read(cx).draft().entries.len();
        let count = |p: Page| {
            if p == Page::Keymap {
                return own_keys;
            }
            SETTINGS
                .iter()
                .filter(|s| s.page == p)
                .filter_map(|s| s.key)
                .filter(|k| modified.iter().any(|m| m == k))
                .count()
        };
        let nav = v_flex().gap_0p5().children(Page::ALL.into_iter().map(|p| {
            let active = !searching && self.page == p;
            let n = count(p);
            h_flex()
                .id(("settings-page", p as usize))
                .px_2()
                .py(px(6.))
                .gap_2()
                .items_center()
                .rounded_md()
                .cursor_pointer()
                .text_sm()
                .when(active, |d| {
                    d.bg(active_bg).text_color(active_fg).font_medium()
                })
                .when(!active, |d| d.text_color(fg).hover(|s| s.bg(hover)))
                .child(Icon::new(p.icon()).size_4().text_color(if active {
                    active_fg
                } else {
                    muted
                }))
                .child(div().flex_1().child(p.label()))
                .when(n > 0, |d| {
                    d.child(div().text_xs().text_color(muted).child(n.to_string()))
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.search.update(cx, |s, cx| s.set_value("", window, cx));
                    this.show_page(p, cx);
                }))
        }));
        v_flex()
            .w(px(220.))
            .h_full()
            .flex_shrink_0()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .p_3()
            .gap_3()
            .child(
                div()
                    .px_1()
                    .pt_1()
                    .text_lg()
                    .font_semibold()
                    .child(t!("settings-title")),
            )
            .child(
                Input::new(&self.search)
                    .small()
                    .prefix(Icon::new(IconName::Search).size_4().text_color(muted))
                    .cleanable(true),
            )
            .child(nav)
            .child(div().flex_1())
            .child(
                h_flex()
                    .px_1()
                    .gap_2()
                    .items_center()
                    .child(
                        Switch::new("modified-only")
                            .checked(self.modified_only)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                this.modified_only = *v;
                                this.scroll_to_top();
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(if modified.is_empty() {
                                t!("settings-modified-only")
                            } else {
                                format!("{} ({})", t!("settings-modified-only"), modified.len())
                            }),
                    ),
            )
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sql_colors.find_focus(window, cx);
        let collected = self.collect(cx);
        let modified = collected.modified_keys();
        let unsaved = self.unsaved(&collected, cx);
        let searching = self.searching(cx);
        let shown = self.shown(cx);
        let page = self.page;

        // Header: the page, or what the search found.
        let page_modified = SETTINGS
            .iter()
            .filter(|s| s.page == page)
            .filter_map(|s| s.key)
            .any(|k| modified.iter().any(|m| m == k));
        let (title, subtitle): (String, String) = if searching {
            let what = if self.modified_only {
                "Changed from the default"
            } else {
                "Search results"
            };
            let n = shown.iter().filter(|s| s.key.is_some()).count();
            (
                what.to_owned(),
                format!("{n} setting{}", if n == 1 { "" } else { "s" }),
            )
        } else {
            (page.label(), page.description().to_owned())
        };
        let theme = cx.theme().clone();
        let header = h_flex()
            .px_6()
            .pt_5()
            .pb_4()
            // The dialog's close button sits in this corner.
            .pr(px(56.))
            .gap_3()
            .items_start()
            .child(
                v_flex()
                    .flex_1()
                    .gap_1()
                    .child(div().text_xl().font_semibold().child(title))
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(subtitle),
                    ),
            )
            .when(!searching && page_modified, |d| {
                d.child(
                    Button::new("reset-page")
                        .small()
                        .ghost()
                        .icon(IconName::Undo2)
                        .label("Reset page")
                        .on_click(cx.listener(|this, _, window, cx| this.reset_page(window, cx))),
                )
            });

        // Groups of rows, each a card under its title; while searching, pages head their groups.
        let mut body = v_flex().px_6().pb_6().gap_5();
        if shown.is_empty() {
            body = body.child(
                v_flex()
                    .py_16()
                    .gap_2()
                    .items_center()
                    .child(
                        Icon::new(IconName::Search)
                            .size_6()
                            .text_color(theme.muted_foreground),
                    )
                    .child(div().text_sm().child(t!("settings-nothing-found")))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Try another word, or clear the search."),
                    ),
            );
        }
        let mut i = 0;
        let mut last_page = None;
        while i < shown.len() {
            let first = shown[i];
            let mut j = i;
            while j < shown.len() && shown[j].page == first.page && shown[j].group == first.group {
                j += 1;
            }
            if searching && last_page != Some(first.page) {
                last_page = Some(first.page);
                body = body.child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .text_sm()
                        .font_semibold()
                        .child(
                            Icon::new(first.page.icon())
                                .size_4()
                                .text_color(theme.muted_foreground),
                        )
                        .child(first.page.label()),
                );
            }
            let mut card = v_flex()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(theme.background);
            for (n, s) in shown[i..j].iter().enumerate() {
                let ix = SETTINGS
                    .iter()
                    .position(|x| std::ptr::eq(x, *s))
                    .unwrap_or(0);
                let is_modified = s.key.is_some_and(|k| modified.iter().any(|m| m == k));
                let row = self.render_row(ix, s, is_modified, cx);
                card = card.child(if n == 0 {
                    row
                } else {
                    row.border_t_1().border_color(theme.border)
                });
            }
            body = body.child(
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .px_1()
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child(first.group.to_uppercase()),
                    )
                    .child(card),
            );
            i = j;
        }

        let footer = h_flex()
            .px_6()
            .py_3()
            .gap_2()
            .items_center()
            .border_t_1()
            .border_color(theme.border)
            .child(if unsaved > 0 {
                h_flex()
                    .gap_2()
                    .items_center()
                    .text_sm()
                    .child(div().size(px(8.)).rounded_full().bg(theme.warning))
                    .child(format!(
                        "{unsaved} unsaved change{}",
                        if unsaved == 1 { "" } else { "s" }
                    ))
            } else {
                h_flex()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("No unsaved changes")
            })
            .child(div().flex_1())
            .child(
                Button::new("settings-cancel")
                    .outline()
                    .label(t!("settings-cancel"))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                Button::new("settings-save")
                    .primary()
                    .track_focus(&self.save_focus)
                    .label(t!("settings-save"))
                    .disabled(unsaved == 0)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            );

        let max_h = (window.viewport_size().height - px(64.)).max(px(320.));
        let sidebar = self.render_sidebar(searching, &modified, cx);
        h_flex()
            .id("settings")
            .key_context(crate::keymap::CTX_SETTINGS)
            .w_full()
            .h(px(DIALOG_HEIGHT))
            .max_h(max_h)
            .overflow_hidden()
            .child(sidebar)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .bg(theme.secondary.opacity(0.35))
                    .child(header)
                    .child(if page == Page::Keymap && !searching {
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(self.keymap.clone())
                            .into_any_element()
                    } else if page == Page::Tools && !searching {
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(self.tools.clone())
                            .into_any_element()
                    } else {
                        div()
                            .id("settings-form")
                            .track_scroll(&self.scroll)
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(body)
                            .into_any_element()
                    })
                    .child(footer.bg(theme.background)),
            )
    }
}

/// What a key of `settings.toml` is called here; the key itself if it has no row.
pub(crate) fn label_of(key: &str) -> String {
    if let Some(color) = key.strip_prefix("editor.colors.")
        && let Some((mode, part)) = color.split_once('.')
        && let Some(part) = SqlPart::ALL.into_iter().find(|p| p.key() == part)
    {
        let part = part_label(part);
        return match mode {
            "dark" => t!("archive-color-dark", part = part),
            _ => t!("archive-color-light", part = part),
        };
    }
    if let Some(rule) = key.strip_prefix("guard.") {
        return t!("archive-rule", rule = rule);
    }
    let row = SETTINGS.iter().find(|s| s.key == Some(key));
    row.map_or(key, |s| s.label).to_string()
}

/// Open the settings dialog with `query` typed into its search box.
pub fn open_settings_for(query: &str, window: &mut Window, cx: &mut gpui_kit::App) {
    let view = cx.new(|cx| SettingsView::new(window, cx));
    let q = query.to_owned();
    view.update(cx, |v, cx| {
        v.search.update(cx, |s, cx| s.set_value(q, window, cx));
    });
    open(view, window, cx);
}

pub fn open_settings_page(
    page: Page,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Entity<SettingsView> {
    let view = cx.new(|cx| SettingsView::new(window, cx));
    view.update(cx, |v, cx| v.show_page(page, cx));
    open(view.clone(), window, cx);
    view
}

pub fn open_settings(window: &mut Window, cx: &mut gpui_kit::App) {
    let view = cx.new(|cx| SettingsView::new(window, cx));
    open(view, window, cx);
}

fn open(view: Entity<SettingsView>, window: &mut Window, cx: &mut gpui_kit::App) {
    window.open_dialog(cx, move |d, _, _| {
        // The view draws its own title, sidebar and footer edge to edge.
        d.width(px(DIALOG_WIDTH)).p_0().child(view.clone())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_stored_setting_has_one_row_and_rows_are_grouped_in_order() {
        let keys: Vec<&str> = SETTINGS.iter().filter_map(|s| s.key).collect();
        let unique: std::collections::BTreeSet<&str> = keys.iter().copied().collect();
        assert_eq!(keys.len(), unique.len(), "a key has two rows");
        // Guard rules and parameter switches are edited elsewhere (and in the file).
        let flat = UserSettings::default().flat();
        for k in flat
            .keys()
            .filter(|k| !k.starts_with("guard.") && !k.starts_with("parameters."))
        {
            assert!(unique.contains(k.as_str()), "no row for {k}");
        }
        for k in &keys {
            assert!(flat.contains_key(*k), "{k} is not a stored setting");
        }
        // A page's groups are contiguous, and pages come in sidebar order.
        let mut seen: Vec<(usize, &str)> = Vec::new();
        for s in SETTINGS {
            let at = (
                Page::ALL.iter().position(|p| *p == s.page).unwrap_or(0),
                s.group,
            );
            if seen.last() != Some(&at) {
                assert!(!seen.contains(&at), "group {:?} is split", at);
                if let Some(last) = seen.last() {
                    assert!(last.0 <= at.0, "pages out of order at {}", s.label);
                }
                seen.push(at);
            }
        }
    }

    #[test]
    fn search_matches_label_description_group_and_key() {
        let hit = |q: &str| -> Vec<&str> {
            SETTINGS
                .iter()
                .filter(|s| s.matches(&q.to_lowercase()))
                .map(|s| s.label)
                .collect()
        };
        assert_eq!(hit("Rows per page"), ["Rows per page"]);
        assert!(hit("data.page_size").contains(&"Rows per page"));
        assert!(hit("pg_dump").contains(&"PostgreSQL client tools folder"));
        assert!(hit("maps").contains(&"Map tile URL template"));
        assert!(hit("zzzz").is_empty());
    }
}
