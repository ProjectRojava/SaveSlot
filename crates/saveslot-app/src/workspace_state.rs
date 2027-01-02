//! The open workspace (ADR-085): its data sources as the app connects to them, and the one way of
//! writing changes to them back.
//!
//! In memory a workspace data source is known by [`secret_key`], not by the id in the file. So it
//! shares nothing (password, history, drafts, cached objects) with a connection of the user's own
//! or with the same entry pointed at another server.

mod git;
mod index;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui_kit::{App, Entity};
use saveslot_core::workspace::{
    Mapping, RelPath, leaves_workspace, not_shareable, resolve_mapping, secret_key,
    shareable_source,
};
use saveslot_core::{AuthSource, ConnectionProfile, EnvTag, VirtualSchema};
use saveslot_store::{OpenWorkspace, Store, WorkspaceError, WorkspaceUser, open_workspace};
use uuid::Uuid;

use crate::query_tab::leads_out;
use crate::state::AppState;

pub(crate) use index::Index;

struct Entry {
    /// The id in the file, which mappings refer to.
    source: Uuid,
    /// The tag in the file, which the user's own hides.
    tag: EnvTag,
    profile: ConnectionProfile,
}

pub struct WorkspaceState {
    pub open: OpenWorkspace,
    pub user: WorkspaceUser,
    entries: Vec<Entry>,
    mappings: BTreeMap<RelPath, Mapping>,
    /// What the user should know about the folder.
    pub notice: Option<String>,
    indexing: Option<index::Indexing>,
    git: git::Git,
    /// Why changed files are found by looking every few seconds, until it has been said.
    pub watch_fallback: Option<String>,
}

/// The open workspace, if there is one.
pub fn current(cx: &App) -> Option<Entity<WorkspaceState>> {
    cx.global::<AppState>().workspace.clone()
}

impl WorkspaceState {
    pub fn load(path: &Path, store: &Store) -> Result<Self, WorkspaceError> {
        let open = open_workspace(path)?;
        let user = store.load_workspace_user(open.doc.id());
        let mut this = Self {
            open,
            user,
            entries: Vec::new(),
            mappings: BTreeMap::new(),
            notice: None,
            indexing: None,
            git: git::Git::default(),
            watch_fallback: None,
        };
        this.reload();
        Ok(this)
    }

    /// Read the data sources out of the document again.
    fn reload(&mut self) {
        let (sources, mut notes) = self.open.doc.sources();
        if let Some(problem) = &self.open.problem {
            notes.insert(0, problem.clone());
        }
        if self.open.doc.is_newer() {
            notes.insert(
                0,
                "This workspace was made by a newer SaveSlot and will not be changed.".into(),
            );
        }
        self.mappings = self.open.doc.mappings();
        let workspace = self.open.doc.id();
        self.entries = sources
            .into_iter()
            .filter_map(|mut p| {
                let source = p.id;
                p.id = secret_key(workspace, &p);
                if let Some(path) = p.file_path().filter(|path| path.is_relative()) {
                    let path = self.open.root.join(path);
                    p.set_file_path(path);
                }
                if let Some(ddl) = &mut p.ddl {
                    if ddl.path == Path::new(".") {
                        ddl.path = self.open.root.clone();
                    } else {
                        ddl.path = self.open.root.join(&ddl.path);
                        if leads_out(&ddl.path, &self.open.root) {
                            notes.push(format!(
                                "{}: left out, because a link leads it outside the workspace.",
                                p.name
                            ));
                            return None;
                        }
                    }
                }
                if let Some(own) = self.user.password_sources.get(&p.id) {
                    p.auth_source = own.clone();
                }
                let tag = p.color;
                if let Some(own) = self.user.colors.get(&source) {
                    p.color = *own;
                }
                Some(Entry {
                    source,
                    tag,
                    profile: p,
                })
            })
            .collect();
        self.notice = (!notes.is_empty()).then(|| notes.join("\n"));
    }

    pub fn sources(&self) -> impl Iterator<Item = &ConnectionProfile> {
        self.entries.iter().map(|e| &e.profile)
    }

    pub fn source(&self, id: Uuid) -> Option<&ConnectionProfile> {
        self.sources().find(|p| p.id == id)
    }

    /// Whether the file or the user tags this data source production.
    pub fn tagged_production(&self, id: Uuid) -> bool {
        self.entry(id)
            .is_some_and(|e| e.tag == EnvTag::Prod || e.profile.color == EnvTag::Prod)
    }

    /// The workspace folder, for one of its data sources.
    pub fn root_of(&self, id: Uuid) -> Option<&Path> {
        self.source(id).map(|_| self.open.root.as_path())
    }

    fn entry(&self, id: Uuid) -> Option<&Entry> {
        self.entries.iter().find(|e| e.profile.id == id)
    }

