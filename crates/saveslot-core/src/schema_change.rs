//! A schema change as statements to run, and what running it can end in (Phase 14b, ADR-059).
//! Generators produce [`SchemaStatement`]s; the driver's runner executes exactly those, so what
//! was previewed is what runs. Pure data.

use thiserror::Error;

use crate::{Capabilities, DbError};

/// Where a statement runs relative to the change's transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Inside the change's transaction.
    Transaction,
    /// Before `BEGIN` (SQLite's `PRAGMA foreign_keys = off`, which does nothing inside one).
    Before,
    /// After `COMMIT`; also run when the change fails once a `Before` statement has run.
    After,
    /// With no transaction at all (`CREATE INDEX CONCURRENTLY`).
    Alone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaStatement {
    /// One statement, without a trailing semicolon.
    pub sql: String,
    /// The object it touches, as `schema.name`, for messages.
    pub object: String,
    pub placement: Placement,
    /// What is lost, when the statement destroys something.
    pub destructive: Option<String>,
    /// A check written as a query (`PRAGMA foreign_key_check`): any row it returns fails the
    /// change, before `COMMIT`. Only the SQLite runner supports it (ADR-060).
    pub must_return_nothing: bool,
}

impl SchemaStatement {
    /// A statement that runs inside the transaction and destroys nothing.
    pub fn new(sql: impl Into<String>, object: impl Into<String>) -> Self {
        Self {
            sql: sql.into(),
            object: object.into(),
            placement: Placement::Transaction,
            destructive: None,
            must_return_nothing: false,
        }
    }
}

/// Whether the change is all or nothing. When it is not, the runner runs the statements one by
/// one and the UI says so first.
pub fn runs_in_one_transaction(statements: &[SchemaStatement], caps: Capabilities) -> bool {
    caps.contains(Capabilities::TRANSACTIONAL_DDL)
        && statements.iter().all(|s| s.placement != Placement::Alone)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaOutcome {
    pub statements: usize,
}

/// `applied` counts the statements whose effect is known to be committed.
#[derive(Debug, Clone, Error)]
pub enum SchemaError {
    #[error("this connection is read-only, so the schema cannot be changed")]
    ReadOnly,
    #[error("{0}")]
    Session(String),
    #[error("{} (SQLSTATE {})", error.message, error.sqlstate)]
    Db {
        /// Index of the statement that failed; the number of statements when `COMMIT` did.
        statement: usize,
        applied: usize,
        error: Box<DbError>,
    },
    /// The change may or may not have been applied. Never retried.
    #[error("the change may or may not have been applied: {message}")]
    Ambiguous { applied: usize, message: String },
    #[error("the change kept colliding with other transactions ({attempts} attempts)")]
    RetriesExhausted { attempts: u32 },
}

impl SchemaError {
    /// The error with `secret` replaced by `***` wherever the server's text repeated it (a
    /// failed `PASSWORD '…'` statement may echo its literal).
    pub fn scrubbed(self, secret: &str) -> Self {
        let mask = |t: String| t.replace(secret, "***");
        match self {
            SchemaError::Session(m) => SchemaError::Session(mask(m)),
            SchemaError::Db {
                statement,
                applied,
                mut error,
            } => {
                error.message = mask(std::mem::take(&mut error.message));
                error.detail = error.detail.take().map(&mask);
                error.hint = error.hint.take().map(&mask);
                error.context = error.context.take().map(&mask);
                SchemaError::Db {
                    statement,
                    applied,
                    error,
                }
            }
            SchemaError::Ambiguous { applied, message } => SchemaError::Ambiguous {
                applied,
                message: mask(message),
            },
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EngineKind;

    #[test]
    fn a_scrubbed_error_no_longer_holds_the_secret() {
        let e = SchemaError::Ambiguous {
            applied: 1,
            message: "lost near 'SCRAM-SHA-256$x'".into(),
        };
        assert!(!e.scrubbed("SCRAM-SHA-256$x").to_string().contains("SCRAM"));
    }

    #[test]
    fn only_transactional_engines_without_lone_statements_are_all_or_nothing() {
        let plain = vec![SchemaStatement::new("DROP TABLE t", "public.t")];
        let caps = |e: EngineKind| e.capabilities();
        assert!(runs_in_one_transaction(&plain, caps(EngineKind::Postgres)));
        assert!(runs_in_one_transaction(&plain, caps(EngineKind::Sqlite)));
        assert!(!runs_in_one_transaction(
            &plain,
            caps(EngineKind::Cockroach)
        ));
        let mut lone = plain.clone();
        lone[0].placement = Placement::Alone;
        assert!(!runs_in_one_transaction(&lone, caps(EngineKind::Postgres)));
    }
}
