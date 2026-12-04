//! PostgreSQL / CockroachDB driver. Owns the tokio runtime (design §6.2): every socket and
//! session actor runs on [`DriverRuntime`]; the UI only awaits `tokio::sync` channels.

mod apply;
mod classify;
mod describe;
pub mod dialect;
mod exec;
mod introspect;
mod runtime;
mod session;
mod stream;
mod tls;

pub use classify::{classify, classify_sqlstate, connect_error};
pub use runtime::DriverRuntime;
pub use session::{RowStream, SessionHandle, SessionState, parse_crdb_version, parse_pg_version};
pub use tls::client_config;
