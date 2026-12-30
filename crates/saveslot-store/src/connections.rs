//! `connections.toml`: versioned, atomically written list of connection profiles.
//! Contains no secrets (passwords live in the keychain).

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use saveslot_core::{
    ConnectionProfile, EngineKind, FolderMeta, SavedProfile, complete_saved_profile,
};
use serde::{Deserialize, Serialize};

use crate::fsutil::atomic_write;
use crate::newer::Format;
use crate::{Store, StoreError};

/// The newest format this version reads.
pub const CONNECTIONS_VERSION: u32 = 3;
pub(crate) const FORMAT: Format = Format {
    file: "connections.toml",
    version: CONNECTIONS_VERSION,
    needs: "0.11.0",
};

/// The format to write `profiles` in, and the first release that reads it. Only an engine that
/// 0.10 does not know needs the newer one: 0.10 would take such a file for a damaged one and set
/// it aside, and it can still read every other.
fn format_for(profiles: &[ConnectionProfile]) -> (u32, &'static str) {
    if profiles.iter().any(|p| p.engine == EngineKind::DuckDb) {
        (FORMAT.version, FORMAT.needs)
    } else {
        (2, "0.10.0")
    }
}

#[derive(Serialize, Deserialize)]
struct ConnectionsFile<P = ConnectionProfile> {
    version: u32,
    #[serde(skip_deserializing)]
    needs: &'static str,
    // Named, or serde asks for `P: Default`.
    #[serde(default = "Vec::new")]
    connections: Vec<P>,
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

fn parse(text: &str) -> Result<ConnectionsFile, toml::de::Error> {
    let mut file: toml::Table = toml::from_str(text)?;
    if let Some(toml::Value::Array(entries)) = file.get_mut("connections") {
        for entry in entries.iter_mut().filter_map(toml::Value::as_table_mut) {
            complete_saved_profile(entry);
        }
    }
    file.try_into()
}

/// The connections and folders of the file's `text`.
pub(crate) fn parse_list(
    text: &str,
) -> Result<(Vec<ConnectionProfile>, Vec<FolderMeta>), toml::de::Error> {
    parse(text).map(|f| (f.connections, f.folders))
}

/// The file's text with these connections and folders.
pub(crate) fn text(
    profiles: &[ConnectionProfile],
    folders: &[FolderMeta],
) -> Result<String, StoreError> {
    let (version, needs) = format_for(profiles);
    let file = ConnectionsFile {
        version,
        needs,
        connections: profiles.iter().map(SavedProfile).collect(),
        folders: folders.to_vec(),
    };
    toml::to_string_pretty(&file).map_err(|e| StoreError::Serialize(e.to_string()))
}

impl Store {
    fn connections_path(&self) -> std::path::PathBuf {
        self.config_dir.join("connections.toml")
    }

    /// The profiles as the file has them now, for a look in passing: nothing is moved or reported.
    /// `None` when it cannot be read.
    pub fn read_connections(&self) -> Option<Vec<ConnectionProfile>> {
        if self.newer_config_file(&FORMAT).is_some() {
            return None;
        }
        match fs::read_to_string(self.connections_path()) {
            Ok(text) => parse(&text).ok().map(|f| f.connections),
            Err(e) => (e.kind() == std::io::ErrorKind::NotFound).then(Vec::new),
        }
    }

