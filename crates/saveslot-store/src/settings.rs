//! `settings.toml`: user preferences. Versioned, atomically written, and forgiving: a missing file
//! gives defaults (and a file holding only the version is written, see `load_settings`), unknown or
//! missing keys are ignored/filled, out-of-range values are clamped, and an unreadable file is
//! moved aside (never silently overwritten) while defaults are used.

use std::collections::BTreeMap;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::newer::Format;
use crate::{Store, StoreError, atomic_write};

mod colors;
pub use colors::{EditorColors, NotAColor, PartColors, Rgb, SqlPart};

/// Version 2: the default theme moved from SaveSlot Pastel to SaveSlot Pixel (see `migrate`).
pub const SETTINGS_VERSION: u32 = 2;
pub(crate) const FORMAT: Format = Format {
    file: "settings.toml",
    version: SETTINGS_VERSION,
    needs: "0.8.0",
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    /// The operating system's mode, also when it changes. The shortcut switches until then.
    System,
    Light,
    #[default]
    Dark,
}

/// The built-in SaveSlot Pixel themes (square controls, the logo's colours).
pub const PIXEL_LIGHT_THEME: &str = "SaveSlot Pixel Light";
pub const PIXEL_DARK_THEME: &str = "SaveSlot Pixel Dark";
/// The built-in SaveSlot Pastel themes, generated from `general.pastel_hue`.
pub const PASTEL_LIGHT_THEME: &str = "SaveSlot Pastel Light";
pub const PASTEL_DARK_THEME: &str = "SaveSlot Pastel Dark";
/// The built-in high-contrast themes.
pub const HIGH_CONTRAST_LIGHT_THEME: &str = "SaveSlot High Contrast Light";
pub const HIGH_CONTRAST_DARK_THEME: &str = "SaveSlot High Contrast Dark";
/// Built-in theme used in light mode unless `general.light_theme` names another.
pub const DEFAULT_LIGHT_THEME: &str = PIXEL_LIGHT_THEME;
/// Built-in theme used in dark mode unless `general.dark_theme` names another.
pub const DEFAULT_DARK_THEME: &str = PIXEL_DARK_THEME;
/// Hue (degrees) of the SaveSlot pastel themes unless `general.pastel_hue` says otherwise (lavender).
pub const DEFAULT_PASTEL_HUE: u16 = 250;
/// Theme names longer than this are not real names (a pasted file, say): back to the default.
const MAX_THEME_NAME: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
    pub theme: ThemeChoice,
    /// Name of the theme used in light mode (built-in, or from a file in `<config>/themes/`).
    pub light_theme: String,
    /// Name of the theme used in dark mode.
    pub dark_theme: String,
    /// Hue (0–359 degrees) the SaveSlot pastel themes, light and dark, are generated from.
    pub pastel_hue: u16,
    /// Interface scale in percent (100–200).
    pub ui_font_percent: u32,
    /// Show animations as still pictures (ADR-057).
    pub reduce_motion: bool,
    /// Show labels in the regular font even with a SaveSlot Pixel theme.
    pub regular_label_font: bool,
    /// Play the splash screen when SaveSlot starts.
    pub splash_screen: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Editor {
    /// Font of the SQL editor; empty = the platform's monospace font.
    pub font_family: String,
    /// Size in pixels at 100 % interface size (8–32).
    pub font_size: u32,
    /// Line height in percent of the font size (100–250).
    pub line_height_percent: u32,
    /// Combine glyph sequences such as `->` into ligatures (font permitting).
    pub ligatures: bool,
    /// The user's own colours for SQL, on top of the theme's.
    pub colors: EditorColors,
}

/// Keys `[parameters]` accepts.
pub const PARAMETER_KEYS: &[&str] = &[
    "postgres-colon-named",
    "postgres-question-mark",
    "postgres-dollar-brace",
    "cockroachdb-colon-named",
    "cockroachdb-question-mark",
    "cockroachdb-dollar-brace",
    "sqlite-colon-named",
    "sqlite-question-mark",
    "sqlite-dollar-brace",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Data {
    /// Rows per page in the table viewer.
    pub page_size: usize,
    /// Default row cap for query results.
    pub max_result_rows: usize,
    /// How NULL is displayed in grids.
    pub null_text: String,
    /// `TimeZone` for new sessions (an IANA name such as `UTC` or `Europe/Berlin`).
    pub timezone: String,
    /// Foreign-key navigation opens a new tab each time instead of reusing the table's open tab.
    pub fk_open_in_new_tab: bool,
}

/// The geo viewer's background map (ADR-048). Off by default: nothing is fetched until the user
/// turns tiles on and gives a tile server's URL template.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Map {
    /// Draw tiles under geometry in Web Mercator.
    pub tiles: bool,
    /// XYZ URL template with `{z}`, `{x}` and `{y}`, e.g. `https://tile.example.org/{z}/{x}/{y}.png`.
    pub tile_url: String,
    /// Shown in the map's corner, as tile providers require.
    pub tile_attribution: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Connections {
    /// Metadata sessions per profile.
    pub max_sessions: usize,
    /// `statement_timeout` for new sessions in seconds; 0 = off.
    pub statement_timeout_secs: u64,
    /// Warn when a console has had a transaction open and idle this many minutes; 0 = never.
    pub idle_transaction_warning_minutes: u64,
    /// Re-check the schemas of open databases for outside changes this often (minutes); 0 = only
    /// on connect, after your own DDL and on refresh.
    pub schema_refresh_minutes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    pub max_entries: usize,
    /// Delete entries older than this many days at startup; 0 keeps them until the count limit.
    pub max_age_days: u64,
    /// Local history of files and consoles: a snapshot this often while editing; 0 turns those off.
    pub snapshot_minutes: u64,
    /// Unlabelled snapshots older than this many days are deleted; 0 keeps them.
    pub snapshot_days: u32,
    /// The most space the snapshots' texts take, in MiB; the oldest unlabelled go first.
    pub snapshot_max_mb: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Advanced {
    /// `error`, `warn`, `info`, `debug` or `trace` (read at startup).
    pub log_level: String,
    /// The folder holding `pg_dump`, `pg_restore` and `psql`; empty searches `PATH` and the usual
    /// install locations (Phase 13g).
    pub pg_tools_dir: String,
    /// The same for `mysqldump`/`mysql` and `mariadb-dump`/`mariadb` (16i).
    pub mysql_tools_dir: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserSettings {
    pub version: u32,
    pub general: General,
    pub editor: Editor,
    pub data: Data,
    pub map: Map,
    pub connections: Connections,
    pub history: History,
    pub advanced: Advanced,
    /// Guard-rail overrides: `<tag>-<class> = "allow" | "confirm" | "block"` (ADR-026). Edited in
    /// the file; absent keys keep the built-in rule.
    pub guard: BTreeMap<String, String>,
    /// Which query-parameter notations each dialect recognises (ADR-029):
    /// `<dialect>-<notation> = true | false`, with dialect `postgres`, `cockroachdb` or `sqlite`
    /// and notation `colon-named`, `question-mark` or `dollar-brace`. Absent keys keep the default.
    pub parameters: BTreeMap<String, bool>,
    /// Shortcuts of SaveSlot 0.9 and older, keys to action name. Read to move them to `keymap.toml`,
    /// and never written.
    #[serde(skip_serializing)]
    pub keybindings: BTreeMap<String, String>,
}

impl Default for General {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::Dark,
            light_theme: DEFAULT_LIGHT_THEME.into(),
            dark_theme: DEFAULT_DARK_THEME.into(),
            pastel_hue: DEFAULT_PASTEL_HUE,
            ui_font_percent: 100,
            reduce_motion: false,
            regular_label_font: false,
            splash_screen: true,
        }
    }
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            font_family: String::new(),
            font_size: 13,
            line_height_percent: 150,
            ligatures: false,
            colors: EditorColors::default(),
        }
    }
}

