//! DuckDB engine (ADR-109): embedded like SQLite, one open database per file. No runtime, no UI.

mod apply;
mod config;
mod deadline;
mod engine;
mod gate;
mod guard;
mod introspect;
mod load;
mod model;
pub mod registry;
mod schema_run;
mod text;
mod tx;
mod written;

pub use duckdb::InterruptHandle;
pub use engine::Engine;