    /// Load profiles. A missing file is an empty list; a corrupt file is renamed to
    /// `.corrupt-<ts>`, a newer one left alone, and both reported through `notice`. Never fails.
    pub fn load_connections(&self) -> LoadedConnections {
        if let Some(newer) = self.newer_config_file(&FORMAT) {
            return LoadedConnections {
                notice: Some(newer.to_string()),
                ..LoadedConnections::default()
            };
        }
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
        match parse(&text) {
            Ok(f) => LoadedConnections {
                profiles: f.connections,
                folders: f.folders,
                notice: None,
            },
            Err(e) => {
                let why = e.message();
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
                        "connections.toml was ignored because it is corrupt ({why}). It was kept as {}.",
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
        if let Some(newer) = self.newer_config_file(&FORMAT) {
            return Err(StoreError::Newer(newer));
        }
        let text = text(profiles, folders)?;
        atomic_write(&self.connections_path(), text.as_bytes(), true)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use saveslot_core::{DdlSettings, DuckDbSettings, EnvTag, SqliteSettings, TlsMode};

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
        assert!(text.contains("version = 2"));
    }

    const ID: &str = "6f1b0f9e-0000-4000-8000-000000000001";

    fn folder_profile() -> ConnectionProfile {
        let mut p = ConnectionProfile::ddl_folder(
            "Shop schema",
            EngineKind::Postgres,
            DdlSettings {
                path: "/code/shop/db".into(),
                schema: None,
                read_first: Vec::new(),
            },
        );
        p.id = ID.parse().unwrap();
        p
    }

    fn written(s: &Store) -> String {
        fs::read_to_string(s.config_dir.join("connections.toml")).unwrap()
    }

    #[test]
    fn a_saved_ddl_folder_holds_only_what_a_folder_has_and_round_trips() {
        let (_d, s) = store();
        let mut p = folder_profile();
        s.save_connections(std::slice::from_ref(&p), &[]).unwrap();
        assert_eq!(
            written(&s),
            format!(
                "version = 2\nneeds = \"0.10.0\"\n\n[[connections]]\nid = \"{ID}\"\n\
                 name = \"Shop schema\"\nengine = \"postgres\"\ndatabase = \"Shop schema\"\n\n\
                 [connections.ddl]\npath = \"/code/shop/db\"\n"
            )
        );
        assert_eq!(s.load_connections().profiles, vec![p.clone()]);

        p.color = EnvTag::Prod;
        p.folder = Some("Schemas".into());
        let ddl = p.ddl.as_mut().unwrap();
        ddl.schema = Some("shop".into());
        ddl.read_first = vec!["types.sql".into(), "tables/".into()];
        s.save_connections(std::slice::from_ref(&p), &[]).unwrap();
        assert_eq!(s.load_connections().profiles, vec![p]);
    }

    #[test]
    fn read_first_is_written_and_read_with_forward_slashes() {
        let (_d, s) = store();
        let mut p = folder_profile();
        p.ddl.as_mut().unwrap().read_first = vec!["types\\a.sql".into(), "tables\\".into()];
        s.save_connections(std::slice::from_ref(&p), &[]).unwrap();
        let text = written(&s);
        assert!(
            text.contains("\"types/a.sql\"") && text.contains("\"tables/\""),
            "{text}"
        );
        assert!(!text.contains('\\'), "{text}");

        // Typed into the file by hand.
        let edited = text.replace("\"types/a.sql\"", "'types\\a.sql'");
        fs::write(s.config_dir.join("connections.toml"), edited).unwrap();
        let loaded = s.load_connections().profiles.remove(0);
        assert_eq!(loaded.ddl.unwrap().read_first, ["types/a.sql", "tables/"]);
    }

    #[test]
    fn a_ddl_folder_with_only_the_keys_of_the_design_loads() {
        let (_d, s) = store();
        fs::create_dir_all(&s.config_dir).unwrap();
        fs::write(
            s.config_dir.join("connections.toml"),
            format!(
                "version = 2\n[[connections]]\nid = \"{ID}\"\nname = \"Shop schema\"\n\
                 engine = \"postgres\"\n[connections.ddl]\npath = \"/code/shop/db\"\n"
            ),
        )
        .unwrap();
        let l = s.load_connections();
        assert_eq!((l.profiles, l.notice), (vec![folder_profile()], None));
    }

    #[test]
    fn server_and_sqlite_entries_are_written_as_before_and_need_their_keys() {
        let (_d, s) = store();
        let sqlite = ConnectionProfile::sqlite("f", SqliteSettings::new("/data/app.db"));
        let profiles = vec![sample(), sqlite];
        s.save_connections(&profiles, &[]).unwrap();
        #[derive(Serialize)]
        struct Before {
            version: u32,
            needs: &'static str,
            connections: Vec<ConnectionProfile>,
        }
        let before = Before {
            version: 2,
            needs: "0.10.0",
            connections: profiles,
        };
        assert_eq!(written(&s), toml::to_string_pretty(&before).unwrap());

        fs::write(
            s.config_dir.join("connections.toml"),
            format!("version = 2\n[[connections]]\nid = \"{ID}\"\nname = \"x\"\n"),
        )
        .unwrap();
        let notice = s.load_connections().notice.unwrap();
        assert!(notice.contains("missing field `host`"), "{notice}");
    }

    #[test]
    fn only_a_file_with_a_duckdb_profile_needs_the_newer_release() {
        let (_d, s) = store();
        let sqlite = ConnectionProfile::sqlite("f", SqliteSettings::new("/data/app.db"));
        let duck = ConnectionProfile::duckdb("d", DuckDbSettings::new("/data/a.duckdb"));
        let head = |s: &Store| written(s).lines().take(2).collect::<Vec<_>>().join("\n");
        s.save_connections(std::slice::from_ref(&sqlite), &[])
            .unwrap();
        assert_eq!(head(&s), "version = 2\nneeds = \"0.10.0\"");

        let both = [sqlite.clone(), duck];
        s.save_connections(&both, &[]).unwrap();
        assert_eq!(head(&s), "version = 3\nneeds = \"0.11.0\"");
        assert_eq!(s.load_connections().profiles, both);

        // A DDL folder written for DuckDB names the engine too.
        let folder = ConnectionProfile::ddl_folder(
            "x",
            EngineKind::DuckDb,
            DdlSettings {
                path: "/ddl".into(),
                schema: None,
                read_first: vec![],
            },
        );
        s.save_connections(&[folder], &[]).unwrap();
        assert_eq!(head(&s), "version = 3\nneeds = \"0.11.0\"");

        // Without it, an older SaveSlot reads the file again.
        s.save_connections(&[sqlite], &[]).unwrap();
        assert_eq!(head(&s), "version = 2\nneeds = \"0.10.0\"");
    }

    #[test]
    fn a_file_of_a_later_format_is_left_alone() {
        let (_d, s) = store();
        fs::create_dir_all(&s.config_dir).unwrap();
        let text = "version = 4\nneeds = \"0.12.0\"\n";
        fs::write(s.connections_path(), text).unwrap();
        assert!(s.load_connections().notice.unwrap().contains("0.12.0"));
        assert!(s.save_connections(&[], &[]).is_err());
        assert_eq!(written(&s), text);
    }

    #[test]
    fn looking_at_the_list_leaves_a_corrupt_file_where_it_is() {
        let (_d, s) = store();
        assert_eq!(s.read_connections(), Some(vec![]));
        fs::create_dir_all(&s.config_dir).unwrap();
        fs::write(s.connections_path(), "version = [oops").unwrap();
        assert_eq!(s.read_connections(), None);
        assert_eq!(
            fs::read_to_string(s.connections_path()).unwrap(),
            "version = [oops"
        );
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
}
