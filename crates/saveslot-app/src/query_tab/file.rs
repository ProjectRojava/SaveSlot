//! A tab that is a file (ADR-085): the console bound to a path. It is written when the user saves,
//! never over what someone else wrote without a yes, and an outside change never takes the text
//! out of the editor.

use gpui_kit::prelude::FluentBuilder as _;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Sizable as _, WindowExt as _, h_flex};
use gpui_kit::{
    AppContext as _, Context, InteractiveElement as _, ParentElement as _, Styled as _, Window,
};
use saveslot_core::workspace::Mapping;
use saveslot_core::{Capabilities, ExecOptions, StatementOutcome};
use saveslot_pg::SessionHandle;
use saveslot_store::{FileError, FileStamp, SnapshotReason, TextFile};

use super::{QueryEvent, QueryTab, error_text};
use crate::history_view;
use crate::i18n::t;
use crate::notify::{Notice, Severity, notify};
use crate::state::AppState;
use crate::ui;
use crate::workspace_state;

/// How a file tab stands against the disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    Clean,
    Dirty,
    /// Someone else wrote the file since the editor's text was read from it.
    ChangedOnDisk,
    /// Deleted or moved away outside SaveSlot.
    Gone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Disk {
    Same,
    Changed,
    Gone,
}

pub struct FileBinding {
    pub path: PathBuf,
    /// What the editor's text was last read from or written to; a save expects its stamp.
    pub disk: TextFile,
    on_disk: Disk,
    /// The content somebody else last wrote, once it is in the history.
    external: Option<[u8; 32]>,
    dirty: bool,
    saving: bool,
    /// The mapping last applied, so that a database picked by hand stays until it changes.
    applied: Option<Mapping>,
    /// A workspace other than the open one that binds this file to a data source.
    claimed: Option<String>,
    /// What waits for the text to be saved.
    then: Option<AfterSave>,
}

pub type AfterSave = Box<dyn FnOnce(&mut Window, &mut gpui_kit::App)>;

/// Why a file does not run here.
enum Block {
    /// It is mapped to this data source, not the connected one.
    Elsewhere(String),
    /// Its workspace, in this folder, is not open.
    NotOpen(String),
    /// `workspace.toml` cannot be read.
    Unreadable,
}

impl FileBinding {
    pub fn state(&self) -> FileState {
        match self.on_disk {
            Disk::Gone => FileState::Gone,
            Disk::Changed => FileState::ChangedOnDisk,
            Disk::Same if self.dirty => FileState::Dirty,
            Disk::Same => FileState::Clean,
        }
    }

    /// The file's name, for the tab.
    pub fn name(&self) -> String {
        name_of(&self.path)
    }
}

fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// Whether `path`, listed inside the workspace folder `root`, really leads out of it (a link in a
/// folder someone else made).
pub(crate) fn leads_out(path: &Path, root: &Path) -> bool {
    if !path.starts_with(root) {
        return false;
    }
    let real = std::fs::canonicalize(path).or_else(|_| {
        // Not there yet: where its folder really is.
        path.parent()
            .map_or_else(|| Ok(path.to_path_buf()), std::fs::canonicalize)
    });
    real.is_ok_and(|real| !real.starts_with(root))
}

impl QueryTab {
    pub fn file(&self) -> Option<&FileBinding> {
        self.file.as_ref()
    }

