//! `virtual.toml`: the virtual foreign keys and columns of each profile (Phase 14p). Versioned
//! and atomically written, like `connections.toml`.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use saveslot_core::VirtualSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::fsutil::atomic_write;
use crate::{Store, StoreError};

const VIRTUAL_VERSION: u32 = 1;

#[derive(Default, Serialize, Deserialize)]
struct VirtualFile {
    version: u32,
    /// By profile id.
    #[serde(default)]
    profiles: BTreeMap<String, VirtualSchema>,
}

impl Store {
    fn virtual_path(&self) -> PathBuf {
        self.config_dir.join("virtual.toml")
    }

    /// A missing file is empty; a corrupt or too-new one is renamed aside and reported.
    fn read_virtual(&self) -> Result<(VirtualFile, Option<String>), StoreError> {
        let path = self.virtual_path();
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok((VirtualFile::default(), None));
            }
            Err(e) => return Err(e.into()),
        };
        let why = match toml::from_str::<VirtualFile>(&text) {
            Ok(f) if f.version <= VIRTUAL_VERSION => return Ok((f, None)),
            Ok(f) => format!(
                "it was written by a newer SaveSlot (format version {})",
                f.version
            ),
            Err(e) => format!("it is corrupt ({})", e.message()),
        };
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let name = format!("virtual.toml.corrupt-{ts}");
        fs::rename(&path, self.config_dir.join(&name))?;
        let notice = format!("virtual.toml was ignored because {why}. It was kept as {name}.");
        Ok((VirtualFile::default(), Some(notice)))
    }

    /// The profile's virtual keys and columns, and a notice when the file could not be used.
    pub fn load_virtual(&self, profile: Uuid) -> (VirtualSchema, Option<String>) {
        match self.read_virtual() {
            Ok((mut file, notice)) => (
                file.profiles
                    .remove(&profile.to_string())
                    .unwrap_or_default(),
                notice,
            ),
            Err(e) => (
                VirtualSchema::default(),
                Some(format!("Could not read virtual.toml: {e}")),
            ),
        }
    }

    pub fn save_virtual(&self, profile: Uuid, schema: &VirtualSchema) -> Result<(), StoreError> {
        // A file that cannot be read is not overwritten.
        let (mut file, _) = self.read_virtual()?;
        file.version = VIRTUAL_VERSION;
        if schema.is_empty() {
            file.profiles.remove(&profile.to_string());
        } else {
            file.profiles.insert(profile.to_string(), schema.clone());
        }
        let text =
            toml::to_string_pretty(&file).map_err(|e| StoreError::Serialize(e.to_string()))?;
        atomic_write(&self.virtual_path(), text.as_bytes(), true)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use saveslot_core::{VirtualColumn, VirtualForeignKey};

    use super::*;

    #[test]
    fn each_profile_keeps_its_own_and_a_corrupt_file_is_set_aside() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Store::new(dir.path().to_owned(), dir.path().to_owned());
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let schema = VirtualSchema {
            foreign_keys: vec![VirtualForeignKey {
                database: "db".into(),
                schema: "public".into(),
                table: "child".into(),
                columns: vec!["parent".into()],
                ref_schema: "public".into(),
                ref_table: "parent".into(),
                ref_columns: vec!["id".into()],
            }],
            columns: vec![VirtualColumn {
                database: "db".into(),
                schema: "public".into(),
                table: "child".into(),
                name: "twice".into(),
                expression: "n * 2 -- \"quoted\"".into(),
            }],
        };
        store.save_virtual(a, &schema).expect("saved");
        store
            .save_virtual(b, &VirtualSchema::default())
            .expect("saved");
        assert_eq!(store.load_virtual(a), (schema, None));
        assert!(store.load_virtual(b).0.is_empty());

        fs::write(dir.path().join("virtual.toml"), "version = [").expect("broken");
        let (empty, notice) = store.load_virtual(a);
        assert!(empty.is_empty());
        assert!(notice.expect("told").contains("was kept as"));
    }
}
