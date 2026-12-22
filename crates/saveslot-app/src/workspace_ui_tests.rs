//! Workspaces in the app (ADR-085): a folder's data sources beside the user's own, kept apart.
//! No server: connecting stops at the password prompt.

use std::fs;
use std::path::Path;

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use saveslot_core::{ConnectionProfile, EnvTag, Secret};

use crate::app_view::AppView;
use crate::connection_manager::ConnectionManager;
use crate::state::AppState;
use crate::ui_tests::{open, setup};

const WORKSPACE_ID: &str = "6f2c1a10-0000-4000-8000-000000000001";

fn own_profile(name: &str) -> ConnectionProfile {
    let mut p = ConnectionProfile::new(name);
    p.host = "db.example".into();
    p.database = "app".into();
    p.user = "app".into();
    p
}

/// A folder whose workspace file holds `sources`, written as a team mate's SaveSlot would.
fn folder(sources: &[ConnectionProfile]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let id = WORKSPACE_ID.parse().unwrap();
    let mut doc = saveslot_core::workspace::WorkspaceDoc::new(id);
    for p in sources {
        doc.set_source(p);
    }
    fs::create_dir(dir.path().join(".saveslot")).unwrap();
    fs::write(dir.path().join(".saveslot/workspace.toml"), doc.to_text()).unwrap();
    dir
}

fn file_text(dir: &Path) -> String {
    fs::read_to_string(dir.join(".saveslot/workspace.toml")).unwrap()
}

struct App {
    window: AnyWindowHandle,
    view: Entity<AppView>,
    manager: Entity<ConnectionManager>,
    store: saveslot_store::Store,
}

/// The app with the user's own connections `own`, saved.
fn app(cx: &mut TestAppContext, own: &[ConnectionProfile]) -> App {
    let store = setup(cx);
    store.save_connections(own, &[]).unwrap();
    let (window, view) = open(cx);
    let manager = view.read_with(cx, |v, _| v.connections.clone());
    App {
        window,
        view,
        manager,
        store,
    }
}