    /// Make this tab the file `path`, whose text it already shows (or has unsaved changes to).
    /// `changed` and `gone` describe a file that moved on since the text was read.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn bind_file(
        &mut self,
        path: PathBuf,
        disk: TextFile,
        changed: bool,
        gone: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on_disk = match (gone, changed) {
            (true, _) => Disk::Gone,
            (false, true) => Disk::Changed,
            (false, false) => Disk::Same,
        };
        self.file = Some(FileBinding {
            path,
            disk,
            on_disk,
            external: None,
            dirty: false,
            saving: false,
            applied: None,
            claimed: None,
            then: None,
        });
        self.sync_file_dirty(cx);
        self.apply_mapping(window, cx);
        // What the file held when it was opened can always be got back.
        if !changed && !gone {
            self.keep_disk(cx);
        }
        self.reload_marks(cx);
        self.load_head(cx);
        cx.notify();
    }

    /// Keep the file's content as last read, as something that came from the disk.
    fn keep_disk(&self, cx: &gpui_kit::App) {
        if let Some(file) = &self.file
            && let Ok(text) = String::from_utf8(file.disk.bytes())
            && !text.trim().is_empty()
        {
            let key = history_view::file_key(&file.path);
            history_view::keep(&key, &text, SnapshotReason::External, None, cx);
        }
    }

    /// The unsaved text and the hash of what it was typed over, while there is something to keep.
    pub(crate) fn unsaved_file(&self, cx: &gpui_kit::App) -> Option<saveslot_store::Recovery> {
        let file = self.file.as_ref()?;
        (file.state() != FileState::Clean).then(|| saveslot_store::Recovery {
            path: file.path.clone(),
            text: self.text(cx),
            base: file.disk.stamp.hash,
        })
    }

    /// Follow the editor: is its text what the file held?
    pub(crate) fn sync_file_dirty(&mut self, cx: &mut Context<Self>) {
        if self.file.is_none() {
            return;
        }
        let text = self.editor.read(cx).value();
        if let Some(file) = &mut self.file {
            let dirty = file.disk.text.as_str() != text.as_ref();
            if dirty != file.dirty {
                file.dirty = dirty;
                cx.notify();
            }
        }
    }

    fn show_disk(&mut self, disk: TextFile, window: &mut Window, cx: &mut Context<Self>) {
        let text = disk.text.clone();
        if let Some(file) = &mut self.file {
            file.disk = disk;
            file.on_disk = Disk::Same;
            file.dirty = false;
        }
        self.replace_text(text, window, cx);
    }

    /// Look at the file again: an unchanged tab follows it, a changed one says so.
    pub fn check_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = &self.file else { return };
        if file.saving {
            return;
        }
        let path = file.path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let read = {
                let path = path.clone();
                cx.background_spawn(async move { saveslot_store::read_text(&path) })
                    .await
            };
            this.update_in(cx, |this, window, cx| {
                this.apply_disk(&path, read, window, cx)
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn apply_disk(
        &mut self,
        path: &Path,
        read: Result<TextFile, FileError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.text(cx);
        let Some(file) = self.file.as_mut().filter(|f| f.path == path && !f.saving) else {
            return;
        };
        let before = file.state();
        // Somebody else's content goes into the history, once.
        if let Ok(new) = &read
            && !new.stamp.same_content(&file.disk.stamp)
            && file.external != Some(new.stamp.hash)
        {
            file.external = Some(new.stamp.hash);
            if let Ok(theirs) = String::from_utf8(new.bytes()) {
                let key = history_view::file_key(path);
                history_view::keep(&key, &theirs, SnapshotReason::External, None, cx);
            }
        }
        match read {
            Err(FileError::Missing) => file.on_disk = Disk::Gone,
            // It cannot be compared, so it is not to be overwritten unasked.
            Err(_) => file.on_disk = Disk::Changed,
            Ok(new) if new.stamp.same_content(&file.disk.stamp) => file.on_disk = Disk::Same,
            Ok(new) if new.text == text => {
                file.disk = new;
                file.on_disk = Disk::Same;
                file.dirty = false;
            }
            Ok(new) if !file.dirty => return self.show_disk(new, window, cx),
            Ok(_) => file.on_disk = Disk::Changed,
        }
        if file.state() != before {
            cx.notify();
        }
    }

    /// Drop the editor's changes for what is on disk (the banner's *Reload*, or closing).
    pub fn reload_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.file.as_ref().map(|f| f.path.clone()) else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let read = {
                let path = path.clone();
                cx.background_spawn(async move { saveslot_store::read_text(&path) })
                    .await
            };
            this.update_in(cx, |this, window, cx| match read {
                Ok(disk) => {
                    // What is typed here goes away: keep it first.
                    this.snapshot(SnapshotReason::Manual, cx);
                    this.show_disk(disk, window, cx)
                }
                Err(e) => this.file_failed(&path, &e.to_string(), window, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Forget the unsaved changes: the tab is being closed without them.
    pub(crate) fn discard_file_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(disk) = self.file.as_ref().map(|f| f.disk.clone()) {
            self.show_disk(disk, window, cx);
        }
    }

    /// `Ctrl+S`: save the file; a console that is not one yet asks where.
    pub fn save_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.file.as_ref().map(|f| f.on_disk) {
            None => self.save_file_as(window, cx),
            Some(Disk::Same) => self.write_file(false, window, cx),
            Some(Disk::Changed) => self.ask_to_overwrite(false, window, cx),
            Some(Disk::Gone) => self.ask_to_overwrite(true, window, cx),
        }
    }

    /// Save the file and run `then` once it is written. It is dropped when the save fails or the
    /// user decides against it.
    pub fn save_file_then(&mut self, then: AfterSave, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = &mut self.file else { return };
        file.then = Some(then);
        // A save on its way comes back to it.
        if !file.saving {
            self.save_file(window, cx);
        }
    }

    fn ask_to_overwrite(&mut self, gone: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.file.as_ref().map(FileBinding::name) else {
            return;
        };
        let me = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (me, given_up) = (me.clone(), me.clone());
            let (title, body, ok) = if gone {
                (
                    t!("file-recreate-title", name = name.clone()),
                    t!("file-recreate-body"),
                    t!("file-recreate"),
                )
            } else {
                (
                    t!("file-overwrite-title", name = name.clone()),
                    t!("file-overwrite-body"),
                    t!("file-overwrite"),
                )
            };
            alert
                .title(title)
                .description(body)
                .ok_text(ok)
                // Recreating a file that is gone loses nothing; overwriting one does.
                .when(!gone, |a| {
                    a.ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
                })
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    me.update(cx, |q, cx| q.write_file(true, window, cx));
                    true
                })
                .on_cancel(move |_, _, cx| {
                    given_up.update(cx, |q, _| q.file.as_mut().map(|f| f.then.take()));
                    true
                })
        });
    }

    fn file_failed(&self, path: &Path, why: &str, window: &mut Window, cx: &mut Context<Self>) {
        notify(
            window,
            cx,
            Notice::new(
                Severity::Error,
                t!("file-not-saved", name = name_of(path)),
                why.to_string(),
            ),
        );
    }

    /// Write the editor's text. Without `overwrite`, only over what the text was read from.
    pub fn write_file(&mut self, overwrite: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text(cx);
        let root = workspace_state::current(cx).map(|w| w.read(cx).open.root.clone());
        let Some(file) = self.file.as_mut().filter(|f| !f.saving) else {
            return;
        };
        file.saving = true;
        let path = file.path.clone();
        let out = TextFile {
            text,
            ..file.disk.clone()
        };
        cx.spawn_in(window, async move |this, cx| {
            let (saved, out) = {
                let path = path.clone();
                cx.background_spawn(async move {
                    if root.is_some_and(|root| leads_out(&path, &root)) {
                        return (None, out);
                    }
                    let expect = (!overwrite).then_some(&out.stamp);
                    let saved = saveslot_store::save_text(&path, &out, expect);
                    (Some(saved), out)
                })
                .await
            };
            this.update_in(cx, |this, window, cx| {
                this.saved(&path, saved, out, window, cx)
            })
            .ok();
        })
        .detach();
    }

    fn saved(
        &mut self,
        path: &Path,
        saved: Option<Result<FileStamp, FileError>>,
        out: TextFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.file.as_mut().filter(|f| f.path == path) else {
            return;
        };
        file.saving = false;
        let then = file.then.take();
        match saved {
            None => self.file_failed(path, &t!("file-leads-out"), window, cx),
            Some(Ok(stamp)) => {
                file.disk = TextFile { stamp, ..out };
                file.on_disk = Disk::Same;
                self.sync_file_dirty(cx);
                self.snapshot(SnapshotReason::Save, cx);
                cx.emit(QueryEvent::FileSaved(path.to_path_buf()));
                cx.notify();
                let clean = self.file.as_ref().map(FileBinding::state) == Some(FileState::Clean);
                match then {
                    Some(then) if clean => window.defer(cx, then),
                    // Typed while it was being written: that text belongs to it too.
                    Some(then) => self.save_file_then(then, window, cx),
                    None => {}
                }
            }
            Some(Err(FileError::Changed)) => {
                file.on_disk = Disk::Changed;
                file.then = then;
                cx.notify();
                self.ask_to_overwrite(false, window, cx);
            }
            Some(Err(FileError::Missing)) if file.on_disk != Disk::Gone => {
                file.on_disk = Disk::Gone;
                file.then = then;
                cx.notify();
                self.ask_to_overwrite(true, window, cx);
            }
            Some(Err(e)) => self.file_failed(path, &e.to_string(), window, cx),
        }
    }

    /// Write the console or file under a new name and become that file.
    pub fn save_file_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = workspace_state::current(cx).map_or_else(
            || saveslot_store::scratch_dir(&cx.global::<AppState>().store.config_dir),
            |w| w.read(cx).open.root.clone(),
        );
        let name = self
            .file
            .as_ref()
            .map_or_else(|| "query.sql".to_string(), FileBinding::name);
        let _ = std::fs::create_dir_all(&dir);
        let picked = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else {
                return;
            };
            let Ok(text) = this.update(cx, |q, cx| q.text(cx)) else {
                return;
            };
            let written = {
                let path = path.clone();
                cx.background_spawn(async move {
                    let file = TextFile {
                        text,
                        // No content to compare with: the file dialog asked about replacing.
                        stamp: FileStamp {
                            len: 0,
                            modified: None,
                            hash: [0; 32],
                        },
                        crlf: false,
                        bom: false,
                    };
                    let stamp = saveslot_store::save_text(&path, &file, None)?;
                    let path = std::fs::canonicalize(&path).unwrap_or(path);
                    Ok::<_, FileError>((path, TextFile { stamp, ..file }))
                })
                .await
            };
            this.update_in(cx, |q, window, cx| match written {
                Ok((path, disk)) => {
                    q.bind_file(path, disk, false, false, window, cx);
                    cx.emit(QueryEvent::FileBound);
                }
                Err(e) => q.file_failed(&path, &e.to_string(), window, cx),
            })
            .ok();
        })
        .detach();
    }

    // ---- mapping ----------------------------------------------------------------------------

    pub(super) fn mapping(&self, cx: &gpui_kit::App) -> Option<Mapping> {
        let file = self.file.as_ref()?;
        Some(
            workspace_state::current(cx)?
                .read(cx)
                .mapping_for(&file.path),
        )
    }

    fn blocked(&self, cx: &gpui_kit::App) -> Option<Block> {
        let file = self.file.as_ref()?;
        if let Some(workspace) = workspace_state::current(cx) {
            let w = workspace.read(cx);
            if w.holds(&file.path) {
                if w.open.problem.is_some() {
                    return Some(Block::Unreadable);
                }
                let id = w.mapping_for(&file.path).source?;
                return match w.source_in_file(id) {
                    Some(p) if p.id == self.conns.read(cx).profile.id => None,
                    Some(p) => Some(Block::Elsewhere(p.name.clone())),
                    None => Some(Block::Elsewhere(t!("mapping-unknown-source"))),
                };
            }
        }
        file.claimed.clone().map(Block::NotOpen)
    }

    /// What the file is bound to that is not the connection it is on, by name.
    pub fn mapped_elsewhere(&self, cx: &gpui_kit::App) -> Option<String> {
        Some(match self.blocked(cx)? {
            Block::Elsewhere(name) | Block::NotOpen(name) => name,
            Block::Unreadable => t!("mapping-unknown-source"),
        })
    }

    /// What the banner says of a file that is mapped elsewhere.
    pub fn elsewhere_text(&self, cx: &gpui_kit::App) -> Option<String> {
        let name = self.mapped_elsewhere(cx)?;
        let target = self.mapping(cx).and_then(|m| m.source).and_then(|id| {
            let workspace = workspace_state::current(cx)?;
            workspace
                .read(cx)
                .source_in_file(id)
                .map(|p| p.capabilities())
        });
        // Connecting to a folder of DDL files does not let the file run.
        Some(
            if target.is_some_and(|c| !c.contains(Capabilities::RUNS_STATEMENTS)) {
                t!("file-elsewhere-banner-ddl", name = name)
            } else {
                t!("file-elsewhere-banner", name = name)
            },
        )
    }

    /// Ask the file's own folder again. Reads the disk: on changes and runs, never in `render`.
    fn check_claim(&mut self, cx: &gpui_kit::App) {
        let Some(file) = &mut self.file else { return };
        let open = workspace_state::current(cx).is_some_and(|w| w.read(cx).holds(&file.path));
        file.claimed = if open {
            None
        } else {
            saveslot_store::claiming_workspace(&file.path).map(|p| p.display().to_string())
        };
    }

    /// The schema of the run configuration, or the one the file is mapped to, where the engine has
    /// schemas.
    pub(super) fn mapped_schema(&self, cx: &gpui_kit::App) -> Option<String> {
        self.configured_schema
            .clone()
            .or_else(|| self.mapping(cx)?.schema)
            .filter(|_| self.has_schemas(cx) && self.mapped_elsewhere(cx).is_none())
    }

    /// Point the console at the mapped database and schema. Nothing is sent: the schema is set
    /// before the next statement.
    pub(crate) fn apply_mapping(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        self.check_claim(cx);
        if self.mapped_elsewhere(cx).is_some() {
            return;
        }
        let Some(mapping) = self.mapping(cx) else {
            return;
        };
        match &mut self.file {
            Some(file) if file.applied.as_ref() != Some(&mapping) => {
                file.applied = Some(mapping.clone());
            }
            _ => return,
        }
        self.configured_schema = None;
        // A DDL folder is one database, whatever a server's are called.
        if let Some(database) = mapping.database
            && database != self.database
            && self.conns.read(cx).runs_statements()
        {
            self.db_select
                .update(cx, |s, cx| s.set_selected_value(&database, window, cx));
            self.rebind(database, window, cx);
        }
        if let Some(schema) = self.mapped_schema(cx)
            && self.schema.as_ref() != Some(&schema)
        {
            self.show_schema(schema, window, cx);
            self.schema_unset = true;
        }
    }

    pub(super) fn show_schema(
        &mut self,
        schema: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.schema = Some(schema.clone());
        self.schema_select
            .update(cx, |s, cx| s.set_selected_value(&schema, window, cx));
        self.language.set_search_path(vec![schema]);
        self.schedule_analysis(cx);
    }

    /// Nothing runs on a data source without a server. Output has said so since the tab was opened.
    pub(super) fn refuse_without_server(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(why) = self.conns.read(cx).refusal() else {
            return false;
        };
        self.say_not_run(why, window, cx);
        true
    }

    /// Why nothing runs here: there is no server, or the file is for another data source. Every
    /// path that runs something or opens a session comes through here first.
    pub(super) fn refuse_elsewhere(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.refuse_without_server(window, cx) {
            return true;
        }
        self.check_claim(cx);
        let Some(block) = self.blocked(cx) else {
            return false;
        };
        let why = match block {
            Block::Elsewhere(name) => t!("file-not-run-elsewhere", name = name),
            Block::NotOpen(folder) => t!("file-not-run-closed", folder = folder),
            Block::Unreadable => t!("file-not-run-unreadable"),
        };
        self.refuse(why, window, cx);
        true
    }

    /// The mapped schema a run on this session has to set first: `None` once it is set.
    pub(super) fn schema_to_set(&self, cx: &gpui_kit::App) -> Option<(String, String)> {
        let schema = self.mapped_schema(cx)?;
        if self.session.is_some() && !self.schema_unset {
            return None;
        }
        let set = self.choose_schema_sql(&schema, cx)?;
        Some((schema, set))
    }

    pub(super) fn schema_was_set(&mut self, schema: &str) {
        // Inside a transaction a rollback would undo it: keep setting it until there is none.
        self.schema_unset = self.tx_open();
        self.search_path_changed = true;
        let schema = schema.to_string();
        self.log(
            false,
            if self.configured_schema.is_some() {
                t!("run-config-schema-set", schema = schema)
            } else {
                t!("mapping-schema-set", schema = schema)
            },
        );
    }

    /// Disconnect and connect to the data source the file is mapped to.
    pub fn switch_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;
        let Some(path) = self.file.as_ref().map(|f| f.path.clone()) else {
            return;
        };
        let target = self.mapping(cx).and_then(|m| m.source).and_then(|id| {
            let workspace = workspace_state::current(cx)?;
            workspace.read(cx).source_in_file(id).map(|p| p.id)
        });
        if let Some(profile) = target {
            cx.emit(QueryEvent::SwitchSource { profile, path });
        }
    }

    /// The toolbar's control for a workspace file.
    pub(super) fn mapping_button(&self, cx: &mut Context<Self>) -> Option<Button> {
        let path = self.file.as_ref()?.path.clone();
        let workspace = workspace_state::current(cx)?;
        let label = {
            let w = workspace.read(cx);
            if !w.holds(&path) {
                return None;
            }
            w.mapping_for(&path)
                .source
                .and_then(|id| w.source_in_file(id))
                .map_or_else(|| t!("mapping-button"), |p| p.name.clone())
        };
        Some(
            Button::new("mapping")
                .ghost()
                .small()
                .icon(IconName::Link)
                .label(label)
                .tooltip(t!("mapping-menu"))
                .on_click(move |_, window, cx| {
                    crate::mapping_dialog::open(path.clone(), window, cx);
                }),
        )
    }

    /// Set the session up (open it, set the mapped schema), then go on with `then`. For what
    /// would otherwise run on the shared session.
    pub(super) fn with_schema_set(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some((schema, set)) = self.schema_to_set(cx) else {
            return then(self, window, cx);
        };
        let conns = self.conns.clone();
        let (db, tab_id, existing) = (self.database.clone(), self.tab_id, self.session.clone());
        let rt = cx.global::<AppState>().runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let ready = async {
                let session = match existing {
                    Some(s) => s,
                    None => {
                        let (profile, pw) = conns.read_with(cx, |c, _| c.connection_params(&db));
                        let s = SessionHandle::connect_in(&rt, &profile, pw, None).await?;
                        conns.update(cx, |c, cx| c.register_data_session(tab_id, s.clone(), cx));
                        this.update(cx, |t, _| t.session = Some(s.clone())).ok();
                        s
                    }
                };
                let done = session.execute(&set, ExecOptions::default()).await?;
                match done.outcome {
                    StatementOutcome::Error(e) => Err(saveslot_core::CoreError::from(e)),
                    _ => Ok(()),
                }
            }
            .await;
            this.update_in(cx, |this, window, cx| match ready {
                Ok(()) => {
                    this.schema_was_set(&schema);
                    then(this, window, cx);
                }
                Err(e) => this.refuse(error_text(&e), window, cx),
            })
            .ok();
        })
        .detach();
    }

    /// What happened to the file on disk, above the editor.
    pub(super) fn file_banner(&self, cx: &mut Context<Self>) -> Option<gpui_kit::Div> {
        match self.blocked(cx) {
            Some(Block::NotOpen(folder)) => {
                return Some(banner(cx).child(t!("file-not-run-closed", folder = folder)));
            }
            Some(Block::Unreadable) => {
                return Some(banner(cx).child(t!("file-not-run-unreadable")));
            }
            Some(Block::Elsewhere(_)) | None => {}
        }
        if let Some((name, text)) = self.mapped_elsewhere(cx).zip(self.elsewhere_text(cx)) {
            return Some(
                banner(cx).child(text).child(ui::spacer()).child(
                    Button::new("switch-source")
                        .debug_selector(|| "switch-source".into())
                        .small()
                        .outline()
                        .label(t!("file-switch-source", name = name))
                        .on_click(cx.listener(|q, _, window, cx| q.switch_source(window, cx))),
                ),
            );
        }
        let file = self.file.as_ref()?;
        let gone = match file.state() {
            FileState::ChangedOnDisk => false,
            FileState::Gone => true,
            FileState::Clean | FileState::Dirty => return None,
        };
        let banner = banner(cx)
            .child(if gone {
                t!("file-gone-banner")
            } else {
                t!("file-changed-banner")
            })
            .child(ui::spacer());
        Some(if gone {
            banner
        } else {
            banner.child(
                Button::new("reload-file")
                    .small()
                    .outline()
                    .label(t!("file-reload"))
                    .on_click(cx.listener(|q, _, window, cx| q.reload_file(window, cx))),
            )
        })
    }

    /// The file was renamed or moved from the Files window.
    pub(crate) fn file_moved(&mut self, to: PathBuf, cx: &mut Context<Self>) {
        if let Some(file) = &mut self.file {
            file.path = to;
            cx.notify();
        }
    }

    /// The file was moved to the trash while the tab holds something worth keeping.
    pub(crate) fn file_removed(&mut self, cx: &mut Context<Self>) {
        if let Some(file) = &mut self.file {
            file.on_disk = Disk::Gone;
            cx.notify();
        }
    }
}

/// The warning strip above the editor.
fn banner(cx: &gpui_kit::App) -> gpui_kit::Div {
    let warning = cx.theme().warning;
    h_flex()
        .flex_shrink_0()
        .gap(ui::space::SM)
        .px(ui::space::MD)
        .py(ui::space::XS)
        .bg(crate::theme::tint(warning, 0.14, cx))
        .child(
            Icon::new(IconName::TriangleAlert)
                .size_3p5()
                .text_color(warning),
        )
}
