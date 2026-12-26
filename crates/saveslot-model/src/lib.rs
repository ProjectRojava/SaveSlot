//! The typed object model of a data source (phase 10.5, ADR-019): databases, schemas, objects of
//! every kind with their children, dependency edges, per-schema serialization and lookups.
//! Pure data and pure logic: drivers fill it (`saveslot-pg`, `saveslot-sqlite`), the store keeps
//! it, the UI reads it.

mod admin;
mod codec;
mod convert;
mod docs;
mod drop;
mod index;
mod levels;
mod refresh;
mod search;
#[cfg(any(test, feature = "testing"))]
pub mod synthetic;
mod tree;
mod types;

pub use admin::{
    ActivityRow, ActivityView, AdminRead, AdminView, BlockPair, BlockRow, DefaultKind,
    DefaultPrivilege, MembershipRow, Needs, RoleInfo, RoleMembership, SettingRow, StatementStat,
    TopSort, activity_view, blocking_tree, distinct_values, filter_statements, membership_tree,
    needs_message, next_choice, settings_view, sort_statements,
};
pub use codec::{
    CodecError, decode_schema, decode_shared, encode_schema, encode_shared, is_readable,
};
pub use convert::{body_from_description, kind_of, relation_kind_of};
pub use docs::{DepDirection, DepRow, QuickDoc, comment_on_sql, dependency_rows, quick_doc};
pub use drop::{Dependent, Effect, bare_word, drop_preview, drop_statement, mentioned, mentions};
pub use index::ModelIndex;
pub use levels::{NAMES_ONLY_ABOVE, choose_level};
pub use refresh::{RefreshAction, decide, wanted_level};
pub use search::{Boosts, Hit, SearchEntry, SearchIndex, SourceHit, fuzzy_match};
pub use tree::{
    Badge, DbState, ExplorerOptions, ExplorerRow, Group, NodeKind, ParsedFilter,
    SYSTEM_DATABASES_ID, Section, SortBy, build_data_source, build_explorer, database_id,
    group_node_id, object_node_id, schema_node_id,
};
pub use types::*;

#[cfg(test)]
mod tests;
