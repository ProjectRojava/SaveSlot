//! UI tests on GPUI's headless test harness (`TestAppContext`).

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{AppContext as _, TestAppContext};
use saveslot_core::{ConnectionProfile, EngineKind, Secret, TlsMode};
use saveslot_pg::{DriverRuntime, SessionHandle};
use saveslot_store::{MemorySecretStore, SecretStore as _, Store};

use crate::actions::ToggleTheme;
use crate::app_view::{AppView, Screen};
use crate::keymap_ui_tests::say_yes;
use crate::state::{AppState, Settings};
use crate::theme;

pub(crate) fn setup(cx: &mut TestAppContext) -> Store {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("saveslot-ui-test-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::new(dir.join("cfg"), dir.join("data"));
    let runtime = Arc::new(DriverRuntime::new(2).unwrap());
    let st = store.clone();
    let (db, _) = store.open_db();
    cx.update(|cx| {
        gpui_kit::init(cx);
        // As in `main`. The headless harness has a fixed empty asset source (no way to hand it
        // `assets::Assets`), so drawn icons load nothing here; tests load paths directly.
        theme::install_icon_resolver(cx);
        crate::ui::load_fonts(cx);
        cx.set_global(AppState {
            store: st,
            settings: Settings::default(),
            runtime: runtime.clone(),
            secrets: Arc::new(MemorySecretStore::new()),
            keychain_persistent: false,
            session_secrets: Arc::new(MemorySecretStore::new()),
            db: db.clone(),
            history: Arc::new(store.history(db, 1000)),
            workspace: None,
        });
        crate::op_log::install(&runtime, cx);
        crate::keymap::bind_keys(cx);
    });
    store
}

/// A window with `Root` (required for notifications) around the app view.
pub(crate) fn open(
    cx: &mut TestAppContext,
) -> (gpui_kit::AnyWindowHandle, gpui_kit::Entity<AppView>) {
    let mut view = None;
    let win = cx.add_window(|window, cx| {
        let v = cx.new(|cx| AppView::new(window, cx));
        view = Some(v.clone());
        gpui_kit::component::Root::new(v, window, cx)
    });
    (win.into(), view.unwrap())
}

/// Texts of the labels drawn in the window's last frame whose id an earlier label already has.
///
/// Such a label is missing for screen readers, and GPUI's debug builds panic on it while one is
/// connected. The test window cannot build the accessibility tree (nothing can activate it), so
/// this compares the id paths GPUI Kit records for its own test queries, which the tree's node ids
/// are made from.
pub(crate) fn labels_sharing_an_id(window: &gpui_kit::Window) -> Vec<String> {
    use gpui_kit::base::test_support::{snapshots, texts};
    let labels: std::collections::HashSet<_> = snapshots(window)
        .iter()
        .filter(|e| e.role() == Some(gpui_kit::Role::Label))
        .map(|e| e.path().to_vec())
        .collect();
    let mut seen = std::collections::HashSet::new();
    texts(window)
        .iter()
        .filter(|t| !t.text().is_empty() && labels.contains(t.path()))
        .filter(|t| !seen.insert(t.path().to_vec()))
        .map(|t| t.text().to_owned())
        .collect()
}

/// Fails if two labels of an open window share an id. Only windows around `Root` count: it clears
/// the recorded texts as it renders, so elsewhere they add up over frames.
#[track_caller]
pub(crate) fn assert_labels_have_their_own_ids(cx: &mut TestAppContext) {
    for window in cx.windows() {
        if window.downcast::<gpui_kit::component::Root>().is_none() {
            continue;
        }
        let shared = cx
            .update_window(window, |_, w, _| labels_sharing_an_id(w))
            .unwrap_or_default();
        assert!(
            shared.is_empty(),
            "these labels share their id with another one (see `ui::named_label`): {shared:?}"
        );
    }
}

/// Run the executors until `cond` holds (the driver runtime lives on real threads). What is on
/// screen then must have distinct label ids, so every screen a test waits for is checked.
#[track_caller]
pub(crate) fn wait_for(
    cx: &mut TestAppContext,
    what: &str,
    mut cond: impl FnMut(&mut TestAppContext) -> bool,
) {
    // 15 s: generous on purpose, a loaded CI machine must not turn a slow server into a failure.
    for _ in 0..750 {
        cx.executor().allow_parking();
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
        if cond(cx) {
            assert_labels_have_their_own_ids(cx);
            return;
        }
    }
    panic!("timed out waiting for: {what}");
}

/// A notice slides in from below the window's edge: wait until its button is inside, and can be
/// clicked. Returns where it is then.
pub(crate) fn wait_for_notice(
    cx: &mut TestAppContext,
    window: gpui_kit::AnyWindowHandle,
) -> gpui_kit::Bounds<gpui_kit::Pixels> {
    let mut at = None;
    wait_for(cx, "the notice to slide in", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        let mut vcx = gpui_kit::VisualTestContext::from_window(window, cx);
        vcx.update(|w, _| w.refresh());
        vcx.run_until_parked();
        let height = vcx.update(|w, _| w.viewport_size().height);
        at = vcx
            .debug_bounds("notice-action")
            .filter(|b| b.bottom() <= height);
        at.is_some()
    });
    at.expect("the wait ends only once the notice is inside")
}

fn pg_profile() -> Option<(ConnectionProfile, Option<Secret>)> {
    let url = std::env::var("SAVESLOT_TEST_PG_URL").ok()?;
    let (mut p, pw) = ConnectionProfile::from_url(&url).ok()?;
    p.tls.mode = TlsMode::Prefer;
    p.name = "test pg".into();
    Some((p, pw.map(Secret::new)))
}

/// Proves the GPUI test harness works in CI: dispatching `ToggleTheme` flips the theme.
#[gpui_kit::test]
fn toggle_theme_action_flips_the_theme(cx: &mut TestAppContext) {
    setup(cx);
    let (window, _view) = open(cx);
    cx.update(|cx| theme::set_dark(false, cx));
    assert!(!cx.update(|cx| theme::is_dark(cx)));

    cx.dispatch_action(window, ToggleTheme);
    assert!(cx.update(|cx| theme::is_dark(cx)));
    cx.dispatch_action(window, ToggleTheme);
    assert!(!cx.update(|cx| theme::is_dark(cx)));
}

/// With an explicit Light/Dark setting the toggle is saved, so the next start keeps it; the theme
/// named for each mode is the one loaded, with the app's control radius.
#[gpui_kit::test]
fn toggling_the_theme_is_saved_and_loads_the_named_theme_with_the_control_radius(
    cx: &mut TestAppContext,
) {
    use gpui_kit::component::theme::Theme;
    use saveslot_store::{DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME, ThemeChoice};
    let store = setup(cx);
    let (window, _view) = open(cx);
    cx.update(|cx| theme::set_dark(true, cx));
    let name = |cx: &mut TestAppContext| cx.read(|cx| Theme::global(cx).theme_name().to_string());
    assert_eq!(name(cx), DEFAULT_DARK_THEME);
    assert_eq!(
        cx.read(|cx| f32::from(Theme::global(cx).radius)),
        0.0,
        "the default pixel themes are square"
    );

    cx.dispatch_action(window, ToggleTheme);
    assert_eq!(name(cx), DEFAULT_LIGHT_THEME);
    assert_eq!(
        store.load_settings().settings.general.theme,
        ThemeChoice::Light
    );
    cx.dispatch_action(window, ToggleTheme);
    assert_eq!(
        store.load_settings().settings.general.theme,
        ThemeChoice::Dark
    );
}

/// Folders (CN-1): created, filled through the connection form's folder field, renamed, coloured
/// and deleted from the connection manager, and kept across a restart.
#[gpui_kit::test]
fn folders_group_connections_and_survive_a_restart(cx: &mut TestAppContext) {
    use saveslot_core::folders;
    let store = setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());

    conns.update(cx, |m, cx| {
        for name in ["pg-eu", "pg-us", "loose"] {
            let mut p = ConnectionProfile::new(name);
            p.folder = (name != "loose").then(|| "Prod/EU".to_owned());
            m.save_profile(p, None, false, false, cx).unwrap();
        }
        m.create_folder(None, "Archive", cx).unwrap();
        assert!(
            m.create_folder(None, "Archive", cx).is_err(),
            "no duplicates"
        );
        assert!(
            m.create_folder(None, " / ", cx).is_err(),
            "a name is required"
        );
        m.create_folder(Some("Archive"), "2025", cx).unwrap();
        m.cycle_folder_color("Prod", cx);
    });
    let saved = store.load_connections();
    assert_eq!(
        saved
            .profiles
            .iter()
            .filter(|p| p.folder.as_deref() == Some("Prod/EU"))
            .count(),
        2
    );
    let paths: Vec<_> = saved.folders.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["Archive", "Archive/2025", "Prod"]);
    assert_eq!(saved.folders[2].color, Some(saveslot_core::EnvTag::Dev));

    // Rename moves everything inside, including the folder colour entry.
    conns.update(cx, |m, cx| m.rename_folder("Prod", "Live", cx).unwrap());
    let saved = store.load_connections();
    assert!(
        saved
            .profiles
            .iter()
            .any(|p| p.folder.as_deref() == Some("Live/EU"))
    );
    assert!(saved.folders.iter().any(|f| f.path == "Live"));
    assert!(!saved.folders.iter().any(|f| f.path == "Prod"));

    // Inheritance: an uncoloured profile in Live/EU shows Live's colour.
    assert_eq!(
        folders::effective_color(saveslot_core::EnvTag::None, Some("Live/EU"), &saved.folders),
        saveslot_core::EnvTag::Dev
    );

    // Deleting a folder keeps its connections, moved up a level.
    conns.update(cx, |m, cx| m.delete_folder("Live/EU", cx));
    let saved = store.load_connections();
    assert_eq!(saved.profiles.len(), 3, "nothing is deleted with a folder");
    assert_eq!(
        saved
            .profiles
            .iter()
            .filter(|p| p.folder.as_deref() == Some("Live"))
            .count(),
        2
    );

    // Moving the selected connection, and the actions reach the manager.
    conns.update(cx, |m, cx| {
        m.selected = m.profiles.iter().position(|p| p.name == "loose");
        m.move_selected_to_folder("Archive/2025", cx).unwrap();
        assert!(m.move_selected_to_folder("a/b/c/d/e/f/g/h/i", cx).is_err());
    });
    assert!(
        store
            .load_connections()
            .profiles
            .iter()
            .any(|p| p.name == "loose" && p.folder.as_deref() == Some("Archive/2025"))
    );
    cx.update_window(window, |_, w, cx| {
        w.dispatch_action(Box::new(crate::actions::NewFolder), cx)
    })
    .unwrap();
    assert!(
        cx.update_window(window, |_, w, cx| {
            gpui_kit::component::WindowExt::has_active_dialog(w, cx)
        })
        .unwrap(),
        "New folder asks for a name"
    );
}

