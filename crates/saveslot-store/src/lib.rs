//! Persistent app state: directories, `state.json` (window geometry), crash markers.

use std::fs;

mod archive;
mod auth_source;
mod bookmarks;
mod connections;
mod db;
mod ddl_folder;
mod diagrams;
mod drafts;
mod export_file;
mod file_history;
mod files;
mod filters;
mod foreign;
mod fsutil;
mod git;
#[cfg(test)]
mod git_tests;
mod history;
mod index;
#[cfg(test)]
mod index_tests;
mod keymap;
mod layouts;
mod model_store;
mod newer;
mod params;
mod profile_file;
mod routines;
mod run_configs;
mod script_files;
mod secrets;
mod settings;
mod snapshots;
mod tools;
mod virtual_keys;
mod watch;
mod workspace;

pub use archive::{
    Careful, CarefulId, Change, ExportError, ImportError, Item, Judge, Merged, Preview,
    ReadArchiveError, Report, SectionPreview, Setup, Ticks, compare, merged,
};
pub use auth_source::{
    AuthError, COMMAND_TIMEOUT, my_cnf_path, pgpass_path, read_my_cnf, resolve_external,
    resolve_with, run_command,
};
pub use bookmarks::{load_bookmarks, save_bookmarks};
pub use connections::{CONNECTIONS_VERSION, LoadedConnections};
pub use db::LocalDb;
pub use ddl_folder::{
    DdlFolder, DdlFolderError, DdlText, UnreadFile, is_sql_file, read_ddl_folder,
};
pub use diagrams::{DiagramPosition, DiagramState, DiagramTable};
pub use drafts::{Draft, DraftStore, MAX_DRAFT_CHARS, Recovery};
pub use export_file::{ExportSink, default_export_dir};
pub use file_history::{FileHistory, HistorySnapshot, SnapshotReason};
pub use files::{
    DirEntry, FileError, FileStamp, MAX_TEXT_FILE, TextFile, create_dir, create_file, create_text,
    list_dir, move_to_trash, read_text, rename, save_all_or_none, save_text, scratch_dir,
};
pub use filters::{FilterHistory, MAX_FILTERS};
pub use foreign::{ForeignError, ForeignFile, ForeignRoots, find_foreign, read_foreign};
pub use fsutil::atomic_write;
pub use git::{GitState, GitStatus, GitUnreadable, Head, git_status, head_text};
pub use history::{DEFAULT_MAX_ENTRIES, HistoryEntry, HistoryQuery, HistoryStore, MAX_SQL_CHARS};
pub use index::{FileIndex, IndexEntry};
pub use keymap::LoadedKeymap;
pub use layouts::ColumnLayouts;
pub use model_store::ModelStore;
pub use newer::NewerFile;
pub use params::{MAX_REMEMBERED, ParamStore};
pub use routines::{MAX_VERSIONS, RoutineVersion, RoutineVersions};
pub use run_configs::LoadedRunConfigs;
pub use script_files::{ScriptFile, ScriptFileError, read_folder, write_all_or_none};
pub use secrets::{
    KeyringSecretStore, MemorySecretStore, SecretError, SecretStore, open_secret_store,
};
pub use settings::{
    Advanced, Connections, DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME, DEFAULT_PASTEL_HUE, Data,
    EditorColors, General, HIGH_CONTRAST_DARK_THEME, HIGH_CONTRAST_LIGHT_THEME, History,
    LoadedSettings, Map, NotAColor, PASTEL_DARK_THEME, PASTEL_LIGHT_THEME, PIXEL_DARK_THEME,
    PIXEL_LIGHT_THEME, PartColors, Rgb, SETTINGS_VERSION, SqlPart, ThemeChoice, UserSettings,
};
pub use snapshots::{ModelSnapshots, SnapshotInfo};
use std::path::{Path, PathBuf};
pub use tools::LoadedTools;
pub use watch::Watcher;
pub use workspace::{
    OpenWorkspace, WORKSPACE_DIR, WorkspaceError, WorkspaceUser, claiming_workspace, index_cache,
    open_workspace, read_workspace_file, read_workspace_folder,
};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

