//! The object dialogs (Phase 14k) against each engine: every kind is created and changed, and
//! what runs is what the preview showed.

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, Entity, ParentElement as _, TestAppContext};
use saveslot_core::{ConnectionProfile, EnvTag, SqliteOpenMode, SqliteSettings};
use saveslot_model::ObjectKind;
use saveslot_pg::SessionHandle;
use saveslot_schema::DraftKind;

use crate::object_dialog::{ObjectDialog, ObjectTarget};
use crate::table_dialog::{Field, TableDialog, TableTarget};
use crate::table_dialog_ui_tests::run_sql;
use crate::ui_tests::{Connected, connect_main_window, connect_profile, wait_for};

const SCHEMA: &str = "phase14_ui_o";

fn open(cx: &mut TestAppContext, c: &Connected, target: ObjectTarget) -> Entity<ObjectDialog> {
    let conns = c.conns.clone();
    let dialog = cx
        .update_window(c.window, |_, w, cx| {
            w.close_dialog(cx);
            let d = cx.new(|cx| ObjectDialog::new(conns, target, w, cx));
            let shown = d.clone();
            w.open_dialog(cx, move |dialog, _, _| dialog.child(shown.clone()));
            d
        })
        .unwrap();
    wait_for(cx, "form", |cx| {
        dialog.read_with(cx, |d, _| {
            d.preview_for_test().is_some() || d.error_for_test().is_some()
        })
    });
    assert_eq!(dialog.read_with(cx, |d, _| d.error_for_test()), None);
    dialog
}

fn set(cx: &mut TestAppContext, c: &Connected, d: &Entity<ObjectDialog>, label: &str, value: &str) {
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.set_for_test(label, value, w, cx))
    })
    .unwrap();
}

/// Run the dialog and check that the history holds exactly what the preview showed.
fn run(cx: &mut TestAppContext, c: &Connected, d: &Entity<ObjectDialog>) -> String {
    let sql = d
        .read_with(cx, |d, _| d.preview_for_test())
        .expect("loaded")
        .expect("statements")
        .join(";\n");
    assert!(!sql.is_empty(), "something to run");
    d.update(cx, |d, _| d.confirm_for_test());
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.execute_for_test(w, cx))
    })
    .unwrap();
    wait_for(cx, "history", |cx| {
        assert_eq!(d.read_with(cx, |d, _| d.error_for_test()), None, "{sql}");
        cx.read(|cx| {
            cx.global::<crate::state::AppState>()
                .history
                .search("", None, 50)
        })
        .iter()
        .any(|h| h.sql == sql && h.outcome == "ok")
    });
    sql
}

fn new(c: &Connected, cx: &mut TestAppContext, kind: DraftKind) -> ObjectTarget {
    ObjectTarget::New {
        database: c.conns.read_with(cx, |p, _| p.primary_database()),
        schema: SCHEMA.into(),
        kind,
    }
}

fn modify(c: &Connected, cx: &mut TestAppContext, kind: ObjectKind, name: &str) -> ObjectTarget {
    ObjectTarget::Modify {
        database: c.conns.read_with(cx, |p, _| p.primary_database()),
        schema: SCHEMA.into(),
        name: name.into(),
        kind: Some(kind),
        table: None,
    }
}

fn clean(cx: &mut TestAppContext, session: &SessionHandle) {
    assert!(run_sql(
        cx,
        session,
        &format!("DROP SCHEMA IF EXISTS {SCHEMA} CASCADE")
    ));
}

