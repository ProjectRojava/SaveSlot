//! Workspaces in the app (ADR-085): a folder's data sources beside the user's own, kept apart.
//! No server: connecting stops at the password prompt.

use std::fs;
use std::path::Path;

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use saveslot_core::foreign::{Found, first_choices, read_dbeaver};
use saveslot_core::{ConnectionProfile, DdlSettings, EngineKind, EnvTag, Secret};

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

/// As a team mate's newer SaveSlot would share it (ADR-107).
#[gpui_kit::test]
fn a_data_source_of_an_unknown_kind_is_left_out_and_the_others_work(cx: &mut TestAppContext) {
    let mut abacus = own_profile("Abacus");
    abacus.engine = EngineKind::MySql;
    let dir = folder(&[own_profile("Shop"), abacus]);
    let text = file_text(dir.path()).replace("\"mysql\"", "\"abacus\"");
    fs::write(dir.path().join(".saveslot/workspace.toml"), &text).unwrap();

    let a = app(cx, &[]);
    a.open_folder(cx, dir.path());
    assert_eq!(a.names(cx), [("Shop".to_string(), true)]);
    let notice = a
        .manager
        .read_with(cx, |m, _| m.workspace_notice.clone())
        .expect("a notice");
    assert!(
        notice.contains("Abacus") && notice.contains("\"abacus\""),
        "{notice}"
    );
    assert_eq!(file_text(dir.path()), text);
}

fn folder_source(path: &Path) -> ConnectionProfile {
    ConnectionProfile::ddl_folder(
        "Schema",
        EngineKind::Postgres,
        DdlSettings {
            path: path.to_path_buf(),
            schema: None,
            read_first: Vec::new(),
        },
    )
}

#[gpui_kit::test]
fn a_shared_ddl_folder_is_saved_relative_and_known_by_its_full_path(cx: &mut TestAppContext) {
    let dir = folder(&[]);
    let root = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir(root.join("db")).unwrap();
    let a = app(cx, &[]);
    a.open_folder(cx, &root);
    a.save(cx, folder_source(&root.join("db")), None, true)
        .unwrap();
    let text = file_text(&root);
    assert!(text.contains("path = \"db\""), "{text}");
    let shown = a.profile(cx, "Schema");
    assert_eq!(shown.ddl.as_ref().unwrap().path, root.join("db"));

    // The workspace folder itself.
    let mut moved = shown;
    moved.ddl.as_mut().unwrap().path = root.clone();
    a.save(cx, moved, None, true).unwrap();
    let text = file_text(&root);
    assert!(text.contains("path = \".\""), "{text}");
    assert_eq!(
        a.profile(cx, "Schema").ddl.unwrap().path.as_os_str(),
        root.as_os_str()
    );
}

#[gpui_kit::test]
fn a_ddl_folder_outside_the_workspace_cannot_be_shared(cx: &mut TestAppContext) {
    let dir = folder(&[]);
    let outside = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let a = app(cx, &[]);
    a.open_folder(cx, &root);
    let before = file_text(&root);
    for path in [outside.path().to_path_buf(), root.join("../elsewhere")] {
        let e = a.save(cx, folder_source(&path), None, true).unwrap_err();
        assert_eq!(
            e,
            "A workspace data source can only use a folder inside the workspace."
        );
    }
    assert_eq!(file_text(&root), before);
    assert!(a.names(cx).is_empty());
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_shared_ddl_folder_that_is_a_link_out_is_left_out(cx: &mut TestAppContext) {
    let dir = folder(&[folder_source(Path::new("db"))]);
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("db")).unwrap();
    let a = app(cx, &[]);
    a.open_folder(cx, dir.path());
    assert!(a.names(cx).is_empty());
    let notice = a
        .manager
        .read_with(cx, |m, _| m.workspace_notice.clone())
        .expect("a notice");
    assert!(
        notice.contains("Schema") && notice.contains("outside the workspace"),
        "{notice}"
    );
    // Saving such a folder is refused too.
    let root = fs::canonicalize(dir.path()).unwrap();
    let before = file_text(&root);
    assert!(
        a.save(cx, folder_source(&root.join("db")), None, true)
            .is_err()
    );
    assert_eq!(file_text(&root), before);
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

#[cfg(unix)]
#[gpui_kit::test]
fn a_ddl_folder_reached_through_a_link_to_the_workspace_can_be_shared(cx: &mut TestAppContext) {
    let dir = folder(&[]);
    fs::create_dir(dir.path().join("db")).unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let link = elsewhere.path().join("project");
    std::os::unix::fs::symlink(dir.path(), &link).unwrap();
    let a = app(cx, &[]);
    a.open_folder(cx, &link);
    a.save(cx, folder_source(&link.join("db")), None, true)
        .unwrap();
    let text = file_text(dir.path());
    assert!(text.contains("path = \"db\""), "{text}");
}

/// Connections another tool has, on the hosts `names`.
fn found(names: &[&str]) -> Vec<Found> {
    let connections: serde_json::Map<_, _> = names
        .iter()
        .map(|name| {
            let connection = serde_json::json!({
                "name": name, "driver": "postgres-jdbc", "folder": "Imported",
                "configuration": { "host": name, "database": "d", "user": "u", "type": "prod" },
            });
            (name.to_string(), connection)
        })
        .collect();
    read_dbeaver(&serde_json::json!({ "connections": connections }).to_string()).unwrap()
}

impl App {
    fn import(
        &self,
        cx: &mut TestAppContext,
        found: &[Found],
        in_workspace: bool,
    ) -> Result<usize, String> {
        let choices = first_choices(found);
        self.manager
            .update(cx, |m, cx| m.import(found, &choices, in_workspace, cx))
    }

    fn selected(&self, cx: &mut TestAppContext) -> Option<String> {
        self.manager
            .read_with(cx, |m, _| m.selected_profile().map(|p| p.name.clone()))
    }
}

fn own(name: &str) -> (String, bool) {
    (name.into(), false)
}

fn shared(name: &str) -> (String, bool) {
    (name.into(), true)
}

#[gpui_kit::test]
fn an_import_is_written_once_and_selected(cx: &mut TestAppContext) {
    let app = app(cx, &[own_profile("Mine")]);
    assert_eq!(app.import(cx, &found(&["A", "B"]), false), Ok(2));
    assert_eq!(app.names(cx), [own("A"), own("B"), own("Mine")]);
    assert_eq!(app.selected(cx).as_deref(), Some("A"));
    let saved = app.store.load_connections().profiles;
    let names: Vec<_> = saved.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["A", "B", "Mine"]);
    assert_eq!(saved[0].folder.as_deref(), Some("Imported"));
    assert_eq!(saved[0].color, EnvTag::Prod);
    assert_eq!(app.import(cx, &found(&["A", "B"]), false), Ok(0));
    assert_eq!(app.names(cx).len(), 3);
}

