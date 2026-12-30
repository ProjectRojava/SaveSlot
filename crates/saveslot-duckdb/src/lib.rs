//! DuckDB engine (ADR-109): embedded like SQLite, one open database per file. No runtime, no UI.

mod config;
mod deadline;
mod engine;
mod guard;
pub mod registry;
mod text;
mod tx;
mod written;

pub use duckdb::InterruptHandle;
pub use engine::Engine;
