//! The Files window: the workspace folder, attached folders and scratches on disk. Deleting goes
//! through a stand-in for the trash, so tests never touch the real one.

use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use saveslot_core::ConnectionProfile;
use saveslot_pg::SessionHandle;
use saveslot_store::FileError;

use crate::app_view::AppView;
use crate::files_panel::FilesPanel;
use crate::keymap_ui_tests::say_yes;
use crate::main_window::MainWindow;
use crate::query_tab::{FileState, QueryTab};
use crate::state::AppState;
use crate::ui_tests::{open, setup};

pub(crate) struct Files {
    pub window: AnyWindowHandle,
    pub view: Entity<AppView>,
    pub main: Entity<MainWindow>,
    pub panel: Entity<FilesPanel>,
    pub store: saveslot_store::Store,
}

/// The main window on a fake session, with `folder` open as the workspace if given.
pub(crate) fn files_app(cx: &mut TestAppContext, folder: Option<&Path>) -> Files {
    let store = setup(cx);
    cx.executor().allow_parking();
    let (window, view) = open(cx);
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    let fake = SessionHandle::fake(&rt);
    cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| {
            if let Some(folder) = folder {
                v.open_folder(folder.to_path_buf(), w, cx);
            }
            v.open_main_window(ConnectionProfile::new("fake"), None, fake, w, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    let main = view.read_with(cx, |v, _| v.main_window.clone().unwrap());
    let panel = main.read_with(cx, |m, _| m.files.clone());
    panel.update(cx, |p, _| p.use_fake_trash_for_test(fake_trash));
    Files {
        window,
        view,
        main,
        panel,
        store,
    }
}

pub(crate) fn fake_trash(path: &Path) -> Result<(), FileError> {
    Ok(fs::rename(path, path.with_extension("trashed"))?)
}

/// A workspace folder with `sql/`, two scripts and a `.saveslot/`.
pub(crate) fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("sql")).unwrap();
    fs::create_dir(dir.path().join(".saveslot")).unwrap();
    fs::write(dir.path().join("b.sql"), "select 2;").unwrap();
    fs::write(dir.path().join("a.sql"), "select 1;").unwrap();
    dir
}

impl Files {
    /// The rows as `indent + name`, folders with a slash.
    pub fn rows(&self, cx: &mut TestAppContext) -> Vec<String> {
        cx.run_until_parked();
        self.panel.read_with(cx, |p, _| {
            p.rows()
                .iter()
                .map(|r| {
                    let slash = if r.dir { "/" } else { "" };
                    format!("{}{}{slash}", "  ".repeat(r.depth), r.name)
                })
                .collect()
        })
    }

    fn act(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut FilesPanel, &mut gpui_kit::Context<FilesPanel>) -> Result<(), String>,
    ) -> Result<(), String> {
        let done = self.panel.update(cx, f);
        cx.run_until_parked();
        done
    }
}

fn root(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().canonicalize().unwrap()
}

fn name_of(dir: &Path) -> String {
    dir.file_name().unwrap().to_string_lossy().into_owned()
}

#[gpui_kit::test]
fn the_files_window_shows_folders_first_and_scratches(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let scratches = f.store.config_dir.join("scratches");
    fs::create_dir_all(&scratches).unwrap();
    fs::write(scratches.join("s.sql"), "").unwrap();
    f.panel.update(cx, |p, cx| p.reload(cx));
    let name = format!("{}/", name_of(&root(&dir)));
    assert_eq!(
        f.rows(cx),
        [
            name.as_str(),
            "  sql/",
            "  a.sql",
            "  b.sql",
            "Scratches/",
            "  s.sql"
        ]
    );
    // Opening a folder lists it; what is inside was not read before.
    fs::write(dir.path().join("sql/c.sql"), "").unwrap();
    f.panel
        .update(cx, |p, cx| p.toggle(&root(&dir).join("sql"), cx));
    assert_eq!(f.rows(cx)[2], "    c.sql");
}