#[gpui_kit::test]
fn each_kind_is_created_and_changed_with_the_sql_shown(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            eprintln!("SKIP: {var} not set");
            continue;
        };
        let postgres = var == "SAVESLOT_TEST_PG_URL";
        let session = c.conns.read_with(cx, |p, _| p.session.clone());
        clean(cx, &session);
        assert!(run_sql(cx, &session, "DROP ROLE IF EXISTS phase14_ui_role"));

        // The schema first: the rest goes into it.
        let target = new(&c, cx, DraftKind::Schema);
        let d = open(cx, &c, target);
        set(cx, &c, &d, "Name", SCHEMA);
        run(cx, &c, &d);
        assert!(run_sql(
            cx,
            &session,
            &format!("CREATE TABLE {SCHEMA}.t (a integer, b text)")
        ));

        let target = new(&c, cx, DraftKind::Sequence);
        let d = open(cx, &c, target);
        set(cx, &c, &d, "Name", "q");
        set(cx, &c, &d, "Start", "7");
        run(cx, &c, &d);
        let target = modify(&c, cx, ObjectKind::Sequence, "q");
        let d = open(cx, &c, target);
        set(cx, &c, &d, "Increment", "3");
        run(cx, &c, &d);

        let target = new(&c, cx, DraftKind::Enum);
        let d = open(cx, &c, target);
        set(cx, &c, &d, "Name", "e");
        set(cx, &c, &d, "Values", "one\ntwo");
        run(cx, &c, &d);
        let target = modify(&c, cx, ObjectKind::Type, "e");
        let d = open(cx, &c, target);
        set(cx, &c, &d, "Values", "one\ntwo\nthree");
        run(cx, &c, &d);

        let target = new(&c, cx, DraftKind::Composite);
        let d = open(cx, &c, target);
        set(cx, &c, &d, "Name", "c");
        set(cx, &c, &d, "Attributes", "x integer\ny text");
        run(cx, &c, &d);

        let target = new(&c, cx, DraftKind::View);
        let d = open(cx, &c, target);
        set(cx, &c, &d, "Name", "v");
        set(cx, &c, &d, "Query", &format!("SELECT a FROM {SCHEMA}.t"));
        d.update(cx, |d, cx| d.columns_for_test(cx));
        wait_for(cx, "columns", |cx| {
            d.read_with(cx, |d, _| d.shown_columns_for_test().is_some())
        });
        let columns = d
            .read_with(cx, |d, _| d.shown_columns_for_test())
            .expect("just waited for")
            .expect("the query is fine");
        assert_eq!(columns.len(), 1, "{var}");
        assert_eq!(columns[0], "a");
        run(cx, &c, &d);
        let target = modify(&c, cx, ObjectKind::View, "v");
        let d = open(cx, &c, target);
        set(cx, &c, &d, "Query", &format!("SELECT a, b FROM {SCHEMA}.t"));
        run(cx, &c, &d);
        assert!(run_sql(cx, &session, &format!("SELECT b FROM {SCHEMA}.v")));

        let target = new(&c, cx, DraftKind::MaterializedView);
        if postgres {
            let d = open(cx, &c, target);
            set(cx, &c, &d, "Name", "m");
            set(cx, &c, &d, "Query", &format!("SELECT a FROM {SCHEMA}.t"));
            run(cx, &c, &d);
        }

        let target = new(&c, cx, DraftKind::Index { table: "t".into() });
        let d = open(cx, &c, target);
        set(cx, &c, &d, "Columns or expressions", "a");
        if postgres {
            // Refused with SQLSTATE 25001 inside a transaction, so success is the proof.
            set(cx, &c, &d, "Build without locking (CONCURRENTLY)", "true");
            assert!(run(cx, &c, &d).contains("CONCURRENTLY"));
        } else {
            run(cx, &c, &d);
        }
        let database = c.conns.read_with(cx, |p, _| p.primary_database());
        let d = open(
            cx,
            &c,
            ObjectTarget::Modify {
                database: database.clone(),
                schema: SCHEMA.into(),
                name: "t_a_idx".into(),
                kind: None,
                table: Some("t".into()),
            },
        );
        set(cx, &c, &d, "Unique", "true");
        run(cx, &c, &d);

        if postgres {
            let target = new(&c, cx, DraftKind::Domain);
            let d = open(cx, &c, target);
            set(cx, &c, &d, "Name", "d");
            set(cx, &c, &d, "Base type", "text");
            set(cx, &c, &d, "Checks", "d_len CHECK (length(VALUE) > 0)");
            run(cx, &c, &d);
            let target = modify(&c, cx, ObjectKind::Domain, "d");
            let d = open(cx, &c, target);
            set(cx, &c, &d, "Not null", "true");
            run(cx, &c, &d);

            assert!(run_sql(cx, &session, "DROP EXTENSION IF EXISTS citext"));
            let target = new(&c, cx, DraftKind::Extension);
            let d = open(cx, &c, target);
            set(cx, &c, &d, "Name", "citext");
            run(cx, &c, &d);
            assert!(run_sql(cx, &session, "DROP EXTENSION citext"));
        }

        let roles = ObjectTarget::Roles { database };
        let d = open(cx, &c, roles.clone());
        set(cx, &c, &d, "Name", "phase14_ui_role");
        set(cx, &c, &d, "Can log in", "true");
        assert!(!run(cx, &c, &d).contains("PASSWORD"));
        let d = open(cx, &c, roles);
        set(cx, &c, &d, "Role", "phase14_ui_role");
        set(cx, &c, &d, "Can create databases", "true");
        assert!(run(cx, &c, &d).starts_with("ALTER ROLE"), "{var}");

        clean(cx, &session);
        assert!(run_sql(cx, &session, "DROP ROLE phase14_ui_role"));
    }
}

