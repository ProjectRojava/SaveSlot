//! Phase 15h: find usages and rename through the dialog: the search over open consoles and a
//! folder, the previewed rename with unticked occurrences left alone, scripts written all or
//! none, and the database rename through the runner. Tables `phase15_use_*`.

use gpui_kit::{AppContext as _, TestAppContext};
use saveslot_lang::UsageTarget;

use crate::table_dialog_ui_tests::run_sql;
use crate::ui_tests::{connect_profile, profile_from, wait_for};
use crate::usages_dialog::{ConsoleSource, UsagesTarget, open_usages_dialog};

fn rename_round_trip(cx: &mut TestAppContext, var: &str, table: &str, renamed: &str) {
    let Some((profile, pw)) = profile_from(var) else {
        return;
    };
    let c = connect_profile(cx, profile, pw, |_| {});
    let session = c.conns.read_with(cx, |c, _| c.session.clone());
    for t in [table, renamed] {
        let _ = run_sql(cx, &session, &format!("DROP TABLE IF EXISTS public.{t}"));
    }
    assert!(run_sql(
        cx,
        &session,
        &format!("CREATE TABLE public.{table} (id INT PRIMARY KEY)")
    ));
    // The explorer's model must know the table.
    let database = c.conns.read_with(cx, |c, _| c.profile.database.clone());
    c.conns
        .update(cx, |p, cx| p.ddl_executed(&database, None, cx));
    let model_ready = |cx: &mut TestAppContext| {
        c.conns.read_with(cx, |p, _| {
            p.models
                .get(&database)
                .and_then(|m| m.model.as_deref())
                .is_some_and(|m| {
                    m.schemas
                        .iter()
                        .any(|s| s.objects.iter().any(|o| o.meta.name == table))
                })
        })
    };
    wait_for(cx, "the model lists the table", model_ready);
    let id = c.conns.read_with(cx, |p, _| {
        let m = p
            .models
            .get(&database)
            .and_then(|m| m.model.as_deref())
            .unwrap();
        m.schemas
            .iter()
            .flat_map(|s| s.objects.iter())
            .find(|o| o.meta.name == table)
            .map(|o| o.meta.id.clone())
            .unwrap()
    });
    // A folder with two scripts, one of which does not mention the table.
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.sql");
    std::fs::write(
        &a,
        format!("SELECT * FROM {table};\nSELECT id FROM {table} WHERE id = 1;\n"),
    )
    .unwrap();
    std::fs::write(dir.path().join("b.sql"), "SELECT 1;\n").unwrap();
    let target = UsagesTarget {
        database: database.clone(),
        schema: "public".into(),
        target: UsageTarget::Object {
            id,
            name: table.into(),
        },
        label: format!("public.{table}"),
    };
    let consoles = vec![ConsoleSource {
        tab_id: 99,
        title: "console 1".into(),
        text: format!("SELECT * FROM public.{table};"),
        ..ConsoleSource::default()
    }];
    let conns = c.conns.clone();
    let d = cx
        .update_window(c.window, |_, w, cx| {
            open_usages_dialog(conns, target, consoles, w, cx)
        })
        .unwrap();
    wait_for(cx, "the console search", |cx| {
        d.read_with(cx, |d, _| !d.counts_for_test().2)
    });
    assert_eq!(d.read_with(cx, |d, _| d.counts_for_test()), (1, 1, false));
    let folder = dir.path().display().to_string();
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| {
            d.set_folder_for_test(&folder, w, cx);
            d.set_name_for_test(renamed, w, cx);
        })
    })
    .unwrap();
    d.update(cx, |d, cx| d.search_for_test(cx));
    wait_for(cx, "the folder search", |cx| {
        d.read_with(cx, |d, _| d.counts_for_test().1 == 3)
    });
    d.update(cx, |d, cx| d.preview_for_test(cx));
    wait_for(cx, "the rename preview", |cx| {
        d.read_with(cx, |d, _| {
            d.message_for_test()
                .is_some_and(|m| m.contains("will change"))
        })
    });
    // Untick the file's second occurrence: it must stay as it was.
    let file_group = d.read_with(cx, |d, _| d.counts_for_test().0 - 1);
    d.update(cx, |d, cx| d.untick_for_test(file_group, 1, cx));
    d.update(cx, |d, cx| d.apply_scripts_for_test(cx));
    wait_for(cx, "the scripts changed", |cx| {
        d.read_with(cx, |d, _| {
            d.message_for_test()
                .is_some_and(|m| m.starts_with("Changed"))
        })
    });
    let written = std::fs::read_to_string(&a).unwrap();
    assert_eq!(
        written,
        format!("SELECT * FROM {renamed};\nSELECT id FROM {table} WHERE id = 1;\n")
    );
    // The database rename runs the statement the dialog showed, behind its guards.
    d.update(cx, |d, _| d.confirm_for_test());
    assert!(cx.read(|cx| d.read(cx).can_rename_for_test(cx)));
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.rename_database_for_test(w, cx))
    })
    .unwrap();
    let query = format!("SELECT count(*) FROM public.{renamed}");
    wait_for(cx, "the table has its new name", |cx| {
        run_sql(cx, &session, &query)
    });
    assert!(run_sql(
        cx,
        &session,
        &format!("DROP TABLE public.{renamed}")
    ));
}

#[gpui_kit::test]
fn postgres_a_table_is_found_and_renamed_in_scripts_and_the_database(cx: &mut TestAppContext) {
    rename_round_trip(
        cx,
        "SAVESLOT_TEST_PG_URL",
        "phase15_use_pg",
        "phase15_used_pg",
    );
}

#[gpui_kit::test]
fn cockroach_a_table_is_found_and_renamed_in_scripts_and_the_database(cx: &mut TestAppContext) {
    rename_round_trip(
        cx,
        "SAVESLOT_TEST_CRDB_URL",
        "phase15_use_crdb",
        "phase15_used_crdb",
    );
}

#[gpui_kit::test]
fn read_only_profiles_cannot_rename_the_database(cx: &mut TestAppContext) {
    let Some((mut profile, pw)) = profile_from("SAVESLOT_TEST_PG_URL") else {
        return;
    };
    profile.read_only = true;
    let c = connect_profile(cx, profile, pw, |_| {});
    let database = c.conns.read_with(cx, |c, _| c.profile.database.clone());
    let target = UsagesTarget {
        database,
        schema: "public".into(),
        target: UsageTarget::Column {
            owner: saveslot_model::ObjectId::Oid {
                class: 1259,
                oid: 1,
            },
            name: "x".into(),
        },
        label: "public.t.x".into(),
    };
    let conns = c.conns.clone();
    let d = cx
        .update_window(c.window, |_, w, cx| {
            open_usages_dialog(conns, target, Vec::new(), w, cx)
        })
        .unwrap();
    assert!(!cx.read(|cx| d.read(cx).can_rename_for_test(cx)));
}