/// Application identifiers (ADR-001).
pub const APP_NAME: &str = "SaveSlot";
pub const BIN_NAME: &str = "saveslot";
pub const KEYCHAIN_SERVICE: &str = "dev.saveslot.SaveSlot";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("serialize: {0}")]
    Serialize(String),
    #[error("local database: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Newer(NewerFile),
}

/// Window geometry remembered between launches.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            x: 100.0,
            y: 100.0,
            width: 1280.0,
            height: 800.0,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AppStateFile {
    #[serde(default)]
    pub window: Option<WindowState>,
    /// Profile id -> unix seconds of the last successful connect (list sort order).
    #[serde(default)]
    pub last_used: std::collections::BTreeMap<String, u64>,
    /// Profile id -> the server seen at the last successful connect, e.g. `CockroachDB v26.4.0`.
    /// A PostgreSQL profile may reach CockroachDB (detected on connect), so the profile alone
    /// cannot say which server it is.
    #[serde(default)]
    pub last_server: std::collections::BTreeMap<String, String>,
    /// Width of the schema sidebar in logical pixels.
    #[serde(default)]
    pub sidebar_width: Option<f32>,
    /// Column widths per table (`profile/db/schema.table` -> column name -> px).
    #[serde(default)]
    pub column_widths: std::collections::BTreeMap<String, std::collections::BTreeMap<String, f32>>,
    /// Fraction of the query tab height given to the editor.
    #[serde(default)]
    pub query_split: Option<f32>,
    /// Filters per table as SaveSlot ≤ 0.4 kept them. Read only to import them into
    /// `saveslot.db` at startup ([`FilterHistory::import`]); never written again.
    #[serde(default, skip_serializing)]
    pub recent_filters: std::collections::BTreeMap<String, Vec<String>>,
    /// Database files used in connections (SQLite), newest first.
    #[serde(default)]
    pub recent_files: Vec<PathBuf>,
    /// Folders opened as workspaces, newest first.
    #[serde(default)]
    pub recent_workspaces: Vec<PathBuf>,
}

/// How many recent database files are kept.
pub const RECENT_FILES: usize = 10;

impl AppStateFile {
    /// Move `path` to the front of the recent files (once), keeping at most [`RECENT_FILES`].
    pub fn remember_file(&mut self, path: &std::path::Path) {
        self.recent_files.retain(|p| p != path);
        self.recent_files.insert(0, path.to_path_buf());
        self.recent_files.truncate(RECENT_FILES);
    }

    /// Put `path` first among the recent workspaces.
    pub fn remember_workspace(&mut self, path: &std::path::Path) {
        self.recent_workspaces.retain(|p| p != path);
        self.recent_workspaces.insert(0, path.to_path_buf());
        self.recent_workspaces.truncate(RECENT_FILES);
    }
}

/// Rooted at a config dir and a data dir (separate on Linux, same on some platforms).
#[derive(Debug, Clone)]
pub struct Store {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
}

impl Store {
    pub fn new(config_dir: PathBuf, data_dir: PathBuf) -> Self {
        Self {
            config_dir,
            data_dir,
        }
    }

    /// Honours `SAVESLOT_CONFIG_DIR` / `SAVESLOT_DATA_DIR` (used by tests), else platform defaults.
    pub fn from_env() -> Option<Self> {
        let cfg = std::env::var_os("SAVESLOT_CONFIG_DIR").map(std::path::PathBuf::from);
        let data = std::env::var_os("SAVESLOT_DATA_DIR").map(std::path::PathBuf::from);
        match (cfg, data) {
            (Some(c), Some(d)) => Some(Self::new(c, d)),
            (Some(c), None) => Some(Self::new(c.clone(), c.join("data"))),
            (None, d) => {
                let mut s = Self::platform_default()?;
                if let Some(d) = d {
                    s.data_dir = d;
                }
                Some(s)
            }
        }
    }

