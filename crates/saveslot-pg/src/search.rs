//! Running a data search (Phase 13i, NAV-4) over many tables on several sessions at once. The
//! queries come from `saveslot_core::data_search`; each worker takes the next table, describes
//! it, and runs its bounded, parameterised query. Results arrive table by table in a shared
//! [`SearchProgress`] the caller polls, so the window fills in as the search goes.
//!
//! Cancel sets the flag and cancels every session until it is idle: no worker starts another
//! table, and the queries running stop at once. Executor-agnostic: the futures await only the
//! sessions. The profile's statement timeout, set on each session at connect, bounds every query.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use saveslot_core::data_search::{SearchSpec, search_query};
use saveslot_core::{
    Binds, CoreError, ExecOptions, RowIdentity, StatementOutcome, TableDescription,
};

use crate::{DriverRuntime, SessionHandle};

/// One table's outcome.
#[derive(Debug, Clone)]
pub struct TableHits {
    pub schema: String,
    pub table: String,
    /// The table as described (columns, types, key), to open a hit.
    pub description: Option<TableDescription>,
    /// The result's column names.
    pub columns: Vec<String>,
    /// Matching rows as text (`None` is NULL), at most `max_per_table`.
    pub rows: Vec<Vec<Option<String>>>,
    /// The columns that were searched.
    pub searched: Vec<String>,
    /// The table had more matches than were read.
    pub more: bool,
    /// The table could not be searched (described or queried).
    pub error: Option<String>,
}

/// Shared between the search and its window.
#[derive(Default)]
pub struct SearchProgress {
    pub cancel: AtomicBool,
    /// Tables done (searched, skipped or failed).
    pub done: AtomicUsize,
    /// Tables with hits or errors, not yet taken.
    found: Mutex<Vec<TableHits>>,
}

impl SearchProgress {
    pub fn take(&self) -> Vec<TableHits> {
        self.found
            .lock()
            .map(|mut f| std::mem::take(&mut *f))
            .unwrap_or_default()
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

/// Search `tables` (`(schema, table)`) of `database`, `sessions.len()` at a time. Returns when
/// every table is done or the search was cancelled.
pub async fn search_tables(
    sessions: &[SessionHandle],
    database: &str,
    tables: Vec<(String, String)>,
    spec: &SearchSpec,
    progress: &SearchProgress,
) -> Result<(), CoreError> {
    let engine = sessions
        .first()
        .ok_or_else(|| CoreError::Invalid("no session to search with".into()))?
        .info()
        .engine;
    spec.check(engine)?;
    let queue = Mutex::new(VecDeque::from(tables));
    let workers = sessions.iter().map(|s| async {
        loop {
            if progress.cancelled() {
                return;
            }
            let Some((schema, table)) = queue.lock().ok().and_then(|mut q| q.pop_front()) else {
                return;
            };
            let hits = search_one(s, database, &schema, &table, spec).await;
            if progress.cancelled() {
                return;
            }
            if let Some(h) = hits
                && let Ok(mut f) = progress.found.lock()
            {
                f.push(h);
            }
            progress.done.fetch_add(1, Ordering::Relaxed);
        }
    });
    futures_util::future::join_all(workers).await;
    Ok(())
}

/// Stop a running search: no new table starts, and the running queries are cancelled.
pub async fn cancel_search(
    rt: &DriverRuntime,
    sessions: &[SessionHandle],
    progress: &SearchProgress,
) {
    progress.cancel.store(true, Ordering::SeqCst);
    let all = sessions
        .iter()
        .map(|s| s.cancel_until_idle(rt, Duration::from_secs(10)));
    futures_util::future::join_all(all).await;
}

/// `None` when the table has nothing to search or no match.
async fn search_one(
    s: &SessionHandle,
    database: &str,
    schema: &str,
    table: &str,
    spec: &SearchSpec,
) -> Option<TableHits> {
    let mut hits = TableHits {
        schema: schema.to_owned(),
        table: table.to_owned(),
        description: None,
        columns: vec![],
        rows: vec![],
        searched: vec![],
        more: false,
        error: None,
    };
    let fail = |mut h: TableHits, e: String| {
        h.error = Some(e);
        Some(h)
    };
    let desc = match s.describe_table(database, schema, table).await {
        Ok(d) => d,
        Err(e) => return fail(hits, format!("could not be described: {e}")),
    };
    let query = match search_query(s.info().engine, schema, table, &desc.columns, spec) {
        Ok(Some(q)) => q,
        Ok(None) => return None,
        Err(e) => return fail(hits, e.to_string()),
    };
    let res = s
        .execute_bound(
            &query.sql,
            Binds {
                values: vec![Some(query.param)],
                hints: vec![None],
            },
            ExecOptions {
                max_rows: Some(spec.max_per_table.max(1) + 1),
                statement_timeout: None,
            },
        )
        .await;
    hits.searched = query.columns;
    hits.description = Some(desc);
    match res {
        Err(e) => fail(hits, e.to_string()),
        Ok(r) => match r.outcome {
            StatementOutcome::Rows(rs) => {
                if rs.rows.is_empty() {
                    return None;
                }
                hits.columns = rs.columns.iter().map(|c| c.name.clone()).collect();
                hits.more = rs.rows.len() > spec.max_per_table.max(1);
                hits.rows = rs
                    .rows
                    .iter()
                    .take(spec.max_per_table.max(1))
                    .map(|r| r.iter().map(|c| c.as_str().map(str::to_owned)).collect())
                    .collect();
                Some(hits)
            }
            StatementOutcome::Error(e) => {
                fail(hits, format!("{} (SQLSTATE {})", e.message, e.sqlstate))
            }
            StatementOutcome::Command { .. } => None,
        },
    }
}

impl TableHits {
    /// The value of `column` in hit `row`.
    pub fn value(&self, row: usize, column: &str) -> Option<Option<&str>> {
        let ix = self.columns.iter().position(|c| c == column)?;
        Some(self.rows.get(row)?.get(ix)?.as_deref())
    }

    /// The row identity's columns, when the hits carry them all (CockroachDB's hidden `rowid`
    /// is not in `SELECT *`).
    pub fn key(&self) -> Option<&[String]> {
        match self.description.as_ref().map(|d| &d.row_identity) {
            Some(RowIdentity::PrimaryKey(c) | RowIdentity::UniqueNotNull(c))
                if c.iter().all(|k| self.columns.contains(k)) =>
            {
                Some(c)
            }
            _ => None,
        }
    }

    /// The columns that pick out one row: the key, else every searched column.
    pub fn locator(&self) -> Vec<String> {
        self.key()
            .map_or_else(|| self.searched.clone(), <[String]>::to_vec)
    }
}
