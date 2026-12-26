//! A workspace folder on disk (ADR-085): reading `.saveslot/`, the one way of writing into it,
//! and what the user chose for a workspace (kept in the config folder, never in the workspace).

use std::collections::BTreeMap;
use std::fs;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

use saveslot_core::workspace::{
    RelPath, WORKSPACE_FORMAT, WorkspaceDoc, check_secrets, resolve_mapping,
};
use saveslot_core::{AuthSource, EnvTag, VirtualSchema};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::fsutil::atomic_write;
use crate::newer::Format;
use crate::profile_file::ProfileFile;
use crate::{Store, StoreError};

/// The folder inside a workspace that SaveSlot writes to.
pub const WORKSPACE_DIR: &str = ".saveslot";
const WORKSPACE_FILE: &str = "workspace.toml";
pub(crate) const USER_FORMAT: Format = Format {
    file: "workspaces.toml",
    version: 1,
    needs: "0.9.0",
};
const MAX_WORKSPACE_FILE: u64 = 1024 * 1024;

const VIRTUAL_FILE: &str = "virtual.toml";
const VIRTUAL_VERSION: u32 = 1;
/// The most files read from one folder of settings in a workspace someone else may have made.
const MAX_LAYER_FILES: usize = 200;

#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
    #[error("This is not a folder.")]
    NotAFolder,
    #[error("{file} was not written: {key} looks like {what}. Passwords belong in the keychain.")]
    Secret {
        file: String,
        key: String,
        what: &'static str,
    },
    #[error("{file} was written by a newer SaveSlot and is left as it is.")]
    Newer { file: String },
    #[error("{file} cannot be read, so it is left as it is. Fix it, then open the folder again.")]
    Unreadable { file: String },
    #[error("{file} changed on disk since it was read. Reload the workspace and try again.")]
    Changed { file: String },
    #[error("{} leads outside the workspace folder.", .0.display())]
    Outside(PathBuf),
    #[error("could not write {}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// An open workspace folder and its `workspace.toml`.
#[derive(Debug, Clone)]
pub struct OpenWorkspace {
    /// Canonical.
    pub root: PathBuf,
    pub doc: WorkspaceDoc,
    /// Why `workspace.toml` could not be used; its defaults apply and it is not written.
    pub problem: Option<String>,
    /// The text of `workspace.toml` as last read or written.
    on_disk: Option<String>,
}

