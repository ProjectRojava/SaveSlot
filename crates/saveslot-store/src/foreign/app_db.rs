//! Beekeeper Studio's `app.db`. It may be open in Beekeeper Studio, and versions differ in their
//! columns.

use std::path::Path;

use rusqlite::types::ValueRef;
use rusqlite::{Connection, Row};
use saveslot_core::foreign::{BeekeeperFolder, BeekeeperRow};

use super::ForeignError;
use crate::newer::open_to_read;

/// Beekeeper Studio keeps its query history in the same file.
pub(super) const MAX_DATABASE: u64 = 256 * 1024 * 1024;

/// What is asked for, in the order [`connection`] reads it. The columns it encrypts stay out.
const COLUMNS: [&str; 20] = [
    "id",
    "name",
    "connectionType",
    "host",
    "port",
    "username",
    "defaultDatabase",
    "socketPathEnabled",
    "socketPath",
    "ssl",
    "sslCaFile",
    "sslCertFile",
    "sslKeyFile",
    "sslRejectUnauthorized",
    "sshEnabled",
    "readOnlyMode",
    "labelColor",
    "options",
    "connectionFolderId",
    "workspaceId",
];

/// Asks for the columns that are in `there`, and has nothing in place of the others.
pub(super) fn query(there: &[String]) -> String {
    let columns: Vec<String> = COLUMNS
        .iter()
        .map(|column| {
            if there.iter().any(|t| t == column) {
                format!("\"{column}\"")
            } else {
                "NULL".to_owned()
            }
        })
        .collect();
    format!(
        "SELECT {} FROM saved_connection ORDER BY 1",
        columns.join(", ")
    )
}

pub(super) fn read(path: &Path) -> Result<(Vec<BeekeeperRow>, Vec<BeekeeperFolder>), ForeignError> {
    if std::fs::metadata(path)?.len() > MAX_DATABASE {
        return Err(ForeignError::TooLarge);
    }
    let conn = open_to_read(path).ok_or(ForeignError::Damaged)?;
    let there = columns(&conn, "saved_connection").map_err(|_| ForeignError::Damaged)?;
    if !there.iter().any(|c| c == "connectionType") {
        return Err(ForeignError::NotRecognised);
    }
    let rows = all(&conn, &query(&there), connection).map_err(|_| ForeignError::Damaged)?;
    // Older versions have none. The connections count more than the folders they are in.
    let has_folders = columns(&conn, "connection_folder").is_ok_and(|c| !c.is_empty());
    if !has_folders {
        return Ok((rows, Vec::new()));
    }
    let folders = all(
        &conn,
        "SELECT id, name, parentId FROM connection_folder",
        |row| {
            Ok(BeekeeperFolder {
                id: number(row, 0)?.unwrap_or_default(),
                name: text(row, 1)?.unwrap_or_default(),
                parent: number(row, 2)?,
            })
        },
    )
    .unwrap_or_default();
    Ok((rows, folders))
}

fn all<T>(
    conn: &Connection,
    query: &str,
    read: impl Fn(&Row<'_>) -> rusqlite::Result<T>,
) -> rusqlite::Result<Vec<T>> {
    conn.prepare(query)?.query_map([], read)?.collect()
}

/// None for a view: the file may be anybody's, and a view can run for ever.
fn columns(conn: &Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    conn.prepare(
        "SELECT name FROM pragma_table_info(?1) WHERE EXISTS
             (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
    )?
    .query_map([table], |row| row.get(0))?
    .collect()
}

/// SQLite keeps any value in any column, so one of another type counts as none.
fn text(row: &Row<'_>, at: usize) -> rusqlite::Result<Option<String>> {
    Ok(match row.get_ref(at)? {
        ValueRef::Text(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        _ => None,
    })
}

fn number(row: &Row<'_>, at: usize) -> rusqlite::Result<Option<i64>> {
    Ok(match row.get_ref(at)? {
        ValueRef::Integer(n) => Some(n),
        _ => None,
    })
}

fn connection(row: &Row<'_>) -> rusqlite::Result<BeekeeperRow> {
    let is_on = |at| number(row, at).map(|n| n.is_some_and(|n| n != 0));
    Ok(BeekeeperRow {
        id: number(row, 0)?.unwrap_or_default(),
        name: text(row, 1)?,
        kind: text(row, 2)?,
        host: text(row, 3)?,
        port: number(row, 4)?,
        username: text(row, 5)?,
        database: text(row, 6)?,
        socket_on: is_on(7)?,
        socket: text(row, 8)?,
        ssl: is_on(9)?,
        ca: text(row, 10)?,
        cert: text(row, 11)?,
        key: text(row, 12)?,
        // On unless it says otherwise.
        check_certificate: number(row, 13)? != Some(0),
        ssh: is_on(14)?,
        read_only: is_on(15)?,
        colour: text(row, 16)?,
        options: text(row, 17)?,
        folder: number(row, 18)?,
        workspace: number(row, 19)?,
    })
}
