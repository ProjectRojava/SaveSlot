//! A versioned TOML file in the configuration folder holding one value per profile
//! (`virtual.toml`, `diagrams.toml`). Written atomically, like `connections.toml`.

use std::collections::BTreeMap;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::fsutil::atomic_write;
use crate::{Store, StoreError};

#[derive(Serialize, Deserialize)]
pub(crate) struct ProfileFile<T> {
    pub version: u32,
    /// By profile id.
    #[serde(default = "BTreeMap::new")]
    pub profiles: BTreeMap<String, T>,
}

impl Store {
    /// A missing file is empty; a corrupt or too-new one is renamed aside and reported.
    pub(crate) fn read_profile_file<T: Serialize + DeserializeOwned>(
        &self,
        name: &str,
        version: u32,
    ) -> Result<(ProfileFile<T>, Option<String>), StoreError> {
        let empty = || ProfileFile {
            version,
            profiles: BTreeMap::new(),
        };
        let path = self.config_dir.join(name);
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((empty(), None)),
            Err(e) => return Err(e.into()),
        };
        let why = match toml::from_str::<ProfileFile<T>>(&text) {
            Ok(f) if f.version <= version => return Ok((f, None)),
            Ok(f) => format!(
                "it was written by a newer SaveSlot (format version {})",
                f.version
            ),
            Err(e) => format!("it is corrupt ({})", e.message()),
        };
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let kept = format!("{name}.corrupt-{ts}");
        fs::rename(&path, self.config_dir.join(&kept))?;
        let notice = format!("{name} was ignored because {why}. It was kept as {kept}.");
        Ok((empty(), Some(notice)))
    }

    pub(crate) fn write_profile_file<T: Serialize>(
        &self,
        name: &str,
        file: &ProfileFile<T>,
    ) -> Result<(), StoreError> {
        let text =
            toml::to_string_pretty(file).map_err(|e| StoreError::Serialize(e.to_string()))?;
        atomic_write(&self.config_dir.join(name), text.as_bytes(), true)?;
        Ok(())
    }
}
