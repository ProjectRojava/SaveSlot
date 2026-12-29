//! `diagrams.toml`: how each ER diagram of a profile was arranged (Phase 14r). A diagram is
//! named by what it was opened from, so opening that again finds it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::newer::Format;
use crate::profile_file::ProfileFile;
use crate::{Store, StoreError};

pub(crate) const FORMAT: Format = Format {
    file: "diagrams.toml",
    version: 1,
    needs: "0.7.0",
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagramTable {
    pub schema: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagramPosition {
    pub schema: String,
    pub name: String,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DiagramState {
    /// `all`, `keys` or `names`; empty for the default.
    #[serde(default)]
    pub detail: String,
    /// How far related tables are followed; `None` for the default.
    #[serde(default)]
    pub depth: Option<usize>,
    /// Tables added and taken away by hand.
    #[serde(default)]
    pub added: Vec<DiagramTable>,
    #[serde(default)]
    pub removed: Vec<DiagramTable>,
    #[serde(default)]
    pub positions: Vec<DiagramPosition>,
}

type Diagrams = BTreeMap<String, DiagramState>;

impl Store {
    /// The saved arrangement of diagram `key`, and a notice when the file could not be used.
    pub fn load_diagram(&self, profile: Uuid, key: &str) -> (DiagramState, Option<String>) {
        match self.read_profile_file::<Diagrams>(&FORMAT) {
            Ok((mut file, notice)) => (
                file.profiles
                    .remove(&profile.to_string())
                    .and_then(|mut d| d.remove(key))
                    .unwrap_or_default(),
                notice,
            ),
            Err(e) => (
                DiagramState::default(),
                Some(format!("Could not read {}: {e}", FORMAT.file)),
            ),
        }
    }

    pub fn save_diagram(
        &self,
        profile: Uuid,
        key: &str,
        state: &DiagramState,
    ) -> Result<(), StoreError> {
        // A file that cannot be read is not overwritten.
        let (mut file, _): (ProfileFile<Diagrams>, _) = self.read_profile_file(&FORMAT)?;
        let diagrams = file.profiles.entry(profile.to_string()).or_default();
        if *state == DiagramState::default() {
            diagrams.remove(key);
        } else {
            diagrams.insert(key.to_owned(), state.clone());
        }
        file.profiles.retain(|_, d| !d.is_empty());
        self.write_profile_file(&FORMAT, file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_diagram_keeps_its_own_arrangement_and_a_corrupt_file_is_set_aside() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Store::new(dir.path().to_owned(), dir.path().to_owned());
        let profile = Uuid::new_v4();
        let state = DiagramState {
            detail: "keys".into(),
            depth: Some(2),
            positions: vec![DiagramPosition {
                schema: "public".into(),
                name: "a.b \"c\"".into(),
                x: 10.5,
                y: -3.0,
            }],
            ..DiagramState::default()
        };
        store
            .save_diagram(profile, "db/public", &state)
            .expect("saved");
        assert_eq!(store.load_diagram(profile, "db/public"), (state, None));
        assert_eq!(
            store.load_diagram(profile, "db/other").0,
            DiagramState::default()
        );

        std::fs::write(dir.path().join(FORMAT.file), "version = [").expect("broken");
        let (empty, notice) = store.load_diagram(profile, "db/public");
        assert_eq!(empty, DiagramState::default());
        assert!(notice.expect("told").contains("was kept as"));
    }
}
