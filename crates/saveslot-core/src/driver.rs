//! Driver traits (design §7.1).
//!
//! Decision (ADR-003 / Phase 0): `async-trait` is used so the traits are dyn-compatible
//! (`Arc<dyn Session>`). Returned futures must not require a specific executor: they only
//! await runtime-agnostic primitives (design §6.2).

use std::sync::Arc;

use async_trait::async_trait;

use crate::error::CoreError;
use crate::model::{ResultSet, ServerInfo};
use crate::profile::ConnectionProfile;
use crate::secret::Secret;

/// Limits applied to a user query.
#[derive(Debug, Clone, Copy)]
pub struct QueryLimits {
    pub max_rows: usize,
}

impl Default for QueryLimits {
    fn default() -> Self {
        Self { max_rows: 1_000 }
    }
}

/// Opens sessions for a profile.
#[async_trait]
pub trait Driver: Send + Sync {
    async fn connect(
        &self,
        profile: &ConnectionProfile,
        password: Option<Secret>,
    ) -> Result<Arc<dyn Session>, CoreError>;
}

/// One live database connection.
#[async_trait]
pub trait Session: Send + Sync {
    fn info(&self) -> &ServerInfo;
    async fn query(&self, sql: &str, limits: QueryLimits) -> Result<Arc<ResultSet>, CoreError>;
    /// Out-of-band cancel of the running statement. Callable from any thread.
    async fn cancel(&self) -> Result<(), CoreError>;
    async fn close(&self);
}