#[gpui_kit::test]
fn a_sqlite_view_and_index_are_made_and_a_changed_view_is_left_alone(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().expect("tempdir");
    let mut settings = SqliteSettings::new(dir.path().join("phase14_object.sqlite"));
    settings.open_mode = SqliteOpenMode::Create;
    let mut profile = ConnectionProfile::sqlite("phase14", settings);
    profile.color = EnvTag::Prod;
    let c = connect_profile(cx, profile, None, |_| {});
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    assert!(run_sql(
        cx,
        &session,
        "CREATE TABLE phase14_t (a INTEGER, b TEXT)"
    ));
    let database = c.conns.read_with(cx, |p, _| p.primary_database());
    let new = |kind| ObjectTarget::New {
        database: database.clone(),
        schema: "main".into(),
        kind,
    };
    let d = open(cx, &c, new(DraftKind::View));
    set(cx, &c, &d, "Name", "phase14_v");
    set(cx, &c, &d, "Query", "SELECT a FROM phase14_t");
    assert!(
        !d.read_with(cx, |d, cx| d.can_run_for_test(cx)),
        "production asks first"
    );
    run(cx, &c, &d);
    let d = open(
        cx,
        &c,
        new(DraftKind::Index {
            table: "phase14_t".into(),
        }),
    );
    set(cx, &c, &d, "Columns or expressions", "a, b desc");
    run(cx, &c, &d);

    let d = open(
        cx,
        &c,
        ObjectTarget::Modify {
            database: database.clone(),
            schema: "main".into(),
            name: "phase14_v".into(),
            kind: Some(ObjectKind::View),
            table: None,
        },
    );
    set(cx, &c, &d, "Query", "SELECT b FROM phase14_t");
    for sql in [
        "DROP VIEW phase14_v",
        "CREATE VIEW phase14_v AS SELECT a, b FROM phase14_t",
    ] {
        assert!(run_sql(cx, &session, sql));
    }
    d.update(cx, |d, _| d.confirm_for_test());
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.execute_for_test(w, cx))
    })
    .unwrap();
    wait_for(cx, "the change to be noticed", |cx| {
        d.read_with(cx, |d, _| d.error_for_test().is_some())
    });
    assert!(run_sql(cx, &session, "SELECT a, b FROM phase14_v"));
}

