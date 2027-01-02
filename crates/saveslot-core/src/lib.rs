//! DB-agnostic model, errors and driver traits. Must not depend on any UI or driver crate.

pub mod aggregate;
pub mod archive;
pub mod bookmarks;
pub mod bulk;
mod careful;
pub use careful::with_hidden_shown;
pub mod chart;
pub mod column_format;
pub mod copy;
pub mod data_search;
pub mod definitions;
pub mod describe;
pub mod dialect;
pub mod display;
pub mod driver;
pub mod duckdb;
pub mod edit;
pub mod engine;
pub mod error;
pub mod exec;
pub mod export;
pub mod external_tool;
pub mod extract;
pub mod filter;
pub mod find;
pub mod fk_nav;
pub mod folders;
pub mod foreign;
pub mod geo;
pub mod guard;
pub mod history;
pub mod keymap;
pub mod keyset;
pub mod layout;
pub mod load;
pub mod maintenance;
pub mod model;
pub mod my_cnf;
pub mod mysql;
pub mod mysql_catalog;
pub mod mysql_error;
pub mod mysql_tools;
pub mod order_text;
pub mod page;
pub mod paging;
pub mod pg_tools;
pub mod pgpass;
pub mod plan;
pub mod profile;
pub mod recording;
pub mod report;
pub mod result_edit;
pub mod routine;
pub mod row_diff;
pub mod run_config;
pub mod schema;
pub mod schema_change;
pub mod script;
pub mod secret;
pub mod session_options;
pub mod sql;
pub mod table_copy;
pub mod tasks;
pub mod test_data;
pub mod text_diff;
pub mod timing;
pub mod tx_mode;
pub mod type_map;
pub mod url_parts;
pub mod value;
pub mod value_edit;
pub mod views;
pub mod virtual_schema;
pub mod visibility;
pub mod workspace;

pub use column_format::{BinaryDisplay, BoolDisplay, ColumnFormat, ZoneDisplay};
pub use copy::*;
pub use definitions::IndexKey;
pub use describe::*;
pub use dialect::{Affinity, Dialect, dialect_for};
pub use display::*;
pub use edit::*;
pub use engine::{Capabilities, EngineKind};
pub use error::{ConnectErrorKind, CoreError, DbError};
pub use exec::*;
pub use export::*;
pub use filter::{ValueFilter, ValueOp};
pub use folders::FolderMeta;
pub use guard::{GuardAction, GuardClass, GuardRules, commits_implicitly, commits_open_work};
pub use history::{HISTORY_LIMIT, History};
pub use keyset::*;
pub use layout::ColumnLayout;
pub use model::*;
pub use my_cnf::{MyCnf, parse_my_cnf};
pub use mysql::{
    MySqlFlavor, MySqlServerInfo, NameRules, capabilities_for_version, dialect_for_server,
    enum_labels, flavor_from_version, is_socket_path, positionalize, transaction_after,
    version_number,
};
pub use mysql_catalog::{
    CatalogShape, default_text, event_schedule, json_valid_column, normalize_column_type,
    strip_outer_parens,
};
pub use mysql_error::error_position;
pub use order_text::{OrderTextError, format_order, parse_order};
pub use page::*;
pub use paging::*;
pub use pgpass::{PgPassEntry, find_password, parse_pgpass};
pub use profile::*;
pub use report::{ISSUES_URL, bug_report_url};
pub use schema::*;
pub use schema_change::{
    Placement, SchemaError, SchemaOutcome, SchemaStatement, partial_failure_notice,
    runs_in_one_transaction,
};
pub use secret::Secret;
pub use session_options::{SessionOptions, SetOption, format_extra_sets, parse_extra_sets};
pub use tx_mode::{
    Isolation, Savepoints, StatementClass, TxMode, begin_before, classify_statement,
};
pub use url_parts::{UrlPart, UrlSegment, url_segments};
pub use virtual_schema::{VirtualColumn, VirtualForeignKey, VirtualSchema, validate_expression};
pub use visibility::{PatternList, Visibility, glob_match};