impl Default for Data {
    fn default() -> Self {
        Self {
            page_size: 500,
            max_result_rows: 1_000,
            null_text: "NULL".into(),
            timezone: "UTC".into(),
            fk_open_in_new_tab: false,
        }
    }
}

impl Default for Connections {
    fn default() -> Self {
        Self {
            max_sessions: 8,
            statement_timeout_secs: 0,
            idle_transaction_warning_minutes: 5,
            schema_refresh_minutes: 0,
        }
    }
}

impl Default for History {
    fn default() -> Self {
        Self {
            max_entries: crate::DEFAULT_MAX_ENTRIES,
            max_age_days: 0,
            snapshot_minutes: 5,
            snapshot_days: 30,
            snapshot_max_mb: 200,
        }
    }
}

impl Default for Advanced {
    fn default() -> Self {
        Self {
            log_level: "info".into(),
            pg_tools_dir: String::new(),
            mysql_tools_dir: String::new(),
        }
    }
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            general: General::default(),
            editor: Editor::default(),
            data: Data::default(),
            map: Map::default(),
            connections: Connections::default(),
            history: History::default(),
            advanced: Advanced::default(),
            guard: BTreeMap::new(),
            parameters: BTreeMap::new(),
            keybindings: BTreeMap::new(),
        }
    }
}

/// Characters allowed in a time zone name. The name is placed in a `SET TimeZone` statement, so
/// anything else (quotes, semicolons, spaces) is rejected rather than escaped.
fn valid_timezone(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '/' | '+' | '-' | ':'))
}

impl UserSettings {
    /// Clamp every value into its supported range and repair invalid text.
    pub fn sanitized(mut self) -> Self {
        let d = Self::default();
        self.version = SETTINGS_VERSION;
        self.general.ui_font_percent = self.general.ui_font_percent.clamp(100, 200);
        self.general.pastel_hue %= 360;
        let bad_name = |n: &str| n.trim().is_empty() || n.chars().count() > MAX_THEME_NAME;
        if bad_name(&self.general.light_theme) {
            self.general.light_theme = d.general.light_theme;
        }
        if bad_name(&self.general.dark_theme) {
            self.general.dark_theme = d.general.dark_theme;
        }
        self.editor.font_size = self.editor.font_size.clamp(8, 32);
        self.editor.line_height_percent = self.editor.line_height_percent.clamp(100, 250);
        self.editor.font_family = self.editor.font_family.trim().chars().take(100).collect();
        self.data.page_size = self.data.page_size.clamp(50, 5_000);
        self.data.max_result_rows = self.data.max_result_rows.clamp(100, 100_000);
        if self.data.null_text.chars().count() > 16 {
            self.data.null_text = self.data.null_text.chars().take(16).collect();
        }
        if !valid_timezone(&self.data.timezone) {
            self.data.timezone = d.data.timezone;
        }
        self.map.tile_url = self.map.tile_url.trim().chars().take(500).collect();
        self.map.tile_attribution = self.map.tile_attribution.trim().chars().take(200).collect();
        self.advanced.pg_tools_dir = self
            .advanced
            .pg_tools_dir
            .trim()
            .chars()
            .take(1000)
            .collect();
        self.advanced.mysql_tools_dir = self
            .advanced
            .mysql_tools_dir
            .trim()
            .chars()
            .take(1000)
            .collect();
        self.connections.max_sessions = self.connections.max_sessions.clamp(2, 32);
        self.connections.statement_timeout_secs =
            self.connections.statement_timeout_secs.min(86_400);
        self.connections.idle_transaction_warning_minutes =
            self.connections.idle_transaction_warning_minutes.min(1_440);
        self.connections.schema_refresh_minutes =
            self.connections.schema_refresh_minutes.min(1_440);
        self.history.max_entries = self.history.max_entries.clamp(100, 1_000_000);
        self.history.max_age_days = self.history.max_age_days.min(36_500);
        self.history.snapshot_minutes = self.history.snapshot_minutes.min(1_440);
        self.history.snapshot_days = self.history.snapshot_days.min(36_500);
        self.history.snapshot_max_mb = self.history.snapshot_max_mb.clamp(10, 10_000);
        saveslot_core::GuardRules::sanitize_table(&mut self.guard);
        self.parameters
            .retain(|k, _| PARAMETER_KEYS.contains(&k.as_str()));
        if !["error", "warn", "info", "debug", "trace"].contains(&self.advanced.log_level.as_str())
        {
            self.advanced.log_level = d.advanced.log_level;
        }
        self
    }

