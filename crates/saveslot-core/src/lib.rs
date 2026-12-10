//! DB-agnostic model, errors and driver traits. Must not depend on any UI or driver crate.

pub mod copy;
pub mod describe;
pub mod dialect;
pub mod display;
pub mod driver;
pub mod edit;
pub mod engine;
pub mod error;
pub mod exec;
pub mod export;
pub mod folders;
pub mod guard;
pub mod history;
pub mod keyset;
pub mod model;
pub mod page;
pub mod paging;
pub mod pgpass;
pub mod profile;
pub mod report;
pub mod schema;
pub mod secret;
pub mod session_options;
pub mod sql;
pub mod tasks;
pub mod tx_mode;
pub mod url_parts;
pub mod value;
pub mod visibility;

pub use copy::*;
pub use describe::*;
pub use dialect::{Affinity, Dialect, dialect_for};
pub use display::*;
pub use edit::*;
pub use engine::{Capabilities, EngineKind};
pub use error::{ConnectErrorKind, CoreError, DbError};
pub use exec::*;
pub use export::*;
pub use folders::FolderMeta;
pub use guard::{GuardAction, GuardClass, GuardRules};
pub use history::{HISTORY_LIMIT, History};
pub use keyset::*;
pub use model::*;
pub use page::*;
pub use paging::*;
pub use pgpass::{PgPassEntry, find_password, parse_pgpass};
pub use profile::*;
pub use report::{ISSUES_URL, bug_report_url};
pub use schema::*;
pub use secret::Secret;
pub use session_options::{SessionOptions, SetOption, format_extra_sets, parse_extra_sets};
pub use tx_mode::{
    Isolation, Savepoints, StatementClass, TxMode, begin_before, classify_statement,
};
pub use url_parts::{UrlPart, UrlSegment, url_segments};
pub use visibility::{PatternList, Visibility, glob_match};
