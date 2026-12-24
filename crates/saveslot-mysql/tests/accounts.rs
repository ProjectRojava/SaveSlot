//! The account list of a server (phase 16d): read when the session may read `mysql.user`, and
//! left out with a note, never an error, when it may not. The test servers' root password is
//! `root` (`dev/docker-compose.yml`); the accounts made here are `phase16_acct_*` and dropped.

use saveslot_core::{ConnectionProfile, Secret};
use saveslot_mysql::{Accounts, Connection, list_accounts};

fn urls() -> Vec<(&'static str, String)> {
    ["SAVESLOT_TEST_MYSQL_URL", "SAVESLOT_TEST_MARIADB_URL"]
        .into_iter()
        .filter_map(
            |var| match std::env::var(var).ok().filter(|u| !u.is_empty()) {
                Some(url) => Some((var, url)),
                None => {
                    eprintln!("SKIP {var} is not set");
                    None
                }
            },
        )
        .collect()
}

async fn connect(url: &str, user: Option<(&str, &str)>) -> Connection {
    let (mut profile, password) = ConnectionProfile::from_url(url).expect("test URL parses");
    let mut password = password.map(Secret::new);
    if let Some((name, pass)) = user {
        profile.user = name.into();
        password = Some(Secret::new(pass));
    }
    Connection::connect(&profile, password)
        .await
        .expect("the test server accepts the connection")
}

#[tokio::test]
async fn a_privileged_session_lists_users_and_roles() {
    for (var, url) in urls() {
        let mut root = connect(&url, Some(("root", "root"))).await;
        for sql in [
            "DROP USER IF EXISTS 'phase16_acct_user'@'%'",
            "DROP ROLE IF EXISTS phase16_acct_granted",
            "DROP ROLE IF EXISTS phase16_acct_free",
            "CREATE USER 'phase16_acct_user'@'%' IDENTIFIED BY 'pw'",
            "CREATE ROLE phase16_acct_granted",
            "CREATE ROLE phase16_acct_free",
            "GRANT phase16_acct_granted TO 'phase16_acct_user'@'%'",
        ] {
            root.query(sql)
                .await
                .unwrap_or_else(|e| panic!("{var}: {sql}: {e}"));
        }
        let Accounts::Listed(found) = list_accounts(&mut root).await.expect("accounts") else {
            panic!("{var}: root may read the account tables")
        };
        let find = |name: &str| found.iter().find(|a| a.user == name);
        let user = find("phase16_acct_user").expect("the user is listed");
        assert!(!user.role && user.host == "%", "{var}: {user:?}");
        assert!(
            find("phase16_acct_granted").is_some_and(|a| a.role),
            "{var}: a granted role"
        );
        assert!(
            find("phase16_acct_free").is_some_and(|a| a.role),
            "{var}: a role nobody holds"
        );
        assert!(
            find("saveslot").is_some_and(|a| !a.role),
            "{var}: the test user"
        );
        for sql in [
            "DROP USER 'phase16_acct_user'@'%'",
            "DROP ROLE phase16_acct_granted",
            "DROP ROLE phase16_acct_free",
        ] {
            root.query(sql)
                .await
                .unwrap_or_else(|e| panic!("{var}: {sql}: {e}"));
        }
    }
}

#[tokio::test]
async fn a_session_that_cannot_read_the_account_tables_gets_a_note() {
    for (var, url) in urls() {
        let mut conn = connect(&url, None).await;
        match list_accounts(&mut conn).await.expect("not an error") {
            Accounts::Skipped(note) => {
                assert!(note.contains("not listed"), "{var}: {note}");
                assert!(
                    !note.contains("saveslot:saveslot"),
                    "{var}: no credentials in the note"
                );
            }
            Accounts::Listed(found) => {
                panic!("{var}: the test user listed {} accounts", found.len())
            }
        }
        // The session is still usable after the refused query.
        assert!(conn.query("SELECT 1").await.is_ok(), "{var}");
    }
}