#[gpui_kit::test]
fn create_rename_and_move_change_the_disk(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let top = root(&dir);
    let under = top.clone();
    f.act(cx, |p, cx| p.create(&under, "x.sql", false, cx))
        .unwrap();
    assert!(top.join("x.sql").is_file());
    let x = top.join("x.sql");
    f.act(cx, |p, cx| p.rename_entry(&x, "y.sql", cx)).unwrap();
    assert!(!x.exists() && top.join("y.sql").is_file());
    let (y, sql) = (top.join("y.sql"), top.join("sql"));
    f.act(cx, |p, cx| p.move_into(&y, &sql, cx)).unwrap();
    assert!(sql.join("y.sql").is_file());
    let under = top.clone();
    f.act(cx, |p, cx| p.create(&under, "more", true, cx))
        .unwrap();
    assert!(top.join("more").is_dir());
    assert!(f.rows(cx).contains(&"  more/".to_string()));

    for bad in ["", "..", "a/b", "a\\b", ".", "b.sql"] {
        let under = top.clone();
        let e = f.act(cx, |p, cx| p.create(&under, bad, false, cx));
        assert!(e.is_err(), "{bad:?}");
    }
    assert_eq!(fs::read_to_string(top.join("b.sql")).unwrap(), "select 2;");
    // A folder cannot go into itself, and the workspace folder itself is not renamed.
    let inside = top.join("more");
    assert!(
        f.act(cx, |p, cx| p.move_into(&inside, &inside, cx))
            .is_err()
    );
    let under = top.clone();
    assert!(
        f.act(cx, |p, cx| p.rename_entry(&under, "other", cx))
            .is_err()
    );
}

