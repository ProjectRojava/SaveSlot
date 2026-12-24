//! Accounts, roles and grants on MySQL and MariaDB (16k): what the grants editor and the role
//! dialog write runs, and reads back.

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets};
use saveslot_core::{Capabilities, EngineKind, SchemaStatement};
use saveslot_model::{Grant, Needs, RoleInfo};
use saveslot_pg::SessionHandle;
use saveslot_schema::{GrantKind, GrantsEditor, MYSQL_PASSWORD_MASK, Role, role_statements};

fn run(t: &Target, s: &SessionHandle, statements: Vec<SchemaStatement>) {
    let sql: Vec<String> = statements.iter().map(|s| s.sql.clone()).collect();
    block_on(s.run_schema(statements))
        .unwrap_or_else(|e| panic!("{}: {sql:?} failed: {e}", t.name()));
}

fn editor(
    t: &Target,
    s: &SessionHandle,
    kind: GrantKind,
    schema: &str,
    table: Option<&str>,
) -> (GrantsEditor, Vec<Grant>) {
    let grants = block_on(s.object_grants(schema, table, false)).expect("grants");
    let roles = block_on(s.list_roles())
        .expect("roles")
        .into_iter()
        .map(|r| r.name)
        .collect();
    let mut e = GrantsEditor::new(t.engine, kind, schema, table, grants.clone(), roles, false)
        .expect("an editor");
    if table.is_none() {
        let form = block_on(s.schema_grant_form(schema)).expect("how to write the database");
        e = e.with_schema_form(form.escape, form.literal_for);
    }
    (e, grants)
}

fn held(grants: &[Grant], who: &str) -> Vec<String> {
    let mut out: Vec<String> = grants
        .iter()
        .filter(|g| g.grantee == who)
        .map(|g| g.privilege.clone())
        .collect();
    out.sort();
    out
}

