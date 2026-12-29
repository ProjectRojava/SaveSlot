//! `keymap.toml`: the chosen keymap and the user's own shortcuts. The form is
//! `saveslot_core::keymap`'s; this module only reads and writes the file.

use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use saveslot_core::keymap::{Catalogue, KeymapFile, NEEDS, Os, VERSION, read, write};

use crate::fsutil::atomic_write;
use crate::newer::Format;
use crate::{Store, StoreError};

pub(crate) const FORMAT: Format = Format {
    file: "keymap.toml",
    version: VERSION,
    needs: NEEDS,
};

#[derive(Debug, Default)]
pub struct LoadedKeymap {
    pub file: KeymapFile,
    /// Set when the file could not be used, for the UI to show once.
    pub notice: Option<String>,
}

impl Store {
    pub fn keymap_path(&self) -> PathBuf {
        self.config_dir.join(FORMAT.file)
    }

    /// The user's keymap. A damaged file is set aside as `.corrupt-<ts>`, a newer one left alone,
    /// and both are reported through `notice`. Never fails.
    pub fn load_keymap(&self, os: Os, catalogue: &Catalogue) -> LoadedKeymap {
        let unused = |notice: String| LoadedKeymap {
            file: KeymapFile::default(),
            notice: Some(notice),
        };
        if let Some(newer) = self.newer_config_file(&FORMAT) {
            return unused(newer.to_string());
        }
        let path = self.keymap_path();
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => return LoadedKeymap::default(),
            Err(e) => return unused(format!("Could not read keymap.toml: {e}")),
        };
        match read(&text, os, catalogue) {
            Ok(file) => LoadedKeymap { file, notice: None },
            Err(e) => {
                let why = e.message();
                let ts = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                let kept = format!("{}.corrupt-{ts}", FORMAT.file);
                unused(match fs::rename(&path, self.config_dir.join(&kept)) {
                    Ok(()) => format!(
                        "keymap.toml was ignored because it is corrupt ({why}). It was kept as {kept}."
                    ),
                    Err(e) => format!(
                        "keymap.toml was ignored because it is corrupt ({why}). It could not be renamed: {e}"
                    ),
                })
            }
        }
    }

    /// Changes the keymap as the file has it now, so that what was edited by hand meanwhile stays,
    /// and returns the result.
    pub fn change_keymap(
        &self,
        os: Os,
        catalogue: &Catalogue,
        change: impl FnOnce(&mut KeymapFile),
    ) -> Result<KeymapFile, StoreError> {
        if let Some(newer) = self.newer_config_file(&FORMAT) {
            return Err(StoreError::Newer(newer));
        }
        let damaged = |e: toml_edit::TomlError| {
            StoreError::Invalid(format!("keymap.toml cannot be read: {}", e.message()))
        };
        let existing = match fs::read_to_string(self.keymap_path()) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        let mut file = read(&existing, os, catalogue).map_err(damaged)?;
        change(&mut file);
        let text = write(&existing, &file, os, catalogue).map_err(damaged)?;
        if text != existing {
            atomic_write(&self.keymap_path(), text.as_bytes(), true)?;
        }
        Ok(file)
    }
}

#[cfg(test)]
mod tests {
    use saveslot_core::keymap::{Area, Command, Entry, Keys, Preset};

    use super::*;

    static CATALOGUE: Catalogue = Catalogue {
        commands: &[
            Command {
                name: "Run",
                places: &[(Area::SqlEditor, "Run")],
                reached: "",
                assignable: true,
            },
            Command {
                name: "Find",
                places: &[(Area::MainWindow, "Find")],
                reached: "",
                assignable: true,
            },
        ],
        aliases: &[],
        meant: &[],
    };

    fn store() -> (tempfile::TempDir, Store) {
        let d = tempfile::tempdir().unwrap();
        let s = Store::new(d.path().join("cfg"), d.path().join("data"));
        fs::create_dir_all(&s.config_dir).unwrap();
        (d, s)
    }

    fn run_with(key: &str) -> Entry {
        Entry {
            command: "Run",
            area: Area::SqlEditor,
            keys: vec![Keys::parse(key, Os::Linux).unwrap()],
        }
    }

    #[test]
    fn without_a_file_the_saveslot_keymap_is_used_and_nothing_is_written() {
        let (_d, s) = store();
        let l = s.load_keymap(Os::Linux, &CATALOGUE);
        assert_eq!((l.file, l.notice), (KeymapFile::default(), None));
        assert!(!s.keymap_path().exists());
    }

    #[test]
    fn a_damaged_keymap_is_set_aside_and_reported() {
        let (_d, s) = store();
        fs::write(s.keymap_path(), "[sql-editor\nRun = [").unwrap();
        let l = s.load_keymap(Os::Linux, &CATALOGUE);
        assert_eq!(l.file, KeymapFile::default());
        assert!(l.notice.unwrap().contains("kept as keymap.toml.corrupt-"));
        assert!(!s.keymap_path().exists());
        let kept = fs::read_dir(&s.config_dir)
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(
            fs::read_to_string(kept.path()).unwrap(),
            "[sql-editor\nRun = ["
        );
    }

    #[test]
    fn saving_keeps_what_was_edited_meanwhile() {
        let (_d, s) = store();
        s.change_keymap(Os::Linux, &CATALOGUE, |f| f.entries.push(run_with("f5")))
            .unwrap();
        let text = fs::read_to_string(s.keymap_path()).unwrap();
        let edited = format!("{text}\n# mine\n[main-window]\nFind = [\"f9\"]\n");
        fs::write(s.keymap_path(), &edited).unwrap();

        let file = s
            .change_keymap(Os::Linux, &CATALOGUE, |f| f.preset = Preset::VsCode)
            .unwrap();
        assert_eq!(file.entries.len(), 2);
        let text = fs::read_to_string(s.keymap_path()).unwrap();
        assert!(
            text.contains("# mine\n[main-window]\nFind = [\"f9\"]"),
            "{text}"
        );
        assert!(text.contains("Run = [\"f5\"]"), "{text}");
        assert_eq!(s.load_keymap(Os::Linux, &CATALOGUE).file, file);
    }

    #[test]
    fn a_file_damaged_meanwhile_is_not_written_over() {
        let (_d, s) = store();
        fs::write(s.keymap_path(), "= nope").unwrap();
        let e = s
            .change_keymap(Os::Linux, &CATALOGUE, |f| f.entries.push(run_with("f5")))
            .unwrap_err();
        assert!(e.to_string().contains("keymap.toml"), "{e}");
        assert_eq!(fs::read_to_string(s.keymap_path()).unwrap(), "= nope");
    }
}