#[gpui_kit::test]
fn moving_into_and_out_of_folders_keeps_the_folders(cx: &mut TestAppContext) {
    let store = setup(cx);
    let (_, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    conns.update(cx, |m, cx| {
        let mut p = ConnectionProfile::new("pg");
        p.folder = Some("team/eu".into());
        let id = p.id;
        m.save_profile(p, None, false, false, cx).unwrap();
        m.create_folder(None, "archive", cx).unwrap();
        // The last connection leaves: the folder it was in stays.
        m.move_profile(id, Some("archive".into()), cx);
        // The only sub-folder leaves: its parent stays.
        m.move_folder_into("team/eu", Some("archive"), cx).unwrap();
        m.move_folder_into("archive", Some("archive"), cx).unwrap();
        assert!(
            m.move_folder_into("archive", Some("archive/eu"), cx)
                .is_err()
        );
    });
    let saved = store.load_connections();
    assert_eq!(saved.profiles[0].folder.as_deref(), Some("archive"));
    let paths = saveslot_core::folders::all_paths(&saved.profiles, &saved.folders);
    assert_eq!(
        paths.iter().map(String::as_str).collect::<Vec<_>>(),
        ["archive", "archive/eu", "team"]
    );
}

#[gpui_kit::test]
fn arrow_keys_move_through_the_visible_connections_and_skip_folders(cx: &mut TestAppContext) {
    setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    let selected_name = |cx: &mut TestAppContext| {
        conns.read_with(cx, |m, _| m.selected_profile().map(|p| p.name.clone()))
    };
    conns.update(cx, |m, cx| {
        for (name, folder) in [("a", None), ("b", Some("F")), ("c", None)] {
            let mut p = ConnectionProfile::new(name);
            p.folder = folder.map(str::to_owned);
            m.save_profile(p, None, false, false, cx).unwrap();
        }
    });
    // New profiles go first and root profiles come before folders: c, a, F, b.
    assert_eq!(selected_name(cx).as_deref(), Some("c"));

    let mut seen = Vec::new();
    for _ in 0..3 {
        cx.dispatch_action(window, crate::actions::SelectNextConnection);
        seen.push(selected_name(cx).unwrap_or_default());
    }
    assert_eq!(
        seen,
        ["a", "b", "b"],
        "the folder row is skipped, the end holds"
    );
    cx.dispatch_action(window, crate::actions::SelectPreviousConnection);
    assert_eq!(selected_name(cx).as_deref(), Some("a"));
}

#[gpui_kit::test]
fn saved_profiles_persist_and_the_file_has_no_secrets(cx: &mut TestAppContext) {
    let store = setup(cx);
    let (_window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    let (p, _) =
        ConnectionProfile::from_url("postgresql://al:Sup3rSecret@db.example.com:5432/app").unwrap();
    let id = p.id;
    conns.update(cx, |c, cx| {
        c.save_profile(p, Some(Secret::new("Sup3rSecret")), false, false, cx)
            .unwrap()
    });

    // A fresh load (as after a restart) sees the profile; the file holds no password.
    let loaded = store.load_connections();
    assert_eq!(loaded.profiles.len(), 1);
    assert_eq!(loaded.profiles[0].id, id);
    let text = std::fs::read_to_string(store.config_dir.join("connections.toml")).unwrap();
    assert!(!text.contains("Sup3rSecret"));
    // "Save password" off: the password is kept for this session only, not in the keychain.
    assert!(cx.update(|cx| {
        cx.global::<AppState>()
            .secret_for(&loaded.profiles[0])
            .is_some()
    }));
    assert!(cx.update(|cx| cx.global::<AppState>().secrets.get(id).unwrap().is_none()));

    // Delete keeps the list and secrets consistent.
    conns.update(cx, |c, cx| c.delete_profile(id, cx));
    assert_eq!(store.load_connections().profiles.len(), 0);
    assert!(cx.update(|cx| {
        cx.global::<AppState>()
            .session_secrets
            .get(id)
            .unwrap()
            .is_none()
    }));
}

/// Duplicate opens a prefilled form instead of saving a copy; the list never holds two entries
/// for one target, whether the second comes from Duplicate, New connection or an edit.
#[gpui_kit::test]
fn the_list_never_holds_two_connections_to_the_same_target(cx: &mut TestAppContext) {
    let _store = setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    let (p, _) =
        ConnectionProfile::from_url("postgresql://al:Sup3rSecret@db.example.com:5432/app").unwrap();
    conns.update(cx, |c, cx| {
        c.save_profile(p, Some(Secret::new("Sup3rSecret")), false, false, cx)
            .unwrap()
    });
    let names = |cx: &mut TestAppContext| {
        conns.read_with(cx, |c, _| {
            c.profiles
                .iter()
                .map(|p| p.name.clone())
                .collect::<Vec<_>>()
        })
    };

    // Duplicate saves nothing by itself: it opens a form prefilled with the copy.
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |c, cx| c.duplicate_selected(w, cx))
    })
    .unwrap();
    assert_eq!(names(cx).len(), 1);
    let form = conns.read_with(cx, |m, _| m.form()).expect("form is open");
    let v = form.read_with(cx, |f, cx| f.values(cx));
    assert_eq!(
        (v.name.as_str(), v.database.as_str(), v.password.as_str()),
        ("db.example.com (copy)", "app", "Sup3rSecret"),
        "prefilled, with the saved password"
    );
    assert!(form.read_with(cx, |f, _| f.is_new()));

    // Saving it unchanged is refused, naming the connection it clashes with.
    form.update(cx, |f, cx| f.save(cx));
    assert_eq!(names(cx).len(), 1);
    let error = form
        .read_with(cx, |f, _| f.error.clone())
        .expect("an error");
    assert!(error.contains("db.example.com"), "{error}");
    assert!(conns.read_with(cx, |m, _| m.form().is_some()), "still open");

    // A different database makes it a different connection.
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| {
            let mut v = f.values(cx);
            v.database = "reports".into();
            f.set_values(&v, w, cx);
        })
    })
    .unwrap();
    form.update(cx, |f, cx| f.save(cx));
    assert_eq!(names(cx).len(), 2);

    // Editing a connection into another one's target is refused too.
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |c, cx| c.edit_selected(w, cx))
    })
    .unwrap();
    let form = conns.read_with(cx, |m, _| m.form()).expect("form is open");
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| {
            let mut v = f.values(cx);
            v.database = "app".into();
            f.set_values(&v, w, cx);
        })
    })
    .unwrap();
    form.update(cx, |f, cx| f.save(cx));
    assert!(form.read_with(cx, |f, _| f.error.is_some()));
    assert!(
        conns.read_with(cx, |c, _| c
            .profiles
            .iter()
            .any(|p| p.database == "reports")),
        "the edit was not applied"
    );
}

