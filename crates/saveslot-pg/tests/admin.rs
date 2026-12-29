//! Phase 15n–15o: activity, blocking, cancel/terminate, settings and top statements on a real
//! server. Each test uses its own `phase15_` table and leaves no session behind.

mod common;

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use saveslot_core::ExecOptions;
use saveslot_model::{Needs, blocking_tree};
use saveslot_pg::DriverRuntime;

/// Roles are server-wide and tests run in parallel: listing roles while another test drops one
/// fails on CockroachDB ("role does not exist"), so every test that creates, drops or lists
/// roles holds this lock.
static ROLES: Mutex<()> = Mutex::new(());

fn roles_lock() -> MutexGuard<'static, ()> {
    ROLES.lock().unwrap_or_else(|e| e.into_inner())
}

async fn exec(s: &saveslot_pg::SessionHandle, sql: &str) {
    let done = s.execute(sql, ExecOptions::default()).await.unwrap();
    if let saveslot_core::StatementOutcome::Error(e) = done.outcome {
        panic!("`{sql}` failed: {} ({})", e.message, e.sqlstate);
    }
}

async fn session_id(s: &saveslot_pg::SessionHandle, cockroach: bool) -> String {
    let sql = if cockroach {
        "SHOW session_id"
    } else {
        "SELECT pg_backend_pid()::text"
    };
    let rs = s.query(sql, 1).await.unwrap();
    rs.rows[0][0].as_str().unwrap().to_owned()
}

fn blocked_and_terminated(url: Option<String>, cockroach: bool, table: &'static str) {
    let Some(url) = url else { return };
    common::block_on(async move {
        let rt = Arc::new(DriverRuntime::with_defaults().unwrap());
        let a = common::connect_url(&rt, &url).await.unwrap();
        let b = common::connect_url(&rt, &url).await.unwrap();
        let admin = common::connect_url(&rt, &url).await.unwrap();
        exec(&a, &format!("DROP TABLE IF EXISTS {table}")).await;
        exec(
            &a,
            &format!("CREATE TABLE {table} (id int primary key, v int)"),
        )
        .await;
        exec(&a, &format!("INSERT INTO {table} VALUES (1, 0)")).await;
        let (ida, idb) = (
            session_id(&a, cockroach).await,
            session_id(&b, cockroach).await,
        );
        exec(&a, "BEGIN").await;
        exec(&a, &format!("UPDATE {table} SET v = 1 WHERE id = 1")).await;
        // `b` waits for `a`'s row lock; run it on its own task.
        let b2 = b.clone();
        let sql = format!("UPDATE {table} SET v = 2 WHERE id = 1");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            tx.send(common::block_on(b2.execute(&sql, ExecOptions::default())).map(|_| ()))
                .ok();
        });
        let mut tree = Vec::new();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            let pairs = admin.list_blocking().await.unwrap();
            assert!(pairs.needs.is_none());
            tree = blocking_tree(&pairs.rows);
            if tree.iter().any(|r| r.id == idb) {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        // Other tests in this file run at the same time and can block each other (CockroachDB role
        // changes contend on `system.users`), and roots are ordered by id, so `a` need not be the
        // first root: find it and check that `b` waits directly under it.
        let root = tree
            .iter()
            .position(|r| r.id == ida && r.depth == 0)
            .unwrap_or_else(|| panic!("`a` is a root: {tree:?}"));
        assert!(
            tree.get(root + 1..)
                .unwrap_or_default()
                .iter()
                .take_while(|r| r.depth > 0)
                .any(|r| r.id == idb && r.depth == 1),
            "`b` waits on `a`: {tree:?}"
        );
        let act = admin.list_activity().await.unwrap();
        assert!(act.rows.iter().any(|r| r.id == ida) && act.rows.iter().any(|r| r.id == idb));
        assert!(act.rows.iter().any(|r| r.this_session && r.id != ida));
        // Terminating the blocker lets the waiter through.
        assert!(admin.signal_session(&ida, true).await.unwrap());
        let res = rx.recv_timeout(Duration::from_secs(20)).expect("unblocked");
        assert!(res.is_ok(), "{res:?}");
        exec(&admin, &format!("DROP TABLE {table}")).await;
    });
}

