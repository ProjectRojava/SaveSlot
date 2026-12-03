//! PostgreSQL / CockroachDB driver. Owns the tokio runtime (design §6.2): every socket and
//! session actor runs on [`DriverRuntime`]; the UI only awaits `tokio::sync` channels.

mod runtime;
mod session;

pub use runtime::DriverRuntime;
pub use session::{SessionHandle, SessionState};
