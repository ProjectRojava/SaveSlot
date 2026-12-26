//! The Files window (ADR-085): the workspace folder, the folders the user attached to it and their
//! scratches, as they are on disk. Folders are listed when opened, off the UI thread. Deleting
//! only ever moves to the trash.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, UniformListScrollHandle,
    Window, div, px, uniform_list,
};
use saveslot_store::{FileError, GitState, list_dir};

use crate::i18n::t;
use crate::state::AppState;
use crate::ui;
use crate::workspace_state;

const ROW_HEIGHT: f32 = 26.;
const INDENT: f32 = 14.;
/// Folders deeper than this are not listed (a link may point back up).
const MAX_DEPTH: usize = 32;

/// What the Files window asks the main window to do.
pub enum FilesEvent {
    Open(PathBuf),
    Moved {
        from: PathBuf,
        to: PathBuf,
    },
    Removed(PathBuf),
    /// The user chose *Move to trash*; the main window says what would be lost and confirms.
    Delete(PathBuf),
    /// Show the local history of a file or folder.
    History(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootKind {
    Workspace,
    Attached,
    Scratches,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRow {
    pub name: String,
    pub path: PathBuf,
    pub depth: usize,
    pub dir: bool,
    pub open: bool,
    /// The top rows only.
    pub root: Option<RootKind>,
}

/// A row being dragged, and the picture that follows the pointer.
#[derive(Clone)]
struct DraggedFile {
    path: PathBuf,
    name: SharedString,
}

impl Render for DraggedFile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(ui::space::MD)
            .py(ui::space::XS)
            .rounded(ui::RADIUS)
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().primary)
            .text_color(cx.theme().foreground)
            .child(self.name.clone())
    }
}

type Trash = fn(&Path) -> Result<(), FileError>;
type MenuRun = Box<dyn Fn(&mut FilesPanel, &mut Window, &mut Context<FilesPanel>)>;

pub struct FilesPanel {
    rows: Vec<FileRow>,
    /// Folders the user opened, and roots the user closed.
    toggled: HashSet<PathBuf>,
    selected: Option<PathBuf>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    trash: Trash,
    listing: Option<Task<()>>,
}

impl EventEmitter<FilesEvent> for FilesPanel {}

impl Focusable for FilesPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The rows of the open folders under `roots`. Reads the disk.
fn build_rows(roots: Vec<(RootKind, String, PathBuf)>, toggled: &HashSet<PathBuf>) -> Vec<FileRow> {
    fn walk(dir: &Path, depth: usize, toggled: &HashSet<PathBuf>, out: &mut Vec<FileRow>) {
        for entry in list_dir(dir).unwrap_or_default() {
            let open = entry.dir && toggled.contains(&entry.path);
            out.push(FileRow {
                name: entry.name,
                path: entry.path.clone(),
                depth,
                dir: entry.dir,
                open,
                root: None,
            });
            if open && depth < MAX_DEPTH {
                walk(&entry.path, depth + 1, toggled, out);
            }
        }
    }
    let mut out = Vec::new();
    for (kind, name, path) in roots {
        let open = !toggled.contains(&path);
        out.push(FileRow {
            name,
            path: path.clone(),
            depth: 0,
            dir: true,
            open,
            root: Some(kind),
        });
        if open {
            walk(&path, 1, toggled, &mut out);
        }
    }
    out
}

/// The letter beside a changed file.
pub(crate) fn git_letter(state: GitState) -> Option<&'static str> {
    match state {
        GitState::Added => Some("A"),
        GitState::Modified => Some("M"),
        GitState::Deleted => Some("D"),
        GitState::Untracked => Some("U"),
        GitState::Ignored => None,
    }
}

/// A name for one new entry, not a path.
fn plain_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(t!("files-name-empty"));
    }
    if name.starts_with('.') || name.contains(['/', '\\', '\0']) {
        return Err(t!("files-name-invalid"));
    }
    Ok(name)
}

fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

