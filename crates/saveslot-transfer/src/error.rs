//! Why a transfer stopped. User-facing wording is chosen by the app; these carry the facts.

use std::io;

use saveslot_core::CoreError;

use crate::policy::RowError;

#[derive(Debug, thiserror::Error)]
pub enum TransferError {
    #[error("cancelled")]
    Cancelled,
    /// The database side failed (statement error, lost connection).
    #[error(transparent)]
    Source(CoreError),
    #[error("reading failed: {0}")]
    Read(io::Error),
    #[error("writing failed: {0}")]
    Write(io::Error),
    /// A bad row under `ErrorPolicy::Stop`.
    #[error("{0}")]
    Row(RowError),
    /// More bad rows than the policy allows; the last one is kept for the message.
    #[error("more than {max} rows were rejected; the last: {last}")]
    TooManyErrors { max: u64, last: RowError },
    /// The source broke the stream's contract (rows before columns, no columns).
    #[error("{0}")]
    Protocol(String),
}