#[test]
fn accounts_are_made_listed_and_granted_on_tables_and_databases() {
    for t in targets() {
        if !MYSQL_FAMILY.contains(&t.engine) {
            continue;
        }
        let name = t.name();
        assert!(
            t.engine
                .capabilities()
                .contains(Capabilities::ACCOUNTS_WITH_HOSTS)
        );
        let root = t.root_session();
        let user = "phase16k_u@%";
        let role = if t.engine == EngineKind::MariaDb {
            "phase16k_r@"
        } else {
            "phase16k_r@%"
        };
        for sql in [
            "DROP USER IF EXISTS 'phase16k_u'@'%'",
            "DROP ROLE IF EXISTS phase16k_r",
            "DROP TABLE IF EXISTS phase16k_g",
            "CREATE TABLE phase16k_g (id int primary key)",
        ] {
            ok(&t, &exec(&root, sql), sql);
        }
        let database = t.create_private_database("phase16k_db");
        drop(database);

        // The role, then an account that is a member of it, as the role dialog writes them.
        let new_role = Role {
            name: "phase16k_r".into(),
            ..Role::default()
        };
        run(
            &t,
            &root,
            role_statements(t.engine, None, &new_role).unwrap(),
        );
        let account = Role {
            name: "phase16k_u".into(),
            login: true,
            member_of: vec![role.to_owned()],
            set_password: true,
            ..Role::default()
        };
        let statements = role_statements(t.engine, None, &account)
            .unwrap()
            .into_iter()
            .map(|mut s| {
                s.sql = s
                    .sql
                    .replace(MYSQL_PASSWORD_MASK, "IDENTIFIED BY 'phase16k-Pw1!'");
                s
            })
            .collect();
        run(&t, &root, statements);

        let roles = block_on(root.list_roles()).expect("roles");
        let find = |n: &str| -> &RoleInfo {
            roles
                .iter()
                .find(|r| r.name == n)
                .unwrap_or_else(|| panic!("{name}: {n} is listed: {roles:?}"))
        };
        assert!(find(user).login, "{name}");
        assert!(!find(role).login, "{name}");
        assert_eq!(
            find(user)
                .member_of
                .iter()
                .map(|m| m.role.as_str())
                .collect::<Vec<_>>(),
            [role],
            "{name}"
        );
        let offered = block_on(root.roles()).expect("the dialog's list");
        let listed = offered.iter().find(|r| r.name == user).expect("listed");
        assert_eq!(listed.member_of, [role], "{name}");

        for (kind, schema, table) in [
            (GrantKind::Relation, t.database(), Some("phase16k_g")),
            // `_` is a wildcard in a database grant unless it is escaped.
            (GrantKind::Schema, "phase16k_db", None),
        ] {
            let (mut e, before) = editor(&t, &root, kind, schema, table);
            assert!(held(&before, user).is_empty(), "{name}: {before:?}");
            for p in ["SELECT", "INSERT", "GRANT OPTION"] {
                e.cycle(user, p);
            }
            e.cycle(role, "SELECT");
            run(&t, &root, e.statements().unwrap());
            if table.is_none() {
                // Stored escaped, so it cannot also reach a database like `phase16kXdb`.
                let stored = block_on(root.query_params(
                    "SELECT DISTINCT TABLE_SCHEMA FROM information_schema.SCHEMA_PRIVILEGES WHERE GRANTEE = $1",
                    vec!["'phase16k_u'@'%'".to_owned()],
                ))
                .expect("stored names");
                assert_eq!(
                    stored
                        .rows
                        .iter()
                        .filter_map(|r| r[0].as_str())
                        .collect::<Vec<_>>(),
                    [r"phase16k\_db"],
                    "{name}"
                );
            }

            let (mut e, after) = editor(&t, &root, kind, schema, table);
            assert_eq!(
                held(&after, user),
                ["GRANT OPTION", "INSERT", "SELECT"],
                "{name}"
            );
            assert_eq!(held(&after, role), ["SELECT"], "{name}");
            e.cycle(user, "INSERT");
            e.cycle(user, "GRANT OPTION");
            run(&t, &root, e.statements().unwrap());

            let (mut e, after) = editor(&t, &root, kind, schema, table);
            assert_eq!(held(&after, user), ["SELECT"], "{name}");
            e.cycle(user, "SELECT");
            e.cycle(role, "SELECT");
            run(&t, &root, e.statements().unwrap());
        }

        // The limited user is told what it may not read, not shown an empty server.
        let limited = t.connect();
        let denied = block_on(limited.list_roles()).expect_err("no account tables");
        assert!(denied.to_string().contains("accounts"), "{name}: {denied}");
        let view = block_on(limited.role_overview()).expect("a note");
        assert_eq!(view.needs, Some(Needs::AccountTables), "{name}");

        let changed = Role {
            member_of: Vec::new(),
            login: false,
            set_password: false,
            ..find(user).clone_role()
        };
        let old = find(user).clone_role();
        run(
            &t,
            &root,
            role_statements(t.engine, Some(&old), &changed).unwrap(),
        );
        let roles = block_on(root.list_roles()).expect("roles");
        let now = roles.iter().find(|r| r.name == user).expect("still there");
        assert!(!now.login && now.member_of.is_empty(), "{name}: {now:?}");

        for sql in [
            "DROP USER 'phase16k_u'@'%'",
            "DROP ROLE phase16k_r",
            "DROP TABLE phase16k_g",
        ] {
            ok(&t, &exec(&root, sql), sql);
        }
        t.drop_private_database("phase16k_db");
    }
}

trait CloneRole {
    fn clone_role(&self) -> Role;
}

impl CloneRole for RoleInfo {
    fn clone_role(&self) -> Role {
        Role {
            name: self.name.clone(),
            login: self.login,
            member_of: self.member_of.iter().map(|m| m.role.clone()).collect(),
            ..Role::default()
        }
    }
}
