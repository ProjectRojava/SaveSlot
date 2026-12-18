//! MySQL and MariaDB driver (ADR-082, ADR-083): connect, run, stream and cancel statements over
//! `mysql_async`, handing values back as text (ADR-003).
//!
//! No GPUI and no runtime of its own: futures run on the caller's tokio runtime
//! (`saveslot-pg::DriverRuntime`). Everything decidable without a server lives in `saveslot-core`.

mod connect;
mod describe;
mod error;
mod exec;
mod fingerprint;
mod introspect;
mod link;
mod value;

pub use connect::{Connection, InitExec, InitFacts, KillHandle, init_session, kill_query};
pub use describe::describe;
pub use error::MySqlError;
pub use exec::{Batch, BatchStream, Outcome, ResultSet};
pub use fingerprint::fingerprint;
pub use introspect::{Account, Accounts, list_accounts, list_schemas, load_schema, object_source};
pub use value::{Column, ColumnKind, value_to_text};
