//! The two `run.toml` files: a workspace's and this computer's (ADR-101). The form is
//! `saveslot_core::run_config`'s; this module reads and changes the files.
//!
//! A change is made on the file as it is now. One that cannot be read is reported and left as it
//! is: it may be somebody else's, or half merged.

use std::fs;
use std::io::ErrorKind;

use saveslot_core::run_config::{
    Place, RUN_CONFIG_NEEDS, RUN_CONFIG_VERSION, RunConfig, RunConfigDoc,
};
use saveslot_core::workspace::check_secrets;

use crate::fsutil::atomic_write;
use crate::newer::Format;
use crate::{OpenWorkspace, Store, StoreError, WorkspaceError};

const FILE: &str = "run.toml";
pub(crate) const FORMAT: Format = Format {
    file: FILE,
    version: RUN_CONFIG_VERSION,
    needs: RUN_CONFIG_NEEDS,
};

#[derive(Debug, Default, PartialEq)]
pub struct LoadedRunConfigs {
    pub configs: Vec<RunConfig>,
    /// What is wrong with the file, to be shown.
    pub notes: Vec<String>,
}

impl LoadedRunConfigs {
    fn unused(note: String) -> Self {
        Self {
            configs: Vec::new(),
            notes: vec![note],
        }
    }

    fn of(text: &str, place: Place) -> Self {
        match RunConfigDoc::parse(text, place) {
            Err(e) => Self::unused(format!("{FILE} cannot be read: {e}")),
            Ok(doc) if doc.is_newer() => Self::unused(format!(
                "{FILE} was written by a newer SaveSlot and is not used."
            )),
            Ok(doc) => {
                let (configs, notes) = doc.configs();
                Self { configs, notes }
            }
        }
    }
}

impl Store {
    /// The run configurations of this computer. Never fails.
    pub fn load_run_configs(&self) -> LoadedRunConfigs {
        match fs::read_to_string(self.config_dir.join(FILE)) {
            Ok(text) => LoadedRunConfigs::of(&text, Place::Computer),
            Err(e) if e.kind() == ErrorKind::NotFound => LoadedRunConfigs::default(),
            Err(e) => LoadedRunConfigs::unused(format!("{FILE} cannot be read: {e}")),
        }
    }

    pub fn change_run_configs(
        &self,
        change: impl FnOnce(&mut RunConfigDoc),
    ) -> Result<(), StoreError> {
        if let Some(newer) = self.newer_config_file(&FORMAT) {
            return Err(StoreError::Newer(newer));
        }
        let path = self.config_dir.join(FILE);
        let before = match fs::read_to_string(&path) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let mut doc = match &before {
            None => RunConfigDoc::new(Place::Computer),
            Some(text) => RunConfigDoc::parse(text, Place::Computer)
                .map_err(|e| StoreError::Invalid(format!("{FILE} cannot be read: {e}")))?,
        };
        let before = doc.to_text();
        change(&mut doc);
        let text = doc.to_text();
        if text == before {
            return Ok(());
        }
        check_secrets(FILE, &text).map_err(|found| {
            StoreError::Invalid(format!(
                "{FILE} was not written: {} looks like {}.",
                found.key, found.what
            ))
        })?;
        atomic_write(&path, text.as_bytes(), true)?;
        Ok(())
    }
}

impl OpenWorkspace {
    /// The run configurations shared with this folder. Never fails.
    pub fn load_run_configs(&self) -> LoadedRunConfigs {
        match self.read_or_missing(FILE) {
            Ok(None) => LoadedRunConfigs::default(),
            Ok(Some(text)) => LoadedRunConfigs::of(&text, Place::Workspace),
            Err(e) => LoadedRunConfigs::unused(e.to_string()),
        }
    }

    pub fn change_run_configs(
        &self,
        change: impl FnOnce(&mut RunConfigDoc),
    ) -> Result<(), WorkspaceError> {
        let before = self.read_or_missing(FILE)?;
        let mut doc = match &before {
            None => RunConfigDoc::new(Place::Workspace),
            Some(text) => RunConfigDoc::parse(text, Place::Workspace).map_err(|_| {
                WorkspaceError::Unreadable {
                    file: FILE.to_string(),
                }
            })?,
        };
        let before = doc.to_text();
        change(&mut doc);
        let text = doc.to_text();
        if text == before {
            return Ok(());
        }
        self.write(FILE, &text)
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use saveslot_core::run_config::{Script, SourceRef};
    use saveslot_core::workspace::RelPath;
    use uuid::Uuid;

    use super::*;
    use crate::open_workspace;

    struct Both {
        _dir: tempfile::TempDir,
        store: Store,
        ws: OpenWorkspace,
    }

    fn both() -> Both {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("cfg"), dir.path().join("data"));
        fs::create_dir_all(&store.config_dir).unwrap();
        fs::create_dir_all(dir.path().join("ws")).unwrap();
        let ws = open_workspace(&dir.path().join("ws")).unwrap();
        Both {
            _dir: dir,
            store,
            ws,
        }
    }