    /// `profile` as the workspace file has it: paths inside the folder are relative to it.
    fn for_file(&self, profile: &ConnectionProfile) -> Result<ConnectionProfile, String> {
        let refused = not_shareable(profile);
        if !refused.is_empty() {
            let what = refused
                .join(" ")
                .replace(" ignored in a workspace", " not allowed");
            return Err(format!(
                "A workspace data source is shared through its folder. {what} Save it on this \
                 computer instead."
            ));
        }
        let mut file = profile.clone();
        if let Some(Ok(inside)) = profile
            .file_path()
            .map(|path| path.strip_prefix(&self.open.root))
        {
            file.set_file_path(inside.to_path_buf());
        }
        if let Some(ddl) = &mut file.ddl {
            // Refused here: once written, the data source would be left out when read back.
            let outside = "A workspace data source can only use a folder inside the workspace.";
            ddl.path = self.inside(&ddl.path).ok_or(outside)?;
            if leaves_workspace(ddl) {
                return Err(outside.into());
            }
        }
        Ok(file)
    }

    /// Adds new data sources in one write, or none of them, and returns their ids as they are
    /// known from now on.
    pub fn add_sources(&mut self, profiles: &[ConnectionProfile]) -> Result<Vec<Uuid>, String> {
        let files: Vec<ConnectionProfile> = profiles
            .iter()
            .map(|p| self.for_file(p))
            .collect::<Result<_, _>>()?;
        let before = self.open.doc.clone();
        for file in &files {
            self.open.doc.set_source(file);
        }
        if let Err(e) = self.open.save() {
            self.open.doc = before;
            return Err(e.to_string());
        }
        self.reload();
        Ok(files
            .iter()
            .filter_map(|file| self.entries.iter().find(|e| e.source == file.id))
            .map(|e| e.profile.id)
            .collect())
    }

    /// Writes the data source known as `profile.id` (a new one when there is none) and returns it
    /// as it is known from now on: pointing it elsewhere changes its id.
    pub fn save_source(
        &mut self,
        store: &Store,
        profile: &ConnectionProfile,
    ) -> Result<ConnectionProfile, String> {
        let old = self.entry(profile.id);
        let source = old.map_or(profile.id, |e| e.source);
        let tag_before = old.map_or(EnvTag::None, |e| e.profile.color);
        let mut file = self.for_file(profile)?;
        file.id = source;
        // A password source a committed file may not name stays on this computer.
        let own = (!shareable_source(&file.auth_source))
            .then(|| std::mem::replace(&mut file.auth_source, AuthSource::Keychain));
        let before = self.open.doc.clone();
        self.open.doc.set_source(&file);
        if let Err(e) = self.open.save() {
            self.open.doc = before;
            return Err(e.to_string());
        }
        self.reload();
        let id = self
            .entries
            .iter()
            .find(|e| e.source == source)
            .map(|e| e.profile.id)
            .ok_or("The data source could not be read back from the workspace file.")?;
        match own {
            Some(own) => self.user.password_sources.insert(id, own),
            None => self.user.password_sources.remove(&id),
        };
        // Only a tag the user changed is theirs to keep against the file.
        if profile.color != tag_before {
            if profile.color == EnvTag::None {
                self.user.colors.remove(&source);
            } else {
                self.user.colors.insert(source, profile.color);
            }
        }
        self.keep_user(store);
        self.reload();
        self.source(id)
            .cloned()
            .ok_or_else(|| "The data source is missing from the workspace.".into())
    }

    pub fn remove_source(&mut self, store: &Store, id: Uuid) -> Result<(), String> {
        let Some(source) = self.entry(id).map(|e| e.source) else {
            return Ok(());
        };
        let before = self.open.doc.clone();
        self.open.doc.remove_source(source);
        if let Err(e) = self.open.save() {
            self.open.doc = before;
            return Err(e.to_string());
        }
        self.user.password_sources.remove(&id);
        self.user.colors.remove(&source);
        self.keep_user(store);
        self.reload();
        Ok(())
    }

    /// `folder` as a DDL data source names it in the file: relative, with `/` separators, and `.`
    /// for the workspace folder. `None` when the folder it really is, links followed, is not in
    /// the workspace.
    fn inside(&self, folder: &Path) -> Option<PathBuf> {
        // The workspace root is canonical, so the folder has to be for the two to compare: it may
        // be reached through a link, and Windows canonical paths are spelled `\\?\C:\…`.
        let real = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
        let rel = self.relative(&real)?;
        // For a folder that is not there, so could not be resolved above.
        if leads_out(&real, &self.open.root) {
            return None;
        }
        Some(match rel.as_str() {
            "" => ".".into(),
            path => path.into(),
        })
    }