    /// Every setting as `section.key` → value (the keys the Settings window edits).
    pub fn flat(&self) -> BTreeMap<String, toml::Value> {
        let mut out = BTreeMap::new();
        if let Ok(toml::Value::Table(t)) = toml::Value::try_from(self) {
            for (section, v) in t {
                if let toml::Value::Table(inner) = v {
                    for (k, v) in inner {
                        out.insert(format!("{section}.{k}"), v);
                    }
                }
            }
        }
        out
    }

    /// Keys whose value differs from the default.
    pub fn modified_keys(&self) -> Vec<String> {
        let defaults = Self::default().flat();
        self.flat()
            .into_iter()
            .filter(|(k, v)| defaults.get(k) != Some(v))
            .map(|(k, _)| k)
            .collect()
    }

    /// Set `key` (`section.key`) back to its default. Unknown keys change nothing.
    pub fn reset_key(&mut self, key: &str) {
        let Some(default) = Self::default().flat().remove(key) else {
            return;
        };
        let Some((section, name)) = key.split_once('.') else {
            return;
        };
        let Ok(toml::Value::Table(mut t)) = toml::Value::try_from(&*self) else {
            return;
        };
        if let Some(toml::Value::Table(inner)) = t.get_mut(section) {
            inner.insert(name.to_owned(), default);
        }
        if let Ok(s) = toml::Value::Table(t).try_into::<UserSettings>() {
            *self = s.sanitized();
        }
    }

    /// Put the session-level settings into a profile used to open a connection ("applies to new
    /// connections"). Call on a copy: the keys are not meant to be saved.
    pub fn apply_to_profile(&self, p: &mut saveslot_core::ConnectionProfile) {
        p.options.insert(
            saveslot_core::OPT_TIMEZONE.into(),
            self.data.timezone.clone(),
        );
        p.options.insert(
            saveslot_core::OPT_STATEMENT_TIMEOUT_MS.into(),
            (self.connections.statement_timeout_secs * 1_000).to_string(),
        );
    }
}

#[derive(Debug, Default)]
pub struct LoadedSettings {
    pub settings: UserSettings,
    /// Set when the file could not be used, for the UI to show once.
    pub notice: Option<String>,
    /// Set when an upgrading user on SaveSlot Pastel (the old default) was moved to SaveSlot
    /// Pixel, for the UI to tell them once.
    pub moved_to_pixel: bool,
}

/// What `UserSettings` cannot tell once defaults are filled in: the file's format version and
/// which theme slots it names.
#[derive(Deserialize)]
struct RawFile {
    version: Option<u32>,
    #[serde(default)]
    general: RawGeneral,
}

#[derive(Deserialize, Default)]
struct RawGeneral {
    light_theme: Option<String>,
    dark_theme: Option<String>,
}

/// Bring a settings file written by an older SaveSlot up to date. Returns whether the user was
/// moved to SaveSlot Pixel.
///
/// Version 1 to 2: a slot on the old default, SaveSlot Pastel, moves to SaveSlot Pixel, each slot
/// on its own. A slot the file does not name was on the default too; it already reads as Pixel (the
/// new default) but counts as moved. Any other theme, and every version 2 file, is left alone. A
/// file without a `version` key predates the key: version 1.
fn migrate(settings: &mut UserSettings, raw: &RawFile) -> bool {
    if raw.version.unwrap_or(1) >= 2 {
        return false;
    }
    let mut moved = false;
    for (slot, named, pastel, pixel) in [
        (
            &mut settings.general.light_theme,
            raw.general.light_theme.is_some(),
            PASTEL_LIGHT_THEME,
            PIXEL_LIGHT_THEME,
        ),
        (
            &mut settings.general.dark_theme,
            raw.general.dark_theme.is_some(),
            PASTEL_DARK_THEME,
            PIXEL_DARK_THEME,
        ),
    ] {
        if !named || slot == pastel {
            *slot = pixel.into();
            moved = true;
        }
    }
    moved
}

impl Store {
    fn settings_path(&self) -> std::path::PathBuf {
        self.config_dir.join("settings.toml")
    }

    /// Defaults when there is no `settings.toml`. Version 1 wrote the file only when the user saved
    /// settings, so earlier SaveSlot state without one (`connections.toml`, `saveslot.db`) is a
    /// user on the old default theme, SaveSlot Pastel: moved to Pixel. A brand-new install starts
    /// on Pixel with nothing to tell. Either way a file holding only the version is written (the
    /// settings stay defaults), so the next start, when `saveslot.db` exists, is not taken for an
    /// upgrade. Call it before `open_db`, which creates `saveslot.db`.
    fn first_settings(&self) -> LoadedSettings {
        let moved_to_pixel = self.config_dir.join("connections.toml").exists()
            || self.data_dir.join("saveslot.db").exists();
        let marker = format!(
            "version = {SETTINGS_VERSION}\nneeds = \"{}\"\n",
            FORMAT.needs
        );
        if let Err(e) = atomic_write(&self.settings_path(), marker.as_bytes(), false) {
            // The next start decides again, which is safe.
            tracing::warn!("could not write settings.toml: {e}");
        }
        LoadedSettings {
            settings: UserSettings::default(),
            notice: None,
            moved_to_pixel,
        }
    }

