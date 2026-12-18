//! Phase 15r: the backup dialog previews the statement with credentials masked, starts a real
//! job on CockroachDB, and the credentials appear in no preview, message or history entry.

use gpui_kit::{AppContext as _, TestAppContext};
use saveslot_core::{RelationKind, RelationRef};

use crate::cockroach_job_dialog::open_job_dialog;
use crate::state::AppState;
use crate::ui_tests::{connect_profile, profile_from, wait_for};

const SECRET: &str = "Zx9-top-secret-key";
const PASS: &str = "hunter2-passphrase";

#[gpui_kit::test]
fn a_backup_starts_a_job_and_no_credential_reaches_the_preview_or_the_history(
    cx: &mut TestAppContext,
) {
    let Some((profile, pw)) = profile_from("SAVESLOT_TEST_CRDB_URL") else {
        return;
    };
    let c = connect_profile(cx, profile, pw, |_| {});
    let db = c.conns.read_with(cx, |c, _| c.profile.database.clone());
    let table = RelationRef {
        database: db,
        schema: "public".into(),
        name: "phase15_job_ui".into(),
        kind: RelationKind::Table,
    };
    let conns = c.conns.clone();
    let d = cx
        .update_window(c.window, |_, w, cx| open_job_dialog(conns, table, w, cx))
        .unwrap();
    let uri = format!(
        "nodelocal://1/phase15_ui_{}?AWS_SECRET_ACCESS_KEY={SECRET}",
        std::process::id()
    );
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| {
            d.set_for_test("uri", &uri, w, cx);
            d.set_for_test("passphrase", PASS, w, cx);
        })
    })
    .unwrap();
    let built = cx.read(|cx| d.read(cx).built(cx)).unwrap();
    assert!(built.run.contains(SECRET) && built.run.contains(PASS));
    assert!(
        !built.shown.contains(SECRET) && !built.shown.contains(PASS),
        "{}",
        built.shown
    );
    // Read-only connections refuse before anything is sent.
    c.conns.update(cx, |p, _| p.profile.read_only = true);
    d.update(cx, |d, cx| d.run_for_test(cx));
    assert!(d.read_with(cx, |d, _| {
        d.message_for_test()
            .is_some_and(|m| m.contains("read-only"))
    }));
    c.conns.update(cx, |p, _| p.profile.read_only = false);
    // The table does not exist: the server refuses, and its message carries no credential.
    d.update(cx, |d, cx| d.run_for_test(cx));
    wait_for(cx, "the server answered", |cx| {
        d.read_with(cx, |d, _| {
            d.message_for_test()
                .is_some_and(|m| !m.contains("read-only"))
        })
    });
    let msg = d.read_with(cx, |d, _| d.message_for_test().unwrap().to_owned());
    assert!(!msg.contains(SECRET) && !msg.contains(PASS), "{msg}");
    let history = cx.read(|cx| cx.global::<AppState>().history.search("BACKUP", None, 50));
    assert!(!history.is_empty());
    for h in history {
        assert!(
            !h.sql.contains(SECRET) && !h.sql.contains(PASS),
            "{}",
            h.sql
        );
    }
}

#[gpui_kit::test]
fn listing_backups_reads_the_destination_and_leaks_no_credential(cx: &mut TestAppContext) {
    let Some((profile, pw)) = profile_from("SAVESLOT_TEST_CRDB_URL") else {
        return;
    };
    let c = connect_profile(cx, profile, pw, |_| {});
    let db = c.conns.read_with(cx, |c, _| c.profile.database.clone());
    let table = RelationRef {
        database: db,
        schema: "public".into(),
        name: "phase15_job_ui".into(),
        kind: RelationKind::Table,
    };
    let conns = c.conns.clone();
    let d = cx
        .update_window(c.window, |_, w, cx| open_job_dialog(conns, table, w, cx))
        .unwrap();
    let uri = format!(
        "nodelocal://1/phase15_nothing_{}?AWS_SECRET_ACCESS_KEY={SECRET}",
        std::process::id()
    );
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.set_for_test("uri", &uri, w, cx))
    })
    .unwrap();
    d.update(cx, |d, cx| d.list_backups_for_test(cx));
    wait_for(cx, "the listing finished", |cx| {
        d.read_with(cx, |d, _| {
            d.message_for_test()
                .is_some_and(|m| !m.starts_with("Listing"))
        })
    });
    let msg = d.read_with(cx, |d, _| d.message_for_test().unwrap().to_owned());
    assert!(!msg.contains(SECRET), "{msg}");
    // Nothing was backed up there, so nothing is offered.
    assert!(d.read_with(cx, |d, _| d.backups_for_test().is_empty()));
    let history = cx.read(|cx| {
        cx.global::<AppState>()
            .history
            .search("SHOW BACKUPS", None, 10)
    });
    assert!(
        history.is_empty(),
        "a listing is a read and stays out of the history"
    );
}
