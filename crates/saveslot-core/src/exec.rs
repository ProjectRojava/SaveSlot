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
