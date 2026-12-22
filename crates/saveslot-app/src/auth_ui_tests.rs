//! Phase 9 UI tests: password sources end to end, and that no file SaveSlot writes holds the password.

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext};
use saveslot_core::{AuthSource, ConnectionProfile};

#[cfg(unix)]
use crate::app_view::Screen;
#[cfg(unix)]
use crate::ui_tests::wait_for;
use crate::ui_tests::{open, profile_from, setup};

#[cfg(unix)]
const CANARY: &str = "Zx9-Leak-Canary-pw";

/// A command that prints the canary without containing it, so finding it in a file means the
/// *output* was written, not the command line.
#[cfg(unix)]
fn echo_canary() -> AuthSource {
    AuthSource::Command {
        program: "sh".into(),
        args: vec!["-c".into(), "a=Zx9-Leak-; b=Canary-pw; echo $a$b".into()],
    }
}

/// A profile for the (password-less) CockroachDB dev server whose password comes from `source`.
fn profile_with(source: AuthSource) -> Option<ConnectionProfile> {
    let (mut p, _) = profile_from("SAVESLOT_TEST_CRDB_URL")?;
    p.auth = saveslot_core::AuthMethod::Password;
    p.auth_source = source;
    Some(p)
}

#[cfg(unix)]
fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_password_command_connects_and_the_password_is_written_nowhere(cx: &mut TestAppContext) {
    let Some(profile) = profile_with(echo_canary()) else {
        return;
    };
    let store = setup(cx);
    let (window, view) = open(cx);
    let manager = view.read_with(cx, |v, _| v.connections.clone());
    manager.update(cx, |m, _| {
        m.profiles = vec![profile.clone()];
        m.selected = Some(0);
    });
    store
        .save_connections(std::slice::from_ref(&profile), &[])
        .unwrap();
    cx.update_window(window, |_, w, cx| {
        manager.update(cx, |m, cx| m.connect_selected(w, cx))
    })
    .unwrap();
    wait_for(cx, "main window", |cx| {
        view.read_with(cx, |v, _| matches!(v.screen, Screen::MainWindow))
            || manager.read_with(cx, |m, _| m.failure_title().is_some())
    });
    assert!(
        view.read_with(cx, |v, _| matches!(v.screen, Screen::MainWindow)),
        "{}",
        manager.read_with(cx, |m, _| m.failure_details_for_test())
    );
    let used = view
        .read_with(cx, |v, cx| {
            let ws = v.main_window.clone().unwrap();
            let conns = ws.read(cx).conns.clone();
            conns.read(cx).connection_params("x").1
        })
        .expect("the command's output was used as the password");
    assert_eq!(used.expose(), CANARY);

    // Run something so history and the database file exist, then search every file for the password.
    let h = cx.read(|cx| cx.global::<crate::state::AppState>().history.clone());
    h.append(saveslot_store::HistoryEntry {
        ts: 1,
        profile_id: profile.id.to_string(),
        database: "x".into(),
        sql: "select 1".into(),
        duration_ms: 1,
        outcome: "ok".into(),
        rows: Some(1),
        truncated: false,
    })
    .unwrap();
    cx.read(|cx| cx.global::<crate::state::AppState>().flush());
    let mut files = Vec::new();
    walk(store.config_dir.parent().unwrap(), &mut files);
    assert!(
        files.iter().any(|f| f.ends_with("connections.toml")),
        "{files:?}"
    );
    for f in files {
        let bytes = std::fs::read(&f).unwrap();
        assert!(
            !bytes.windows(CANARY.len()).any(|w| w == CANARY.as_bytes()),
            "the password is in {}",
            f.display()
        );
    }
    // The saved profile keeps the command (a reference), not its output.
    let saved = store.load_connections().profiles;
    assert_eq!(saved[0].auth_source, echo_canary());
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_failing_password_command_says_so_and_does_not_connect(cx: &mut TestAppContext) {
    let Some(profile) = profile_with(AuthSource::Command {
        program: "sh".into(),
        args: vec!["-c".into(), format!("echo {CANARY}; exit 4")],
    }) else {
        return;
    };
    setup(cx);
    let (window, view) = open(cx);
    let manager = view.read_with(cx, |v, _| v.connections.clone());
    manager.update(cx, |m, _| {
        m.profiles = vec![profile];
        m.selected = Some(0);
    });
    cx.update_window(window, |_, w, cx| {
        manager.update(cx, |m, cx| m.connect_selected(w, cx))
    })
    .unwrap();
    wait_for(cx, "failure shown", |cx| {
        manager.read_with(cx, |m, _| m.failure_title().is_some())
    });
    assert_eq!(
        manager.read_with(cx, |m, _| m.failure_title()).unwrap(),
        "Could not get the password"
    );
    assert!(manager.read_with(cx, |m, _| m.connecting.is_none()));
    assert!(view.read_with(cx, |v, _| matches!(v.screen, Screen::Connections)));
    let details = manager.read_with(cx, |m, _| m.failure_details_for_test());
    assert!(
        !details.contains(CANARY),
        "the command's output must not be shown: {details}"
    );
}

#[gpui_kit::test]
fn ask_every_time_prompts_and_remembers_nothing(cx: &mut TestAppContext) {
    let Some(profile) = profile_with(AuthSource::AskEveryTime) else {
        return;
    };
    setup(cx);
    let (window, view) = open(cx);
    let manager = view.read_with(cx, |v, _| v.connections.clone());
    let id = profile.id;
    manager.update(cx, |m, _| {
        m.profiles = vec![profile];
        m.selected = Some(0);
    });
    // Even with a remembered password, this source asks.
    cx.update(|cx| {
        cx.global::<crate::state::AppState>().store_secret(
            id,
            &saveslot_core::Secret::new("old"),
            false,
        )
    });
    cx.update_window(window, |_, w, cx| {
        manager.update(cx, |m, cx| m.connect_selected(w, cx))
    })
    .unwrap();
    assert!(
        cx.update_window(window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap(),
        "a password prompt opens"
    );
    assert!(
        manager.read_with(cx, |m, _| m.connecting.is_none()),
        "nothing connects until the user answers"
    );
}

#[gpui_kit::test]
fn a_proxy_password_goes_to_the_keychain_and_never_into_the_saved_profile(cx: &mut TestAppContext) {
    use saveslot_core::{Secret, Transport};
    let store = setup(cx);
    let (_window, view) = open(cx);
    let manager = view.read_with(cx, |v, _| v.connections.clone());
    let mut profile = ConnectionProfile::new("through a proxy");
    profile.transport = Transport::Socks5 {
        host: "bastion.example.com".into(),
        port: 1080,
        user: Some("alice".into()),
    };
    profile.proxy_password = Some(Secret::new("Pr0xy-Canary-pw"));
    let id = profile.id;
    manager.update(cx, |m, cx| {
        m.save_profile(profile, None, true, false, cx).unwrap()
    });

    // The file on disk has the proxy, but not the password.
    let text = std::fs::read_to_string(store.config_dir.join("connections.toml")).unwrap();
    assert!(
        text.contains("bastion.example.com") && text.contains("alice"),
        "{text}"
    );
    assert!(!text.contains("Pr0xy-Canary-pw"));
    let saved = store.load_connections().profiles;
    assert!(saved[0].proxy_password.is_none());

    // Connecting later finds the password again, on a copy; the DB password is separate.
    let mut copy = saved[0].clone();
    cx.read(|cx| {
        cx.global::<crate::state::AppState>()
            .with_proxy_secret(&mut copy)
    });
    assert_eq!(
        copy.proxy_password.as_ref().map(|s| s.expose()),
        Some("Pr0xy-Canary-pw")
    );
    assert!(
        cx.read(|cx| cx.global::<crate::state::AppState>().secret_for(&saved[0]))
            .is_none()
    );

    // Switching the profile back to a direct route forgets it.
    let mut direct = saved[0].clone();
    direct.transport = Transport::Direct;
    manager.update(cx, |m, cx| {
        m.save_profile(direct, None, true, false, cx).unwrap()
    });
    let mut again = saved[0].clone();
    cx.read(|cx| {
        cx.global::<crate::state::AppState>()
            .with_proxy_secret(&mut again)
    });
    assert!(again.proxy_password.is_none(), "{id}");
}
