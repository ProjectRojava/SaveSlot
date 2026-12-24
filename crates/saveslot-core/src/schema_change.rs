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
    /// The text has `;` of its own (a MySQL routine, trigger or event body): a script a client
    /// reads needs a `DELIMITER` around it. The server takes the text as one statement.
    pub needs_delimiter: bool,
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
            needs_delimiter: false,
        }
    }

    /// The statement as a line of a script: terminated, and between `DELIMITER` lines when its
    /// own text has semicolons.
    pub fn script(&self) -> String {
        if !self.needs_delimiter {
            return format!("{};", self.sql);
        }
        let end = ["$$", "//", "%%", "@@"]
            .into_iter()
            .find(|d| !self.sql.contains(d))
            .unwrap_or("$$");
        format!("DELIMITER {end}\n{}{end}\nDELIMITER ;", self.sql)
    }
}

/// Whether the change is all or nothing. When it is not, the runner runs the statements one by
/// one and the UI says so first.
pub fn runs_in_one_transaction(statements: &[SchemaStatement], caps: Capabilities) -> bool {
    caps.contains(Capabilities::TRANSACTIONAL_DDL)
        && statements.iter().all(|s| s.placement != Placement::Alone)
}

/// The sentence a preview shows when the change is several statements and the server cannot
/// run them as one transaction: DDL commits by itself there, so a failure part-way leaves the
/// statements before it in place. `None` when the change is all or nothing or cannot stop half
/// way.
pub fn partial_failure_notice(
    statements: &[SchemaStatement],
    caps: Capabilities,
) -> Option<String> {
    (statements.len() > 1 && !caps.contains(Capabilities::TRANSACTIONAL_DDL)).then(|| {
        "These statements run one by one. If one fails, those before it stay applied.".to_owned()
    })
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
    /// An all-or-nothing run was asked of a server whose DDL commits by itself.
    #[error(
        "this server cannot change the schema in one transaction (it lacks TRANSACTIONAL_DDL), \
         so the change cannot be all or nothing"
    )]
    NotTransactional,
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

/// MySQL and MariaDB report a syntax error as `near '<rest of the statement>' at line N`, cut
/// short, so it can hold part of a secret that no replacement finds.
fn without_quoted_statement(text: String) -> String {
    let Some((head, rest)) = text.split_once("near '") else {
        return text;
    };
    let tail = rest.rfind("' at line").map_or("'", |i| &rest[i..]);
    format!("{head}near '***{tail}")
}

impl SchemaError {
    /// The error with `secret` replaced by `***` wherever the server's text repeated it (a
    /// failed `PASSWORD '…'` statement may echo its literal).
    pub fn scrubbed(self, secret: &str) -> Self {
        let mask = |t: String| without_quoted_statement(t.replace(secret, "***"));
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
    fn a_scrubbed_error_drops_a_cut_off_quote_of_the_statement() {
        // MySQL and MariaDB quote the rest of the statement, cut short: part of the secret.
        let e = SchemaError::Session(
            "error in your SQL syntax; use near 'IDENTIFIED BY 'hunter2-is-lo' at line 1".into(),
        );
        let text = e.scrubbed("'hunter2-is-long'").to_string();
        assert!(!text.contains("hunter2"), "{text}");
        assert!(text.contains("near '***' at line 1"), "{text}");
    }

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

#[cfg(test)]
mod script_tests {
    use super::{SchemaStatement, partial_failure_notice};
    use crate::Capabilities;

    #[test]
    fn a_plain_statement_ends_with_a_semicolon() {
        assert_eq!(
            SchemaStatement::new("DROP TABLE t", "s.t").script(),
            "DROP TABLE t;"
        );
    }

    #[test]
    fn a_body_with_semicolons_goes_between_delimiter_lines() {
        let mut s =
            SchemaStatement::new("CREATE PROCEDURE p() BEGIN SELECT 1; SELECT 2; END", "s.p");
        s.needs_delimiter = true;
        assert_eq!(
            s.script(),
            "DELIMITER $$\nCREATE PROCEDURE p() BEGIN SELECT 1; SELECT 2; END$$\nDELIMITER ;"
        );
    }

    #[test]
    fn the_delimiter_is_not_one_the_body_contains() {
        let mut s = SchemaStatement::new("CREATE PROCEDURE p() BEGIN SELECT '$$'; END", "s.p");
        s.needs_delimiter = true;
        assert!(s.script().starts_with("DELIMITER //\n"), "{}", s.script());
    }

    #[test]
    fn the_preview_says_a_failure_leaves_earlier_statements_applied_when_ddl_is_not_transactional()
    {
        let two = [
            SchemaStatement::new("A", "s.a"),
            SchemaStatement::new("B", "s.b"),
        ];
        let notice = partial_failure_notice(&two, Capabilities::NONE).expect("a notice");
        assert!(notice.contains("those before it stay applied"), "{notice}");
        assert_eq!(
            partial_failure_notice(&two, Capabilities::TRANSACTIONAL_DDL),
            None
        );
        assert_eq!(partial_failure_notice(&two[..1], Capabilities::NONE), None);
    }
}