#[gpui_kit::test]
fn connect_opens_the_main_window_then_survives_loss_and_reconnects(cx: &mut TestAppContext) {
    let Some((profile, pw)) = pg_profile() else {
        eprintln!("SKIP: SAVESLOT_TEST_PG_URL not set");
        return;
    };
    setup(cx);
    let (_window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    conns.update(cx, |c, cx| c.connect_with(profile.clone(), pw.clone(), cx));
    assert!(conns.read_with(cx, |c, _| c.connecting.is_some()));
    wait_for(cx, "main window", |cx| {
        view.read_with(cx, |v, _| matches!(v.screen, Screen::MainWindow))
    });
    assert!(conns.read_with(cx, |c, _| c.connecting.is_none()));

    let ws = view.read_with(cx, |v, _| v.main_window.clone()).unwrap();
    let pc = ws.read_with(cx, |w, _| w.conns.clone());
    assert_eq!(
        pc.read_with(cx, |c, _| c.session.info().engine),
        EngineKind::Postgres
    );
    // The list shows which server the profile reached, not only its driver.
    let seen = cx.update(|cx| {
        cx.global::<AppState>()
            .last_server(profile.id)
            .map(str::to_owned)
    });
    assert!(
        seen.as_deref()
            .is_some_and(|s| s.starts_with("PostgreSQL ")),
        "{seen:?}"
    );

    // Kill our backend from the outside: the banner state must flip within seconds.
    let session = pc.read_with(cx, |c, _| c.session.clone());
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    let rt2 = rt.clone();
    let (kp, kpw) = (profile.clone(), pw.clone());
    rt.spawn(async move {
        let pid = session
            .query("select pg_backend_pid()", 1)
            .await
            .unwrap()
            .rows[0][0]
            .as_str()
            .unwrap()
            .to_owned();
        let other = SessionHandle::connect(&rt2, &kp, kpw).await.unwrap();
        other
            .query(&format!("select pg_terminate_backend({pid})"), 1)
            .await
            .unwrap();
        let _ = tx.send(());
    });
    wait_for(cx, "kill", |_| rx.try_recv().is_ok());
    wait_for(cx, "connection lost", |cx| pc.read_with(cx, |c, _| c.lost));

    // Reconnect re-runs the bootstrap.
    pc.update(cx, |c, cx| c.reconnect(cx));
    wait_for(cx, "reconnected", |cx| {
        pc.read_with(cx, |c, _| !c.lost && !c.reconnecting)
    });
    assert_eq!(
        pc.read_with(cx, |c, _| c.session.info().engine),
        EngineKind::Postgres
    );

    // Disconnect returns to the manager.
    ws.update(cx, |w, cx| w.disconnect_now(cx));
    wait_for(cx, "back on connections", |cx| {
        view.read_with(cx, |v, _| matches!(v.screen, Screen::Connections))
    });
}

#[gpui_kit::test]
fn cancelling_a_connect_drops_the_attempt(cx: &mut TestAppContext) {
    setup(cx);
    let (_window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    // A server that accepts TCP but never answers.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut p = ConnectionProfile::new("silent");
    p.host = "127.0.0.1".into();
    p.port = l.local_addr().unwrap().port();
    p.tls.mode = TlsMode::Disable;
    p.connect_timeout = 30;
    conns.update(cx, |c, cx| c.connect_with(p, None, cx));
    assert!(conns.read_with(cx, |c, _| c.connecting.is_some()));
    conns.update(cx, |c, cx| c.cancel_connect(cx));
    assert!(conns.read_with(cx, |c, _| c.connecting.is_none()));
    cx.run_until_parked();
    assert!(view.read_with(cx, |v, _| matches!(v.screen, Screen::Connections)));
}

#[gpui_kit::test]
fn a_failed_connect_shows_a_classified_error(cx: &mut TestAppContext) {
    setup(cx);
    let (_window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    let mut p = ConnectionProfile::new("closed");
    p.host = "127.0.0.1".into();
    p.port = 1;
    p.tls.mode = TlsMode::Disable;
    conns.update(cx, |c, cx| c.connect_with(p, None, cx));
    wait_for(cx, "failure", |cx| {
        conns.read_with(cx, |c, _| c.failure_title().is_some())
    });
    assert_eq!(
        conns.read_with(cx, |c, _| c.failure_title()).as_deref(),
        Some("Connection refused")
    );
}

/// Pressing Enter in the URL box (a real keystroke, not a direct call) applies the URL even
/// though an ancestor key context binds Enter to `Connect`.
#[gpui_kit::test]
fn pressing_enter_in_the_url_box_fills_the_form(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    let _store = setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |m, cx| m.new_connection(w, cx))
    })
    .unwrap();
    let form = conns.read_with(cx, |m, _| m.form()).expect("form is open");
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| {
            f.focus_url_for_test("postgresql://u:pw@localhost:26257/cas?ssl=disable", w, cx)
        });
        w.render_frame(cx);
    })
    .unwrap();
    cx.simulate_keystrokes(window, "enter");
    let v = form.read_with(cx, |f, cx| f.values(cx));
    assert_eq!(
        (v.host.as_str(), v.port.as_str(), v.database.as_str()),
        ("localhost", "26257", "cas")
    );

    // A URL that cannot be parsed reports next to the URL box and leaves the fields alone.
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| {
            f.paste("cas_owner:pw@localhost:26257/cas", w, cx)
        });
    })
    .unwrap();
    assert!(form.read_with(cx, |f, _| f.url_error_for_test().is_some()));
    assert_eq!(form.read_with(cx, |f, cx| f.values(cx).host), "localhost");
}

/// A pasted URL with no password is saved as a connection that signs in without one, so
/// connecting does not stop to ask.
#[gpui_kit::test]
fn a_connection_pasted_without_a_password_connects_without_asking(cx: &mut TestAppContext) {
    use gpui_kit::component::WindowExt as _;
    let _store = setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |m, cx| m.new_connection(w, cx))
    })
    .unwrap();
    let form = conns.read_with(cx, |m, _| m.form()).expect("form is open");
    // Nothing listens on port 1: the connect itself fails, which is not what is tested.
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| f.paste("mysql://app@127.0.0.1:1/shop", w, cx))
    })
    .unwrap();
    form.update(cx, |f, cx| f.save(cx));
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |m, cx| m.connect_selected(w, cx));
        assert!(!w.has_active_dialog(cx), "no password prompt");
    })
    .unwrap();
    cx.executor().allow_parking();
}

/// Pasting a URL fills the form without Enter; typing one character at a time does not apply it.
#[gpui_kit::test]
fn pasting_a_url_fills_the_form_without_pressing_enter(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    let _store = setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |m, cx| m.new_connection(w, cx))
    })
    .unwrap();
    let form = conns.read_with(cx, |m, _| m.form()).expect("form is open");
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| f.focus_url_for_test("", w, cx));
        w.render_frame(cx);
    })
    .unwrap();
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
        "postgresql://u:pw@localhost:26257/cas?ssl=disable".into(),
    ));
    cx.simulate_keystrokes(window, "secondary-v");
    let v = form.read_with(cx, |f, cx| f.values(cx));
    assert_eq!((v.host.as_str(), v.database.as_str()), ("localhost", "cas"));

    // The URL now shows in place of the box; × brings the empty box back, focused.
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| f.paste_another(w, cx));
        w.render_frame(cx);
    })
    .unwrap();
    // Typed text is applied only on Enter.
    cx.simulate_input(window, "postgresql://u@otherhost/db");
    assert_eq!(form.read_with(cx, |f, cx| f.values(cx).host), "localhost");
    cx.simulate_keystrokes(window, "enter");
    assert_eq!(form.read_with(cx, |f, cx| f.values(cx).host), "otherhost");
}

/// A pasted connection URL that is rejected (here a mistyped `sslmode`) says why at once instead
/// of seeming to do nothing; editing it clears the message.
#[gpui_kit::test]
fn pasting_a_rejected_url_says_why_at_once(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    let _store = setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |m, cx| m.new_connection(w, cx))
    })
    .unwrap();
    let form = conns.read_with(cx, |m, _| m.form()).expect("form is open");
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| f.focus_url_for_test("", w, cx));
        w.render_frame(cx);
    })
    .unwrap();
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
        "postgresql://u:pw@db.example.com:26257/app?sslmode=otp-full".into(),
    ));
    cx.simulate_keystrokes(window, "secondary-v");
    let error = form.read_with(cx, |f, _| f.url_error_for_test().map(str::to_owned));
    assert!(
        error
            .as_deref()
            .is_some_and(|e| e.contains("otp-full") && e.contains("verify-full")),
        "{error:?}"
    );
    assert_eq!(form.read_with(cx, |f, cx| f.values(cx).host), "localhost");
    cx.simulate_keystrokes(window, "backspace");
    assert_eq!(
        form.read_with(cx, |f, _| f.url_error_for_test().map(str::to_owned)),
        None
    );

    // Other pasted text is still left alone without an error.
    cx.simulate_keystrokes(window, "secondary-a backspace");
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
        "not a url at all".into(),
    ));
    cx.simulate_keystrokes(window, "secondary-v");
    assert_eq!(
        form.read_with(cx, |f, _| f.url_error_for_test().map(str::to_owned)),
        None
    );
}

/// Enter in a form field must not connect the profile that is selected in the list behind it.
#[gpui_kit::test]
fn pressing_enter_in_the_url_box_does_not_connect_the_selected_profile(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    let _store = setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    let mut p = ConnectionProfile::new("previous");
    p.host = "127.0.0.1".into();
    p.port = 1;
    p.auth = saveslot_core::AuthMethod::None;
    p.tls.mode = TlsMode::Disable;
    conns.update(cx, |m, _| {
        m.profiles.push(p);
        m.selected = Some(0);
    });
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |m, cx| m.new_connection(w, cx))
    })
    .unwrap();
    let form = conns.read_with(cx, |m, _| m.form()).expect("form is open");
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| {
            f.focus_url_for_test("postgresql://u:pw@localhost:26257/cas?ssl=disable", w, cx)
        });
        w.render_frame(cx);
    })
    .unwrap();
    cx.simulate_keystrokes(window, "enter");
    // The attempt on port 1 would already have failed by now, so look at both outcomes.
    assert!(
        conns.read_with(cx, |c, _| c.connecting.is_none()
            && c.failure_title().is_none()),
        "Enter tried to connect the selected profile"
    );
    assert_eq!(
        form.read_with(cx, |f, cx| f.values(cx).host),
        "localhost",
        "the URL was applied"
    );
}

