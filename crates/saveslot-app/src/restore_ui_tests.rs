//! Phase 9 UI tests: console drafts and session restore (a killed app gets its consoles back).

use std::time::Duration;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::dialog::Confirm;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use saveslot_core::ConnectionProfile;
use saveslot_pg::SessionHandle;
use saveslot_store::DraftStore;

use crate::app_view::{AppView, Screen};
use crate::main_window::MainWindow;
use crate::query_ui_tests::{new_query, set_text};
use crate::state::AppState;
use crate::ui_tests::{open, setup};

fn open_main_window(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    view: &Entity<AppView>,
    profile: &ConnectionProfile,
) -> Entity<MainWindow> {
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    let fake = SessionHandle::fake(&rt);
    let p = profile.clone();
    cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| v.open_main_window(p, None, fake, w, cx))
    })
    .unwrap();
    view.read_with(cx, |v, _| v.main_window.clone().unwrap())
}

fn texts(cx: &mut TestAppContext, ws: &Entity<MainWindow>) -> Vec<(String, String, usize)> {
    ws.read_with(cx, |w, cx| {
        w.tabs
            .iter()
            .filter_map(|t| {
                t.query_view()
                    .map(|q| (t.title.clone(), q.read(cx).draft_text(cx)))
            })
            .map(|(title, (text, caret))| (title, text, caret))
            .collect()
    })
}

fn saved(cx: &mut TestAppContext, profile: &ConnectionProfile) -> Vec<saveslot_store::Draft> {
    let db = cx.read(|cx| cx.global::<AppState>().db.clone());
    DraftStore::new(db).load(&profile.id.to_string()).unwrap()
}

#[gpui_kit::test]
fn a_killed_app_gets_its_consoles_back_with_text_and_cursor(cx: &mut TestAppContext) {
    setup(cx);
    cx.executor().allow_parking();
    let (window, view) = open(cx);
    let profile = ConnectionProfile::new("restore me");
    let ws = open_main_window(cx, window, &view, &profile);
    assert_eq!(
        ws.read_with(cx, |w, _| w.restored_consoles),
        0,
        "nothing to restore the first time"
    );

    let a = new_query(cx, window, &ws, None);
    let b = new_query(cx, window, &ws, None);
    let _empty = new_query(cx, window, &ws, None);
    let sql_a = "select 1;\nselect é表😀;";
    set_text(cx, window, &a, sql_a, 12);
    set_text(cx, window, &b, "update t set x = 1 where id = 7", 0);

    // The 2-second timer saves what changed; the empty console is not saved at all.
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    let drafts = saved(cx, &profile);
    assert_eq!(drafts.len(), 2, "{drafts:?}");
    assert_eq!(drafts[0].text, sql_a);
    assert_eq!(drafts[0].caret, 12);

    // "Kill" the app: the main window is dropped without any goodbye, then SaveSlot starts again.
    cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| v.close_main_window(w, cx))
    })
    .unwrap();
    drop((ws, a, b));
    let ws = open_main_window(cx, window, &view, &profile);
    assert_eq!(ws.read_with(cx, |w, _| w.restored_consoles), 2);
    let got = texts(cx, &ws);
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(got[0], ("console 1".into(), sql_a.into(), 12));
    assert_eq!(got[1].1, "update t set x = 1 where id = 7");
    assert_eq!(
        ws.read_with(cx, |w, _| w.active),
        Some(0),
        "starts on the first console"
    );
}

#[gpui_kit::test]
fn closing_a_console_on_purpose_forgets_it_and_profiles_do_not_mix(cx: &mut TestAppContext) {
    setup(cx);
    cx.executor().allow_parking();
    let (window, view) = open(cx);
    let (p1, p2) = (ConnectionProfile::new("one"), ConnectionProfile::new("two"));
    let ws = open_main_window(cx, window, &view, &p1);
    for text in ["select 'keep'", "select 'close me'"] {
        let q = new_query(cx, window, &ws, None);
        set_text(cx, window, &q, text, 0);
    }
    ws.update(cx, |w, cx| w.save_drafts(cx));
    assert_eq!(saved(cx, &p1).len(), 2);
    // Close the second console from the UI path.
    ws.update(cx, |w, cx| w.close_tab(1, cx));
    assert_eq!(saved(cx, &p1).len(), 1, "closing deletes the draft");
    // Disconnecting (not closing) keeps what is open. It always asks first.
    cx.update_window(window, |_, w, cx| {
        ws.update(cx, |w2, cx| w2.disconnect(w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    assert!(
        cx.update_window(window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap(),
        "disconnect asks before closing the connection"
    );
    cx.dispatch_action(window, Confirm { secondary: false });
    cx.run_until_parked();
    assert!(
        !cx.update_window(window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
    );
    assert!(
        view.read_with(cx, |v, _| matches!(v.screen, Screen::Connections)),
        "confirming disconnects"
    );
    cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| v.close_main_window(w, cx))
    })
    .unwrap();
    drop(ws);
    let again = open_main_window(cx, window, &view, &p1);
    assert_eq!(
        texts(cx, &again)
            .iter()
            .map(|t| t.1.as_str())
            .collect::<Vec<_>>(),
        ["select 'keep'"]
    );
    // Another profile starts clean.
    cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| v.close_main_window(w, cx))
    })
    .unwrap();
    drop(again);
    let other = open_main_window(cx, window, &view, &p2);
    assert!(texts(cx, &other).is_empty());
    assert_eq!(other.read_with(cx, |w, _| w.restored_consoles), 0);
}