#[gpui_kit::test]
fn delete_goes_to_the_trash_after_confirming(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let a = root(&dir).join("a.sql");
    cx.update_window(f.window, |_, w, cx| {
        f.panel.update(cx, |p, cx| p.ask_to_delete(&a, cx));
        w.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(f.window, |_, w, cx| {
        assert!(w.has_active_dialog(cx), "asked first");
    })
    .unwrap();
    assert!(a.exists());
    say_yes(cx, f.window);
    cx.run_until_parked();
    assert!(!a.exists() && a.with_extension("trashed").exists());
    assert!(!f.rows(cx).contains(&"  a.sql".to_string()));
}

#[gpui_kit::test]
fn an_attached_folder_is_listed_and_remembered_per_user(cx: &mut TestAppContext) {
    let dir = project();
    let other = tempfile::tempdir().unwrap();
    fs::write(other.path().join("shared.sql"), "").unwrap();
    let f = files_app(cx, Some(dir.path()));
    let elsewhere = other.path().to_path_buf();
    f.act(cx, |p, cx| p.attach(&elsewhere, cx)).unwrap();
    assert!(f.rows(cx).contains(&"  shared.sql".to_string()));
    let id = cx.read(|cx| {
        let w = cx.global::<AppState>().workspace.clone().unwrap();
        w.read(cx).open.doc.id()
    });
    let attached = f.store.load_workspace_user(id).attached;
    assert_eq!(attached, [other.path().canonicalize().unwrap()]);
    // Nothing about it went into the workspace folder.
    assert!(!dir.path().join(".saveslot/workspace.toml").exists());

    cx.update_window(f.window, |_, w, cx| {
        f.view.update(cx, |v, cx| {
            v.close_folder(w, cx);
            v.open_folder(dir.path().to_path_buf(), w, cx);
        })
    })
    .unwrap();
    assert!(f.rows(cx).contains(&"  shared.sql".to_string()));
    let attached = other.path().canonicalize().unwrap();
    f.act(cx, |p, cx| p.detach(&attached, cx)).unwrap();
    assert!(!f.rows(cx).contains(&"  shared.sql".to_string()));
    assert!(other.path().join("shared.sql").exists());
}

#[gpui_kit::test]
fn without_a_workspace_only_scratches_are_listed(cx: &mut TestAppContext) {
    let f = files_app(cx, None);
    f.act(cx, |p, cx| p.new_scratch(cx)).unwrap();
    f.act(cx, |p, cx| p.new_scratch(cx)).unwrap();
    assert_eq!(
        f.rows(cx),
        ["Scratches/", "  scratch-1.sql", "  scratch-2.sql"]
    );
    let elsewhere = std::env::temp_dir();
    assert!(f.act(cx, |p, cx| p.attach(&elsewhere, cx)).is_err());
    assert!(f.main.read_with(cx, |m, _| !m.files_shown()));
}

// ---- editing ------------------------------------------------------------------------------------

impl Files {
    pub(crate) fn open_file(&self, cx: &mut TestAppContext, path: &Path) -> Entity<QueryTab> {
        cx.update_window(self.window, |_, w, cx| {
            self.main
                .update(cx, |m, cx| m.open_file(path.to_path_buf(), w, cx))
        })
        .unwrap();
        cx.run_until_parked();
        self.tab(cx)
    }

    /// The active console or file tab.
    pub(crate) fn tab(&self, cx: &mut TestAppContext) -> Entity<QueryTab> {
        self.main.read_with(cx, |m, _| {
            m.tabs[m.active.unwrap()].query_view().unwrap().clone()
        })
    }

    pub(crate) fn type_text(&self, cx: &mut TestAppContext, q: &Entity<QueryTab>, text: &str) {
        crate::query_ui_tests::set_text(cx, self.window, q, text, 0);
        cx.run_until_parked();
    }

    pub fn save(&self, cx: &mut TestAppContext, q: &Entity<QueryTab>) {
        cx.update_window(self.window, |_, w, cx| {
            q.update(cx, |q, cx| q.save_file(w, cx))
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn check_disk(&self, cx: &mut TestAppContext, q: &Entity<QueryTab>) {
        cx.update_window(self.window, |_, w, cx| {
            q.update(cx, |q, cx| q.check_disk(w, cx))
        })
        .unwrap();
        cx.run_until_parked();
    }

    pub(crate) fn state(&self, cx: &mut TestAppContext, q: &Entity<QueryTab>) -> FileState {
        q.read_with(cx, |q, _| q.file().unwrap().state())
    }

    pub(crate) fn dialog(&self, cx: &mut TestAppContext) -> bool {
        cx.update_window(self.window, |_, w, cx| {
            w.render_frame(cx);
            w.has_active_dialog(cx)
        })
        .unwrap()
    }

    pub(crate) fn key(&self, cx: &mut TestAppContext, key: &str) {
        cx.simulate_keystrokes(self.window, key);
        cx.run_until_parked();
    }

    pub(crate) fn tabs(&self, cx: &mut TestAppContext) -> usize {
        self.main.read_with(cx, |m, _| m.tabs.len())
    }

    pub(crate) fn close_active(&self, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, w, cx| {
            self.main
                .update(cx, |m, cx| m.request_close_active_tab(w, cx))
        })
        .unwrap();
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
fn opening_a_file_twice_focuses_its_tab(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let (a, b) = (root(&dir).join("a.sql"), root(&dir).join("b.sql"));
    let first = f.open_file(cx, &a);
    assert_eq!(first.read_with(cx, |q, cx| q.text(cx)), "select 1;");
    f.open_file(cx, &b);
    let again = f.open_file(cx, &a);
    assert_eq!(again, first);
    assert_eq!(f.tabs(cx), 2);
    f.main.read_with(cx, |m, _| {
        assert_eq!(m.tabs[0].title, "a.sql");
        assert!(m.tabs[0].draft_slot.is_none(), "a file is not a console");
    });
}

#[gpui_kit::test]
fn saving_writes_the_file_and_clears_the_marker(cx: &mut TestAppContext) {
    let dir = project();
    let a = root(&dir).join("a.sql");
    fs::write(&a, "select 1;\r\nselect 2;\r\n").unwrap();
    let f = files_app(cx, Some(dir.path()));
    let q = f.open_file(cx, &a);
    assert_eq!(f.state(cx, &q), FileState::Clean);
    f.type_text(cx, &q, "select 3;\n");
    assert_eq!(f.state(cx, &q), FileState::Dirty);
    f.save(cx, &q);
    assert_eq!(f.state(cx, &q), FileState::Clean);
    assert_eq!(fs::read(&a).unwrap(), b"select 3;\r\n");
}

#[gpui_kit::test]
fn a_file_with_mixed_line_endings_opens_unchanged(cx: &mut TestAppContext) {
    let dir = project();
    let a = root(&dir).join("a.sql");
    fs::write(&a, "a\r\nb\n").unwrap();
    let f = files_app(cx, Some(dir.path()));
    let q = f.open_file(cx, &a);
    assert_eq!(f.state(cx, &q), FileState::Clean);
}

#[gpui_kit::test]
fn an_outside_change_reloads_a_clean_tab(cx: &mut TestAppContext) {
    let dir = project();
    let a = root(&dir).join("a.sql");
    let f = files_app(cx, Some(dir.path()));
    let q = f.open_file(cx, &a);
    fs::write(&a, "select 'theirs';").unwrap();
    f.check_disk(cx, &q);
    assert_eq!(q.read_with(cx, |q, cx| q.text(cx)), "select 'theirs';");
    assert_eq!(f.state(cx, &q), FileState::Clean);
}

#[gpui_kit::test]
fn an_outside_change_asks_for_a_modified_tab_and_keeps_the_text(cx: &mut TestAppContext) {
    let dir = project();
    let a = root(&dir).join("a.sql");
    let f = files_app(cx, Some(dir.path()));
    let q = f.open_file(cx, &a);
    f.type_text(cx, &q, "select 'mine';");
    fs::write(&a, "select 'theirs';").unwrap();
    f.check_disk(cx, &q);
    assert_eq!(f.state(cx, &q), FileState::ChangedOnDisk);
    assert_eq!(q.read_with(cx, |q, cx| q.text(cx)), "select 'mine';");
    // Saving does not overwrite theirs without a yes.
    f.save(cx, &q);
    assert!(f.dialog(cx));
    assert_eq!(fs::read_to_string(&a).unwrap(), "select 'theirs';");
    say_yes(cx, f.window);
    assert_eq!(fs::read_to_string(&a).unwrap(), "select 'mine';");
    assert_eq!(f.state(cx, &q), FileState::Clean);
}

/// The change is found by the save itself when nothing looked first.
#[gpui_kit::test]
fn saving_over_an_unnoticed_change_asks(cx: &mut TestAppContext) {
    let dir = project();
    let a = root(&dir).join("a.sql");
    let f = files_app(cx, Some(dir.path()));
    let q = f.open_file(cx, &a);
    f.type_text(cx, &q, "select 'mine';");
    fs::write(&a, "select 'theirs';").unwrap();
    f.save(cx, &q);
    assert_eq!(f.state(cx, &q), FileState::ChangedOnDisk);
    assert_eq!(fs::read_to_string(&a).unwrap(), "select 'theirs';");
}

#[gpui_kit::test]
fn a_file_deleted_outside_keeps_the_text_and_asks_before_recreating(cx: &mut TestAppContext) {
    let dir = project();
    let a = root(&dir).join("a.sql");
    let f = files_app(cx, Some(dir.path()));
    let q = f.open_file(cx, &a);
    f.type_text(cx, &q, "select 'mine';");
    fs::remove_file(&a).unwrap();
    f.check_disk(cx, &q);
    assert_eq!(f.state(cx, &q), FileState::Gone);
    f.save(cx, &q);
    assert!(f.dialog(cx));
    assert!(!a.exists());
    say_yes(cx, f.window);
    assert_eq!(fs::read_to_string(&a).unwrap(), "select 'mine';");
}

#[gpui_kit::test]
fn unsaved_file_changes_come_back_after_a_restart_and_the_copy_goes_on_save(
    cx: &mut TestAppContext,
) {
    let dir = project();
    let a = root(&dir).join("a.sql");
    let f = files_app(cx, Some(dir.path()));
    let q = f.open_file(cx, &a);
    f.type_text(cx, &q, "select 'unsaved';");
    f.main.update(cx, |m, cx| m.save_drafts(cx));
    let restart = |cx: &mut TestAppContext| {
        let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
        let fake = SessionHandle::fake(&rt);
        cx.update_window(f.window, |_, w, cx| {
            f.view.update(cx, |v, cx| {
                v.close_main_window(w, cx);
                v.open_main_window(ConnectionProfile::new("fake"), None, fake, w, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        f.view.read_with(cx, |v, _| v.main_window.clone().unwrap())
    };
    let main = restart(cx);
    let q = main.read_with(cx, |m, _| m.tabs[0].query_view().unwrap().clone());
    assert_eq!(q.read_with(cx, |q, cx| q.text(cx)), "select 'unsaved';");
    assert_eq!(
        q.read_with(cx, |q, _| q.file().unwrap().state()),
        FileState::Dirty
    );
    assert_eq!(fs::read_to_string(&a).unwrap(), "select 1;");

    // The file changes while SaveSlot is not looking: the copy comes back and says so.
    fs::write(&a, "select 'theirs';").unwrap();
    let main = restart(cx);
    let q = main.read_with(cx, |m, _| m.tabs[0].query_view().unwrap().clone());
    assert_eq!(
        q.read_with(cx, |q, _| q.file().unwrap().state()),
        FileState::ChangedOnDisk
    );
    cx.update_window(f.window, |_, w, cx| {
        q.update(cx, |q, cx| q.write_file(true, w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    main.update(cx, |m, cx| m.save_drafts(cx));
    let main = restart(cx);
    main.read_with(cx, |m, _| {
        assert!(m.tabs.is_empty(), "nothing left to restore")
    });
}

#[gpui_kit::test]
fn closing_a_modified_file_asks(cx: &mut TestAppContext) {
    let dir = project();
    let a = root(&dir).join("a.sql");
    let f = files_app(cx, Some(dir.path()));
    let q = f.open_file(cx, &a);
    f.close_active(cx);
    assert_eq!(f.tabs(cx), 0, "an unchanged file just closes");
    let q2 = f.open_file(cx, &a);
    assert_ne!(q, q2);
    f.type_text(cx, &q2, "select 'mine';");
    f.close_active(cx);
    assert!(f.dialog(cx));
    assert_eq!(f.tabs(cx), 1);
    say_yes(cx, f.window);
    assert_eq!(f.tabs(cx), 0);
    assert_eq!(fs::read_to_string(&a).unwrap(), "select 1;");
    // Discarded for good.
    f.main.update(cx, |m, cx| m.save_drafts(cx));
    assert!(
        f.store
            .open_db()
            .0
            .with(|c| {
                c.query_row("SELECT count(*) FROM file_recovery", [], |r| {
                    r.get::<_, i64>(0)
                })
            })
            .is_ok_and(|n| n == 0)
    );
}

#[gpui_kit::test]
fn quitting_with_modified_files_asks(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let q = f.open_file(cx, &root(&dir).join("a.sql"));
    let quit = |cx: &mut TestAppContext| {
        cx.update_window(f.window, |_, w, cx| {
            f.view.update(cx, |v, cx| v.guard_quit(w, cx))
        })
        .unwrap()
    };
    assert!(quit(cx));
    f.type_text(cx, &q, "select 'mine';");
    assert!(!quit(cx));
    assert!(f.dialog(cx));
}

/// "They come back when you next connect" would be untrue here.
#[gpui_kit::test]
fn a_file_whose_unsaved_text_cannot_be_kept_is_reported(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let q = f.open_file(cx, &root(&dir).join("a.sql"));
    let db = cx.read(|cx| cx.global::<crate::state::AppState>().db.clone());
    db.with(|c| c.execute_batch("PRAGMA user_version = 99"))
        .unwrap();
    f.type_text(cx, &q, "select 'mine';");
    f.main.update(cx, |m, cx| m.save_drafts(cx));
    assert!(f.main.read_with(cx, |m, _| m.unkept().is_some()));
}

#[gpui_kit::test]
fn deleting_a_file_with_unsaved_changes_says_so(cx: &mut TestAppContext) {
    let dir = project();
    let (a, b) = (root(&dir).join("a.sql"), root(&dir).join("b.sql"));
    let f = files_app(cx, Some(dir.path()));
    f.open_file(cx, &b);
    let q = f.open_file(cx, &a);
    f.type_text(cx, &q, "select 'mine';");
    assert!(f.main.read_with(cx, |m, cx| m.unsaved_under(&a, cx)));
    assert!(!f.main.read_with(cx, |m, cx| m.unsaved_under(&b, cx)));
    for path in [&a, &b] {
        f.panel.update(cx, |p, cx| p.ask_to_delete(path, cx));
        cx.run_until_parked();
        assert!(f.dialog(cx));
        say_yes(cx, f.window);
    }
    // The unchanged tab closed with its file; the modified one keeps its text.
    assert_eq!(f.tabs(cx), 1);
    assert_eq!(f.state(cx, &q), FileState::Gone);
    assert_eq!(q.read_with(cx, |q, cx| q.text(cx)), "select 'mine';");
}

#[gpui_kit::test]
fn a_renamed_file_keeps_its_tab(cx: &mut TestAppContext) {
    let dir = project();
    let a = root(&dir).join("a.sql");
    let f = files_app(cx, Some(dir.path()));
    let q = f.open_file(cx, &a);
    f.act(cx, |p, cx| p.rename_entry(&a, "z.sql", cx)).unwrap();
    let z = root(&dir).join("z.sql");
    assert_eq!(q.read_with(cx, |q, _| q.file().unwrap().path.clone()), z);
    f.main
        .read_with(cx, |m, _| assert_eq!(m.tabs[0].title, "z.sql"));
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_link_leading_out_of_the_workspace_is_not_written(cx: &mut TestAppContext) {
    let dir = project();
    let outside = tempfile::tempdir().unwrap();
    let victim = outside.path().join("victim");
    fs::write(&victim, "mine").unwrap();
    std::os::unix::fs::symlink(&victim, dir.path().join("notes.sql")).unwrap();
    let f = files_app(cx, Some(dir.path()));
    let q = f.open_file(cx, &root(&dir).join("notes.sql"));
    f.type_text(cx, &q, "theirs");
    f.save(cx, &q);
    assert_eq!(fs::read_to_string(&victim).unwrap(), "mine");
    assert_eq!(f.state(cx, &q), FileState::Dirty);
}

#[gpui_kit::test]
fn saving_a_console_as_a_file_makes_it_that_file(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    cx.update_window(f.window, |_, w, cx| {
        f.main.update(cx, |m, cx| m.new_default_query_tab(w, cx))
    })
    .unwrap();
    let q = f.tab(cx);
    f.type_text(cx, &q, "select 'kept';");
    let target = root(&dir).join("kept.sql");
    f.save(cx, &q);
    cx.simulate_new_path_selection(|_| Some(target.clone()));
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&target).unwrap(), "select 'kept';");
    assert_eq!(f.state(cx, &q), FileState::Clean);
    f.main.read_with(cx, |m, _| {
        assert_eq!(m.tabs[0].title, "kept.sql");
        assert!(m.tabs[0].draft_slot.is_none());
    });
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_linked_folder_leading_out_is_not_changed_through(cx: &mut TestAppContext) {
    let dir = project();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("x.sql"), "keep").unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("archive")).unwrap();
    let f = files_app(cx, Some(dir.path()));
    let at = root(&dir);
    let link = at.join("archive");
    assert!(
        f.act(cx, |p, cx| p.delete(&link.join("x.sql"), cx))
            .is_err()
    );
    assert!(
        f.act(cx, |p, cx| p.rename_entry(&link.join("x.sql"), "y.sql", cx))
            .is_err()
    );
    assert!(
        f.act(cx, |p, cx| p.create(&link, "n.sql", false, cx))
            .is_err()
    );
    assert!(
        f.act(cx, |p, cx| p.move_into(&at.join("a.sql"), &link, cx))
            .is_err()
    );
    assert_eq!(
        fs::read_to_string(outside.path().join("x.sql")).unwrap(),
        "keep"
    );
    assert!(at.join("a.sql").exists());
    // The link itself is the workspace's: it can go.
    f.act(cx, |p, cx| p.delete(&link, cx)).unwrap();
    assert!(outside.path().join("x.sql").exists());
}