/// Acceptance 7: pasting a URL fills the form; saving through the form persists the profile and
/// keeps the password out of `connections.toml`.
#[gpui_kit::test]
fn pasting_a_url_fills_the_form_and_saving_persists(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    let store = setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |m, cx| m.new_connection(w, cx))
    })
    .unwrap();
    let form = conns.read_with(cx, |m, _| m.form()).expect("form is open");

    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| {
            f.paste(
                "postgresql://user:pw@host:26257/db?sslmode=verify-full&sslrootcert=/path/ca.crt",
                w,
                cx,
            )
        });
        w.render_frame(cx);
    })
    .unwrap();
    let v = form.read_with(cx, |f, cx| f.values(cx));
    assert_eq!(
        (
            v.user.as_str(),
            v.password.as_str(),
            v.host.as_str(),
            v.port.as_str()
        ),
        ("user", "pw", "host", "26257")
    );
    assert_eq!(
        (v.database.as_str(), v.tls_mode, v.ca_path.as_str()),
        ("db", TlsMode::VerifyFull, "/path/ca.crt")
    );

    // The CA file does not exist, so validation refuses to save.
    form.update(cx, |f, cx| f.save(cx));
    assert!(form.read_with(cx, |f, _| f.error.is_some()));
    assert!(store.load_connections().profiles.is_empty());

    // Fix the TLS mode and save.
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| {
            let mut v = f.values(cx);
            v.tls_mode = TlsMode::Prefer;
            v.ca_path.clear();
            f.set_values(&v, w, cx);
        })
    })
    .unwrap();
    form.update(cx, |f, cx| f.save(cx));
    cx.run_until_parked();
    assert!(conns.read_with(cx, |m, _| m.form().is_none()));
    let saved = store.load_connections().profiles;
    assert_eq!(saved.len(), 1);
    assert_eq!((saved[0].host.as_str(), saved[0].port), ("host", 26257));
    assert!(
        !std::fs::read_to_string(store.config_dir.join("connections.toml"))
            .unwrap()
            .contains("pw\"")
    );
    assert!(
        cx.update(|cx| cx.global::<AppState>().secret_for(&saved[0]))
            .is_some()
    );
}

/// The form opens in a dialog; Escape closes it at once when nothing was typed.
#[gpui_kit::test]
fn escape_closes_an_untouched_connection_form_without_asking(cx: &mut TestAppContext) {
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::test::TestWindowExt as _;
    let _store = setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |m, cx| m.new_connection(w, cx));
        w.render_frame(cx);
    })
    .unwrap();
    assert!(
        cx.update_window(window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
    );
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();
    assert!(conns.read_with(cx, |m, _| m.form().is_none()));
    assert!(
        !cx.update_window(window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
    );
}

/// Escape on a form with edits asks first: "Keep editing" (Escape again) leaves the form as it
/// was, "Discard" (Enter) closes both the question and the form.
#[gpui_kit::test]
fn closing_a_connection_form_with_edits_asks_before_discarding(cx: &mut TestAppContext) {
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::test::TestWindowExt as _;
    let store = setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |m, cx| m.new_connection(w, cx))
    })
    .unwrap();
    let form = conns.read_with(cx, |m, _| m.form()).expect("form is open");
    let frame = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, w, cx| w.render_frame(cx))
            .unwrap()
    };
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| {
            let mut v = f.values(cx);
            v.host = "db.example.com".into();
            f.set_values(&v, w, cx);
        })
    })
    .unwrap();
    assert!(form.read_with(cx, |f, cx| f.is_dirty(cx)));
    frame(cx);

    cx.simulate_keystrokes(window, "escape");
    frame(cx);
    assert!(
        conns.read_with(cx, |m, _| m.form().is_some()),
        "asked first"
    );
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();
    frame(cx);
    assert!(
        conns.read_with(cx, |m, _| m.form().is_some()),
        "kept editing"
    );
    assert_eq!(
        form.read_with(cx, |f, cx| f.values(cx).host),
        "db.example.com"
    );

    cx.simulate_keystrokes(window, "escape");
    frame(cx);
    say_yes(cx, window);
    cx.run_until_parked();
    assert!(conns.read_with(cx, |m, _| m.form().is_none()), "discarded");
    assert!(
        !cx.update_window(window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
    );
    assert!(
        store.load_connections().profiles.is_empty(),
        "nothing saved"
    );
}

/// A pasted URL stays on screen with its password masked, and the fields it filled are marked
/// until they are changed.
#[gpui_kit::test]
fn a_pasted_url_stays_visible_and_marks_the_fields_it_filled(cx: &mut TestAppContext) {
    let _store = setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |m, cx| m.new_connection(w, cx))
    })
    .unwrap();
    let form = conns.read_with(cx, |m, _| m.form()).expect("form is open");
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| {
            f.paste(
                "postgresql://cas_owner:Sup3rSecret@localhost:26258/cas?sslmode=require",
                w,
                cx,
            )
        })
    })
    .unwrap();
    let shown = form.read_with(cx, |f, _| f.pasted_text_for_test()).unwrap();
    assert!(!shown.contains("Sup3rSecret"), "{shown}");
    assert!(shown.starts_with("postgresql://cas_owner:"), "{shown}");
    assert!(
        shown.ends_with("@localhost:26258/cas?sslmode=require"),
        "{shown}"
    );
    assert_eq!(
        form.read_with(cx, |f, cx| f.tinted_fields_for_test(cx)),
        vec!["host", "port", "database", "user", "password", "tls"]
    );
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| {
            let mut v = f.values(cx);
            v.host = "db.internal".into();
            f.set_values(&v, w, cx);
        })
    })
    .unwrap();
    assert!(
        !form
            .read_with(cx, |f, cx| f.tinted_fields_for_test(cx))
            .contains(&"host"),
        "an edited field is no longer marked"
    );
}

/// A SQLite file has no Security or Proxy tab: switching to it from one shows Connection.
#[gpui_kit::test]
fn switching_the_form_to_a_file_leaves_the_server_only_tabs(cx: &mut TestAppContext) {
    use crate::connection_form::FormTab;
    let _store = setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |m, cx| m.new_connection(w, cx))
    })
    .unwrap();
    let form = conns.read_with(cx, |m, _| m.form()).expect("form is open");
    let set_engine = |cx: &mut TestAppContext, engine: EngineKind, tab: Option<FormTab>| {
        cx.update_window(window, |_, w, cx| {
            form.update(cx, |f, cx| {
                if let Some(tab) = tab {
                    f.show_tab_for_test(tab, cx);
                }
                f.set_engine_for_test(engine, w, cx)
            })
        })
        .unwrap();
    };
    set_engine(cx, EngineKind::Postgres, Some(FormTab::Session));
    set_engine(cx, EngineKind::Sqlite, None);
    assert_eq!(
        form.read_with(cx, |f, _| f.tab_for_test()),
        FormTab::Session
    );
    set_engine(cx, EngineKind::Postgres, Some(FormTab::Proxy));
    set_engine(cx, EngineKind::Sqlite, None);
    assert_eq!(
        form.read_with(cx, |f, _| f.tab_for_test()),
        FormTab::Connection
    );
}

/// Every tab of the form names many fields through one helper. Each name needs its own id, or
/// screen readers miss all but the first and debug builds panic when one is connected.
#[gpui_kit::test]
fn every_label_of_the_connection_form_has_its_own_id(cx: &mut TestAppContext) {
    let _store = setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |m, cx| m.new_connection(w, cx))
    })
    .unwrap();
    let form = conns.read_with(cx, |m, _| m.form()).expect("form is open");
    for engine in EngineKind::ALL {
        cx.update_window(window, |_, w, cx| {
            form.update(cx, |f, cx| f.set_engine_for_test(engine, w, cx))
        })
        .unwrap();
        for tab in form.read_with(cx, |f, _| f.tabs_for_test()) {
            form.update(cx, |f, cx| f.show_tab_for_test(tab, cx));
            cx.run_until_parked();
            let labels = cx
                .update_window(window, |_, w, cx| {
                    w.draw(cx).clear(cx);
                    gpui_kit::base::test_support::texts(w).len()
                })
                .unwrap();
            assert!(labels > 0, "{engine:?} {tab:?} drew no text");
            assert_labels_have_their_own_ids(cx);
        }
    }
}

/// Choosing MySQL or MariaDB moves a default port, offers `~/.my.cnf` instead of `~/.pgpass` and
/// leaves out TLS modes the driver cannot do; going back restores the PostgreSQL choices, and a
/// source the other engine lacks falls back to the keychain.
#[gpui_kit::test]
fn the_form_follows_the_engine_choice_for_port_sources_and_tls_modes(cx: &mut TestAppContext) {
    use crate::form_model::{AUTH_SOURCES, MY_CNF_SOURCE};
    let _store = setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |m, cx| m.new_connection(w, cx))
    })
    .unwrap();
    let form = conns.read_with(cx, |m, _| m.form()).expect("form is open");
    let pick = |cx: &mut TestAppContext, engine: EngineKind| {
        cx.update_window(window, |_, w, cx| {
            form.update(cx, |f, cx| f.set_engine_for_test(engine, w, cx))
        })
        .unwrap();
    };
    assert_eq!(form.read_with(cx, |f, cx| f.values(cx).port), "5432");
    pick(cx, EngineKind::MySql);
    let (values, layout) = form.read_with(cx, |f, cx| (f.values(cx), f.layout_for_test()));
    assert_eq!(values.port, "3306");
    assert_eq!(values.engine, EngineKind::MySql);
    assert!(layout.auth_sources.contains(&MY_CNF_SOURCE));
    assert!(!layout.auth_sources.contains(&AUTH_SOURCES[3]));
    assert!(layout.socket_field);
    // verify-ca is not offered, so a form that held it moves to the nearest verifying mode.
    assert!(values.tls_mode != TlsMode::VerifyCa);
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| {
            let mut v = f.values(cx);
            v.auth_source = MY_CNF_SOURCE.into();
            f.set_values(&v, w, cx);
        })
    })
    .unwrap();
    assert_eq!(
        form.read_with(cx, |f, cx| f.values(cx).auth_source),
        MY_CNF_SOURCE
    );
    pick(cx, EngineKind::Postgres);
    let (values, layout) = form.read_with(cx, |f, cx| (f.values(cx), f.layout_for_test()));
    assert_eq!(values.port, "5432");
    assert_eq!(
        values.auth_source, AUTH_SOURCES[0],
        "~/.my.cnf is not a PostgreSQL source"
    );
    assert!(layout.auth_sources.contains(&AUTH_SOURCES[3]));
    assert!(!layout.socket_field);
}

