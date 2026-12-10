//! Statement execution results shared by the driver and the SQL editor.

use std::sync::Arc;
use std::time::Duration;

use crate::error::DbError;
use crate::model::ResultSet;

/// Transaction state of a session, tracked after every statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TxStatus {
    #[default]
    Idle,
    InTransaction,
    /// An error aborted the transaction: only ROLLBACK works until it is rolled back.
    Failed,
}

impl TxStatus {
    pub fn is_open(self) -> bool {
        self != TxStatus::Idle
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => TxStatus::InTransaction,
            2 => TxStatus::Failed,
            _ => TxStatus::Idle,
        }
    }

    pub fn to_u8(self) -> u8 {
        match self {
            TxStatus::Idle => 0,
            TxStatus::InTransaction => 1,
            TxStatus::Failed => 2,
        }
    }
}

/// A server notice (`RAISE NOTICE`, warnings, …).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub severity: String,
    pub code: Option<String>,
    pub message: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecOptions {
    /// Rows to keep; `None` fetches everything.
    pub max_rows: Option<usize>,
    /// Cancels the statement server-side when exceeded.
    pub statement_timeout: Option<Duration>,
}

impl Default for ExecOptions {
    fn default() -> Self {
        Self {
            max_rows: Some(1_000),
            statement_timeout: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum StatementOutcome {
    Rows(Arc<ResultSet>),
    Command { tag: String, rows_affected: u64 },
    Error(DbError),
}

#[derive(Debug, Clone)]
pub struct ExecResult {
    pub outcome: StatementOutcome,
    pub elapsed: Duration,
    pub notices: Vec<Notice>,
    /// Transaction state after the statement.
    pub tx: TxStatus,
}

impl ExecResult {
    pub fn is_cancelled(&self) -> bool {
        matches!(&self.outcome, StatementOutcome::Error(e) if e.sqlstate == "57014")
    }
}

/// Values bound to the `$1`, `$2`, … placeholders of one statement (ADR-029). They travel as text
/// (ADR-003); `None` is NULL.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Binds {
    pub values: Vec<Option<String>>,
    /// Type each placeholder is cast to when the server cannot tell it (`bigint`, `uuid`, …), from
    /// the editor's inference; `None` casts through `text` only.
    pub hints: Vec<Option<String>>,
}

impl Binds {
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

/// Rewrite each `$n` placeholder of `sql` to `$n::text::<type>` (or `$n::text` when `types[n-1]` is
/// `None`). Values are sent as text and cast on the server, so one code path serves every type
/// (ADR-003). Strings, comments and dollar-quoted bodies are left alone.
pub fn cast_placeholders(sql: &str, types: &[Option<String>]) -> String {
    use crate::sql::{TokenKind, tokenize};
    let mut out = String::with_capacity(sql.len() + 16);
    let mut at = 0;
    for t in tokenize(sql) {
        if t.kind != TokenKind::Param {
            continue;
        }
        let text = &sql[t.range.clone()];
        let Some(n) = text
            .strip_prefix('$')
            .and_then(|d| d.parse::<usize>().ok())
            .filter(|n| *n >= 1)
        else {
            continue;
        };
        out.push_str(&sql[at..t.range.end]);
        at = t.range.end;
        out.push_str("::text");
        if let Some(Some(ty)) = types.get(n - 1) {
            out.push_str("::");
            out.push_str(ty);
        }
    }
    out.push_str(&sql[at..]);
    out
}

#[cfg(test)]
mod bind_tests {
    use super::*;

    #[test]
    fn placeholders_are_cast_and_text_is_left_alone() {
        let types = vec![Some("bigint".to_owned()), None];
        assert_eq!(
            cast_placeholders(
                "select '$1', \"$2\" from t where a = $1 and b = $2 -- $1\n and c = $1",
                &types
            ),
            "select '$1', \"$2\" from t where a = $1::text::bigint and b = $2::text -- $1\n and c = $1::text::bigint"
        );
    }

    #[test]
    fn dollar_quoted_bodies_are_not_touched() {
        assert_eq!(
            cast_placeholders("select $$ $1 $$, $1", &[None]),
            "select $$ $1 $$, $1::text"
        );
    }
}