impl FilesPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            rows: Vec::new(),
            toggled: HashSet::new(),
            selected: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            trash: saveslot_store::move_to_trash,
            listing: None,
        };
        if let Some(workspace) = workspace_state::current(cx) {
            // Colours follow the Git status.
            cx.observe(&workspace, |_, _, cx| cx.notify()).detach();
        }
        this.reload(cx);
        this
    }

    /// What Git says about a row.
    pub fn git_mark(&self, path: &Path, cx: &App) -> Option<GitState> {
        workspace_state::current(cx)?.read(cx).git_state(path)
    }

    #[cfg(test)]
    pub fn use_fake_trash_for_test(&mut self, trash: Trash) {
        self.trash = trash;
    }

    #[cfg(test)]
    pub fn rows(&self) -> &[FileRow] {
        &self.rows
    }

    fn roots(&self, cx: &App) -> Vec<(RootKind, String, PathBuf)> {
        let mut roots = Vec::new();
        if let Some(workspace) = workspace_state::current(cx) {
            let w = workspace.read(cx);
            roots.push((RootKind::Workspace, w.open.name(), w.open.root.clone()));
            for path in &w.user.attached {
                roots.push((RootKind::Attached, folder_name(path), path.clone()));
            }
        }
        let scratches = saveslot_store::scratch_dir(&cx.global::<AppState>().store.config_dir);
        roots.push((RootKind::Scratches, t!("files-scratches"), scratches));
        roots
    }

    /// Read the open folders again.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let roots = self.roots(cx);
        let toggled = self.toggled.clone();
        self.listing = Some(cx.spawn(async move |this, cx| {
            let rows = cx
                .background_spawn(async move { build_rows(roots, &toggled) })
                .await;
            this.update(cx, |this, cx| {
                this.rows = rows;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Open or close a folder.
    pub fn toggle(&mut self, path: &Path, cx: &mut Context<Self>) {
        if !self.toggled.remove(path) {
            self.toggled.insert(path.to_path_buf());
        }
        self.reload(cx);
    }

    fn ensure_open(&mut self, path: &Path, is_root: bool) {
        if is_root {
            self.toggled.remove(path);
        } else {
            self.toggled.insert(path.to_path_buf());
        }
    }

    fn root_paths(&self, cx: &App) -> Vec<PathBuf> {
        self.roots(cx).into_iter().map(|(_, _, p)| p).collect()
    }

    /// Changes stay inside the listed folders, and those folders themselves are left alone.
    fn check_entry(&self, path: &Path, cx: &App) -> Result<(), String> {
        let roots = self.root_paths(cx);
        if roots.iter().any(|r| r == path) || !roots.iter().any(|r| path.starts_with(r)) {
            return Err(t!("files-not-changeable"));
        }
        // The entry may be a link; the folder it is in must not be one that leads out.
        path.parent()
            .map_or(Ok(()), |folder| self.check_inside(folder, cx))
    }

    /// A linked folder in somebody else's workspace must not reach the rest of the disk.
    fn check_inside(&self, folder: &Path, cx: &App) -> Result<(), String> {
        let root = workspace_state::current(cx).map(|w| w.read(cx).open.root.clone());
        if root.is_some_and(|root| crate::query_tab::leads_out(folder, &root)) {
            return Err(t!("file-leads-out"));
        }
        Ok(())
    }

    fn check_folder(&self, path: &Path, cx: &App) -> Result<(), String> {
        if !self.root_paths(cx).iter().any(|r| path.starts_with(r)) {
            return Err(t!("files-not-changeable"));
        }
        self.check_inside(path, cx)
    }

    /// Create a file or folder `name` in `folder`; a new file is opened.
    pub fn create(
        &mut self,
        folder: &Path,
        name: &str,
        dir: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.check_folder(folder, cx)?;
        let path = folder.join(plain_name(name)?);
        if dir {
            saveslot_store::create_dir(&path)
        } else {
            saveslot_store::create_file(&path)
        }
        .map_err(|e| e.to_string())?;
        let is_root = self.root_paths(cx).iter().any(|r| r == folder);
        self.ensure_open(folder, is_root);
        self.selected = Some(path.clone());
        if !dir {
            cx.emit(FilesEvent::Open(path));
        }
        self.reload(cx);
        Ok(())
    }

    fn relocate(&mut self, from: &Path, to: PathBuf, cx: &mut Context<Self>) -> Result<(), String> {
        saveslot_store::rename(from, &to).map_err(|e| e.to_string())?;
        self.selected = Some(to.clone());
        cx.emit(FilesEvent::Moved {
            from: from.to_path_buf(),
            to,
        });
        self.reload(cx);
        Ok(())
    }

    pub fn rename_entry(
        &mut self,
        path: &Path,
        name: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.check_entry(path, cx)?;
        let name = plain_name(name)?;
        let to = path
            .parent()
            .ok_or_else(|| t!("files-not-changeable"))?
            .join(name);
        self.relocate(path, to, cx)
    }

    pub fn move_into(
        &mut self,
        path: &Path,
        folder: &Path,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.check_entry(path, cx)?;
        self.check_folder(folder, cx)?;
        if folder.starts_with(path) {
            return Err(t!("files-into-itself"));
        }
        let Some(name) = path.file_name() else {
            return Err(t!("files-not-changeable"));
        };
        if path.parent() == Some(folder) {
            return Ok(());
        }
        self.relocate(path, folder.join(name), cx)
    }

    pub fn ask_to_delete(&mut self, path: &Path, cx: &mut Context<Self>) {
        cx.emit(FilesEvent::Delete(path.to_path_buf()));
    }

    /// Move to the trash, after the user confirmed.
    pub fn delete(&mut self, path: &Path, cx: &mut Context<Self>) -> Result<(), String> {
        self.check_entry(path, cx)?;
        (self.trash)(path).map_err(|e| e.to_string())?;
        cx.emit(FilesEvent::Removed(path.to_path_buf()));
        self.reload(cx);
        Ok(())
    }

    /// A new, empty scratch file, opened.
    pub fn new_scratch(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let dir = saveslot_store::scratch_dir(&cx.global::<AppState>().store.config_dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = (1..10_000)
            .map(|n| dir.join(format!("scratch-{n}.sql")))
            .find(|p| !p.exists())
            .ok_or_else(|| t!("files-too-many-scratches"))?;
        saveslot_store::create_file(&path).map_err(|e| e.to_string())?;
        self.ensure_open(&dir, true);
        self.selected = Some(path.clone());
        cx.emit(FilesEvent::Open(path));
        self.reload(cx);
        Ok(())
    }

    /// List a folder from outside the workspace beside it. Remembered for this user only.
    pub fn attach(&mut self, path: &Path, cx: &mut Context<Self>) -> Result<(), String> {
        let workspace = workspace_state::current(cx).ok_or_else(|| t!("files-attach-no-folder"))?;
        let path = std::fs::canonicalize(path).map_err(|e| e.to_string())?;
        if !path.is_dir() {
            return Err(t!("files-attach-not-folder"));
        }
        if self.root_paths(cx).contains(&path) {
            return Err(t!("files-attach-listed"));
        }
        let store = cx.global::<AppState>().store.clone();
        workspace.update(cx, |w, _| {
            let mut attached = w.user.attached.clone();
            attached.push(path);
            w.set_attached(&store, attached)
        })?;
        self.reload(cx);
        Ok(())
    }

    /// Stop listing an attached folder; nothing on disk changes.
    pub fn detach(&mut self, path: &Path, cx: &mut Context<Self>) -> Result<(), String> {
        let workspace = workspace_state::current(cx).ok_or_else(|| t!("files-attach-no-folder"))?;
        let store = cx.global::<AppState>().store.clone();
        workspace.update(cx, |w, _| {
            let attached = w
                .user
                .attached
                .iter()
                .filter(|p| *p != path)
                .cloned()
                .collect();
            w.set_attached(&store, attached)
        })?;
        self.reload(cx);
        Ok(())
    }

    // ---- the window ------------------------------------------------------------------------

    fn report(window: &mut Window, cx: &mut App, done: Result<(), String>) {
        if let Err(why) = done {
            crate::notify::notify(
                window,
                cx,
                crate::notify::Notice::new(
                    crate::notify::Severity::Warning,
                    t!("files-failed"),
                    why,
                ),
            );
        }
    }

    /// Ask for a name, then `apply` it.
    fn ask_name(
        &mut self,
        title: String,
        initial: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        apply: impl Fn(&mut Self, &str, &mut Context<Self>) -> Result<(), String> + 'static,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(initial));
        let me = cx.entity();
        let apply = Rc::new(apply);
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (me, apply, input) = (me.clone(), apply.clone(), input.clone());
            alert
                .title(title.clone())
                .description(v_flex().child(Input::new(&input)))
                .ok_text(t!("files-ok"))
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let name = input.read(cx).value().to_string();
                    let done = me.update(cx, |p, cx| apply(p, &name, cx));
                    let ok = done.is_ok();
                    Self::report(window, cx, done);
                    ok
                })
        });
    }

    fn ask_new(&mut self, folder: PathBuf, dir: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (title, initial) = if dir {
            (t!("files-new-folder"), String::new())
        } else {
            (t!("files-new-file"), ".sql".to_string())
        };
        self.ask_name(title, initial, window, cx, move |p, name, cx| {
            p.create(&folder, name, dir, cx)
        });
    }

    fn ask_rename(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let name = folder_name(&path);
        self.ask_name(t!("files-rename"), name, window, cx, move |p, name, cx| {
            p.rename_entry(&path, name, cx)
        });
    }

    fn pick_attach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t!("files-attach").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut paths))) = picked.await
                && let Some(path) = paths.pop()
            {
                this.update_in(cx, |p, window, cx| {
                    let done = p.attach(&path, cx);
                    Self::report(window, cx, done);
                })
                .ok();
            }
        })
        .detach();
    }

    fn click(&mut self, row: &FileRow, clicks: usize, cx: &mut Context<Self>) {
        self.selected = Some(row.path.clone());
        if row.dir {
            self.toggle(&row.path, cx);
        } else if clicks > 1 {
            cx.emit(FilesEvent::Open(row.path.clone()));
        }
        cx.notify();
    }

    fn render_row(&self, ix: usize, me: &Entity<Self>, cx: &App) -> Option<gpui_kit::AnyElement> {
        let row = self.rows.get(ix)?.clone();
        let theme = cx.theme();
        let (muted, hover, active) = (
            theme.muted_foreground,
            theme.list_hover,
            crate::theme::tint(theme.primary, 0.2, cx),
        );
        let selected = self.selected.as_deref() == Some(row.path.as_path());
        let state = self.git_mark(&row.path, cx);
        let color = state.map(|s| match s {
            GitState::Added => theme.success,
            GitState::Modified => theme.info,
            GitState::Deleted => theme.danger,
            GitState::Untracked => theme.warning,
            GitState::Ignored => muted,
        });
        let icon = match (row.dir, row.open) {
            (true, true) => IconName::FolderOpen,
            (true, false) => IconName::Folder,
            (false, _) => IconName::FileText,
        };
        let (on_click, on_menu, menu_row) = (me.clone(), me.clone(), row.clone());
        let clicked = row.clone();
        let mut el = h_flex()
            .id(("file", ix))
            .h(px(ROW_HEIGHT))
            .w_full()
            .gap(ui::space::XS)
            .pl(px(6. + row.depth as f32 * INDENT))
            .pr(ui::space::SM)
            .rounded(ui::RADIUS)
            .cursor_pointer()
            .when(selected, |el| el.bg(active))
            .when(!selected, |el| el.hover(move |s| s.bg(hover)))
            .child(Icon::new(icon).size_3p5().text_color(muted))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .when_some(color, |el, color| el.text_color(color))
                    .child(row.name.clone()),
            )
            // A letter too: colour is never the only sign.
            .when_some(
                state.and_then(git_letter).zip(color),
                |el, (letter, color)| {
                    el.child(ui::spacer())
                        .child(div().flex_shrink_0().text_color(color).child(letter))
                },
            )
            .on_click(move |ev: &ClickEvent, _, cx| {
                let clicks = ev.click_count();
                on_click.update(cx, |p, cx| p.click(&clicked, clicks, cx));
            });
        if row.root.is_none() {
            let dragged = DraggedFile {
                path: row.path.clone(),
                name: row.name.clone().into(),
            };
            el = el.on_drag(dragged, |d, _, _, cx| cx.new(|_| d.clone()));
        }
        if row.dir {
            let (me, folder, over) = (me.clone(), row.path.clone(), theme.drop_target);
            el = el
                .drag_over::<DraggedFile>(move |s, _, _, _| s.bg(over))
                .on_drop(move |d: &DraggedFile, window, cx| {
                    let done = me.update(cx, |p, cx| p.move_into(&d.path, &folder, cx));
                    Self::report(window, cx, done);
                });
        }
        Some(
            el.context_menu(move |menu, _, cx| {
                let mappable = crate::workspace_state::current(cx)
                    .is_some_and(|w| w.read(cx).holds(&menu_row.path));
                let menu = Self::row_menu(menu, &menu_row, on_menu.clone());
                if !mappable {
                    return menu;
                }
                let path = menu_row.path.clone();
                menu.item(
                    PopupMenuItem::new(t!("mapping-menu")).on_click(move |_, window, cx| {
                        crate::mapping_dialog::open(path.clone(), window, cx);
                    }),
                )
            })
            .into_any_element(),
        )
    }

    fn row_menu(
        mut menu: gpui_kit::component::menu::PopupMenu,
        row: &FileRow,
        me: Entity<Self>,
    ) -> gpui_kit::component::menu::PopupMenu {
        let item = |label: String, run: MenuRun| {
            let me = me.clone();
            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                me.update(cx, |p, cx| run(p, window, cx));
            })
        };
        let folder = if row.dir {
            Some(row.path.clone())
        } else {
            row.path.parent().map(Path::to_path_buf)
        };
        if let Some(folder) = folder {
            let into = folder.clone();
            menu = menu
                .item(item(
                    t!("files-new-file"),
                    Box::new(move |p, w, cx| p.ask_new(into.clone(), false, w, cx)),
                ))
                .item(item(
                    t!("files-new-folder"),
                    Box::new(move |p, w, cx| p.ask_new(folder.clone(), true, w, cx)),
                ));
        }
        if row.root.is_none() {
            let (rename, delete) = (row.path.clone(), row.path.clone());
            menu = menu
                .item(item(
                    t!("files-rename"),
                    Box::new(move |p, w, cx| p.ask_rename(rename.clone(), w, cx)),
                ))
                .item(item(
                    t!("files-delete"),
                    Box::new(move |p, _, cx| p.ask_to_delete(&delete, cx)),
                ));
        }
        if row.root == Some(RootKind::Attached) {
            let attached = row.path.clone();
            menu = menu.item(item(
                t!("files-detach"),
                Box::new(move |p, w, cx| {
                    let done = p.detach(&attached, cx);
                    Self::report(w, cx, done);
                }),
            ));
        }
        let history = row.path.clone();
        menu = menu.item(item(
            t!("history-show"),
            Box::new(move |_, _, cx| cx.emit(FilesEvent::History(history.clone()))),
        ));
        let shown = row.path.clone();
        menu.separator().item(item(
            t!("files-reveal"),
            Box::new(move |_, _, cx| cx.reveal_path(&shown)),
        ))
    }
}