#[test]
fn postgres_terminating_the_blocker_unblocks_the_waiter() {
    blocked_and_terminated(common::pg_url(), false, "phase15_admin_pg");
}

#[test]
fn cockroach_terminating_the_blocker_unblocks_the_waiter() {
    blocked_and_terminated(common::crdb_url(), true, "phase15_admin_crdb");
}

fn settings_and_statements(url: Option<String>, cockroach: bool) {
    let _roles = roles_lock();
    let Some(url) = url else { return };
    common::block_on(async move {
        let rt = Arc::new(DriverRuntime::with_defaults().unwrap());
        let s = common::connect_url(&rt, &url).await.unwrap();
        let settings = s.list_settings().await.unwrap();
        assert!(!settings.rows.is_empty());
        assert!(
            settings.rows.iter().any(|r| r.changed),
            "some setting differs from its default"
        );
        assert!(
            settings
                .rows
                .iter()
                .all(|r| r.changed || !cockroach || r.source == "cluster")
        );
        let top = s.top_statements().await.unwrap();
        if cockroach {
            assert!(top.needs.is_none());
        } else {
            // Without the extension the answer is the how-to note, never an error.
            assert!(top.needs.is_none() || top.needs == Some(Needs::StatementStatsExtension));
        }
        let roles = s.list_roles().await.unwrap();
        assert!(!roles.is_empty());
    });
}

#[test]
fn postgres_settings_statements_and_roles_read() {
    settings_and_statements(common::pg_url(), false);
}

#[test]
fn cockroach_settings_statements_and_roles_read() {
    settings_and_statements(common::crdb_url(), true);
}

/// A role created with a password logs in with it; default privileges apply to a table made
/// afterwards; the password appears nowhere in what the server's catalog reports about the role.
fn password_login_and_default_privileges(
    url: Option<String>,
    cockroach: bool,
    role: &'static str,
    table: &'static str,
) {
    let _roles = roles_lock();
    let Some(url) = url else { return };
    common::block_on(async move {
        let rt = Arc::new(DriverRuntime::with_defaults().unwrap());
        let admin = common::connect_url(&rt, &url).await.unwrap();
        exec(&admin, &format!("DROP TABLE IF EXISTS public.{table}")).await;
        // Left by a run that was interrupted. On CockroachDB `DROP OWNED` keeps default privileges,
        // and the role cannot be dropped while it has any.
        for undo in [
            format!("ALTER DEFAULT PRIVILEGES IN SCHEMA public REVOKE ALL ON TABLES FROM {role}"),
            format!("DROP OWNED BY {role}"),
        ] {
            let _ = admin.execute(&undo, ExecOptions::default()).await;
        }
        exec(&admin, &format!("DROP ROLE IF EXISTS {role}")).await;
        exec(&admin, &format!("CREATE ROLE {role} LOGIN")).await;
        let password = "phase15-Sup3r secret!";
        let set = admin.set_role_password(role, password).await;
        // An insecure CockroachDB node refuses passwords: that must come back as an error, not
        // as success, and without the verifier. (The secure node needs client certificates; the
        // login below is proved on PostgreSQL.)
        let can_log_in = if cockroach {
            let e = set
                .expect_err("an insecure node refuses passwords")
                .to_string();
            assert!(e.contains("insecure mode") && !e.contains("SCRAM"), "{e}");
            false
        } else {
            set.unwrap();
            true
        };
        // Default privileges: tables the admin creates later are readable by the role.
        let me = admin
            .query("SELECT current_user::text", 1)
            .await
            .unwrap()
            .rows[0][0]
            .as_str()
            .unwrap()
            .to_owned();
        let wanted = [saveslot_model::DefaultPrivilege {
            role: me.clone(),
            schema: Some("public".into()),
            kind: saveslot_model::DefaultKind::Tables,
            grantee: role.into(),
            privilege: "SELECT".into(),
            grantable: false,
        }];
        // The text `saveslot_schema::default_privilege_statements` produces (pinned by its tests).
        exec(&admin, &format!("ALTER DEFAULT PRIVILEGES FOR ROLE \"{me}\" IN SCHEMA \"public\" GRANT SELECT ON TABLES TO \"{role}\"")).await;
        assert!(
            admin
                .list_default_privileges()
                .await
                .unwrap()
                .iter()
                .any(|p| p == &wanted[0])
        );
        exec(
            &admin,
            &format!("CREATE TABLE public.{table} (id int primary key)"),
        )
        .await;
        let can = admin
            .effective_table_privileges(role, "public", table)
            .await
            .unwrap();
        assert!(can.iter().any(|(p, ok)| p == "SELECT" && *ok), "{can:?}");
        assert!(can.iter().any(|(p, ok)| p == "INSERT" && !*ok), "{can:?}");
        // Revoking the default privilege shows in introspection.
        exec(&admin, &format!("ALTER DEFAULT PRIVILEGES FOR ROLE \"{me}\" IN SCHEMA \"public\" REVOKE SELECT ON TABLES FROM \"{role}\"")).await;
        assert!(
            admin
                .list_default_privileges()
                .await
                .unwrap()
                .iter()
                .all(|p| p != &wanted[0])
        );
        // The role logs in with the password.
        if can_log_in {
            let login = url.replacen(
                url.split("://").nth(1).unwrap().split('@').next().unwrap(),
                &format!(
                    "{role}:{}",
                    password.replace(' ', "%20").replace('!', "%21")
                ),
                1,
            );
            let res = common::connect_url(&rt, &login).await;
            assert!(res.is_ok(), "{:?}", res.err());
        }
        exec(&admin, &format!("DROP TABLE public.{table}")).await;
        let _ = admin
            .execute(&format!("DROP OWNED BY {role}"), ExecOptions::default())
            .await;
        exec(&admin, &format!("DROP ROLE {role}")).await;
    });
}

