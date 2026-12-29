//! PostgreSQL / CockroachDB driver. Owns the tokio runtime (design §6.2): every socket and
//! session actor runs on [`DriverRuntime`]; the UI only awaits `tokio::sync` channels.

mod addresses;
mod admin;
mod admin_mysql;

mod apply;
pub mod catalog;
mod classify;
mod describe;
pub use admin_mysql::SchemaGrantForm;
pub use describe::TableDdl;
mod exec;
mod introspect;
mod load;
mod model;
mod objects;
pub use admin::scram_verifier;
pub use objects::RoleInfo;
mod pipeline;
pub mod record;
mod runtime;
mod schema_run;
pub mod search;
mod session;
mod stream;
mod timing;
mod tls;
pub mod tools;

pub use classify::{classify, classify_sqlstate, connect_error};
pub use load::Loader;
pub use pipeline::{CancelFlag, PipelineOptions, PipelineResult, PipelineStats, Progress};
pub use runtime::DriverRuntime;
pub use saveslot_sqlite::RestoreReport;
pub use session::BackupProgress;
pub use session::{RowStream, SessionHandle, SessionState, parse_crdb_version, parse_pg_version};
pub use timing::TimingSink;
pub use tls::{client_config, crypto_provider};