/// Opens a folder. Nothing is written until the user changes something.
pub fn open_workspace(root: &Path) -> Result<OpenWorkspace, WorkspaceError> {
    let root = fs::canonicalize(root).map_err(|_| WorkspaceError::NotAFolder)?;
    if !root.is_dir() {
        return Err(WorkspaceError::NotAFolder);
    }
    // Until the file exists the id comes from the path, so choices made now are found again.
    let new = || {
        let path = root.to_string_lossy();
        WorkspaceDoc::new(Uuid::new_v5(&Uuid::NAMESPACE_URL, path.as_bytes()))
    };
    let read = match target(&root, WORKSPACE_FILE) {
        Ok(path) => match read_small(&path) {
            Ok(text) => Some(Ok(text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => Some(Err(e.to_string())),
        },
        Err(_) => Some(Err("it leads outside the folder".to_string())),
    };
    let (doc, on_disk, problem) = match read {
        None => (new(), None, None),
        Some(Ok(text)) => match WorkspaceDoc::parse(&text) {
            Ok(doc) => (doc, Some(text), None),
            Err(e) => (new(), None, Some(format!("{WORKSPACE_FILE}, {e}"))),
        },
        Some(Err(e)) => (new(), None, Some(format!("{WORKSPACE_FILE}: {e}"))),
    };
    Ok(OpenWorkspace {
        root,
        doc,
        problem,
        on_disk,
    })
}

impl OpenWorkspace {
    /// The folder's name, for titles and lists.
    pub fn name(&self) -> String {
        self.root.file_name().map_or_else(
            || self.root.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        )
    }

    /// The text of a file under `.saveslot/`, if it is there and not too large.
    pub fn read(&self, name: &str) -> Option<String> {
        read_workspace_file(&self.root, name)
    }

    /// As [`Self::read`], but tells a file that is not there from one that cannot be read.
    pub(crate) fn read_or_missing(&self, name: &str) -> Result<Option<String>, WorkspaceError> {
        match read_small(&self.target(name)?) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(WorkspaceError::Unreadable {
                file: name.to_string(),
            }),
        }
    }

    /// The virtual keys and columns of one data source (by its id in the file), and a notice
    /// when `virtual.toml` could not be used.
    pub fn load_virtual(&self, source: Uuid) -> (VirtualSchema, Option<String>) {
        let Some(text) = self.read(VIRTUAL_FILE) else {
            return (VirtualSchema::default(), None);
        };
        match toml::from_str::<ProfileFile<VirtualSchema>>(&text) {
            Ok(mut file) if file.version <= VIRTUAL_VERSION => (
                file.profiles
                    .remove(&source.to_string())
                    .unwrap_or_default(),
                None,
            ),
            _ => (
                VirtualSchema::default(),
                Some(format!("Could not read {WORKSPACE_DIR}/{VIRTUAL_FILE}.")),
            ),
        }
    }

    pub fn save_virtual(&self, source: Uuid, schema: &VirtualSchema) -> Result<(), WorkspaceError> {
        let unreadable = || WorkspaceError::Unreadable {
            file: VIRTUAL_FILE.to_string(),
        };
        let mut file = match self.read(VIRTUAL_FILE) {
            None => ProfileFile {
                version: VIRTUAL_VERSION,
                needs: "",
                profiles: BTreeMap::new(),
            },
            Some(text) => toml::from_str::<ProfileFile<VirtualSchema>>(&text)
                .ok()
                .filter(|f| f.version <= VIRTUAL_VERSION)
                .ok_or_else(unreadable)?,
        };
        if schema.is_empty() {
            file.profiles.remove(&source.to_string());
        } else {
            file.profiles.insert(source.to_string(), schema.clone());
        }
        let text = toml::to_string_pretty(&file).map_err(|_| unreadable())?;
        self.write(VIRTUAL_FILE, &text)
    }

    fn target(&self, name: &str) -> Result<PathBuf, WorkspaceError> {
        target(&self.root, name)
    }

    /// Writes a file under `.saveslot/`: the only way SaveSlot does. Refuses secrets, files of
    /// a newer SaveSlot and files it cannot read, leaving what was there.
    pub fn write(&self, name: &str, text: &str) -> Result<(), WorkspaceError> {
        let path = self.target(name)?;
        let file = name.to_string();
        if let Err(found) = check_secrets(name, text) {
            return Err(WorkspaceError::Secret {
                file,
                key: found.key,
                what: found.what,
            });
        }
        if name.ends_with(".toml")
            && let Ok(old) = fs::read_to_string(&path)
        {
            // Only `workspace.toml` has moved past format 1.
            let newest = if name == WORKSPACE_FILE {
                WORKSPACE_FORMAT
            } else {
                1
            };
            match toml::from_str::<toml::Table>(&old) {
                Err(_) => return Err(WorkspaceError::Unreadable { file }),
                Ok(t) if t.get("format").and_then(toml::Value::as_integer) > Some(newest) => {
                    return Err(WorkspaceError::Newer { file });
                }
                Ok(_) => {}
            }
        }
        let ignore = self.target(".gitignore")?;
        if !ignore.exists() {
            atomic_write(&ignore, b"local/\n", false).map_err(|source| WorkspaceError::Io {
                path: ignore.clone(),
                source,
            })?;
        }
        atomic_write(&path, text.as_bytes(), false)
            .map_err(|source| WorkspaceError::Io { path, source })
    }

    /// Writes `workspace.toml`, unless somebody else changed it in the meantime.
    pub fn save(&mut self) -> Result<(), WorkspaceError> {
        let file = || WORKSPACE_FILE.to_string();
        if self.problem.is_some() {
            return Err(WorkspaceError::Unreadable { file: file() });
        }
        if self.doc.is_newer() {
            return Err(WorkspaceError::Newer { file: file() });
        }
        let now = fs::read_to_string(self.target(WORKSPACE_FILE)?).ok();
        if now != self.on_disk {
            return Err(WorkspaceError::Changed { file: file() });
        }
        let text = self.doc.to_text();
        // The first directory may not exist yet: `write` creates it.
        self.write(WORKSPACE_FILE, &text)?;
        self.on_disk = Some(text);
        Ok(())
    }
}

/// Where `name` under `.saveslot/` is, refusing anything that would leave the folder: a
/// workspace from someone else may carry symbolic links.
fn target(root: &Path, name: &str) -> Result<PathBuf, WorkspaceError> {
    let relative = Path::new(name);
    let path = root.join(WORKSPACE_DIR).join(relative);
    let outside = || WorkspaceError::Outside(path.clone());
    if !relative
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(outside());
    }
    let mut tmp = path.clone().into_os_string();
    tmp.push(".tmp");
    let linked = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_symlink());
    if linked(&path) || linked(Path::new(&tmp)) {
        return Err(outside());
    }
    // The nearest folder that exists must really be inside the workspace.
    let existing = path.ancestors().skip(1).find(|a| a.exists() || linked(a));
    match existing.map(fs::canonicalize) {
        Some(Ok(real)) if real.starts_with(root) => Ok(path),
        _ => Err(outside()),
    }
}