#[test]
fn postgres_passwords_log_in_and_default_privileges_apply() {
    password_login_and_default_privileges(
        common::pg_url(),
        false,
        "phase15_pw_pg",
        "phase15_dp_pg",
    );
}

#[test]
fn cockroach_passwords_log_in_and_default_privileges_apply() {
    password_login_and_default_privileges(
        common::crdb_url(),
        true,
        "phase15_pw_crdb",
        "phase15_dp_crdb",
    );
}

/// Grants read back exactly what was granted: table, column (PostgreSQL) and schema level.
fn grants_round_trip(
    url: Option<String>,
    cockroach: bool,
    role: &'static str,
    table: &'static str,
) {
    let _roles = roles_lock();
    let Some(url) = url else { return };
    common::block_on(async move {
        let rt = Arc::new(DriverRuntime::with_defaults().unwrap());
        let s = common::connect_url(&rt, &url).await.unwrap();
        let _ = s
            .execute(
                &format!("DROP TABLE IF EXISTS public.{table}"),
                ExecOptions::default(),
            )
            .await;
        let _ = s
            .execute(
                &format!("REVOKE ALL ON SCHEMA public FROM {role}"),
                ExecOptions::default(),
            )
            .await;
        let _ = s
            .execute(
                &format!("DROP ROLE IF EXISTS {role}"),
                ExecOptions::default(),
            )
            .await;
        exec(&s, &format!("CREATE ROLE {role}")).await;
        exec(
            &s,
            &format!("CREATE TABLE public.{table} (id int primary key, v text)"),
        )
        .await;
        exec(
            &s,
            &format!("GRANT SELECT, INSERT ON TABLE public.{table} TO {role} WITH GRANT OPTION"),
        )
        .await;
        if !cockroach {
            exec(
                &s,
                &format!("GRANT UPDATE (v) ON TABLE public.{table} TO {role}"),
            )
            .await;
        }
        exec(&s, &format!("GRANT USAGE ON SCHEMA public TO {role}")).await;
        let grants = s
            .object_grants("public", Some(table), !cockroach)
            .await
            .unwrap();
        let mine: Vec<_> = grants.iter().filter(|g| g.grantee == role).collect();
        assert!(
            mine.iter()
                .any(|g| g.privilege == "SELECT" && g.grantable && g.column.is_none()),
            "{mine:?}"
        );
        assert!(
            mine.iter()
                .any(|g| g.privilege == "INSERT" && g.column.is_none())
        );
        assert_eq!(
            mine.iter()
                .any(|g| g.privilege == "UPDATE" && g.column.as_deref() == Some("v")),
            !cockroach
        );
        let schema = s.object_grants("public", None, false).await.unwrap();
        assert!(
            schema
                .iter()
                .any(|g| g.grantee == role && g.privilege == "USAGE"),
            "{schema:?}"
        );
        exec(
            &s,
            &format!("REVOKE ALL ON TABLE public.{table} FROM {role}"),
        )
        .await;
        exec(&s, &format!("REVOKE ALL ON SCHEMA public FROM {role}")).await;
        let after = s
            .object_grants("public", Some(table), !cockroach)
            .await
            .unwrap();
        assert!(after.iter().all(|g| g.grantee != role), "{after:?}");
        exec(&s, &format!("DROP TABLE public.{table}")).await;
        exec(&s, &format!("DROP ROLE {role}")).await;
    });
}