#[gpui_kit::test]
fn quitting_saves_without_waiting_for_the_timer(cx: &mut TestAppContext) {
    setup(cx);
    cx.executor().allow_parking();
    let (window, view) = open(cx);
    let profile = ConnectionProfile::new("quit");
    let ws = open_main_window(cx, window, &view, &profile);
    let q = new_query(cx, window, &ws, None);
    set_text(cx, window, &q, "select 'typed just now'", 3);
    assert!(saved(cx, &profile).is_empty(), "the timer has not fired");
    let can_quit = cx
        .update_window(window, |_, w, cx| {
            view.update(cx, |v, cx| v.guard_quit(w, cx))
        })
        .unwrap();
    assert!(can_quit);
    assert_eq!(saved(cx, &profile)[0].text, "select 'typed just now'");
}

/// A newer SaveSlot changes the database's format while this one has it open.
fn upgrade_the_database(cx: &mut TestAppContext) {
    let db = cx.read(|cx| cx.global::<AppState>().db.clone());
    db.with(|c| c.execute_batch("PRAGMA user_version = 99"))
        .unwrap();
}

fn notices(cx: &mut TestAppContext, window: AnyWindowHandle) -> usize {
    cx.update_window(window, |_, w, cx| w.notifications(cx).len())
        .unwrap()
}

#[gpui_kit::test]
fn text_that_cannot_be_kept_is_said_once_and_asked_about_before_quitting(cx: &mut TestAppContext) {
    setup(cx);
    cx.executor().allow_parking();
    let (window, view) = open(cx);
    let profile = ConnectionProfile::new("upgraded");
    let ws = open_main_window(cx, window, &view, &profile);
    let quit = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, w, cx| {
            view.update(cx, |v, cx| v.guard_quit(w, cx))
        })
        .unwrap()
    };
    let q = new_query(cx, window, &ws, None);
    set_text(cx, window, &q, "select 'kept'", 0);
    ws.update(cx, |w, cx| w.save_drafts(cx));
    upgrade_the_database(cx);
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    let before = notices(cx, window);
    assert!(ws.read_with(cx, |w, _| w.unkept().is_none()));
    assert!(quit(cx));

    set_text(cx, window, &q, "select 'typed later'", 0);
    for _ in 0..3 {
        cx.executor().advance_clock(Duration::from_secs(3));
        cx.run_until_parked();
    }
    assert_eq!(notices(cx, window), before + 1, "one lasting notice");
    let why = ws
        .read_with(cx, |w, _| w.unkept().map(str::to_owned))
        .unwrap();
    assert!(why.contains("newer SaveSlot"), "{why}");

    assert!(!quit(cx), "the text would be lost");
    let asks = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
    };
    assert!(asks(cx));
    // It takes a moment to slide out.
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(notices(cx, window), before, "the question says it");
    cx.update_window(window, |_, w, cx| w.close_dialog(cx))
        .unwrap();
    cx.run_until_parked();

    // With the text gone there is nothing left to lose.
    set_text(cx, window, &q, "", 0);
    assert!(quit(cx));
}

#[gpui_kit::test]
fn quitting_anyway_still_asks_about_other_work(cx: &mut TestAppContext) {
    setup(cx);
    cx.executor().allow_parking();
    let (window, view) = open(cx);
    let ws = open_main_window(cx, window, &view, &ConnectionProfile::new("busy"));
    let q = new_query(cx, window, &ws, None);
    set_text(cx, window, &q, "select 'typed later'", 0);
    upgrade_the_database(cx);
    let manager = cx.update(crate::task_manager::TaskManager::global);
    let export = crate::task_manager::NewTask {
        kind: saveslot_core::tasks::TaskKind::Export,
        title: "Export".into(),
        detail: String::new(),
        unit: "rows",
        result: None,
    };
    let task = manager.update(cx, |m, cx| m.register(export, |_| {}, cx));
    let quit = cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| v.guard_quit(w, cx))
    });
    assert!(!quit.unwrap());
    let mut confirm = || {
        cx.dispatch_action(window, Confirm { secondary: false });
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
    };
    assert!(confirm(), "the running export is asked about next");
    assert!(!confirm(), "and nothing after that");
    manager.update(cx, |m, cx| m.cancel(task, cx));
}