/// Edit opens the form filled from the selected connection, unchanged until something is typed,
/// and Save updates that connection in place.
#[gpui_kit::test]
fn editing_a_connection_updates_it_in_place(cx: &mut TestAppContext) {
    let store = setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    let mut p = ConnectionProfile::new("Reports");
    p.host = "db.example.com".into();
    p.tls.mode = TlsMode::Disable;
    let id = p.id;
    conns.update(cx, |m, cx| {
        m.save_profile(p, None, false, false, cx).unwrap()
    });
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |m, cx| m.edit_selected(w, cx))
    })
    .unwrap();
    let form = conns.read_with(cx, |m, _| m.form()).expect("form is open");
    assert!(!form.read_with(cx, |f, cx| f.is_dirty(cx)));
    assert_eq!(
        form.read_with(cx, |f, cx| f.values(cx).host),
        "db.example.com"
    );
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| {
            let mut v = f.values(cx);
            v.name = "Reports (EU)".into();
            f.set_values(&v, w, cx);
        })
    })
    .unwrap();
    form.update(cx, |f, cx| f.save(cx));
    cx.run_until_parked();
    assert!(conns.read_with(cx, |m, _| m.form().is_none()));
    let saved = store.load_connections().profiles;
    assert_eq!(saved.len(), 1);
    assert_eq!((saved[0].id, saved[0].name.as_str()), (id, "Reports (EU)"));
}

// ---- Phase 2: schema browser ---------------------------------------------------------------

use gpui_kit::{AnyWindowHandle, Entity};
use saveslot_core::{RelationKind, RelationRef};
use saveslot_model::{
    ExplorerRow, Group, NodeKind, ObjectKind, SYSTEM_DATABASES_ID, database_id, group_node_id,
    schema_node_id,
};

use crate::main_window::MainWindow;
use crate::profile_connections::ProfileConnections;
use crate::sidebar::SchemaSidebar;
use crate::tabs::SubView;

pub(crate) fn profile_from(var: &str) -> Option<(ConnectionProfile, Option<Secret>)> {
    let url = std::env::var(var).ok()?;
    let (mut p, pw) = ConnectionProfile::from_url(&url).ok()?;
    p.tls.mode = TlsMode::Prefer;
    p.name = "test".into();
    Some((p, pw.map(Secret::new)))
}

pub(crate) struct Connected {
    pub window: AnyWindowHandle,
    pub view: Entity<AppView>,
    pub ws: Entity<MainWindow>,
    pub sidebar: Entity<SchemaSidebar>,
    pub conns: Entity<ProfileConnections>,
}

pub(crate) fn connect_main_window(cx: &mut TestAppContext, var: &str) -> Option<Connected> {
    connect_main_window_with(cx, var, |_| {})
}

/// Like [`connect_main_window`], with `tweak` applied to the user settings before connecting.
pub(crate) fn connect_main_window_with(
    cx: &mut TestAppContext,
    var: &str,
    tweak: impl FnOnce(&mut saveslot_store::UserSettings),
) -> Option<Connected> {
    let (profile, pw) = profile_from(var)?;
    Some(connect_profile(cx, profile, pw, tweak))
}

/// Connect `profile` (any engine) and wait for the main window.
pub(crate) fn connect_profile(
    cx: &mut TestAppContext,
    profile: ConnectionProfile,
    pw: Option<Secret>,
    tweak: impl FnOnce(&mut saveslot_store::UserSettings),
) -> Connected {
    setup(cx);
    cx.update(|cx| tweak(&mut cx.global_mut::<AppState>().settings.user));
    let (window, view) = open(cx);
    let manager = view.read_with(cx, |v, _| v.connections.clone());
    manager.update(cx, |c, cx| c.connect_with(profile, pw, cx));
    wait_for(cx, "main window", |cx| {
        view.read_with(cx, |v, _| matches!(v.screen, Screen::MainWindow))
    });
    let ws = view.read_with(cx, |v, _| v.main_window.clone().unwrap());
    let sidebar = ws.read_with(cx, |w, _| w.sidebar.clone());
    let conns = ws.read_with(cx, |w, _| w.conns.clone());
    Connected {
        window,
        view,
        ws,
        sidebar,
        conns,
    }
}

pub(crate) fn rows(cx: &mut TestAppContext, c: &Connected) -> Vec<ExplorerRow> {
    c.sidebar.read_with(cx, |s, _| s.rows.as_ref().clone())
}

pub(crate) fn has_label(rows: &[ExplorerRow], l: &str) -> bool {
    rows.iter().any(|r| r.label == l)
}

#[gpui_kit::test]
fn postgres_default_database_expands_to_schema_contents(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    c.sidebar.update(cx, |s, cx| s.set_all_databases(true, cx));
    wait_for(cx, "tables listed", |cx| {
        has_label(&rows(cx, &c), "types_demo")
    });
    let r = rows(cx, &c);
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    assert!(
        r.iter()
            .any(|x| x.id == database_id(&db) && x.expanded == Some(true))
    );
    assert!(r.iter().any(|x| x.id == schema_node_id(&db, "public")));
    // Fixture objects: table, partitioned table (collapsed, partitions nested), view and matview groups.
    assert!(has_label(&r, "Tables") && has_label(&r, "events"));
    let events = r.iter().find(|x| x.label == "events").unwrap();
    assert_eq!(events.kind, NodeKind::Object(ObjectKind::PartitionedTable));
    assert_eq!(events.expanded, Some(false));
    assert!(!has_label(&r, "events_2024"));
    // System objects are folded away.
    assert!(has_label(&r, "System"));
    assert!(!has_label(&r, "pg_catalog") && !has_label(&r, "template1"));
    // Views / materialized views have their own groups; partitions sit under their parent.
    let events_id = events.id.clone();
    c.sidebar.update(cx, |s, cx| {
        s.toggle(&group_node_id(&db, "public", Group::Views), cx);
        s.toggle(&group_node_id(&db, "public", Group::MaterializedViews), cx);
        s.toggle(&events_id, cx);
        s.toggle(&format!("{events_id}/partitions"), cx);
    });
    let r = rows(cx, &c);
    assert!(
        has_label(&r, "types_view")
            && has_label(&r, "types_matview")
            && has_label(&r, "events_2024"),
        "{:?}",
        r.iter().map(|x| &x.id).collect::<Vec<_>>()
    );
}

#[gpui_kit::test]
fn cockroach_hides_internal_schemas_and_system_database(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_CRDB_URL") else {
        return;
    };
    c.sidebar.update(cx, |s, cx| s.set_all_databases(true, cx));
    wait_for(cx, "tables listed", |cx| {
        has_label(&rows(cx, &c), "types_demo")
    });
    let r = rows(cx, &c);
    assert!(has_label(&r, "System"));
    assert!(
        !has_label(&r, "crdb_internal") && !has_label(&r, "system") && !has_label(&r, "pg_catalog")
    );
    // The System folder reveals the system database; "show system objects" the internal schemas.
    c.sidebar.update(cx, |s, cx| {
        s.toggle(SYSTEM_DATABASES_ID, cx);
        s.set_show_system(true, cx);
    });
    wait_for(cx, "system schemas and database", |cx| {
        let r = rows(cx, &c);
        has_label(&r, "crdb_internal") && has_label(&r, "system")
    });
}

#[gpui_kit::test]
fn expanding_a_second_database_opens_a_second_session(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    assert!(
        !has_label(&rows(cx, &c), "saveslot_two"),
        "other databases are opt-in"
    );
    c.sidebar.update(cx, |s, cx| s.set_all_databases(true, cx));
    wait_for(cx, "database list", |cx| {
        has_label(&rows(cx, &c), "saveslot_two")
    });
    assert_eq!(c.conns.read_with(cx, |p, _| p.session_count()), 1);
    c.sidebar
        .update(cx, |s, cx| s.toggle(&database_id("saveslot_two"), cx));
    wait_for(cx, "second session", |cx| {
        c.conns.read_with(cx, |p, _| p.session_count()) == 2
    });
    wait_for(cx, "second model loaded", |cx| {
        rows(cx, &c)
            .iter()
            .any(|r| r.id == schema_node_id("saveslot_two", "public"))
    });
    let primary = c.conns.read_with(cx, |p, _| p.primary_database());
    let mut expect = vec![primary, "saveslot_two".to_owned()];
    expect.sort();
    assert_eq!(c.conns.read_with(cx, |p, _| p.session_databases()), expect);
}

