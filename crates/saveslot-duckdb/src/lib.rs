//! DuckDB engine (ADR-109): embedded like SQLite, one open database per file. No runtime, no UI.

mod config;
mod engine;
mod guard;
pub mod registry;
mod tx;

pub use duckdb::InterruptHandle;
pub use engine::Engine;