/// The table dialog's Partitioning and Options tabs (PostgreSQL).
#[gpui_kit::test]
fn a_partitioned_table_is_made_with_its_partitions_and_options(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        eprintln!("SKIP: SAVESLOT_TEST_PG_URL not set");
        return;
    };
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    for sql in [
        "DROP SCHEMA IF EXISTS phase14_ui_p CASCADE",
        "CREATE SCHEMA phase14_ui_p",
    ] {
        assert!(run_sql(cx, &session, sql), "{sql}");
    }
    let target = |table: Option<&str>, cx: &mut TestAppContext| TableTarget {
        database: c.conns.read_with(cx, |p, _| p.primary_database()),
        schema: "phase14_ui_p".into(),
        table: table.map(str::to_owned),
    };
    let open = |cx: &mut TestAppContext, target: TableTarget| {
        let conns = c.conns.clone();
        let d = cx
            .update_window(c.window, |_, w, cx| {
                w.close_dialog(cx);
                let d = cx.new(|cx| TableDialog::new(conns, target, w, cx));
                let shown = d.clone();
                w.open_dialog(cx, move |dialog, _, _| dialog.child(shown.clone()));
                d
            })
            .unwrap();
        wait_for(cx, "form", |cx| {
            d.read_with(cx, |d, _| d.preview_for_test().is_some())
        });
        d
    };
    let edit = |cx: &mut TestAppContext,
                d: &Entity<TableDialog>,
                change: fn(&mut saveslot_schema::TableDraft)| {
        cx.update_window(c.window, |_, w, cx| {
            d.update(cx, |d, cx| d.edit_for_test(change, w, cx))
        })
        .unwrap();
    };
    let execute = |cx: &mut TestAppContext, d: &Entity<TableDialog>| {
        let sql = d
            .read_with(cx, |d, _| d.preview_for_test())
            .expect("ready")
            .expect("statements")
            .join(";\n");
        d.update(cx, |d, _| d.confirm_for_test());
        cx.update_window(c.window, |_, w, cx| {
            d.update(cx, |d, cx| d.execute_for_test(w, cx))
        })
        .unwrap();
        wait_for(cx, "history", |cx| {
            cx.read(|cx| {
                cx.global::<crate::state::AppState>()
                    .history
                    .search("", None, 50)
            })
            .iter()
            .any(|h| h.sql == sql && h.outcome == "ok")
        });
        sql
    };

    let create = target(None, cx);
    let d = open(cx, create);
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.type_for_test(Field::Name, "parts", w, cx))
    })
    .unwrap();
    edit(cx, &d, |draft| {
        draft.set_partitioning(Some("range"), "id");
        draft.partitions.push(saveslot_schema::NewPartition {
            name: "parts_low".into(),
            bound: "FOR VALUES FROM (0) TO (100)".into(),
        });
        draft.set_row_security(true);
    });
    let sql = execute(cx, &d);
    assert!(sql.contains("PARTITION BY RANGE (id)"), "{sql}");
    assert!(sql.contains("PARTITION OF"), "{sql}");

    let modify = target(Some("parts"), cx);
    let d = open(cx, modify);
    edit(cx, &d, |draft| {
        draft.partitions.push(saveslot_schema::NewPartition {
            name: "parts_rest".into(),
            bound: "DEFAULT".into(),
        });
        draft.set_force_row_security(true);
    });
    execute(cx, &d);
    assert!(run_sql(
        cx,
        &session,
        "INSERT INTO phase14_ui_p.parts VALUES (5), (500)"
    ));
    assert!(run_sql(
        cx,
        &session,
        "SELECT * FROM phase14_ui_p.parts_rest"
    ));
    assert!(run_sql(cx, &session, "DROP SCHEMA phase14_ui_p CASCADE"));
}