#[gpui_kit::test]
fn filtering_500_tables_is_fast_and_auto_expands(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    wait_for(cx, "many loaded", |cx| {
        c.conns.read_with(cx, |p, _| {
            p.models
                .get(&db)
                .and_then(|m| m.model.as_ref())
                .and_then(|m| m.schema("many"))
                .is_some_and(|s| s.objects.len() >= 502)
        })
    });
    let t = std::time::Instant::now();
    cx.update_window(c.window, |_, w, cx| {
        c.sidebar.update(cx, |s, cx| s.set_filter("ord", w, cx))
    })
    .unwrap();
    let took = t.elapsed();
    eprintln!("filter over 502 tables took {took:?}");
    let budget = if cfg!(debug_assertions) {
        Duration::from_millis(500)
    } else {
        Duration::from_millis(50)
    };
    assert!(took < budget, "{took:?}");
    let r = rows(cx, &c);
    let l: Vec<&str> = r.iter().map(|x| x.label.as_str()).collect();
    assert!(l.contains(&"orders") && l.contains(&"order_items"), "{l:?}");
    assert!(!l.contains(&"tbl_0001"));
    // Matching ancestors were opened without the user expanding them.
    assert!(l.contains(&"many") && l.contains(&"Tables"));
    let o = r.iter().find(|x| x.label == "orders").unwrap();
    assert_eq!(o.highlight, vec![0..3]);
    // Clearing the filter restores the unfiltered tree.
    cx.update_window(c.window, |_, w, cx| {
        c.sidebar.update(cx, |s, cx| s.set_filter("", w, cx))
    })
    .unwrap();
    assert!(!rows(cx, &c).iter().any(|x| x.kind == NodeKind::Hint));
}

#[gpui_kit::test]
fn refresh_and_ddl_events_pick_up_externally_created_tables(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    wait_for(cx, "tables listed", |cx| {
        has_label(&rows(cx, &c), "types_demo")
    });
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    let (profile, pw) = profile_from("SAVESLOT_TEST_PG_URL").unwrap();
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    let run = |cx: &mut TestAppContext, sql: &'static str| {
        let (tx, rx) = std::sync::mpsc::channel();
        let (rt2, p, pw) = (rt.clone(), profile.clone(), pw.clone());
        rt.spawn(async move {
            let s = SessionHandle::connect(&rt2, &p, pw).await.unwrap();
            s.query(sql, 1).await.unwrap();
            let _ = tx.send(());
        });
        wait_for(cx, sql, |_| rx.try_recv().is_ok());
    };
    run(cx, "drop table if exists public.phase2_probe");
    run(cx, "create table public.phase2_probe (a int)");
    // Not visible until refreshed: the cache has no time-based auto-refresh.
    assert!(!has_label(&rows(cx, &c), "phase2_probe"));
    // F5 with the `public` schema selected reloads just that schema.
    c.sidebar.update(cx, |s, cx| {
        s.select(&schema_node_id(&db, "public"), cx);
        s.refresh(cx);
    });
    wait_for(cx, "probe visible", |cx| {
        has_label(&rows(cx, &c), "phase2_probe")
    });

    // DdlExecuted marks the database stale and expanded nodes reload by themselves.
    run(cx, "create table public.phase2_probe2 (a int)");
    c.conns.update(cx, |p, cx| p.ddl_executed(&db, None, cx));
    wait_for(cx, "probe2 visible", |cx| {
        has_label(&rows(cx, &c), "phase2_probe2")
    });
    run(cx, "drop table public.phase2_probe, public.phase2_probe2");
}

#[gpui_kit::test]
fn opening_the_same_relation_twice_focuses_the_existing_tab(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    let r = |n: &str| RelationRef {
        database: db.clone(),
        schema: "public".into(),
        name: n.into(),
        kind: RelationKind::Table,
    };
    let open_rel = |cx: &mut TestAppContext, n: &str, sub| {
        let t = r(n);
        cx.update_window(c.window, |_, w, cx| {
            c.ws.update(cx, |ws, cx| ws.open_relation(t, sub, w, cx))
        })
        .unwrap();
    };
    open_rel(cx, "types_demo", SubView::Data);
    open_rel(cx, "no_pk", SubView::Data);
    open_rel(cx, "types_demo", SubView::Structure);
    let (n, active) = c.ws.read_with(cx, |w, _| (w.tabs.len(), w.active));
    assert_eq!(
        (n, active),
        (2, Some(0)),
        "no duplicate tab; the existing one is focused"
    );
    // Tab state survives switching (same entity), sub-view was updated.
    let sub =
        c.ws.read_with(cx, |w, cx| w.tabs[0].table_view().unwrap().read(cx).sub);
    assert_eq!(sub, SubView::Structure);
    // Reorder, close.
    c.ws.update(cx, |w, cx| w.move_active_tab(1, cx));
    assert_eq!(
        c.ws.read_with(cx, |w, _| (
            w.tabs[1].object().unwrap().name.clone(),
            w.active
        )),
        ("types_demo".to_owned(), Some(1))
    );
    c.ws.update(cx, |w, cx| w.close_active_tab(cx));
    assert_eq!(
        c.ws.read_with(cx, |w, _| (w.tabs.len(), w.active)),
        (1, Some(0))
    );
    c.ws.update(cx, |w, cx| w.close_tab(0, cx));
    assert_eq!(
        c.ws.read_with(cx, |w, _| (w.tabs.len(), w.active)),
        (0, None)
    );
}

#[gpui_kit::test]
fn view_source_opens_a_read_only_tab_for_views_and_tables_and_copy_ddl_fills_the_clipboard(
    cx: &mut TestAppContext,
) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    wait_for(cx, "tables listed", |cx| {
        has_label(&rows(cx, &c), "types_demo")
    });
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    c.sidebar.update(cx, |s, cx| {
        s.toggle(&group_node_id(&db, "public", Group::Views), cx)
    });
    let object = |cx: &mut TestAppContext, label: &str, kind: ObjectKind| {
        let row = rows(cx, &c)
            .into_iter()
            .find(|r| r.label == label)
            .unwrap_or_else(|| panic!("no row {label}"));
        crate::sidebar::ObjectRef {
            database: db.clone(),
            schema: "public".into(),
            name: label.into(),
            kind,
            id: row.object.expect("an object row"),
        }
    };
    let view = object(cx, "types_view", ObjectKind::View);
    let table = object(cx, "types_demo", ObjectKind::Table);
    for (o, expect) in [(view.clone(), "select"), (table, "CREATE TABLE")] {
        c.sidebar.update(cx, |_, cx| {
            cx.emit(crate::sidebar::SidebarEvent::ShowSource(o))
        });
        wait_for(cx, "source text", |cx| {
            c.ws.read_with(cx, |w, cx| {
                w.tabs.last().is_some_and(|t| {
                    matches!(&t.view, crate::main_window::TabView::Source(v)
                        if v.read(cx).text_for_test().is_some_and(|s| s.to_lowercase().contains(&expect.to_lowercase())))
                })
            })
        });
    }
    // Showing the same object again focuses its tab.
    let n = c.ws.read_with(cx, |w, _| w.tabs.len());
    c.sidebar.update(cx, |_, cx| {
        cx.emit(crate::sidebar::SidebarEvent::ShowSource(view.clone()))
    });
    assert_eq!(c.ws.read_with(cx, |w, _| w.tabs.len()), n);

    c.sidebar.update(cx, |_, cx| {
        cx.emit(crate::sidebar::SidebarEvent::CopyDdl(view))
    });
    wait_for(cx, "clipboard", |cx| {
        cx.read_from_clipboard()
            .and_then(|c| c.text())
            .is_some_and(|t| t.to_lowercase().contains("select"))
    });
}

#[gpui_kit::test]
fn a_failed_refresh_keeps_the_old_model_and_other_databases_still_work(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    c.sidebar.update(cx, |s, cx| s.set_all_databases(true, cx));
    wait_for(cx, "database list and model", |cx| {
        has_label(&rows(cx, &c), "saveslot_two") && has_label(&rows(cx, &c), "types_demo")
    });
    // Break the primary database's session: its refresh fails but the model that was there stays
    // (with a notice), and another database has its own session.
    c.conns.update(cx, |p, cx| {
        p.session.close();
        cx.notify();
    });
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    cx.run_until_parked();
    c.conns.update(cx, |p, cx| p.load_model(&db, true, cx));
    wait_for(cx, "refresh error kept beside the old model", |cx| {
        c.conns.read_with(cx, |p, _| {
            p.models.get(&db).is_some_and(|m| m.stale_error.is_some())
        })
    });
    assert!(has_label(&rows(cx, &c), "types_demo"));
    c.sidebar
        .update(cx, |s, cx| s.toggle(&database_id("saveslot_two"), cx));
    wait_for(cx, "other database loads", |cx| {
        rows(cx, &c)
            .iter()
            .any(|r| r.id == schema_node_id("saveslot_two", "public"))
    });
}

