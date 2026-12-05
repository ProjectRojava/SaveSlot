//! The typed object model of a data source (phase 10.5, ADR-019): databases, schemas, objects of
//! every kind with their children, dependency edges, per-schema serialization and lookups.
//! Pure data and pure logic: drivers fill it (`saveslot-pg`, `saveslot-sqlite`), the store keeps
//! it, the UI reads it.

mod codec;
mod convert;
mod index;
mod levels;
mod refresh;
#[cfg(any(test, feature = "testing"))]
pub mod synthetic;
mod types;

pub use codec::{CodecError, decode_schema, decode_shared, encode_schema, encode_shared};
pub use convert::{body_from_description, kind_of};
pub use index::ModelIndex;
pub use levels::{NAMES_ONLY_ABOVE, choose_level};
pub use refresh::{RefreshAction, decide, wanted_level};
pub use types::*;

#[cfg(test)]
mod tests;
