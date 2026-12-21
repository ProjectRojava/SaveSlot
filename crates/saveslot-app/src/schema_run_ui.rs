//! What the schema dialogs share (Phase 14k): whether the guard rules let a change run, and what
//! is recorded once it has.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::{App, Entity};
use saveslot_core::{
    EnvTag, GuardAction, GuardClass, GuardRules, SchemaError, SchemaOutcome, SchemaStatement,
};
use saveslot_store::HistoryEntry;

use crate::profile_connections::ProfileConnections;
use crate::state::AppState;

/// What the guard rules say about running `statements`. A statement that destroys something
/// counts as a drop; production always asks, whatever the rules say (CLAUDE.md §5).
pub fn guard(env: EnvTag, statements: Option<&[SchemaStatement]>, cx: &App) -> GuardAction {
    let destructive = statements.is_some_and(|s| s.iter().any(|s| s.destructive.is_some()));
    let class = if destructive {
        GuardClass::Drop
    } else {
        GuardClass::Ddl
    };
    let rules = GuardRules::from_settings(&cx.global::<AppState>().settings.user.guard);
    match rules.action(env, class) {
        GuardAction::Allow if env == EnvTag::Prod => GuardAction::Confirm,
        action => action,
    }
}

pub fn script_text(statements: &[SchemaStatement]) -> String {
    statements
        .iter()
        .map(|s| format!("{}\n", s.script()))
        .collect()
}

/// Write the history line of a run and, when the server may have changed, mark `schemas` (all
/// of the database when `None`) to be read again.
pub fn record(
    conns: &Entity<ProfileConnections>,
    database: &str,
    schemas: Option<&[String]>,
    sql: String,
    duration: Duration,
    res: &Result<SchemaOutcome, SchemaError>,
    cx: &mut App,
) {
    let changed = match res {
        Ok(_) | Err(SchemaError::Ambiguous { .. }) => true,
        Err(SchemaError::Db { applied, .. }) => *applied > 0,
        Err(_) => false,
    };
    let outcome = match res {
        Ok(_) => "ok",
        Err(SchemaError::Ambiguous { .. }) => "unknown",
        Err(_) => "error",
    };
    conns.update(cx, |c, cx| {
        let entry = HistoryEntry {
            ts: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            profile_id: c.profile.id.to_string(),
            database: database.to_owned(),
            sql,
            duration_ms: u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
            outcome: outcome.into(),
            rows: None,
            truncated: false,
        };
        if let Err(e) = cx.global::<AppState>().history.append(entry) {
            tracing::warn!(error = %e, "could not write query history");
        }
        if changed {
            c.ddl_executed(database, schemas, cx);
        }
    });
}

/// A failed run in words: what stayed applied, and what to check after a lost connection.
pub fn failure_text(e: &SchemaError) -> String {
    match e {
        SchemaError::Ambiguous { .. } => {
            format!("{e}. The explorer is being read again: check it before retrying.")
        }
        SchemaError::Db {
            statement, applied, ..
        } => format!(
            "Statement {} failed: {e}. {applied} statement(s) stay applied.",
            statement + 1
        ),
        _ => e.to_string(),
    }
}
