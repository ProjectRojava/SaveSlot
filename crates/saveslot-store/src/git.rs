//! Read-only Git for a workspace: what changed, and a file's text at `HEAD`.
//!
//! Nothing is written under `.git`, and a repository's own configuration never runs a program: its
//! sections are left out whoever owns the folder (ADR-085).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gix::bstr::{BString, ByteSlice as _};
use gix::status::index_worktree::Item as Work;
use gix::status::plumbing::index_as_worktree::{Change, EntryStatus};

use crate::files::MAX_TEXT_FILE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitState {
    Added,
    Modified,
    Deleted,
    Untracked,
    Ignored,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Head {
    Branch(String),
    Detached(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitStatus {
    pub head: Head,
    pub files: HashMap<PathBuf, GitState>,
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct GitUnreadable(String);

fn unreadable(e: impl std::fmt::Display) -> GitUnreadable {
    GitUnreadable(e.to_string())
}

/// The repository `folder` (canonical) is in, and its working tree.
fn open(folder: &Path) -> Result<Option<(gix::Repository, PathBuf)>, GitUnreadable> {
    let Some(top) = folder
        .ancestors()
        .find(|a| fs::symlink_metadata(a.join(".git")).is_ok())
    else {
        return Ok(None);
    };
    // Reduced trust is not enough on its own: `safe.directory` can raise it again.
    let options = gix::open::Options::default()
        .with(gix::sec::Trust::Reduced)
        .filter_config_section(|meta| meta.source.kind() != gix::config::source::Kind::Repository);
    let repo = gix::open_opts(top, options).map_err(unreadable)?;
    Ok(Some((repo, top.to_path_buf())))
}

/// A deleted file says so, then a new one; anything else changed is modified.
fn put(files: &mut HashMap<PathBuf, GitState>, path: PathBuf, state: GitState) {
    let rank = |s| match s {
        GitState::Deleted => 2,
        GitState::Added => 1,
        _ => 0,
    };
    let slot = files.entry(path).or_insert(state);
    if rank(state) > rank(*slot) {
        *slot = state;
    }
}

/// Status of the files under `folder`; `Ok(None)` when it is in no repository.
pub fn git_status(
    folder: &Path,
    cancel: &Arc<AtomicBool>,
) -> Result<Option<GitStatus>, GitUnreadable> {
    let folder = fs::canonicalize(folder).map_err(unreadable)?;
    let Some((repo, top)) = open(&folder)? else {
        return Ok(None);
    };
    let head = match repo.head_name().map_err(unreadable)? {
        Some(name) => Head::Branch(name.shorten().to_string()),
        None => Head::Detached(
            repo.head_id()
                .map_err(unreadable)?
                .shorten_or_id()
                .to_string(),
        ),
    };
    let inside = folder.strip_prefix(&top).map_err(unreadable)?;
    let patterns: Vec<BString> = if inside.as_os_str().is_empty() {
        Vec::new()
    } else {
        // `top`: without it gix reads the pattern from the folder SaveSlot was started in.
        let mut pattern = BString::from(":(top,literal)");
        pattern.extend_from_slice(gix::path::into_bstr(inside).map_err(unreadable)?.as_bytes());
        vec![pattern]
    };
    let items = repo
        .status(gix::progress::Discard)
        .map_err(unreadable)?
        .untracked_files(gix::status::UntrackedFiles::Files)
        .dirwalk_options(|o| o.emit_ignored(Some(gix::dir::walk::EmissionMode::CollapseDirectory)))
        // A submodule has a configuration of its own; it is left alone.
        .index_worktree_submodules(None)
        .should_interrupt_owned(cancel.clone())
        .into_iter(patterns)
        .map_err(unreadable)?;
    let mut files = HashMap::new();
    // Lossy for a name that is not UTF-8 on Windows only; such a file gets no colour.
    let path_of = |rela: &gix::bstr::BStr| match gix::path::from_bstr(rela) {
        Ok(rela) => top.join(rela),
        Err(_) => top.join(rela.to_str_lossy().as_ref()),
    };
    for item in items {
        if cancel.load(Ordering::Relaxed) {
            return Err(unreadable("cancelled"));
        }
        match item.map_err(unreadable)? {
            gix::status::Item::TreeIndex(change) => {
                use gix::diff::index::ChangeRef;
                match change {
                    ChangeRef::Addition { location, .. } => {
                        put(&mut files, path_of(&location), GitState::Added)
                    }
                    ChangeRef::Deletion { location, .. } => {
                        put(&mut files, path_of(&location), GitState::Deleted)
                    }
                    ChangeRef::Modification { location, .. } => {
                        put(&mut files, path_of(&location), GitState::Modified)
                    }
                    ChangeRef::Rewrite {
                        source_location,
                        location,
                        copy,
                        ..
                    } => {
                        if !copy {
                            put(&mut files, path_of(&source_location), GitState::Deleted);
                        }
                        put(&mut files, path_of(&location), GitState::Added);
                    }
                }
            }
            gix::status::Item::IndexWorktree(Work::Modification {
                rela_path, status, ..
            }) => {
                let state = match status {
                    EntryStatus::Change(Change::Removed) => GitState::Deleted,
                    EntryStatus::Change(_) | EntryStatus::Conflict { .. } => GitState::Modified,
                    EntryStatus::IntentToAdd => GitState::Added,
                    EntryStatus::NeedsUpdate(_) => continue,
                };
                put(&mut files, path_of(rela_path.as_bstr()), state);
            }
            gix::status::Item::IndexWorktree(Work::DirectoryContents { entry, .. }) => {
                let state = match entry.status {
                    gix::dir::entry::Status::Untracked => GitState::Untracked,
                    gix::dir::entry::Status::Ignored(_) => GitState::Ignored,
                    _ => continue,
                };
                put(&mut files, path_of(entry.rela_path.as_bstr()), state);
            }
            gix::status::Item::IndexWorktree(Work::Rewrite { .. }) => {}
        }
    }
    files.retain(|path, _| path.starts_with(&folder));
    Ok(Some(GitStatus { head, files }))
}

/// The text of `file` at `HEAD` with `\n` line ends, as the editor shows it. `None` when it is
/// not committed, is not text, or is in no repository.
pub fn head_text(folder: &Path, file: &Path) -> Result<Option<String>, GitUnreadable> {
    let folder = fs::canonicalize(folder).map_err(unreadable)?;
    let Some((repo, top)) = open(&folder)? else {
        return Ok(None);
    };
    let Ok(rela) = file.strip_prefix(&top) else {
        return Ok(None);
    };
    // Before the first commit there is no tree.
    let Ok(tree) = repo.head_tree() else {
        return Ok(None);
    };
    let Some(entry) = tree.lookup_entry_by_path(rela).map_err(unreadable)? else {
        return Ok(None);
    };
    if !entry.mode().is_blob() {
        return Ok(None);
    }
    let header = repo.find_header(entry.object_id()).map_err(unreadable)?;
    if header.size() > MAX_TEXT_FILE {
        return Ok(None);
    }
    let data = entry.object().map_err(unreadable)?.detach().data;
    let Ok(text) = String::from_utf8(data) else {
        return Ok(None);
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    Ok(Some(text.replace("\r\n", "\n")))
}