/// Phase 10: a SQLite connection made through the form ("New file…" = create mode) is saved with
/// its file in the recent list, opens the main window, and lists the file's tables under `main`.
#[gpui_kit::test]
fn a_new_sqlite_file_connection_opens_the_main_window_and_lists_its_tables(
    cx: &mut TestAppContext,
) {
    use saveslot_core::Capabilities;

    use crate::form_model::FileMode;
    let store = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("phase10_app.sqlite");
    let (window, view) = open(cx);
    let manager = view.read_with(cx, |v, _| v.connections.clone());
    cx.update_window(window, |_, w, cx| {
        manager.update(cx, |m, cx| m.new_connection(w, cx))
    })
    .unwrap();
    let form = manager
        .read_with(cx, |m, _| m.form())
        .expect("form is open");
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| {
            let mut v = f.values(cx);
            v.engine = EngineKind::Sqlite;
            v.file_path = file.to_string_lossy().into_owned();
            v.open_mode = FileMode::Create;
            f.set_values(&v, w, cx);
        })
    })
    .unwrap();
    form.update(cx, |f, cx| f.save(cx));
    cx.run_until_parked();
    let saved = store.load_connections().profiles;
    assert_eq!(
        saved.len(),
        1,
        "{:?}",
        form.read_with(cx, |f, _| f.error.clone())
    );
    assert_eq!(saved[0].engine, EngineKind::Sqlite);
    assert_eq!(saved[0].name, "phase10_app.sqlite");
    assert_eq!(
        cx.update(|cx| cx.global::<AppState>().settings.state.recent_files.clone()),
        vec![file.clone()]
    );

    cx.update_window(window, |_, w, cx| {
        manager.update(cx, |m, cx| m.connect_selected(w, cx))
    })
    .unwrap();
    wait_for(cx, "main window", |cx| {
        view.read_with(cx, |v, _| matches!(v.screen, Screen::MainWindow))
    });
    assert!(file.is_file(), "create mode made the file");
    let ws = view.read_with(cx, |v, _| v.main_window.clone().unwrap());
    let c = Connected {
        window,
        view,
        sidebar: ws.read_with(cx, |w, _| w.sidebar.clone()),
        conns: ws.read_with(cx, |w, _| w.conns.clone()),
        ws,
    };
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    assert!(
        session
            .info()
            .capabilities
            .contains(Capabilities::LOCAL_FILE)
    );

    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = done.clone();
    cx.background_executor
        .spawn(async move {
            let r = session
                .execute(
                    "CREATE TABLE phase10_items (id INTEGER PRIMARY KEY, name TEXT)",
                    saveslot_core::ExecOptions::default(),
                )
                .await;
            assert!(r.is_ok());
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        })
        .detach();
    wait_for(cx, "table created", |_| {
        done.load(std::sync::atomic::Ordering::SeqCst)
    });
    c.sidebar.update(cx, |s, cx| s.refresh(cx));
    wait_for(cx, "table listed", |cx| {
        has_label(&rows(cx, &c), "phase10_items")
    });
    assert!(has_label(&rows(cx, &c), "main"));
}

/// Phase 19: "In memory" is offered for DuckDB only, and leaves with it.
#[gpui_kit::test]
fn the_duckdb_form_offers_in_memory_and_drops_it_for_sqlite(cx: &mut TestAppContext) {
    use crate::form_model::FileMode;
    let _store = setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |m, cx| m.new_connection(w, cx))
    })
    .unwrap();
    let form = conns.read_with(cx, |m, _| m.form()).expect("form is open");
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| {
            f.set_engine_for_test(EngineKind::DuckDb, w, cx);
            let mut v = f.values(cx);
            v.open_mode = FileMode::Memory;
            f.set_values(&v, w, cx);
        })
    })
    .unwrap();
    let mode = |cx: &mut TestAppContext| form.read_with(cx, |f, cx| f.values(cx).open_mode);
    assert_eq!(mode(cx), FileMode::Memory);
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| f.set_engine_for_test(EngineKind::Sqlite, w, cx))
    })
    .unwrap();
    assert_eq!(mode(cx), FileMode::ReadWrite);
}

/// The end of a long connection error often says what to do, so it must not be cut off.
#[gpui_kit::test]
fn a_long_connection_error_wraps_inside_the_window(cx: &mut TestAppContext) {
    let _store = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    // Not a database, and the error repeats its path. The folder keeps the whole path within what
    // Windows allows, and does not end in a space, which Windows drops.
    let folder = "a long folder name ".repeat(9);
    let folder = dir.path().join(folder.trim_end());
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("phase19.sqlite");
    std::fs::write(&file, "not a database ".repeat(1000)).unwrap();
    let (window, view) = open(cx);
    let manager = view.read_with(cx, |v, _| v.connections.clone());
    cx.update_window(window, |_, w, cx| {
        manager.update(cx, |m, cx| m.new_connection(w, cx))
    })
    .unwrap();
    let form = manager
        .read_with(cx, |m, _| m.form())
        .expect("form is open");
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| {
            f.set_engine_for_test(EngineKind::Sqlite, w, cx);
            let mut v = f.values(cx);
            v.file_path = file.to_string_lossy().into_owned();
            f.set_values(&v, w, cx);
        })
    })
    .unwrap();
    form.update(cx, |f, cx| f.save(cx));
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        manager.update(cx, |m, cx| m.connect_selected(w, cx))
    })
    .unwrap();
    wait_for(cx, "the refusal", |cx| {
        manager.read_with(cx, |m, _| m.failure_title().is_some())
    });
    manager.update(cx, |m, cx| m.show_failure_details_for_test(cx));
    let mut vcx = gpui_kit::VisualTestContext::from_window(window, cx);
    vcx.update(|w, _| w.refresh());
    vcx.run_until_parked();
    let details = vcx
        .debug_bounds("failure-details")
        .expect("the details are drawn");
    let width = vcx.update(|w, _| w.viewport_size().width);
    assert!(details.right() <= width, "{details:?} in {width:?}");
}

/// The status bar says "Local file" for a database file. In memory there is none to speak of.
#[gpui_kit::test]
fn a_database_in_memory_is_not_called_a_local_file(cx: &mut TestAppContext) {
    use crate::form_model::FileMode;
    let _store = setup(cx);
    let (window, view) = open(cx);
    let manager = view.read_with(cx, |v, _| v.connections.clone());
    cx.update_window(window, |_, w, cx| {
        manager.update(cx, |m, cx| m.new_connection(w, cx))
    })
    .unwrap();
    let form = manager
        .read_with(cx, |m, _| m.form())
        .expect("form is open");
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| {
            f.set_engine_for_test(EngineKind::DuckDb, w, cx);
            let mut v = f.values(cx);
            v.open_mode = FileMode::Memory;
            f.set_values(&v, w, cx);
        })
    })
    .unwrap();
    form.update(cx, |f, cx| f.save(cx));
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        manager.update(cx, |m, cx| m.connect_selected(w, cx))
    })
    .unwrap();
    wait_for(cx, "main window", |cx| {
        view.read_with(cx, |v, _| matches!(v.screen, Screen::MainWindow))
    });
    let mut vcx = gpui_kit::VisualTestContext::from_window(window, cx);
    vcx.update(|w, _| w.refresh());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("status-health").is_none());
}

/// Phase 19: a DuckDB file made through the form is browsed, a cell is edited and applied, and the
/// file holds the new value.
#[gpui_kit::test]
fn a_duckdb_file_made_in_the_form_is_edited_and_applied(cx: &mut TestAppContext) {
    use std::sync::atomic::{AtomicBool, Ordering};

    use crate::form_model::FileMode;
    use saveslot_core::CellInput;
    let store = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("phase19_app.duckdb");
    let (window, view) = open(cx);
    let manager = view.read_with(cx, |v, _| v.connections.clone());
    cx.update_window(window, |_, w, cx| {
        manager.update(cx, |m, cx| m.new_connection(w, cx))
    })
    .unwrap();
    let form = manager
        .read_with(cx, |m, _| m.form())
        .expect("form is open");
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| {
            f.set_engine_for_test(EngineKind::DuckDb, w, cx);
            let mut v = f.values(cx);
            v.file_path = file.to_string_lossy().into_owned();
            v.open_mode = FileMode::Create;
            f.set_values(&v, w, cx);
        })
    })
    .unwrap();
    form.update(cx, |f, cx| f.save(cx));
    cx.run_until_parked();
    let saved = store.load_connections().profiles;
    assert_eq!(
        saved.len(),
        1,
        "{:?}",
        form.read_with(cx, |f, _| f.error.clone())
    );
    assert_eq!(saved[0].engine, EngineKind::DuckDb);
    assert_eq!(
        cx.update(|cx| cx.global::<AppState>().settings.state.recent_files.clone()),
        vec![file.clone()]
    );

    cx.update_window(window, |_, w, cx| {
        manager.update(cx, |m, cx| m.connect_selected(w, cx))
    })
    .unwrap();
    wait_for(cx, "main window", |cx| {
        view.read_with(cx, |v, _| matches!(v.screen, Screen::MainWindow))
    });
    assert!(file.is_file(), "create mode made the file");
    let ws = view.read_with(cx, |v, _| v.main_window.clone().unwrap());
    let sidebar = ws.read_with(cx, |w, _| w.sidebar.clone());
    let conns = ws.read_with(cx, |w, _| w.conns.clone());
    let c = Connected {
        window,
        view,
        sidebar,
        conns,
        ws,
    };
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    let done = Arc::new(AtomicBool::new(false));
    let (flag, running) = (done.clone(), session.clone());
    cx.background_executor
        .spawn(async move {
            for sql in [
                "CREATE TABLE phase19_items (id INTEGER PRIMARY KEY, name VARCHAR)",
                "INSERT INTO phase19_items VALUES (1, 'one'), (2, 'two')",
            ] {
                let r = running
                    .execute(sql, saveslot_core::ExecOptions::default())
                    .await;
                assert!(r.is_ok(), "{sql}");
            }
            flag.store(true, Ordering::SeqCst);
        })
        .detach();
    wait_for(cx, "table created", |_| done.load(Ordering::SeqCst));
    c.sidebar.update(cx, |s, cx| s.refresh(cx));
    wait_for(cx, "table listed", |cx| {
        has_label(&rows(cx, &c), "phase19_items")
    });

    let target = saveslot_core::RelationRef {
        database: c.conns.read_with(cx, |p, _| p.primary_database()),
        schema: "main".into(),
        name: "phase19_items".into(),
        kind: saveslot_core::RelationKind::Table,
    };
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| {
            ws.open_relation(target, crate::tabs::SubView::Data, w, cx)
        })
    })
    .unwrap();
    let data = c.ws.read_with(cx, |w, cx| {
        w.tabs
            .last()
            .unwrap()
            .table_view()
            .unwrap()
            .read(cx)
            .data
            .clone()
    });
    wait_for(cx, "ready", |cx| data.read_with(cx, |d, _| d.is_ready()));
    let table = data.read_with(cx, |d, _| d.table_for_test().unwrap());
    wait_for(cx, "described", |cx| {
        table.read_with(cx, |t, _| t.delegate().description().is_some())
    });
    table.update(cx, |t, _| {
        t.delegate_mut()
            .set_input(0, 1, CellInput::Value("uno".into()))
            .expect("the cell is editable")
    });
    let plan = data.read_with(cx, |d, cx| d.plan(cx)).expect("a plan");
    cx.update_window(c.window, |_, w, cx| {
        data.update(cx, |d, cx| d.apply(plan, w, cx))
    })
    .unwrap();
    wait_for(cx, "applied", |cx| !data.read_with(cx, |d, _| d.applying()));

    let (tx, rx) = std::sync::mpsc::channel();
    cx.background_executor
        .spawn(async move {
            let sql = "SELECT name FROM phase19_items WHERE id = 1";
            let read = session.query_params(sql, vec![]).await.expect("read back");
            let _ = tx.send(read.rows[0][0].as_str().map(str::to_owned));
        })
        .detach();
    let mut read = None;
    wait_for(cx, "read back", |_| {
        read = rx.try_recv().ok();
        read.is_some()
    });
    assert_eq!(read, Some(Some("uno".to_owned())));
}

