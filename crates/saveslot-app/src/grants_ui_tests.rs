//! Phase 15p: the grants editor reads a table's privileges, previews the `GRANT`/`REVOKE` it will
//! run, runs exactly that, and the server then shows the change. PostgreSQL and CockroachDB.

use gpui_kit::{AppContext as _, TestAppContext};

use crate::grants_dialog::{GrantsTarget, open_grants_dialog};
use crate::table_dialog_ui_tests::run_sql;
use crate::ui_tests::{connect_profile, profile_from, wait_for};

fn round_trip(cx: &mut TestAppContext, var: &str, role: &str, table: &str) {
    let Some((profile, pw)) = profile_from(var) else {
        return;
    };
    let c = connect_profile(cx, profile, pw, |_| {});
    let session = c.conns.read_with(cx, |c, _| c.session.clone());
    let _ = run_sql(
        cx,
        &session,
        &format!("DROP TABLE IF EXISTS public.{table}"),
    );
    let _ = run_sql(cx, &session, &format!("DROP ROLE IF EXISTS {role}"));
    assert!(run_sql(cx, &session, &format!("CREATE ROLE {role}")));
    assert!(run_sql(
        cx,
        &session,
        &format!("CREATE TABLE public.{table} (id INT PRIMARY KEY)")
    ));
    let database = c.conns.read_with(cx, |c, _| c.profile.database.clone());
    let target = GrantsTarget {
        database,
        schema: "public".into(),
        name: Some(table.into()),
    };
    let conns = c.conns.clone();
    let d = cx
        .update_window(c.window, |_, w, cx| {
            open_grants_dialog(conns, target, w, cx)
        })
        .unwrap();
    wait_for(cx, "privileges read", |cx| {
        d.read_with(cx, |d, _| d.loaded_for_test())
    });
    assert_eq!(
        d.read_with(cx, |d, _| d.failure_for_test().map(str::to_owned)),
        None
    );
    d.update(cx, |d, cx| {
        d.cycle_for_test(role, "SELECT", cx);
        d.cycle_for_test(role, "INSERT", cx);
        d.cycle_for_test(role, "INSERT", cx);
    });
    let previewed: Vec<String> = d.read_with(cx, |d, _| {
        d.statements()
            .unwrap()
            .unwrap()
            .into_iter()
            .map(|s| s.sql)
            .collect()
    });
    assert_eq!(
        previewed,
        [
            format!(r#"GRANT INSERT ON TABLE "public"."{table}" TO "{role}" WITH GRANT OPTION"#),
            format!(r#"GRANT SELECT ON TABLE "public"."{table}" TO "{role}""#),
        ]
    );
    d.update(cx, |d, _| d.confirm_for_test());
    assert!(cx.read(|cx| d.read(cx).can_run_for_test(cx)));
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.execute_for_test(w, cx))
    })
    .unwrap();
    let history = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            cx.global::<crate::state::AppState>()
                .history
                .search("GRANT", None, 50)
        })
    };
    wait_for(cx, "history line", |cx| {
        assert_eq!(
            d.read_with(cx, |d, _| d.error_for_test().map(str::to_owned)),
            None
        );
        history(cx)
            .iter()
            .any(|h| h.sql == previewed.join(";\n") && h.outcome == "ok")
    });
    // Introspection shows exactly the change.
    let grants = cx
        .foreground_executor()
        .block_on(session.object_grants("public", Some(table), false))
        .unwrap();
    let mine: Vec<_> = grants
        .iter()
        .filter(|g| g.grantee == role)
        .map(|g| (g.privilege.as_str(), g.grantable))
        .collect();
    assert!(
        mine.contains(&("SELECT", false)) && mine.contains(&("INSERT", true)) && mine.len() == 2,
        "{mine:?}"
    );
    assert!(run_sql(cx, &session, &format!("DROP TABLE public.{table}")));
    assert!(run_sql(cx, &session, &format!("DROP ROLE {role}")));
}

#[gpui_kit::test]
fn postgres_grants_are_previewed_run_and_read_back(cx: &mut TestAppContext) {
    round_trip(
        cx,
        "SAVESLOT_TEST_PG_URL",
        "phase15_ui_gr_pg",
        "phase15_ui_gt_pg",
    );
}