    fn relative(&self, path: &Path) -> Option<RelPath> {
        path.strip_prefix(&self.open.root)
            .ok()
            .and_then(Path::to_str)
            .and_then(RelPath::new)
    }

    /// Whether `path` is the workspace folder or inside it, so it can be mapped.
    pub fn holds(&self, path: &Path) -> bool {
        self.relative(path).is_some()
    }

    /// The mapping in force for `path`, inherited folder by folder.
    pub fn mapping_for(&self, path: &Path) -> Mapping {
        self.relative(path)
            .map(|rel| resolve_mapping(&self.mappings, &rel))
            .unwrap_or_default()
    }

    /// What `path` says itself, without what it inherits.
    pub fn own_mapping(&self, path: &Path) -> Mapping {
        self.relative(path)
            .and_then(|rel| self.mappings.get(&rel).cloned())
            .unwrap_or_default()
    }

    /// Set or (with `None`, or nothing set) remove the entry of `path`. The caller notifies.
    pub fn set_mapping(&mut self, path: &Path, mapping: Option<Mapping>) -> Result<(), String> {
        let rel = self
            .relative(path)
            .ok_or("Only files and folders of the workspace can be mapped.")?;
        let before = self.open.doc.clone();
        self.open.doc.set_mapping(&rel, mapping);
        if let Err(e) = self.open.save() {
            self.open.doc = before;
            return Err(e.to_string());
        }
        self.reload();
        Ok(())
    }

    /// A file or folder was renamed or moved: its mappings go with it, so a file mapped to one
    /// data source does not quietly become free to run anywhere. Returns whether any did.
    pub fn move_mappings(&mut self, from: &Path, to: &Path) -> Result<bool, String> {
        let (Some(from), to) = (self.relative(from), self.relative(to)) else {
            return Ok(false);
        };
        let moved: Vec<(RelPath, String, Mapping)> = self
            .mappings
            .iter()
            .filter_map(|(path, m)| {
                let rest = match path.as_str().strip_prefix(from.as_str())? {
                    "" => "",
                    rest => rest.strip_prefix('/')?,
                };
                Some((path.clone(), rest.to_string(), m.clone()))
            })
            .collect();
        if moved.is_empty() {
            return Ok(false);
        }
        let before = self.open.doc.clone();
        for (old, rest, m) in moved {
            self.open.doc.set_mapping(&old, None);
            // Moved out of the workspace: there is nowhere to keep it.
            let new = to.as_ref().and_then(|to| {
                RelPath::new(format!("{}/{rest}", to.as_str()).trim_start_matches('/'))
            });
            if let Some(new) = new {
                self.open.doc.set_mapping(&new, Some(m));
            }
        }
        if let Err(e) = self.open.save() {
            self.open.doc = before;
            return Err(e.to_string());
        }
        self.reload();
        Ok(true)
    }

    /// The data source a mapping names by its id in the file.
    pub fn source_in_file(&self, id: Uuid) -> Option<&ConnectionProfile> {
        self.entries
            .iter()
            .find(|e| e.source == id)
            .map(|e| &e.profile)
    }

    /// The id in the file of the data source the app knows as `profile`.
    pub fn id_in_file(&self, profile: Uuid) -> Option<Uuid> {
        self.entry(profile).map(|e| e.source)
    }

    /// The data sources a mapping can name: id in the file, and name.
    pub fn choices(&self) -> Vec<(Uuid, String)> {
        self.entries
            .iter()
            .map(|e| (e.source, e.profile.name.clone()))
            .collect()
    }

    /// A settings file of the workspace, to lay over the user's.
    pub fn layer(&self, name: &str) -> Option<String> {
        self.open.read(name)
    }

    /// The virtual keys of a workspace data source. `None` when `profile` is not one.
    pub fn load_virtual(&self, profile: Uuid) -> Option<(VirtualSchema, Option<String>)> {
        let source = self.entry(profile)?.source;
        Some(self.open.load_virtual(source))
    }

    pub fn save_virtual(
        &self,
        profile: Uuid,
        schema: &VirtualSchema,
    ) -> Option<Result<(), String>> {
        let source = self.entry(profile)?.source;
        Some(
            self.open
                .save_virtual(source, schema)
                .map_err(|e| e.to_string()),
        )
    }

    /// Remember which folders outside the workspace this user lists beside it.
    pub fn set_attached(&mut self, store: &Store, attached: Vec<PathBuf>) -> Result<(), String> {
        self.user.attached = attached;
        store
            .save_workspace_user(self.open.doc.id(), &self.user)
            .map_err(|e| e.to_string())
    }

    fn keep_user(&self, store: &Store) {
        if let Err(e) = store.save_workspace_user(self.open.doc.id(), &self.user) {
            tracing::warn!(error = %e, "could not save workspaces.toml");
        }
    }
}
