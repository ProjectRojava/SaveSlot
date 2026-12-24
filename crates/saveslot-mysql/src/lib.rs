//! MySQL and MariaDB driver (ADR-082, ADR-083): connect, run, stream and cancel statements over
//! `mysql_async`, handing values back as text (ADR-003).
//!
//! No GPUI and no runtime of its own: futures run on the caller's tokio runtime
//! (`saveslot-pg::DriverRuntime`). Everything decidable without a server lives in `saveslot-core`.

mod apply;
mod connect;
mod describe;
mod error;
mod exec;
mod fingerprint;
mod introspect;
mod link;
mod load;
mod schema_run;
mod value;

pub use apply::apply_plan;
pub use connect::{Connection, InitExec, InitFacts, KillHandle, init_session, kill_query};
pub use describe::describe;
pub use error::MySqlError;
pub use exec::{Batch, BatchStream, Outcome, ResultSet};
pub use fingerprint::fingerprint;
pub use introspect::{
    Account, Accounts, estimate_rows, list_accounts, list_relations, list_schemas, load_schema,
    object_source, relation_stats, table_columns,
};
pub use load::Loading;
pub use schema_run::{refuse_atomic, run_schema};
pub use value::{Column, ColumnKind, value_to_text};