#[gpui_kit::test]
fn cockroach_grants_are_previewed_run_and_read_back(cx: &mut TestAppContext) {
    round_trip(
        cx,
        "SAVESLOT_TEST_CRDB_URL",
        "phase15_ui_gr_crdb",
        "phase15_ui_gt_crdb",
    );
}

#[gpui_kit::test]
fn read_only_profiles_cannot_run_the_editor(cx: &mut TestAppContext) {
    let Some((mut profile, pw)) = profile_from("SAVESLOT_TEST_PG_URL") else {
        return;
    };
    profile.read_only = true;
    let c = connect_profile(cx, profile, pw, |_| {});
    let database = c.conns.read_with(cx, |c, _| c.profile.database.clone());
    let target = GrantsTarget {
        database,
        schema: "public".into(),
        name: None,
    };
    let conns = c.conns.clone();
    let d = cx
        .update_window(c.window, |_, w, cx| {
            open_grants_dialog(conns, target, w, cx)
        })
        .unwrap();
    wait_for(cx, "privileges read", |cx| {
        d.read_with(cx, |d, _| d.loaded_for_test())
    });
    d.update(cx, |d, cx| d.cycle_for_test("PUBLIC", "CREATE", cx));
    assert!(!cx.read(|cx| d.read(cx).can_run_for_test(cx)));
}