    pub fn load_settings(&self) -> LoadedSettings {
        if let Some(newer) = self.newer_config_file(&FORMAT) {
            return LoadedSettings {
                settings: UserSettings::default(),
                notice: Some(newer.to_string()),
                moved_to_pixel: false,
            };
        }
        let path = self.settings_path();
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return self.first_settings(),
            Err(e) => {
                return LoadedSettings {
                    settings: UserSettings::default(),
                    notice: Some(format!("Could not read settings.toml: {e}")),
                    moved_to_pixel: false,
                };
            }
        };
        match toml::from_str::<UserSettings>(&text) {
            Ok(s) => {
                // `sanitized` stamps the current version, so read where the file came from first.
                let raw = toml::from_str::<RawFile>(&text).unwrap_or(RawFile {
                    version: Some(SETTINGS_VERSION),
                    general: RawGeneral::default(),
                });
                let mut settings = s.sanitized();
                let moved_to_pixel = migrate(&mut settings, &raw);
                if moved_to_pixel && let Err(e) = self.save_settings(&settings) {
                    // The next start migrates again, which is safe.
                    tracing::warn!("could not write the migrated settings.toml: {e}");
                }
                LoadedSettings {
                    settings,
                    notice: None,
                    moved_to_pixel,
                }
            }
            Err(e) => {
                let why = e.message();
                let ts = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                let mut moved = path.as_os_str().to_owned();
                moved.push(format!(".corrupt-{ts}"));
                let moved = std::path::PathBuf::from(moved);
                let _ = fs::rename(&path, &moved);
                LoadedSettings {
                    settings: UserSettings::default(),
                    notice: Some(format!(
                        "settings.toml was ignored because it is corrupt ({why}). It was kept as {}.",
                        moved
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("a .corrupt file")
                    )),
                    moved_to_pixel: false,
                }
            }
        }
    }

    /// Write `settings`, keeping the comments, key order and formatting of the existing file:
    /// only values that changed are touched. Without a usable existing file a fresh one is written.
    pub fn save_settings(&self, settings: &UserSettings) -> Result<(), StoreError> {
        if let Some(newer) = self.newer_config_file(&FORMAT) {
            return Err(StoreError::Newer(newer));
        }
        let existing = fs::read_to_string(self.settings_path()).unwrap_or_default();
        let text = text(&existing, settings)?;
        atomic_write(&self.settings_path(), text.as_bytes(), true)?;
        Ok(())
    }
}

impl Store {
    /// Drop `[keybindings]` from the file, once its shortcuts are in `keymap.toml`.
    pub fn remove_keybindings(&self) -> Result<(), StoreError> {
        if let Some(newer) = self.newer_config_file(&FORMAT) {
            return Err(StoreError::Newer(newer));
        }
        let mut doc: toml_edit::DocumentMut = fs::read_to_string(self.settings_path())?
            .parse()
            .map_err(|e: toml_edit::TomlError| StoreError::Invalid(e.message().to_owned()))?;
        if doc.remove("keybindings").is_some() {
            atomic_write(&self.settings_path(), doc.to_string().as_bytes(), true)?;
        }
        Ok(())
    }
}

/// The settings of a file's `text`.
pub(crate) fn parse(text: &str) -> Result<UserSettings, toml::de::Error> {
    let settings: UserSettings = toml::from_str(text)?;
    let mut settings = settings.sanitized();
    if let Ok(raw) = toml::from_str::<RawFile>(text) {
        migrate(&mut settings, &raw);
    }
    Ok(settings)
}

/// The file's text with `settings`, keeping the comments, key order and formatting of `existing`:
/// only values that changed are touched. If that cannot be used, a fresh one.
pub(crate) fn text(existing: &str, settings: &UserSettings) -> Result<String, StoreError> {
    let settings = settings.clone().sanitized();
    let mut doc = match existing.parse::<toml_edit::DocumentMut>() {
        Ok(mut doc) if !existing.trim().is_empty() => {
            merge_into(&mut doc, &settings);
            doc
        }
        _ => {
            let mut doc: toml_edit::DocumentMut = toml::to_string_pretty(&settings)
                .map_err(|e| StoreError::Serialize(e.to_string()))?
                .parse()
                .map_err(|e: toml_edit::TomlError| StoreError::Serialize(e.to_string()))?;
            // Written once more without the sections that would be empty.
            if let Some(editor) = doc["editor"].as_table_mut() {
                editor.remove("colors");
                colors::merge(editor, &settings.editor.colors);
            }
            doc
        }
    };
    doc["needs"] = toml_edit::value(FORMAT.needs);
    Ok(doc.to_string())
}

const COLORS: &str = "editor.colors";

/// [`UserSettings::flat`] with each own colour by itself: `editor.colors.dark.string`.
pub(crate) fn flat_with_colors(settings: &UserSettings) -> BTreeMap<String, toml::Value> {
    let mut all = settings.flat();
    if let Some(toml::Value::Table(modes)) = all.remove(COLORS) {
        for (mode, colors) in modes {
            for (part, color) in colors.as_table().into_iter().flatten() {
                all.insert(format!("{COLORS}.{mode}.{part}"), color.clone());
            }
        }
    }
    all
}

/// `settings` with `value` for `key`, which is one of [`flat_with_colors`]. `None` if the value is
/// of another kind.
pub(crate) fn with(
    settings: &UserSettings,
    key: &str,
    value: &toml::Value,
) -> Option<UserSettings> {
    let place: Vec<&str> = match key.strip_prefix(COLORS).and_then(|r| r.strip_prefix('.')) {
        Some(color) => ["editor", "colors"]
            .into_iter()
            .chain(color.split('.'))
            .collect(),
        None => key.splitn(2, '.').collect(),
    };
    let (name, sections) = place.split_last()?;
    let mut all = toml::Table::try_from(settings).ok()?;
    let mut table = &mut all;
    for section in sections {
        let empty = || toml::Value::Table(toml::Table::new());
        table = table.entry(*section).or_insert_with(empty).as_table_mut()?;
    }
    table.insert((*name).to_string(), value.clone());
    let changed: UserSettings = all.try_into().ok()?;
    Some(changed.sanitized())
}

