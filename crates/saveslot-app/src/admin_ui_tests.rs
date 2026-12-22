//! Phase 15n–15p: the administration tabs. On PostgreSQL and CockroachDB when their test servers
//! are set. Reads only; cancel and terminate are exercised for their guards (the blocking and
//! terminate round trip is an integration test in `saveslot-pg`).

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::EnvTag;
use saveslot_model::AdminView;

use crate::admin_tab::AdminTab;
use crate::main_window::TabView;
use crate::ui_tests::{Connected, connect_main_window, wait_for};

fn open(cx: &mut TestAppContext, c: &Connected, view: AdminView) -> Entity<AdminTab> {
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| ws.open_admin_for_test(db, view, w, cx))
    })
    .unwrap();
    c.ws.read_with(cx, |w, _| match &w.tabs.last().unwrap().view {
        TabView::Admin(v) => v.clone(),
        _ => panic!("not an admin tab"),
    })
}

fn every_view_loads(cx: &mut TestAppContext, var: &str) {
    let Some(c) = connect_main_window(cx, var) else {
        return;
    };
    let caps = c.conns.read_with(cx, |p, _| p.session.info().capabilities);
    for view in AdminView::ALL
        .into_iter()
        .filter(|v| crate::sidebar::admin_offered(caps, *v))
    {
        let tab = open(cx, &c, view);
        wait_for(cx, "view loaded", |cx| {
            tab.read_with(cx, |t, _| {
                let s = t.data_summary_for_test();
                s != "loading" && !s.starts_with("failed")
            })
        });
    }
}

#[gpui_kit::test]
fn postgres_administration_views_load(cx: &mut TestAppContext) {
    every_view_loads(cx, "SAVESLOT_TEST_PG_URL");
}

#[gpui_kit::test]
fn cockroach_administration_views_load(cx: &mut TestAppContext) {
    every_view_loads(cx, "SAVESLOT_TEST_CRDB_URL");
}

#[gpui_kit::test]
fn mysql_administration_views_load(cx: &mut TestAppContext) {
    every_view_loads(cx, "SAVESLOT_TEST_MYSQL_URL");
}

#[gpui_kit::test]
fn mariadb_administration_views_load(cx: &mut TestAppContext) {
    every_view_loads(cx, "SAVESLOT_TEST_MARIADB_URL");
}

/// A statement digest has `?` where its values were, so there is nothing to explain.
#[gpui_kit::test]
fn a_statement_digest_is_not_explained_and_says_why(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_MYSQL_URL") else {
        return;
    };
    let tab = open(cx, &c, AdminView::Statements);
    let tabs = c.ws.read_with(cx, |w, _| w.tabs.len());
    tab.update(cx, |t, cx| {
        t.explain_for_test("SELECT * FROM `t` WHERE `id` = ?", true, cx)
    });
    cx.run_until_parked();
    assert!(tab.read_with(cx, |t, _| {
        t.message_for_test().is_some_and(|m| m.contains("digest"))
    }));
    assert_eq!(c.ws.read_with(cx, |w, _| w.tabs.len()), tabs);
}

#[gpui_kit::test]
fn read_only_profiles_refuse_terminate_and_production_ones_say_so(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_MYSQL_URL"] {
        refuses_and_confirms(cx, var);
    }
}

fn refuses_and_confirms(cx: &mut TestAppContext, var: &str) {
    let Some(c) = connect_main_window(cx, var) else {
        return;
    };
    let tab = open(cx, &c, AdminView::Activity);
    c.conns.update(cx, |p, _| p.profile.read_only = true);
    tab.update(cx, |t, cx| t.ask_for_test("999999", true, cx));
    assert!(tab.read_with(cx, |t, _| t.pending_for_test()).is_none());
    assert!(tab.read_with(cx, |t, _| {
        t.message_for_test()
            .is_some_and(|m| m.contains("read-only"))
    }));
    c.conns.update(cx, |p, _| {
        p.profile.read_only = false;
        p.profile.color = EnvTag::Prod;
    });
    tab.update(cx, |t, cx| t.ask_for_test("999999", true, cx));
    let text = tab
        .read_with(cx, |t, _| t.pending_for_test())
        .expect("a confirmation");
    assert!(
        text.contains("999999") && text.contains("production"),
        "{text}"
    );
}

#[gpui_kit::test]
fn auto_refresh_is_off_until_asked_and_pauses(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let tab = open(cx, &c, AdminView::Locks);
    assert!(!tab.read_with(cx, |t, _| t.auto_refresh_for_test()));
    tab.update(cx, |t, cx| t.set_auto_refresh_for_test(true, cx));
    assert!(tab.read_with(cx, |t, _| t.auto_refresh_for_test()));
    tab.update(cx, |t, cx| t.set_auto_refresh_for_test(false, cx));
    assert!(!tab.read_with(cx, |t, _| t.auto_refresh_for_test()));
}

#[gpui_kit::test]
fn an_auto_refresh_is_logged_as_background_work(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let tab = open(cx, &c, AdminView::Activity);
    wait_for(cx, "first load", |cx| {
        tab.read_with(cx, |t, _| t.data_summary_for_test() != "loading")
    });
    let log = cx
        .update(|cx| crate::op_log::OpLogView::global(cx))
        .expect("the operation log is installed");
    log.update(cx, |l, cx| l.clear(cx));
    tab.update(cx, |t, cx| t.auto_refresh_tick_for_test(cx));
    wait_for(cx, "the refresh is logged", |cx| {
        log.read_with(cx, |l, _| !l.entries_for_test().is_empty())
    });
    let entries = log.read_with(cx, |l, _| l.entries_for_test());
    assert!(entries.iter().all(|e| e.background), "{entries:?}");
}
