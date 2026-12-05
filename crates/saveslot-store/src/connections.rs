//! `connections.toml`: versioned, atomically written list of connection profiles.
//! Contains no secrets (passwords live in the keychain).

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use saveslot_core::{ConnectionProfile, FolderMeta};
use serde::{Deserialize, Serialize};

use crate::fsutil::atomic_write;
use crate::{Store, StoreError};

pub const CONNECTIONS_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct ConnectionsFile {
    version: u32,
    #[serde(default)]
    connections: Vec<ConnectionProfile>,
    /// Folders with a colour or no profiles; others exist through their profiles' `folder`.
    #[serde(default, rename = "folders", skip_serializing_if = "Vec::is_empty")]
    folders: Vec<FolderMeta>,
}

/// Result of loading: profiles plus an optional user-facing notice.
#[derive(Debug, Default)]
pub struct LoadedConnections {
    pub profiles: Vec<ConnectionProfile>,
    pub folders: Vec<FolderMeta>,
    pub notice: Option<String>,
}

impl Store {
    fn connections_path(&self) -> std::path::PathBuf {
        self.config_dir.join("connections.toml")
    }

    /// Load profiles. A missing file is an empty list; a corrupt or too-new file is renamed to
    /// `.corrupt-<ts>` and reported through `notice`. Never fails.
    pub fn load_connections(&self) -> LoadedConnections {
        let path = self.connections_path();
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return LoadedConnections::default();
            }
            Err(e) => {
                return LoadedConnections {
                    profiles: vec![],
                    folders: vec![],
                    notice: Some(format!("Could not read connections.toml: {e}")),
                };
            }
        };
        match toml::from_str::<ConnectionsFile>(&text) {
            Ok(f) if f.version <= CONNECTIONS_VERSION => LoadedConnections {
                profiles: f.connections,
                folders: f.folders,
                notice: None,
            },
            other => {
                let why = match other {
                    Ok(f) => format!(
                        "it was written by a newer SaveSlot (format version {})",
                        f.version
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
                tracing::warn!(?moved, "connections.toml unusable: {why}");
                LoadedConnections {
                    profiles: vec![],
                    folders: vec![],
                    notice: Some(format!(
                        "connections.toml was ignored because {why}. It was kept as {}.",
                        moved
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("a .corrupt file")
                    )),
                }
            }
        }
    }

    pub fn save_connections(
        &self,
        profiles: &[ConnectionProfile],
        folders: &[FolderMeta],
    ) -> Result<(), StoreError> {
        let file = ConnectionsFile {
            version: CONNECTIONS_VERSION,
            connections: profiles.to_vec(),
            folders: folders.to_vec(),
        };
        let text =
            toml::to_string_pretty(&file).map_err(|e| StoreError::Serialize(e.to_string()))?;
        atomic_write(&self.connections_path(), text.as_bytes(), true)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use saveslot_core::{EnvTag, TlsMode};

    fn store() -> (tempfile::TempDir, Store) {
        let d = tempfile::tempdir().unwrap();
        let s = Store::new(d.path().join("cfg"), d.path().join("data"));
        (d, s)
    }

    fn sample() -> ConnectionProfile {
        let mut p = ConnectionProfile::new("Local");
        p.color = EnvTag::Custom([1, 2, 3]);
        p.tls.mode = TlsMode::VerifyFull;
        p.options.insert("options".into(), "--cluster=x".into());
        p
    }

    #[test]
    fn round_trip_and_backup() {
        let (_d, s) = store();
        assert!(s.load_connections().profiles.is_empty());
        let a = sample();
        s.save_connections(std::slice::from_ref(&a), &[]).unwrap();
        let l = s.load_connections();
        assert_eq!(l.profiles, vec![a.clone()]);
        assert!(l.notice.is_none());
        // second save creates a backup of the first
        s.save_connections(&[], &[]).unwrap();
        assert!(s.config_dir.join("connections.toml.bak").exists());
        assert!(!s.config_dir.join("connections.toml.tmp").exists());
    }

    #[test]
    fn visibility_patterns_round_trip_and_are_written_only_when_set() {
        let (_d, s) = store();
        let mut p = sample();
        s.save_connections(std::slice::from_ref(&p), &[]).unwrap();
        let text = std::fs::read_to_string(s.config_dir.join("connections.toml")).unwrap();
        assert!(!text.contains("visibility"), "the default is not written");

        p.visibility.schemas.include = vec!["app_*".into()];
        p.visibility.schemas.exclude = vec!["app_tmp_*".into()];
        p.visibility.databases.exclude = vec!["template*".into()];
        s.save_connections(std::slice::from_ref(&p), &[]).unwrap();
        let text = std::fs::read_to_string(s.config_dir.join("connections.toml")).unwrap();
        // The table names the user manual shows.
        assert!(text.contains("[connections.visibility.schemas]"), "{text}");
        assert!(
            text.contains("[connections.visibility.databases]"),
            "{text}"
        );
        assert_eq!(s.load_connections().profiles, vec![p]);
    }

    #[test]
    fn folders_and_a_profiles_folder_round_trip_and_old_files_still_load() {
        let (_d, s) = store();
        let mut a = sample();
        a.folder = Some("Prod/EU".into());
        let folders = vec![
            FolderMeta {
                path: "Prod".into(),
                color: Some(EnvTag::Prod),
            },
            FolderMeta {
                path: "Empty".into(),
                color: None,
            },
        ];
        s.save_connections(std::slice::from_ref(&a), &folders)
            .unwrap();
        let l = s.load_connections();
        assert_eq!((l.profiles, l.folders), (vec![a], folders));

        // A file from before folders existed has neither key.
        fs::write(
            s.config_dir.join("connections.toml"),
            "version = 1\n[[connections]]\nid = \"6f1b0f9e-0000-4000-8000-000000000001\"\nname = \"old\"\nhost = \"h\"\nport = 5432\ndatabase = \"d\"\nuser = \"u\"\n",
        )
        .unwrap();
        let l = s.load_connections();
        assert!(l.notice.is_none(), "{:?}", l.notice);
        assert_eq!((l.profiles[0].folder.clone(), l.folders.len()), (None, 0));
    }

    #[test]
    fn file_contains_no_secrets() {
        let (_d, s) = store();
        let (p, pw) =
            ConnectionProfile::from_url("postgresql://u:SuperSecretPw1@h:5432/d").unwrap();
        assert_eq!(pw.as_deref(), Some("SuperSecretPw1"));
        s.save_connections(&[p], &[]).unwrap();
        let text = fs::read_to_string(s.config_dir.join("connections.toml")).unwrap();
        assert!(!text.contains("SuperSecretPw1"));
        assert!(text.contains("version = 1"));
    }

    #[test]
    fn corrupt_file_is_quarantined() {
        let (_d, s) = store();
        fs::create_dir_all(&s.config_dir).unwrap();
        fs::write(s.config_dir.join("connections.toml"), "version = [oops").unwrap();
        let l = s.load_connections();
        assert!(l.profiles.is_empty());
        assert!(l.notice.unwrap().contains("corrupt"));
        assert!(!s.config_dir.join("connections.toml").exists());
        let n = fs::read_dir(&s.config_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
            .count();
        assert_eq!(n, 1);
    }

    #[test]
    fn newer_version_is_not_overwritten_silently() {
        let (_d, s) = store();
        fs::create_dir_all(&s.config_dir).unwrap();
        fs::write(s.config_dir.join("connections.toml"), "version = 99\n").unwrap();
        let l = s.load_connections();
        assert!(l.notice.unwrap().contains("newer"));
    }
}
