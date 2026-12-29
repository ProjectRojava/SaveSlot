//! A versioned TOML file in the configuration folder holding one value per profile
//! (`virtual.toml`, `diagrams.toml`). Written atomically, like `connections.toml`.

use std::collections::BTreeMap;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::fsutil::atomic_write;
use crate::newer::Format;
use crate::{Store, StoreError};

#[derive(Serialize, Deserialize)]
pub(crate) struct ProfileFile<T> {
    pub version: u32,
    /// [`Format::needs`]; not part of the files in a workspace (ADR-085).
    #[serde(skip_deserializing, skip_serializing_if = "str::is_empty")]
    pub needs: &'static str,
    /// By profile id.
    #[serde(default = "BTreeMap::new")]
    pub profiles: BTreeMap<String, T>,
}

impl Store {
    /// A missing file is empty; a corrupt one is renamed aside and reported. A newer one is an
    /// error and stays as it is.
    pub(crate) fn read_profile_file<T: Serialize + DeserializeOwned>(
        &self,
        format: &Format,
    ) -> Result<(ProfileFile<T>, Option<String>), StoreError> {
        if let Some(newer) = self.newer_config_file(format) {
            return Err(StoreError::Newer(newer));
        }
        let name = format.file;
        let empty = || ProfileFile {
            version: format.version,
            needs: format.needs,
            profiles: BTreeMap::new(),
        };
        let path = self.config_dir.join(name);
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((empty(), None)),
            Err(e) => return Err(e.into()),
        };
        let error = match toml::from_str::<ProfileFile<T>>(&text) {
            Ok(f) => return Ok((f, None)),
            Err(e) => e,
        };
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let kept = format!("{name}.corrupt-{ts}");
        fs::rename(&path, self.config_dir.join(&kept))?;
        let notice = format!(
            "{name} was ignored because it is corrupt ({}). It was kept as {kept}.",
            error.message()
        );
        Ok((empty(), Some(notice)))
    }

    pub(crate) fn write_profile_file<T: Serialize>(
        &self,
        format: &Format,
        mut file: ProfileFile<T>,
    ) -> Result<(), StoreError> {
        file.version = format.version;
        file.needs = format.needs;
        let text =
            toml::to_string_pretty(&file).map_err(|e| StoreError::Serialize(e.to_string()))?;
        atomic_write(&self.config_dir.join(format.file), text.as_bytes(), true)?;
        Ok(())
    }
}
