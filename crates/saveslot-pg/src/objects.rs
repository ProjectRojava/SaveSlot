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
        let result = self
            .query(
                "SELECT rolname, rolcanlogin, rolsuper, rolcreatedb, rolcreaterole \
                 FROM pg_catalog.pg_roles WHERE rolname NOT LIKE 'pg\\_%' ORDER BY rolname",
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
