//! Phase 15q: the maintenance dialog previews the statement it runs, runs it as a background task,
//! and refuses read-only connections and asks first on production ones.

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::tasks::{TaskKind, TaskState};
use saveslot_core::{RelationKind, RelationRef};

use crate::copy_ui_tests::query_one;
use crate::maintenance_dialog::{MaintenanceDialog, open_maintenance_dialog};
use crate::task_manager::TaskManager;
use crate::ui_tests::{Connected, connect_profile, profile_from, wait_for};

fn open(
    cx: &mut TestAppContext,
    c: &Connected,
    schema: &str,
    table: &str,
) -> Entity<MaintenanceDialog> {
    let db = c.conns.read_with(cx, |c, _| c.profile.database.clone());
    let target = RelationRef {
        database: db,
        schema: schema.to_owned(),
        name: table.to_owned(),
        kind: RelationKind::Table,
    };
    let conns = c.conns.clone();
    cx.update_window(c.window, |_, w, cx| {
        open_maintenance_dialog(conns, target, w, cx)
    })
    .unwrap()
}

fn run(cx: &mut TestAppContext, c: &Connected, d: &Entity<MaintenanceDialog>) {
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.run_for_test(w, cx))
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_previewed_statement_runs_as_a_background_task_on_every_server(cx: &mut TestAppContext) {
    for (profile, pw) in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"]
        .into_iter()
        .filter_map(profile_from)
    {
        let name = profile.name.clone();
        let c = connect_profile(cx, profile.clone(), pw.clone(), |_| {});
        query_one(
            cx,
            profile.clone(),
            pw.clone(),
            "DROP TABLE IF EXISTS phase15_maint_ui",
        );
        query_one(
            cx,
            profile.clone(),
            pw.clone(),
            "CREATE TABLE phase15_maint_ui (id INT PRIMARY KEY)",
        );
        let d = open(cx, &c, "public", "phase15_maint_ui");
        // The first action of a table: VACUUM on PostgreSQL, ANALYZE on CockroachDB.
        let previewed = cx.read(|cx| d.read(cx).statement(cx)).unwrap().sql;
        let m = cx.update(TaskManager::global);
        let before = m.read_with(cx, |m, _| m.tasks().len());
        run(cx, &c, &d);
        wait_for(cx, "the task finished", |cx| {
            m.read_with(cx, |m, _| {
                m.tasks()
                    .iter()
                    .skip(before)
                    .any(|t| t.kind == TaskKind::Maintenance && !t.state.is_active())
            })
        });
        let (state, title, log) = m.read_with(cx, |m, _| {
            let t = m
                .tasks()
                .iter()
                .skip(before)
                .find(|t| t.kind == TaskKind::Maintenance)
                .unwrap();
            (t.state.clone(), t.title.clone(), t.log.clone())
        });
        assert_eq!(state, TaskState::Done, "{name}: {log:?}");
        assert_eq!(title, format!("Maintenance: {previewed}"), "{name}");
        assert!(log.iter().any(|l| l == &previewed), "{name}: {log:?}");
        query_one(cx, profile, pw, "DROP TABLE phase15_maint_ui");
    }
}

#[gpui_kit::test]
fn read_only_connections_refuse_and_production_ones_need_confirming(cx: &mut TestAppContext) {
    let Some((profile, pw)) = profile_from("SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let c = connect_profile(cx, profile, pw, |_| {});
    let d = open(cx, &c, "public", "phase15_maint_none");
    let m = cx.update(TaskManager::global);
    let before = m.read_with(cx, |m, _| m.tasks().len());
    c.conns.update(cx, |p, _| p.profile.read_only = true);
    run(cx, &c, &d);
    assert!(d.read_with(cx, |d, _| {
        d.message_for_test()
            .is_some_and(|m| m.contains("read-only"))
    }));
    c.conns.update(cx, |p, _| {
        p.profile.read_only = false;
        p.profile.color = saveslot_core::EnvTag::Prod;
    });
    run(cx, &c, &d);
    assert!(d.read_with(cx, |d, _| {
        d.message_for_test()
            .is_some_and(|m| m.contains("production"))
    }));
    assert_eq!(
        m.read_with(cx, |m, _| m.tasks().len()),
        before,
        "nothing was started"
    );
}