#[gpui_kit::test]
fn a_failed_import_changes_nothing(cx: &mut TestAppContext) {
    let app = app(cx, &[own_profile("Mine")]);
    let file = app.store.config_dir.join("connections.toml");
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    fs::write(file.join("x"), "").unwrap();
    assert!(app.import(cx, &found(&["A"]), false).is_err());
    assert_eq!(app.names(cx), [own("Mine")]);
    assert_eq!(app.selected(cx).as_deref(), Some("Mine"));
}

#[gpui_kit::test]
fn an_import_into_the_workspace_is_read_back(cx: &mut TestAppContext) {
    let dir = folder(&[own_profile("Theirs")]);
    let app = app(cx, &[own_profile("Mine")]);
    app.open_folder(cx, dir.path());
    assert_eq!(app.import(cx, &found(&["A", "B"]), true), Ok(2));
    let all = [shared("A"), shared("B"), own("Mine"), shared("Theirs")];
    assert_eq!(app.names(cx), all);
    assert_eq!(app.selected(cx).as_deref(), Some("A"));
    assert_eq!(app.profile(cx, "A").color, EnvTag::Prod);
    assert_eq!(app.store.load_connections().profiles.len(), 1);
    app.close_folder(cx);
    app.open_folder(cx, dir.path());
    assert_eq!(app.names(cx), all);
}

#[gpui_kit::test]
fn a_failed_workspace_import_changes_nothing(cx: &mut TestAppContext) {
    let dir = folder(&[own_profile("Theirs")]);
    let app = app(cx, &[]);
    app.open_folder(cx, dir.path());
    let file = dir.path().join(".saveslot/workspace.toml");
    let aside = dir.path().join("aside.toml");
    fs::rename(&file, &aside).unwrap();
    fs::create_dir(&file).unwrap();
    fs::write(file.join("x"), "").unwrap();
    assert!(app.import(cx, &found(&["A"]), true).is_err());
    assert_eq!(app.names(cx), [shared("Theirs")]);
    fs::remove_dir_all(&file).unwrap();
    fs::rename(&aside, &file).unwrap();
    // Nothing of the failed one is left to be written with the next.
    assert_eq!(app.import(cx, &found(&["B"]), true), Ok(1));
    assert_eq!(app.names(cx), [shared("B"), shared("Theirs")]);
}

#[gpui_kit::test]
fn a_list_that_changed_is_judged_again(cx: &mut TestAppContext) {
    let dir = folder(&[]);
    let app = app(cx, &[]);
    app.open_folder(cx, dir.path());
    let found = found(&["A", "B"]);
    // Saved while the preview was open.
    let mut same = found[0].profile.clone();
    same.name = "Same".into();
    app.save(cx, same, None, false).unwrap();
    assert_eq!(app.import(cx, &found, false), Ok(1));
    assert_eq!(app.names(cx), [own("B"), own("Same")]);
    app.close_folder(cx);
    assert!(app.import(cx, &found, true).is_err());
    assert_eq!(app.names(cx), [own("B"), own("Same")]);
}