/// Update `doc` to hold `settings`, replacing only values that differ.
fn merge_into(doc: &mut toml_edit::DocumentMut, settings: &UserSettings) {
    use toml_edit::{Item, Table};
    doc["version"] = toml_edit::value(i64::from(settings.version));
    let Ok(toml::Value::Table(all)) = toml::Value::try_from(settings) else {
        return;
    };
    for (section, v) in all {
        let toml::Value::Table(inner) = v else {
            continue;
        };
        // An inline or missing table is replaced by a regular one.
        if !doc.get(&section).is_some_and(Item::is_table) {
            doc[&section] = Item::Table(Table::new());
        }
        let Some(table) = doc[&section].as_table_mut() else {
            continue;
        };
        for (key, value) in inner {
            if (section.as_str(), key.as_str()) == ("editor", "colors") {
                colors::merge(table, &settings.editor.colors);
                continue;
            }
            let new = to_edit_value(&value);
            let same = table
                .get(&key)
                .and_then(Item::as_value)
                .is_some_and(|old| old.to_string().trim() == new.to_string().trim());
            if !same {
                // Keep the comment above the key: only the value is replaced.
                let decor = table
                    .get(&key)
                    .and_then(Item::as_value)
                    .map(|v| v.decor().clone());
                let mut new = new;
                if let Some(d) = decor {
                    *new.decor_mut() = d;
                }
                table[&key] = Item::Value(new);
            }
        }
    }
}

