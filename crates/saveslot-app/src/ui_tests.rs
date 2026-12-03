//! UI tests on GPUI's headless test harness (`TestAppContext`).

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{AppContext as _, TestAppContext};
use saveslot_core::{ConnectionProfile, Secret, ServerFlavor, TlsMode};
use saveslot_pg::{DriverRuntime, SessionHandle};
use saveslot_store::{MemorySecretStore, SecretStore as _, Store};

use crate::actions::ToggleTheme;
use crate::app_view::{AppView, Screen};
use crate::state::{AppState, Settings};
use crate::theme;

fn setup(cx: &mut TestAppContext) -> Store {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("saveslot-ui-test-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::new(dir.join("cfg"), dir.join("data"));
    let runtime = Arc::new(DriverRuntime::new(2).unwrap());
    let session = SessionHandle::fake(&runtime);
    let st = store.clone();
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(AppState {
            store: st,
            settings: Settings::default(),
            runtime,
            demo_session: session,
            secrets: Arc::new(MemorySecretStore::new()),
            keychain_persistent: false,
            session_secrets: Arc::new(MemorySecretStore::new()),
        });
    });
    store
}

/// A window with `Root` (required for notifications) around the app view.
fn open(cx: &mut TestAppContext) -> (gpui_kit::AnyWindowHandle, gpui_kit::Entity<AppView>) {
    let mut view = None;
    let win = cx.add_window(|window, cx| {
        let v = cx.new(|cx| AppView::new(window, cx));
        view = Some(v.clone());
        gpui_kit::component::Root::new(v, window, cx)
    });
    (win.into(), view.unwrap())
}

/// Run the executors until `cond` holds (the driver runtime lives on real threads).
fn wait_for(
    cx: &mut TestAppContext,
    what: &str,
    mut cond: impl FnMut(&mut TestAppContext) -> bool,
) {
    for _ in 0..250 {
        cx.executor().allow_parking();
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
        if cond(cx) {
            return;
        }
    }
    panic!("timed out waiting for: {what}");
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

/// Design §6.1: the async demo awaits a driver-runtime actor and updates via WeakEntity.
#[gpui_kit::test]
fn async_demo_completes_through_driver_runtime(cx: &mut TestAppContext) {
    setup(cx);
    let (_window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    conns.update(cx, |c, cx| c.run_async_demo(cx));
    assert_eq!(
        conns.read_with(cx, |c, _| c.demo_status.clone()),
        "running…"
    );
    wait_for(cx, "async demo", |cx| {
        conns.read_with(cx, |c, _| c.demo_status.starts_with("done"))
    });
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
        c.save_profile(p, Some(Secret::new("Sup3rSecret")), false, cx)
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

    // Duplicate + delete keep the list and secrets consistent.
    conns.update(cx, |c, cx| c.duplicate_selected(cx));
    assert_eq!(conns.read_with(cx, |c, _| c.profiles.len()), 2);
    conns.update(cx, |c, cx| c.delete_profile(id, cx));
    assert_eq!(store.load_connections().profiles.len(), 1);
    assert!(cx.update(|cx| {
        cx.global::<AppState>()
            .session_secrets
            .get(id)
            .unwrap()
            .is_none()
    }));
}

#[gpui_kit::test]
fn connect_opens_the_workspace_then_survives_loss_and_reconnects(cx: &mut TestAppContext) {
    let Some((profile, pw)) = pg_profile() else {
        eprintln!("SKIP: SAVESLOT_TEST_PG_URL not set");
        return;
    };
    setup(cx);
    let (_window, view) = open(cx);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    conns.update(cx, |c, cx| c.connect_with(profile.clone(), pw.clone(), cx));
    assert!(conns.read_with(cx, |c, _| c.connecting.is_some()));
    wait_for(cx, "workspace", |cx| {
        view.read_with(cx, |v, _| matches!(v.screen, Screen::Workspace))
    });
    assert!(conns.read_with(cx, |c, _| c.connecting.is_none()));

    let ws = view.read_with(cx, |v, _| v.workspace.clone()).unwrap();
    let pc = ws.read_with(cx, |w, _| w.conns.clone());
    assert_eq!(
        pc.read_with(cx, |c, _| c.session.info().flavor),
        ServerFlavor::Postgres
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
        pc.read_with(cx, |c, _| c.session.info().flavor),
        ServerFlavor::Postgres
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
