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

/// Where a statement is explained.
#[derive(Debug, Clone, Copy)]
pub struct ExplainOn<'a> {
    pub engine: EngineKind,
    pub caps: Capabilities,
    pub server_version: &'a str,
    pub in_transaction: bool,
    pub read_only: bool,
    /// MySQL and MariaDB: every table the statement names can undo a write
    /// ([`transactional_check_sql`]). `false` when that is not known. Ignored elsewhere.
    pub transactional: bool,
}

/// `EXPLAIN ANALYZE` arrived in MySQL 8.0.18.
const MYSQL_ANALYZE_SINCE: (u32, u32, u32) = (8, 0, 18);

fn version_at_least(version: &str, wanted: (u32, u32, u32)) -> bool {
    let mut parts = version
        .split(|c: char| !c.is_ascii_digit())
        .map(|p| p.parse::<u32>().unwrap_or(0));
    let found = (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    );
    found >= wanted
}

/// A query for MySQL and MariaDB, with its bound values, answering one `1` per table of `tables`
/// (schema, name) that can undo a write to it: a base table of a transactional engine with no
/// trigger that could write somewhere that cannot. Anything else (a view, a missing name)
/// answers `0`. `None` for no table.
pub fn transactional_check_sql(
    tables: &[(Option<String>, String)],
) -> Option<(String, Vec<String>)> {
    let mut params = Vec::new();
    let checks: Vec<String> = tables
        .iter()
        .map(|(schema, name)| {
            let schema = match schema {
                Some(s) => {
                    params.push(s.clone());
                    format!("${}", params.len())
                }
                None => "DATABASE()".to_owned(),
            };
            params.push(name.clone());
            let name = format!("${}", params.len());
            format!(
                "SELECT COUNT(*) FROM information_schema.tables t \
                 JOIN information_schema.engines e ON e.engine = t.engine AND e.transactions = 'YES' \
                 WHERE t.table_type = 'BASE TABLE' AND t.table_schema = {schema} AND t.table_name = {name} \
                 AND (NOT EXISTS (SELECT 1 FROM information_schema.triggers g \
                 WHERE g.event_object_schema = t.table_schema AND g.event_object_table = t.table_name) \
                 OR NOT EXISTS (SELECT 1 FROM information_schema.tables x \
                 JOIN information_schema.engines y ON y.engine = x.engine \
                 AND COALESCE(y.transactions, 'NO') <> 'YES' WHERE x.table_type = 'BASE TABLE' \
                 AND x.table_schema NOT IN ('mysql', 'sys', 'information_schema', 'performance_schema')))"
            )
        })
        .collect();
    (!checks.is_empty()).then(|| (checks.join(" UNION ALL "), params))
}

/// What to run to explain `stmt`. `analyze` really executes it, so writes are wrapped and what
/// cannot be undone is refused.
pub fn explain_request(
    stmt: &str,
    class: GuardClass,
    analyze: bool,
    on: &ExplainOn<'_>,
) -> Result<ExplainPlan, ExplainRefusal> {
    let ExplainOn {
        engine,
        caps,
        server_version,
        in_transaction,
        read_only,
        transactional,
    } = *on;
    let mysql_family = matches!(engine, EngineKind::MySql | EngineKind::MariaDb);
    let stmt = stmt.trim().trim_end_matches(';').trim_end();
    if stmt.is_empty() {
        return Err(ExplainRefusal("There is no statement to explain.".into()));
    }
    if matches!(class, GuardClass::Transaction | GuardClass::Session) {
        return Err(ExplainRefusal(
            "Transaction control and session settings have no plan.".into(),
        ));
    }
    if engine == EngineKind::DuckDb {
        return Err(ExplainRefusal(
            "Explain is not available for DuckDB yet.".into(),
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
    if engine == EngineKind::MySql && !version_at_least(server_version, MYSQL_ANALYZE_SINCE) {
        return Err(ExplainRefusal(format!(
            "EXPLAIN ANALYZE needs MySQL 8.0.18 or newer (this server is {server_version}); use Explain."
        )));
    }
    match class {
        GuardClass::Read => Ok(ExplainPlan { before: Vec::new(), explain: explain_text(engine, stmt, true), after: Vec::new(), wrapped: false, note: None }),
        GuardClass::WriteBounded | GuardClass::WriteUnbounded => {
            if read_only {
                return Err(ExplainRefusal("This profile is read-only: EXPLAIN ANALYZE would run the write.".into()));
            }
            if mysql_family && !transactional {
                return Err(ExplainRefusal("EXPLAIN ANALYZE would run this write, and SaveSlot cannot be sure it can be undone: every table it names must be an InnoDB (transactional) base table. Use Explain.".into()));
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
        (EngineKind::MySql | EngineKind::MariaDb, false) => format!("EXPLAIN FORMAT=JSON {stmt}"),
        (EngineKind::MySql, true) => format!("EXPLAIN ANALYZE {stmt}"),
        (EngineKind::MariaDb, true) => format!("ANALYZE FORMAT=JSON {stmt}"),
        (_, false) => format!("EXPLAIN (FORMAT JSON) {stmt}"),
        (_, true) => format!("EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) {stmt}"),
    }
}