#[gpui_kit::test]
fn a_role_created_with_a_password_logs_in_and_the_password_is_nowhere_else(
    cx: &mut TestAppContext,
) {
    use crate::ui_tests::profile_from;
    const PASSWORD: &str = "Phase15 uI s3cret!";
    let Some((profile, pw)) = profile_from("SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let c = connect_profile(cx, profile.clone(), pw.clone(), |_| {});
    let session = c.conns.read_with(cx, |c, _| c.session.clone());
    let _ = run_sql(cx, &session, "DROP ROLE IF EXISTS phase15_ui_pwrole");
    let database = c.conns.read_with(cx, |c, _| c.profile.database.clone());
    let d = open(cx, &c, ObjectTarget::Roles { database });
    set(cx, &c, &d, "Name", "phase15_ui_pwrole");
    set(cx, &c, &d, "Can log in", "true");
    set(cx, &c, &d, "Password", PASSWORD);
    // The preview and the history hold the masked statement and the run uses the verifier.
    let sql = run(cx, &c, &d);
    assert!(
        sql.contains("PASSWORD '***'") && !sql.contains("Phase15") && !sql.contains("SCRAM"),
        "{sql}"
    );
    let history = cx.read(|cx| {
        cx.global::<crate::state::AppState>()
            .history
            .search("", None, 200)
    });
    assert!(
        history
            .iter()
            .all(|h| !h.sql.contains("SCRAM") && !h.sql.contains(PASSWORD))
    );
    // The password works.
    let admin_profile = profile.clone();
    let mut login = profile;
    login.user = "phase15_ui_pwrole".into();
    let _ = connect_profile(
        cx,
        login,
        Some(saveslot_core::Secret::new(PASSWORD.to_owned())),
        |_| {},
    );
    // The login connection replaced the first one; drop the role from a fresh admin session.
    let admin = connect_profile(cx, admin_profile, pw, |_| {});
    let session = admin.conns.read_with(cx, |c, _| c.session.clone());
    let _ = run_sql(
        cx,
        &session,
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE usename = 'phase15_ui_pwrole'",
    );
    assert!(run_sql(cx, &session, "DROP ROLE phase15_ui_pwrole"));
}

#[gpui_kit::test]
fn read_only_profiles_refuse_the_role_form(cx: &mut TestAppContext) {
    use crate::ui_tests::profile_from;
    let Some((mut profile, pw)) = profile_from("SAVESLOT_TEST_PG_URL") else {
        return;
    };
    profile.read_only = true;
    let c = connect_profile(cx, profile, pw, |_| {});
    let database = c.conns.read_with(cx, |c, _| c.profile.database.clone());
    let d = open(cx, &c, ObjectTarget::Roles { database });
    set(cx, &c, &d, "Name", "phase15_ui_ro");
    assert!(!cx.read(|cx| d.read(cx).can_run_for_test(cx)));
}

#[gpui_kit::test]
fn a_mysql_account_logs_in_and_its_password_is_nowhere_else(cx: &mut TestAppContext) {
    use crate::ui_tests::profile_from;
    const PASSWORD: &str = "Phase16 uI s3cret' \\ !";
    let Some((profile, _)) = profile_from("SAVESLOT_TEST_MYSQL_URL") else {
        return;
    };
    let mut root = profile.clone();
    root.user = "root".into();
    let root_password = Some(saveslot_core::Secret::new("root".to_owned()));
    let c = connect_profile(cx, root.clone(), root_password.clone(), |_| {});
    let session = c.conns.read_with(cx, |c, _| c.session.clone());
    assert!(run_sql(
        cx,
        &session,
        "DROP USER IF EXISTS 'phase16k_ui_user'@'%'"
    ));
    let database = c.conns.read_with(cx, |c, _| c.primary_database());
    let d = open(cx, &c, ObjectTarget::Roles { database });
    set(cx, &c, &d, "Name", "phase16k_ui_user");
    set(cx, &c, &d, "Password", PASSWORD);
    let sql = run(cx, &c, &d);
    assert!(
        sql.contains("IDENTIFIED BY '***'") && !sql.contains("Phase16"),
        "{sql}"
    );
    let history = cx.read(|cx| {
        cx.global::<crate::state::AppState>()
            .history
            .search("", None, 200)
    });
    assert!(history.iter().all(|h| !h.sql.contains("Phase16")));
    // The password works.
    let mut login = profile;
    login.user = "phase16k_ui_user".into();
    login.database = String::new();
    let runtime = cx.read(|cx| cx.global::<crate::state::AppState>().runtime.clone());
    let secret = Some(saveslot_core::Secret::new(PASSWORD.to_owned()));
    cx.foreground_executor()
        .block_on(saveslot_pg::SessionHandle::connect(
            &runtime, &login, secret,
        ))
        .expect("the new account logs in")
        .close();
    assert!(run_sql(cx, &session, "DROP USER 'phase16k_ui_user'@'%'"));
}
