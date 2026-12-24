//! What the object dialogs offer that the object model does not hold (Phase 14k): the server's
//! roles and the extensions it can install.

use saveslot_core::{Cell, CoreError, ResultSet};

use crate::SessionHandle;

/// Rows asked for: far more roles or extension versions than a list can show.
const MOST: usize = 5000;

/// A role and its attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleInfo {
    pub name: String,
    pub login: bool,
    pub superuser: bool,
    pub create_database: bool,
    pub create_role: bool,
    pub replication: bool,
    pub bypass_rls: bool,
    pub connection_limit: Option<i64>,
    pub valid_until: Option<String>,
    pub member_of: Vec<String>,
}

fn text(result: &ResultSet, row: usize, column: usize) -> String {
    match result.rows.get(row).and_then(|r| r.get(column)) {
        Some(Cell::Text(t)) => t.to_string(),
        _ => String::new(),
    }
}

impl SessionHandle {
    /// The roles of the server, without the built-in `pg_` ones.
    pub async fn roles(&self) -> Result<Vec<RoleInfo>, CoreError> {
        if self.is_mysql_family() {
            let accounts = self.list_roles().await?;
            return Ok(accounts
                .into_iter()
                .map(|a| RoleInfo {
                    name: a.name,
                    login: a.login,
                    superuser: false,
                    create_database: false,
                    create_role: false,
                    replication: false,
                    bypass_rls: false,
                    connection_limit: None,
                    valid_until: None,
                    member_of: a.member_of.into_iter().map(|m| m.role).collect(),
                })
                .collect());
        }
        let result = self
            .query(
                "SELECT rolname, rolcanlogin, rolsuper, rolcreatedb, rolcreaterole, rolreplication, \
                 rolbypassrls, rolconnlimit, coalesce(rolvaliduntil::text, ''), \
                 coalesce((SELECT string_agg(g.rolname, ',' ORDER BY g.rolname) \
                           FROM pg_catalog.pg_auth_members m JOIN pg_catalog.pg_roles g ON g.oid = m.roleid \
                           WHERE m.member = r.oid), '') \
                 FROM pg_catalog.pg_roles r WHERE rolname NOT LIKE 'pg\\_%' ORDER BY rolname",
                MOST,
            )
            .await?;
        let flag = |row, column| text(&result, row, column) == "t";
        Ok((0..result.rows.len())
            .map(|row| RoleInfo {
                name: text(&result, row, 0),
                login: flag(row, 1),
                superuser: flag(row, 2),
                create_database: flag(row, 3),
                create_role: flag(row, 4),
                replication: flag(row, 5),
                bypass_rls: flag(row, 6),
                connection_limit: text(&result, row, 7).parse().ok().filter(|n: &i64| *n >= 0),
                valid_until: Some(text(&result, row, 8)).filter(|v| !v.is_empty()),
                member_of: text(&result, row, 9)
                    .split(',')
                    .filter(|r| !r.is_empty())
                    .map(str::to_owned)
                    .collect(),
            })
            .collect())
    }

    /// `(name, versions)` of the extensions that are available and not installed, and every
    /// version of those that are (to update to).
    pub async fn available_extensions(&self) -> Result<Vec<(String, Vec<String>)>, CoreError> {
        let result = self
            .query(
                "SELECT name, version FROM pg_catalog.pg_available_extension_versions \
                 ORDER BY name, version",
                MOST,
            )
            .await?;
        let mut out: Vec<(String, Vec<String>)> = Vec::new();
        for row in 0..result.rows.len() {
            let (name, version) = (text(&result, row, 0), text(&result, row, 1));
            match out.last_mut().filter(|(n, _)| *n == name) {
                Some((_, versions)) => versions.push(version),
                None => out.push((name, vec![version])),
            }
        }
        Ok(out)
    }
}