/// A file of `.saveslot/` that stays on this computer, with the `.gitignore` that says so.
pub(crate) fn workspace_local_file(root: &Path, name: &str) -> Option<PathBuf> {
    let ignore = target(root, ".gitignore").ok()?;
    if !ignore.exists() && atomic_write(&ignore, b"local/\n", false).is_err() {
        return None;
    }
    target(root, name).ok()
}

/// The folder whose committed `workspace.toml` binds `file` to a data source, or cannot be read to
/// say whether it does. For a file whose workspace is not the open one: the nearest one counts.
pub fn claiming_workspace(file: &Path) -> Option<PathBuf> {
    let root = file
        .ancestors()
        .skip(1)
        .find(|a| fs::symlink_metadata(a.join(WORKSPACE_DIR).join(WORKSPACE_FILE)).is_ok())?;
    let claims = open_workspace(root).map_or(true, |ws| {
        ws.problem.is_some()
            || file
                .strip_prefix(&ws.root)
                .ok()
                .and_then(Path::to_str)
                .and_then(RelPath::new)
                .is_none_or(|rel| resolve_mapping(&ws.doc.mappings(), &rel).source.is_some())
    });
    claims.then(|| root.to_path_buf())
}

/// Where the file index of `root` is cached. `None` for a folder without `.saveslot/`: opening a
/// folder writes nothing into it.
pub fn index_cache(root: &Path) -> Option<PathBuf> {
    let dir = fs::symlink_metadata(root.join(WORKSPACE_DIR)).ok()?;
    if !dir.is_dir() {
        return None;
    }
    workspace_local_file(root, "local/index.json")
}

/// The text of a file under `root/.saveslot/`, if it is there and not too large.
pub fn read_workspace_file(root: &Path, name: &str) -> Option<String> {
    read_small(&target(root, name).ok()?).ok()
}

/// A small text file that is really a file: a folder from somebody else may hold a link to a
/// device, or a pipe, which would never end.
pub(crate) fn read_small(path: &Path) -> std::io::Result<String> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(std::io::Error::other("it is not a plain file"));
    }
    let mut text = String::new();
    fs::File::open(path)?
        .take(MAX_WORKSPACE_FILE + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > MAX_WORKSPACE_FILE {
        return Err(std::io::Error::other("it is larger than 1 MiB"));
    }
    Ok(text)
}

/// The `*.ext` files of a folder under `root/.saveslot/` as `(name without extension, text)`, in
/// name order. What leads outside the workspace, or is too large, is left out.
pub fn read_workspace_folder(root: &Path, folder: &str, ext: &str) -> Vec<(String, String)> {
    let Ok(entries) = fs::read_dir(root.join(WORKSPACE_DIR).join(folder)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| Path::new(n).extension().is_some_and(|x| x == ext))
        .collect();
    names.sort();
    names.truncate(MAX_LAYER_FILES);
    names
        .into_iter()
        .filter_map(|n| {
            let text = read_workspace_file(root, &format!("{folder}/{n}"))?;
            let stem = Path::new(&n).file_stem()?.to_str()?.to_string();
            Some((stem, text))
        })
        .collect()
}

/// What one user chose for one workspace.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceUser {
    /// Folders outside the workspace listed beside it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attached: Vec<PathBuf>,
    /// The user's own password source for a workspace data source, by
    /// [`saveslot_core::workspace::secret_key`], so it never follows a changed target.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub password_sources: BTreeMap<Uuid, AuthSource>,
    /// The user's own environment tag for a workspace data source; it wins over the file's.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub colors: BTreeMap<Uuid, EnvTag>,
}

impl Store {
    pub fn load_workspace_user(&self, id: Uuid) -> WorkspaceUser {
        match self.read_profile_file::<WorkspaceUser>(&USER_FORMAT) {
            Ok((mut file, _)) => file.profiles.remove(&id.to_string()).unwrap_or_default(),
            Err(e) => {
                tracing::warn!(error = %e, "could not read workspaces.toml");
                WorkspaceUser::default()
            }
        }
    }

    pub fn save_workspace_user(&self, id: Uuid, user: &WorkspaceUser) -> Result<(), StoreError> {
        let (mut file, _) = self.read_profile_file::<WorkspaceUser>(&USER_FORMAT)?;
        file.profiles.insert(id.to_string(), user.clone());
        self.write_profile_file(&USER_FORMAT, file)
    }
}

#[cfg(test)]
#[path = "workspace_tests.rs"]
mod tests;
