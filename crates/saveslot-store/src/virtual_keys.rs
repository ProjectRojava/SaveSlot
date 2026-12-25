//! `virtual.toml`: the virtual foreign keys and columns of each profile (Phase 14p).

use saveslot_core::VirtualSchema;
use uuid::Uuid;

use crate::newer::Format;
use crate::profile_file::ProfileFile;
use crate::{Store, StoreError};

pub(crate) const FORMAT: Format = Format {
    file: "virtual.toml",
    version: 1,
    needs: "0.7.0",
};

impl Store {
    /// The profile's virtual keys and columns, and a notice when the file could not be used.
    pub fn load_virtual(&self, profile: Uuid) -> (VirtualSchema, Option<String>) {
        match self.read_profile_file::<VirtualSchema>(&FORMAT) {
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
        let (mut file, _): (ProfileFile<VirtualSchema>, _) = self.read_profile_file(&FORMAT)?;
        if schema.is_empty() {
            file.profiles.remove(&profile.to_string());
        } else {
            file.profiles.insert(profile.to_string(), schema.clone());
        }
        self.write_profile_file(&FORMAT, file)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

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