    impl Both {
        fn path(&self, place: Place) -> PathBuf {
            match place {
                Place::Computer => self.store.config_dir.join("run.toml"),
                Place::Workspace => self.ws.root.join(".saveslot/run.toml"),
            }
        }

        fn load(&self, place: Place) -> LoadedRunConfigs {
            match place {
                Place::Computer => self.store.load_run_configs(),
                Place::Workspace => self.ws.load_run_configs(),
            }
        }

        /// The error as the user reads it.
        fn change(
            &self,
            place: Place,
            change: impl FnOnce(&mut RunConfigDoc),
        ) -> Result<(), String> {
            match place {
                Place::Computer => self
                    .store
                    .change_run_configs(change)
                    .map_err(|e| e.to_string()),
                Place::Workspace => self
                    .ws
                    .change_run_configs(change)
                    .map_err(|e| e.to_string()),
            }
        }

        fn put(&self, place: Place, text: &str) {
            let path = self.path(place);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }

    const PLACES: [Place; 2] = [Place::Workspace, Place::Computer];

    fn config(n: u128, place: Place) -> RunConfig {
        RunConfig {
            id: Uuid::from_u128(n),
            name: format!("c{n}"),
            script: match place {
                Place::Workspace => Script::Inside(RelPath::new("a.sql").unwrap()),
                Place::Computer => Script::File(std::env::temp_dir().join("a.sql")),
            },
            source: SourceRef::Workspace(Uuid::from_u128(100)),
            workspace: None,
            database: None,
            schema: None,
            transactions: None,
            stop_on_error: true,
            values: Default::default(),
        }
    }

    fn all_files(dir: &Path) -> usize {
        fs::read_dir(dir).map_or(0, |d| d.count())
    }

    #[test]
    fn a_run_configuration_change_is_made_on_the_file_as_it_is_now() {
        for place in PLACES {
            let b = both();
            b.change(place, |d| d.set(&config(1, place))).unwrap();
            let loaded = b.load(place);
            // Somebody adds one, with a comment, while ours is on screen.
            let mut theirs = RunConfigDoc::new(place);
            theirs.set(&config(1, place));
            theirs.set(&config(2, place));
            b.put(place, &format!("# pulled\n{}", theirs.to_text()));
            let mut ours = loaded.configs[0].clone();
            ours.schema = Some("s".into());
            b.change(place, |d| d.set(&ours)).unwrap();
            assert_eq!(b.load(place).configs, [ours, config(2, place)]);
            let text = fs::read_to_string(b.path(place)).unwrap();
            assert!(text.starts_with("# pulled"), "{text}");
        }
    }

    #[test]
    fn without_a_file_there_are_none_and_nothing_is_written_without_a_change() {
        let b = both();
        for place in PLACES {
            assert_eq!(b.load(place), LoadedRunConfigs::default());
            b.change(place, |_| {}).unwrap();
        }
        assert_eq!(all_files(&b.ws.root), 0);
        assert_eq!(all_files(&b.store.config_dir), 0);
    }

    #[test]
    fn a_damaged_or_newer_run_file_is_reported_and_left_as_it_is() {
        let merged = "<<<<<<< HEAD\nformat = 1\n";
        let big = format!("format = 1\n# {}\n", "x".repeat(1024 * 1024));
        for (place, text) in [
            (Place::Workspace, merged),
            (Place::Computer, merged),
            (Place::Workspace, "configuration = 1\n"),
            (Place::Computer, "configuration = 1\n"),
            (Place::Workspace, "format = 2\n"),
            (Place::Computer, "version = 2\nneeds = \"0.12.0\"\n"),
            (Place::Workspace, big.as_str()),
        ] {
            let b = both();
            b.put(place, text);
            let loaded = b.load(place);
            assert!(loaded.configs.is_empty());
            assert_eq!(loaded.notes.len(), 1);
            assert!(loaded.notes[0].contains("run.toml"), "{:?}", loaded.notes);
            let why = b.change(place, |d| d.set(&config(1, place))).unwrap_err();
            assert!(why.contains("run.toml"), "{why}");
            assert_eq!(fs::read_to_string(b.path(place)).unwrap(), text);
        }
    }

    #[test]
    fn a_url_with_a_password_is_refused_and_the_parameter_named() {
        for place in PLACES {
            let b = both();
            let mut c = config(1, place);
            c.values
                .insert("target".into(), Some("postgres://u:hunter2@h/d".into()));
            let why = b.change(place, |d| d.set(&c)).unwrap_err();
            assert!(why.contains("target") && !why.contains("hunter2"), "{why}");
            assert!(!b.path(place).exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_workspace_is_neither_read_nor_written() {
        let b = both();
        let outside = b.store.config_dir.join("elsewhere.toml");
        fs::write(&outside, "format = 1\n").unwrap();
        fs::create_dir_all(b.ws.root.join(".saveslot")).unwrap();
        std::os::unix::fs::symlink(&outside, b.path(Place::Workspace)).unwrap();
        assert_eq!(b.load(Place::Workspace).notes.len(), 1);
        let place = Place::Workspace;
        b.change(place, |d| d.set(&config(1, place))).unwrap_err();
        assert_eq!(fs::read_to_string(&outside).unwrap(), "format = 1\n");
    }
}