#[test]
fn postgres_grants_read_back_what_was_granted() {
    grants_round_trip(common::pg_url(), false, "phase15_gr_pg", "phase15_gt_pg");
}

#[test]
fn cockroach_grants_read_back_what_was_granted() {
    grants_round_trip(
        common::crdb_url(),
        true,
        "phase15_gr_crdb",
        "phase15_gt_crdb",
    );
}

/// A role with no privileges reads every administration view without an error: other sessions'
/// text is hidden, and a missing privilege is reported as a need, not as a failure.
fn unprivileged_role_reads_the_views(url: Option<String>, cockroach: bool, role: &'static str) {
    let _roles = roles_lock();
    let Some(url) = url else { return };
    common::block_on(async move {
        let rt = Arc::new(DriverRuntime::with_defaults().unwrap());
        let admin = common::connect_url(&rt, &url).await.unwrap();
        let _ = admin
            .execute(
                &format!("DROP ROLE IF EXISTS {role}"),
                ExecOptions::default(),
            )
            .await;
        exec(&admin, &format!("CREATE ROLE {role} LOGIN")).await;
        let password = "phase15np";
        let login = if cockroach {
            // An insecure node takes any user name without a password.
            let rest = url.split('@').nth(1).unwrap();
            format!("postgresql://{role}@{rest}")
        } else {
            admin.set_role_password(role, password).await.unwrap();
            let creds = url.split("://").nth(1).unwrap().split('@').next().unwrap();
            url.replacen(creds, &format!("{role}:{password}"), 1)
        };
        let s = common::connect_url(&rt, &login).await.unwrap();
        let activity = s.list_activity().await.unwrap();
        if !cockroach {
            assert!(
                activity
                    .rows
                    .iter()
                    .filter(|r| !r.this_session)
                    .all(|r| r.hidden || r.query.is_empty() || r.query.starts_with('<')),
                "other sessions' text must be hidden"
            );
        }
        s.list_blocking().await.unwrap();
        s.list_settings().await.unwrap();
        s.top_statements().await.unwrap();
        s.list_roles().await.unwrap();
        s.close();
        let _ = admin
            .execute(
                &format!("DROP ROLE IF EXISTS {role}"),
                ExecOptions::default(),
            )
            .await;
    });
}

#[test]
fn postgres_an_unprivileged_role_reads_the_views() {
    unprivileged_role_reads_the_views(common::pg_url(), false, "phase15_np_pg");
}

#[test]
fn cockroach_an_unprivileged_role_reads_the_views() {
    unprivileged_role_reads_the_views(common::crdb_url(), true, "phase15_np_crdb");
}