#[gpui_kit::test]
fn a_schemas_default_privileges_are_edited_through_the_same_dialog(cx: &mut TestAppContext) {
    let Some((profile, pw)) = profile_from("SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let c = connect_profile(cx, profile, pw, |_| {});
    let session = c.conns.read_with(cx, |c, _| c.session.clone());
    let _ = run_sql(cx, &session, "DROP SCHEMA IF EXISTS phase15_ui_dp CASCADE");
    let _ = run_sql(cx, &session, "DROP ROLE IF EXISTS phase15_ui_dp_role");
    assert!(run_sql(cx, &session, "CREATE ROLE phase15_ui_dp_role"));
    assert!(run_sql(cx, &session, "CREATE SCHEMA phase15_ui_dp"));
    let database = c.conns.read_with(cx, |c, _| c.profile.database.clone());
    let target = GrantsTarget {
        database,
        schema: "phase15_ui_dp".into(),
        name: None,
    };
    let conns = c.conns.clone();
    let d = cx
        .update_window(c.window, |_, w, cx| {
            open_grants_dialog(conns, target, w, cx)
        })
        .unwrap();
    wait_for(cx, "read", |cx| d.read_with(cx, |d, _| d.loaded_for_test()));
    d.update(cx, |d, cx| {
        d.set_defaults_for_test("postgres TABLES phase15_ui_dp_role SELECT", cx)
    });
    let sql: Vec<String> = d.read_with(cx, |d, _| {
        d.statements()
            .unwrap()
            .unwrap()
            .into_iter()
            .map(|s| s.sql)
            .collect()
    });
    assert_eq!(sql.len(), 1, "{sql:?}");
    assert!(
        sql[0].starts_with("ALTER DEFAULT PRIVILEGES FOR ROLE") && sql[0].contains("phase15_ui_dp"),
        "{sql:?}"
    );
    let _ = run_sql(cx, &session, "DROP SCHEMA phase15_ui_dp CASCADE");
    let _ = run_sql(cx, &session, "DROP OWNED BY phase15_ui_dp_role");
    assert!(run_sql(cx, &session, "DROP ROLE phase15_ui_dp_role"));
}

/// MySQL and MariaDB: the server's root account grants on a table to an account (`user@host`).
fn mysql_round_trip(cx: &mut TestAppContext, var: &str, table: &str) {
    let Some((mut profile, _)) = profile_from(var) else {
        return;
    };
    profile.user = "root".into();
    let password = Some(saveslot_core::Secret::new("root".to_owned()));
    let schema = profile.database.clone();
    let c = connect_profile(cx, profile, password, |_| {});
    let session = c.conns.read_with(cx, |c, _| c.session.clone());
    for sql in [
        // Grants outlive a dropped table, so the role starts over.
        "DROP ROLE IF EXISTS 'phase16k_ui_gr'".to_owned(),
        "CREATE ROLE 'phase16k_ui_gr'".to_owned(),
        format!("DROP TABLE IF EXISTS {table}"),
        format!("CREATE TABLE {table} (id INT PRIMARY KEY)"),
    ] {
        assert!(run_sql(cx, &session, &sql), "{var}: {sql}");
    }
    let role = if var.contains("MARIADB") {
        "phase16k_ui_gr@"
    } else {
        "phase16k_ui_gr@%"
    };
    let database = c.conns.read_with(cx, |c, _| c.primary_database());
    let target = GrantsTarget {
        database,
        schema: schema.clone(),
        name: Some(table.into()),
    };
    let conns = c.conns.clone();
    let d = cx
        .update_window(c.window, |_, w, cx| {
            open_grants_dialog(conns, target, w, cx)
        })
        .unwrap();
    wait_for(cx, "privileges read", |cx| {
        d.read_with(cx, |d, _| d.loaded_for_test())
    });
    assert_eq!(
        d.read_with(cx, |d, _| d.failure_for_test().map(str::to_owned)),
        None
    );
    d.update(cx, |d, cx| d.cycle_for_test(role, "SELECT", cx));
    let previewed: Vec<String> = d.read_with(cx, |d, _| {
        d.statements()
            .unwrap()
            .unwrap()
            .into_iter()
            .map(|s| s.sql)
            .collect()
    });
    let account = if var.contains("MARIADB") {
        "'phase16k_ui_gr'"
    } else {
        "'phase16k_ui_gr'@'%'"
    };
    assert_eq!(
        previewed,
        [format!("GRANT SELECT ON `{schema}`.`{table}` TO {account}")]
    );
    d.update(cx, |d, _| d.confirm_for_test());
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.execute_for_test(w, cx))
    })
    .unwrap();
    wait_for(cx, "history line", |cx| {
        assert_eq!(
            d.read_with(cx, |d, _| d.error_for_test().map(str::to_owned)),
            None
        );
        cx.read(|cx| {
            cx.global::<crate::state::AppState>()
                .history
                .search("GRANT", None, 50)
        })
        .iter()
        .any(|h| h.sql == previewed.join(";\n") && h.outcome == "ok")
    });
    let grants = cx
        .foreground_executor()
        .block_on(session.object_grants(&schema, Some(table), false))
        .unwrap();
    assert!(
        grants
            .iter()
            .any(|g| g.grantee == role && g.privilege == "SELECT"),
        "{var}: {grants:?}"
    );
    // The database itself: no default privileges there, and the grant is on `db`.*.
    let database = c.conns.read_with(cx, |c, _| c.primary_database());
    let target = GrantsTarget {
        database,
        schema: schema.clone(),
        name: None,
    };
    let conns = c.conns.clone();
    let d = cx
        .update_window(c.window, |_, w, cx| {
            open_grants_dialog(conns, target, w, cx)
        })
        .unwrap();
    wait_for(cx, "privileges read", |cx| {
        d.read_with(cx, |d, _| d.loaded_for_test())
    });
    assert_eq!(
        d.read_with(cx, |d, _| d.failure_for_test().map(str::to_owned)),
        None
    );
    d.update(cx, |d, cx| d.cycle_for_test(role, "CREATE VIEW", cx));
    let sql = d.read_with(cx, |d, _| d.statements().unwrap().unwrap()[0].sql.clone());
    assert_eq!(
        sql,
        format!("GRANT CREATE VIEW ON `{schema}`.* TO {account}")
    );
    assert!(run_sql(cx, &session, &format!("DROP TABLE {table}")));
    assert!(run_sql(cx, &session, "DROP ROLE 'phase16k_ui_gr'"));
}

#[gpui_kit::test]
fn mysql_grants_are_previewed_run_and_read_back(cx: &mut TestAppContext) {
    mysql_round_trip(cx, "SAVESLOT_TEST_MYSQL_URL", "phase16k_ui_gt_my");
}

#[gpui_kit::test]
fn mariadb_grants_are_previewed_run_and_read_back(cx: &mut TestAppContext) {
    mysql_round_trip(cx, "SAVESLOT_TEST_MARIADB_URL", "phase16k_ui_gt_maria");
}