fn to_edit_value(v: &toml::Value) -> toml_edit::Value {
    match v {
        toml::Value::String(s) => s.as_str().into(),
        toml::Value::Integer(i) => (*i).into(),
        toml::Value::Float(f) => (*f).into(),
        toml::Value::Boolean(b) => (*b).into(),
        other => other
            .to_string()
            .parse::<toml_edit::Value>()
            .unwrap_or_else(|_| "".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let d = tempfile::tempdir().unwrap();
        let s = Store::new(d.path().join("cfg"), d.path().join("data"));
        (d, s)
    }

    #[test]
    fn parameter_switches_keep_known_keys_and_drop_the_rest() {
        let mut u = UserSettings::default();
        u.parameters.insert("postgres-question-mark".into(), true);
        u.parameters.insert("oracle-colon-named".into(), true);
        let u = u.sanitized();
        assert_eq!(
            u.parameters.keys().map(String::as_str).collect::<Vec<_>>(),
            ["postgres-question-mark"]
        );
    }

    #[test]
    fn defaults_when_missing_and_round_trip() {
        let (_d, s) = store();
        let l = s.load_settings();
        assert_eq!(l.settings, UserSettings::default());
        assert!(l.notice.is_none());
        let mut st = UserSettings::default();
        st.general.theme = ThemeChoice::Dark;
        st.general.ui_font_percent = 125;
        st.data.page_size = 1000;
        st.data.null_text = "∅".into();
        s.save_settings(&st).unwrap();
        assert_eq!(s.load_settings().settings, st);
        assert!(!s.config_dir.join("settings.toml.tmp").exists());
    }

    fn write_settings(s: &Store, text: &str) -> std::path::PathBuf {
        fs::create_dir_all(&s.config_dir).unwrap();
        let path = s.config_dir.join("settings.toml");
        fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn a_version_1_file_on_pastel_moves_both_slots_to_pixel() {
        let (_d, s) = store();
        let path = write_settings(
            &s,
            "version = 1\n[general]\nlight_theme = \"SaveSlot Pastel Light\"\ndark_theme = \"SaveSlot Pastel Dark\"\n",
        );
        let l = s.load_settings();
        assert_eq!(l.settings.general.light_theme, PIXEL_LIGHT_THEME);
        assert_eq!(l.settings.general.dark_theme, PIXEL_DARK_THEME);
        assert!(l.moved_to_pixel);
        let text = fs::read_to_string(path).unwrap();
        assert!(text.contains("version = 2"), "{text}");
        assert!(text.contains(PIXEL_LIGHT_THEME), "{text}");
        assert!(text.contains(PIXEL_DARK_THEME), "{text}");
        assert!(!text.contains("Pastel"), "{text}");
    }

    #[test]
    fn only_the_pastel_slot_moves() {
        let (_d, s) = store();
        write_settings(
            &s,
            "version = 1\n[general]\nlight_theme = \"SaveSlot Pastel Light\"\ndark_theme = \"Nord\"\n",
        );
        let l = s.load_settings();
        assert_eq!(l.settings.general.light_theme, PIXEL_LIGHT_THEME);
        assert_eq!(l.settings.general.dark_theme, "Nord");
        assert!(l.moved_to_pixel);
    }

    #[test]
    fn other_themes_are_untouched() {
        let (_d, s) = store();
        let path = write_settings(
            &s,
            "version = 1\n[general]\nlight_theme = \"Solarized Light\"\ndark_theme = \"Dracula\"\n",
        );
        let before = fs::metadata(&path).unwrap().modified().unwrap();
        let l = s.load_settings();
        assert_eq!(l.settings.general.light_theme, "Solarized Light");
        assert_eq!(l.settings.general.dark_theme, "Dracula");
        assert!(!l.moved_to_pixel);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn a_version_2_file_is_not_migrated_again() {
        let (_d, s) = store();
        write_settings(
            &s,
            "version = 2\n[general]\nlight_theme = \"SaveSlot Pastel Light\"\ndark_theme = \"SaveSlot Pastel Dark\"\n",
        );
        let l = s.load_settings();
        assert_eq!(l.settings.general.light_theme, PASTEL_LIGHT_THEME);
        assert_eq!(l.settings.general.dark_theme, PASTEL_DARK_THEME);
        assert!(!l.moved_to_pixel);
    }

    /// Version 1 had pastel as the default, so a slot the file does not name was pastel.
    #[test]
    fn a_version_1_file_without_theme_keys_was_on_pastel_and_moves_once() {
        let (_d, s) = store();
        let path = write_settings(&s, "version = 1\n[data]\npage_size = 250\n");
        let l = s.load_settings();
        assert_eq!(l.settings.general.light_theme, PIXEL_LIGHT_THEME);
        assert_eq!(l.settings.general.dark_theme, PIXEL_DARK_THEME);
        assert_eq!(l.settings.data.page_size, 250);
        assert!(l.moved_to_pixel);
        let text = fs::read_to_string(path).unwrap();
        assert!(text.contains("version = 2"), "{text}");
        assert!(text.contains("page_size = 250"), "{text}");
        assert!(!s.load_settings().moved_to_pixel);
    }

    #[test]
    fn a_version_1_file_naming_one_slot_moves_the_unnamed_one() {
        let (_d, s) = store();
        write_settings(&s, "version = 1\n[general]\nlight_theme = \"Nord\"\n");
        let l = s.load_settings();
        assert_eq!(l.settings.general.light_theme, "Nord");
        assert_eq!(l.settings.general.dark_theme, PIXEL_DARK_THEME);
        assert!(l.moved_to_pixel);
    }

    /// A brand-new install starts on pixel with no notice, and writes a version 2 file so the
    /// next start (when `saveslot.db` exists) does not take it for an upgrading pastel user.
    #[test]
    fn a_fresh_install_gets_pixel_without_the_notice() {
        let (_d, s) = store();
        let l = s.load_settings();
        assert_eq!(l.settings, UserSettings::default());
        assert!(!l.moved_to_pixel);
        let text = fs::read_to_string(s.config_dir.join("settings.toml")).unwrap();
        assert!(text.contains("version = 2"), "{text}");
        fs::create_dir_all(&s.data_dir).unwrap();
        fs::write(s.data_dir.join("saveslot.db"), b"").unwrap();
        assert!(!s.load_settings().moved_to_pixel, "the second start");
    }

    /// No `settings.toml`, but SaveSlot ran before: that user had the old default, pastel.
    #[test]
    fn earlier_state_without_a_settings_file_means_a_pastel_user() {
        for earlier in ["connections.toml", "saveslot.db"] {
            let (_d, s) = store();
            let dir = if earlier == "saveslot.db" {
                &s.data_dir
            } else {
                &s.config_dir
            };
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join(earlier), b"").unwrap();
            let l = s.load_settings();
            assert_eq!(l.settings.general.dark_theme, PIXEL_DARK_THEME, "{earlier}");
            assert!(l.moved_to_pixel, "{earlier}");
            let text = fs::read_to_string(s.config_dir.join("settings.toml")).unwrap();
            assert!(text.contains("version = 2"), "{earlier}: {text}");
            assert!(!s.load_settings().moved_to_pixel, "{earlier}: notice once");
        }
    }

    #[test]
    fn the_second_load_after_a_migration_shows_no_notice() {
        let (_d, s) = store();
        write_settings(
            &s,
            "version = 1\n[general]\nlight_theme = \"SaveSlot Pastel Light\"\n",
        );
        assert!(s.load_settings().moved_to_pixel);
        assert!(!s.load_settings().moved_to_pixel);
    }

    #[test]
    fn dark_is_the_default_theme() {
        let g = UserSettings::default().general;
        assert_eq!(g.theme, ThemeChoice::Dark);
        assert_eq!(
            (g.light_theme.as_str(), g.dark_theme.as_str()),
            (DEFAULT_LIGHT_THEME, DEFAULT_DARK_THEME)
        );
    }

    #[test]
    fn partial_files_fill_in_defaults_and_unknown_keys_are_ignored() {
        let (_d, s) = store();
        fs::create_dir_all(&s.config_dir).unwrap();
        fs::write(
            s.config_dir.join("settings.toml"),
            "version = 1\nfuture_key = 1\n[data]\npage_size = 250\nmystery = true\n[general]\ntheme = \"light\"\n",
        )
        .unwrap();
        let l = s.load_settings().settings;
        assert_eq!(l.data.page_size, 250);
        assert_eq!(l.data.max_result_rows, 1_000);
        assert_eq!(l.general.theme, ThemeChoice::Light);
    }

    #[test]
    fn map_tiles_are_off_until_turned_on_and_their_text_is_trimmed() {
        assert_eq!(UserSettings::default().map, Map::default());
        assert!(!UserSettings::default().map.tiles);
        let (_d, s) = store();
        fs::create_dir_all(&s.config_dir).unwrap();
        fs::write(
            s.config_dir.join("settings.toml"),
            "[map]\ntiles = true\ntile_url = \"  https://t.example/{z}/{x}/{y}.png \"\ntile_attribution = \" © Example \"\n",
        )
        .unwrap();
        let m = s.load_settings().settings.map;
        assert!(m.tiles);
        assert_eq!(m.tile_url, "https://t.example/{z}/{x}/{y}.png");
        assert_eq!(m.tile_attribution, "© Example");
    }

    #[test]
    fn out_of_range_values_are_clamped_and_bad_text_repaired() {
        let (_d, s) = store();
        fs::create_dir_all(&s.config_dir).unwrap();
        fs::write(
            s.config_dir.join("settings.toml"),
            "[general]\nui_font_percent = 900\nlight_theme = \"  \"\npastel_hue = 370\n[data]\npage_size = 1\nmax_result_rows = 999999999\n\
             null_text = \"a very long replacement text\"\ntimezone = \"UTC'; drop table x; --\"\n\
             [connections]\nmax_sessions = 0\n[advanced]\nlog_level = \"loud\"\n",
        )
        .unwrap();
        let l = s.load_settings().settings;
        assert_eq!(l.general.ui_font_percent, 200);
        assert_eq!(l.general.light_theme, DEFAULT_LIGHT_THEME);
        assert_eq!(l.general.pastel_hue, 10, "370 degrees is 10");
        assert_eq!(l.data.page_size, 50);
        assert_eq!(l.data.max_result_rows, 100_000);
        assert_eq!(l.data.null_text.chars().count(), 16);
        assert_eq!(
            l.data.timezone, "UTC",
            "a time zone that is not a plain name is rejected"
        );
        assert_eq!(l.connections.max_sessions, 2);
        assert_eq!(l.advanced.log_level, "info");
    }

    #[test]
    fn a_corrupt_file_is_moved_aside_with_a_notice() {
        let (_d, s) = store();
        fs::create_dir_all(&s.config_dir).unwrap();
        fs::write(s.config_dir.join("settings.toml"), "= nope").unwrap();
        let l = s.load_settings();
        assert_eq!(l.settings, UserSettings::default());
        assert!(l.notice.unwrap().contains("corrupt"));
        assert!(!s.config_dir.join("settings.toml").exists());
    }

    #[test]
    fn session_settings_are_added_to_a_profile_copy() {
        let mut s = UserSettings::default();
        s.data.timezone = "Europe/Berlin".into();
        s.connections.statement_timeout_secs = 30;
        let mut p = saveslot_core::ConnectionProfile::new("x");
        s.apply_to_profile(&mut p);
        assert_eq!(
            p.options.get(saveslot_core::OPT_TIMEZONE).unwrap(),
            "Europe/Berlin"
        );
        assert_eq!(
            p.options
                .get(saveslot_core::OPT_STATEMENT_TIMEOUT_MS)
                .unwrap(),
            "30000"
        );
    }

    #[test]
    fn timezone_names() {
        for ok in [
            "UTC",
            "Europe/Berlin",
            "America/Argentina/Buenos_Aires",
            "Etc/GMT+5",
            "+02:00",
        ] {
            assert!(valid_timezone(ok), "{ok}");
        }
        for bad in ["", "a b", "x'y", "a;b", "é", &"x".repeat(65)] {
            assert!(!valid_timezone(bad), "{bad}");
        }
    }

    #[test]
    fn saving_keeps_comments_and_untouched_values_and_changes_only_what_differs() {
        let (_d, store) = store();
        std::fs::create_dir_all(&store.config_dir).unwrap();
        let path = store.config_dir.join("settings.toml");
        std::fs::write(
            &path,
            "# my notes\nversion = 1\n\n[data]\n# keep this small\npage_size = 200 # trailing\nnull_text = \"∅\"\n\n[keybindings]\n",
        )
        .unwrap();
        let mut s = store.load_settings().settings;
        s.data.max_result_rows = 5_000;
        store.save_settings(&s).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# my notes"), "{text}");
        assert!(text.contains("# keep this small"), "{text}");
        assert!(text.contains("page_size = 200 # trailing"), "{text}");
        assert!(text.contains("max_result_rows = 5000"), "{text}");
        assert_eq!(store.load_settings().settings.data.max_result_rows, 5_000);

        s.data.page_size = 300;
        store.save_settings(&s).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("page_size = 300 # trailing"), "{text}");
    }

    #[test]
    fn removing_the_old_section_keeps_the_other_settings_and_comments() {
        let (_d, s) = store();
        let path = write_settings(
            &s,
            "# my notes\nversion = 2\n\n[keybindings]\nctrl-alt-q = \"NewQueryTab\"\n\n[data]\npage_size = 200 # small\n",
        );
        let settings = s.load_settings().settings;
        assert_eq!(settings.keybindings["ctrl-alt-q"], "NewQueryTab");
        // Saving before they are moved does not lose them.
        s.save_settings(&settings).unwrap();
        assert_eq!(s.load_settings().settings.keybindings.len(), 1);

        s.remove_keybindings().unwrap();
        let text = fs::read_to_string(path).unwrap();
        assert!(
            !text.contains("keybindings") && !text.contains("ctrl-alt-q"),
            "{text}"
        );
        assert!(text.contains("# my notes"), "{text}");
        assert!(text.contains("page_size = 200 # small"), "{text}");
        assert!(s.load_settings().settings.keybindings.is_empty());
    }

    const COLORS: &str = "version = 2\n\n[editor]\nfont_size = 18\n\n[editor.colors.dark]\n# mine\nkeyword = \"#FF6B3D\" # warm\nstring = \"#4fd1c5\"\n";

    #[test]
    fn own_colours_round_trip() {
        let (_d, s) = store();
        let path = write_settings(&s, "[editor.colors.dark]\nstring = \"#4FD1C5\"\n");
        let mut settings = s.load_settings().settings;
        let teal = Rgb([0x4f, 0xd1, 0xc5]);
        assert_eq!(settings.editor.colors.dark[&SqlPart::String], teal);
        assert!(settings.editor.colors.light.is_empty());
        for part in SqlPart::ALL {
            settings.editor.colors.light.insert(part, teal);
        }
        s.save_settings(&settings).unwrap();
        assert_eq!(s.load_settings().settings, settings);
        let text = fs::read_to_string(path).unwrap();
        assert!(text.contains("[editor.colors.light]"), "{text}");
        assert!(text.contains("comment = \"#4fd1c5\""), "{text}");
        assert!(!text.contains("colors = {"), "{text}");
    }

    #[test]
    fn a_new_file_has_only_the_colours_there_are() {
        let (_d, s) = store();
        let mut settings = UserSettings::default();
        s.save_settings(&settings).unwrap();
        let text = || fs::read_to_string(s.config_dir.join("settings.toml")).unwrap();
        assert!(!text().contains("colors"), "{}", text());
        fs::remove_file(s.config_dir.join("settings.toml")).unwrap();
        settings
            .editor
            .colors
            .dark
            .insert(SqlPart::Error, Rgb([1, 2, 3]));
        s.save_settings(&settings).unwrap();
        assert!(
            text().contains("[editor.colors.dark]\nerror = \"#010203\""),
            "{}",
            text()
        );
        assert!(!text().contains("light]"), "{}", text());
    }

    #[test]
    fn a_colour_that_cannot_be_read_costs_nothing_else() {
        for wrong in [
            "[editor.colors.dark]\nstring = 5",
            "[editor.colors.dark]\nstrng = \"#ffffff\"",
            "[editor.colors.dark]\nstring = \"#+12345\"",
            "[editor.colors.dark]\nstring = \"#fff\"",
            "[editor.colors]\ndark = 5",
            "colors = \"red\"",
        ] {
            let (_d, s) = store();
            let path = write_settings(
                &s,
                &format!("version = 2\n[editor]\nfont_size = 18\n{wrong}\n"),
            );
            let l = s.load_settings();
            assert_eq!(l.settings.editor.font_size, 18, "{wrong}");
            assert_eq!(l.settings.editor.colors, EditorColors::default(), "{wrong}");
            assert_eq!(l.notice, None, "{wrong}");
            s.save_settings(&l.settings).unwrap();
            let text = fs::read_to_string(path).unwrap();
            let entry = wrong.lines().last().unwrap();
            assert!(text.contains(entry), "{wrong}: {text}");
        }
    }

    #[test]
    fn what_cannot_be_read_stays_beside_a_new_colour() {
        let (_d, s) = store();
        let path = write_settings(
            &s,
            "version = 2\n[editor.colors.dark]\nstring = 5\nstrng = \"#ffffff\"\n",
        );
        let mut settings = s.load_settings().settings;
        settings
            .editor
            .colors
            .dark
            .insert(SqlPart::Number, Rgb([0, 0, 255]));
        s.save_settings(&settings).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        for entry in ["string = 5", "strng = \"#ffffff\"", "number = \"#0000ff\""] {
            assert!(text.contains(entry), "{entry}: {text}");
        }
        // The user now sets the one that could not be read.
        settings
            .editor
            .colors
            .dark
            .insert(SqlPart::String, Rgb([0, 0, 255]));
        s.save_settings(&settings).unwrap();
        assert_eq!(
            s.load_settings().settings.editor.colors,
            settings.editor.colors
        );
    }

    #[test]
    fn a_reset_colour_leaves_the_file() {
        let (_d, s) = store();
        let path = write_settings(&s, COLORS);
        let mut settings = s.load_settings().settings;
        settings.editor.colors.dark.remove(&SqlPart::String);
        s.save_settings(&settings).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("4fd1c5"), "{text}");
        assert!(
            text.contains("# mine\nkeyword = \"#FF6B3D\" # warm"),
            "{text}"
        );
        settings.editor.colors.dark.clear();
        s.save_settings(&settings).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("colors"), "{text}");
        assert!(text.contains("font_size = 18"), "{text}");
    }

    #[test]
    fn a_changed_colour_keeps_its_comments() {
        let (_d, s) = store();
        let path = write_settings(&s, COLORS);
        let mut settings = s.load_settings().settings;
        settings
            .editor
            .colors
            .dark
            .insert(SqlPart::Keyword, Rgb([1, 2, 3]));
        s.save_settings(&settings).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("# mine\nkeyword = \"#010203\" # warm"),
            "{text}"
        );
    }

    #[test]
    fn colours_in_one_line_stay_so() {
        let (_d, s) = store();
        let path = write_settings(
            &s,
            "version = 2\n[editor]\ncolors = { dark = { string = \"#ffffff\", number = \"#000000\" } }\n",
        );
        let mut settings = s.load_settings().settings;
        settings.editor.colors.dark.remove(&SqlPart::Number);
        settings
            .editor
            .colors
            .light
            .insert(SqlPart::Table, Rgb([1, 2, 3]));
        s.save_settings(&settings).unwrap();
        let text = fs::read_to_string(path).unwrap();
        assert_eq!(s.load_settings().settings, settings, "{text}");
        assert_eq!(s.load_settings().notice, None, "{text}");
    }

    #[test]
    fn saving_without_a_change_keeps_the_text() {
        let (_d, s) = store();
        let path = write_settings(&s, COLORS);
        // The first save adds the settings the file lacks.
        s.save_settings(&s.load_settings().settings).unwrap();
        let first = fs::read_to_string(&path).unwrap();
        assert!(
            first.contains(COLORS.split_once("[editor.colors").unwrap().1),
            "{first}"
        );
        s.save_settings(&s.load_settings().settings).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), first);
    }

    #[test]
    fn own_colours_count_as_one_setting() {
        let mut s = UserSettings::default();
        s.editor.colors.dark.insert(SqlPart::String, Rgb([1, 2, 3]));
        s.editor.colors.light.insert(SqlPart::Table, Rgb([1, 2, 3]));
        assert_eq!(s.modified_keys(), ["editor.colors"]);
        assert_eq!(s.clone().sanitized(), s);
        s.reset_key("editor.colors");
        assert_eq!(s, UserSettings::default());
    }

    #[test]
    fn modified_keys_and_reset_work_per_setting() {
        let mut s = UserSettings::default();
        assert!(s.modified_keys().is_empty());
        s.data.page_size = 1_000;
        s.editor.ligatures = true;
        s.editor.font_size = 18;
        assert_eq!(
            s.modified_keys(),
            ["data.page_size", "editor.font_size", "editor.ligatures"]
        );
        s.reset_key("editor.font_size");
        s.reset_key("nonsense.key");
        assert_eq!(s.editor.font_size, 13);
        assert_eq!(s.modified_keys(), ["data.page_size", "editor.ligatures"]);
    }

    #[test]
    fn editor_settings_are_clamped() {
        let mut s = UserSettings::default();
        s.editor.font_size = 400;
        s.editor.line_height_percent = 5;
        let s = s.sanitized();
        assert_eq!(
            (s.editor.font_size, s.editor.line_height_percent),
            (32, 100)
        );
    }
}