impl App {
    fn open_folder(&self, cx: &mut TestAppContext, path: &Path) {
        cx.update_window(self.window, |_, w, cx| {
            self.view
                .update(cx, |v, cx| v.open_folder(path.to_path_buf(), w, cx))
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn close_folder(&self, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, w, cx| {
            self.view.update(cx, |v, cx| v.close_folder(w, cx))
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn names(&self, cx: &mut TestAppContext) -> Vec<(String, bool)> {
        self.manager.read_with(cx, |m, _| {
            let mut all: Vec<_> = m
                .profiles
                .iter()
                .map(|p| (p.name.clone(), m.is_shared(p.id)))
                .collect();
            all.sort();
            all
        })
    }

    fn profile(&self, cx: &mut TestAppContext, name: &str) -> ConnectionProfile {
        self.manager.read_with(cx, |m, _| {
            m.profiles.iter().find(|p| p.name == name).unwrap().clone()
        })
    }

    fn secret(&self, cx: &mut TestAppContext, p: &ConnectionProfile) -> Option<String> {
        cx.read(|cx| cx.global::<AppState>().secret_for(p))
            .map(|s| s.expose().to_owned())
    }

    fn save(
        &self,
        cx: &mut TestAppContext,
        profile: ConnectionProfile,
        password: Option<&str>,
        in_workspace: bool,
    ) -> Result<(), String> {
        let password = password.map(Secret::new);
        self.manager.update(cx, |m, cx| {
            m.save_profile(profile, password, true, in_workspace, cx)
        })
    }
}

#[gpui_kit::test]
fn opening_a_folder_lists_its_data_sources_with_a_workspace_badge(cx: &mut TestAppContext) {
    let dir = folder(&[own_profile("Shop")]);
    let a = app(cx, &[own_profile("Mine")]);
    a.open_folder(cx, dir.path());
    assert_eq!(a.names(cx), [("Mine".into(), false), ("Shop".into(), true)]);
    let recent = cx.read(|cx| {
        cx.global::<AppState>()
            .settings
            .state
            .recent_workspaces
            .clone()
    });
    assert_eq!(recent, [dir.path().canonicalize().unwrap()]);
}

#[gpui_kit::test]
fn a_workspace_source_with_the_id_of_yours_does_not_replace_it_or_get_its_password(
    cx: &mut TestAppContext,
) {
    let mine = own_profile("Mine");
    let mut theirs = mine.clone();
    theirs.name = "Theirs".into();
    let dir = folder(&[theirs]);
    let a = app(cx, std::slice::from_ref(&mine));
    cx.read(|cx| {
        cx.global::<AppState>()
            .store_secret(mine.id, &Secret::new("pw-mine"), true)
    });
    a.open_folder(cx, dir.path());
    assert_eq!(
        a.names(cx),
        [("Mine".into(), false), ("Theirs".into(), true)]
    );
    let theirs = a.profile(cx, "Theirs");
    assert_ne!(theirs.id, mine.id);
    assert_eq!(a.secret(cx, &theirs), None);
    assert_eq!(a.secret(cx, &mine).as_deref(), Some("pw-mine"));
    // Saving your own leaves the workspace's out of connections.toml.
    a.save(cx, mine.clone(), None, false).unwrap();
    let saved = a.store.load_connections().profiles;
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].name, "Mine");
}

#[gpui_kit::test]
fn a_workspace_source_asks_for_the_password_the_first_time(cx: &mut TestAppContext) {
    let dir = folder(&[own_profile("Shop")]);
    let a = app(cx, &[]);
    a.open_folder(cx, dir.path());
    cx.update_window(a.window, |_, w, cx| {
        a.manager.update(cx, |m, cx| {
            m.selected = Some(0);
            m.connect_selected(w, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(a.window, |_, w, cx| {
        assert!(w.has_active_dialog(cx), "a password prompt");
    })
    .unwrap();
    a.manager
        .read_with(cx, |m, _| assert!(m.connecting.is_none()));
}

#[gpui_kit::test]
fn closing_the_workspace_returns_to_your_own_connections(cx: &mut TestAppContext) {
    let dir = folder(&[own_profile("Shop")]);
    let a = app(cx, &[own_profile("Mine")]);
    a.open_folder(cx, dir.path());
    a.close_folder(cx);
    assert_eq!(a.names(cx), [("Mine".into(), false)]);
    assert!(cx.read(|cx| cx.global::<AppState>().workspace.is_none()));
}

#[gpui_kit::test]
fn a_new_data_source_saved_in_the_workspace_goes_to_its_file(cx: &mut TestAppContext) {
    let dir = folder(&[]);
    let a = app(cx, &[own_profile("Mine")]);
    a.open_folder(cx, dir.path());
    a.save(cx, own_profile("Shop"), Some("pw-shop"), true)
        .unwrap();
    assert!(file_text(dir.path()).contains("name = \"Shop\""));
    assert!(!file_text(dir.path()).contains("pw-shop"));
    assert_eq!(a.store.load_connections().profiles.len(), 1);
    let shop = a.profile(cx, "Shop");
    assert_eq!(a.secret(cx, &shop).as_deref(), Some("pw-shop"));
    // Reopened, it still finds its password.
    a.close_folder(cx);
    a.open_folder(cx, dir.path());
    let shop = a.profile(cx, "Shop");
    assert_eq!(a.secret(cx, &shop).as_deref(), Some("pw-shop"));

    // Pointed somewhere else, it asks again: the old password does not follow.
    let mut moved = shop.clone();
    moved.host = "elsewhere.example".into();
    a.save(cx, moved, None, true).unwrap();
    let shop = a.profile(cx, "Shop");
    assert_eq!(shop.host, "elsewhere.example");
    assert_eq!(a.secret(cx, &shop), None);
    assert_eq!(a.names(cx), [("Mine".into(), false), ("Shop".into(), true)]);
}

#[gpui_kit::test]
fn a_shared_data_source_may_not_carry_a_startup_script(cx: &mut TestAppContext) {
    let dir = folder(&[]);
    let a = app(cx, &[]);
    a.open_folder(cx, dir.path());
    let mut p = own_profile("Shop");
    p.session.startup_script = "SET role admin".into();
    let e = a.save(cx, p, None, true).unwrap_err();
    assert!(e.contains("startup script"), "{e}");
    assert!(!file_text(dir.path()).contains("Shop"));
    assert!(a.names(cx).is_empty());
}

#[gpui_kit::test]
fn a_tag_you_set_is_not_cleared_by_the_workspace(cx: &mut TestAppContext) {
    let dir = folder(&[own_profile("Shop")]);
    let a = app(cx, &[]);
    a.open_folder(cx, dir.path());
    let mut p = a.profile(cx, "Shop");
    p.color = EnvTag::Prod;
    a.save(cx, p, None, true).unwrap();
    assert!(file_text(dir.path()).contains("prod"));
    // A team mate takes the tag out of the file.
    let text = file_text(dir.path()).replace("\"prod\"", "\"none\"");
    fs::write(dir.path().join(".saveslot/workspace.toml"), text).unwrap();
    a.close_folder(cx);
    a.open_folder(cx, dir.path());
    assert_eq!(a.profile(cx, "Shop").color, EnvTag::Prod);
}

#[gpui_kit::test]
fn a_folder_with_a_broken_workspace_file_says_so_and_leaves_it(cx: &mut TestAppContext) {
    let dir = folder(&[]);
    let broken = "format = 1\n<<<<<<< HEAD\n";
    fs::write(dir.path().join(".saveslot/workspace.toml"), broken).unwrap();
    let a = app(cx, &[]);
    a.open_folder(cx, dir.path());
    let notice = a
        .manager
        .read_with(cx, |m, _| m.workspace_notice.clone())
        .expect("a notice");
    assert!(notice.contains("line 2"), "{notice}");
    assert!(a.save(cx, own_profile("Shop"), None, true).is_err());
    assert_eq!(file_text(dir.path()), broken);
}

#[gpui_kit::test]
fn the_form_offers_to_save_in_the_workspace_when_one_is_open(cx: &mut TestAppContext) {
    let dir = folder(&[]);
    let a = app(cx, &[]);
    a.open_folder(cx, dir.path());
    let form = cx
        .update_window(a.window, |_, w, cx| {
            a.manager.update(cx, |m, cx| {
                m.new_connection(w, cx);
                m.form().unwrap()
            })
        })
        .unwrap();
    assert_eq!(form.read_with(cx, |f, _| f.in_workspace()), Some(false));
    cx.update_window(a.window, |_, w, cx| {
        form.update(cx, |f, cx| {
            let v = crate::form_model::FormValues {
                name: "Shop".into(),
                host: "db.example".into(),
                database: "app".into(),
                user: "app".into(),
                ..f.values(cx)
            };
            f.set_values(&v, w, cx);
            f.set_in_workspace(true, cx);
            f.save(cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(a.names(cx), [("Shop".into(), true)]);
}
