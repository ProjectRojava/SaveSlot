//! DB-agnostic model, errors and driver traits. Must not depend on any UI or driver crate.

pub mod driver;
pub mod error;
pub mod model;
pub mod profile;
pub mod schema;
pub mod secret;
pub mod sql;

pub use error::{ConnectErrorKind, CoreError, DbError};
pub use model::*;
pub use profile::*;
pub use schema::*;
pub use secret::Secret;
