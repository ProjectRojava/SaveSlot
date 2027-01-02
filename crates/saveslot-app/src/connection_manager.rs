//! Connection manager screen: profile list, the selected profile's details beside it, the form in a
//! dialog for adding and editing, test/connect with spinner + cancel.

mod details;
mod list;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, WeakEntity, Window, div, px,
};
use saveslot_core::folders::{self, Row};
use saveslot_core::foreign::{Choice, Found, chosen};
use saveslot_core::timing::ActionTag;
use saveslot_core::{ConnectionProfile, CoreError, EnvTag, FolderMeta, Secret};
use saveslot_pg::SessionHandle;
use uuid::Uuid;

use crate::actions::*;
use crate::connect::{describe_failure, success_summary};
use crate::connection_form::{ConnectionForm, FormEvent};
use crate::i18n::t;
use crate::import_connections_dialog::{self, ImportConnectionsDialog};
use crate::keymap::{CTX_CONNECTION_MANAGER, context_of};
use crate::profile_connections::test_folder;
use crate::state::AppState;
use crate::theme::{env_color, env_label};
use crate::ui;
use crate::workspace_state;

/// Width of the connection form's dialog: two columns of fields side by side.
const FORM_WIDTH: f32 = 680.;

/// Tells background work to stop when it is dropped with whatever wanted the result.
#[derive(Default)]
pub(crate) struct CancelOnDrop(pub(crate) Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Emitted when a connection is open and the main window should take over.
// One event per connect or folder picked: boxing the common variant would buy nothing.
#[allow(clippy::large_enum_variant)]
pub enum ManagerEvent {
    Opened {
        profile: ConnectionProfile,
        password: Option<Secret>,
        session: SessionHandle,
        /// The connect, so the object load that follows counts towards it (ADR-080).
        action: ActionTag,
    },
    /// A folder picked from the recent ones.
    OpenFolder(std::path::PathBuf),
}

impl EventEmitter<ManagerEvent> for ConnectionManager {}

struct Failure {
    title: SharedString,
    hint: SharedString,
    details: SharedString,
    show_details: bool,
}

pub struct ConnectionManager {
    pub profiles: Vec<ConnectionProfile>,
    /// Folders with a colour, or without profiles (others exist through their profiles).
    pub folders: Vec<FolderMeta>,
    collapsed: BTreeSet<String>,
    /// The folder row last clicked: target of New subfolder, Rename, Delete and Colour.
    selected_folder: Option<String>,
    pub selected: Option<usize>,
    /// The form, while its dialog is open.
    form: Option<Entity<ConnectionForm>>,
    form_sub: Option<Subscription>,
    /// The import, while its dialog is open.
    importing: Option<WeakEntity<ImportConnectionsDialog>>,
    /// Name of the profile being connected to (spinner + Cancel).
    pub connecting: Option<String>,
    connect_task: Option<Task<()>>,
    /// Looking up a password in `.pgpass`, an environment variable or a command.
    resolve_task: Option<Task<()>>,
    test_task: Option<Task<()>>,
    /// Stops the reading of a DDL folder's test.
    test_cancel: Option<CancelOnDrop>,
    failure: Option<Failure>,
    /// Notice from loading `connections.toml` (e.g. a corrupt file was quarantined).
    pub load_notice: Option<String>,
    /// The listed profiles that belong to the open workspace (never written to
    /// `connections.toml`).
    shared: BTreeSet<Uuid>,
    /// What the user should know about the open workspace.
    pub workspace_notice: Option<String>,
    /// Filters the list by name, address or folder.
    search: Entity<InputState>,
    _search_sub: Subscription,
    /// Keeps the row picked with the arrow keys in view.
    list_scroll: ScrollHandle,
    focus: FocusHandle,
}

impl ConnectionManager {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let loaded = cx.global::<AppState>().store.load_connections();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("connections-search")));
        let search_sub = cx.subscribe(&search, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let mut this = Self {
            profiles: loaded.profiles,
            folders: loaded.folders,
            collapsed: BTreeSet::new(),
            selected_folder: None,
            selected: None,
            form: None,
            form_sub: None,
            importing: None,
            connecting: None,
            connect_task: None,
            resolve_task: None,
            test_task: None,
            test_cancel: None,
            failure: None,
            load_notice: loaded.notice,
            shared: BTreeSet::new(),
            workspace_notice: None,
            search,
            _search_sub: search_sub,
            list_scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
        };
        this.load_workspace(cx);
        this.selected = (!this.profiles.is_empty()).then_some(0);
        this
    }

    pub fn is_shared(&self, id: Uuid) -> bool {
        self.shared.contains(&id)
    }

    /// List the open workspace's data sources after the user's own, or drop them.
    pub fn load_workspace(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected_profile().map(|p| p.id);
        let shared = std::mem::take(&mut self.shared);
        self.profiles.retain(|p| !shared.contains(&p.id));
        self.workspace_notice = None;
        if let Some(workspace) = workspace_state::current(cx) {
            let workspace = workspace.read(cx);
            self.workspace_notice = workspace.notice.clone();
            for p in workspace.sources() {
                self.shared.insert(p.id);
                self.profiles.push(p.clone());
            }
        }
        self.sort_by_last_used(cx);
        self.selected = selected
            .and_then(|id| self.profiles.iter().position(|p| p.id == id))
            .or_else(|| (!self.profiles.is_empty()).then_some(0));
        cx.notify();
    }

    /// Read the user's own connections again, after something else wrote them.
    pub fn reload_own(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected_profile().map(|p| p.id);
        let loaded = cx.global::<AppState>().store.load_connections();
        self.profiles = loaded.profiles;
        self.folders = loaded.folders;
        self.load_notice = loaded.notice;
        self.selected_folder = None;
        self.shared.clear();
        self.load_workspace(cx);
        if let Some(id) = selected {
            self.select_profile(id, cx);
        }
    }

    fn sort_by_last_used(&mut self, cx: &mut Context<Self>) {
        let st = cx.global::<AppState>();
        self.profiles
            .sort_by_key(|p| std::cmp::Reverse(st.last_used(p.id)));
    }

    fn persist(&mut self, cx: &mut Context<Self>) {
        let own: Vec<ConnectionProfile> = self.saved_in(false).into_iter().cloned().collect();
        if let Err(e) = cx
            .global::<AppState>()
            .store
            .save_connections(&own, &self.folders)
        {
            tracing::error!(error = %e, "could not save connections.toml");
            self.failure = Some(Failure {
                title: "Could not save connections".into(),
                hint: "Your changes are only kept until you quit.".into(),
                details: e.to_string().into(),
                show_details: false,
            });
        }
        self.write_shared(cx);
    }

    /// Write workspace data sources that the list changed (a move between folders) to the file.
    fn write_shared(&mut self, cx: &mut Context<Self>) {
        let Some(workspace) = workspace_state::current(cx) else {
            return;
        };
        let changed: Vec<ConnectionProfile> = {
            let workspace = workspace.read(cx);
            self.profiles
                .iter()
                .filter(|p| self.shared.contains(&p.id) && workspace.source(p.id) != Some(*p))
                .cloned()
                .collect()
        };
        if changed.is_empty() {
            return;
        }
        let store = cx.global::<AppState>().store.clone();
        for p in changed {
            if let Err(e) = workspace.update(cx, |w, _| w.save_source(&store, &p)) {
                self.failure = Some(Failure {
                    title: "Could not save the workspace".into(),
                    hint: "Your change is only kept until you close the folder.".into(),
                    details: e.into(),
                    show_details: true,
                });
            }
        }
    }

    pub fn selected_profile(&self) -> Option<&ConnectionProfile> {
        self.selected.and_then(|i| self.profiles.get(i))
    }

    /// The list's rows as shown: the search results while searching, else the folder tree.
    fn visible_rows(&self, cx: &gpui_kit::App) -> Vec<Row> {
        let query = self.search.read(cx).value();
        if query.trim().is_empty() {
            folders::rows(&self.profiles, &self.folders, &self.collapsed)
        } else {
            folders::search(&self.profiles, &query)
        }
    }

    /// Select the connection `delta` rows away among the visible ones (folders are skipped), and
    /// scroll it into view.
    pub fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let rows = self.visible_rows(cx);
        // (row position in the list, profile index)
        let visible: Vec<(usize, usize)> = rows
            .iter()
            .enumerate()
            .filter_map(|(pos, r)| match r {
                Row::Profile { index, .. } => Some((pos, *index)),
                Row::Folder { .. } => None,
            })
            .collect();
        let Some(last) = visible.len().checked_sub(1) else {
            return;
        };
        let next = match self
            .selected
            .and_then(|s| visible.iter().position(|&(_, i)| i == s))
        {
            Some(at) => at.saturating_add_signed(delta).min(last),
            None if delta < 0 => last,
            None => 0,
        };
        if let Some(&(pos, index)) = visible.get(next) {
            self.selected = Some(index);
            self.selected_folder = None;
            self.list_scroll.scroll_to_item(pos);
            cx.notify();
        }
    }

    // ---- form ------------------------------------------------------------------------------

    /// Open the form in a dialog: empty for a new connection, filled from `profile` to edit it.
    /// Open the form for a new connection (`edit` is `None`), to edit one, or for a copy of one:
    /// `copy_of` prefills a new connection from an existing one, with its saved password.
    fn open_form(
        &mut self,
        edit: Option<ConnectionProfile>,
        copy_of: Option<(ConnectionProfile, Option<Secret>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.form.is_some() {
            return;
        }
        let edit_id = edit.as_ref().map(|p| p.id);
        let persistent = cx.global::<AppState>().keychain_persistent;
        let recent = cx.global::<AppState>().settings.state.recent_files.clone();
        let title = match &edit {
            None => t!("connections-form-new-title"),
            Some(p) => t!("connections-form-edit-title", name = p.name.clone()),
        };
        let form = cx.new(|cx| match copy_of {
            Some((source, password)) => {
                ConnectionForm::new_copy(source, password, persistent, recent, window, cx)
            }
            None => ConnectionForm::new(edit, persistent, recent, window, cx),
        });
        let paths = folders::all_paths(&self.profiles, &self.folders);
        form.update(cx, |f, cx| f.set_folders(paths, cx));
        if workspace_state::current(cx).is_some() {
            let existing = edit_id.map(|id| self.shared.contains(&id));
            form.update(cx, |f, cx| f.offer_workspace(existing, cx));
        }
        self.form_sub = Some(cx.subscribe_in(&form, window, Self::on_form_event));
        self.form = Some(form.clone());
        let me = cx.entity();
        window.open_dialog(cx, move |d, _, cx| {
            let (me, save) = (me.clone(), form.clone());
            let footer = form.update(cx, |f, cx| f.footer(cx));
            d.title(title.clone())
                .width(px(FORM_WIDTH))
                // Enter on a button or switch (inputs keep Enter for themselves) saves; the form
                // reports a validation error instead of closing.
                .on_ok(move |_, _, cx| {
                    save.update(cx, |f, cx| f.save(cx));
                    false
                })
                // Esc, the close button and a click outside all ask before dropping edits.
                .on_cancel(move |_, window, cx| me.update(cx, |m, cx| m.may_close_form(window, cx)))
                .child(form.clone())
                .footer(footer)
        });
        cx.notify();
    }

    pub fn open_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_import_from(saveslot_store::ForeignRoots::system(), window, cx);
    }

    /// Import connections of the tools that keep theirs below `roots`.
    pub fn open_import_from(
        &mut self,
        roots: Option<saveslot_store::ForeignRoots>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .importing
            .as_ref()
            .is_some_and(|d| d.upgrade().is_some())
        {
            return;
        }
        let dialog = import_connections_dialog::open(cx.entity(), roots, window, cx);
        self.importing = Some(dialog.downgrade());
    }

    #[cfg(test)]
    pub fn importing_for_test(&self) -> Option<Entity<ImportConnectionsDialog>> {
        self.importing.as_ref()?.upgrade()
    }

    pub fn new_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_form(None, None, window, cx);
    }

    /// New connection with the folder already filled in.
    fn new_connection_in(&mut self, folder: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open_form(None, None, window, cx);
        if let Some(form) = &self.form {
            form.update(cx, |f, cx| f.preset_folder(folder, window, cx));
        }
    }

    pub fn edit_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.selected_profile().cloned() {
            self.open_form(Some(p), None, window, cx);
        }
    }

    #[cfg(test)]
    pub fn form(&self) -> Option<Entity<ConnectionForm>> {
        self.form.clone()
    }

    /// Whether a new or saved connection is open in the form.
    pub fn is_editing(&self) -> bool {
        self.form.is_some()
    }

    /// Drop the form's state; the caller closes its dialog (or the dialog is already closing).
    fn forget_form(&mut self, cx: &mut Context<Self>) {
        self.form = None;
        self.form_sub = None;
        self.test_task = None;
        self.test_cancel = None;
        cx.notify();
    }

    /// Whether the form's dialog may close now. Unsaved edits ask first, and the dialog then stays
    /// open unless the user chooses to discard them.
    fn may_close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(form) = &self.form else {
            return true;
        };
        if !form.read(cx).is_dirty(cx) {
            self.forget_form(cx);
            return true;
        }
        let me = cx.entity();
        let is_new = form.read(cx).is_new();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let me = me.clone();
            alert
                .title(if is_new {
                    t!("connections-discard-new-title")
                } else {
                    t!("connections-discard-title")
                })
                .description(t!("connections-discard-body"))
                .ok_text(t!("connections-discard"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(t!("connections-keep-editing"))
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    me.update(cx, |m, cx| m.forget_form(cx));
                    // This alert and the form's dialog beneath it.
                    window.close_all_dialogs(cx);
                    true
                })
        });
        false
    }

    fn on_form_event(
        &mut self,
        _: &Entity<ConnectionForm>,
        ev: &FormEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            FormEvent::Cancel => {
                if self.may_close_form(window, cx) {
                    window.close_dialog(cx);
                }
            }
            FormEvent::Save {
                profile,
                password,
                save_password,
                in_workspace,
            } => {
                // Two entries for one database only invite connecting to the wrong one.
                if let Some(other) = self.duplicate_of(profile, *in_workspace) {
                    // A folder has no host, user or file to change.
                    let key = if profile.ddl.is_some() {
                        "connections-form-duplicate-folder"
                    } else {
                        "connections-form-duplicate"
                    };
                    let msg = t!(key, name = other.name.clone(), target = other.summary());
                    if let Some(form) = &self.form {
                        form.update(cx, |f, cx| {
                            f.error = Some(msg.into());
                            cx.notify();
                        });
                    }
                    return;
                }
                if let Err(e) = self.save_profile(
                    profile.clone(),
                    password.clone(),
                    *save_password,
                    *in_workspace,
                    cx,
                ) {
                    if let Some(form) = &self.form {
                        form.update(cx, |f, cx| {
                            f.error = Some(e.into());
                            cx.notify();
                        });
                    }
                    return;
                }
                self.forget_form(cx);
                // The form's dialog is the topmost one: it is modal, and Save is in it.
                window.close_dialog(cx);
                window.focus(&self.focus, cx);
            }
            FormEvent::Test { profile, password } => {
                self.run_test(profile.clone(), password.clone(), cx)
            }
        }
    }

    /// Save `profile` on this computer, or in the open workspace's file.
    pub fn save_profile(
        &mut self,
        mut profile: ConnectionProfile,
        password: Option<Secret>,
        persist: bool,
        in_workspace: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let old = profile.id;
        // The proxy password goes to the keychain; the saved profile never holds it.
        let proxy_password = profile.proxy_password.take();
        if in_workspace {
            let workspace = workspace_state::current(cx).ok_or("No folder is open.")?;
            let store = cx.global::<AppState>().store.clone();
            profile = workspace.update(cx, |w, _| w.save_source(&store, &profile))?;
            self.shared.insert(profile.id);
        }
        let id = profile.id;
        {
            let st = cx.global::<AppState>();
            // A workspace data source pointed elsewhere leaves its passwords behind.
            if old != id {
                st.forget_secret(old);
                st.forget_proxy_secret(old);
                self.shared.remove(&old);
            }
            match proxy_password {
                Some(pw) => st.store_proxy_secret(id, &pw),
                None if profile.transport.is_default() => st.forget_proxy_secret(id),
                None => {}
            }
            match &password {
                Some(pw) => st.store_secret(id, pw, persist),
                None if !persist => {
                    // "Save password" turned off: drop the stored one.
                    st.forget_secret(id);
                }
                None => {}
            }
        }
        match self.profiles.iter().position(|p| p.id == old) {
            Some(i) => {
                self.profiles[i] = profile;
                self.selected = Some(i);
            }
            None => {
                self.profiles.insert(0, profile);
                self.selected = Some(0);
            }
        }
        if let Some(path) = self
            .selected_profile()
            .filter(|p| {
                p.engine
                    .capabilities()
                    .contains(saveslot_core::Capabilities::LOCAL_FILE)
            })
            .and_then(|p| p.file_path().map(std::path::Path::to_owned))
        {
            let st = cx.global_mut::<AppState>();
            st.settings.state.remember_file(&path);
            st.flush();
        }
        self.persist(cx);
        cx.notify();
        Ok(())
    }

    /// Saves the chosen ones of `found` in one go, and says how many. They are judged against the
    /// list as it is now, which may have changed since they were shown. The list changes only
    /// once they are saved.
    pub fn import(
        &mut self,
        found: &[Found],
        choices: &[Choice],
        in_workspace: bool,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        let workspace = match in_workspace {
            true => Some(workspace_state::current(cx).ok_or("No folder is open.")?),
            false => None,
        };
        let new = chosen(found, choices, &self.saved_in(in_workspace), in_workspace);
        let count = new.len();
        if count == 0 {
            return Ok(0);
        }
        let first = if let Some(workspace) = workspace {
            let ids = workspace.update(cx, |w, _| w.add_sources(&new))?;
            self.load_workspace(cx);
            ids.first().copied()
        } else {
            let mut own = new.clone();
            own.extend(self.saved_in(false).into_iter().cloned());
            cx.global::<AppState>()
                .store
                .save_connections(&own, &self.folders)
                .map_err(|e| e.to_string())?;
            let first = new.first().map(|p| p.id);
            self.profiles.splice(0..0, new);
            first
        };
        if let Some(id) = first {
            self.select_profile(id, cx);
        }
        cx.notify();
        Ok(count)
    }

    /// The connections kept in the workspace, or the user's own.
    pub fn saved_in(&self, in_workspace: bool) -> Vec<&ConnectionProfile> {
        self.profiles
            .iter()
            .filter(|p| self.shared.contains(&p.id) == in_workspace)
            .collect()
    }

    // ---- list actions ----------------------------------------------------------------------

    /// The saved connection, other than `profile` itself, that reaches the same target.
    /// Only the list it is saved in counts: your own connection and the workspace's may well
    /// reach the same database.
    fn duplicate_of(
        &self,
        profile: &ConnectionProfile,
        in_workspace: bool,
    ) -> Option<&ConnectionProfile> {
        self.saved_in(in_workspace)
            .into_iter()
            .find(|p| p.id != profile.id && p.same_target(profile))
    }

    /// Open New connection prefilled from the selected one. It is not saved as is: saving is
    /// refused until the copy reaches something different (another database, user, host, port or
    /// file), so the list never holds two entries for one target.
    pub fn duplicate_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(src) = self.selected_profile().cloned() else {
            return;
        };
        let secret = cx.global::<AppState>().secret_for(&src);
        self.open_form(None, Some((src, secret)), window, cx);
    }

    pub fn copy_connection_string(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.selected_profile().filter(|p| p.is_networked()) else {
            return;
        };
        let url = p.to_url_with_password_placeholder();
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(url));
        crate::notify::notify(
            window,
            cx,
            crate::notify::Notice::new(
                crate::notify::Severity::Success,
                t!("connections-copy-string-title"),
                t!("connections-copy-string-done"),
            ),
        );
    }

    pub fn delete_profile(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if self.shared.contains(&id)
            && let Some(workspace) = workspace_state::current(cx)
        {
            let store = cx.global::<AppState>().store.clone();
            if let Err(e) = workspace.update(cx, |w, _| w.remove_source(&store, id)) {
                self.failure = Some(Failure {
                    title: "Could not save the workspace".into(),
                    hint: "The data source was not deleted.".into(),
                    details: e.into(),
                    show_details: true,
                });
                cx.notify();
                return;
            }
            self.shared.remove(&id);
        }
        cx.global::<AppState>().forget_secret(id);
        self.profiles.retain(|p| p.id != id);
        self.selected = (!self.profiles.is_empty())
            .then(|| self.selected.unwrap_or(0).min(self.profiles.len() - 1));
        self.persist(cx);
        cx.notify();
    }

    pub fn confirm_delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.selected_profile().cloned() else {
            return;
        };
        let me = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let me = me.clone();
            let id = p.id;
            alert
                .title(t!("connections-delete-title", name = p.name.clone()))
                .description(t!("connections-delete-body", target = p.summary()))
                .ok_text(t!("connections-delete-button"))
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    me.update(cx, |m, cx| m.delete_profile(id, cx));
                    true
                })
        });
    }

    // ---- folders ---------------------------------------------------------------------------

    /// Create the folder `input` (a path; relative names go under `base`).
    pub fn create_folder(
        &mut self,
        base: Option<&str>,
        input: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let path = self.resolve_folder_input(base, input)?;
        if folders::all_paths(&self.profiles, &self.folders).contains(&path) {
            return Err(format!("A folder named \"{path}\" already exists."));
        }
        folders::add_folder(&mut self.folders, &path);
        self.selected_folder = Some(path);
        self.persist(cx);
        cx.notify();
        Ok(())
    }

    /// Rename or move the folder `from` to the path `input`.
    pub fn rename_folder(
        &mut self,
        from: &str,
        input: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let to = self.resolve_folder_input(None, input)?;
        folders::move_folder(&mut self.profiles, &mut self.folders, from, &to)?;
        self.collapsed = self
            .collapsed
            .iter()
            .filter_map(|c| folders::rebase(c, from, Some(&to)))
            .collect();
        self.selected_folder = Some(to);
        self.persist(cx);
        cx.notify();
        Ok(())
    }

    pub fn delete_folder(&mut self, path: &str, cx: &mut Context<Self>) {
        folders::delete_folder(&mut self.profiles, &mut self.folders, path);
        self.collapsed.remove(path);
        self.selected_folder = folders::parent(path).map(str::to_owned);
        self.persist(cx);
        cx.notify();
    }

    /// Next colour for a folder: none, dev, staging, prod, none…
    pub fn cycle_folder_color(&mut self, path: &str, cx: &mut Context<Self>) {
        let current = self
            .folders
            .iter()
            .find(|f| f.path == path)
            .and_then(|f| f.color)
            .unwrap_or(EnvTag::None);
        let next = match current {
            EnvTag::None => EnvTag::Dev,
            EnvTag::Dev => EnvTag::Staging,
            EnvTag::Staging => EnvTag::Prod,
            EnvTag::Prod | EnvTag::Custom(_) => EnvTag::None,
        };
        folders::add_folder(&mut self.folders, path);
        if let Some(f) = self.folders.iter_mut().find(|f| f.path == path) {
            f.color = (next != EnvTag::None).then_some(next);
        }
        self.persist(cx);
        cx.notify();
    }

    /// Put the selected connection in the folder `input` (empty: the root).
    pub fn move_selected_to_folder(
        &mut self,
        input: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let target = folders::normalize_path(input)?;
        let Some(p) = self.selected_profile() else {
            return Ok(());
        };
        self.move_profile(p.id, target, cx);
        Ok(())
    }

    fn toggle_folder(&mut self, path: &str, cx: &mut Context<Self>) {
        self.selected_folder = Some(path.to_owned());
        if !self.collapsed.remove(path) {
            self.collapsed.insert(path.to_owned());
        }
        cx.notify();
    }

    fn resolve_folder_input(&self, base: Option<&str>, input: &str) -> Result<String, String> {
        let typed = folders::normalize_path(input)?.ok_or("Type a folder name.")?;
        let full = match base {
            Some(b) => format!("{b}/{typed}"),
            None => typed,
        };
        folders::normalize_path(&full)?.ok_or_else(|| "Type a folder name.".into())
    }

    /// Ask for a folder path and hand it to `apply`; a refusal is shown in a notification.
    fn prompt_folder(
        &mut self,
        title: &'static str,
        initial: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        apply: impl Fn(&mut Self, &str, &mut Context<Self>) -> Result<(), String> + 'static,
    ) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Folder, e.g. Prod/EU")
                .default_value(initial)
        });
        let me = cx.entity();
        let apply = std::rc::Rc::new(apply);
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (me, apply, input) = (me.clone(), apply.clone(), input.clone());
            alert
                .title(title)
                .description(
                    v_flex()
                        .gap_2()
                        .child(Label::new("Use / for nested folders."))
                        .child(Input::new(&input)),
                )
                .ok_text("OK")
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let typed = input.read(cx).value().to_string();
                    let result = me.update(cx, |m, cx| apply(m, &typed, cx));
                    match result {
                        Ok(()) => true,
                        Err(msg) => {
                            crate::notify::notify(
                                window,
                                cx,
                                crate::notify::Notice::new(
                                    crate::notify::Severity::Warning,
                                    "Folder not changed",
                                    msg,
                                ),
                            );
                            false
                        }
                    }
                })
        });
    }

    pub fn new_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let base = self.selected_folder.clone();
        self.prompt_folder(
            "New folder",
            String::new(),
            window,
            cx,
            move |m, text, cx| m.create_folder(base.as_deref(), text, cx),
        );
    }

    pub fn rename_selected_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(from) = self.selected_folder.clone() else {
            return;
        };
        self.prompt_folder(
            "Rename or move folder",
            from.clone(),
            window,
            cx,
            move |m, text, cx| m.rename_folder(&from, text, cx),
        );
    }

    pub fn move_selected_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.selected_profile() else {
            return;
        };
        let current = p.folder.clone().unwrap_or_default();
        self.prompt_folder(
            "Move connection to folder",
            current,
            window,
            cx,
            |m, text, cx| m.move_selected_to_folder(text, cx),
        );
    }

    /// *Open folder*, or the open one's name with a way to close it.
    fn workspace_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(workspace) = workspace_state::current(cx) {
            let name = workspace.read(cx).open.name();
            return h_flex()
                .gap(ui::space::XS)
                .child(Icon::new(IconName::FolderOpen).size_3())
                .child(Label::new(name).text_size(ui::text::MD))
                .child(
                    ui::icon_button("close-workspace", IconName::X, t!("workspace-close"))
                        .with_variant(crate::ui::destructive(cx))
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(CloseWorkspace), cx)
                        }),
                )
                .into_any_element();
        }
        let recent = cx
            .global::<AppState>()
            .settings
            .state
            .recent_workspaces
            .clone();
        let me = cx.entity().downgrade();
        Button::new("open-folder")
            .small()
            .ghost()
            .icon(IconName::FolderOpen)
            .label(t!("workspace-open-folder"))
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu
                    .item(PopupMenuItem::new(t!("workspace-choose-folder")).on_click(
                        |_, window, cx| window.dispatch_action(Box::new(OpenFolder), cx),
                    ));
                if !recent.is_empty() {
                    menu = menu.separator().label(t!("workspace-recent"));
                }
                for path in &recent {
                    let (me, path) = (me.clone(), path.clone());
                    menu = menu.item(PopupMenuItem::new(path.display().to_string()).on_click(
                        move |_, _, cx| {
                            let path = path.clone();
                            me.update(cx, |_, cx| cx.emit(ManagerEvent::OpenFolder(path)))
                                .ok();
                        },
                    ));
                }
                menu
            })
            .into_any_element()
    }

    // ---- connect / test --------------------------------------------------------------------

    /// Start connecting to the selected profile, prompting for a password when none is stored.
    /// Select the data source `id`; `false` when there is none.
    pub fn select_profile(&mut self, id: uuid::Uuid, cx: &mut Context<Self>) -> bool {
        let found = self.profiles.iter().position(|p| p.id == id);
        if found.is_some() {
            self.selected = found;
            cx.notify();
        }
        found.is_some()
    }

    pub fn connect_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.connecting.is_some() {
            return;
        }
        let Some(profile) = self.selected_profile().cloned() else {
            return;
        };
        // Without a server there is no password, whatever a hand-edited file asks for.
        if !profile.is_networked() || profile.auth != saveslot_core::AuthMethod::Password {
            self.connect_with(profile, None, cx);
            return;
        }
        use saveslot_core::AuthSource as Src;
        match profile.auth_source.clone() {
            Src::AskEveryTime => self.prompt_password(profile, false, window, cx),
            Src::RememberUntilRestart => match cx.global::<AppState>().session_secret(profile.id) {
                Some(s) => self.connect_with(profile, Some(s), cx),
                None => self.prompt_password(profile, true, window, cx),
            },
            Src::Keychain => match cx.global::<AppState>().secret_for(&profile) {
                Some(s) => self.connect_with(profile, Some(s), cx),
                None => self.prompt_password(profile, true, window, cx),
            },
            Src::PgPass | Src::EnvVar { .. } | Src::Command { .. } | Src::MyCnf => {
                self.connect_with_external(profile, cx)
            }
        }
    }

    /// Look the password up (a command may take seconds, so off the UI thread), then connect.
    fn connect_with_external(&mut self, profile: ConnectionProfile, cx: &mut Context<Self>) {
        self.failure = None;
        self.connecting = Some(profile.name.clone());
        cx.notify();
        let looked_up = profile.clone();
        self.resolve_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { saveslot_store::resolve_external(&looked_up) })
                .await;
            this.update(cx, |m, cx| {
                m.resolve_task = None;
                match res {
                    Ok(secret) => {
                        m.connecting = None;
                        m.connect_with(profile, Some(secret), cx);
                    }
                    Err(e) => {
                        m.connecting = None;
                        m.failure = Some(Failure {
                            title: "Could not get the password".into(),
                            hint: format!(
                                "The password source is “{}”. Check it in the connection settings.",
                                profile.auth_source.label()
                            )
                            .into(),
                            details: e.to_string().into(),
                            show_details: true,
                        });
                        cx.notify();
                    }
                }
            })
            .ok();
        }));
    }

    /// Ask for the password. `remember` keeps it in memory until SaveSlot quits; without it nothing
    /// is kept beyond the connection itself.
    fn prompt_password(
        &mut self,
        profile: ConnectionProfile,
        remember: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Password")
        });
        let me = cx.entity();
        let name = profile.name.clone();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let me = me.clone();
            let profile = profile.clone();
            let input_for_ok = input.clone();
            alert
                .title(format!("Password for {name}"))
                .description(
                    v_flex()
                        .gap_2()
                        .child(Label::new(if remember {
                            "Remembered until you quit SaveSlot."
                        } else {
                            "Not remembered: you are asked at every connect."
                        }))
                        .child(Input::new(&input)),
                )
                .ok_text("Connect")
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    let pw = Secret::new(input_for_ok.read(cx).value().to_string());
                    // Remember for this session only; an empty password means "no password".
                    if remember {
                        cx.global::<AppState>().store_secret(profile.id, &pw, false);
                    }
                    let profile = profile.clone();
                    me.update(cx, |m, cx| m.connect_with(profile, Some(pw), cx));
                    true
                })
        });
    }

    pub fn connect_with(
        &mut self,
        mut profile: ConnectionProfile,
        password: Option<Secret>,
        cx: &mut Context<Self>,
    ) {
        // Session-level settings (time zone, statement timeout) apply to every connection opened
        // from this profile until the next connect.
        cx.global::<AppState>()
            .settings
            .user
            .apply_to_profile(&mut profile);
        cx.global::<AppState>().with_proxy_secret(&mut profile);
        // A folder's colour applies to the connection too (tint, production confirmations).
        profile.color =
            folders::effective_color(profile.color, profile.folder.as_deref(), &self.folders);
        self.failure = None;
        self.connecting = Some(profile.name.clone());
        let rt = cx.global::<AppState>().runtime.clone();
        let tag = ActionTag::new(t!("action-connect", target = profile.name.clone()));
        self.connect_task = Some(cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let res = SessionHandle::connect_in(&rt, &profile, password.clone(), Some(&tag)).await;
            crate::perf::since("connect", started);
            this.update(cx, |this, cx| {
                this.connecting = None;
                this.connect_task = None;
                match res {
                    Ok(session) => {
                        let info = session.info();
                        let server =
                            format!("{} {}", info.engine.display_name(), info.server_version);
                        let st = cx.global_mut::<AppState>();
                        st.touch_last_used(profile.id);
                        // A DDL folder reached no server.
                        if profile.ddl.is_none() {
                            st.remember_server(profile.id, server);
                        }
                        st.flush();
                        cx.emit(ManagerEvent::Opened {
                            profile,
                            password,
                            session,
                            action: tag,
                        });
                    }
                    Err(e) => this.show_failure(&e, profile.expected_flavor),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Cancel an in-progress connect: dropping the task also aborts the connect on the driver runtime.
    pub fn cancel_connect(&mut self, cx: &mut Context<Self>) {
        if self.connecting.take().is_some() {
            self.connect_task = None;
            self.resolve_task = None;
            cx.notify();
        }
    }

    fn show_failure(&mut self, e: &CoreError, flavor: Option<saveslot_core::ServerFlavor>) {
        let (title, hint, details) = describe_failure(e, flavor);
        self.failure = Some(Failure {
            title: title.into(),
            hint: hint.into(),
            details: details.into(),
            show_details: false,
        });
    }

    pub(crate) fn run_test(
        &mut self,
        mut profile: ConnectionProfile,
        password: Option<Secret>,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self.form.clone() else {
            return;
        };
        if profile.ddl.is_some() {
            return self.test_ddl_folder(profile, form, cx);
        }
        // A blank password field on an existing profile means "use the saved one".
        let password = password.or_else(|| cx.global::<AppState>().secret_for(&profile));
        cx.global::<AppState>()
            .settings
            .user
            .apply_to_profile(&mut profile);
        cx.global::<AppState>().with_proxy_secret(&mut profile);
        let rt = cx.global::<AppState>().runtime.clone();
        self.test_task = Some(cx.spawn(async move |_this, cx| {
            // Passwords that live elsewhere are looked up for the test too.
            let password = if profile.is_networked() && profile.auth_source.is_external() {
                let looked_up = profile.clone();
                match cx
                    .background_spawn(async move { saveslot_store::resolve_external(&looked_up) })
                    .await
                {
                    Ok(s) => Some(s),
                    Err(e) => {
                        form.update(cx, |f, cx| {
                            f.set_test_result(
                                Err((
                                    SharedString::from(format!("Could not get the password. {e}")),
                                    SharedString::from(e.to_string()),
                                )),
                                cx,
                            )
                        });
                        return;
                    }
                }
            } else {
                password
            };
            let started = Instant::now();
            let tag = ActionTag::new(t!("action-test-connection", target = profile.name.clone()));
            let res = SessionHandle::connect_in(&rt, &profile, password, Some(&tag)).await;
            let out = match res {
                Ok(s) => {
                    let mut msg = success_summary(s.info(), started.elapsed());
                    s.close();
                    if profile.auth_source == saveslot_core::AuthSource::MyCnf {
                        let ignored = cx
                            .background_spawn(async {
                                saveslot_store::read_my_cnf(&|k| std::env::var(k).ok())
                                    .map(|c| c.ignored)
                                    .unwrap_or_default()
                            })
                            .await;
                        if let Some(note) = crate::form_model::my_cnf_ignored_note(&ignored) {
                            msg = format!("{msg} {note}");
                        }
                    }
                    Ok(SharedString::from(msg))
                }
                Err(e) => {
                    let (title, hint, details) = describe_failure(&e, profile.expected_flavor);
                    Err((
                        SharedString::from(format!("{title}. {hint}")),
                        SharedString::from(details),
                    ))
                }
            };
            form.update(cx, |f, cx| f.set_test_result(out, cx));
        }));
    }

    /// A DDL folder is tested by reading it: nothing connects and no password is asked for.
    fn test_ddl_folder(
        &mut self,
        profile: ConnectionProfile,
        form: Entity<ConnectionForm>,
        cx: &mut Context<Self>,
    ) {
        let workspace = workspace_state::current(cx)
            .filter(|_| form.read(cx).in_workspace() == Some(true))
            .map(|w| w.read(cx).open.root.clone());
        let cancel = CancelOnDrop::default();
        let flag = cancel.0.clone();
        self.test_cancel = Some(cancel);
        self.test_task = Some(cx.spawn(async move |_this, cx| {
            let found = cx
                .background_spawn(async move { test_folder(&profile, workspace.as_deref(), &flag) })
                .await;
            let out = match found {
                Ok(found) => Ok(SharedString::from(found)),
                Err(why) => Err((SharedString::from(why), SharedString::default())),
            };
            form.update(cx, |f, cx| f.set_test_result(out, cx));
        }));
    }

    #[cfg(test)]
    pub fn test_cancel_for_test(&self) -> Option<Arc<AtomicBool>> {
        self.test_cancel.as_ref().map(|c| c.0.clone())
    }

    #[cfg(test)]
    pub fn show_failure_details_for_test(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = self.failure.as_mut() {
            f.show_details = true;
        }
        cx.notify();
    }

    // Only the unix-gated password-command UI tests read this.
    #[cfg(all(test, unix))]
    pub fn failure_details_for_test(&self) -> String {
        self.failure
            .as_ref()
            .map(|f| format!("{} {} {}", f.title, f.hint, f.details))
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub fn failure_title(&self) -> Option<String> {
        self.failure.as_ref().map(|f| f.title.to_string())
    }
}

impl Focusable for ConnectionManager {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

fn list_hint(cx: &gpui_kit::App) -> String {
    let keys = crate::keymap::shown("Connect", saveslot_core::keymap::Area::Connections, cx);
    let keys = keys.map_or_else(String::new, |k| t!("connections-list-hint-keys", keys = k));
    t!("connections-list-hint", keys = keys)
}

impl Render for ConnectionManager {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;

        let query = self.search.read(cx).value().to_string();
        let tree = self.visible_rows(cx);
        let rows: Vec<AnyElement> = self.render_rows(tree, cx);

        let empty_list = rows.is_empty();
        let list: AnyElement = if self.profiles.is_empty() && self.folders.is_empty() {
            ui::empty_state_with_art(
                crate::anim::art("welcome-splash", crate::anim::Art::Splash, 4),
                t!("connections-empty-title"),
                t!("connections-empty-body"),
                vec![
                    Button::new("empty-new")
                        .primary()
                        .icon(IconName::Plus)
                        .label(t!("connections-new"))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.new_connection(window, cx)),
                        )
                        .into_any_element(),
                    Button::new("empty-folder")
                        .icon(IconName::FolderPlus)
                        .label(t!("connections-new-folder"))
                        .on_click(cx.listener(|this, _, window, cx| this.new_folder(window, cx)))
                        .into_any_element(),
                    Button::new("empty-import")
                        .icon(IconName::Download)
                        .label(t!("connections-import"))
                        .on_click(cx.listener(|this, _, window, cx| this.open_import(window, cx)))
                        .into_any_element(),
                ],
                cx,
            )
            .into_any_element()
        } else if empty_list {
            ui::empty_state(
                t!("connections-no-match-title"),
                t!("connections-no-match-body", query = query.trim().to_owned()),
                Vec::new(),
                cx,
            )
            .into_any_element()
        } else {
            v_flex()
                .flex_1()
                .min_h_0()
                .child(
                    v_flex()
                        .flex_1()
                        .id("conn-list")
                        .track_scroll(&self.list_scroll)
                        .overflow_y_scroll()
                        .pb(ui::space::XS)
                        .children(rows)
                        .child(
                            // Below the last row: dropping here takes something out of its folder.
                            div()
                                .id("conn-root-drop")
                                .flex_1()
                                .min_h(px(48.))
                                .m(ui::space::SM)
                                .rounded(ui::RADIUS)
                                .drag_over::<list::Dragged>({
                                    let bg = cx.theme().primary.opacity(0.12);
                                    move |s, _, _, _| s.bg(bg)
                                })
                                .on_drop(cx.listener(|this, what: &list::Dragged, window, cx| {
                                    this.drop_into(what, None, window, cx)
                                })),
                        ),
                )
                .child(
                    // How to open a connection, said once under the list rather than on each row.
                    h_flex()
                        .flex_shrink_0()
                        .h(px(30.))
                        .px(ui::space::LG)
                        .gap(ui::space::SM)
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .text_size(ui::text::SM)
                        .text_color(muted)
                        .child(Icon::new(IconName::Info).size_3())
                        .child(list_hint(cx)),
                )
                .into_any_element()
        };

        let toolbar = ui::toolbar(cx)
            .h(px(48.))
            .px(ui::space::LG)
            .gap(ui::space::SM)
            .child(
                Label::new(t!("connections-title"))
                    .text_size(ui::text::LG)
                    .font_semibold(),
            )
            .children(ui::count(self.profiles.len(), cx))
            .child(
                div().w(px(260.)).ml(ui::space::MD).child(
                    Input::new(&self.search)
                        .small()
                        .prefix(Icon::new(IconName::Search).size_3().text_color(muted)),
                ),
            )
            .child(ui::spacer())
            .child(self.workspace_controls(cx))
            .child(ui::separator(cx))
            .child(
                ui::icon_button(
                    "new-folder",
                    IconName::FolderPlus,
                    t!("connections-new-folder"),
                )
                .on_click(cx.listener(|this, _, window, cx| this.new_folder(window, cx))),
            )
            .child(
                Button::new("import-connections")
                    .small()
                    .outline()
                    .label(t!("connections-import"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_import(window, cx))),
            )
            .child(
                // Connect, in the details panel, is this screen's primary action (ADR-032).
                Button::new("new")
                    .small()
                    .outline()
                    .icon(IconName::Plus)
                    .label(t!("connections-new"))
                    .tooltip_with_action(
                        t!("connections-new"),
                        &NewConnection,
                        context_of(&NewConnection),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.new_connection(window, cx))),
            );

        let mut body = v_flex().size_full().min_w_0().child(toolbar);
        if let Some(n) = &self.workspace_notice {
            body = body.child(
                banner(IconName::TriangleAlert, cx.theme().warning, cx)
                    .child(Label::new(n.clone()).text_size(ui::text::SM)),
            );
        }
        if let Some(n) = &self.load_notice {
            body = body.child(
                banner(IconName::TriangleAlert, cx.theme().danger, cx)
                    .child(Label::new(n.clone()).text_size(ui::text::SM)),
            );
        }
        if let Some(name) = &self.connecting {
            body = body.child(
                strip(cx.theme().info, cx)
                    .child(crate::anim::art(
                        "connecting-art",
                        crate::anim::Art::Connecting,
                        1,
                    ))
                    .child(Label::new(t!(
                        "connections-connecting",
                        name = name.clone()
                    )))
                    .child(ui::spacer())
                    .child(
                        Button::new("cancel-connect")
                            .small()
                            .label(t!("connections-cancel"))
                            .tooltip_with_action(
                                t!("connections-cancel"),
                                &CancelConnect,
                                context_of(&CancelConnect),
                            )
                            .with_variant(crate::ui::destructive(cx))
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_connect(cx))),
                    ),
            );
        }
        if let Some(f) = &self.failure {
            let mut b = v_flex()
                .gap(ui::space::XS)
                .child(
                    Label::new(f.title.clone())
                        .text_color(cx.theme().danger)
                        .font_semibold(),
                )
                .child(Label::new(f.hint.clone()).text_size(ui::text::SM));
            if f.show_details {
                b = b.child(
                    div()
                        .debug_selector(|| "failure-details".into())
                        .child(ui::caption(f.details.clone(), cx)),
                );
            }
            body = body.child(
                strip(cx.theme().danger, cx)
                    .items_start()
                    .child(crate::anim::art(
                        "connect-failed-art",
                        crate::anim::Art::Error,
                        1,
                    ))
                    // Without a zero minimum a long message sets the width and runs off the window.
                    .child(b.flex_1().min_w_0())
                    .child(
                        Button::new("toggle-details")
                            .small()
                            .ghost()
                            .label(if f.show_details {
                                t!("connections-hide-details")
                            } else {
                                t!("connections-details")
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(f) = this.failure.as_mut() {
                                    f.show_details = !f.show_details;
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        // Beside the list: the selected connection's details.
        let side: Option<AnyElement> = self
            .selected_profile()
            .filter(|_| !empty_list)
            .map(|p| self.render_details(p, window, cx));
        body = body.child(
            h_flex()
                .flex_1()
                .min_h_0()
                .items_start()
                .child(v_flex().flex_1().min_w_0().h_full().child(list))
                .children(side),
        );

        h_flex()
            .id("connection-manager")
            .key_context(CTX_CONNECTION_MANAGER)
            .track_focus(&self.focus)
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_action(
                cx.listener(|this, _: &NewConnection, window, cx| this.new_connection(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &EditConnection, window, cx| this.edit_selected(window, cx)),
            )
            .on_action(cx.listener(|this, _: &DuplicateConnection, window, cx| {
                this.duplicate_selected(window, cx)
            }))
            .on_action(cx.listener(|this, _: &CopyConnectionString, window, cx| {
                this.copy_connection_string(window, cx)
            }))
            .on_action(cx.listener(|this, _: &NewFolder, window, cx| this.new_folder(window, cx)))
            .on_action(
                cx.listener(|this, _: &ImportConnections, window, cx| this.open_import(window, cx)),
            )
            .on_action(cx.listener(|this, _: &RenameFolder, window, cx| {
                this.rename_selected_folder(window, cx)
            }))
            .on_action(cx.listener(|this, _: &DeleteFolder, _, cx| {
                if let Some(p) = this.selected_folder.clone() {
                    this.delete_folder(&p, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CycleFolderColor, _, cx| {
                if let Some(p) = this.selected_folder.clone() {
                    this.cycle_folder_color(&p, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &MoveToFolder, window, cx| {
                this.move_selected_connection(window, cx)
            }))
            .on_action(cx.listener(|this, _: &DeleteConnection, window, cx| {
                this.confirm_delete_selected(window, cx)
            }))
            .on_action(cx.listener(|this, _: &Connect, window, cx| {
                // Enter inside the open form is for the form, not for the profile behind it.
                if this.form.is_none() {
                    this.connect_selected(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CancelConnect, _, cx| this.cancel_connect(cx)))
            .on_action(cx.listener(|this, _: &TestConnection, _, cx| {
                if let Some(f) = this.form.clone() {
                    f.update(cx, |f, cx| f.test(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &SelectPreviousConnection, _, cx| {
                if this.form.is_none() {
                    this.move_selection(-1, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SelectNextConnection, _, cx| {
                if this.form.is_none() {
                    this.move_selection(1, cx);
                }
            }))
            .child(body)
    }
}

/// The environment tag as a coloured badge on a surface of colour `backdrop`; nothing for untagged.
fn env_badge(tag: EnvTag, backdrop: gpui_kit::Hsla, cx: &gpui_kit::App) -> Option<gpui_kit::Div> {
    env_color(tag, cx).map(|c| {
        let badge = ui::badge_on(env_label(tag), c, backdrop, cx);
        // A colour the user picked may not read as text where the theme promises that it does.
        if matches!(tag, EnvTag::Custom(_)) && crate::theme::is_high_contrast(cx) {
            badge.text_color(cx.theme().foreground)
        } else {
            badge
        }
    })
}

/// A full-width message strip above the list, tinted with `color`, without a leading mark.
fn strip(color: gpui_kit::Hsla, cx: &gpui_kit::App) -> gpui_kit::Div {
    h_flex()
        .gap(ui::space::SM)
        .px(ui::space::LG)
        .py(ui::space::SM)
        .border_b_1()
        .border_color(cx.theme().border)
        .bg(crate::theme::tint(color, 0.08, cx))
}

/// A [`strip`] that starts with an icon (failure, load notice).
fn banner(icon: IconName, color: gpui_kit::Hsla, cx: &gpui_kit::App) -> gpui_kit::Div {
    strip(color, cx).child(Icon::new(icon).text_color(color))
}

trait SelectedBg: gpui_kit::Styled + Sized {
    fn when_selected(self, selected: bool, bg: gpui_kit::Hsla) -> Self {
        if selected { self.bg(bg) } else { self }
    }
}
impl<T: gpui_kit::Styled + Sized> SelectedBg for T {}
