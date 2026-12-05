//! `settings.toml`: user preferences. Versioned, atomically written, and forgiving: a missing file
//! gives defaults, unknown or missing keys are ignored/filled, out-of-range values are clamped, and
//! an unreadable file is moved aside (never silently overwritten) while defaults are used.

use std::collections::BTreeMap;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::{Store, StoreError, atomic_write};

pub const SETTINGS_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    /// The remembered light/dark toggle, else the operating system's appearance.
    System,
    Light,
    #[default]
    Dark,
}

/// Built-in theme used in light mode unless `general.light_theme` names another.
pub const DEFAULT_LIGHT_THEME: &str = "SaveSlot Pastel Light";
/// Built-in theme used in dark mode unless `general.dark_theme` names another.
pub const DEFAULT_DARK_THEME: &str = "SaveSlot Pastel Dark";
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
}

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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    pub max_entries: usize,
    /// Delete entries older than this many days at startup; 0 keeps them until the count limit.
    pub max_age_days: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Advanced {
    /// `error`, `warn`, `info`, `debug` or `trace` (read at startup).
    pub log_level: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserSettings {
    pub version: u32,
    pub general: General,
    pub data: Data,
    pub connections: Connections,
    pub history: History,
    pub advanced: Advanced,
    /// Extra key bindings: chord (`ctrl-shift-x`) → action name (`NewQueryTab`), applied after the defaults.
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
        }
    }
}

impl Default for Connections {
    fn default() -> Self {
        Self {
            max_sessions: 8,
            statement_timeout_secs: 0,
            idle_transaction_warning_minutes: 5,
        }
    }
}

impl Default for History {
    fn default() -> Self {
        Self {
            max_entries: crate::DEFAULT_MAX_ENTRIES,
            max_age_days: 0,
        }
    }
}

impl Default for Advanced {
    fn default() -> Self {
        Self {
            log_level: "info".into(),
        }
    }
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            general: General::default(),
            data: Data::default(),
            connections: Connections::default(),
            history: History::default(),
            advanced: Advanced::default(),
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
        self.data.page_size = self.data.page_size.clamp(50, 5_000);
        self.data.max_result_rows = self.data.max_result_rows.clamp(100, 100_000);
        if self.data.null_text.chars().count() > 16 {
            self.data.null_text = self.data.null_text.chars().take(16).collect();
        }
        if !valid_timezone(&self.data.timezone) {
            self.data.timezone = d.data.timezone;
        }
        self.connections.max_sessions = self.connections.max_sessions.clamp(2, 32);
        self.connections.statement_timeout_secs =
            self.connections.statement_timeout_secs.min(86_400);
        self.connections.idle_transaction_warning_minutes =
            self.connections.idle_transaction_warning_minutes.min(1_440);
        self.history.max_entries = self.history.max_entries.clamp(100, 1_000_000);
        self.history.max_age_days = self.history.max_age_days.min(36_500);
        if !["error", "warn", "info", "debug", "trace"].contains(&self.advanced.log_level.as_str())
        {
            self.advanced.log_level = d.advanced.log_level;
        }
        self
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
}

impl Store {
    fn settings_path(&self) -> std::path::PathBuf {
        self.config_dir.join("settings.toml")
    }

    pub fn load_settings(&self) -> LoadedSettings {
        let path = self.settings_path();
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return LoadedSettings::default(),
            Err(e) => {
                return LoadedSettings {
                    settings: UserSettings::default(),
                    notice: Some(format!("Could not read settings.toml: {e}")),
                };
            }
        };
        match toml::from_str::<UserSettings>(&text) {
            Ok(s) if s.version <= SETTINGS_VERSION => LoadedSettings {
                settings: s.sanitized(),
                notice: None,
            },
            other => {
                let why = match other {
                    Ok(s) => format!(
                        "it was written by a newer SaveSlot (format version {})",
                        s.version
                    ),
                    Err(e) => format!("it is corrupt ({})", e.message()),
                };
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
                        "settings.toml was ignored because {why}. It was kept as {}.",
                        moved
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("a .corrupt file")
                    )),
                }
            }
        }
    }

    pub fn save_settings(&self, settings: &UserSettings) -> Result<(), StoreError> {
        let text = toml::to_string_pretty(&settings.clone().sanitized())
            .map_err(|e| StoreError::Serialize(e.to_string()))?;
        atomic_write(&self.settings_path(), text.as_bytes(), true)?;
        Ok(())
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
        st.keybindings
            .insert("ctrl-alt-q".into(), "NewQueryTab".into());
        s.save_settings(&st).unwrap();
        assert_eq!(s.load_settings().settings, st);
        assert!(!s.config_dir.join("settings.toml.tmp").exists());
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
    fn corrupt_or_newer_files_are_moved_aside_with_a_notice() {
        let (_d, s) = store();
        fs::create_dir_all(&s.config_dir).unwrap();
        fs::write(s.config_dir.join("settings.toml"), "= nope").unwrap();
        let l = s.load_settings();
        assert_eq!(l.settings, UserSettings::default());
        assert!(l.notice.unwrap().contains("corrupt"));
        assert!(!s.config_dir.join("settings.toml").exists());
        fs::write(s.config_dir.join("settings.toml"), "version = 99\n").unwrap();
        assert!(s.load_settings().notice.unwrap().contains("newer"));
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
}
