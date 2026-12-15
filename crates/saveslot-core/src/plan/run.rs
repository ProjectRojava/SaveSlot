//! How to run `EXPLAIN` without side effects (ADR-075 §3), decided from the guard class and the
//! console's transaction state.

use crate::{Capabilities, EngineKind, GuardClass};

/// The statements to send, in order.
#[derive(Debug, Clone, PartialEq)]
pub struct ExplainPlan {
    /// Run first (`BEGIN`, `SAVEPOINT`).
    pub before: Vec<String>,
    /// The `EXPLAIN` itself: its result is the plan.
    pub explain: String,
    /// Run afterwards, also when `explain` failed (`ROLLBACK`, `ROLLBACK TO` + `RELEASE`).
    pub after: Vec<String>,
    /// A write is being run and undone: production profiles confirm and the plan is labelled.
    pub wrapped: bool,
    /// Why this is not what was asked for (SQLite has no `EXPLAIN ANALYZE`).
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ExplainRefusal(pub String);

/// `EXPLAIN (DISTSQL)` for CockroachDB. It does not run the statement, so every class that has a
/// plan is allowed; the result is a link to a page that draws the plan, which SaveSlot never opens.
pub fn distsql_request(stmt: &str, class: GuardClass) -> Result<String, ExplainRefusal> {
    let stmt = stmt.trim().trim_end_matches(';').trim_end();
    if stmt.is_empty() {
        return Err(ExplainRefusal("There is no statement to explain.".into()));
    }
    if matches!(class, GuardClass::Transaction | GuardClass::Session) {
        return Err(ExplainRefusal(
            "Transaction control and session settings have no plan.".into(),
        ));
    }
    Ok(format!("EXPLAIN (DISTSQL) {stmt}"))
}

/// The link in the result of `EXPLAIN (DISTSQL)`: the first web address in any cell (newer
/// servers put it in a `Diagram:` line of the plan text, older ones in a column of its own).
pub fn distsql_url(rs: &crate::ResultSet) -> Option<String> {
    rs.rows
        .iter()
        .flatten()
        .filter_map(|c| c.as_str())
        .find_map(|c| {
            let at = c.find("https://").or_else(|| c.find("http://"))?;
            let url = c[at..].split_whitespace().next()?;
            Some(url.to_owned())
        })
}

const SAVEPOINT: &str = "saveslot_explain";

/// What to run to explain `stmt`. `analyze` really executes it, so writes are wrapped and what
/// cannot be undone is refused.
pub fn explain_request(
    stmt: &str,
    class: GuardClass,
    analyze: bool,
    in_transaction: bool,
    engine: EngineKind,
    caps: Capabilities,
    read_only: bool,
) -> Result<ExplainPlan, ExplainRefusal> {
    let stmt = stmt.trim().trim_end_matches(';').trim_end();
    if stmt.is_empty() {
        return Err(ExplainRefusal("There is no statement to explain.".into()));
    }
    if matches!(class, GuardClass::Transaction | GuardClass::Session) {
        return Err(ExplainRefusal(
            "Transaction control and session settings have no plan.".into(),
        ));
    }
    let sqlite = engine == EngineKind::Sqlite;
    if sqlite {
        return Ok(ExplainPlan {
            before: Vec::new(),
            explain: format!("EXPLAIN QUERY PLAN {stmt}"),
            after: Vec::new(),
            wrapped: false,
            note: analyze.then(|| "SQLite has no EXPLAIN ANALYZE; showing the query plan without running the statement.".to_owned()),
        });
    }
    let plain = || {
        Ok(ExplainPlan {
            before: Vec::new(),
            explain: explain_text(engine, stmt, false),
            after: Vec::new(),
            wrapped: false,
            note: None,
        })
    };
    if !analyze {
        return plain();
    }
    match class {
        GuardClass::Read => Ok(ExplainPlan { before: Vec::new(), explain: explain_text(engine, stmt, true), after: Vec::new(), wrapped: false, note: None }),
        GuardClass::WriteBounded | GuardClass::WriteUnbounded => {
            if read_only {
                return Err(ExplainRefusal("This profile is read-only: EXPLAIN ANALYZE would run the write.".into()));
            }
            let explain = explain_text(engine, stmt, true);
            if in_transaction {
                if !caps.contains(Capabilities::SAVEPOINTS) {
                    return Err(ExplainRefusal("EXPLAIN ANALYZE of a write inside your transaction needs savepoints, which this engine does not have.".into()));
                }
                Ok(ExplainPlan {
                    before: vec![format!("SAVEPOINT {SAVEPOINT}")],
                    explain,
                    after: vec![format!("ROLLBACK TO SAVEPOINT {SAVEPOINT}"), format!("RELEASE SAVEPOINT {SAVEPOINT}")],
                    wrapped: true,
                    note: None,
                })
            } else {
                Ok(ExplainPlan { before: vec!["BEGIN".into()], explain, after: vec!["ROLLBACK".into()], wrapped: true, note: None })
            }
        }
        GuardClass::Ddl | GuardClass::Truncate | GuardClass::Drop => Err(ExplainRefusal("EXPLAIN ANALYZE would run this schema change; use Explain, which does not run it.".into())),
        _ => Err(ExplainRefusal("SaveSlot does not recognise this statement, so it cannot be sure EXPLAIN ANALYZE leaves the data alone; use Explain.".into())),
    }
}

fn explain_text(engine: EngineKind, stmt: &str, analyze: bool) -> String {
    match (engine, analyze) {
        (EngineKind::Cockroach, false) => format!("EXPLAIN (VERBOSE) {stmt}"),
        (EngineKind::Cockroach, true) => format!("EXPLAIN ANALYZE (VERBOSE) {stmt}"),
        (_, false) => format!("EXPLAIN (FORMAT JSON) {stmt}"),
        (_, true) => format!("EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) {stmt}"),
    }
}