#[gpui_kit::test]
fn the_folder_field_offers_existing_folders(cx: &mut TestAppContext) {
    setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    conns.update(cx, |m, cx| {
        let mut p = ConnectionProfile::new("pg-eu");
        p.folder = Some("Prod/EU".into());
        m.save_profile(p, None, false, false, cx).unwrap();
        m.create_folder(None, "Archive", cx).unwrap();
    });
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |c, cx| c.new_connection(w, cx))
    })
    .unwrap();
    let form = conns.read_with(cx, |m, _| m.form()).expect("form is open");
    let suggestions = |cx: &mut TestAppContext, q: &'static str| {
        cx.update_window(window, |_, w, cx| {
            form.update(cx, |f, cx| f.folder_suggestions_for_test(q, w, cx))
        })
        .unwrap()
    };
    // Declared folders, folders named by profiles, and their parents.
    assert_eq!(suggestions(cx, ""), ["Archive", "Prod", "Prod/EU"]);
    assert_eq!(suggestions(cx, "eu"), ["Prod/EU"]);
    cx.update_window(window, |_, w, cx| {
        form.update(cx, |f, cx| f.pick_folder_for_test("pro", 1, w, cx))
    })
    .unwrap();
    assert_eq!(form.read_with(cx, |f, cx| f.folder_for_test(cx)), "Prod/EU");
}

#[gpui_kit::test]
fn the_round_trip_to_the_server_is_measured_after_connecting(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    wait_for(cx, "latency measured", |cx| {
        c.conns.read_with(cx, |p, _| p.latency.is_some())
    });
}

#[gpui_kit::test]
fn a_local_file_has_no_round_trip_to_measure(cx: &mut TestAppContext) {
    use saveslot_core::{SqliteOpenMode, SqliteSettings};
    let dir = tempfile::tempdir().unwrap();
    let profile = ConnectionProfile::sqlite(
        "status bar",
        SqliteSettings {
            path: dir.path().join("status.sqlite"),
            open_mode: SqliteOpenMode::Create,
            journal_mode: Default::default(),
            foreign_keys: true,
        },
    );
    let c = connect_profile(cx, profile, None, |_| {});
    c.conns.update(cx, |p, cx| p.check_latency(cx));
    cx.run_until_parked();
    assert_eq!(c.conns.read_with(cx, |p, _| p.latency), None);
}

#[gpui_kit::test]
fn the_status_bar_samples_saveslots_own_memory_once_connected(cx: &mut TestAppContext) {
    use saveslot_core::{SqliteOpenMode, SqliteSettings};
    let dir = tempfile::tempdir().unwrap();
    let profile = ConnectionProfile::sqlite(
        "resources",
        SqliteSettings {
            path: dir.path().join("resources.sqlite"),
            open_mode: SqliteOpenMode::Create,
            journal_mode: Default::default(),
            foreign_keys: true,
        },
    );
    let _c = connect_profile(cx, profile, None, |_| {});
    wait_for(cx, "a resource sample", |cx| {
        cx.update(|cx| {
            crate::resources::ResourceMonitor::global(cx)
                .read(cx)
                .usage_for_test()
                .is_some_and(|u| u.memory > 0)
        })
    });
}

#[gpui_kit::test]
fn the_splash_plays_then_gives_way_to_the_connections(cx: &mut TestAppContext) {
    setup(cx);
    let (window, view) = open(cx);
    cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| v.show_splash(w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    assert!(view.read_with(cx, |v, _| v.on_splash_for_test()));
    // Still there just before five seconds are up, gone just after.
    cx.executor().advance_clock(Duration::from_millis(4900));
    cx.run_until_parked();
    assert!(view.read_with(cx, |v, _| v.on_splash_for_test()));
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    assert!(!view.read_with(cx, |v, _| v.on_splash_for_test()));
}

#[gpui_kit::test]
fn any_key_skips_the_splash(cx: &mut TestAppContext) {
    setup(cx);
    let (window, view) = open(cx);
    cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| v.show_splash(w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    assert!(view.read_with(cx, |v, _| v.on_splash_for_test()));
    cx.simulate_keystrokes(window, "space");
    cx.run_until_parked();
    assert!(!view.read_with(cx, |v, _| v.on_splash_for_test()));
}

/// MySQL and MariaDB show the server as the one database of the tree; a session opened from that
/// node must still connect (there is no database called after the node).
#[gpui_kit::test]
fn the_mysql_server_node_expands_to_its_databases(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_MYSQL_URL", "SAVESLOT_TEST_MARIADB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        let database = c.conns.read_with(cx, |p, _| p.profile.database.clone());
        wait_for(cx, "databases listed", |cx| {
            let r = rows(cx, &c);
            has_label(&r, &database) || r.iter().any(|x| matches!(x.kind, NodeKind::Error { .. }))
        });
        let r = rows(cx, &c);
        assert!(has_label(&r, &database), "{var}: {r:?}");
    }
}

/// Here rather than beside the icons: only tests and the form may name engines (`check-deps.sh`).
#[test]
fn every_engine_has_its_own_icon_in_both_styles() {
    use crate::assets::{Assets, pixel_icon_path};
    use crate::engine_icon::{LAYERS, layers};
    use gpui_kit::AssetSource as _;

    let mut drawings = std::collections::BTreeSet::new();
    for engine in saveslot_core::EngineKind::ALL {
        assert!(layers(engine).next().is_some(), "{engine:?} has no icon");
        for layer in layers(engine) {
            let line = layer.path();
            let pixel = pixel_icon_path(&line).expect("an icon path");
            assert!(!pixel.contains("missing"), "{line} has no pixel drawing");
            for path in [line, pixel] {
                let Ok(Some(bytes)) = Assets.load(&path) else {
                    panic!("{path} does not load");
                };
                assert!(
                    drawings.insert(bytes.into_owned()),
                    "{path} repeats another drawing"
                );
            }
        }
    }
    assert_eq!(drawings.len(), LAYERS.len() * 2, "every drawing is used");
}

/// Role and name of everything a screen reader is told about in `window`'s last frame.
fn announced(
    cx: &mut TestAppContext,
    window: gpui_kit::AnyWindowHandle,
) -> Vec<(Option<gpui_kit::Role>, String)> {
    cx.update_window(window, |_, w, cx| {
        gpui_kit::test::TestWindowExt::render_frame(w, cx);
        gpui_kit::base::test_support::snapshots(w)
            .into_iter()
            .filter_map(|e| Some((e.role(), e.label()?.to_string())))
            .collect()
    })
    .unwrap()
}

#[gpui_kit::test]
fn the_connections_in_the_list_are_named_to_screen_readers(cx: &mut TestAppContext) {
    let _store = setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    conns.update(cx, |m, cx| {
        m.profiles.push(ConnectionProfile::new("Shop database"));
        let mut filed = ConnectionProfile::new("Filed");
        filed.folder = Some("Work".into());
        m.profiles.push(filed);
        cx.notify();
    });
    let heard = announced(cx, window);
    assert!(
        heard.iter().any(|(role, name)| {
            *role == Some(gpui_kit::Role::ListItem) && name.starts_with("Shop database")
        }),
        "{heard:?}"
    );
    assert!(
        heard.iter().any(|(_, name)| name == "Folder Work"),
        "{heard:?}"
    );
}

#[gpui_kit::test]
fn the_fields_of_the_connection_form_are_named_by_their_labels(cx: &mut TestAppContext) {
    let _store = setup(cx);
    let (window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |m, cx| m.new_connection(w, cx))
    })
    .unwrap();
    let heard = announced(cx, window);
    for field in ["Name", "Host", "Port", "Database", "User", "Password"] {
        assert!(
            heard.iter().any(|(_, name)| name == field),
            "{field} in {heard:?}"
        );
    }
}

#[gpui_kit::test]
fn quitting_leaves_nothing_behind_in_the_write_ahead_log(cx: &mut TestAppContext) {
    let store = setup(cx);
    // The logs folder is in the data folder, which holds the database.
    let data = store.log_dir().parent().unwrap().to_owned();
    let log = data.join("saveslot.db-wal");
    cx.update(|cx| {
        let state = cx.global::<AppState>();
        state.db.kv_set("layout", "a").unwrap();
        assert!(std::fs::metadata(&log).is_ok_and(|m| m.len() > 0));
        state.shut_down();
    });
    assert_eq!(std::fs::metadata(&log).map_or(0, |m| m.len()), 0);
}