impl Render for FilesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity();
        let count = self.rows.len();
        let list = uniform_list(
            "files-tree",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|ix| this.render_row(ix, &me, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full()
        .px(ui::space::XS)
        .py(ui::space::XS);
        let workspace = workspace_state::current(cx).is_some();
        let toolbar = ui::toolbar(cx)
            .px(ui::space::SM)
            .gap(ui::space::XS)
            .child(
                ui::icon_button("new-scratch", IconName::FilePlus, t!("files-new-scratch"))
                    .on_click(cx.listener(|p, _, window, cx| {
                        let done = p.new_scratch(cx);
                        Self::report(window, cx, done);
                    })),
            )
            .children(workspace.then(|| {
                ui::icon_button("attach-folder", IconName::FolderPlus, t!("files-attach"))
                    .on_click(cx.listener(|p, _, window, cx| p.pick_attach(window, cx)))
            }))
            .child(ui::spacer())
            .child(
                ui::icon_button("reload-files", IconName::RefreshCw, t!("files-refresh"))
                    .on_click(cx.listener(|p, _, _, cx| p.reload(cx))),
            );
        v_flex()
            .id("files-panel")
            .track_focus(&self.focus)
            .size_full()
            .bg(cx.theme().sidebar)
            .child(toolbar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .child(Scrollbar::vertical(&self.scroll)),
            )
    }
}
