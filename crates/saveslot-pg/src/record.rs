//! Recording a PL/pgSQL run (Phase 17l, ADR-106): which routines a run may reach, and the run
//! itself, on a connection of its own.

use std::collections::BTreeSet;

use saveslot_core::recording::Argument;
use saveslot_core::{Cell, CoreError};
use saveslot_model::ObjectKind;

use crate::session::SessionHandle;

mod run;

pub use run::{CopyToRun, NotRun, RecordError, RecordRequest, RecordRun, check_statement, record};

/// Routines one run records at most, with the one it starts from.
pub const MOST_ROUTINES: usize = 50;

/// Names as a body has them: the schema if it is written, and the name.
pub type Names = BTreeSet<(Option<String>, String)>;

/// The routines and the tables written to that a text names.
pub type Reads<'a> = &'a (dyn Fn(&str) -> (Names, Names) + Send + Sync);

/// Why the user may not replace a routine, and so not record it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MayNot {
    /// It belongs to this role.
    NotOwner(String),
    /// Nothing may be created in this schema.
    NoCreate(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerRoutine {
    pub oid: u32,
    pub schema: String,
    pub name: String,
    /// The input arguments.
    pub arguments: Vec<Argument>,
    pub kind: ObjectKind,
    pub definition: String,
    pub may_replace: Result<(), MayNot>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// The routine that was asked for, as it is on the server.
    pub root: Option<ServerRoutine>,
    pub others: Vec<ServerRoutine>,
    /// There are more than [`MOST_ROUTINES`].
    pub more: bool,
    /// The server writes `INFO` messages, and so every value, to its log.
    pub values_are_logged: bool,
}

fn as_json(names: &Names) -> String {
    serde_json::to_string(names).unwrap_or_else(|_| "[]".to_owned())
}

/// `[[schema, type], …]`
fn arguments(json: &str) -> Option<Vec<Argument>> {
    let arguments: Vec<(String, String)> = serde_json::from_str(json).ok()?;
    let argument = |(schema, shown)| Argument { schema, shown };
    Some(arguments.into_iter().map(argument).collect())
}

fn routine(row: &[Cell]) -> Option<ServerRoutine> {
    let text = |i: usize| match row.get(i) {
        Some(Cell::Text(t)) => Some(t.to_string()),
        _ => None,
    };
    let schema = text(1)?;
    let may_replace = match (text(7)?.as_str(), text(8)?.as_str()) {
        ("true", "true") => Ok(()),
        ("true", _) => Err(MayNot::NoCreate(schema.clone())),
        _ => Err(MayNot::NotOwner(text(6)?)),
    };
    Some(ServerRoutine {
        oid: text(0)?.parse().ok()?,
        schema,
        name: text(2)?,
        arguments: arguments(&text(5)?)?,
        kind: match text(3)?.as_str() {
            "p" => ObjectKind::Procedure,
            _ => ObjectKind::Function,
        },
        definition: text(4)?,
        may_replace,
    })
}

/// Whether the setting `log_min_messages` lets `INFO` through. Newer servers take a list with a
/// level for each kind of process.
fn logs_info(setting: &str) -> bool {
    setting
        .split([',', ':'])
        .map(|part| part.trim().to_ascii_lowercase())
        .any(|level| level == "info" || level.starts_with("debug"))
}

/// The PL/pgSQL routines that `text` reaches, and those they reach, fresh from the server. `root`
/// is the routine `text` belongs to, if it is on the server.
pub async fn find_routines(
    session: &SessionHandle,
    root: Option<u32>,
    text: &str,
    read: Reads<'_>,
) -> Result<Found, CoreError> {
    let mut found = Found::default();
    let setting = session.query("SHOW log_min_messages", 1).await?;
    if let Some(Cell::Text(t)) = setting.rows.first().and_then(|r| r.first()) {
        found.values_are_logged = logs_info(t);
    }
    let root_oid = root.map_or_else(String::new, |oid| oid.to_string());
    let (mut routines, mut tables) = read(text);
    let (mut asked_routines, mut asked_tables) = (Names::new(), Names::new());
    let mut first = true;
    while first || !routines.is_empty() || !tables.is_empty() {
        first = false;
        let rows = session
            .query_params(
                include_str!("queries/pg/recordable.sql"),
                vec![root_oid.clone(), as_json(&routines), as_json(&tables)],
            )
            .await?;
        asked_routines.append(&mut routines);
        asked_tables.append(&mut tables);
        for r in rows.rows.iter().filter_map(|row| routine(row)) {
            if Some(r.oid) == root {
                found.root = Some(r);
                continue;
            }
            if found.others.iter().any(|o| o.oid == r.oid) {
                continue;
            }
            if found.others.len() + 1 >= MOST_ROUTINES {
                found.more = true;
                return Ok(found);
            }
            let (r2, t2) = read(&r.definition);
            routines.extend(r2.difference(&asked_routines).cloned());
            tables.extend(t2.difference(&asked_tables).cloned());
            found.others.push(r);
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_level_says_whether_values_are_logged() {
        for (setting, logged) in [
            ("warning", false),
            ("log", false),
            ("notice", false),
            ("info", true),
            ("debug2", true),
            ("warning, backend:debug1", true),
        ] {
            assert_eq!(logs_info(setting), logged, "{setting}");
        }
    }
}