    /// Platform default locations.
    pub fn platform_default() -> Option<Self> {
        let d = ProjectDirs::from("dev", "saveslot", APP_NAME)?;
        Some(Self::new(
            d.config_dir().to_path_buf(),
            d.data_dir().to_path_buf(),
        ))
    }

    pub(crate) fn database_path(&self) -> PathBuf {
        self.data_dir.join(db::FILE)
    }

    pub fn log_dir(&self) -> PathBuf {
        self.data_dir.join("logs")
    }

    pub fn crash_dir(&self) -> PathBuf {
        self.data_dir.join("crashes")
    }

    /// Where user theme files (`*.json`, gpui-component theme sets) live.
    pub fn themes_dir(&self) -> PathBuf {
        self.config_dir.join("themes")
    }

    /// The `*.json` files in [`Store::themes_dir`], sorted by path, each with its contents or why it
    /// could not be read. Parsing is the UI's job (the format belongs to the UI toolkit). A missing
    /// folder is no themes; files over 1 MiB are refused rather than read.
    pub fn read_theme_files(&self) -> Vec<(PathBuf, std::io::Result<String>)> {
        const MAX_THEME_FILE: u64 = 1024 * 1024;
        let Ok(entries) = std::fs::read_dir(self.themes_dir()) else {
            return Vec::new();
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "json"))
            .collect();
        paths.sort();
        paths
            .into_iter()
            .map(|p| {
                let read = std::fs::metadata(&p).and_then(|m| {
                    if m.len() > MAX_THEME_FILE {
                        Err(std::io::Error::other("larger than 1 MiB"))
                    } else {
                        std::fs::read_to_string(&p)
                    }
                });
                (p, read)
            })
            .collect()
    }

    /// Where user extractor templates (`*.jinja`, Phase 13d) live.
    pub fn extractors_dir(&self) -> PathBuf {
        self.config_dir.join("extractors")
    }

    /// The `*.jinja` files in [`Store::extractors_dir`] as `(name, contents or why not)`, sorted by
    /// name; the name is the file stem. A missing folder is none; files over 256 KiB are refused.
    pub fn read_extractor_files(&self) -> Vec<(String, std::io::Result<String>)> {
        const MAX_EXTRACTOR_FILE: u64 = 256 * 1024;
        let Ok(entries) = std::fs::read_dir(self.extractors_dir()) else {
            return Vec::new();
        };
        let mut out: Vec<(String, std::io::Result<String>)> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "jinja"))
            .filter_map(|p| {
                let name = p.file_stem()?.to_str()?.to_owned();
                let read = std::fs::metadata(&p).and_then(|m| {
                    if m.len() > MAX_EXTRACTOR_FILE {
                        Err(std::io::Error::other("larger than 256 KiB"))
                    } else {
                        std::fs::read_to_string(&p)
                    }
                });
                Some((name, read))
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// The file of extractor `name`, if the name can be a file name on every platform.
    fn extractor_path(&self, name: &str) -> Result<PathBuf, StoreError> {
        let ok = !name.trim().is_empty()
            && name.trim() == name
            && name.len() <= 100
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '(' | ')' | '.'))
            && !name.starts_with('.');
        if !ok {
            return Err(StoreError::Invalid(format!(
                "{name:?} cannot be a template name: use letters, digits, spaces, - _ ( ) and ."
            )));
        }
        Ok(self.extractors_dir().join(format!("{name}.jinja")))
    }

    /// Write extractor `name` (atomically, creating the folder).
    pub fn save_extractor(&self, name: &str, source: &str) -> Result<(), StoreError> {
        atomic_write(&self.extractor_path(name)?, source.as_bytes(), false)?;
        Ok(())
    }

    /// Remove extractor `name`; a missing file is not an error.
    pub fn delete_extractor(&self, name: &str) -> Result<(), StoreError> {
        match fs::remove_file(self.extractor_path(name)?) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    fn state_path(&self) -> PathBuf {
        self.config_dir.join("state.json")
    }

    /// Load `state.json`; missing or corrupt files yield defaults (never fatal).
    pub fn load_state(&self) -> AppStateFile {
        fs::read_to_string(self.state_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Atomic write (temp file + rename).
    pub fn save_state(&self, state: &AppStateFile) -> Result<(), StoreError> {
        atomic_write(
            &self.state_path(),
            &serde_json::to_vec_pretty(state)?,
            false,
        )?;
        Ok(())
    }

    /// Crash files not yet acknowledged, oldest first.
    pub fn pending_crashes(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = fs::read_dir(self.crash_dir())
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| is_unacked_crash(p))
            .collect();
        v.sort();
        v
    }

    /// Mark a crash file as seen by renaming it `*.txt.seen`.
    pub fn acknowledge_crash(&self, path: &Path) -> Result<(), StoreError> {
        fs::rename(path, path.with_extension("txt.seen"))?;
        Ok(())
    }
}

fn is_unacked_crash(p: &Path) -> bool {
    p.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("crash-") && n.ends_with(".txt"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn theme_files_are_the_json_files_in_the_themes_folder_in_order() {
        let d = tempfile::tempdir().unwrap();
        let s = super::Store::new(d.path().join("cfg"), d.path().join("data"));
        assert!(s.read_theme_files().is_empty(), "no folder, no themes");
        std::fs::create_dir_all(s.themes_dir()).unwrap();
        std::fs::write(s.themes_dir().join("b.json"), "{}").unwrap();
        std::fs::write(s.themes_dir().join("a.json"), "[]").unwrap();
        std::fs::write(s.themes_dir().join("notes.txt"), "x").unwrap();
        std::fs::write(
            s.themes_dir().join("huge.json"),
            vec![b' '; 1024 * 1024 + 1],
        )
        .unwrap();
        let files = s.read_theme_files();
        let names: Vec<_> = files
            .iter()
            .map(|(p, r)| (p.file_name().unwrap().to_owned(), r.is_ok()))
            .collect();
        assert_eq!(
            names,
            vec![
                ("a.json".into(), true),
                ("b.json".into(), true),
                ("huge.json".into(), false)
            ]
        );
    }

    use super::*;

    #[test]
    fn extractors_are_saved_listed_and_deleted_by_name() {
        let (_d, s) = store();
        assert!(
            s.read_extractor_files().is_empty(),
            "no folder, no extractors"
        );
        s.save_extractor("Python dicts", "{% macro row(row) %}{% endmacro %}")
            .unwrap();
        s.save_extractor("a-first", "x").unwrap();
        std::fs::write(s.extractors_dir().join("notes.txt"), "x").unwrap();
        let names: Vec<_> = s
            .read_extractor_files()
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(names, ["Python dicts", "a-first"]);
        for bad in ["", " x", "../x", "a/b", ".hidden", "a\\b"] {
            assert!(s.save_extractor(bad, "x").is_err(), "{bad:?}");
        }
        s.delete_extractor("a-first").unwrap();
        s.delete_extractor("a-first").unwrap();
        assert_eq!(s.read_extractor_files().len(), 1);
    }

    fn store() -> (tempfile::TempDir, Store) {
        let d = tempfile::tempdir().unwrap();
        let s = Store::new(d.path().join("cfg"), d.path().join("data"));
        (d, s)
    }

    #[test]
    fn state_round_trip() {
        let (_d, s) = store();
        assert_eq!(s.load_state(), AppStateFile::default());
        let st = AppStateFile {
            window: Some(WindowState {
                x: 1.0,
                y: 2.0,
                width: 3.0,
                height: 4.0,
            }),
            last_used: Default::default(),
            last_server: [("id".to_owned(), "CockroachDB v26.4.0".to_owned())].into(),
            sidebar_width: Some(300.0),
            column_widths: Default::default(),
            recent_filters: Default::default(),
            query_split: None,
            recent_files: vec![PathBuf::from("/data/app.db")],
            recent_workspaces: vec![PathBuf::from("/data/shop")],
        };
        s.save_state(&st).unwrap();
        assert_eq!(s.load_state(), st);
    }

    /// SaveSlot up to 0.9 kept the last switch between light and dark there.
    #[test]
    fn a_state_file_with_the_old_switch_is_read() {
        let (_d, s) = store();
        fs::create_dir_all(&s.config_dir).unwrap();
        let file = s.config_dir.join("state.json");
        fs::write(&file, r#"{"dark_mode":true,"sidebar_width":300.0}"#).unwrap();
        let state = s.load_state();
        assert_eq!(state.sidebar_width, Some(300.0));
        s.save_state(&state).unwrap();
        assert!(!fs::read_to_string(file).unwrap().contains("dark_mode"));
    }

    #[test]
    fn corrupt_state_falls_back_to_default() {
        let (_d, s) = store();
        fs::create_dir_all(&s.config_dir).unwrap();
        fs::write(s.config_dir.join("state.json"), "{nope").unwrap();
        assert_eq!(s.load_state(), AppStateFile::default());
    }

    #[test]
    fn crash_ack_flow() {
        let (_d, s) = store();
        fs::create_dir_all(s.crash_dir()).unwrap();
        let p = s.crash_dir().join("crash-1.txt");
        fs::write(&p, "boom").unwrap();
        assert_eq!(s.pending_crashes(), vec![p.clone()]);
        s.acknowledge_crash(&p).unwrap();
        assert!(s.pending_crashes().is_empty());
    }

    /// Phase 8 secret-leak audit: write every kind of file the store owns from a profile that came
    /// from a URL full of secrets, then search the whole directory for them.
    #[test]
    fn no_file_the_store_writes_contains_a_password() {
        let (d, s) = store();
        let (p, pw) = saveslot_core::ConnectionProfile::from_url(
            "postgresql://alice:Hunter2-pw@db.example.com:5432/app?password=Q-Query-pw&sslpassword=K-Key-pw&passfile=%2Fhome%2Fx%2Fpgpass&sslmode=require",
        )
        .unwrap();
        assert_eq!(pw.as_deref(), Some("Hunter2-pw"));
        s.save_connections(std::slice::from_ref(&p), &[]).unwrap();
        s.save_settings(&UserSettings::default()).unwrap();
        s.save_state(&AppStateFile::default()).unwrap();
        let (db, _) = s.open_db();
        let h = s.history(db.clone(), 100);
        h.append(HistoryEntry {
            ts: 1,
            profile_id: p.id.to_string(),
            database: p.database.clone(),
            sql: "select 1".into(),
            duration_ms: 1,
            outcome: "ok".into(),
            rows: Some(1),
            truncated: false,
        })
        .unwrap();
        fs::create_dir_all(s.crash_dir()).unwrap();
        fs::write(s.crash_dir().join("crash-1.txt"), format!("{p:?}")).unwrap();
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            for e in fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else {
                    out.push(p);
                }
            }
        }
        let mut files = Vec::new();
        walk(d.path(), &mut files);
        assert!(files.len() >= 4, "{files:?}");
        for f in files {
            // Bytes, not text: `saveslot.db` is binary.
            let bytes = fs::read(&f).unwrap();
            for secret in ["Hunter2-pw", "Q-Query-pw", "K-Key-pw", "pgpass"] {
                let found = bytes.windows(secret.len()).any(|w| w == secret.as_bytes());
                assert!(!found, "{secret} found in {}", f.display());
            }
        }
    }

    #[test]
    fn recent_files_keep_the_newest_once_and_at_most_ten() {
        let mut st = AppStateFile::default();
        for i in 0..12 {
            st.remember_file(std::path::Path::new(&format!("/f{i}.db")));
        }
        st.remember_file(std::path::Path::new("/f5.db"));
        assert_eq!(st.recent_files.len(), RECENT_FILES);
        assert_eq!(st.recent_files[0], PathBuf::from("/f5.db"));
        assert_eq!(st.recent_files[1], PathBuf::from("/f11.db"));
        assert_eq!(
            st.recent_files
                .iter()
                .filter(|p| p.ends_with("f5.db"))
                .count(),
            1
        );
    }
}
